//! Update the binary from a stable GitHub release.
use nonius_protocol::{NoniusError, Result};
use reqwest::{Client, Response, StatusCode};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Cursor, Read, Write},
    path::Path,
    time::Duration,
};

const REPO: &str = env!("CARGO_PKG_REPOSITORY");
const MAX_METADATA: usize = 1024 * 1024;
const MAX_ARCHIVE: usize = 256 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    body: Option<String>,
}

#[derive(Clone, Copy)]
struct Platform {
    target: &'static str,
    archive: &'static str,
    binary: &'static str,
}

impl Platform {
    fn for_host(os: &str, arch: &str) -> Option<Self> {
        let target = match (os, arch) {
            ("linux", "x86_64") => "x86_64-unknown-linux-musl",
            ("linux", "aarch64") => "aarch64-unknown-linux-musl",
            ("macos", "x86_64") => "x86_64-apple-darwin",
            ("macos", "aarch64") => "aarch64-apple-darwin",
            ("windows", "x86_64") => "x86_64-pc-windows-msvc",
            ("windows", "aarch64") => "aarch64-pc-windows-msvc",
            _ => return None,
        };
        let (archive, binary) = if os == "windows" {
            ("zip", "nonius.exe")
        } else {
            ("tar.gz", "nonius")
        };
        Some(Self {
            target,
            archive,
            binary,
        })
    }

    fn asset(self, version: &Version) -> String {
        format!("nonius-{version}-{}.{}", self.target, self.archive)
    }
}

pub async fn run() -> Result<()> {
    let current = env!("CARGO_PKG_VERSION");
    let installed = Version::parse(current)
        .map_err(|_| NoniusError::Internal("the binary version is invalid".into()))?;
    let releases = format!("{REPO}/releases");
    let platform = Platform::for_host(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| NoniusError::Config("there is no update for this platform".into()))?;
    let client = Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .user_agent(concat!("nonius/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| network_error())?;
    let response = client
        .get(format!("{releases}/latest/download/SHA256SUMS"))
        .send()
        .await
        .map_err(|_| network_error())?;
    if response.status() == StatusCode::NOT_FOUND {
        println!("Installed version: {current}. No stable release is available at {releases}.");
        return Ok(());
    }
    let manifest = limited_response(response, MAX_METADATA).await?;
    let latest = stable_version(&manifest, platform)?;
    if latest.cmp_precedence(&installed).is_le() {
        println!("Installed version: {current}. Latest stable release: {latest}.");
        return Ok(());
    }

    let asset = platform.asset(&latest);
    let base = format!("{releases}/download/v{latest}");
    println!("Downloading Nonius {latest} for {}...", platform.target);
    let expected = archive_digest(&manifest, &asset)?;
    let archive = fetch(&client, &format!("{base}/{asset}"), MAX_ARCHIVE).await?;
    verify_archive(&archive, &expected)?;
    let executable = std::env::current_exe().map_err(io_error)?;
    let directory = executable
        .parent()
        .ok_or_else(|| NoniusError::Internal("the Nonius binary has no parent directory".into()))?;
    let mut staged = tempfile::NamedTempFile::new_in(directory).map_err(io_error)?;
    extract_binary(platform, &archive, staged.as_file_mut()).map_err(io_error)?;
    staged
        .as_file()
        .set_permissions(fs::metadata(&executable).map_err(io_error)?.permissions())
        .map_err(io_error)?;
    staged.as_file().sync_all().map_err(io_error)?;
    replace_binary(staged, &executable, std::env::consts::OS == "windows").map_err(io_error)?;
    println!("Updated Nonius {current} to {latest}.");
    if let Some(body) = changelog(&client, &latest).await {
        for line in body
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(6)
        {
            let safe: String = line
                .chars()
                .filter(|ch| !ch.is_control())
                .take(240)
                .collect();
            println!("  {safe}");
        }
    }
    println!("{releases}/tag/v{latest}");
    Ok(())
}

async fn changelog(client: &Client, version: &Version) -> Option<String> {
    let slug = REPO.strip_prefix("https://github.com/")?;
    let response = client
        .get(format!(
            "https://api.github.com/repos/{slug}/releases/tags/v{version}"
        ))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    let body = limited_response(response, MAX_METADATA).await.ok()?;
    serde_json::from_slice::<Release>(&body).ok()?.body
}

fn stable_version(manifest: &[u8], platform: Platform) -> Result<Version> {
    let manifest = std::str::from_utf8(manifest).map_err(|_| checksum_error())?;
    let suffix = format!("-{}.{}", platform.target, platform.archive);
    let mut versions = manifest.lines().filter_map(|line| {
        line.split_ascii_whitespace()
            .nth(1)?
            .trim_start_matches('*')
            .strip_prefix("nonius-")?
            .strip_suffix(&suffix)
    });
    let version = versions
        .next()
        .and_then(|version| Version::parse(version).ok())
        .filter(|version| version.pre.is_empty() && version.build.is_empty())
        .ok_or_else(checksum_error)?;
    if versions.next().is_some() {
        return Err(checksum_error());
    }
    Ok(version)
}

async fn fetch(client: &Client, url: &str, limit: usize) -> Result<Vec<u8>> {
    let response = client.get(url).send().await.map_err(|_| network_error())?;
    limited_response(response, limit).await
}

async fn limited_response(response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut response = response.error_for_status().map_err(|_| network_error())?;
    let mut buffer = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| network_error())? {
        if buffer.len().saturating_add(chunk.len()) > limit {
            return Err(NoniusError::Network(
                "the Nonius release response exceeds its size limit".into(),
            ));
        }
        buffer.extend_from_slice(&chunk);
    }
    Ok(buffer)
}

fn archive_digest(manifest: &[u8], asset: &str) -> Result<String> {
    let manifest = std::str::from_utf8(manifest).map_err(|_| checksum_error())?;
    let mut matches = manifest.lines().filter_map(|line| {
        let mut parts = line.split_ascii_whitespace();
        let digest = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset).then_some((digest, parts.next()))
    });
    let (digest, extra) = matches.next().ok_or_else(checksum_error)?;
    if extra.is_some()
        || matches.next().is_some()
        || digest.len() != 64
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(checksum_error());
    }
    Ok(digest.to_ascii_lowercase())
}

fn verify_archive(archive: &[u8], expected: &str) -> Result<()> {
    let actual = Sha256::digest(archive);
    if !expected
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .zip(actual)
        .all(|(pair, byte)| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                == Some(byte)
        })
        || expected.len() != 64
    {
        return Err(checksum_error());
    }
    Ok(())
}

fn extract_binary(platform: Platform, archive: &[u8], output: &mut impl Write) -> io::Result<()> {
    if platform.archive == "zip" {
        let mut zip = zip::ZipArchive::new(Cursor::new(archive))?;
        let mut binary = zip.by_name(platform.binary)?;
        if !binary.is_file() {
            return Err(invalid_archive());
        }
        copy_binary(&mut binary, output)?;
    } else {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        let mut found = false;
        for entry in tar.entries()? {
            let mut entry = entry?;
            if entry.path()?.as_ref() == std::path::Path::new(platform.binary) {
                if found || !entry.header().entry_type().is_file() {
                    return Err(invalid_archive());
                }
                copy_binary(&mut entry, output)?;
                found = true;
            }
        }
        if !found {
            return Err(invalid_archive());
        }
    }
    Ok(())
}

fn copy_binary(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let bytes = io::copy(&mut input.take(MAX_ARCHIVE as u64 + 1), output)?;
    if bytes == 0 || bytes > MAX_ARCHIVE as u64 {
        return Err(invalid_archive());
    }
    Ok(())
}

fn replace_binary(
    staged: tempfile::NamedTempFile,
    executable: &Path,
    windows: bool,
) -> io::Result<()> {
    match staged.persist(executable) {
        Ok(_) => Ok(()),
        Err(error)
            if windows
                && (error.error.kind() == io::ErrorKind::PermissionDenied
                    || error.error.raw_os_error() == Some(32)) =>
        {
            let directory = executable.parent().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "binary has no parent directory",
                )
            })?;
            let backup = tempfile::Builder::new()
                .prefix(".nonius-old-")
                .tempfile_in(directory)?;
            let backup_path = backup.into_temp_path();
            fs::rename(executable, &backup_path)?;
            if let Err(error) = error.file.persist(executable) {
                let path = backup_path.keep()?;
                if let Err(rollback) = fs::rename(&path, executable) {
                    return Err(io::Error::other(format!(
                        "rollback failed: {rollback}; previous binary at {}",
                        path.display()
                    )));
                }
                return Err(error.error);
            }
            // Windows may keep the backup locked until the old process exits.
            if fs::remove_file(&backup_path).is_err() {
                let path = backup_path.keep()?;
                eprintln!("Previous executable retained at {}", path.display());
            }
            Ok(())
        }
        Err(error) => Err(error.error),
    }
}

fn invalid_archive() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "the release archive contains no valid Nonius binary",
    )
}

fn network_error() -> NoniusError {
    NoniusError::Network("failed to fetch the Nonius release from GitHub".into())
}

fn checksum_error() -> NoniusError {
    NoniusError::Config("Nonius release checksum is missing, ambiguous, or incorrect".into())
}

fn io_error(error: io::Error) -> NoniusError {
    NoniusError::Internal(format!(
        "could not stage or replace the Nonius binary: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_assets_for_all_supported_targets() {
        let version = Version::new(1, 2, 3);
        for (os, arch, name) in [
            ("linux", "x86_64", "x86_64-unknown-linux-musl.tar.gz"),
            ("linux", "aarch64", "aarch64-unknown-linux-musl.tar.gz"),
            ("macos", "x86_64", "x86_64-apple-darwin.tar.gz"),
            ("macos", "aarch64", "aarch64-apple-darwin.tar.gz"),
            ("windows", "x86_64", "x86_64-pc-windows-msvc.zip"),
            ("windows", "aarch64", "aarch64-pc-windows-msvc.zip"),
        ] {
            assert_eq!(
                Platform::for_host(os, arch).unwrap().asset(&version),
                format!("nonius-1.2.3-{name}")
            );
        }
        assert!(Platform::for_host("linux", "x86").is_none());
    }

    #[test]
    fn resolves_stable_version_from_the_target_manifest_entry() {
        let platform = Platform::for_host("linux", "x86_64").unwrap();
        let good = b"hash nonius-9.1.2-x86_64-unknown-linux-musl.tar.gz
";
        assert_eq!(
            stable_version(good, platform).unwrap(),
            Version::new(9, 1, 2)
        );
        assert!(stable_version(
            b"hash nonius-9.1.2-rc.1-x86_64-unknown-linux-musl.tar.gz",
            platform
        )
        .is_err());
        assert!(stable_version(&[good.as_slice(), good.as_slice()].concat(), platform).is_err());
    }

    #[test]
    fn checks_exact_names_and_verifies_archive_bytes() {
        let hash = "16C3608619BAF472DF8DB689BD51E934886019C60E5FA99DF1A34B35B6B3FB44";
        let manifest = format!("{hash} *nonius-example\r\n{hash}  nonius-example2\n");
        let expected = archive_digest(manifest.as_bytes(), "nonius-example").unwrap();
        assert!(verify_archive(b"nonius", &expected).is_ok());
        assert!(verify_archive(b"tampered", &expected).is_err());
        assert!(archive_digest(manifest.as_bytes(), "nonius").is_err());
        let duplicate = format!("{manifest}bad  nonius-example\n");
        assert!(archive_digest(duplicate.as_bytes(), "nonius-example").is_err());
    }

    #[test]
    fn reads_only_the_expected_binary_from_a_tarball() {
        let archive = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut archive = tar::Builder::new(archive);
        for (name, payload) in [
            ("README", b"guide".as_slice()),
            ("nonius", b"executable".as_slice()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o755);
            header.set_size(payload.len() as u64);
            header.set_cksum();
            archive.append_data(&mut header, name, payload).unwrap();
        }
        let archive = archive.into_inner().unwrap().finish().unwrap();
        let mut output = Vec::new();
        extract_binary(
            Platform::for_host("linux", "x86_64").unwrap(),
            &archive,
            &mut output,
        )
        .unwrap();
        assert_eq!(output, b"executable");
        assert!(extract_binary(
            Platform::for_host("linux", "x86_64").unwrap(),
            b"broken",
            &mut Vec::new()
        )
        .is_err());
    }
    #[test]
    fn replaces_an_existing_binary_with_the_staged_file() {
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("nonius-fixture");
        fs::write(&executable, b"old").unwrap();
        let mut staged = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        staged.write_all(b"new").unwrap();
        replace_binary(staged, &executable, std::env::consts::OS == "windows").unwrap();
        assert_eq!(fs::read(executable).unwrap(), b"new");
    }
}
