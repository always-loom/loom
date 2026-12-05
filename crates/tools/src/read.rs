//! Tool pembacaan file teks workspace dengan batas output dan dukungan pembatalan.

use crate::{
    ensure_not_cancelled, parse_arguments, resolve_existing_path, tool_error, Tool, ToolContext,
    ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use loom_protocol::{LoomError, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

const NAME: &str = "read";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArguments {
    path: String,
}

pub struct ReadTool;

#[async_trait]
impl Tool for ReadTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Membaca file UTF-8 di dalam workspace.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments: ReadArguments = parse_arguments(NAME, arguments)?;
        let path = resolve_existing_path(context, &arguments.path, NAME).await?;
        ensure_not_cancelled(context)?;

        let file = tokio::fs::File::open(&path)
            .await
            .map_err(|error| crate::io_error(NAME, "gagal membuka file", error))?;
        let read_limit = context.max_output_bytes().saturating_add(5) as u64;
        let mut bytes = Vec::new();
        let mut limited_reader = file.take(read_limit);
        tokio::select! {
            _ = context.cancellation().cancelled() => return Err(LoomError::Cancelled),
            result = limited_reader.read_to_end(&mut bytes) => {
                result.map_err(|error| crate::io_error(NAME, "gagal membaca file", error))?
            }
        };

        if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            bytes.drain(..3);
        }
        let truncated = bytes.len() > context.max_output_bytes();
        if truncated {
            bytes.truncate(context.max_output_bytes());
        }
        loop {
            match std::str::from_utf8(&bytes) {
                Ok(text) => {
                    return Ok(ToolOutput {
                        text: text.to_owned(),
                        truncated,
                    })
                }
                Err(error) if truncated && error.error_len().is_none() => {
                    bytes.truncate(error.valid_up_to());
                }
                Err(_) => return Err(tool_error(NAME, "file bukan UTF-8 yang valid")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use std::{fs, time::Duration};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn reads_utf8_and_drops_bom_and_truncates_large_output() {
        let temp = TempDir::new();
        fs::write(
            temp.path().join("notes.txt"),
            b"\xEF\xBB\xBFfirst\nsecond\n",
        )
        .unwrap();
        let context = context(temp.path()).with_limits(6, Duration::from_secs(1));

        let output = ReadTool
            .execute(json!({"path": "notes.txt"}), &context)
            .await
            .unwrap();

        assert_eq!(output.text, "first\n");
        assert!(output.truncated);
    }

    #[tokio::test]
    async fn rejects_paths_outside_workspace_and_invalid_utf8() {
        let temp = TempDir::new();
        fs::write(temp.path().join("binary.dat"), [0xff, 0xfe]).unwrap();
        let context = context(temp.path());

        let outside = ReadTool
            .execute(json!({"path": "../outside"}), &context)
            .await
            .unwrap_err();
        assert!(outside.to_string().contains(".."));

        let invalid = ReadTool
            .execute(json!({"path": "binary.dat"}), &context)
            .await
            .unwrap_err();
        assert!(invalid.to_string().contains("UTF-8"));
    }

    #[tokio::test]
    async fn reports_cancellation_before_accessing_a_file() {
        let temp = TempDir::new();
        let token = CancellationToken::new();
        token.cancel();
        let context = crate::ToolContext::new(temp.path(), token).unwrap();

        let error = ReadTool
            .execute(json!({"path": "missing"}), &context)
            .await
            .unwrap_err();
        assert!(matches!(error, LoomError::Cancelled));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_to_read_symlinks_outside_the_workspace() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new();
        let outside = TempDir::new();
        fs::write(outside.path().join("secret.txt"), "private").unwrap();
        symlink(
            outside.path().join("secret.txt"),
            temp.path().join("linked.txt"),
        )
        .unwrap();
        let context = context(temp.path());

        let error = ReadTool
            .execute(json!({"path": "linked.txt"}), &context)
            .await
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("path mengarah ke luar workspace"));
    }
}
