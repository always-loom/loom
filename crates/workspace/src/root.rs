//! Closest project root for requests that need repository context.
use nonius_protocol::{NoniusError, Result};
use std::path::{Path, PathBuf};

pub fn nearest_project(directory: &Path) -> Result<PathBuf> {
    let directory = directory.canonicalize().map_err(|error| {
        NoniusError::Config(format!("workspace directory is unavailable: {error}"))
    })?;
    if !directory.is_dir() {
        return Err(NoniusError::Config(
            "the workspace must be a directory".into(),
        ));
    }
    Ok(directory
        .ancestors()
        .find(|path| path.join(".git").exists() || path.join("nonius.toml").is_file())
        .map(Path::to_path_buf)
        .unwrap_or(directory))
}
