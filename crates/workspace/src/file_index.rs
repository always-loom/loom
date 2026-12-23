//! Workspace file index for fuzzy searches that respect ignore rules.

use crate::{
    ignore::{is_broad_root, user_home, walk, MAX_WALK_ENTRIES},
    watcher::Invalidation,
};
use nonius_protocol::{NoniusError, Result};
use std::{
    path::{PathBuf, MAIN_SEPARATOR},
    sync::{Arc, Mutex},
};

pub struct FileIndex {
    root: PathBuf,
    broad_root: bool,
    watcher: Mutex<Option<Invalidation>>,
    paths: Mutex<Option<Arc<Vec<String>>>>,
}

impl FileIndex {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let broad_root = is_broad_root(&root, user_home().as_deref());
        Self {
            broad_root,
            watcher: Mutex::new(None),
            root,
            paths: Mutex::new(None),
        }
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<String>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let paths = if query.is_empty() {
            self.cached_paths(true)?
        } else {
            self.cached_paths(false)?
        };
        let mut matches = paths
            .iter()
            .filter_map(|path| fuzzy_score(query, path).map(|score| (score, path)))
            .collect::<Vec<_>>();
        matches.sort_by(|(left_score, left_path), (right_score, right_path)| {
            right_score
                .cmp(left_score)
                .then_with(|| left_path.cmp(right_path))
        });
        Ok(matches
            .into_iter()
            .take(limit)
            .map(|(_, path)| path.clone())
            .collect())
    }

    /// Build the workspace path cache (and start watcher off startup thread).
    pub fn warm(&self) -> Result<()> {
        if !self.broad_root {
            if let Ok(mut guard) = self.watcher.lock() {
                if guard.is_none() {
                    *guard = Invalidation::watch(&self.root).ok();
                }
            }
        }
        self.cached_paths(false).map(|_| ())
    }

    fn cached_paths(&self, force: bool) -> Result<Arc<Vec<String>>> {
        let mut cached = self
            .paths
            .lock()
            .map_err(|_| NoniusError::Internal("workspace file index lock is poisoned".into()))?;
        let dirty = self
            .watcher
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(Invalidation::changed))
            .unwrap_or(true);
        if force || dirty {
            *cached = None;
        }
        if let Some(paths) = cached.as_ref() {
            return Ok(Arc::clone(paths));
        }
        let paths = Arc::new(self.collect_paths()?);
        *cached = Some(Arc::clone(&paths));
        Ok(paths)
    }

    fn collect_paths(&self) -> Result<Vec<String>> {
        let mut paths = Vec::new();
        for result in walk(&self.root) {
            if paths.len() >= MAX_WALK_ENTRIES {
                break;
            }
            let entry = result.map_err(|error| {
                NoniusError::Config(format!("could not index workspace files: {error}"))
            })?;
            if entry.file_type().is_some_and(|kind| kind.is_file()) {
                let relative = entry.path().strip_prefix(&self.root).map_err(|_| {
                    NoniusError::Internal("workspace index returned a path outside its root".into())
                })?;
                paths.push(relative.to_string_lossy().into_owned());
            }
        }
        paths.sort();
        Ok(paths)
    }
}

fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let query = query.to_lowercase().chars().collect::<Vec<_>>();
    if query.is_empty() {
        return Some(0);
    }

    let candidate = candidate.to_lowercase();
    let characters = candidate.chars().collect::<Vec<_>>();
    let mut matched = 0;
    let mut previous_match = None;
    let mut score = 0;

    for (index, character) in characters.iter().enumerate() {
        if fuzzy_char_matches(query[matched], *character) {
            let boundary = index == 0
                || characters.get(index - 1).is_some_and(|previous| {
                    *previous == '/'
                        || *previous == MAIN_SEPARATOR
                        || matches!(*previous, '.' | '_' | '-')
                });
            score += 10;
            if boundary {
                score += 8;
            }
            if previous_match.is_some_and(|previous| previous + 1 == index) {
                score += 8;
            }
            previous_match = Some(index);
            matched += 1;
            if matched == query.len() {
                score -= characters.len() as i32 / 4;
                return Some(score);
            }
        }
    }
    None
}

fn fuzzy_char_matches(query: char, candidate: char) -> bool {
    let query_separator = query == '/' || query == MAIN_SEPARATOR;
    let candidate_separator = candidate == '/' || candidate == MAIN_SEPARATOR;
    (query_separator && candidate_separator) || query == candidate
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "nonius-file-index-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn search_is_fuzzy_ranked_limited_and_case_insensitive() {
        let root = TempDir::new();
        fs::create_dir_all(root.path().join("src")).unwrap();
        fs::write(root.path().join("src").join("app.rs"), "").unwrap();
        fs::write(root.path().join("src").join("application.rs"), "").unwrap();
        fs::write(root.path().join("src").join("lib.rs"), "").unwrap();
        let index = FileIndex::new(root.path());

        let results = index.search("SAP", 2).unwrap();

        assert_eq!(results.len(), 2);
        let app_path = Path::new("src").join("app.rs");
        let application_path = Path::new("src").join("application.rs");
        assert!(Path::new(&results[0]).ends_with(app_path));
        assert!(Path::new(&results[1]).ends_with(application_path));
        assert!(fuzzy_score("src/app", &format!("src{MAIN_SEPARATOR}app.rs")).is_some());
    }

    #[test]
    fn empty_query_refreshes_and_respects_standard_ignore_filters() {
        let root = TempDir::new();
        fs::create_dir_all(root.path().join("src")).unwrap();
        fs::create_dir_all(root.path().join("ignored")).unwrap();
        fs::create_dir_all(root.path().join(".git")).unwrap();
        fs::write(root.path().join(".gitignore"), "ignored/\n").unwrap();
        fs::write(root.path().join("src").join("app.rs"), "").unwrap();
        fs::write(root.path().join("ignored").join("secret.rs"), "").unwrap();
        fs::write(root.path().join(".hidden.rs"), "").unwrap();
        let index = FileIndex::new(root.path());

        let first = index.search("", 10).unwrap();
        fs::write(root.path().join("src").join("new.rs"), "").unwrap();
        let refreshed = index.search("", 10).unwrap();

        assert!(first
            .iter()
            .any(|path| Path::new(path).ends_with(Path::new("src").join("app.rs"))));
        assert!(!first.iter().any(|path| path.contains("secret.rs")));
        assert!(!first.iter().any(|path| path.contains(".hidden.rs")));
        assert!(refreshed
            .iter()
            .any(|path| Path::new(path).ends_with(Path::new("src").join("new.rs"))));
    }

    #[test]
    fn watcher_refreshes_a_cached_query_and_respects_noniusignore() {
        let root = TempDir::new();
        fs::write(root.path().join(".noniusignore"), "private.txt\n").unwrap();
        let index = FileIndex::new(root.path());
        assert!(index.search("visible", 10).unwrap().is_empty());
        fs::write(root.path().join("private.txt"), "").unwrap();
        fs::write(root.path().join("visible.txt"), "").unwrap();
        for _ in 0..100 {
            if index.search("visible", 10).unwrap() == ["visible.txt"] {
                assert!(index.search("private", 10).unwrap().is_empty());
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the index did not discover the new file");
    }

    #[test]
    fn reports_an_error_when_the_workspace_root_disappears() {
        let root = TempDir::new();
        let index = FileIndex::new(root.path());
        fs::remove_dir_all(root.path()).unwrap();

        assert!(index.search("", 10).is_err());
    }
}
