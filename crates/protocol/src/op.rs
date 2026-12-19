//! Operations submitted to a session (from the TUI, exec, server, ACP, ...).
use crate::attachment::Attachment;
use serde::{Deserialize, Serialize};

/// Approval label for reading one file outside the workspace.
pub const EXTERNAL_FILE_APPROVAL: &str = "External file";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInput {
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
}

impl UserInput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            attachments: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    Allow,
    AllowForSession,
    TrustPath,
    /// Zero-based hunk indexes in the diff shown for one operation.
    AllowHunks(Vec<usize>),
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Op {
    UserInput(UserInput),
    /// Stop the current turn (Ctrl+C without a selection) and clear the queue.
    Interrupt,
    ApprovalDecision {
        call_id: String,
        decision: Approval,
    },
    /// User response to an interactive `Event::QuestionRequested`.
    QuestionResponse {
        call_id: String,
        answer: Option<String>,
    },
    /// Run one tool directly, without a model. `arguments` is an encoded JSON
    /// object so `Op` can continue to derive `Eq`.
    RunTool {
        name: String,
        arguments: String,
    },
    /// Start configured MCP servers without starting a model turn.
    StartMcp,
    /// Manually summarize conversation history and save the result to the store.
    Compact,
    Shutdown,
}
