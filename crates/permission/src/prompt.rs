//! Approval prompt model shared by the runtime and frontends.

use crate::rules::{PermissionAction, PermissionRequest};
use loom_protocol::op::Approval;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalPrompt {
    pub call_id: String,
    pub request: PermissionRequest,
}

impl ApprovalPrompt {
    pub fn new(call_id: impl Into<String>, request: PermissionRequest) -> Self {
        Self {
            call_id: call_id.into(),
            request,
        }
    }

    pub fn render(&self) -> String {
        let action = match self.request.action {
            PermissionAction::Read => "read",
            PermissionAction::Write => "write",
            PermissionAction::Execute => "run",
            PermissionAction::Network => "access the network",
        };
        format!(
            "Tool '{}' requests permission to {action}: {}\nChoose: yes / yes for this session / no",
            self.request.tool, self.request.resource
        )
    }
}

pub fn parse_approval(choice: &str) -> std::result::Result<Approval, String> {
    match choice.trim().to_lowercase().as_str() {
        "yes" => Ok(Approval::Allow),
        "yes for this session" => Ok(Approval::AllowForSession),
        "no" => Ok(Approval::Deny),
        _ => Err("approval must be 'yes', 'yes for this session', or 'no'".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parses_only_the_supported_approval_choices() {
        assert_eq!(parse_approval(" Yes ").unwrap(), Approval::Allow);
        assert_eq!(
            parse_approval("YES FOR THIS SESSION").unwrap(),
            Approval::AllowForSession
        );
        assert_eq!(parse_approval("no").unwrap(), Approval::Deny);
        assert!(parse_approval("allow").is_err());
    }

    #[test]
    fn prompt_includes_tool_action_and_resource() {
        let prompt = ApprovalPrompt::new(
            "call-1",
            PermissionRequest::file("write", PermissionAction::Write, Path::new("src/main.rs")),
        );
        let rendered = prompt.render();
        assert!(rendered.contains("write"));
        assert!(rendered.contains("src/main.rs"));
        assert!(rendered.contains("yes for this session"));
    }
}
