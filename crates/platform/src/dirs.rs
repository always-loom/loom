//! Resolusi direktori pengguna dan data loom dari environment yang diinjeksi.

use std::{collections::BTreeMap, path::PathBuf};

use crate::os::Os;

/// Mengembalikan direktori home berdasarkan environment OS yang diberikan.
pub fn home_dir(os: Os, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let variable = match os {
        Os::Linux | Os::Macos => "HOME",
        Os::Windows => "USERPROFILE",
    };
    env.get(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Mengembalikan direktori data loom, dengan `LOOM_HOME` sebagai override.
pub fn loom_home(os: Os, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    env.get("LOOM_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir(os, env).map(|home| home.join(".loom")))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn loom_home_override_precedes_home_and_empty_override_is_ignored() {
        let overridden = env(&[("HOME", "/home/user"), ("LOOM_HOME", "/custom/loom")]);
        assert_eq!(
            loom_home(Os::Linux, &overridden),
            Some("/custom/loom".into())
        );

        let empty_override = env(&[("HOME", "/home/user"), ("LOOM_HOME", "")]);
        assert_eq!(
            loom_home(Os::Linux, &empty_override),
            Some("/home/user/.loom".into())
        );
    }

    #[test]
    fn missing_home_has_no_success_shaped_fallback() {
        assert_eq!(loom_home(Os::Windows, &BTreeMap::new()), None);
    }
}
