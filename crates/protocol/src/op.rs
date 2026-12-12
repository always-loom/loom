//! Operations submitted to a session (from the TUI, exec, server, ACP, ...).
use crate::attachment::Attachment;
use serde::{Deserialize, Serialize};

/// Label untuk approval pembacaan satu file di luar workspace.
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
    /// Indeks hunk berbasis nol pada diff yang ditampilkan untuk satu operasi.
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
    /// Jalankan satu tool secara langsung tanpa melewati model. `arguments`
    /// adalah JSON object yang sudah di-encode agar `Op` tetap `Eq`.
    RunTool {
        name: String,
        arguments: String,
    },
    /// Nyalakan server MCP yang dikonfigurasi tanpa memulai turn model.
    StartMcp,
    /// Ringkas riwayat percakapan secara manual dan simpan hasilnya ke store.
    Compact,
    Shutdown,
}
