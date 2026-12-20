#![allow(dead_code)]

use std::collections::HashMap;
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoMapEntry {
    pub path: String,
    pub symbols: Vec<String>,
    pub score: usize,
}

#[derive(Clone, Debug, Default)]
pub struct RepoMapCache {
    fingerprints: HashMap<String, SystemTime>,
    entries: Vec<RepoMapEntry>,
}

impl RepoMapCache {
    pub fn is_stale(&self, current: &HashMap<String, SystemTime>) -> bool {
        self.fingerprints != *current
    }

    pub fn update(&mut self, current: HashMap<String, SystemTime>, entries: Vec<RepoMapEntry>) {
        self.fingerprints = current;
        self.entries = entries;
    }

    pub fn entries(&self) -> &[RepoMapEntry] {
        &self.entries
    }
}

/// Ranks repository map entries by score, boosting files listed in `recently_touched`.
/// Earlier positions in `recently_touched` are treated as more recent and receive a larger boost.
pub fn rank_entries(entries: &[RepoMapEntry], recently_touched: &[&str]) -> Vec<RepoMapEntry> {
    let mut ranked: Vec<RepoMapEntry> = entries
        .iter()
        .cloned()
        .map(|mut entry| {
            if let Some(pos) = recently_touched.iter().position(|p| *p == entry.path) {
                let recency_weight = recently_touched.len() - pos;
                entry.score = entry.score.saturating_add(recency_weight * 10);
            }
            entry
        })
        .collect();
    ranked.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn cache_hit_when_mtimes_unchanged() {
        let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let t2 = SystemTime::UNIX_EPOCH + Duration::from_secs(200);

        let mut initial = HashMap::new();
        initial.insert("src/lib.rs".to_string(), t1);
        initial.insert("src/main.rs".to_string(), t2);

        let entries = vec![RepoMapEntry {
            path: "src/lib.rs".to_string(),
            symbols: vec!["init".to_string()],
            score: 10,
        }];

        let mut cache = RepoMapCache::default();
        assert!(cache.is_stale(&initial));

        cache.update(initial.clone(), entries);
        assert!(!cache.is_stale(&initial));

        let mut modified = initial.clone();
        modified.insert(
            "src/lib.rs".to_string(),
            SystemTime::UNIX_EPOCH + Duration::from_secs(150),
        );
        assert!(cache.is_stale(&modified));

        let mut extra = initial;
        extra.insert("src/new.rs".to_string(), t1);
        assert!(cache.is_stale(&extra));
    }

    #[test]
    fn relevance_ranking_boosts_recently_touched_files() {
        let entries = vec![
            RepoMapEntry {
                path: "src/cold.rs".to_string(),
                symbols: vec!["cold".to_string()],
                score: 5,
            },
            RepoMapEntry {
                path: "src/older.rs".to_string(),
                symbols: vec!["older".to_string()],
                score: 5,
            },
            RepoMapEntry {
                path: "src/recent.rs".to_string(),
                symbols: vec!["recent".to_string()],
                score: 5,
            },
        ];

        let ranked = rank_entries(&entries, &["src/recent.rs", "src/older.rs"]);
        assert_eq!(ranked[0].path, "src/recent.rs");
        assert_eq!(ranked[1].path, "src/older.rs");
        assert_eq!(ranked[2].path, "src/cold.rs");
        assert!(ranked[0].score > ranked[1].score);
        assert!(ranked[1].score > ranked[2].score);
    }
}
