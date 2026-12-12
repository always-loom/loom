//! Resolve pasted path candidates against the workspace boundary.

use crate::input::sanitize_paste;
use loom_platform::{os::PathStyle, paths::resolve_dropped};
use std::{
    fs,
    path::{Path, PathBuf},
};

const PLACEHOLDER_LINE_LIMIT: usize = 20;
const PLACEHOLDER_CHAR_LIMIT: usize = 2_000;

#[derive(Default)]
pub struct PasteBuffer {
    blocks: Vec<(String, String)>,
}

impl PasteBuffer {
    pub fn display_text(&mut self, text: &str) -> String {
        let text = sanitize_paste(text);
        let lines = text.lines().count().max(1);
        if lines <= PLACEHOLDER_LINE_LIMIT && text.chars().count() <= PLACEHOLDER_CHAR_LIMIT {
            return text;
        }
        let placeholder = format!("[Pasted ~{lines} lines]");
        self.blocks.push((placeholder.clone(), text));
        placeholder
    }

    pub fn expand(&mut self, text: &str) -> String {
        let mut expanded = text.to_owned();
        for (placeholder, original) in self.blocks.drain(..) {
            expanded = expanded.replacen(&placeholder, &original, 1);
        }
        expanded
    }
}

pub fn resolve_workspace_paths(
    input: &str,
    workspace_root: &Path,
    style: PathStyle,
) -> Option<Vec<PathBuf>> {
    let candidates = resolve_dropped(input, style);
    if candidates.is_empty() {
        return None;
    }
    resolve_workspace_file_paths(candidates, workspace_root)
}

pub fn resolve_workspace_file_paths(
    candidates: impl IntoIterator<Item = PathBuf>,
    workspace_root: &Path,
) -> Option<Vec<PathBuf>> {
    let workspace_root = fs::canonicalize(workspace_root).ok()?;
    candidates
        .into_iter()
        .map(|path| {
            let candidate = if path.is_absolute() {
                path
            } else {
                workspace_root.join(path)
            };
            let canonical = fs::canonicalize(candidate).ok()?;
            if !canonical.is_file() || !canonical.starts_with(&workspace_root) {
                return None;
            }
            canonical
                .strip_prefix(&workspace_root)
                .ok()
                .map(Path::to_path_buf)
        })
        .collect()
}

/// Resolve exact file paths supplied by the native clipboard, including paths outside workspace.
pub fn resolve_explicit_file_paths(
    candidates: impl IntoIterator<Item = PathBuf>,
    base: &Path,
) -> Option<Vec<PathBuf>> {
    candidates
        .into_iter()
        .map(|path| {
            let candidate = if path.is_absolute() {
                path
            } else {
                base.join(path)
            };
            let canonical = fs::canonicalize(candidate).ok()?;
            canonical.is_file().then_some(canonical)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("loom-paste-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn resolves_only_existing_files_inside_the_workspace() {
        let temp = TempDir::new();
        fs::write(temp.0.join("file name.txt"), "hello").unwrap();
        let paths =
            resolve_workspace_paths(r#""file name.txt""#, &temp.0, PathStyle::Unix).unwrap();
        assert_eq!(paths, [PathBuf::from("file name.txt")]);
    }

    #[test]
    fn resolves_custom_extension_files_as_paste_candidates() {
        let temp = TempDir::new();
        fs::write(temp.0.join("payload.customext"), b"opaque data").unwrap();
        let paths = resolve_workspace_paths("payload.customext", &temp.0, PathStyle::Unix).unwrap();
        assert_eq!(paths, [PathBuf::from("payload.customext")]);
    }

    #[test]
    fn explicit_clipboard_files_can_come_from_another_workspace() {
        let workspace = TempDir::new();
        let external = TempDir::new();
        let file = external.0.join("outside.customext");
        fs::write(&file, b"opaque").unwrap();
        let paths = resolve_explicit_file_paths([file.clone()], &workspace.0).unwrap();
        assert_eq!(paths, [fs::canonicalize(file).unwrap()]);
    }

    #[test]
    fn rejects_prose_and_paths_outside_the_workspace() {
        let temp = TempDir::new();
        let outside = temp.0.with_extension("outside");
        fs::write(&outside, "secret").unwrap();
        assert!(resolve_workspace_paths("inspect this", &temp.0, PathStyle::Unix).is_none());
        assert!(resolve_workspace_paths(
            outside.to_string_lossy().as_ref(),
            &temp.0,
            PathStyle::Unix
        )
        .is_none());
        let _ = fs::remove_file(outside);
    }

    #[test]
    fn large_pastes_are_shown_as_placeholders_and_expanded_on_submit() {
        let original = (0..21)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut buffer = PasteBuffer::default();
        let visible = buffer.display_text(&original);
        assert_eq!(visible, "[Pasted ~21 lines]");
        assert_eq!(
            buffer.expand(&format!("before {visible} after")),
            format!("before {original} after")
        );
    }

    #[test]
    fn deleting_a_placeholder_drops_its_saved_payload() {
        let mut buffer = PasteBuffer::default();
        let placeholder = buffer.display_text(&"x".repeat(2_001));
        assert_eq!(buffer.expand("ordinary text"), "ordinary text");
        assert!(placeholder.contains("lines"));
    }
}
