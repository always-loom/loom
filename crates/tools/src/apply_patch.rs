//! Apply workspace text patches after validating all operations and before writing.

use crate::{
    ensure_not_cancelled, parse_arguments, read_text_file, resolve_workspace_existing_path,
    resolve_write_path, tool_error, write_file_atomically, Tool, ToolContext, ToolDefinition,
    ToolOutput,
};
use async_trait::async_trait;
use loom_protocol::{LoomError, Result};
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
    before: Option<String>,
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
            let (raw_path, target, before, contents) = match operation {
                Operation::Add { path, contents } => {
                    let target = resolve_write_path(context, &path, NAME).await?;
                    if tokio::fs::try_exists(&target)
                        .await
                        .map_err(|error| crate::io_error(NAME, "failed to inspect target", error))?
                    {
                        return Err(tool_error(NAME, format!("file '{path}' already exists")));
                    }
                    (path, target, None, Some(contents))
                }
                Operation::Delete { path } => {
                    let target = resolve_workspace_existing_path(context, &path, NAME).await?;
                    if tokio::fs::metadata(&target)
                        .await
                        .map_err(|error| crate::io_error(NAME, "failed to inspect target", error))?
                        .is_dir()
                    {
                        return Err(tool_error(NAME, "patch cannot delete a directory"));
                    }
                    let before = tokio::fs::read(&target)
                        .await
                        .ok()
                        .and_then(|bytes| String::from_utf8(bytes).ok());
                    (path, target, before, None)
                }
                Operation::Update { path, hunks } => {
                    let target = resolve_workspace_existing_path(context, &path, NAME).await?;
                    let original = read_text_file(context, &target, NAME).await?;
                    let updated = apply_hunks(&original, &hunks)?;
                    (path, target, Some(original), Some(updated))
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
                before,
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
                    operation.contents.as_deref(),
                )
                .await?;
            if let Some(selected) = selected {
                operation.contents = Some(selected);
                partially_approved.push(index);
            }
        }
        for index in &partially_approved {
            let operation = &prepared[*index];
            crate::verify_preview_source(
                NAME,
                &operation.path,
                operation.before.as_deref().unwrap_or_default(),
            )
            .await?;
        }

        for operation in &prepared {
            ensure_not_cancelled(context)?;
            match &operation.contents {
                Some(contents) => {
                    write_file_atomically(context, &operation.path, contents.as_bytes(), NAME)
                        .await?
                }
                None => {
                    tokio::select! {
                        _ = context.cancellation().cancelled() => return Err(LoomError::Cancelled),
                        result = tokio::fs::remove_file(&operation.path) => {
                            result.map_err(|error| crate::io_error(NAME, "failed to delete file", error))?
                        }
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
}
