//! Workspace file-writing tool with atomic replacement.

use crate::{
    ensure_not_cancelled, parse_arguments, resolve_write_path, write_file_atomically, Tool,
    ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use nonius_protocol::Result;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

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
        let (before, before_digest, existed) =
            match context.try_open_resolved_file(&path, NAME).await? {
                Some(file) => {
                    let metadata = file.metadata().map_err(|error| {
                        crate::io_error(NAME, "failed to inspect existing file", error)
                    })?;
                    let (preview, digest) = if metadata.is_file() && metadata.len() <= 1_000_000 {
                        // Single-handle read: compute digest from the exact raw bytes
                        // used to build the preview (no reopen race, R3-02).
                        use sha2::{Digest, Sha256};
                        let mut file = tokio::fs::File::from_std(file);
                        let mut raw = Vec::new();
                        file.read_to_end(&mut raw).await.map_err(|error| {
                            crate::io_error(NAME, "failed to read existing file", error)
                        })?;
                        let hash: [u8; 32] = Sha256::digest(&raw).into();
                        let len = raw.len() as u64;
                        let preview = String::from_utf8(raw).ok();
                        (preview, (hash, len))
                    } else {
                        // Oversized/non-regular file: streaming fingerprint with no preview.
                        let digest = crate::hash_resolved_file(context, &path, NAME).await?;
                        (None, digest)
                    };
                    (preview, Some(digest), true)
                }
                None => (Some(String::new()), None, false),
            };
        let selected = context
            .authorize_file_write_preview(
                NAME,
                &path,
                &arguments.path,
                before.as_deref(),
                before.as_deref().map(str::as_bytes),
                Some(&arguments.content),
            )
            .await?;
        if selected.is_none() {
            if existed {
                let digest = before_digest
                    .ok_or_else(|| crate::tool_error(NAME, "file changed during diff approval"))?;
                crate::verify_file_digest(context, &path, NAME, digest).await?;
            } else if context.try_open_resolved_file(&path, NAME).await?.is_some() {
                return Err(crate::tool_error(NAME, "file changed during diff approval"));
            }
        }
        let result = if selected.is_some() {
            "updated with selected diff hunks"
        } else {
            "written"
        };
        let contents = selected.as_deref().unwrap_or(&arguments.content);
        write_file_atomically(context, &path, contents.as_bytes(), NAME).await?;
        Ok(ToolOutput::new(format!(
            "File '{}' was {result} successfully.",
            arguments.path
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use nonius_permission::{PermissionAction, PermissionRequest};
    use nonius_protocol::{op::Approval, NoniusError};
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
            nonius_permission::PermissionOutcome::Allowed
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
    async fn writes_only_approved_hunks_and_rejects_a_changed_source() {
        struct ApproveHunks(Option<std::path::PathBuf>);

        #[async_trait]
        impl crate::ToolApprovalHandler for ApproveHunks {
            async fn request_approval(
                &self,
                _request: &PermissionRequest,
                _reason: &str,
                diff: Option<&str>,
            ) -> Result<Approval> {
                assert_eq!(diff.unwrap().matches("\n@@ -").count(), 2);
                if let Some(path) = &self.0 {
                    fs::write(path, "changed while waiting").unwrap();
                }
                Ok(Approval::AllowHunks(vec![1]))
            }
        }

        let temp = TempDir::new();
        let path = temp.path().join("notes.txt");
        let middle = "context\n".repeat(8);
        let before = format!("first\n{middle}last");
        let after = format!("changed\n{middle}updated");
        let arguments = json!({"path": "notes.txt", "content": after});
        fs::write(&path, &before).unwrap();

        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(ApproveHunks(None)));
        WriteTool
            .execute(arguments.clone(), &context)
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("first\n{middle}updated")
        );

        fs::write(&path, &before).unwrap();
        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(ApproveHunks(Some(path.clone()))));
        assert!(WriteTool
            .execute(arguments, &context)
            .await
            .unwrap_err()
            .to_string()
            .contains("file changed"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed while waiting");
    }

    #[tokio::test]
    async fn allow_rejects_changed_existing_and_concurrently_created_files() {
        struct MutateThenAllow(std::path::PathBuf, &'static str);

        #[async_trait]
        impl crate::ToolApprovalHandler for MutateThenAllow {
            async fn request_approval(
                &self,
                _request: &PermissionRequest,
                _reason: &str,
                _diff: Option<&str>,
            ) -> Result<Approval> {
                fs::write(&self.0, self.1).unwrap();
                Ok(Approval::Allow)
            }
        }

        let temp = TempDir::new();
        let existing = temp.path().join("existing.txt");
        fs::write(&existing, "before").unwrap();
        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(MutateThenAllow(
                existing.clone(),
                "concurrent edit",
            )));
        let error = WriteTool
            .execute(
                json!({"path": "existing.txt", "content": "overwrite"}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("file changed"));
        assert_eq!(fs::read_to_string(&existing).unwrap(), "concurrent edit");

        let created = temp.path().join("new.txt");
        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(MutateThenAllow(
                created.clone(),
                "concurrent create",
            )));
        let error = WriteTool
            .execute(json!({"path": "new.txt", "content": "overwrite"}), &context)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("file changed"));
        assert_eq!(fs::read_to_string(&created).unwrap(), "concurrent create");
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
        assert!(matches!(error, NoniusError::Cancelled));
        assert!(!temp.path().join("cancelled.txt").exists());
    }

    #[tokio::test]
    async fn binary_write_rejects_concurrent_mutation_and_preserves_bytes() {
        struct MutateBinaryBeforeAllow(std::path::PathBuf);

        #[async_trait]
        impl crate::ToolApprovalHandler for MutateBinaryBeforeAllow {
            async fn request_approval(
                &self,
                _request: &PermissionRequest,
                _reason: &str,
                _diff: Option<&str>,
            ) -> Result<Approval> {
                fs::write(&self.0, [0xFF, 0xFE, 0x00, 0x42]).unwrap();
                Ok(Approval::Allow)
            }
        }

        let temp = TempDir::new();
        let target = temp.path().join("blob.bin");
        fs::write(&target, [0xFF, 0xFE, 0x00, 0x01]).unwrap();
        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(MutateBinaryBeforeAllow(target.clone())));

        let err = WriteTool
            .execute(
                json!({"path": "blob.bin", "content": "replacement"}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("file changed during diff approval"),
            "unexpected error: {err}"
        );
        assert_eq!(fs::read(&target).unwrap(), vec![0xFF, 0xFE, 0x00, 0x42]);
    }
}
