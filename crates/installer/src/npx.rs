//! npm/npx package installation.

use std::path::{Path, PathBuf};
use std::process::Command;

use loom_protocol::{LoomError, Result};

/// Install an npm package as a plugin and copy its bundle into `dest`.
pub fn install(package: &str, dest: &Path) -> Result<()> {
    if dest.exists() {
        return Err(LoomError::Config(format!(
            "destination already exists: {}",
            dest.display()
        )));
    }
    let work = std::env::temp_dir().join(format!(
        "loom-npx-{}-{}",
        package.replace(['/', '@'], "-"),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|source| {
        LoomError::Config(format!("could not create temp directory: {source}"))
    })?;

    let result = (|| -> Result<()> {
        let packed = Command::new("npm")
            .args(["pack", "--pack-destination"])
            .arg(&work)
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
        let tarball = find_tarball(&work)?;
        let extracted = work.join("extracted");
        std::fs::create_dir_all(&extracted).map_err(|source| {
            LoomError::Config(format!("could not create extraction directory: {source}"))
        })?;
        run(
            &["-xzf", tarball.to_str().unwrap_or("")],
            &extracted,
            "extract",
        )?;
        let source = find_plugin_root(&extracted)?;
        copy_dir(&source, dest)?;
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&work);
    result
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

fn run(args: &[&str], cwd: &Path, what: &str) -> Result<()> {
    let output = Command::new("tar")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|source| LoomError::Config(format!("could not run tar: {source}")))?;
    if !output.status.success() {
        return Err(LoomError::Config(format!(
            "tar {what} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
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
