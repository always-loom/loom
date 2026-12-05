//! Detect common credential patterns in content sent to a provider.

use loom_protocol::{ContentBlock, LoomError, Message, Result};
use regex::Regex;

const SECRET_PATTERNS: &[&str] = &[
    r"-----BEGIN (RSA |EC |OPENSSH )?PRIVATE KEY-----",
    r"\bAKIA[0-9A-Z]{16}\b",
    r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b",
    r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b",
    r#"(?i)\b(?:api[_-]?key|access[_-]?token|password|passwd|secret|private[_-]?key)\b\s*[:=]\s*['"]?[A-Za-z0-9/+=._-]{8,}"#,
];

pub struct SecretScanner {
    patterns: Vec<Regex>,
}

impl SecretScanner {
    pub fn new() -> Result<Self> {
        let patterns = SECRET_PATTERNS
            .iter()
            .map(|pattern| {
                Regex::new(pattern).map_err(|error| {
                    LoomError::Internal(format!("invalid secret scanner pattern: {error}"))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { patterns })
    }

    /// Only report whether a match exists; never return the detected value.
    pub fn contains_secret(&self, text: &str) -> bool {
        self.patterns.iter().any(|pattern| pattern.is_match(text))
    }

    pub fn message_contains_secret(&self, message: &Message) -> bool {
        message.content.iter().any(|block| match block {
            ContentBlock::Text { text } => self.contains_secret(text),
            ContentBlock::ToolUse { input, .. } => self.contains_secret(&input.to_string()),
            ContentBlock::ToolResult { content, .. } => self.contains_secret(content),
            ContentBlock::Image { .. } => false,
            ContentBlock::Document { .. } => false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_protocol::{Message, Role};

    #[test]
    fn detects_common_tokens_and_private_key_headers() {
        let scanner = SecretScanner::new().unwrap();
        assert!(scanner.contains_secret("token ghp_abcdefghijklmnopqrstuvwxyz123456"));
        assert!(scanner.contains_secret(
            "-----BEGIN PRIVATE KEY-----\nnot-a-real-key\n-----END PRIVATE KEY-----"
        ));
        assert!(scanner.contains_secret("password = \"long-secret-value\""));
    }

    #[test]
    fn ignores_regular_text_and_scans_tool_results() {
        let scanner = SecretScanner::new().unwrap();
        assert!(!scanner.contains_secret("Please explain this function."));
        let token = ["xoxb", "1234567890", "abcdefghijklmnop"].join("-");
        let message = Message::new(Role::Tool, format!("result: {token}"));
        assert!(scanner.message_contains_secret(&message));
    }
}
