//! Install from git/npx/GitHub, pin versions, and maintain a lockfile.
pub mod git;
pub mod lockfile;
pub mod npx;
pub mod uninstall;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use loom_marketplace::{MarketplaceIndex, Source, SourceKind};
use loom_plugin::Plugin;
use loom_protocol::{LoomError, Result};

/// A plugin installed by this tool.
#[derive(Debug, Clone)]
pub struct InstalledPlugin {
    pub name: String,
    pub version: String,
    pub source: String,
    pub revision: Option<String>,
    pub path: PathBuf,
}

/// Install `spec`, where spec is a plugin name in a marketplace, a git URL,
/// an `npx:` package, a `path:` source, or a local directory.
///
/// Remote sources require `approve == true`; local paths can be installed without
/// a prompt. The plugin is validated and its manifest name/version is recorded in
/// `<home>/loom.lock`.
pub fn install(spec: &str, home: &Path, approve: bool) -> Result<InstalledPlugin> {
    let source = resolve_source(spec, home)?;
    if source.requires_approval() && !approve {
        return Err(LoomError::Config(format!(
            "installing {} from {} can run code; approve it with --yes",
            spec, source.value
        )));
    }

    let temp = home
        .join(".tmp-install")
        .join(format!("{}-{}", std::process::id(), timestamp()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).map_err(|error| {
        LoomError::Config(format!("could not create install directory: {error}"))
    })?;

    let installed = (|| -> Result<Plugin> {
        match source.kind {
            SourceKind::Path => {
                copy_dir(Path::new(&source.value), &temp)?;
            }
            SourceKind::Git => {
                git::install(&source, &temp)?;
            }
            SourceKind::Npx => {
                npx::install(&source.value, &temp)?;
            }
        }
        Plugin::load(&temp)
    })();

    let plugin = match installed {
        Ok(plugin) => plugin,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&temp);
            return Err(error);
        }
    };

    let destination = home.join("plugins").join(&plugin.manifest.name);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            LoomError::Config(format!(
                "could not create plugin directory {}: {error}",
                parent.display()
            ))
        })?;
    }
    if destination.exists() {
        std::fs::remove_dir_all(&destination).map_err(|error| {
            LoomError::Config(format!(
                "could not replace existing plugin {}: {error}",
                destination.display()
            ))
        })?;
    }
    std::fs::rename(&temp, &destination).map_err(|error| {
        let _ = std::fs::remove_dir_all(&temp);
        LoomError::Config(format!(
            "could not move plugin into {}: {error}",
            destination.display()
        ))
    })?;

    let revision = if source.kind == SourceKind::Git {
        Some(git::revision(&destination)?)
    } else {
        None
    };
    let mut lock = lockfile::Lockfile::load(home)?;
    lock.insert(lockfile::LockedPlugin {
        name: plugin.manifest.name.clone(),
        version: plugin.manifest.version.clone(),
        source: spec.to_string(),
        revision: revision.clone(),
    });
    lock.save(home)?;

    Ok(InstalledPlugin {
        name: plugin.manifest.name,
        version: plugin.manifest.version,
        source: spec.to_string(),
        revision,
        path: destination,
    })
}

/// Read the lockfile and describe installed plugins.
pub fn installed(home: &Path) -> Result<Vec<InstalledPlugin>> {
    let lock = lockfile::Lockfile::load(home)?;
    let mut plugins = Vec::new();
    for entry in lock.plugins.values() {
        plugins.push(InstalledPlugin {
            name: entry.name.clone(),
            version: entry.version.clone(),
            source: entry.source.clone(),
            revision: entry.revision.clone(),
            path: home.join("plugins").join(&entry.name),
        });
    }
    plugins.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(plugins)
}

fn resolve_source(spec: &str, home: &Path) -> Result<Source> {
    if let Some((name, marketplace)) = spec.rsplit_once('@') {
        let looks_like_marketplace = !name.is_empty()
            && !name.starts_with('@')
            && !name.contains('/')
            && !name.contains("://")
            && !Path::new(name).exists();
        if looks_like_marketplace {
            let path = home
                .join("marketplaces")
                .join(format!("{marketplace}.json"));
            if path.exists() {
                let index = MarketplaceIndex::load(&path)?;
                if let Some(plugin) = index.get(name) {
                    return Source::parse(&plugin.source);
                }
            }
        }
    }
    Source::parse(spec)
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn copy_dir(source: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest).map_err(|error| {
        LoomError::Config(format!("could not create {}: {error}", dest.display()))
    })?;
    for entry in std::fs::read_dir(source).map_err(|error| {
        LoomError::Config(format!("could not read {}: {error}", source.display()))
    })? {
        let entry =
            entry.map_err(|error| LoomError::Config(format!("could not read entry: {error}")))?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let target = dest.join(name);
        let file_type = entry
            .file_type()
            .map_err(|error| LoomError::Config(format!("could not stat entry: {error}")))?;
        if file_type.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target).map_err(|error| {
                LoomError::Config(format!(
                    "could not copy {}: {error}",
                    entry.path().display()
                ))
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "loom-installer-test-{}-{}",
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

    fn write_plugin(root: &Path, name: &str, version: &str) -> PathBuf {
        let directory = root.join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("plugin.json"),
            format!(r#"{{"name":"{name}","version":"{version}"}}"#),
        )
        .unwrap();
        directory
    }

    #[test]
    fn installs_a_local_path_and_records_the_lockfile() {
        let temp = TempDir::new();
        let source = write_plugin(&temp.0, "demo", "1.2.3");
        let home = temp.0.join("home");
        let plugin = install(source.to_str().unwrap(), &home, true).unwrap();
        assert_eq!(plugin.name, "demo");
        assert_eq!(plugin.version, "1.2.3");
        assert!(plugin.path.is_dir());
        assert!(home.join("loom.lock").is_file());

        let locked = lockfile::Lockfile::load(&home).unwrap();
        assert_eq!(locked.get("demo").unwrap().version, "1.2.3");
        assert_eq!(installed(&home).unwrap().len(), 1);

        assert!(uninstall::uninstall(&home, "demo").unwrap());
        assert!(!plugin.path.exists());
        assert!(installed(&home).unwrap().is_empty());
    }

    #[test]
    fn remote_sources_require_approval() {
        let temp = TempDir::new();
        let error = install("https://example.com/demo.git", &temp.0, false).unwrap_err();
        assert!(error.to_string().contains("--yes"), "{error}");
    }
}
