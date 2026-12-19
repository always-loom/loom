//! Events emitted by a session for frontend display or processing.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_read_tokens: u32,
    pub cache_write_tokens: u32,
}

impl TokenUsage {
    pub fn total(&self) -> u32 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn merge(&mut self, other: &TokenUsage) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    Completed,
    Interrupted,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SubagentState {
    Running,
    Tool { name: String },
    Completed,
    Failed,
    Cancelled,
}

impl std::fmt::Display for SubagentState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running => f.write_str("running"),
            Self::Tool { name } => write!(f, "running {name}"),
            Self::Completed => f.write_str("completed"),
            Self::Failed => f.write_str("failed"),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    TurnStarted {
        turn_id: u64,
    },
    TextDelta {
        turn_id: u64,
        text: String,
    },
    SubagentProgress {
        turn_id: u64,
        id: String,
        description: String,
        state: SubagentState,
    },
    ToolCallBegin {
        turn_id: u64,
        call_id: String,
        name: String,
    },
    ToolCallEnd {
        turn_id: u64,
        call_id: String,
        ok: bool,
    },
    /// Output from a tool invoked directly by a slash command, outside the model turn.
    ToolOutput {
        turn_id: u64,
        call_id: String,
        text: String,
        truncated: bool,
    },
    ApprovalRequested {
        call_id: String,
        tool: String,
        summary: String,
        /// Unified diff preview for file mutations, when one is available.
        #[serde(default)]
        diff: Option<String>,
    },
    /// Interactive multiple-choice question from `ask_question`; the frontend replies with `Op::QuestionResponse`.
    QuestionRequested {
        call_id: String,
        question: String,
        options: Vec<String>,
        #[serde(default)]
        allow_custom: bool,
    },
    Usage {
        turn_id: u64,
        usage: TokenUsage,
    },
    ProviderFallback {
        turn_id: u64,
        from_model: String,
        to_model: String,
        provider: String,
    },
    Error {
        message: String,
    },
    TurnFinished {
        turn_id: u64,
        reason: FinishReason,
    },
    /// Result of one `Op::StartMcp` request; not part of a model turn.
    McpStartFinished {
        ok: bool,
    },
    /// Result of one `Op::Compact` request.
    Compacted {
        before: usize,
        after: usize,
    },
    ShutdownComplete,
}
