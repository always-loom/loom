//! Resolve paths explicitly supplied as attachments.

use std::path::{Path, PathBuf};

use crate::{AttachmentError, Result};

pub fn resolve_workspace_file(
    workspace_root: impl AsRef<Path>,
    path: impl AsRef<Path>,
) -> Result<PathBuf> {
    let root = std::fs::canonicalize(workspace_root.as_ref()).map_err(|error| {
        AttachmentError::Path(format!(
            "workspace {}: {error}",
            workspace_root.as_ref().display()
        ))
    })?;
    let path = path.as_ref();
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let resolved = std::fs::canonicalize(&candidate)
        .map_err(|error| AttachmentError::Path(format!("{}: {error}", candidate.display())))?;
    if !resolved.starts_with(&root) {
        return Err(AttachmentError::Path(
            "attachments must be files inside the workspace".into(),
        ));
    }
    if !resolved.is_file() {
        return Err(AttachmentError::Path(format!(
            "{} is not a regular file",
            resolved.display()
        )));
    }
    Ok(resolved)
}

pub fn resolve_mentions(text: &str, workspace_root: impl AsRef<Path>) -> Vec<PathBuf> {
    let root = workspace_root.as_ref();
    let mut paths = Vec::new();
    for candidate in mention_paths(text) {
        let path = resolve_workspace_file(root, &candidate).or_else(|_| {
            if !candidate.is_absolute() {
                return Err(AttachmentError::Path(
                    "relative attachments must stay inside the workspace".into(),
                ));
            }
            let path = std::fs::canonicalize(&candidate).map_err(|error| {
                AttachmentError::Path(format!("{}: {error}", candidate.display()))
            })?;
            path.is_file()
                .then_some(path)
                .ok_or_else(|| AttachmentError::Path("attachment is not a regular file".into()))
        });
        if let Ok(path) = path {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

fn mention_paths(text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut cursor = 0;
    while let Some(relative) = text[cursor..].find('@') {
        let start = cursor + relative;
        let previous = text[..start].chars().next_back();
        if previous.is_some_and(|character| {
            character.is_alphanumeric() || matches!(character, '_' | '-' | '.')
        }) {
            cursor = start + 1;
            continue;
        }

        let after_at = start + 1;
        let Some(first) = text[after_at..].chars().next() else {
            break;
        };
        let (candidate, end) = if first == '"' || first == '\'' {
            let content_start = after_at + first.len_utf8();
            if let Some(relative_end) = text[content_start..].find(first) {
                (
                    text[content_start..content_start + relative_end]
                        .replace("\\\"", "\"")
                        .replace("\\'", "'"),
                    content_start + relative_end + first.len_utf8(),
                )
            } else {
                cursor = after_at;
                continue;
            }
        } else {
            let end = text[after_at..]
                .find(|character: char| {
                    character.is_whitespace()
                        || matches!(character, ',' | ';' | '!' | '?' | ')' | ']' | '}')
                })
                .map_or(text.len(), |relative_end| after_at + relative_end);
            (text[after_at..end].to_owned(), end)
        };
        // `@skill:<nama>` adalah mention skill, bukan path file.
        if !candidate.is_empty() && !candidate.starts_with("skill:") {
            paths.push(PathBuf::from(candidate));
        }
        cursor = end.max(after_at);
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("loom-attachments-paths-{id}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn resolves_only_existing_files_inside_the_workspace() {
        let root = temp_dir();
        fs::write(root.join("inside.txt"), "hello").unwrap();
        let outside = root.parent().unwrap().join(format!(
            "loom-attachments-outside-{}",
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&outside, "secret").unwrap();

        assert_eq!(
            resolve_workspace_file(&root, "inside.txt").unwrap(),
            fs::canonicalize(root.join("inside.txt")).unwrap()
        );
        assert!(resolve_workspace_file(&root, &outside).is_err());
        assert!(resolve_workspace_file(&root, "../outside.txt").is_err());

        fs::remove_file(outside).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolves_explicit_absolute_mentions_outside_workspace() {
        let root = temp_dir();
        let external = temp_dir().join("payload.customext");
        fs::write(&external, b"data").unwrap();

        assert_eq!(
            resolve_mentions(&format!("inspect @{}", external.display()), &root),
            [fs::canonicalize(external).unwrap()]
        );
    }

    #[test]
    fn ignores_skill_mentions() {
        assert_eq!(
            mention_paths("use @skill:pdf and @src/main.rs"),
            [PathBuf::from("src/main.rs")]
        );
    }

    #[test]
    fn parses_quoted_mentions_with_spaces_and_ignores_email_addresses() {
        assert_eq!(
            mention_paths(r#"mail a@example.com; see @"docs/my file.pdf" and @src/main.rs."#),
            [
                PathBuf::from("docs/my file.pdf"),
                PathBuf::from("src/main.rs.")
            ]
        );
    }
}
