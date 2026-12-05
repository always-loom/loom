//! Pencarian file workspace dengan pola glob.

use crate::{
    bounded_output, parse_arguments, path_is_within, resolve_existing_path, tool_error, Tool,
    ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use glob::Pattern;
use loom_protocol::{LoomError, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use walkdir::WalkDir;

const NAME: &str = "glob";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GlobArguments {
    pattern: String,
    #[serde(default = "default_path")]
    path: String,
}

fn default_path() -> String {
    ".".into()
}

pub struct GlobTool;

#[async_trait]
impl Tool for GlobTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Mencari path file workspace dengan pola glob.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string", "default": "."}
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments: GlobArguments = parse_arguments(NAME, arguments)?;
        let pattern = Pattern::new(&arguments.pattern)
            .map_err(|error| tool_error(NAME, format!("glob tidak valid: {error}")))?;
        let start = resolve_existing_path(context, &arguments.path, NAME).await?;
        let root = context.workspace_root().to_path_buf();
        let max_bytes = context.max_output_bytes();
        let cancellation = context.cancellation().clone();
        let os = context.os();
        let result = tokio::task::spawn_blocking(move || {
            list_matches(&root, &start, &pattern, max_bytes, cancellation, os)
        });
        tokio::select! {
            _ = context.cancellation().cancelled() => Err(LoomError::Cancelled),
            result = result => result.map_err(|error| tool_error(NAME, format!("pencarian gagal: {error}")))?,
        }
    }
}

fn list_matches(
    root: &Path,
    start: &Path,
    pattern: &Pattern,
    max_bytes: usize,
    cancellation: tokio_util::sync::CancellationToken,
    os: loom_platform::os::Os,
) -> Result<ToolOutput> {
    let mut output = String::new();
    let mut truncated = false;
    let entries = WalkDir::new(start)
        .follow_links(false)
        .max_open(16)
        .into_iter()
        .filter_entry(|entry| entry.file_name() != ".git" && entry.file_name() != "target");
    for entry in entries {
        if cancellation.is_cancelled() {
            return Err(LoomError::Cancelled);
        }
        let entry = entry
            .map_err(|error| tool_error(NAME, format!("gagal menelusuri workspace: {error}")))?;
        if entry.file_type().is_symlink() || entry.file_type().is_dir() {
            continue;
        }
        let canonical = std::fs::canonicalize(entry.path())
            .map_err(|error| crate::io_error(NAME, "gagal mengakses path", error))?;
        if !path_is_within(root, &canonical, os) {
            continue;
        }
        let relative = canonical
            .strip_prefix(root)
            .unwrap_or(&canonical)
            .to_string_lossy()
            .replace('\\', "/");
        if !pattern.matches(&relative) {
            continue;
        }
        let record = format!("{relative}\n");
        let remaining = max_bytes.saturating_sub(output.len());
        if record.len() > remaining {
            let mut end = remaining.min(record.len());
            while !record.is_char_boundary(end) {
                end -= 1;
            }
            output.push_str(&record[..end]);
            truncated = true;
            break;
        }
        output.push_str(&record);
    }
    if output.is_empty() && !truncated {
        return Ok(bounded_output(
            "Tidak ada file yang cocok.\n".into(),
            max_bytes,
        ));
    }
    Ok(ToolOutput {
        text: output,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use serde_json::json;
    use std::{fs, time::Duration};

    #[tokio::test]
    async fn finds_files_recursively_and_limits_output() {
        let temp = TempDir::new();
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::write(temp.path().join("src/main.rs"), "").unwrap();
        fs::write(temp.path().join("README.md"), "").unwrap();
        let context = context(temp.path()).with_limits(10, Duration::from_secs(1));

        let output = GlobTool
            .execute(json!({"pattern": "**/*.rs"}), &context)
            .await
            .unwrap();

        assert!(output.text.starts_with("src/main."));
        assert!(output.truncated);
        assert!(output.text.len() <= 10);
    }

    #[tokio::test]
    async fn rejects_invalid_glob_and_parent_path() {
        let temp = TempDir::new();
        let context = context(temp.path());
        let invalid = GlobTool
            .execute(json!({"pattern": "["}), &context)
            .await
            .unwrap_err();
        assert!(invalid.to_string().contains("glob tidak valid"));

        let outside = GlobTool
            .execute(json!({"pattern": "*", "path": "../outside"}), &context)
            .await
            .unwrap_err();
        assert!(outside.to_string().contains(".."));
    }
}
