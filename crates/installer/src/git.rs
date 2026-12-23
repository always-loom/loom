//! Git-backed plugin installation.

use std::path::Path;
use std::process::Command;

use nonius_marketplace::{Source, SourceKind};
use nonius_protocol::{NoniusError, Result};
use url::Url;

const GIT_SAFETY_ARGS: &[&str] = &[
    "-c",
    "protocol.allow=never",
    "-c",
    "protocol.https.allow=always",
    "-c",
    "http.followRedirects=false",
];

/// Clone an HTTPS git source into `dest`, remove `.git`, and return the resolved commit.
///
/// Unpinned refs (branches, tags, or omitted `rev`) emit a warning to stderr and still
/// return the checked-out 40-character commit SHA for the lockfile.
pub fn install(source: &Source, dest: &Path) -> Result<String> {
    let requested_rev = validate_source(source)?;
    install_impl(
        &source.value,
        requested_rev.as_deref(),
        dest,
        GIT_SAFETY_ARGS,
    )
}

#[cfg(test)]
pub(crate) fn install_checked(url: &str, rev: Option<&str>, dest: &Path) -> Result<String> {
    const TEST_LOCAL_ARGS: &[&str] = &[
        "-c",
        "protocol.allow=never",
        "-c",
        "protocol.file.allow=always",
    ];
    install_impl(url, rev, dest, TEST_LOCAL_ARGS)
}

fn install_impl(
    url: &str,
    requested_rev: Option<&str>,
    dest: &Path,
    safety_args: &[&str],
) -> Result<String> {
    let is_pinned = requested_rev.is_some_and(is_commit_sha);
    if !is_pinned {
        let label = requested_rev.unwrap_or("HEAD");
        eprintln!("warning: installing unpinned git ref '{label}' from {url}");
    }
    if dest.exists() {
        return Err(NoniusError::Config(format!(
            "destination already exists: {}",
            dest.display()
        )));
    }
    ensure_git()?;
    let destination = dest.to_string_lossy().to_string();
    run_git(
        safety_args,
        &[
            "clone",
            "--quiet",
            "--no-recurse-submodules",
            "--",
            url,
            destination.as_str(),
        ],
        "clone",
    )?;
    if let Some(req) = requested_rev {
        let commit = resolve_commit(dest, req)?;
        if is_pinned && commit != req {
            return Err(NoniusError::Config(
                "resolved git commit differs from the requested pin".into(),
            ));
        }
        run_git(
            safety_args,
            &[
                "-C",
                &destination,
                "checkout",
                "--quiet",
                "--detach",
                "--no-recurse-submodules",
                &commit,
                "--",
            ],
            "checkout",
        )?;
    }
    let resolved = revision(dest)?;
    if is_pinned && Some(resolved.as_str()) != requested_rev {
        return Err(NoniusError::Config(
            "checked-out git commit differs from the requested pin".into(),
        ));
    }
    let git_dir = dest.join(".git");
    if git_dir.exists() {
        std::fs::remove_dir_all(&git_dir).map_err(|source| {
            NoniusError::Config(format!(
                "could not remove .git directory {}: {source}",
                git_dir.display()
            ))
        })?;
    }
    Ok(resolved)
}

fn is_commit_sha(rev: &str) -> bool {
    rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_source(source: &Source) -> Result<Option<String>> {
    if source.kind != SourceKind::Git {
        return Err(NoniusError::Config(
            "git::install requires a git source".into(),
        ));
    }
    let url_str = source.value.as_str();
    if !url_str.starts_with("https://")
        || url_str
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        || url_str.contains('\\')
    {
        return Err(NoniusError::Config(format!(
            "git source must use an https:// URL: {url_str}"
        )));
    }
    let parsed = Url::parse(url_str)
        .map_err(|_| NoniusError::Config(format!("invalid git repository URL: {url_str}")))?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Err(NoniusError::Config(format!(
            "git source must use an https:// URL with a host: {url_str}"
        )));
    }
    let Some(rev) = source.rev.as_deref() else {
        return Ok(None);
    };
    if rev.is_empty()
        || rev.starts_with('-')
        || rev
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(NoniusError::Config(format!("invalid git ref '{rev}'")));
    }
    if is_commit_sha(rev) {
        return Ok(Some(rev.to_ascii_lowercase()));
    }
    Ok(Some(rev.to_owned()))
}

/// Return the current commit hash, if the directory is a git work tree.
pub fn revision(dest: &Path) -> Result<String> {
    let output = Command::new("git")
        .args(GIT_SAFETY_ARGS)
        .args(["-C"])
        .arg(dest)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|source| NoniusError::Config(format!("could not run git: {source}")))?;
    if !output.status.success() {
        return Err(NoniusError::Config(format!(
            "could not resolve git revision in {}: {}",
            dest.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn resolve_commit(dest: &Path, rev: &str) -> Result<String> {
    let candidates = if is_commit_sha(rev) {
        vec![format!("{rev}^{{commit}}")]
    } else {
        vec![
            format!("{rev}^{{commit}}"),
            format!("refs/remotes/origin/{rev}^{{commit}}"),
        ]
    };
    for candidate in candidates {
        let output = Command::new("git")
            .args(GIT_SAFETY_ARGS)
            .arg("-C")
            .arg(dest)
            .args(["rev-parse", "--verify", "--end-of-options"])
            .arg(&candidate)
            .output()
            .map_err(|error| NoniusError::Config(format!("could not run git: {error}")))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
        }
    }
    Err(NoniusError::Config(format!(
        "could not resolve git revision '{rev}'"
    )))
}

fn ensure_git() -> Result<()> {
    let output = Command::new("git")
        .arg("--version")
        .output()
        .map_err(|source| {
            NoniusError::Config(format!("git is not available; install Git first: {source}"))
        })?;
    if !output.status.success() {
        return Err(NoniusError::Config("git is not available".into()));
    }
    Ok(())
}

fn run_git(safety_args: &[&str], args: &[&str], what: &str) -> Result<()> {
    let output = Command::new("git")
        .args(safety_args)
        .args(args)
        .output()
        .map_err(|source| NoniusError::Config(format!("could not run git: {source}")))?;
    if !output.status.success() {
        return Err(NoniusError::Config(format!(
            "git {what} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_https_urls_and_unpinned_refs() {
        let pin = "0123456789abcdef0123456789abcdef01234567";
        for bad_url in [
            "file:///tmp/repo",
            "ext::sh -c id",
            "http://example.test/repo.git",
            "ssh://git@example.test/repo.git",
            "git://example.test/repo.git",
        ] {
            let source = Source {
                kind: SourceKind::Git,
                value: bad_url.into(),
                rev: Some(pin.into()),
            };
            assert!(
                validate_source(&source).is_err(),
                "expected err for {bad_url}"
            );
        }

        let unpinned = Source {
            kind: SourceKind::Git,
            value: "https://example.test/repo.git".into(),
            rev: Some("main".into()),
        };
        assert_eq!(validate_source(&unpinned).unwrap(), Some("main".into()));
        assert!(!is_commit_sha("main"));

        let tag = Source {
            kind: SourceKind::Git,
            value: "https://example.test/repo.git".into(),
            rev: Some("v1.2.3".into()),
        };
        assert_eq!(validate_source(&tag).unwrap(), Some("v1.2.3".into()));

        let missing_rev = Source {
            kind: SourceKind::Git,
            value: "https://example.test/repo.git".into(),
            rev: None,
        };
        assert_eq!(validate_source(&missing_rev).unwrap(), None);

        let valid = Source {
            kind: SourceKind::Git,
            value: "https://example.test/repo.git".into(),
            rev: Some(pin.to_ascii_uppercase()),
        };
        assert_eq!(validate_source(&valid).unwrap(), Some(pin.into()));
        assert!(is_commit_sha(pin));
    }
}
