#![allow(dead_code)]

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpConnState {
    Connected,
    Connecting,
    Disconnected,
    Error,
}

impl fmt::Display for McpConnState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connected => write!(f, "connected"),
            Self::Connecting => write!(f, "connecting"),
            Self::Disconnected => write!(f, "disconnected"),
            Self::Error => write!(f, "error"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerHealth {
    pub name: String,
    pub state: McpConnState,
    pub detail: Option<String>,
}

impl McpServerHealth {
    pub fn format_doctor_line(&self) -> String {
        match self
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(detail) => format!("{}: {} ({})", self.name, self.state, detail),
            None => format!("{}: {}", self.name, self.state),
        }
    }
}

pub fn classify_mcp_error(raw: &str, timeout: bool) -> String {
    let trimmed = raw.trim();
    let message = if trimmed.is_empty() {
        if timeout {
            "request timed out"
        } else {
            "unknown error"
        }
    } else {
        trimmed
    };

    if timeout {
        format!("MCP timeout: {message}")
    } else {
        format!("MCP error: {message}")
    }
}

const DESTRUCTIVE_KEYWORDS: &[&str] = &[
    "delete", "remove", "drop", "write", "edit", "exec", "run", "shell", "bash", "push", "install",
    "deploy",
];

pub fn requires_permission_prompt(tool_name: &str) -> bool {
    let lower = tool_name.to_ascii_lowercase();
    DESTRUCTIVE_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_timeout_and_generic_mcp_errors() {
        assert_eq!(
            classify_mcp_error("deadline exceeded", true),
            "MCP timeout: deadline exceeded"
        );
        assert_eq!(
            classify_mcp_error("   ", true),
            "MCP timeout: request timed out"
        );
        assert_eq!(
            classify_mcp_error("connection refused", false),
            "MCP error: connection refused"
        );
        assert_eq!(classify_mcp_error("", false), "MCP error: unknown error");
    }

    #[test]
    fn destructive_mcp_tools_require_permission_prompt() {
        for tool in [
            "delete_file",
            "remove_item",
            "drop_table",
            "fs_write",
            "edit_config",
            "exec_cmd",
            "run_query",
            "open_shell",
            "bash_eval",
            "git_push",
            "install_pkg",
            "deploy_service",
            "DELETE_ALL",
        ] {
            assert!(
                requires_permission_prompt(tool),
                "expected prompt for {tool}"
            );
        }

        for tool in ["read_file", "list_items", "get_status", "search_docs"] {
            assert!(
                !requires_permission_prompt(tool),
                "expected no prompt for {tool}"
            );
        }
    }

    #[test]
    fn formats_server_health_for_doctor() {
        let connected = McpServerHealth {
            name: "filesystem".to_string(),
            state: McpConnState::Connected,
            detail: None,
        };
        assert_eq!(connected.format_doctor_line(), "filesystem: connected");

        let errored = McpServerHealth {
            name: "github".to_string(),
            state: McpConnState::Error,
            detail: Some("MCP timeout: deadline exceeded".to_string()),
        };
        assert_eq!(
            errored.format_doctor_line(),
            "github: error (MCP timeout: deadline exceeded)"
        );

        let blank_detail = McpServerHealth {
            name: "sqlite".to_string(),
            state: McpConnState::Disconnected,
            detail: Some("   ".to_string()),
        };
        assert_eq!(blank_detail.format_doctor_line(), "sqlite: disconnected");
    }
}
