//! System prompt construction, project context, response styles, and compaction.
pub mod builder;
pub mod compaction;
pub mod output_styles;
pub mod project_context;

pub use builder::{BuiltPrompt, PromptBuilder};
pub use compaction::{estimate_prompt_tokens, plan_compaction, CompactionPlan};
pub use output_styles::OutputStyle;
pub use project_context::ProjectContext;
