//! Install from git/npx/GitHub, pin versions, and maintain a lockfile.
pub mod git;
pub mod lockfile;
pub mod marketplace;
pub mod npx;
pub mod uninstall;
pub mod verify;

use std::path::{Path, PathBuf};

use nonius_marketplace::{MarketplaceIndex, Source, SourceKind};
use nonius_plugin::Plugin;
use nonius_protocol::{NoniusError, Result};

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
/// `<home>/nonius.lock`.
pub fn install(spec: &str, home: &Path, approve: bool) -> Result<InstalledPlugin> {
    let (source, advertised) = resolve_source(spec, home)?;
    if source.requires_approval() && !approve {
        return Err(NoniusError::Config(format!(
            "installing {} from {} can run code; approve it with --yes",
            spec, source.value
        )));
    }

    let staging_root = home.join(".tmp-install");
    std::fs::create_dir_all(&staging_root).map_err(|error| {
        NoniusError::Config(format!("could not create install directory: {error}"))
    })?;
    let staging = tempfile::tempdir_in(staging_root).map_err(|error| {
        NoniusError::Config(format!("could not create staging directory: {error}"))
    })?;
    let temp = staging.path().join("plugin");
    let (revision, integrity) = match source.kind {
        SourceKind::Path => {
            copy_dir(Path::new(&source.value), &temp)?;
            (None, None)
        }
        SourceKind::Git if advertised.is_some() => {
            (Some(marketplace::install(&source, &temp)?), None)
        }
        SourceKind::Git => (Some(git::install(&source, &temp)?), None),
        SourceKind::Npx => {
            let package = match source.rev.as_deref() {
                Some(version) => format!("{}@{version}", source.value),
                None => source.value.clone(),
            };
            let digest = npx::install(&package, &temp)?;
            (None, Some(digest))
        }
    };
    let plugin = Plugin::load(&temp)?;
    if let Some(advertised) = advertised {
        if (
            plugin.manifest.name.as_str(),
            plugin.manifest.version.as_str(),
        ) != (advertised.name.as_str(), advertised.version.as_str())
        {
            return Err(NoniusError::Config(
                "verified plugin manifest does not match the marketplace name and version".into(),
            ));
        }
    }
    let mut lock = lockfile::Lockfile::load(home)?;

    let destination = home.join("plugins").join(&plugin.manifest.name);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            NoniusError::Config(format!(
                "could not create plugin directory {}: {error}",
                parent.display()
            ))
        })?;
    }
    if destination.exists() {
        std::fs::remove_dir_all(&destination).map_err(|error| {
            NoniusError::Config(format!(
                "could not replace existing plugin {}: {error}",
                destination.display()
            ))
        })?;
    }
    std::fs::rename(&temp, &destination).map_err(|error| {
        NoniusError::Config(format!(
            "could not move plugin into {}: {error}",
            destination.display()
        ))
    })?;

    let logged_integrity = integrity.clone();
    lock.insert(lockfile::LockedPlugin {
        name: plugin.manifest.name.clone(),
        version: plugin.manifest.version.clone(),
        source: spec.to_string(),
        revision: revision.clone(),
        integrity,
    });
    lock.save(home)?;

    if revision.is_some() || logged_integrity.is_some() {
        eprintln!(
            "locked {}@{} (rev={}, sha256={})",
            plugin.manifest.name,
            plugin.manifest.version,
            revision.as_deref().unwrap_or("none"),
            logged_integrity.as_deref().unwrap_or("none"),
        );
    }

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

fn resolve_source(
    spec: &str,
    home: &Path,
) -> Result<(Source, Option<nonius_marketplace::MarketplacePlugin>)> {
    if let Some((name, marketplace)) = spec.rsplit_once('@') {
        let looks_like_marketplace = !name.is_empty()
            && !name.starts_with('@')
            && !name.contains('/')
            && !name.contains("://")
            && !Path::new(name).exists();
        if looks_like_marketplace {
            if let Ok(path) = marketplace::index_path(home, marketplace) {
                if !path.is_file() {
                    return Ok((Source::parse(spec)?, None));
                }
                let index = MarketplaceIndex::load(&path)?;
                if let Some(plugin) = index.get(name) {
                    if let Some(origin) = &index.verified_origin {
                        marketplace::pinned_source(origin)?;
                        return Ok((
                            marketplace::pinned_source(&plugin.source)?,
                            Some(plugin.clone()),
                        ));
                    }
                    return Ok((Source::parse(&plugin.source)?, None));
                }
            }
        }
    }
    Ok((Source::parse(spec)?, None))
}

fn copy_dir(source: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest).map_err(|error| {
        NoniusError::Config(format!("could not create {}: {error}", dest.display()))
    })?;
    for entry in std::fs::read_dir(source).map_err(|error| {
        NoniusError::Config(format!("could not read {}: {error}", source.display()))
    })? {
        let entry =
            entry.map_err(|error| NoniusError::Config(format!("could not read entry: {error}")))?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let target = dest.join(name);
        let file_type = entry
            .file_type()
            .map_err(|error| NoniusError::Config(format!("could not stat entry: {error}")))?;
        if file_type.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target).map_err(|error| {
                NoniusError::Config(format!(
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
                "nonius-installer-test-{}-{}",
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
        assert!(home.join("nonius.lock").is_file());

        let locked = lockfile::Lockfile::load(&home).unwrap();
        assert_eq!(locked.get("demo").unwrap().version, "1.2.3");
        assert_eq!(installed(&home).unwrap().len(), 1);

        assert!(uninstall::uninstall(&home, "demo").unwrap());
        assert!(!plugin.path.exists());
        assert!(installed(&home).unwrap().is_empty());
    }

    #[test]
    fn installs_the_requested_git_revision_instead_of_the_repository_tip() {
        use std::process::Command;

        let temp = TempDir::new();
        let source = write_plugin(&temp.0, "demo", "1.0.0");
        let git = |args: &[&str]| {
            let result = Command::new("git")
                .current_dir(&source)
                .args([
                    "-c",
                    "user.name=Nonius test",
                    "-c",
                    "user.email=nonius@example.test",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            String::from_utf8(result.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "--quiet"]);
        git(&["add", "plugin.json"]);
        git(&["commit", "--quiet", "-m", "first"]);
        let first = git(&["rev-parse", "HEAD"]);
        git(&["branch", "fixture-previous"]);
        write_plugin(&temp.0, "demo", "2.0.0");
        git(&["commit", "--quiet", "-am", "second"]);

        let spec = format!("git+{}#{first}", source.display());
        let home = temp.0.join("home");
        let error = install(&spec, &home, true).unwrap_err();
        assert!(error.to_string().contains("https://"), "{error}");

        let rev_dest = home.join("rev-install");
        let rev = git::install_checked(&source.to_string_lossy(), Some(&first), &rev_dest).unwrap();
        let plugin = Plugin::load(&rev_dest).unwrap();
        assert_eq!(plugin.manifest.version, "1.0.0");
        assert_eq!(rev, first);

        let branch_dest = home.join("branch-install");
        let branch_rev = git::install_checked(
            &source.to_string_lossy(),
            Some("fixture-previous"),
            &branch_dest,
        )
        .unwrap();
        assert_eq!(branch_rev, first);
        assert!(
            !home.join(".tmp-install").exists()
                || fs::read_dir(home.join(".tmp-install"))
                    .unwrap()
                    .next()
                    .is_none()
        );
    }

    #[test]
    fn remote_sources_require_approval() {
        let temp = TempDir::new();
        let error = install("https://example.com/demo.git", &temp.0, false).unwrap_err();
        assert!(error.to_string().contains("--yes"), "{error}");
    }
}
