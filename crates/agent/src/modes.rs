//! Agent operating modes.

use nonius_session::SessionMode;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AgentMode {
    #[default]
    Build,
    Plan,
    PlanOnly,
}

impl From<AgentMode> for SessionMode {
    fn from(mode: AgentMode) -> Self {
        match mode {
            AgentMode::Build => Self::Build,
            AgentMode::Plan => Self::Plan,
            AgentMode::PlanOnly => Self::PlanOnly,
        }
    }
}

impl From<SessionMode> for AgentMode {
    fn from(mode: SessionMode) -> Self {
        match mode {
            SessionMode::Build => Self::Build,
            SessionMode::Plan => Self::Plan,
            SessionMode::PlanOnly => Self::PlanOnly,
        }
    }
}
