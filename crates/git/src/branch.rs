//! Daftar dan pembuatan branch.
use crate::run;
use loom_protocol::{LoomError, Result};
use std::path::Path;

pub async fn list(root: &Path) -> Result<String> {
    run(root, "git", &["branch", "--list"]).await
}

pub async fn create(root: &Path, name: &str) -> Result<String> {
    if name.starts_with(['-', '@']) || name.trim().is_empty() {
        return Err(LoomError::Config("nama branch tidak valid".into()));
    }
    run(root, "git", &["switch", "-c", name]).await
}
