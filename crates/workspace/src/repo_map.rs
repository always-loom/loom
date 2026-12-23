//! Lightweight, context-budgeted repository symbol outline.

use crate::ignore::walk;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_SOURCE_BYTES: u64 = 512 * 1024;
const MAX_SCANNED_FILES: usize = 20_000;
const MAX_LINE_CHARS: usize = 120;

/// Limits controlling how large and detailed a generated repo map may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepoMapOptions {
    pub max_bytes: usize,
    pub max_files: usize,
    pub max_symbols_per_file: usize,
}

impl Default for RepoMapOptions {
    fn default() -> Self {
        Self {
            max_bytes: 8192,
            max_files: 40,
            max_symbols_per_file: 12,
        }
    }
}

/// Builds a compact, `.gitignore`-respecting outline of declaration lines
/// across `workspace_root`, strictly capped at `options.max_bytes`.
pub fn build_repo_map(workspace_root: &Path, options: &RepoMapOptions) -> String {
    if options.max_bytes == 0 || options.max_files == 0 || options.max_symbols_per_file == 0 {
        return String::new();
    }

    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for entry in walk(workspace_root).filter_map(std::result::Result::ok) {
        let path = entry.path();
        if !entry.file_type().is_some_and(|kind| kind.is_file()) || !is_source_file(path) {
            continue;
        }
        let rel = path
            .strip_prefix(workspace_root)
            .unwrap_or(path)
            .to_path_buf();
        files.push((rel, path.to_path_buf()));
        if files.len() >= MAX_SCANNED_FILES {
            break;
        }
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));

    let mut out = String::new();
    let mut emitted_files = 0;
    for (rel, path) in files {
        if emitted_files >= options.max_files {
            break;
        }
        let Some(text) = read_source(&path) else {
            continue;
        };
        let symbols = extract_declarations(&text, options.max_symbols_per_file);
        if symbols.is_empty() {
            continue;
        }

        let header = format!("{}\n", rel.display());
        let first_line = format!("  {}\n", symbols[0]);
        if out.len() + header.len() + first_line.len() > options.max_bytes {
            break;
        }
        out.push_str(&header);
        out.push_str(&first_line);
        for symbol in &symbols[1..] {
            let line = format!("  {symbol}\n");
            if out.len() + line.len() > options.max_bytes {
                return out;
            }
            out.push_str(&line);
        }
        emitted_files += 1;
    }

    out
}

fn extract_declarations(text: &str, max_symbols: usize) -> Vec<String> {
    let mut symbols = Vec::new();
    for line in text.lines() {
        if symbols.len() >= max_symbols {
            break;
        }
        let trimmed = line.trim();
        if is_declaration_line(trimmed) {
            let compact = compact_line(trimmed);
            if !compact.is_empty() {
                symbols.push(compact);
            }
        }
    }
    symbols
}

fn is_declaration_line(line: &str) -> bool {
    if line.is_empty()
        || line.starts_with("//")
        || line.starts_with('#')
        || line.starts_with("/*")
        || line.starts_with('*')
    {
        return false;
    }
    let mut rest = line;
    loop {
        if let Some(after) = rest.strip_prefix("pub(") {
            if let Some(end) = after.find(')') {
                rest = after[end + 1..].trim_start();
                continue;
            }
            return false;
        }
        let Some(token) = rest
            .split(|ch: char| ch.is_whitespace() || ch == '(' || ch == '<')
            .next()
        else {
            return false;
        };
        if matches!(
            token,
            "pub"
                | "async"
                | "unsafe"
                | "const"
                | "extern"
                | "export"
                | "default"
                | "static"
                | "abstract"
                | "final"
                | "private"
                | "protected"
                | "public"
        ) {
            rest = rest[token.len()..].trim_start();
            continue;
        }
        return matches!(
            token,
            "fn" | "struct"
                | "enum"
                | "trait"
                | "def"
                | "class"
                | "function"
                | "interface"
                | "func"
                | "type"
                | "mod"
        );
    }
}

fn compact_line(line: &str) -> String {
    let trimmed = line
        .trim_end_matches(['{', '}', ';', ':', ' ', '\t'])
        .trim();
    if trimmed.chars().count() <= MAX_LINE_CHARS {
        trimmed.to_owned()
    } else {
        trimmed.chars().take(MAX_LINE_CHARS).collect()
    }
}

fn is_source_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some(
            "rs" | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "py"
                | "go"
                | "java"
                | "kt"
                | "c"
                | "h"
                | "cpp"
                | "hpp"
                | "cs"
                | "rb"
                | "php"
                | "swift"
                | "lua"
                | "zig"
        )
    )
}

fn read_source(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SOURCE_BYTES {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_SOURCE_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    ((text.len() as u64) <= MAX_SOURCE_BYTES).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nonius-repo-map-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn extracts_rust_and_python_declarations_and_respects_budget() {
        let root = temp_dir("extract");
        std::fs::write(
            root.join("lib.rs"),
            "// fn ignored_comment() {}\n\
             pub struct Config {\n\
                 pub name: String,\n\
             }\n\
             pub enum Mode {\n\
                 Fast,\n\
             }\n\
             pub fn run(cfg: &Config) -> bool {\n\
                 true\n\
             }\n\
             pub(crate) async fn helper() {}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("app.py"),
            "# def ignored(): pass\n\
             class Runner:\n\
                 def execute(self):\n\
                     pass\n",
        )
        .unwrap();
        std::fs::write(root.join(".noniusignore"), "hidden.rs\n").unwrap();
        std::fs::write(root.join("hidden.rs"), "pub fn secret() {}\n").unwrap();

        let map = build_repo_map(&root, &RepoMapOptions::default());
        assert!(map.contains("lib.rs"));
        assert!(map.contains("pub struct Config"));
        assert!(map.contains("pub enum Mode"));
        assert!(map.contains("pub fn run(cfg: &Config) -> bool"));
        assert!(map.contains("pub(crate) async fn helper()"));
        assert!(map.contains("app.py"));
        assert!(map.contains("class Runner"));
        assert!(map.contains("def execute(self)"));
        assert!(!map.contains("ignored_comment"));
        assert!(!map.contains("ignored()"));
        assert!(!map.contains("hidden.rs"));
        assert!(!map.contains("secret"));

        let tight = RepoMapOptions {
            max_bytes: 48,
            max_files: 40,
            max_symbols_per_file: 12,
        };
        let capped = build_repo_map(&root, &tight);
        assert!(capped.len() <= 48, "capped length was {}", capped.len());
        assert!(build_repo_map(
            &root,
            &RepoMapOptions {
                max_bytes: 0,
                ..tight
            }
        )
        .is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }
}
