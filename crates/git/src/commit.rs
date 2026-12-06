//! Commit indeks Git saat ini.
use crate::run;
use loom_protocol::{LoomError, Result};
use std::path::Path;

pub async fn staged(root: &Path, message: &str) -> Result<String> {
    if message.trim().is_empty() {
        return Err(LoomError::Config("pesan commit kosong".into()));
    }
    run(root, "git", &["commit", "--message", message]).await
}
