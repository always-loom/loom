//! Uninstall a plugin and remove its lockfile entry.

use loom_protocol::{LoomError, Result};

use crate::lockfile::Lockfile;

/// Remove `~/.loom/plugins/<name>` and its lock entry.
///
/// Returns `true` when something was removed. A missing plugin is not an error;
/// callers can use the result to print a not-found message.
pub fn uninstall(home: &std::path::Path, name: &str) -> Result<bool> {
    let plugin_dir = home.join("plugins").join(name);
    let mut removed = false;
    if plugin_dir.exists() {
        std::fs::remove_dir_all(&plugin_dir).map_err(|source| {
            LoomError::Config(format!(
                "could not remove {}: {source}",
                plugin_dir.display()
            ))
        })?;
        removed = true;
    }

    let mut lock = Lockfile::load(home)?;
    if lock.remove(name) {
        lock.save(home)?;
        removed = true;
    }
    Ok(removed)
}
