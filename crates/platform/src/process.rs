//! Abstraction for stopping a process tree when an operation is cancelled.

use std::{ffi::OsString, io};

use crate::os::Os;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessId(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KillStrategy {
    UnixProcessGroup,
    WindowsJobObject,
}

impl KillStrategy {
    pub const fn for_os(os: Os) -> Self {
        match os {
            Os::Linux | Os::Macos => Self::UnixProcessGroup,
            Os::Windows => Self::WindowsJobObject,
        }
    }
}

/// OS-specific implementation that stops a process and all of its descendants.
pub trait ProcessTreeKiller {
    fn kill_tree(&self, process_id: ProcessId) -> io::Result<()>;
}

/// Return inherited variables safe for ordinary child processes.
pub fn safe_child_environment(
    os: Os,
    environment: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    safe_child_environment_with_extra(os, environment, &[])
}

/// Return inherited variables safe for child processes plus explicitly
/// authorized variable names (e.g. validated MCP server env keys).
///
/// Never logs values and never dumps the full host environment.
pub fn safe_child_environment_with_extra(
    os: Os,
    environment: impl IntoIterator<Item = (OsString, OsString)>,
    extra_allowed: &[String],
) -> Vec<(OsString, OsString)> {
    let allowed = match os {
        Os::Windows => &[
            "PATH",
            "SYSTEMROOT",
            "WINDIR",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "HOMEDRIVE",
            "HOMEPATH",
            "PATHEXT",
            "COMSPEC",
        ][..],
        Os::Linux | Os::Macos => &[
            "PATH", "HOME", "USER", "LOGNAME", "TMPDIR", "TMP", "TEMP", "TERM", "LANG", "LC_ALL",
            "LC_CTYPE", "TZ",
        ][..],
    };
    environment
        .into_iter()
        .filter(|(key, _)| {
            let key = key.to_string_lossy();
            allowed.iter().any(|candidate| {
                if os == Os::Windows {
                    key.eq_ignore_ascii_case(candidate)
                } else {
                    key == *candidate
                }
            }) || extra_allowed.iter().any(|candidate| {
                if os == Os::Windows {
                    key.eq_ignore_ascii_case(candidate)
                } else {
                    key == *candidate
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_tree_kill_strategy_for_each_supported_os() {
        assert_eq!(
            KillStrategy::for_os(Os::Linux),
            KillStrategy::UnixProcessGroup
        );
        assert_eq!(
            KillStrategy::for_os(Os::Macos),
            KillStrategy::UnixProcessGroup
        );
        assert_eq!(
            KillStrategy::for_os(Os::Windows),
            KillStrategy::WindowsJobObject
        );
    }

    #[test]
    fn filters_credentials_from_child_environment() {
        let environment = vec![
            ("PATH".into(), "/bin".into()),
            ("OPENAI_API_KEY".into(), "secret".into()),
            ("HOME".into(), "/home/user".into()),
        ];
        let safe = safe_child_environment(Os::Linux, environment);
        assert!(safe.iter().any(|(key, _)| key == "PATH"));
        assert!(safe.iter().any(|(key, _)| key == "HOME"));
        assert!(!safe.iter().any(|(key, _)| key == "OPENAI_API_KEY"));
    }

    #[test]
    fn matches_windows_environment_names_without_case() {
        let safe = safe_child_environment(Os::Windows, [("Path".into(), "C:\\Windows".into())]);
        assert_eq!(safe.len(), 1);
    }

    #[test]
    fn authorized_extra_env_is_preserved_while_blocked_vars_are_stripped() {
        let environment = vec![
            ("PATH".into(), "/bin".into()),
            ("MCP_API_TOKEN".into(), "authorized-marker".into()),
            ("OPENAI_API_KEY".into(), "unlisted-secret".into()),
            ("LD_PRELOAD".into(), "/evil.so".into()),
        ];
        let extra = vec!["MCP_API_TOKEN".to_owned()];
        let filtered = safe_child_environment_with_extra(Os::Linux, environment, &extra);
        assert!(filtered.iter().any(|(k, _)| k == "PATH"));
        assert!(filtered
            .iter()
            .any(|(k, v)| k == "MCP_API_TOKEN" && v == "authorized-marker"));
        assert!(!filtered.iter().any(|(k, _)| k == "OPENAI_API_KEY"));
        assert!(!filtered.iter().any(|(k, _)| k == "LD_PRELOAD"));

        let win = safe_child_environment_with_extra(
            Os::Windows,
            [
                ("mcp_api_token".into(), "ok".into()),
                ("AWS_SECRET_ACCESS_KEY".into(), "nope".into()),
            ],
            &extra,
        );
        assert_eq!(win.len(), 1);
        assert!(win[0].0.eq_ignore_ascii_case("MCP_API_TOKEN"));
    }
}
