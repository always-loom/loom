//! Akar proyek terdekat untuk permintaan yang membutuhkan konteks repo.
use loom_protocol::{LoomError, Result};
use std::path::{Path, PathBuf};

pub fn nearest_project(directory: &Path) -> Result<PathBuf> {
    let directory = directory.canonicalize().map_err(|error| {
        LoomError::Config(format!("direktori workspace tidak tersedia: {error}"))
    })?;
    if !directory.is_dir() {
        return Err(LoomError::Config("workspace harus berupa direktori".into()));
    }
    Ok(directory
        .ancestors()
        .find(|path| path.join(".git").exists() || path.join("loom.toml").is_file())
        .map(Path::to_path_buf)
        .unwrap_or(directory))
}
