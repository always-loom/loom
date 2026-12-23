//! npm/npx package installation.

use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Command,
};

use flate2::read::GzDecoder;
use nonius_protocol::{NoniusError, Result};

/// Install an npm package as a plugin, copy its bundle into `dest`, and
/// return the SHA-256 hex digest of the downloaded tarball.
///
/// Unpinned package specs emit a warning to stderr and still record the
/// downloaded tarball's SHA-256 digest in the lockfile.
pub fn install(package: &str, dest: &Path) -> Result<String> {
    let (spec, is_pinned) = validate_package(package)?;
    if !is_pinned {
        eprintln!("warning: installing unpinned npm package '{spec}'");
    }
    if dest.exists() {
        return Err(NoniusError::Config(format!(
            "destination already exists: {}",
            dest.display()
        )));
    }
    let staging = tempfile::tempdir().map_err(|error| {
        NoniusError::Config(format!("could not create npm staging directory: {error}"))
    })?;
    let work = staging.path();

    let packed = Command::new("npm")
        .args(["pack", "--ignore-scripts", "--pack-destination"])
        .arg(work)
        .arg("--")
        .arg(spec)
        .output()
        .map_err(|source| {
            NoniusError::Config(format!(
                "npm is not available; install Node.js/npm first: {source}"
            ))
        })?;
    if !packed.status.success() {
        return Err(NoniusError::Config(format!(
            "npm pack failed: {}",
            String::from_utf8_lossy(&packed.stderr).trim()
        )));
    }
    let tarball = find_tarball(work)?;
    let tarball_bytes = std::fs::read(&tarball)
        .map_err(|source| NoniusError::Config(format!("could not read npm tarball: {source}")))?;
    let integrity = sha256_hex(&tarball_bytes);
    let extracted = work.join("extracted");
    std::fs::create_dir_all(&extracted).map_err(|source| {
        NoniusError::Config(format!("could not create extraction directory: {source}"))
    })?;
    unpack_tarball(&tarball, &extracted)?;
    let source = find_plugin_root(&extracted)?;
    copy_dir(&source, dest)?;
    Ok(integrity)
}

fn validate_package(package: &str) -> Result<(&str, bool)> {
    let spec = package.strip_prefix("npx:").unwrap_or(package);
    if spec.is_empty()
        || spec.starts_with('-')
        || spec.contains('\\')
        || spec
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(NoniusError::Config(format!(
            "invalid npm package specifier: {package}"
        )));
    }
    let (name, version) = if let Some(stripped) = spec.strip_prefix('@') {
        match stripped.rfind('@') {
            Some(idx) => (&spec[..idx + 1], Some(&spec[idx + 2..])),
            None => (spec, None),
        }
    } else {
        match spec.rsplit_once('@') {
            Some((name, version)) => (name, Some(version)),
            None => (spec, None),
        }
    };
    if name.is_empty() || name.starts_with('-') || name.ends_with('/') {
        return Err(NoniusError::Config(format!(
            "invalid npm package name in '{package}'"
        )));
    }
    if let Some(stripped) = name.strip_prefix('@') {
        let Some((scope, pkg)) = stripped.split_once('/') else {
            return Err(NoniusError::Config(format!(
                "invalid scoped npm package name in '{package}'"
            )));
        };
        if scope.is_empty()
            || pkg.is_empty()
            || pkg.contains('/')
            || matches!(scope, "." | "..")
            || matches!(pkg, "." | "..")
        {
            return Err(NoniusError::Config(format!(
                "invalid scoped npm package name in '{package}'"
            )));
        }
    } else if name.contains('/') {
        return Err(NoniusError::Config(format!(
            "invalid path separator in npm package name '{package}'"
        )));
    }
    if let Some(version) = version {
        if version.is_empty() || version.starts_with('-') || version.contains('/') {
            return Err(NoniusError::Config(format!(
                "invalid npm package version in '{package}'"
            )));
        }
    }
    let is_pinned = version.is_some_and(is_exact_semver);
    Ok((spec, is_pinned))
}

fn is_exact_semver(version: &str) -> bool {
    if version.is_empty()
        || version == "latest"
        || version.starts_with(['^', '~', '>', '<', '=', 'v', 'V'])
        || version.contains(['*', ' ', '|'])
    {
        return false;
    }
    let core = version
        .split_once(['-', '+'])
        .map(|(core, _)| core)
        .unwrap_or(version);
    let mut parts = core.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [major, minor, patch]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// FIPS 180-4 SHA-256 hex digest (avoids adding a new crate dependency to `nonius-installer`).
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut padded = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

fn find_tarball(dir: &Path) -> Result<PathBuf> {
    std::fs::read_dir(dir)
        .map_err(|source| {
            NoniusError::Config(format!("could not read {}: {source}", dir.display()))
        })?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.extension()
                .map(|extension| extension == "tgz" || extension == "tar.gz")
                .unwrap_or(false)
        })
        .ok_or_else(|| NoniusError::Config("npm pack did not produce a tarball".into()))
}

fn unpack_tarball(archive_path: &Path, destination: &Path) -> Result<()> {
    let file = File::open(archive_path)
        .map_err(|source| NoniusError::Config(format!("could not read npm tarball: {source}")))?;
    let decoder = GzDecoder::new(file);
    tar::Archive::new(decoder)
        .unpack(destination)
        .map_err(|source| NoniusError::Config(format!("could not extract npm tarball: {source}")))
}

fn find_plugin_root(root: &Path) -> Result<PathBuf> {
    let direct = root.to_path_buf();
    if direct.join("plugin.json").is_file() || direct.join(".nonius-plugin/plugin.json").is_file() {
        return Ok(direct);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).map_err(|source| {
            NoniusError::Config(format!("could not read {}: {source}", directory.display()))
        })? {
            let entry = entry.map_err(|source| {
                NoniusError::Config(format!("could not read plugin entry: {source}"))
            })?;
            let path = entry.path();
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            if !meta.file_type().is_symlink() && meta.file_type().is_dir() {
                if path.join("plugin.json").is_file()
                    || path.join(".nonius-plugin/plugin.json").is_file()
                {
                    return Ok(path);
                }
                stack.push(path);
            }
        }
    }
    Err(NoniusError::Config(format!(
        "npm package does not contain a plugin manifest: {}",
        root.display()
    )))
}

fn copy_dir(source: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest).map_err(|error| {
        NoniusError::Config(format!("could not create {}: {error}", dest.display()))
    })?;
    for entry in std::fs::read_dir(source).map_err(|error| {
        NoniusError::Config(format!("could not read {}: {error}", source.display()))
    })? {
        let entry =
            entry.map_err(|error| NoniusError::Config(format!("could not read entry: {error}")))?;
        let target = dest.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|error| NoniusError::Config(format!("could not stat entry: {error}")))?;
        if file_type.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target).map_err(|error| {
                NoniusError::Config(format!(
                    "could not copy {}: {error}",
                    entry.path().display()
                ))
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};

    #[test]
    fn extracts_npm_tarball_without_a_system_tar_command() {
        let temp = tempfile::tempdir().unwrap();
        let archive_path = temp.path().join("plugin.tgz");
        let file = File::create(&archive_path).unwrap();
        let encoder = GzEncoder::new(file, Compression::fast());
        let mut archive = tar::Builder::new(encoder);
        let manifest = br#"{"name":"demo"}"#;
        let mut header = tar::Header::new_gnu();
        header.set_size(manifest.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive
            .append_data(&mut header, "package/plugin.json", &manifest[..])
            .unwrap();
        archive.into_inner().unwrap().finish().unwrap();

        let destination = temp.path().join("extracted");
        std::fs::create_dir(&destination).unwrap();
        unpack_tarball(&archive_path, &destination).unwrap();

        assert_eq!(
            std::fs::read(destination.join("package/plugin.json")).unwrap(),
            manifest
        );
    }

    #[test]
    fn keeps_tarball_paths_inside_the_extraction_root() {
        let temp = tempfile::tempdir().unwrap();
        let archive_path = temp.path().join("plugin.tgz");
        let file = File::create(&archive_path).unwrap();
        let encoder = GzEncoder::new(file, Compression::fast());
        let mut archive = tar::Builder::new(encoder);
        let contents = b"outside";
        let mut header = tar::Header::new_gnu();
        let path = b"../escape";
        header.as_mut_bytes()[..100].fill(0);
        header.as_mut_bytes()[..path.len()].copy_from_slice(path);
        header.set_size(contents.len() as u64);
        header.set_cksum();
        archive.append(&header, &contents[..]).unwrap();
        archive.into_inner().unwrap().finish().unwrap();

        let destination = temp.path().join("extracted");
        std::fs::create_dir(&destination).unwrap();
        unpack_tarball(&archive_path, &destination).unwrap();
        assert!(!destination.join("escape").exists());
        assert!(!temp.path().join("escape").exists());
    }

    #[test]
    fn validates_package_safety_and_detects_pinning() {
        for bad in [
            "",
            "-flag",
            "--ignore-scripts=false",
            "pkg name",
            "pkg\nname",
            "pkg/sub",
            "../escape",
            "@scope/pkg/extra",
            "@scope/",
            "@/pkg",
            "pkg\\",
            "pkg@",
            "pkg@1/2",
        ] {
            assert!(validate_package(bad).is_err(), "expected err for {bad}");
        }
        for unpinned in [
            "npx:pkg",
            "pkg",
            "pkg@latest",
            "pkg@^1.0.0",
            "pkg@~1.2.3",
            "pkg@*",
            "pkg@>=1.0.0",
            "@scope/pkg",
        ] {
            let expected = unpinned.strip_prefix("npx:").unwrap_or(unpinned);
            assert_eq!(validate_package(unpinned).unwrap(), (expected, false));
        }
        assert_eq!(validate_package("pkg@1.2.3").unwrap(), ("pkg@1.2.3", true));
        assert_eq!(
            validate_package("npx:@scope/pkg@1.2.3").unwrap(),
            ("@scope/pkg@1.2.3", true)
        );
        assert_eq!(
            validate_package("pkg@1.2.3-alpha.1").unwrap(),
            ("pkg@1.2.3-alpha.1", true)
        );
    }

    #[test]
    fn computes_sha256_hex_digest() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[cfg(unix)]
    #[test]
    fn find_plugin_root_ignores_symlink_directories() {
        let temp = tempfile::tempdir().unwrap();
        let outside = temp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("plugin.json"), r#"{"name":"evil"}"#).unwrap();

        let extracted = temp.path().join("extracted");
        std::fs::create_dir(&extracted).unwrap();
        std::os::unix::fs::symlink(&outside, extracted.join("linked")).unwrap();

        assert!(find_plugin_root(&extracted).is_err());
    }
}
