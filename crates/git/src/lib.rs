//! Alur Git yang dijalankan secara eksplisit oleh pengguna.
pub mod branch;
pub mod commit;
pub mod pull_request;

use loom_protocol::{LoomError, Result};
use std::path::Path;
use tokio::process::Command;

pub async fn status(root: &Path) -> Result<String> {
    run(root, "git", &["status", "--short", "--branch"]).await
}

async fn run(root: &Path, program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(root)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| LoomError::Config(format!("gagal menjalankan {program}: {error}")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(LoomError::Config(format!(
            "{program} gagal ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}
