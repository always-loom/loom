//! Agent configuration and outbound data inspection contract.

use crate::modes::AgentMode;
use async_trait::async_trait;
use nonius_models::{estimate_prompt_tokens, Catalog, ModelInfo};
use nonius_prompt::OutputStyle;
use nonius_protocol::{ChatRequest, ContentBlock, NoniusError, Result};
use nonius_provider::fallback::FallbackChain;
use nonius_sandbox::SandboxPolicy;
use nonius_security::{audit_log::AuditLog, budget::CostLimit};
use nonius_session::SessionStore;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

pub type SharedSessionStore = Arc<Mutex<SessionStore>>;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DecisionMode {
    #[default]
    Ask,
    Continue,
    AutoApproveEdits,
}

#[derive(Clone, Debug)]
pub struct AgentConfig {
    pub session_id: String,
    pub workspace_root: PathBuf,
    pub model: ModelInfo,
    pub fallbacks: FallbackChain,
    pub audit_log: Option<AuditLog>,
    pub budget: Option<SessionBudget>,
    pub mode: AgentMode,
    pub sandbox_policy: SandboxPolicy,
    pub decision_mode: watch::Sender<DecisionMode>,
    pub external_file_trust: Option<nonius_permission::path_trust::PathTrust>,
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
            fallbacks: FallbackChain::default(),
            audit_log: None,
            budget: None,
            mode: AgentMode::Build,
            sandbox_policy: SandboxPolicy::WorkspaceWrite,
            decision_mode: watch::Sender::new(DecisionMode::Ask),
            external_file_trust: None,
            max_tool_rounds: 16,
            compaction_threshold: 0.8,
            preserve_recent_messages: 8,
            output_style: OutputStyle::Default,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.session_id.trim().is_empty() {
            return Err(NoniusError::Config(
                "agent session ID must not be empty".into(),
            ));
        }
        if self.model.id.trim().is_empty() {
            return Err(NoniusError::Config(
                "agent model ID must not be empty".into(),
            ));
        }
        if self.max_tool_rounds == 0 {
            return Err(NoniusError::Config(
                "tool round limit must be greater than zero".into(),
            ));
        }
        if !self.compaction_threshold.is_finite()
            || !(0.0..=1.0).contains(&self.compaction_threshold)
            || self.compaction_threshold == 0.0
        {
            return Err(NoniusError::Config(
                "compaction threshold must be greater than zero and at most one".into(),
            ));
        }
        if self.preserve_recent_messages == 0 {
            return Err(NoniusError::Config(
                "compaction must retain at least one recent message".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct SessionBudget {
    pub limit: CostLimit,
    pub catalog: Arc<Catalog>,
}

impl SessionBudget {
    pub(crate) fn estimate(&self, request: &ChatRequest) -> Result<f64> {
        let model = self.catalog.get(&request.model).ok_or_else(|| {
            NoniusError::Config(format!(
                "session cost limit requires prices for model '{}'",
                request.model
            ))
        })?;
        let (Some(input_price), Some(output_price)) =
            (model.input_usd_per_mtok, model.output_usd_per_mtok)
        else {
            return Err(NoniusError::Config(format!(
                "session cost limit requires input and output prices for model '{}'",
                request.model
            )));
        };
        let price = input_price
            .max(model.cache_read_usd_per_mtok.unwrap_or(input_price))
            .max(model.cache_write_usd_per_mtok.unwrap_or(input_price));
        let has_media = request
            .messages
            .iter()
            .flat_map(|message| &message.content)
            .any(|block| {
                matches!(
                    block,
                    ContentBlock::Image { .. } | ContentBlock::Document { .. }
                )
            });
        let input_tokens = if has_media {
            model.context_window
        } else {
            estimate_prompt_tokens("", &request.tools, &request.messages)
        };
        let output_tokens = request.max_tokens.unwrap_or(model.max_output);
        Ok(
            (f64::from(input_tokens) * price + f64::from(output_tokens) * output_price)
                / 1_000_000.0,
        )
    }
}

#[async_trait]
pub trait OutboundRequestGuard: Send + Sync {
    async fn sanitize(&self, request: ChatRequest) -> Result<ChatRequest>;
}
