//! Resolve user and Nonius data directories from injected environment values.

use std::{collections::BTreeMap, path::PathBuf};

use crate::os::Os;

/// Return the home directory based on the provided OS environment.
pub fn home_dir(os: Os, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let variable = match os {
        Os::Linux | Os::Macos => "HOME",
        Os::Windows => "USERPROFILE",
    };
    env.get(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Return the Nonius data directory, using `NONIUS_HOME` as an override.
///
/// Write paths always target this directory (`~/.nonius` by default) and never
/// write into the legacy `~/.nonius` directory.
pub fn nonius_home(os: Os, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    env.get("NONIUS_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir(os, env).map(|home| home.join(".nonius")))
}

/// Return the legacy `~/.loom` directory for manual migration notices only.
pub fn legacy_nonius_home(os: Os, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    home_dir(os, env).map(|home| home.join(".loom"))
}

/// Return the data directory to read from.
///
/// Always uses `NONIUS_HOME` when set, otherwise `~/.nonius`.
/// Legacy `~/.loom` is never read automatically; callers may emit a manual migration hint.
pub fn nonius_home_read(os: Os, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    nonius_home(os, env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn env(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn resolves_home_for_unix_and_windows() {
        let variables = env(&[("HOME", "/home/user"), ("USERPROFILE", r"C:\Users\user")]);

        assert_eq!(home_dir(Os::Linux, &variables), Some("/home/user".into()));
        assert_eq!(home_dir(Os::Macos, &variables), Some("/home/user".into()));
        assert_eq!(
            home_dir(Os::Windows, &variables),
            Some(r"C:\Users\user".into())
        );
    }

    #[test]
    fn nonius_home_override_precedes_home_and_empty_override_is_ignored() {
        let overridden = env(&[("HOME", "/home/user"), ("NONIUS_HOME", "/custom/nonius")]);
        assert_eq!(
            nonius_home(Os::Linux, &overridden),
            Some("/custom/nonius".into())
        );

        let empty_override = env(&[("HOME", "/home/user"), ("NONIUS_HOME", "")]);
        assert_eq!(
            nonius_home(Os::Linux, &empty_override),
            Some("/home/user/.nonius".into())
        );
    }

    #[test]
    fn nonius_home_read_always_uses_primary_and_never_falls_back_to_legacy_loom() {
        let root = std::env::temp_dir().join(format!("nonius-dirs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let legacy = root.join(".loom");
        let primary = root.join(".nonius");
        fs::create_dir_all(&legacy).unwrap();

        let vars = env(&[("HOME", root.to_str().unwrap())]);
        assert_eq!(legacy_nonius_home(Os::Linux, &vars), Some(legacy.clone()));
        assert_eq!(nonius_home_read(Os::Linux, &vars), Some(primary.clone()));
        assert_eq!(nonius_home(Os::Linux, &vars), Some(primary.clone()));

        fs::create_dir_all(&primary).unwrap();
        assert_eq!(nonius_home_read(Os::Linux, &vars), Some(primary.clone()));

        let overridden = env(&[
            ("HOME", root.to_str().unwrap()),
            ("NONIUS_HOME", "/custom/nonius"),
        ]);
        assert_eq!(
            nonius_home_read(Os::Linux, &overridden),
            Some("/custom/nonius".into())
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_home_has_no_success_shaped_fallback() {
        assert_eq!(nonius_home(Os::Windows, &BTreeMap::new()), None);
    }
}
