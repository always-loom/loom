//! npm/npx package installation.

use std::{
    fs::File,
    path::{Path, PathBuf},
    process::Command,
};

use flate2::read::GzDecoder;
use loom_protocol::{LoomError, Result};

/// Install an npm package as a plugin and copy its bundle into `dest`.
pub fn install(package: &str, dest: &Path) -> Result<()> {
    if dest.exists() {
        return Err(LoomError::Config(format!(
            "destination already exists: {}",
            dest.display()
        )));
    }
    let staging = tempfile::tempdir().map_err(|error| {
        LoomError::Config(format!("could not create npm staging directory: {error}"))
    })?;
    let work = staging.path();

    let packed = Command::new("npm")
        .args(["pack", "--ignore-scripts", "--pack-destination"])
        .arg(work)
        .arg("--")
        .arg(package)
        .output()
        .map_err(|source| {
            LoomError::Config(format!(
                "npm is not available; install Node.js/npm first: {source}"
            ))
        })?;
    if !packed.status.success() {
        return Err(LoomError::Config(format!(
            "npm pack failed: {}",
            String::from_utf8_lossy(&packed.stderr).trim()
        )));
    }
    let tarball = find_tarball(work)?;
    let extracted = work.join("extracted");
    std::fs::create_dir_all(&extracted).map_err(|source| {
        LoomError::Config(format!("could not create extraction directory: {source}"))
    })?;
    unpack_tarball(&tarball, &extracted)?;
    let source = find_plugin_root(&extracted)?;
    copy_dir(&source, dest)?;
    Ok(())
}

fn find_tarball(dir: &Path) -> Result<PathBuf> {
    std::fs::read_dir(dir)
        .map_err(|source| LoomError::Config(format!("could not read {}: {source}", dir.display())))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.extension()
                .map(|extension| extension == "tgz" || extension == "tar.gz")
                .unwrap_or(false)
        })
        .ok_or_else(|| LoomError::Config("npm pack did not produce a tarball".into()))
}

fn unpack_tarball(archive_path: &Path, destination: &Path) -> Result<()> {
    let file = File::open(archive_path)
        .map_err(|source| LoomError::Config(format!("could not read npm tarball: {source}")))?;
    let decoder = GzDecoder::new(file);
    tar::Archive::new(decoder)
        .unpack(destination)
        .map_err(|source| LoomError::Config(format!("could not extract npm tarball: {source}")))
}

fn find_plugin_root(root: &Path) -> Result<PathBuf> {
    let direct = root.to_path_buf();
    if direct.join("plugin.json").is_file() || direct.join(".loom-plugin/plugin.json").is_file() {
        return Ok(direct);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).map_err(|source| {
            LoomError::Config(format!("could not read {}: {source}", directory.display()))
        })? {
            let entry = entry.map_err(|source| {
                LoomError::Config(format!("could not read plugin entry: {source}"))
            })?;
            let path = entry.path();
            if path.is_dir() {
                if path.join("plugin.json").is_file()
                    || path.join(".loom-plugin/plugin.json").is_file()
                {
                    return Ok(path);
                }
                stack.push(path);
            }
        }
    }
    Err(LoomError::Config(format!(
        "npm package does not contain a plugin manifest: {}",
        root.display()
    )))
}

fn copy_dir(source: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest).map_err(|error| {
        LoomError::Config(format!("could not create {}: {error}", dest.display()))
    })?;
    for entry in std::fs::read_dir(source).map_err(|error| {
        LoomError::Config(format!("could not read {}: {error}", source.display()))
    })? {
        let entry =
            entry.map_err(|error| LoomError::Config(format!("could not read entry: {error}")))?;
        let target = dest.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|error| LoomError::Config(format!("could not stat entry: {error}")))?;
        if file_type.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target).map_err(|error| {
                LoomError::Config(format!(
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
}
