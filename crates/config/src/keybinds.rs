//! Shortcut for submitting prompts from the TUI editor.
use serde::Deserialize;
use std::fmt;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
pub enum SubmitKey {
    #[default]
    #[serde(rename = "enter")]
    Enter,
    #[serde(rename = "ctrl+enter")]
    Control,
    #[serde(rename = "alt+enter")]
    Alt,
    #[serde(rename = "ctrl+shift+enter")]
    ControlShift,
}

impl fmt::Display for SubmitKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Enter => "Enter",
            Self::Control => "Ctrl+Enter",
            Self::Alt => "Alt+Enter",
            Self::ControlShift => "Ctrl+Shift+Enter",
        })
    }
}
