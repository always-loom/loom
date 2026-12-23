//! Text-replacement edit tool that requires exactly one match.

use crate::{
    ensure_not_cancelled, parse_arguments, read_text_file, resolve_workspace_existing_path,
    tool_error, write_file_atomically, Tool, ToolContext, ToolDefinition, ToolOutput,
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
        let contents = read_text_file(context, &path, NAME).await?;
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
                Some(&updated),
            )
            .await?;
        let result = if selected.is_some() {
            "updated with selected diff hunks"
        } else {
            "updated"
        };
        let updated = selected.as_deref().unwrap_or(&updated);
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
}
