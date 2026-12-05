//! Workspace file-writing tool with atomic replacement.

use crate::{
    diff_preview, ensure_not_cancelled, parse_arguments, resolve_write_path, tool_error,
    write_file_atomically, Tool, ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use loom_protocol::Result;
use serde::Deserialize;
use serde_json::{json, Value};

const NAME: &str = "write";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArguments {
    path: String,
    content: String,
}

pub struct WriteTool;

#[async_trait]
impl Tool for WriteTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Atomically write or replace a file inside the workspace.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string"}
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments: WriteArguments = parse_arguments(NAME, arguments)?;
        ensure_not_cancelled(context)?;
        let path = resolve_write_path(context, &arguments.path, NAME).await?;
        let preview = match tokio::fs::metadata(&path).await {
            Ok(metadata) if metadata.is_file() && metadata.len() <= 1_000_000 => {
                match tokio::fs::read(&path).await {
                    Ok(bytes) => String::from_utf8(bytes).ok().and_then(|before| {
                        diff_preview(&arguments.path, &before, &arguments.content)
                    }),
                    Err(_) => None,
                }
            }
            Ok(_) => None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                diff_preview(&arguments.path, "", &arguments.content)
            }
            Err(_) => None,
        };
        context
            .authorize_file_write_preview(NAME, &path, preview)
            .await?;
        match tokio::fs::metadata(&path).await {
            Ok(metadata) if metadata.is_dir() => {
                return Err(tool_error(NAME, "destination path is a directory"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(crate::io_error(
                    NAME,
                    "failed to inspect destination path",
                    error,
                ));
            }
        }
        write_file_atomically(context, &path, arguments.content.as_bytes(), NAME).await?;
        Ok(ToolOutput::new(format!(
            "File '{}' was written successfully.",
            arguments.path
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use loom_permission::{PermissionAction, PermissionRequest};
    use loom_protocol::{op::Approval, LoomError};
    use serde_json::json;
    use std::{fs, time::Duration};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn writes_new_and_existing_files_atomically() {
        let temp = TempDir::new();
        fs::write(temp.path().join("existing.txt"), "old").unwrap();
        let context = context(temp.path());

        WriteTool
            .execute(json!({"path": "new.txt", "content": "new"}), &context)
            .await
            .unwrap();
        WriteTool
            .execute(
                json!({"path": "existing.txt", "content": "replacement"}),
                &context,
            )
            .await
            .unwrap();

        assert_eq!(
            fs::read_to_string(temp.path().join("new.txt")).unwrap(),
            "new"
        );
        assert_eq!(
            fs::read_to_string(temp.path().join("existing.txt")).unwrap(),
            "replacement"
        );
        assert_eq!(
            fs::read_dir(temp.path()).unwrap().count(),
            2,
            "temporary file should be cleaned up after rename"
        );
    }

    #[tokio::test]
    async fn default_policy_requires_one_time_approval_before_writing() {
        let temp = TempDir::new();
        let context = crate::ToolContext::new(temp.path(), CancellationToken::new()).unwrap();
        let request = json!({"path": "approved.txt", "content": "first"});

        let denied = WriteTool
            .execute(request.clone(), &context)
            .await
            .unwrap_err();
        assert!(denied.to_string().contains("approval required"));
        assert!(!temp.path().join("approved.txt").exists());

        let target = context.workspace_root().join("approved.txt");
        assert!(matches!(
            context.permissions().resolve(
                &PermissionRequest::file("write", PermissionAction::Write, &target),
                Approval::Allow
            ),
            loom_permission::PermissionOutcome::Allowed
        ));
        WriteTool.execute(request, &context).await.unwrap();

        let denied_again = WriteTool
            .execute(
                json!({"path": "approved.txt", "content": "second"}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(denied_again.to_string().contains("approval required"));
        assert_eq!(
            fs::read_to_string(temp.path().join("approved.txt")).unwrap(),
            "first"
        );
    }

    #[tokio::test]
    async fn rejects_parent_paths_and_cancelled_writes() {
        let temp = TempDir::new();
        let context = context(temp.path());
        let outside = WriteTool
            .execute(json!({"path": "../outside.txt", "content": "no"}), &context)
            .await
            .unwrap_err();
        assert!(outside.to_string().contains(".."));

        let token = CancellationToken::new();
        token.cancel();
        let cancelled = crate::ToolContext::new(temp.path(), token)
            .unwrap()
            .with_limits(1024, Duration::from_secs(1));
        let error = WriteTool
            .execute(
                json!({"path": "cancelled.txt", "content": "no"}),
                &cancelled,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, LoomError::Cancelled));
        assert!(!temp.path().join("cancelled.txt").exists());
    }
}
