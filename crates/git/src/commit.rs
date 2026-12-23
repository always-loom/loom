//! Commit the current Git index.
use crate::run;
use nonius_protocol::{NoniusError, Result};
use std::path::Path;

pub async fn staged(root: &Path, message: &str) -> Result<String> {
    if message.trim().is_empty() {
        return Err(NoniusError::Config("the commit message is empty".into()));
    }
    run(root, "git", &["commit", "--message", message]).await
}
