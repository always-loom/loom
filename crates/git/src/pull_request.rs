//! Pembuatan pull request melalui GitHub CLI.
use crate::run;
use loom_protocol::{LoomError, Result};
use std::path::Path;

pub async fn create(root: &Path, head: &str, title: &str, body: &str) -> Result<String> {
    if head.trim().is_empty() || title.trim().is_empty() {
        return Err(LoomError::Config(
            "head dan judul pull request wajib diisi".into(),
        ));
    }
    run(
        root,
        "gh",
        &[
            "pr", "create", "--head", head, "--title", title, "--body", body,
        ],
    )
    .await
}
