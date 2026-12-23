//! Resolve paths explicitly supplied as attachments.

use nonius_workspace::mentions::file_mentions;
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
    for mention in file_mentions(text) {
        if let Some(path) = resolve_mention(root, &mention.path) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

pub fn remove_file_mentions(text: &str, root: &Path, target: &Path) -> String {
    let mut output = text.to_owned();
    for mention in file_mentions(text).into_iter().rev() {
        if mention.path == target || resolve_mention(root, &mention.path).as_deref() == Some(target)
        {
            output.replace_range(mention.span, "");
        }
    }
    output
}

fn resolve_mention(root: &Path, candidate: &Path) -> Option<PathBuf> {
    resolve_workspace_file(root, candidate).ok().or_else(|| {
        if !candidate.is_absolute() {
            return None;
        }
        let path = std::fs::canonicalize(candidate).ok()?;
        path.is_file().then_some(path)
    })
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
        let path = std::env::temp_dir().join(format!("nonius-attachments-paths-{id}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn resolves_only_existing_files_inside_the_workspace() {
        let root = temp_dir();
        fs::write(root.join("inside.txt"), "hello").unwrap();
        let outside = root.parent().unwrap().join(format!(
            "nonius-attachments-outside-{}",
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
    fn removes_only_the_target_file_mentions() {
        let root = temp_dir();
        let target = root.join("note!.txt");
        let other = root.join("other.txt");
        fs::write(&target, "a").unwrap();
        fs::write(&other, "b").unwrap();
        let target = target.canonicalize().unwrap();
        let text = format!(
            r#"keep @"{}" and @"note!.txt" and @other.txt"#,
            target.display()
        );
        let remaining = remove_file_mentions(&text, &root, &target);
        assert_eq!(
            resolve_mentions(&remaining, &root),
            [other.canonicalize().unwrap()]
        );
        assert_eq!(remaining, "keep  and  and @other.txt");
        fs::remove_dir_all(root).unwrap();
    }
}
