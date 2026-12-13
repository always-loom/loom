//! Read the last lines of a workspace log file.

use crate::{
    bounded_output, ensure_not_cancelled, parse_arguments, resolve_existing_path, tool_error, Tool,
    ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use loom_protocol::{LoomError, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const NAME: &str = "tail_log";
const MAX_LINES: usize = 10_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TailLogArguments {
    path: String,
    #[serde(default = "default_lines")]
    lines: usize,
}

fn default_lines() -> usize {
    50
}

pub struct TailLogTool;

#[async_trait]
impl Tool for TailLogTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Read the last lines of a UTF-8 log file inside the workspace.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "lines": {"type": "integer", "minimum": 1, "maximum": MAX_LINES, "default": 50}
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments: TailLogArguments = parse_arguments(NAME, arguments)?;
        if !(1..=MAX_LINES).contains(&arguments.lines) {
            return Err(tool_error(
                NAME,
                format!("lines must be between 1 and {MAX_LINES}"),
            ));
        }
        let path = resolve_existing_path(context, &arguments.path, NAME).await?;
        ensure_not_cancelled(context)?;
        let mut file = tokio::fs::File::open(&path)
            .await
            .map_err(|error| crate::io_error(NAME, "failed to open log file", error))?;
        let length = file
            .metadata()
            .await
            .map_err(|error| crate::io_error(NAME, "failed to inspect log file", error))?
            .len();
        let max_read = context.max_output_bytes().saturating_mul(4).max(1) as u64;
        let start = length.saturating_sub(max_read);
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(|error| crate::io_error(NAME, "failed to seek log file", error))?;
        let mut bytes = Vec::with_capacity((length - start) as usize);
        tokio::select! {
            _ = context.cancellation().cancelled() => return Err(LoomError::Cancelled),
            result = file.read_to_end(&mut bytes) => {
                result.map_err(|error| crate::io_error(NAME, "failed to read log file", error))?;
            }
        }
        if start > 0 {
            if let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') {
                bytes.drain(..=newline);
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        let output = text.lines().rev().take(arguments.lines).collect::<Vec<_>>();
        let output = output.into_iter().rev().collect::<Vec<_>>().join("\n");
        if output.is_empty() && length > 0 {
            return Err(tool_error(NAME, "log file contains no readable lines"));
        }
        Ok(bounded_output(output, context.max_output_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use serde_json::json;
    use std::{fs, time::Duration};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn returns_requested_trailing_lines() {
        let temp = TempDir::new();
        fs::write(temp.path().join("service.log"), "one\ntwo\nthree\n").unwrap();
        let context = context(temp.path());

        let output = TailLogTool
            .execute(json!({"path":"service.log", "lines":2}), &context)
            .await
            .unwrap();

        assert_eq!(output.text, "two\nthree");
        assert!(!output.truncated);
    }

    #[tokio::test]
    async fn rejects_outside_paths_and_invalid_line_counts() {
        let temp = TempDir::new();
        let context = context(temp.path());

        assert!(TailLogTool
            .execute(json!({"path":"../outside.log"}), &context)
            .await
            .is_err());
        assert!(TailLogTool
            .execute(json!({"path":"missing.log", "lines":0}), &context)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn honors_cancellation() {
        let temp = TempDir::new();
        fs::write(temp.path().join("service.log"), "entry\n").unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let context = ToolContext::new(temp.path(), token)
            .unwrap()
            .with_limits(1024, Duration::from_secs(1));

        let error = TailLogTool
            .execute(json!({"path":"service.log"}), &context)
            .await
            .unwrap_err();

        assert!(matches!(error, LoomError::Cancelled));
    }
}
