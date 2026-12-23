//! Search workspace text files using regular expressions.

use crate::{
    bounded_output, parse_arguments, path_is_within, resolve_existing_path, tool_error, Tool,
    ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use nonius_protocol::{NoniusError, Result};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    sync::Arc,
};
use walkdir::WalkDir;

const NAME: &str = "grep";
const MAX_PATTERN_BYTES: usize = 4096;
const MAX_LINE_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrepArguments {
    pattern: String,
    #[serde(default = "default_path")]
    path: String,
}

fn default_path() -> String {
    ".".into()
}

pub struct GrepTool;

#[async_trait]
impl Tool for GrepTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Find lines matching a regular expression in workspace text files or in one approved external file.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string", "default": "."}
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments: GrepArguments = parse_arguments(NAME, arguments)?;
        if arguments.pattern.len() > MAX_PATTERN_BYTES {
            return Err(tool_error(
                NAME,
                "pattern exceeds the maximum length of 4096 bytes",
            ));
        }
        let regex = Regex::new(&arguments.pattern)
            .map_err(|error| tool_error(NAME, format!("invalid regular expression: {error}")))?;
        let start = resolve_existing_path(context, &arguments.path, NAME).await?;
        let root = context.workspace_root().to_path_buf();
        let max_bytes = context.max_output_bytes();
        let cancellation = context.cancellation().clone();
        let os = context.os();
        let workspace_dir = Arc::clone(&context.workspace_dir);
        let regex = Arc::new(regex);
        let result = tokio::task::spawn_blocking(move || {
            search_files(
                &root,
                &start,
                workspace_dir,
                regex,
                max_bytes,
                cancellation,
                os,
            )
        });
        tokio::select! {
            _ = context.cancellation().cancelled() => Err(NoniusError::Cancelled),
            result = result => result.map_err(|error| tool_error(NAME, format!("search failed: {error}")))?,
        }
    }
}

fn search_files(
    root: &Path,
    start: &Path,
    workspace_dir: Arc<cap_std::fs::Dir>,
    regex: Arc<Regex>,
    max_bytes: usize,
    cancellation: tokio_util::sync::CancellationToken,
    os: nonius_platform::os::Os,
) -> Result<ToolOutput> {
    let mut output = String::new();
    let mut truncated = false;
    let external_single_file = start.is_file() && !path_is_within(root, start, os);
    let entries: Box<dyn Iterator<Item = Result<PathBuf>>> = if start.is_file() {
        Box::new(std::iter::once(Ok(start.to_path_buf())))
    } else {
        Box::new(
            WalkDir::new(start)
                .follow_links(false)
                .max_open(16)
                .into_iter()
                .filter_entry(|entry| entry.file_name() != ".git" && entry.file_name() != "target")
                .map(|entry| {
                    entry.map(|entry| entry.into_path()).map_err(|error| {
                        tool_error(NAME, format!("failed to traverse workspace: {error}"))
                    })
                }),
        )
    };

    for path in entries {
        if cancellation.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        let path = path?;
        if path.is_dir() {
            continue;
        }
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| crate::io_error(NAME, "failed to inspect file", error))?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        let canonical = std::fs::canonicalize(&path)
            .map_err(|error| crate::io_error(NAME, "failed to access file", error))?;
        if !path_is_within(root, &canonical, os) && !(external_single_file && canonical == start) {
            continue;
        }
        let file = if path_is_within(root, &canonical, os) {
            let relative = canonical.strip_prefix(root).map_err(|error| {
                tool_error(NAME, format!("file path changed during search: {error}"))
            })?;
            workspace_dir
                .open(relative)
                .map(cap_std::fs::File::into_std)
        } else {
            let parent = canonical
                .parent()
                .ok_or_else(|| tool_error(NAME, "external file has no parent directory"))?;
            let name = canonical
                .file_name()
                .ok_or_else(|| tool_error(NAME, "external file has no name"))?;
            cap_std::fs::Dir::open_ambient_dir(parent, cap_std::ambient_authority())
                .and_then(|dir| dir.open(name))
                .map(cap_std::fs::File::into_std)
        }
        .map_err(|error| {
            crate::io_error(NAME, "failed to open file within approved directory", error)
        })?;
        let mut reader = BufReader::new(file);
        let display_path = canonical
            .strip_prefix(root)
            .unwrap_or(&canonical)
            .to_string_lossy()
            .replace('\\', "/");
        let mut line_number = 0;
        loop {
            if cancellation.is_cancelled() {
                return Err(NoniusError::Cancelled);
            }
            let mut line = Vec::new();
            let read = read_line_limited(&mut reader, &mut line, MAX_LINE_BYTES)
                .map_err(|error| crate::io_error(NAME, "failed to read file line", error))?;
            if read == 0 {
                break;
            }
            line_number += 1;
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line =
                String::from_utf8(line).map_err(|_| tool_error(NAME, "file is not valid UTF-8"))?;
            if !regex.is_match(&line) {
                continue;
            }
            let record = format!("{display_path}:{line_number}:{line}\n");
            if !append_limited(&mut output, &record, max_bytes) {
                truncated = true;
                break;
            }
        }
        if truncated {
            break;
        }
    }
    if output.is_empty() && !truncated {
        return Ok(bounded_output("No matches.\n".into(), max_bytes));
    }
    Ok(ToolOutput {
        text: output,
        truncated,
    })
}

fn read_line_limited<R: BufRead>(
    reader: &mut R,
    line: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<usize> {
    line.clear();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(line.len());
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let count = newline.map_or(available.len(), |index| index + 1);
        if line.len().saturating_add(count) > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "line exceeds the 1 MiB limit",
            ));
        }
        line.extend_from_slice(&available[..count]);
        reader.consume(count);
        if newline.is_some() {
            return Ok(line.len());
        }
    }
}

fn append_limited(output: &mut String, text: &str, max_bytes: usize) -> bool {
    let remaining = max_bytes.saturating_sub(output.len());
    if text.len() <= remaining {
        output.push_str(text);
        return true;
    }
    let mut end = remaining.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    output.push_str(&text[..end]);
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use serde_json::json;
    use std::fs;
    use std::time::Duration;

    #[tokio::test]
    async fn finds_regex_matches_and_respects_output_limit() {
        let temp = TempDir::new();
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::write(
            temp.path().join("src/main.rs"),
            "fn main() {}\nfn helper() {}\n",
        )
        .unwrap();
        let context = context(temp.path()).with_limits(35, Duration::from_secs(1));

        let output = GrepTool
            .execute(json!({"pattern": "^fn "}), &context)
            .await
            .unwrap();

        assert!(output.text.contains("src/main.rs:1:fn main()"));
        assert!(output.truncated);
        assert!(output.text.len() <= 35);
    }

    #[tokio::test]
    async fn rejects_invalid_patterns_and_paths_outside_workspace() {
        let temp = TempDir::new();
        let context = context(temp.path());
        let invalid = GrepTool
            .execute(json!({"pattern": "["}), &context)
            .await
            .unwrap_err();
        assert!(invalid.to_string().contains("invalid regular expression"));

        let outside = GrepTool
            .execute(json!({"pattern": "x", "path": "../outside"}), &context)
            .await
            .unwrap_err();
        assert!(outside.to_string().contains(".."));
    }

    #[tokio::test]
    async fn searches_only_the_trusted_external_file() {
        let workspace = TempDir::new();
        let outside = TempDir::new();
        let file = outside.path().join("notes.customext");
        fs::write(&file, "needle here\nother line\n").unwrap();
        let trust = nonius_permission::path_trust::PathTrust::new(workspace.path().join("trust"));
        trust.grant(&file.canonicalize().unwrap()).unwrap();
        let context = context(workspace.path()).with_external_file_trust(Some(trust));

        let output = GrepTool
            .execute(
                json!({"pattern": "needle", "path": file.to_string_lossy()}),
                &context,
            )
            .await
            .unwrap();

        assert!(output.text.contains("needle here"));
        assert!(!output.text.contains("other line"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_to_follow_symlinks_outside_the_workspace() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new();
        let outside = TempDir::new();
        fs::write(outside.path().join("secret.txt"), "private").unwrap();
        symlink(outside.path(), temp.path().join("linked")).unwrap();
        let context = context(temp.path());

        let error = GrepTool
            .execute(json!({"pattern": "private", "path": "linked"}), &context)
            .await
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("path resolves outside the workspace"));
    }
}
