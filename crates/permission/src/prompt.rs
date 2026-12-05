//! Model prompt approval yang dapat dipakai runtime dan frontend.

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
            PermissionAction::Read => "membaca",
            PermissionAction::Write => "mengubah",
            PermissionAction::Execute => "menjalankan",
            PermissionAction::Network => "mengakses jaringan untuk",
        };
        format!(
            "Tool '{}' meminta izin untuk {action}: {}\nPilih: ya / ya sesi ini / tolak",
            self.request.tool, self.request.resource
        )
    }
}

pub fn parse_approval(choice: &str) -> std::result::Result<Approval, String> {
    match choice.trim().to_lowercase().as_str() {
        "ya" => Ok(Approval::Allow),
        "ya sesi ini" => Ok(Approval::AllowForSession),
        "tolak" => Ok(Approval::Deny),
        _ => Err("pilihan approval harus 'ya', 'ya sesi ini', atau 'tolak'".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parses_only_the_supported_approval_choices() {
        assert_eq!(parse_approval(" ya ").unwrap(), Approval::Allow);
        assert_eq!(
            parse_approval("YA SESI INI").unwrap(),
            Approval::AllowForSession
        );
        assert_eq!(parse_approval("tolak").unwrap(), Approval::Deny);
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
        assert!(rendered.contains("ya sesi ini"));
    }
}
