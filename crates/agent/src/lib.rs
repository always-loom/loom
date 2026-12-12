//! Agent loop, subagent, mode build/plan
pub mod definitions;
pub mod hooks;
pub mod r#loop;
pub mod modes;
pub mod parallel;
pub mod plan_approval;
pub mod subagent;

pub use definitions::{
    AgentConfig, DecisionMode, OutboundRequestGuard, SessionBudget, SharedSessionStore,
};
pub use hooks::{HookObserver, HookOutcome, HookRequest};
pub use modes::AgentMode;
pub use parallel::ParallelConfig;
pub use r#loop::AgentRunner;
pub use subagent::{SubagentConfig, SubagentManager, SubagentResult, SubagentSpec};
