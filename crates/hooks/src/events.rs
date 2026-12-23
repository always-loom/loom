//! Hook payloads and reports shared by the runner and its callers.

use nonius_config::HookEvent;
use serde::Serialize;
use serde_json::Value;

/// Input written to a hook command's stdin as JSON.
///
/// The payload is descriptive only: a hook cannot edit the tool input or the
/// conversation. For `before_tool`, a non-zero exit is the only way to block
/// a tool, and the command's stderr (or stdout) becomes the reason.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HookInput {
    pub event: HookEvent,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl HookInput {
    /// Create an input for an event with no tool or message details yet.
    pub fn new(event: HookEvent, session_id: impl Into<String>) -> Self {
        Self {
            event,
            session_id: session_id.into(),
            turn_id: None,
            tool: None,
            input: None,
            result: None,
            is_error: None,
            message: None,
        }
    }

    /// Attach the current turn id.
    pub fn with_turn_id(mut self, turn_id: u64) -> Self {
        self.turn_id = Some(turn_id);
        self
    }

    /// Attach the tool being called (before/after tool events).
    pub fn with_tool(mut self, tool: impl Into<String>) -> Self {
        self.tool = Some(tool.into());
        self
    }

    /// Attach the parsed tool input (before/after tool events).
    pub fn with_input(mut self, input: serde_json::Value) -> Self {
        self.input = Some(input);
        self
    }

    /// Attach the tool result (after tool events).
    pub fn with_result(mut self, result: impl Into<String>, is_error: bool) -> Self {
        self.result = Some(result.into());
        self.is_error = Some(is_error);
        self
    }

    /// Attach assistant text (on_message events).
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

/// Outcome of running the hooks that match one event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookReport {
    /// Set when a `before_tool` hook refused to run; `None` means the turn may continue.
    pub denial: Option<String>,
    /// Non-blocking failures from other hooks (spawn errors, timeouts, non-zero exits).
    pub failures: Vec<String>,
}

impl HookReport {
    /// True when no hook denied the action and none failed.
    pub fn is_clean(&self) -> bool {
        self.denial.is_none() && self.failures.is_empty()
    }
}
