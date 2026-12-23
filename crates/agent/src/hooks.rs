//! Port from the agent loop to the orchestration hook runner.
//!
//! `agent` must not depend on the orchestration layer, so it defines a tiny
//! observer trait; `core` implements it with `nonius_hooks::HookRunner`.

use async_trait::async_trait;
use nonius_protocol::Result;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// One hook invocation built by the agent loop.
pub struct HookRequest<'a> {
    /// `session_start`, `before_tool`, `after_tool`, or `on_message`.
    pub event: &'a str,
    pub session_id: &'a str,
    pub turn_id: u64,
    pub tool: Option<&'a str>,
    pub input: Option<&'a Value>,
    pub result: Option<&'a str>,
    pub is_error: Option<bool>,
    pub message: Option<&'a str>,
}

impl<'a> HookRequest<'a> {
    pub fn new(event: &'a str, session_id: &'a str, turn_id: u64) -> Self {
        Self {
            event,
            session_id,
            turn_id,
            tool: None,
            input: None,
            result: None,
            is_error: None,
            message: None,
        }
    }

    pub fn tool(mut self, tool: &'a str) -> Self {
        self.tool = Some(tool);
        self
    }

    pub fn input(mut self, input: &'a Value) -> Self {
        self.input = Some(input);
        self
    }

    pub fn result(mut self, result: &'a str, is_error: bool) -> Self {
        self.result = Some(result);
        self.is_error = Some(is_error);
        self
    }

    pub fn message(mut self, message: &'a str) -> Self {
        self.message = Some(message);
        self
    }
}

/// Outcome of dispatching hooks; a denial only exists for `before_tool`.
#[derive(Debug, Default)]
pub struct HookOutcome {
    pub denial: Option<String>,
    pub failures: Vec<String>,
}

#[async_trait]
pub trait HookObserver: Send + Sync {
    async fn dispatch(
        &self,
        request: &HookRequest<'_>,
        cancel: &CancellationToken,
    ) -> Result<HookOutcome>;
}
