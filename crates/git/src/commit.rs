//! Commit the current Git index.
use crate::run;
use loom_protocol::{LoomError, Result};
use std::path::Path;

pub async fn staged(root: &Path, message: &str) -> Result<String> {
    if message.trim().is_empty() {
        return Err(LoomError::Config("the commit message is empty".into()));
    }
    run(root, "git", &["commit", "--message", message]).await
}
