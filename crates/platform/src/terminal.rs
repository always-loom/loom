//! Detect terminal and connection context from injected environment values.

use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TerminalInfo {
    pub program: Option<String>,
    pub term: Option<String>,
    pub is_ssh: bool,
    pub is_multiplexed: bool,
    pub is_windows_terminal: bool,
    pub supports_color: bool,
}

/// Detect terminal characteristics without reading the process environment directly.
pub fn detect_terminal(env: &BTreeMap<String, String>) -> TerminalInfo {
    let program = non_empty(env, "TERM_PROGRAM");
    let term = non_empty(env, "TERM");
    let is_windows_terminal = env.get("WT_SESSION").is_some_and(|value| !value.is_empty());
    let color_disabled = env.contains_key("NO_COLOR");
    let term_supports_color = term
        .as_deref()
        .is_some_and(|value| value != "dumb" && !value.is_empty());

    TerminalInfo {
        program,
        term,
        is_ssh: non_empty(env, "SSH_CONNECTION").is_some()
            || non_empty(env, "SSH_CLIENT").is_some(),
        is_multiplexed: non_empty(env, "TMUX").is_some() || non_empty(env, "STY").is_some(),
        is_windows_terminal,
        supports_color: !color_disabled && (is_windows_terminal || term_supports_color),
    }
}

fn non_empty(env: &BTreeMap<String, String>, key: &str) -> Option<String> {
    env.get(key).filter(|value| !value.is_empty()).cloned()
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
    fn detects_terminal_and_remote_context() {
        let info = detect_terminal(&env(&[
            ("TERM_PROGRAM", "iTerm.app"),
            ("TERM", "xterm-256color"),
            ("SSH_CONNECTION", "host"),
            ("TMUX", "session"),
        ]));
        assert_eq!(info.program.as_deref(), Some("iTerm.app"));
        assert!(info.is_ssh);
        assert!(info.is_multiplexed);
        assert!(info.supports_color);
    }

    #[test]
    fn windows_terminal_supports_color_but_no_color_disables_it() {
        let info = detect_terminal(&env(&[("WT_SESSION", "session-id")]));
        assert!(info.is_windows_terminal);
        assert!(info.supports_color);

        let disabled = detect_terminal(&env(&[("WT_SESSION", "session-id"), ("NO_COLOR", "")]));
        assert!(!disabled.supports_color);
    }

    #[test]
    fn empty_and_dumb_terminal_environment_is_not_detected_as_capable() {
        let info = detect_terminal(&env(&[("TERM", "dumb"), ("SSH_CLIENT", "")]));
        assert!(!info.is_ssh);
        assert!(!info.supports_color);
    }
}
