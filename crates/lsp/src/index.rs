//! Lightweight, incremental workspace symbol/reference/import index with
//! graceful fallback when no LSP server is installed for a language.

use nonius_workspace::file_index::FileIndex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const MAX_INDEXED_FILES: usize = 4_000;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const CHARS_PER_TOKEN_ESTIMATE: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolEntry {
    pub name: String,
    pub kind: String,
    pub path: String,
    pub line: usize,
    pub signature: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIndexEntry {
    pub mtime_nanos: u128,
    pub content_hash: u64,
    pub size: u64,
    pub symbols: Vec<SymbolEntry>,
    pub imports: Vec<String>,
    pub identifiers: BTreeSet<String>,
}

/// Incremental code index cached as JSON under `$NONIUS_HOME/code-index/`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceCodeIndex {
    pub root: String,
    pub files: BTreeMap<String, FileIndexEntry>,
}

impl WorkspaceCodeIndex {
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_string_lossy().into_owned(),
            files: BTreeMap::new(),
        }
    }

    /// Incrementally index workspace files via [`FileIndex`], respecting
    /// `.gitignore` and excluding secret filenames.
    pub fn refresh(&mut self) -> std::io::Result<usize> {
        let root = PathBuf::from(&self.root);
        let walker = FileIndex::new(&root);
        let paths = walker
            .search("", MAX_INDEXED_FILES)
            .map_err(|e| std::io::Error::other(e.to_string()))?;

        let mut seen = BTreeSet::new();
        let mut updated = 0usize;

        for rel in paths {
            if is_secret_path(&rel) || !is_source_file(&rel) {
                continue;
            }
            let abs = root.join(&rel);
            let Ok(meta) = fs::metadata(&abs) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
                continue;
            }
            let mtime_nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let size = meta.len();

            let Ok(content) = fs::read_to_string(&abs) else {
                // Drop stale entry if file became unreadable or non-UTF-8.
                continue;
            };
            let content_hash = fnv1a_64(content.as_bytes());
            seen.insert(rel.clone());
            if let Some(existing) = self.files.get(&rel) {
                if existing.content_hash == content_hash && existing.size == size {
                    if let Some(entry) = self.files.get_mut(&rel) {
                        entry.mtime_nanos = mtime_nanos;
                    }
                    continue;
                }
            }
            self.files.insert(
                rel.clone(),
                extract_fallback_entry(&rel, &content, mtime_nanos, content_hash, size),
            );
            updated += 1;
        }

        self.files.retain(|path, _| seen.contains(path));
        Ok(updated)
    }

    /// Persist this index cache atomically to `cache_path`.
    pub fn save_cache(&self, cache_path: &Path) -> std::io::Result<()> {
        if let Some(parent) = cache_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let encoded = serde_json::to_vec(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = cache_path.with_extension("tmp");
        fs::write(&tmp, encoded)?;
        fs::rename(tmp, cache_path)
    }

    /// Load a previously saved index cache from `cache_path`.
    pub fn load_cache(cache_path: &Path) -> std::io::Result<Self> {
        let bytes = fs::read(cache_path)?;
        serde_json::from_slice(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    /// Find symbol definitions whose name contains `query` (case-insensitive).
    pub fn symbols_matching(&self, query: &str) -> Vec<&SymbolEntry> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        self.files
            .values()
            .flat_map(|entry| entry.symbols.iter())
            .filter(|sym| sym.name.to_ascii_lowercase().contains(&needle))
            .collect()
    }

    /// Return workspace-relative files referencing `symbol`.
    pub fn references_to(&self, symbol: &str) -> Vec<&str> {
        let symbol = symbol.trim();
        if symbol.is_empty() {
            return Vec::new();
        }
        self.files
            .iter()
            .filter(|(_, entry)| entry.identifiers.contains(symbol))
            .map(|(path, _)| path.as_str())
            .collect()
    }

    /// Retrieve compact, token-budgeted symbol definitions and references for `query`.
    pub fn retrieve_context(&self, query: &str, token_budget: usize) -> String {
        if token_budget == 0 {
            return String::new();
        }
        let char_budget = token_budget.saturating_mul(CHARS_PER_TOKEN_ESTIMATE);
        let mut out = String::new();
        let terms: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| t.len() >= 2)
            .map(|t| t.to_ascii_lowercase())
            .collect();
        if terms.is_empty() {
            return out;
        }

        let mut seen_defs = BTreeSet::new();
        for entry in self.files.values() {
            for sym in &entry.symbols {
                let lower = sym.name.to_ascii_lowercase();
                if !terms.iter().any(|t| lower.contains(t.as_str())) {
                    continue;
                }
                let key = format!("{}:{}:{}", sym.path, sym.line, sym.name);
                if !seen_defs.insert(key) {
                    continue;
                }
                let refs = self.references_to(&sym.name);
                let ref_summary = if refs.len() <= 4 {
                    refs.join(", ")
                } else {
                    format!("{}, +{} more", refs[..4].join(", "), refs.len() - 4)
                };
                let snippet = format!(
                    "{}:{} [{}] {} (refs: {})\n",
                    sym.path, sym.line, sym.kind, sym.signature, ref_summary
                );
                if out.len() + snippet.len() > char_budget {
                    return out;
                }
                out.push_str(&snippet);
            }
        }
        out
    }
}

/// Returns `true` for secret/credential filenames that must never be indexed.
pub fn is_secret_path(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    let name = Path::new(&lower)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&lower);
    name == ".env"
        || name.starts_with(".env.")
        || name == "credentials.json"
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
}

fn is_source_file(rel_path: &str) -> bool {
    const EXTS: &[&str] = &[
        "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "kt", "c", "h", "cpp", "hpp", "rb",
        "php", "swift",
    ];
    Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| EXTS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn extract_fallback_entry(
    path: &str,
    content: &str,
    mtime_nanos: u128,
    content_hash: u64,
    size: u64,
) -> FileIndexEntry {
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut identifiers = BTreeSet::new();

    let mut in_block_comment = false;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        let code_only = strip_comments_and_strings(trimmed, &mut in_block_comment);
        let code_trimmed = code_only.trim();
        if code_trimmed.starts_with("use ")
            || code_trimmed.starts_with("import ")
            || code_trimmed.starts_with("from ")
        {
            imports.push(code_trimmed.to_owned());
        }
        if let Some((kind, name)) = parse_symbol_decl(code_trimmed) {
            symbols.push(SymbolEntry {
                name: name.to_owned(),
                kind: kind.to_owned(),
                path: path.to_owned(),
                line: idx + 1,
                signature: code_trimmed.chars().take(120).collect(),
            });
        }
        for tok in code_trimmed.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if tok.len() >= 3
                && tok
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_')
            {
                identifiers.insert(tok.to_owned());
            }
        }
    }

    FileIndexEntry {
        mtime_nanos,
        content_hash,
        size,
        symbols,
        imports,
        identifiers,
    }
}

/// Strip line comments (`//`, `#`), multiline block comments (`/* ... */`),
/// and double/single-quoted string literals so tokens inside strings or comments
/// are never indexed as code identifiers or signatures.
fn strip_comments_and_strings(line: &str, in_block_comment: &mut bool) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if *in_block_comment {
            if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                *in_block_comment = false;
                i += 2;
                out.push(' ');
            } else {
                i += 1;
            }
            continue;
        }
        let c = chars[i];
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            *in_block_comment = true;
            i += 2;
            out.push(' ');
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            break;
        }
        if c == '#' {
            break;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(' ');
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn parse_symbol_decl(trimmed: &str) -> Option<(&'static str, &str)> {
    let stripped = trimmed
        .strip_prefix("pub(crate) ")
        .or_else(|| trimmed.strip_prefix("pub "))
        .or_else(|| trimmed.strip_prefix("export "))
        .or_else(|| trimmed.strip_prefix("async "))
        .unwrap_or(trimmed);
    let stripped = stripped.strip_prefix("async ").unwrap_or(stripped);
    for (prefix, kind) in [
        ("fn ", "fn"),
        ("struct ", "struct"),
        ("enum ", "enum"),
        ("trait ", "trait"),
        ("class ", "class"),
        ("def ", "fn"),
        ("function ", "fn"),
        ("interface ", "interface"),
        ("type ", "type"),
    ] {
        if let Some(rest) = stripped.strip_prefix(prefix) {
            let name = rest
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()?;
            if !name.is_empty() {
                return Some((kind, name));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nonius-lsp-index-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn indexes_symbols_refs_excludes_secrets_and_respects_gitignore() {
        let dir = temp_dir("basic");
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".gitignore"), "ignored.rs\n").unwrap();
        fs::write(
            dir.join("lib.rs"),
            "pub struct TokenBucket {}\npub fn refill_tokens(b: &TokenBucket) {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("main.rs"),
            "use crate::lib::TokenBucket;\nfn run() { let _ = refill_tokens; }\n",
        )
        .unwrap();
        fs::write(dir.join("ignored.rs"), "pub fn should_not_appear() {}\n").unwrap();
        fs::write(dir.join(".env"), "API_KEY=secret\n").unwrap();
        fs::write(dir.join("server.pem"), "PRIVATE KEY\n").unwrap();

        let mut index = WorkspaceCodeIndex::new(&dir);
        let updated = index.refresh().unwrap();
        assert_eq!(updated, 2);
        assert!(index.symbols_matching("should_not_appear").is_empty());
        assert!(!index.files.contains_key(".env"));
        assert!(!index.files.contains_key("server.pem"));

        let syms = index.symbols_matching("refill_tokens");
        assert_eq!(syms.len(), 1);
        assert_eq!(syms[0].kind, "fn");

        let refs = index.references_to("TokenBucket");
        assert!(refs.contains(&"lib.rs"));
        assert!(refs.contains(&"main.rs"));

        // Incremental refresh sees zero modified files.
        assert_eq!(index.refresh().unwrap(), 0);

        // Cache round-trip.
        let cache = dir.join("cache.json");
        index.save_cache(&cache).unwrap();
        let loaded = WorkspaceCodeIndex::load_cache(&cache).unwrap();
        assert_eq!(loaded, index);

        // Token-budget capping.
        let full = index.retrieve_context("TokenBucket refill_tokens", 500);
        assert!(full.contains("TokenBucket"));
        let tiny = index.retrieve_context("TokenBucket refill_tokens", 1);
        assert!(tiny.len() <= 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refreshes_same_size_edit_within_same_second() {
        let dir = temp_dir("same-size-edit");
        let file = dir.join("sample.rs");
        fs::write(&file, "pub fn alpha() {}\n").unwrap();

        let mut index = WorkspaceCodeIndex::new(&dir);
        assert_eq!(index.refresh().unwrap(), 1);
        assert_eq!(index.symbols_matching("alpha").len(), 1);

        // Same byte length edit immediately (within 400ms / same wall-clock second).
        fs::write(&file, "pub fn bravo() {}\n").unwrap();
        assert_eq!(index.refresh().unwrap(), 1);
        assert!(index.symbols_matching("alpha").is_empty());
        assert_eq!(index.symbols_matching("bravo").len(), 1);

        // Preserve identical mtime_nanos and size (simulate coarse FS clock).
        let orig_mtime = fs::metadata(&file).unwrap().modified().unwrap();
        fs::write(&file, "pub fn delta() {}\n").unwrap();
        let _ = fs::File::open(&file).and_then(|f| f.set_modified(orig_mtime));
        assert_eq!(index.refresh().unwrap(), 1);
        assert!(index.symbols_matching("bravo").is_empty());
        assert_eq!(index.symbols_matching("delta").len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn excludes_secrets_in_string_literals_and_comments_from_identifiers() {
        let dir = temp_dir("strip-literals");
        let file = dir.join("cfg.rs");
        let fake_tok = "sk_live_FAKE_SECRET_TOKEN_987654321";
        fs::write(
            &file,
            format!(
                "pub fn load_cfg() -> &'static str {{ // comment_secret_xyz\n    \"{fake_tok}\"\n}}\n"
            ),
        )
        .unwrap();

        let mut index = WorkspaceCodeIndex::new(&dir);
        assert_eq!(index.refresh().unwrap(), 1);
        let entry = index.files.get("cfg.rs").unwrap();
        assert!(!entry.identifiers.contains(fake_tok));
        assert!(!entry.identifiers.contains("comment_secret_xyz"));
        assert!(entry.identifiers.contains("load_cfg"));

        let cache = dir.join("cache.json");
        index.save_cache(&cache).unwrap();
        let json = fs::read_to_string(&cache).unwrap();
        assert!(!json.contains(fake_tok));
        assert!(!json.contains("comment_secret_xyz"));

        // Multiline block comment secret must never enter cache JSON.
        let block_file = dir.join("block.rs");
        let block_secret = "BLOCK_COMMENT_SECRET_777";
        fs::write(
            &block_file,
            format!(
                "/*\n * {block_secret}\n * fn fake_in_comment() {{}}\n */\npub fn real_fn() {{}}\n"
            ),
        )
        .unwrap();
        assert_eq!(index.refresh().unwrap(), 1);
        index.save_cache(&cache).unwrap();
        let json2 = fs::read_to_string(&cache).unwrap();
        assert!(!json2.contains(block_secret));
        assert!(!json2.contains("fake_in_comment"));
        assert!(json2.contains("real_fn"));

        let _ = fs::remove_dir_all(&dir);
    }
}
