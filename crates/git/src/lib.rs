//! Git operations initiated explicitly by the user.
pub mod branch;
pub mod commit;
pub mod pull_request;

use nonius_protocol::{NoniusError, Result};
use std::path::Path;
use tokio::process::Command;

pub async fn status(root: &Path) -> Result<String> {
    run(root, "git", &["status", "--short", "--branch"]).await
}

pub async fn diff(root: &Path) -> Result<String> {
    run(root, "git", &["diff"]).await
}

async fn run(root: &Path, program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(root)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| NoniusError::Config(format!("failed to run {program}: {error}")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(NoniusError::Config(format!(
            "{program} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}
