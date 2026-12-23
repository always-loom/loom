//! Extract text from attachments in the workspace.
use crate::{
    bounded_output, parse_arguments, resolve_existing_path, tool_error, Tool, ToolContext,
    ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use nonius_attachments::{
    limits::AttachmentLimits, prepare_verified_file_from_handle, PreparedAttachment,
};
use nonius_protocol::{NoniusError, Result};
use serde::Deserialize;
use serde_json::{json, Value};

const NAME: &str = "read_media";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    path: String,
}

pub struct ReadMediaTool;

#[async_trait]
impl Tool for ReadMediaTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Extract text from a PDF, Word document, spreadsheet, CSV or text attachment. External files require approval. Use an image attachment to inspect pixels.".into(),
            input_schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let args: Arguments = parse_arguments(NAME, arguments)?;
        let path = resolve_existing_path(context, &args.path, NAME).await?;
        let file = context.open_resolved_file(&path, NAME).await?;
        let fallback_file = file
            .try_clone()
            .map_err(|error| tool_error(NAME, format!("could not clone file handle: {error}")))?;
        let worker = tokio::task::spawn_blocking(move || {
            prepare_verified_file_from_handle(path, file, &AttachmentLimits::default())
        });
        let prepared = tokio::select! {
            _ = context.cancellation().cancelled() => return Err(NoniusError::Cancelled),
            result = worker => result.map_err(|_| tool_error(NAME, "attachment extraction stopped"))?
                .map_err(|error| tool_error(NAME, error.to_string()))?,
        };
        let text = match prepared {
            PreparedAttachment::Text { content, .. } => content,
            PreparedAttachment::Pdf { extracted_text, .. } => extracted_text,
            PreparedAttachment::Image { .. } => {
                return Err(tool_error(
                    NAME,
                    "use an image attachment to inspect image pixels",
                ))
            }
            PreparedAttachment::Reference { path } => {
                let bytes = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
                    use std::io::{Read, Seek, SeekFrom};
                    let mut file = fallback_file;
                    if !file.metadata()?.is_file() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "path is not a regular file",
                        ));
                    }
                    file.seek(SeekFrom::Start(0))?;
                    let mut bytes = Vec::new();
                    file.read_to_end(&mut bytes)?;
                    Ok(bytes)
                })
                .await
                .map_err(|_| tool_error(NAME, "file read stopped"))?
                .map_err(|error| tool_error(NAME, format!("could not read file: {error}")))?;
                let sample = bytes
                    .iter()
                    .take(4096)
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>();
                format!(
                    "Unrecognized file type: {}\nSize: {} bytes\nFirst {} bytes (hex): {}",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    bytes.len(),
                    bytes.len().min(4096),
                    sample
                )
            }
        };
        Ok(bounded_output(text, context.max_output_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[tokio::test]
    async fn extracts_workspace_csv_and_rejects_paths_outside_it() {
        let workspace = TempDir::new();
        let outside = TempDir::new();
        std::fs::write(workspace.path().join("data.csv"), "name,count\nAda,2\n").unwrap();
        let outside_csv = outside.path().join("outside.csv");
        std::fs::write(&outside_csv, "name,count\nEve,1\n").unwrap();
        let context = ToolContext::new(workspace.path(), Default::default()).unwrap();
        let output = ReadMediaTool
            .execute(json!({"path":"data.csv"}), &context)
            .await
            .unwrap();
        assert_eq!(output.text, "name\tcount\nAda\t2\n");
        assert!(ReadMediaTool
            .execute(json!({"path":outside_csv}), &context)
            .await
            .is_err());
    }
}
