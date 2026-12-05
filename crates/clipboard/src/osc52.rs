//! OSC 52 terminal clipboard policy and bounded encoder.

use base64::{engine::general_purpose::STANDARD, Engine};
use std::{collections::HashMap, io::Write};

const MAX_OSC52_BYTES: usize = 100_000;

pub fn is_allowed(environment: &HashMap<String, String>, always: bool) -> bool {
    if always {
        return true;
    }

    if environment
        .get("WT_SESSION")
        .is_some_and(|value| !value.trim().is_empty())
    {
        return true;
    }

    let program = environment
        .get("TERM_PROGRAM")
        .map(|value| value.to_ascii_lowercase());
    if program
        .as_deref()
        .is_some_and(|value| ["iterm.app", "wezterm", "ghostty", "vscode"].contains(&value))
    {
        return true;
    }

    environment
        .get("TERM")
        .map(|value| value.to_ascii_lowercase())
        .is_some_and(|term| {
            ["kitty", "alacritty", "foot"]
                .iter()
                .any(|supported| term == *supported || term.starts_with(&format!("{supported}-")))
        })
}

pub fn write_osc52(
    output: &mut impl Write,
    text: &str,
    tmux_passthrough: bool,
) -> Result<bool, std::io::Error> {
    let mut end = text.len().min(MAX_OSC52_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let truncated = end < text.len();
    let encoded = STANDARD.encode(&text.as_bytes()[..end]);
    if tmux_passthrough {
        write!(output, "\x1bPtmux;\x1b\x1b]52;c;{encoded}\x07\x1b\\")?;
    } else {
        write!(output, "\x1b]52;c;{encoded}\x07")?;
    }
    output.flush()?;
    Ok(truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(entries: &[(&str, &str)]) -> HashMap<String, String> {
        entries
            .iter()
            .map(|(key, value)| ((*key).into(), (*value).into()))
            .collect()
    }

    #[test]
    fn allowlist_accepts_known_terminals_and_rejects_vte() {
        assert!(is_allowed(&env(&[("TERM_PROGRAM", "WezTerm")]), false));
        assert!(is_allowed(&env(&[("TERM", "kitty-direct")]), false));
        assert!(!is_allowed(
            &env(&[
                ("TERM", "xterm-256color"),
                ("TERM_PROGRAM", "gnome-terminal")
            ]),
            false
        ));
        assert!(is_allowed(&HashMap::new(), true));
    }

    #[test]
    fn osc52_payload_is_bounded_and_reports_truncation() {
        let text = format!("{}x", "a".repeat(MAX_OSC52_BYTES));
        let mut output = Vec::new();
        assert!(write_osc52(&mut output, &text, false).unwrap());
        assert!(output.len() < MAX_OSC52_BYTES * 2);
    }

    #[test]
    fn wraps_osc52_in_tmux_passthrough_when_requested() {
        let mut output = Vec::new();
        write_osc52(&mut output, "hello", true).unwrap();
        assert!(String::from_utf8(output)
            .unwrap()
            .starts_with("\x1bPtmux;\x1b\x1b]52;c;"));
    }
}
