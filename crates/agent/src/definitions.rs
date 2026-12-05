//! Agent configuration and outbound data inspection contract.

use crate::modes::AgentMode;
use async_trait::async_trait;
use loom_models::ModelInfo;
use loom_prompt::OutputStyle;
use loom_protocol::{ChatRequest, LoomError, Result};
use loom_sandbox::SandboxPolicy;
use loom_session::SessionStore;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub type SharedSessionStore = Arc<Mutex<SessionStore>>;

#[derive(Clone, Debug)]
pub struct AgentConfig {
    pub session_id: String,
    pub workspace_root: PathBuf,
    pub model: ModelInfo,
    pub mode: AgentMode,
    pub sandbox_policy: SandboxPolicy,
    pub max_tool_rounds: usize,
    pub compaction_threshold: f32,
    pub preserve_recent_messages: usize,
    pub output_style: OutputStyle,
}

impl AgentConfig {
    pub fn new(
        session_id: impl Into<String>,
        workspace_root: impl AsRef<Path>,
        model: ModelInfo,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            workspace_root: workspace_root.as_ref().to_path_buf(),
            model,
            mode: AgentMode::Build,
            sandbox_policy: SandboxPolicy::WorkspaceWrite,
            max_tool_rounds: 16,
            compaction_threshold: 0.8,
            preserve_recent_messages: 8,
            output_style: OutputStyle::Default,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.session_id.trim().is_empty() {
            return Err(LoomError::Config(
                "agent session ID must not be empty".into(),
            ));
        }
        if self.model.id.trim().is_empty() {
            return Err(LoomError::Config("agent model ID must not be empty".into()));
        }
        if self.max_tool_rounds == 0 {
            return Err(LoomError::Config(
                "tool round limit must be greater than zero".into(),
            ));
        }
        if !self.compaction_threshold.is_finite()
            || !(0.0..=1.0).contains(&self.compaction_threshold)
            || self.compaction_threshold == 0.0
        {
            return Err(LoomError::Config(
                "compaction threshold must be greater than zero and at most one".into(),
            ));
        }
        if self.preserve_recent_messages == 0 {
            return Err(LoomError::Config(
                "compaction must retain at least one recent message".into(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
pub trait OutboundRequestGuard: Send + Sync {
    async fn sanitize(&self, request: ChatRequest) -> Result<ChatRequest>;
}
