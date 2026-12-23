//! Verify installed plugins against `nonius.lock`.

use crate::lockfile::Lockfile;
use nonius_protocol::Result;
use std::{
    fs,
    path::{Component, Path},
};

/// Verification result for a single locked plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginVerifyStatus {
    pub name: String,
    pub version: String,
    pub ok: bool,
    pub detail: String,
}

/// Check each locked plugin exists under `<home>/plugins/<name>`, is not a symlink
/// escaping the plugin root, and report recorded revision/integrity metadata.
pub fn verify_installed(home: &Path) -> Result<Vec<PluginVerifyStatus>> {
    let lock = Lockfile::load(home)?;
    let plugins_root = home.join("plugins");
    let canon_root = fs::canonicalize(&plugins_root).ok();
    let mut results = Vec::with_capacity(lock.plugins.len());

    for entry in lock.plugins.values() {
        let mut status = PluginVerifyStatus {
            name: entry.name.clone(),
            version: entry.version.clone(),
            ok: false,
            detail: String::new(),
        };

        if !is_safe_plugin_name(&entry.name) {
            status.detail = "invalid plugin name in lockfile".into();
            results.push(status);
            continue;
        }

        let plugin_path = plugins_root.join(&entry.name);
        let metadata = match fs::symlink_metadata(&plugin_path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                status.detail = format!("missing plugin directory: {}", plugin_path.display());
                results.push(status);
                continue;
            }
            Err(error) => {
                status.detail = format!("could not stat plugin directory: {error}");
                results.push(status);
                continue;
            }
        };

        if metadata.file_type().is_symlink() {
            let escapes = match (&canon_root, fs::canonicalize(&plugin_path)) {
                (Some(root), Ok(target)) => !target.starts_with(root),
                _ => true,
            };
            status.detail = if escapes {
                format!("symlink escapes plugin root: {}", plugin_path.display())
            } else {
                format!(
                    "plugin path must not be a symlink: {}",
                    plugin_path.display()
                )
            };
            results.push(status);
            continue;
        }

        if !metadata.is_dir() {
            status.detail = format!("plugin path is not a directory: {}", plugin_path.display());
            results.push(status);
            continue;
        }

        if !plugin_path.join("plugin.json").is_file() {
            status.detail = format!("missing plugin.json in {}", plugin_path.display());
            results.push(status);
            continue;
        }

        status.ok = true;
        status.detail = match (entry.revision.as_deref(), entry.integrity.as_deref()) {
            (Some(rev), Some(sha)) => format!("ok (rev={rev}, sha256={sha})"),
            (Some(rev), None) => format!("ok (rev={rev}, sha256=none)"),
            (None, Some(sha)) => format!("ok (rev=none, sha256={sha})"),
            (None, None) => "ok (no revision or integrity hash recorded)".into(),
        };
        results.push(status);
    }

    Ok(results)
}

fn is_safe_plugin_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lockfile::LockedPlugin;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "nonius-verify-test-{}-{}",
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
    fn verifies_valid_and_missing_plugins() {
        let temp = TempDir::new();
        let home = temp.0.join("home");
        let valid_dir = home.join("plugins").join("good");
        fs::create_dir_all(&valid_dir).unwrap();
        fs::write(
            valid_dir.join("plugin.json"),
            r#"{"name":"good","version":"1.0.0"}"#,
        )
        .unwrap();

        let mut lock = Lockfile::default();
        lock.insert(LockedPlugin {
            name: "good".into(),
            version: "1.0.0".into(),
            source: "git+https://example.test/good.git#abc".into(),
            revision: Some("0123456789abcdef".into()),
            integrity: None,
        });
        lock.insert(LockedPlugin {
            name: "missing".into(),
            version: "2.0.0".into(),
            source: "npx:missing@2.0.0".into(),
            revision: None,
            integrity: Some("deadbeef".into()),
        });
        lock.save(&home).unwrap();

        let statuses = verify_installed(&home).unwrap();
        assert_eq!(statuses.len(), 2);
        let good = statuses.iter().find(|s| s.name == "good").unwrap();
        let missing = statuses.iter().find(|s| s.name == "missing").unwrap();
        assert!(good.ok, "expected good to pass: {good:?}");
        assert!(good.detail.contains("rev=0123456789abcdef"));
        assert!(!missing.ok, "expected missing to fail: {missing:?}");
        assert!(missing.detail.contains("missing plugin directory"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_plugin_directory() {
        let temp = TempDir::new();
        let home = temp.0.join("home");
        let outside = temp.0.join("outside-plugin");
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join("plugin.json"),
            r#"{"name":"evil","version":"1.0.0"}"#,
        )
        .unwrap();
        let plugins_dir = home.join("plugins");
        fs::create_dir_all(&plugins_dir).unwrap();
        std::os::unix::fs::symlink(&outside, plugins_dir.join("evil")).unwrap();

        let mut lock = Lockfile::default();
        lock.insert(LockedPlugin {
            name: "evil".into(),
            version: "1.0.0".into(),
            source: "path:/outside".into(),
            revision: None,
            integrity: None,
        });
        lock.save(&home).unwrap();

        let statuses = verify_installed(&home).unwrap();
        assert_eq!(statuses.len(), 1);
        assert!(
            !statuses[0].ok,
            "expected symlink to fail: {:?}",
            statuses[0]
        );
        assert!(statuses[0].detail.contains("symlink"));
    }
}
