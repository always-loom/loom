//! Op: perintah yang masuk ke sesi (dari TUI, exec, server, ACP, ...).
use crate::attachment::Attachment;
use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    Allow,
    AllowForSession,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Op {
    UserInput(UserInput),
    /// Hentikan turn yang sedang berjalan (Ctrl+C tanpa seleksi) dan kosongkan antrean.
    Interrupt,
    ApprovalDecision {
        call_id: String,
        decision: Approval,
    },
    Shutdown,
}
