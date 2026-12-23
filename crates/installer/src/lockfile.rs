//! Lockfile for installed plugins.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use nonius_protocol::{NoniusError, Result};
use serde::{Deserialize, Serialize};

/// Lockfile schema version.
pub const LOCK_VERSION: u32 = 1;

/// One installed plugin recorded in `nonius.lock`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockedPlugin {
    pub name: String,
    pub version: String,
    /// Original install source (marketplace, git, npx, or path).
    pub source: String,
    /// Resolved 40-char commit hash for git installs, when available.
    #[serde(default)]
    pub revision: Option<String>,
    /// SHA-256 hex digest of the downloaded tarball or installed content, when available.
    #[serde(default)]
    pub integrity: Option<String>,
}

/// `~/.nonius/nonius.lock`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Lockfile {
    #[serde(default = "default_lock_version")]
    pub version: u32,
    #[serde(default)]
    pub plugins: BTreeMap<String, LockedPlugin>,
}

fn default_lock_version() -> u32 {
    LOCK_VERSION
}

impl Lockfile {
    /// Load the lockfile, returning an empty lock when it does not exist.
    pub fn load(home: &Path) -> Result<Self> {
        let path = home.join("nonius.lock");
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|source| {
                NoniusError::Config(format!("invalid lockfile {}: {source}", path.display()))
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(NoniusError::Config(format!(
                "could not read lockfile {}: {source}",
                path.display()
            ))),
        }
    }

    /// Write the lockfile, creating the data directory when needed.
    pub fn save(&self, home: &Path) -> Result<()> {
        fs::create_dir_all(home).map_err(|source| {
            NoniusError::Config(format!(
                "could not create plugin directory {}: {source}",
                home.display()
            ))
        })?;
        let text = toml::to_string_pretty(self).map_err(|source| {
            NoniusError::Config(format!("could not serialize lockfile: {source}"))
        })?;
        fs::write(home.join("nonius.lock"), text)
            .map_err(|_| NoniusError::Config("could not write lockfile".into()))?;
        Ok(())
    }

    /// Look up a locked plugin by name.
    pub fn get(&self, name: &str) -> Option<&LockedPlugin> {
        self.plugins.get(name)
    }

    /// Insert or replace a locked plugin.
    pub fn insert(&mut self, plugin: LockedPlugin) {
        self.plugins.insert(plugin.name.clone(), plugin);
    }

    /// Remove a locked plugin, returning whether it was present.
    pub fn remove(&mut self, name: &str) -> bool {
        self.plugins.remove(name).is_some()
    }

    /// Sorted installed names.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.plugins.keys().cloned().collect();
        names.sort_unstable();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn path(&self) -> &Path {
            &self.0
        }

        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "nonius-lockfile-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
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
    fn round_trips_a_lockfile() {
        let temp = TempDir::new();
        let mut lock = Lockfile::default();
        lock.insert(LockedPlugin {
            name: "demo".into(),
            version: "1.0.0".into(),
            source: "npx:demo@1.0.0".into(),
            revision: None,
            integrity: Some("abc123".into()),
        });
        lock.save(temp.path()).unwrap();
        let mut loaded = Lockfile::load(temp.path()).unwrap();
        assert_eq!(loaded.get("demo").unwrap().version, "1.0.0");
        assert_eq!(
            loaded.get("demo").unwrap().integrity.as_deref(),
            Some("abc123")
        );
        assert!(loaded.remove("demo"));
        assert!(loaded.get("demo").is_none());
    }

    #[test]
    fn loads_legacy_lockfile_without_integrity() {
        let legacy = r#"
version = 1

[plugins.demo]
name = "demo"
version = "1.0.0"
source = "npx:demo@1.0.0"
"#;
        let loaded: Lockfile = toml::from_str(legacy).unwrap();
        assert_eq!(loaded.get("demo").unwrap().integrity, None);
    }
}
