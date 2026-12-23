//! List and create branches.
use crate::run;
use nonius_protocol::{NoniusError, Result};
use std::path::Path;

pub async fn list(root: &Path) -> Result<String> {
    run(root, "git", &["branch", "--list"]).await
}

pub async fn create(root: &Path, name: &str) -> Result<String> {
    if name.starts_with(['-', '@']) || name.trim().is_empty() {
        return Err(NoniusError::Config("invalid branch name".into()));
    }
    run(root, "git", &["switch", "-c", name]).await
}
