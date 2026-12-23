//! Read and install explicitly pinned HTTPS marketplace content.

use std::{
    collections::HashSet,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use nonius_marketplace::{MarketplaceIndex, Source, SourceKind};
use nonius_protocol::{NoniusError, Result};
use url::Url;

pub fn index_path(home: &Path, alias: &str) -> Result<PathBuf> {
    if !valid_name(alias) {
        return Err(config("invalid marketplace alias"));
    }
    Ok(home.join("marketplaces").join(format!("{alias}.json")))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub fn save(home: &Path, alias: &str, index: &MarketplaceIndex) -> Result<()> {
    let destination = index_path(home, alias)?;
    let dir = home.join("marketplaces");
    std::fs::create_dir_all(&dir).map_err(io_error)?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir).map_err(io_error)?;
    serde_json::to_writer_pretty(&mut temporary, index)
        .map_err(|error| config(format!("serialize marketplace: {error}")))?;
    writeln!(temporary).map_err(io_error)?;
    temporary
        .persist(destination)
        .map_err(|error| io_error(error.error))?;
    Ok(())
}

pub fn preview(spec: &str) -> Result<MarketplaceIndex> {
    let source = pinned_source(spec)?;
    let directory = tempfile::tempdir().map_err(io_error)?;
    let commit = fetch(&source, directory.path())?;
    let entry = git(
        directory.path(),
        &["ls-tree", &commit, "--", "marketplace.json"],
    )?;
    if !entry.stdout.starts_with(b"100644 blob ") && !entry.stdout.starts_with(b"100755 blob ") {
        return Err(config(
            "verified repository requires a regular marketplace.json at its root",
        ));
    }
    let object = format!("{commit}:marketplace.json");
    let size = git(directory.path(), &["cat-file", "-s", &object])?;
    if text(&size)?
        .parse::<usize>()
        .ok()
        .filter(|size| *size <= 1024 * 1024)
        .is_none()
    {
        return Err(config("marketplace.json exceeds 1 MiB"));
    }
    let blob = git(directory.path(), &["cat-file", "blob", &object])?;
    let mut index = MarketplaceIndex::parse(text(&blob)?)?;
    if index.name.trim().is_empty() {
        return Err(config("marketplace.json has no name"));
    }
    let mut names = HashSet::new();
    for plugin in &mut index.plugins {
        if !valid_name(&plugin.name)
            || !names.insert(&plugin.name)
            || plugin.version.trim().is_empty()
        {
            return Err(config(
                "remote marketplace has an invalid or duplicate plugin name or a missing version",
            ));
        }
        let source = pinned_source(&plugin.source)?;
        plugin.source = format!(
            "{}#{}",
            source.value,
            source.rev.as_deref().unwrap_or_default()
        );
    }
    index.verified_origin = Some(format!("{}#{commit}", source.value));
    Ok(index)
}

pub(crate) fn pinned_source(spec: &str) -> Result<Source> {
    let (remote, pin) = spec
        .rsplit_once('#')
        .ok_or_else(|| config("expected an HTTPS Git URL with a 40-digit commit pin"))?;
    if !remote.starts_with("https://")
        || remote
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        || pin.len() != 40
        || !pin.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(config(
            "expected an HTTPS Git URL with a 40-digit commit pin",
        ));
    }
    let url = Url::parse(remote).map_err(|_| config("invalid marketplace repository URL"))?;
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || remote.contains('\\')
    {
        return Err(config(
            "marketplace repository URL must use HTTPS without credentials, query or fragment",
        ));
    }
    Ok(Source {
        kind: SourceKind::Git,
        value: url.to_string(),
        rev: Some(pin.to_ascii_lowercase()),
    })
}

pub(crate) fn install(source: &Source, destination: &Path) -> Result<String> {
    std::fs::create_dir(destination).map_err(io_error)?;
    let commit = fetch(source, destination)?;
    let tree = git(destination, &["ls-tree", "-rz", &commit])?;
    if tree.stdout.split(|b| *b == 0).any(|row| {
        !row.is_empty() && !row.starts_with(b"100644 blob ") && !row.starts_with(b"100755 blob ")
    }) {
        return Err(config("verified plugins must contain regular files only"));
    }
    git(destination, &["checkout", "--detach", &commit])?;
    std::fs::remove_dir_all(destination.join(".git")).map_err(io_error)?;
    Ok(commit)
}

fn fetch(source: &Source, dir: &Path) -> Result<String> {
    let expected = source
        .rev
        .as_deref()
        .ok_or_else(|| config("missing Git commit pin"))?;
    git(dir, &["init", "--template=", "--object-format=sha1"])?;
    git(
        dir,
        &[
            "fetch",
            "--depth=1",
            "--no-tags",
            "--no-recurse-submodules",
            "--",
            &source.value,
            expected,
        ],
    )?;
    let object = git(dir, &["rev-parse", "--verify", "FETCH_HEAD^{commit}"])?;
    let commit = text(&object)?;
    if commit != expected {
        return Err(config("fetched Git commit differs from the requested pin"));
    }
    Ok(commit.to_owned())
}

fn git(dir: &Path, args: &[&str]) -> Result<Output> {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(key);
        }
    }
    let output = command
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            dir.join(".git").join("nonius-empty-config"),
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "http.followRedirects=false",
            "-c",
            "http.sslVerify=true",
            "-c",
            "fetch.fsckObjects=true",
            "-c",
            "core.protectNTFS=true",
            "-c",
            "core.protectHFS=true",
        ])
        .args(args)
        .output()
        .map_err(io_error)?;
    if !output.status.success() {
        let message: String = String::from_utf8_lossy(&output.stderr)
            .chars()
            .filter(|c| !c.is_control())
            .take(500)
            .collect();
        return Err(config(format!(
            "verified marketplace Git {} failed: {message}",
            args[0]
        )));
    }
    Ok(output)
}

fn text(output: &Output) -> Result<&str> {
    std::str::from_utf8(&output.stdout)
        .map(str::trim)
        .map_err(|_| config("verified marketplace Git output is not UTF-8"))
}

fn config(message: impl Into<String>) -> NoniusError {
    NoniusError::Config(message.into())
}

fn io_error(error: std::io::Error) -> NoniusError {
    config(format!("verified marketplace: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_https_and_full_pins() {
        let pin = "1234567890aBcDeF1234567890aBcDeF12345678";
        let source = pinned_source(&format!("https://example.test/demo.git#{pin}")).unwrap();
        assert_eq!(
            source.rev.as_deref(),
            Some(pin.to_ascii_lowercase().as_str())
        );
        for url in [
            "file:///tmp/catalog",
            "https://user@example.test/repo",
            "https://example.test/repo?x=1",
        ] {
            assert!(pinned_source(&format!("{url}#{pin}")).is_err());
        }
        assert!(pinned_source("https://example.test/demo.git#main").is_err());
        assert!(index_path(Path::new("home"), "../elsewhere").is_err());
    }
}
