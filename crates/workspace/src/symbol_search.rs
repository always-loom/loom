//! Find identifier declarations and occurrences in source files across repositories.

use crate::ignore::walk;
use nonius_protocol::{NoniusError, Result};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolHit {
    pub path: PathBuf,
    pub line: usize,
    pub declaration: bool,
}

pub fn search(roots: &[PathBuf], name: &str) -> Result<Vec<SymbolHit>> {
    if name.is_empty() || !name.chars().all(is_identifier) {
        return Err(NoniusError::Config(
            "Symbol search needs one identifier.".into(),
        ));
    }
    let mut hits = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut examined = 0;
    'repositories: for root in roots {
        for entry in walk(root).filter_map(std::result::Result::ok) {
            let path = entry.path();
            if !entry.file_type().is_some_and(|kind| kind.is_file()) || !source_file(path) {
                continue;
            }
            if !visited.insert(path.to_owned()) {
                continue;
            }
            examined += 1;
            if examined > 20_000 {
                break 'repositories;
            }
            let Some(text) = read_source(path) else {
                continue;
            };
            for (index, source) in text.lines().enumerate() {
                if let Some(declaration) = classify(source, name) {
                    hits.push(SymbolHit {
                        path: path.to_owned(),
                        line: index + 1,
                        declaration,
                    });
                    if hits.len() >= 500 {
                        break 'repositories;
                    }
                }
            }
        }
    }
    hits.sort_by(|left, right| {
        right
            .declaration
            .cmp(&left.declaration)
            .then_with(|| left.path.cmp(&right.path))
            .then_with(|| left.line.cmp(&right.line))
    });
    Ok(hits)
}

fn classify(line: &str, name: &str) -> Option<bool> {
    let line = line.trim_start();
    if line.starts_with("//") || line.starts_with('#') {
        return None;
    }
    let mut previous = "";
    let mut reference = false;
    for word in line
        .split(|ch| !is_identifier(ch))
        .filter(|word| !word.is_empty())
    {
        if word == name {
            if matches!(
                previous,
                "fn" | "struct"
                    | "enum"
                    | "trait"
                    | "type"
                    | "mod"
                    | "def"
                    | "class"
                    | "function"
                    | "interface"
                    | "func"
                    | "const"
                    | "let"
                    | "var"
                    | "macro_rules"
            ) {
                return Some(true);
            }
            reference = true;
        }
        previous = word;
    }
    reference.then_some(false)
}

fn is_identifier(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '$')
}

fn source_file(path: &Path) -> bool {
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
    const MAX_BYTES: u64 = 512 * 1024;
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text).ok()?;
    ((text.len() as u64) <= MAX_BYTES).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_two_roots_and_respects_ignore_rules() {
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("nonius-symbols-{}-{unique}", std::process::id()));
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join("lib.rs"), "pub fn run_task() {}").unwrap();
        fs::write(second.join("consumer.ts"), "run_task();").unwrap();
        fs::write(second.join(".noniusignore"), "hidden.py\n").unwrap();
        fs::write(second.join("hidden.py"), "def run_task(): pass").unwrap();
        let hits = search(&[first.clone(), second.clone()], "run_task").unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits[0].declaration && hits[0].path.starts_with(first));
        assert!(!hits[1].declaration && hits[1].path.starts_with(second));
    }

    #[test]
    fn distinguishes_declarations_references_and_substrings() {
        assert_eq!(classify("pub async fn handle() {}", "handle"), Some(true));
        assert_eq!(classify("let x = handle();", "handle"), Some(false));
        assert_eq!(classify("handle_event();", "handle"), None);
        assert_eq!(classify("// fn handle() {}", "handle"), None);
    }
}
