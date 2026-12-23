//! Text-replacement edit tool that requires exactly one match.

use crate::{
    ensure_not_cancelled, parse_arguments, read_text_file_with_raw,
    resolve_workspace_existing_path, tool_error, verify_preview_source_bytes,
    write_file_atomically, Tool, ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use nonius_protocol::Result;
use serde::Deserialize;
use serde_json::{json, Value};

const NAME: &str = "edit";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditArguments {
    path: String,
    old_text: String,
    new_text: String,
}

pub struct EditTool;

#[async_trait]
impl Tool for EditTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Replace one unique text fragment in a workspace file.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "old_text": {"type": "string"},
                    "new_text": {"type": "string"}
                },
                "required": ["path", "old_text", "new_text"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments: EditArguments = parse_arguments(NAME, arguments)?;
        if arguments.old_text.is_empty() {
            return Err(tool_error(NAME, "old_text must not be empty"));
        }
        let path = resolve_workspace_existing_path(context, &arguments.path, NAME).await?;
        let source = read_text_file_with_raw(context, &path, NAME).await?;
        let contents = source.text;
        let newline = if contents.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let old_text = normalize_newlines(&arguments.old_text, newline);
        let new_text = normalize_newlines(&arguments.new_text, newline);
        let matches = contents.match_indices(&old_text).count();
        if matches == 0 {
            return Err(tool_error(NAME, "old_text was not found in the file"));
        }
        if matches > 1 {
            return Err(tool_error(
                NAME,
                "old_text must match exactly once; include more specific context",
            ));
        }

        ensure_not_cancelled(context)?;
        let updated = contents.replacen(&old_text, &new_text, 1);
        let selected = context
            .authorize_file_write_preview(
                NAME,
                &path,
                &arguments.path,
                Some(&contents),
                Some(&source.raw),
                Some(&updated),
            )
            .await?;
        let result = if selected.is_some() {
            "updated with selected diff hunks"
        } else {
            "updated"
        };
        let updated = selected.as_deref().unwrap_or(&updated);
        // Revalidate raw preimage bytes (including any UTF-8 BOM) for BOTH full
        // and partial-hunk approval before committing atomically (N-03 / N-06).
        // Output follows repository policy: UTF-8 BOM is removed on write.
        verify_preview_source_bytes(context, NAME, &path, &source.raw).await?;
        write_file_atomically(context, &path, updated.as_bytes(), NAME).await?;
        Ok(ToolOutput::new(format!(
            "File '{}' was {result} successfully.",
            arguments.path
        )))
    }
}

fn normalize_newlines(text: &str, newline: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', newline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use nonius_protocol::NoniusError;
    use serde_json::json;
    use std::fs;

    #[tokio::test]
    async fn edits_unique_text_preserves_crlf_and_removes_bom() {
        let temp = TempDir::new();
        fs::write(
            temp.path().join("source.txt"),
            b"\xEF\xBB\xBFfirst\r\nsecond\r\n",
        )
        .unwrap();
        let context = context(temp.path());

        EditTool
            .execute(
                json!({
                    "path": "source.txt",
                    "old_text": "first\nsecond",
                    "new_text": "updated\nvalue"
                }),
                &context,
            )
            .await
            .unwrap();

        assert_eq!(
            fs::read(temp.path().join("source.txt")).unwrap(),
            b"updated\r\nvalue\r\n"
        );
    }

    #[tokio::test]
    async fn refuses_missing_or_ambiguous_text_without_modifying_file() {
        let temp = TempDir::new();
        fs::write(temp.path().join("source.txt"), "repeat repeat").unwrap();
        let context = context(temp.path());

        let error = EditTool
            .execute(
                json!({"path": "source.txt", "old_text": "repeat", "new_text": "once"}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("match exactly once"));
        assert_eq!(
            fs::read_to_string(temp.path().join("source.txt")).unwrap(),
            "repeat repeat"
        );

        let missing = EditTool
            .execute(
                json!({"path": "source.txt", "old_text": "missing", "new_text": "value"}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(matches!(missing, NoniusError::Tool { .. }));
    }

    #[tokio::test]
    async fn full_approval_rejects_concurrent_edit_and_preserves_file() {
        use nonius_permission::PermissionRequest;
        use nonius_protocol::op::Approval;
        use tokio_util::sync::CancellationToken;

        struct MutateBeforeAllow(std::path::PathBuf);

        #[async_trait]
        impl crate::ToolApprovalHandler for MutateBeforeAllow {
            async fn request_approval(
                &self,
                _request: &PermissionRequest,
                _reason: &str,
                _diff: Option<&str>,
            ) -> Result<Approval> {
                fs::write(&self.0, "concurrent edit").unwrap();
                Ok(Approval::Allow)
            }
        }

        let temp = TempDir::new();
        let target = temp.path().join("source.txt");
        fs::write(&target, "original").unwrap();
        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(MutateBeforeAllow(target.clone())));

        let error = EditTool
            .execute(
                json!({"path": "source.txt", "old_text": "original", "new_text": "agent"}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("file changed during diff approval"),
            "unexpected error: {error}"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "concurrent edit");
    }

    #[tokio::test]
    async fn selected_hunk_approval_succeeds_on_utf8_bom_file_and_preserves_bom() {
        use nonius_permission::PermissionRequest;
        use nonius_protocol::op::Approval;
        use tokio_util::sync::CancellationToken;

        struct AllowFirstHunkOnly;

        #[async_trait]
        impl crate::ToolApprovalHandler for AllowFirstHunkOnly {
            async fn request_approval(
                &self,
                _request: &PermissionRequest,
                _reason: &str,
                _diff: Option<&str>,
            ) -> Result<Approval> {
                Ok(Approval::AllowHunks(vec![0]))
            }
        }

        let temp = TempDir::new();
        let target = temp.path().join("bom.txt");
        let mut raw = vec![0xEF, 0xBB, 0xBF];
        let body = "alpha\n1\n2\n3\n4\n5\n6\n7\n8\nomega\n";
        raw.extend_from_slice(body.as_bytes());
        fs::write(&target, &raw).unwrap();

        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(AllowFirstHunkOnly));

        EditTool
            .execute(
                json!({
                    "path": "bom.txt",
                    "old_text": body,
                    "new_text": "ALPHA\n1\n2\n3\n4\n5\n6\n7\n8\nOMEGA\n"
                }),
                &context,
            )
            .await
            .unwrap();

        let updated = fs::read(&target).unwrap();
        assert!(!updated.starts_with(&[0xEF, 0xBB, 0xBF]));
        let text = std::str::from_utf8(&updated).unwrap();
        assert!(text.starts_with("ALPHA\n"));
        assert!(text.ends_with("\nomega\n"));
    }
}
