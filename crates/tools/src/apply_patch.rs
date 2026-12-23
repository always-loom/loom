//! Apply workspace text patches after validating all operations and before writing.

use crate::{
    ensure_not_cancelled, hash_resolved_file, parse_arguments, read_text_file_with_raw,
    remove_resolved_file, resolve_workspace_existing_path, resolve_write_path, tool_error,
    verify_file_digest, verify_preview_source_bytes, write_file_atomically, Tool, ToolContext,
    ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use nonius_protocol::{NoniusError, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashSet, path::PathBuf};

const NAME: &str = "apply_patch";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchArguments {
    patch: String,
}

#[derive(Debug)]
enum Operation {
    Add { path: String, contents: String },
    Delete { path: String },
    Update { path: String, hunks: Vec<Hunk> },
}

#[derive(Debug, Default)]
struct Hunk {
    old_start: Option<usize>,
    old_lines: Vec<String>,
    new_lines: Vec<String>,
}

struct PreparedOperation {
    path: PathBuf,
    display_path: String,
    is_add: bool,
    before: Option<String>,
    before_raw: Option<Vec<u8>>,
    before_digest: Option<([u8; 32], u64)>,
    contents: Option<String>,
}

pub struct ApplyPatchTool;

#[async_trait]
impl Tool for ApplyPatchTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Apply a unified-style patch to a workspace file.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"patch": {"type": "string"}},
                "required": ["patch"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments: PatchArguments = parse_arguments(NAME, arguments)?;
        ensure_not_cancelled(context)?;
        let operations = parse_patch(&arguments.patch)?;
        let mut seen = HashSet::new();
        let mut prepared = Vec::with_capacity(operations.len());

        for operation in operations {
            ensure_not_cancelled(context)?;
            let (raw_path, target, is_add, before, before_raw, before_digest, contents) =
                match operation {
                    Operation::Add { path, contents } => {
                        let target = resolve_write_path(context, &path, NAME).await?;
                        if tokio::fs::try_exists(&target).await.map_err(|error| {
                            crate::io_error(NAME, "failed to inspect target", error)
                        })? {
                            return Err(tool_error(NAME, format!("file '{path}' already exists")));
                        }
                        (path, target, true, None, None, None, Some(contents))
                    }
                    Operation::Delete { path } => {
                        let target = resolve_workspace_existing_path(context, &path, NAME).await?;
                        // Fail-closed: always fingerprint the existing target even if binary
                        // or oversized so concurrent edits are never deleted (R2-02).
                        let digest = hash_resolved_file(context, &target, NAME).await?;
                        let source = read_text_file_with_raw(context, &target, NAME).await.ok();
                        let (before, before_raw) = match source {
                            Some(source) => (Some(source.text), Some(source.raw)),
                            None => (None, None),
                        };
                        (path, target, false, before, before_raw, Some(digest), None)
                    }
                    Operation::Update { path, hunks } => {
                        let target = resolve_workspace_existing_path(context, &path, NAME).await?;
                        let source = read_text_file_with_raw(context, &target, NAME).await?;
                        let updated = apply_hunks(&source.text, &hunks)?;
                        (
                            path,
                            target,
                            false,
                            Some(source.text),
                            Some(source.raw),
                            None,
                            Some(updated),
                        )
                    }
                };
            if !seen.insert(target.clone()) {
                return Err(tool_error(
                    NAME,
                    format!("patch contains more than one operation for '{raw_path}'"),
                ));
            }
            prepared.push(PreparedOperation {
                path: target,
                display_path: raw_path,
                is_add,
                before,
                before_raw,
                before_digest,
                contents,
            });
        }

        let mut partially_approved = Vec::new();
        for (index, operation) in prepared.iter_mut().enumerate() {
            let selected = context
                .authorize_file_write_preview(
                    NAME,
                    &operation.path,
                    &operation.display_path,
                    Some(operation.before.as_deref().unwrap_or_default()),
                    operation.before_raw.as_deref(),
                    operation.contents.as_deref(),
                )
                .await?;
            if let Some(selected) = selected {
                operation.contents = Some(selected);
                partially_approved.push(index);
            }
        }
        // Revalidate raw preimage bytes for ALL existing-file operations (both
        // full and partial approval, update and delete) before committing any
        // mutation in the patch (N-03 / N-06).
        for operation in &prepared {
            if operation.is_add {
                continue;
            }
            if let Some(raw) = operation.before_raw.as_deref() {
                verify_preview_source_bytes(context, NAME, &operation.path, raw).await?;
            } else {
                let digest = operation
                    .before_digest
                    .ok_or_else(|| tool_error(NAME, "file changed during diff approval"))?;
                verify_file_digest(context, &operation.path, NAME, digest).await?;
            }
        }

        for operation in &prepared {
            ensure_not_cancelled(context)?;
            match &operation.contents {
                Some(contents) if operation.is_add => {
                    write_new_file_exclusively(
                        context,
                        &operation.path,
                        &operation.display_path,
                        contents.as_bytes(),
                    )
                    .await?
                }
                Some(contents) => {
                    write_file_atomically(context, &operation.path, contents.as_bytes(), NAME)
                        .await?
                }
                None => {
                    tokio::select! {
                        _ = context.cancellation().cancelled() => return Err(NoniusError::Cancelled),
                        result = remove_resolved_file(context, &operation.path, NAME) => result?,
                    }
                }
            }
        }
        let detail = if partially_approved.is_empty() {
            String::new()
        } else {
            format!(
                " Applied selected hunks in {} file(s).",
                partially_approved.len()
            )
        };
        Ok(ToolOutput::new(format!(
            "Applied {} patch operation(s) successfully.{detail}",
            prepared.len()
        )))
    }
}

fn parse_patch(patch: &str) -> Result<Vec<Operation>> {
    let lines = patch.lines().collect::<Vec<_>>();
    if lines.first() != Some(&"*** Begin Patch") || lines.last() != Some(&"*** End Patch") {
        return Err(tool_error(
            NAME,
            "patch must start with *** Begin Patch and end with *** End Patch",
        ));
    }
    let mut operations = Vec::new();
    let mut index = 1;
    while index + 1 < lines.len() {
        let header = lines[index];
        if let Some(path) = header.strip_prefix("*** Add File: ") {
            index += 1;
            let mut contents = Vec::new();
            while index + 1 < lines.len() && !lines[index].starts_with("*** ") {
                let Some(line) = lines[index].strip_prefix('+') else {
                    return Err(tool_error(NAME, "new file line must start with '+'"));
                };
                contents.push(line);
                index += 1;
            }
            let contents = if contents.is_empty() {
                String::new()
            } else {
                format!("{}\n", contents.join("\n"))
            };
            operations.push(Operation::Add {
                path: nonempty_path(path)?,
                contents,
            });
        } else if let Some(path) = header.strip_prefix("*** Delete File: ") {
            operations.push(Operation::Delete {
                path: nonempty_path(path)?,
            });
            index += 1;
        } else if let Some(path) = header.strip_prefix("*** Update File: ") {
            index += 1;
            let mut hunks = Vec::new();
            while index + 1 < lines.len() && !lines[index].starts_with("*** ") {
                if !lines[index].starts_with("@@") {
                    return Err(tool_error(NAME, "every update hunk must start with '@@'"));
                }
                let mut hunk = Hunk {
                    old_start: parse_old_start(lines[index]),
                    ..Hunk::default()
                };
                index += 1;
                while index + 1 < lines.len()
                    && !lines[index].starts_with("@@")
                    && !lines[index].starts_with("*** ")
                {
                    let line = lines[index];
                    if line == r"\ No newline at end of file" {
                        index += 1;
                        continue;
                    }
                    let (old, new) = match line.chars().next() {
                        Some(' ') => (Some(&line[1..]), Some(&line[1..])),
                        Some('-') => (Some(&line[1..]), None),
                        Some('+') => (None, Some(&line[1..])),
                        _ => {
                            return Err(tool_error(
                                NAME,
                                format!("hunk line must start with a space, '+' or '-': {line:?}"),
                            ))
                        }
                    };
                    if let Some(old) = old {
                        hunk.old_lines.push(old.to_owned());
                    }
                    if let Some(new) = new {
                        hunk.new_lines.push(new.to_owned());
                    }
                    index += 1;
                }
                if hunk.old_lines.is_empty() && hunk.new_lines.is_empty() {
                    return Err(tool_error(NAME, "patch hunk must not be empty"));
                }
                hunks.push(hunk);
            }
            if hunks.is_empty() {
                return Err(tool_error(
                    NAME,
                    "file update must contain at least one hunk",
                ));
            }
            operations.push(Operation::Update {
                path: nonempty_path(path)?,
                hunks,
            });
        } else {
            return Err(tool_error(NAME, format!("unknown patch header: {header}")));
        }
    }
    if operations.is_empty() {
        return Err(tool_error(NAME, "patch contains no operations"));
    }
    Ok(operations)
}

fn nonempty_path(path: &str) -> Result<String> {
    if path.trim().is_empty() {
        return Err(tool_error(NAME, "patch path must not be empty"));
    }
    Ok(path.to_owned())
}

async fn write_new_file_exclusively(
    context: &ToolContext,
    path: &std::path::Path,
    display_path: &str,
    contents: &[u8],
) -> Result<()> {
    ensure_not_cancelled(context)?;
    let workspace_root = context.workspace_root().to_path_buf();
    let path = path.to_path_buf();
    let display_path = display_path.to_owned();
    let contents = contents.to_vec();
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let relative = path
            .strip_prefix(&workspace_root)
            .map_err(|_| tool_error(NAME, "write path is outside the workspace"))?;
        let parent = relative
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let root =
            cap_std::fs::Dir::open_ambient_dir(&workspace_root, cap_std::ambient_authority())
                .map_err(|error| {
                    crate::io_error(NAME, "failed to open workspace directory", error)
                })?;
        let dir = if parent.as_os_str().is_empty() || parent == std::path::Path::new(".") {
            root
        } else {
            root.open_dir(parent).map_err(|error| {
                crate::io_error(NAME, "failed to open directory within workspace", error)
            })?
        };
        let filename = relative
            .file_name()
            .ok_or_else(|| tool_error(NAME, "file has no name"))?;
        let mut file = match dir.open_with(
            filename,
            cap_std::fs::OpenOptions::new().write(true).create_new(true),
        ) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(tool_error(
                    NAME,
                    format!("file '{display_path}' already exists"),
                ));
            }
            Err(error) => return Err(crate::io_error(NAME, "failed to create new file", error)),
        };
        if let Err(error) = file
            .write_all(&contents)
            .and_then(|()| file.flush())
            .and_then(|()| file.sync_all())
        {
            drop(file);
            let _ = dir.remove_file(filename);
            return Err(crate::io_error(NAME, "failed to write new file", error));
        }
        Ok(())
    })
    .await
    .map_err(|error| tool_error(NAME, format!("file creation task failed: {error}")))?
}

fn parse_old_start(header: &str) -> Option<usize> {
    let range = header
        .split_whitespace()
        .find(|part| part.starts_with('-'))?;
    let start = range
        .strip_prefix('-')?
        .split(',')
        .next()?
        .parse::<usize>()
        .ok()?;
    Some(start.saturating_sub(1))
}

fn apply_hunks(original: &str, hunks: &[Hunk]) -> Result<String> {
    let newline = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let trailing_newline = original.ends_with('\n');
    let mut lines = original
        .split_terminator('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect::<Vec<_>>();
    let mut previous_end = 0;

    for hunk in hunks {
        let start = if hunk.old_lines.is_empty() {
            hunk.old_start.unwrap_or(lines.len()).min(lines.len())
        } else {
            let positions = lines
                .windows(hunk.old_lines.len())
                .enumerate()
                .filter_map(|(index, window)| (window == hunk.old_lines).then_some(index))
                .collect::<Vec<_>>();
            if positions.is_empty() {
                return Err(tool_error(NAME, "hunk context was not found in the file"));
            }
            if positions.len() > 1 {
                return Err(tool_error(
                    NAME,
                    "hunk context matches more than once; add more specific context",
                ));
            }
            positions[0]
        };
        if start < previous_end {
            return Err(tool_error(NAME, "patch hunks overlap or are out of order"));
        }
        let end = start + hunk.old_lines.len();
        lines.splice(start..end, hunk.new_lines.iter().cloned());
        previous_end = start + hunk.new_lines.len();
    }

    let mut updated = lines.join(newline);
    if trailing_newline && !lines.is_empty() {
        updated.push_str(newline);
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        test_support::{context, TempDir},
        Tool,
    };
    use serde_json::json;
    use std::fs;

    #[tokio::test]
    async fn applies_add_update_and_delete_with_crlf_preserved() {
        let temp = TempDir::new();
        fs::write(
            temp.path().join("source.txt"),
            b"\xEF\xBB\xBFone\r\ntwo\r\n",
        )
        .unwrap();
        fs::write(temp.path().join("remove.txt"), "remove me").unwrap();
        let context = context(temp.path());
        let patch = "*** Begin Patch\n\
*** Update File: source.txt\n\
@@ -1,2 +1,2 @@\n\
-one\n\
+first\n\
\x20two\n\
*** Add File: added.txt\n\
+created\n\
*** Delete File: remove.txt\n\
*** End Patch";

        ApplyPatchTool
            .execute(json!({"patch": patch}), &context)
            .await
            .unwrap();

        assert_eq!(
            fs::read(temp.path().join("source.txt")).unwrap(),
            b"first\r\ntwo\r\n"
        );
        assert_eq!(
            fs::read_to_string(temp.path().join("added.txt")).unwrap(),
            "created\n"
        );
        assert!(!temp.path().join("remove.txt").exists());
    }

    #[tokio::test]
    async fn validates_all_operations_before_changing_files() {
        let temp = TempDir::new();
        fs::write(temp.path().join("source.txt"), "before\n").unwrap();
        let context = context(temp.path());
        let patch = "*** Begin Patch\n\
*** Update File: source.txt\n\
@@\n\
-missing\n\
+after\n\
*** Add File: ../outside.txt\n\
+bad\n\
*** End Patch";

        let error = ApplyPatchTool
            .execute(json!({"patch": patch}), &context)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("was not found"));
        assert_eq!(
            fs::read_to_string(temp.path().join("source.txt")).unwrap(),
            "before\n"
        );
    }

    #[tokio::test]
    async fn rejects_ambiguous_hunks_and_duplicate_paths() {
        let temp = TempDir::new();
        fs::write(temp.path().join("source.txt"), "repeat\nrepeat\n").unwrap();
        let context = context(temp.path());
        let ambiguous = "*** Begin Patch\n\
*** Update File: source.txt\n\
@@\n\
-repeat\n\
+changed\n\
*** End Patch";
        assert!(ApplyPatchTool
            .execute(json!({"patch": ambiguous}), &context)
            .await
            .unwrap_err()
            .to_string()
            .contains("more than once"));

        let duplicate_adds = "*** Begin Patch\n\
*** Add File: created.txt\n\
+first\n\
*** Add File: created.txt\n\
+second\n\
*** End Patch";
        assert!(ApplyPatchTool
            .execute(json!({"patch": duplicate_adds}), &context)
            .await
            .unwrap_err()
            .to_string()
            .contains("more than one operation"));
    }

    #[tokio::test]
    async fn add_refuses_to_overwrite_concurrently_created_file() {
        use nonius_permission::PermissionRequest;
        use nonius_protocol::op::Approval;
        use tokio_util::sync::CancellationToken;

        struct CreateFileBeforeApprove(PathBuf);

        #[async_trait]
        impl crate::ToolApprovalHandler for CreateFileBeforeApprove {
            async fn request_approval(
                &self,
                _request: &PermissionRequest,
                _reason: &str,
                _diff: Option<&str>,
            ) -> Result<Approval> {
                fs::write(&self.0, "concurrently created").unwrap();
                Ok(Approval::Allow)
            }
        }

        let temp = TempDir::new();
        let target = temp.path().join("race.txt");
        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(CreateFileBeforeApprove(target.clone())));
        let patch = "*** Begin Patch\n*** Add File: race.txt\n+from patch\n*** End Patch";

        let error = ApplyPatchTool
            .execute(json!({"patch": patch}), &context)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("already exists"),
            "unexpected error: {error}"
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "concurrently created");
    }

    #[tokio::test]
    async fn full_approval_rejects_concurrent_update_and_delete() {
        use nonius_permission::PermissionRequest;
        use nonius_protocol::op::Approval;
        use tokio_util::sync::CancellationToken;

        struct MutateBeforeAllow(PathBuf);

        #[async_trait]
        impl crate::ToolApprovalHandler for MutateBeforeAllow {
            async fn request_approval(
                &self,
                _request: &PermissionRequest,
                _reason: &str,
                _diff: Option<&str>,
            ) -> Result<Approval> {
                fs::write(&self.0, "concurrent edit\n").unwrap();
                Ok(Approval::Allow)
            }
        }

        // Update case
        let temp = TempDir::new();
        let target = temp.path().join("u.txt");
        fs::write(&target, "before\n").unwrap();
        let context = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(MutateBeforeAllow(target.clone())));
        let patch = "*** Begin Patch\n*** Update File: u.txt\n@@\n-before\n+after\n*** End Patch";
        let err = ApplyPatchTool
            .execute(json!({"patch": patch}), &context)
            .await
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("file changed during diff approval"));
        assert_eq!(fs::read_to_string(&target).unwrap(), "concurrent edit\n");

        // Delete case
        let d_target = temp.path().join("d.txt");
        fs::write(&d_target, "before\n").unwrap();
        let d_ctx = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(MutateBeforeAllow(d_target.clone())));
        let del_patch = "*** Begin Patch\n*** Delete File: d.txt\n*** End Patch";
        let err = ApplyPatchTool
            .execute(json!({"patch": del_patch}), &d_ctx)
            .await
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("file changed during diff approval"));
        assert_eq!(fs::read_to_string(&d_target).unwrap(), "concurrent edit\n");
    }

    #[tokio::test]
    async fn binary_delete_rejects_concurrent_mutation_and_preserves_bytes() {
        use nonius_permission::PermissionRequest;
        use nonius_protocol::op::Approval;
        use tokio_util::sync::CancellationToken;

        struct MutateBinaryBeforeAllow(PathBuf);

        #[async_trait]
        impl crate::ToolApprovalHandler for MutateBinaryBeforeAllow {
            async fn request_approval(
                &self,
                _request: &PermissionRequest,
                _reason: &str,
                _diff: Option<&str>,
            ) -> Result<Approval> {
                fs::write(&self.0, [0x80, 0x81, 0xFF, 0x02]).unwrap();
                Ok(Approval::Allow)
            }
        }

        let temp = TempDir::new();
        let target = temp.path().join("blob.bin");
        fs::write(&target, [0x80, 0x81, 0xFF, 0x01]).unwrap();
        let ctx = crate::ToolContext::new(temp.path(), CancellationToken::new())
            .unwrap()
            .with_approval_handler(std::sync::Arc::new(MutateBinaryBeforeAllow(target.clone())));
        let del_patch = "*** Begin Patch\n*** Delete File: blob.bin\n*** End Patch";
        let err = ApplyPatchTool
            .execute(json!({"patch": del_patch}), &ctx)
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("file changed during diff approval"),
            "unexpected error: {err}"
        );
        assert_eq!(fs::read(&target).unwrap(), vec![0x80, 0x81, 0xFF, 0x02]);
    }
}
