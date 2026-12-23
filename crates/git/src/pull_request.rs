//! Create pull requests through the GitHub CLI.
use crate::run;
use nonius_protocol::{NoniusError, Result};
use std::path::Path;

pub async fn create(root: &Path, head: &str, title: &str, body: &str) -> Result<String> {
    if head.trim().is_empty() || title.trim().is_empty() {
        return Err(NoniusError::Config(
            "pull request head and title are required".into(),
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
