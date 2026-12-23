//! Uninstall a plugin and remove its lockfile entry.

use nonius_protocol::{NoniusError, Result};

use crate::lockfile::Lockfile;

/// Remove `~/.nonius/plugins/<name>` and its lock entry.
///
/// Returns `true` when something was removed. A missing plugin is not an error;
/// callers can use the result to print a not-found message.
pub fn uninstall(home: &std::path::Path, name: &str) -> Result<bool> {
    validate_plugin_name(name)?;

    let plugins_dir = home.join("plugins");
    let plugin_dir = plugins_dir.join(name);
    let mut removed = false;
    match std::fs::symlink_metadata(&plugin_dir) {
        Ok(metadata) => {
            let canon_plugins_dir = std::fs::canonicalize(&plugins_dir).map_err(|source| {
                NoniusError::Config(format!(
                    "could not resolve {}: {source}",
                    plugins_dir.display()
                ))
            })?;
            let canon_plugin_dir = std::fs::canonicalize(&plugin_dir).map_err(|source| {
                NoniusError::Config(format!(
                    "could not resolve {}: {source}",
                    plugin_dir.display()
                ))
            })?;
            if !canon_plugin_dir.starts_with(&canon_plugins_dir)
                || canon_plugin_dir == canon_plugins_dir
                || metadata.file_type().is_symlink()
            {
                return Err(NoniusError::Config(format!(
                    "refusing to remove plugin path outside {}: {}",
                    canon_plugins_dir.display(),
                    plugin_dir.display()
                )));
            }
            std::fs::remove_dir_all(&canon_plugin_dir).map_err(|source| {
                NoniusError::Config(format!(
                    "could not remove {}: {source}",
                    plugin_dir.display()
                ))
            })?;
            removed = true;
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(NoniusError::Config(format!(
                "could not inspect {}: {source}",
                plugin_dir.display()
            )));
        }
    }

    let mut lock = Lockfile::load(home)?;
    if lock.remove(name) {
        lock.save(home)?;
        removed = true;
    }
    Ok(removed)
}

fn validate_plugin_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(NoniusError::Config(format!(
            "invalid plugin name: {name:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_home(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "nonius-uninstall-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(dir.join("plugins")).expect("create temp plugins dir");
        dir
    }

    #[test]
    fn rejects_invalid_plugin_names() {
        let home = temp_home("invalid");
        for name in ["", ".", "..", "../foo", "a/b", "a\\b", "foo.bar", "foo bar"] {
            assert!(
                matches!(uninstall(&home, name), Err(NoniusError::Config(_))),
                "expected Err for {name:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escaping_plugins_dir() {
        let home = temp_home("symlink");
        let outside = temp_home("outside");
        let link = home.join("plugins").join("escape-link");
        std::os::unix::fs::symlink(&outside, &link).expect("create symlink");

        assert!(matches!(
            uninstall(&home, "escape-link"),
            Err(NoniusError::Config(_))
        ));
        assert!(outside.exists(), "outside directory must not be removed");

        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn removes_valid_plugin_slug() {
        let home = temp_home("valid");
        let plugin = home.join("plugins").join("my-plugin_1");
        std::fs::create_dir_all(&plugin).expect("create plugin dir");

        let removed = uninstall(&home, "my-plugin_1").expect("valid uninstall");
        assert!(removed);
        assert!(!plugin.exists());

        let _ = std::fs::remove_dir_all(&home);
    }
}
