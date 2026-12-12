//! Resolve pasted file paths into references without reading their contents.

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

pub fn resolve_pasted_files(
    input: &str,
    workspace_root: &Path,
    style: PathStyle,
) -> Option<Vec<PathBuf>> {
    let literal = Path::new(input.trim());
    let candidates = if literal.is_absolute() && literal.is_file() {
        vec![literal.to_path_buf()]
    } else {
        resolve_dropped(input, style)
    };
    if candidates.is_empty() {
        return None;
    }
    let workspace_root = fs::canonicalize(workspace_root).ok()?;
    let paths = resolve_explicit_file_paths(candidates, &workspace_root)?;
    Some(
        paths
            .into_iter()
            .map(|path| match path.strip_prefix(&workspace_root) {
                Ok(relative) => relative.to_path_buf(),
                Err(_) => path,
            })
            .collect(),
    )
}

/// Resolve an absolute file at the start of a prompt and preserve the rest of the text.
pub fn resolve_leading_file(input: &str, style: PathStyle) -> Option<(PathBuf, &str)> {
    let input = input.trim_start();
    let end = match input.chars().next()? {
        quote @ ('"' | '\'') => input[1..].find(quote)? + 2,
        _ => input.find(char::is_whitespace).unwrap_or(input.len()),
    };
    let (path, rest) = input.split_at(end);
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let [candidate]: [PathBuf; 1] = resolve_dropped(path, style).try_into().ok()?;
    if !candidate.is_absolute() {
        return None;
    }
    let canonical = fs::canonicalize(candidate).ok()?;
    canonical
        .is_file()
        .then_some((canonical, rest.trim_start()))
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
    fn resolves_existing_workspace_files_to_relative_paths() {
        let temp = TempDir::new();
        fs::write(temp.0.join("file name.txt"), "hello").unwrap();
        let paths = resolve_pasted_files(r#""file name.txt""#, &temp.0, PathStyle::Unix).unwrap();
        assert_eq!(paths, [PathBuf::from("file name.txt")]);
    }

    #[test]
    fn resolves_custom_extension_files_as_paste_candidates() {
        let temp = TempDir::new();
        fs::write(temp.0.join("payload.customext"), b"opaque data").unwrap();
        let paths = resolve_pasted_files("payload.customext", &temp.0, PathStyle::Unix).unwrap();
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
    fn resolves_external_pastes_and_preserves_questions() {
        let workspace = TempDir::new();
        let outside = TempDir::new();
        let file = outside.0.join("file name.txt");
        fs::write(&file, "hello").unwrap();
        let path = file.to_str().unwrap();
        let canonical = fs::canonicalize(&file).unwrap();
        let style = loom_platform::os::Os::current().unwrap().path_style();

        assert_eq!(
            resolve_pasted_files(path, &workspace.0, style),
            Some(vec![canonical.clone()])
        );
        assert_eq!(
            resolve_leading_file(&format!("\"{path}\" apa isi file itu"), style),
            Some((canonical, "apa isi file itu"))
        );
        assert!(resolve_pasted_files("inspect this", &workspace.0, style).is_none());
        assert!(resolve_leading_file("/workspace another", style).is_none());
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
