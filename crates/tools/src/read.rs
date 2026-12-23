//! Workspace text-file reader with output limits and cancellation support.

use crate::{
    ensure_not_cancelled, parse_arguments, resolve_existing_path, tool_error, Tool, ToolContext,
    ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use nonius_protocol::{NoniusError, Result};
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
            description:
                "Read a UTF-8 file. An absolute path to a file outside the workspace requires approval."
                    .into(),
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

        let file = context.open_resolved_file(&path, NAME).await?;
        let file = tokio::fs::File::from_std(file);
        let read_limit = context.max_output_bytes().saturating_add(5) as u64;
        let mut bytes = Vec::new();
        let mut limited_reader = file.take(read_limit);
        tokio::select! {
            _ = context.cancellation().cancelled() => return Err(NoniusError::Cancelled),
            result = limited_reader.read_to_end(&mut bytes) => {
                result.map_err(|error| crate::io_error(NAME, "failed to read file", error))?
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
                Err(_) => return Err(tool_error(NAME, "file is not valid UTF-8")),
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
    async fn external_reads_require_approval_and_only_trust_the_selected_file() {
        use crate::ToolApprovalHandler;
        use nonius_permission::{path_trust::PathTrust, PermissionRequest};
        use nonius_protocol::op::{Approval, EXTERNAL_FILE_APPROVAL};
        use std::sync::Arc;

        struct Decide(Approval);

        #[async_trait]
        impl ToolApprovalHandler for Decide {
            async fn request_approval(
                &self,
                request: &PermissionRequest,
                _reason: &str,
                _diff: Option<&str>,
            ) -> Result<Approval> {
                assert_eq!(request.tool, EXTERNAL_FILE_APPROVAL);
                Ok(self.0.clone())
            }
        }

        let workspace = TempDir::new();
        let outside = TempDir::new();
        let file = outside.path().join("payload.customext");
        let neighbor = outside.path().join("neighbor.txt");
        fs::write(&file, "approved content").unwrap();
        fs::write(&neighbor, "private").unwrap();
        let trust_dir = workspace.path().join("trust");
        let trust = PathTrust::new(trust_dir.clone());
        let base = context(workspace.path()).with_external_file_trust(Some(trust));
        let args = json!({"path": file});

        for decision in [
            Approval::Deny,
            Approval::AllowHunks(vec![0]),
            Approval::Allow,
            Approval::TrustPath,
        ] {
            let interactive = base
                .clone()
                .with_approval_handler(Arc::new(Decide(decision.clone())));
            assert!(ReadTool.execute(args.clone(), &base).await.is_err());
            let result = ReadTool.execute(args.clone(), &interactive).await;
            if matches!(decision, Approval::Deny | Approval::AllowHunks(_)) {
                assert!(result.unwrap_err().to_string().contains("access denied"));
            } else {
                assert_eq!(result.unwrap().text, "approved content");
            }
        }

        let reopened =
            context(workspace.path()).with_external_file_trust(Some(PathTrust::new(trust_dir)));
        assert_eq!(
            ReadTool.execute(args, &reopened).await.unwrap().text,
            "approved content"
        );
        assert!(ReadTool
            .execute(json!({"path": neighbor}), &reopened)
            .await
            .is_err());
        assert!(
            crate::resolve_workspace_existing_path(&reopened, file.to_str().unwrap(), "edit")
                .await
                .is_err()
        );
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
        assert!(matches!(error, NoniusError::Cancelled));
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
            .contains("path resolves outside the workspace"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_symlink_swap_after_path_resolution() {
        use std::os::unix::fs::symlink;

        let workspace = TempDir::new();
        let outside = TempDir::new();
        let selected = workspace.path().join("selected.txt");
        let secret = outside.path().join("secret.txt");
        fs::write(&selected, "safe").unwrap();
        fs::write(&secret, "private").unwrap();
        let context = context(workspace.path());

        let resolved = resolve_existing_path(&context, "selected.txt", NAME)
            .await
            .unwrap();
        fs::remove_file(&selected).unwrap();
        symlink(&secret, &selected).unwrap();

        assert!(context.open_resolved_file(&resolved, NAME).await.is_err());
    }
}
