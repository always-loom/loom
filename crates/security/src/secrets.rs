//! Detect common credential patterns in content sent to a provider.

use loom_protocol::{ChatRequest, ContentBlock, LoomError, Message, Result};
use regex::RegexSet;
use serde_json::Value;

const SECRET_PATTERNS: &[&str] = &[
    r"-----BEGIN (RSA |EC |OPENSSH |ENCRYPTED )?PRIVATE KEY-----",
    r"-----BEGIN PGP PRIVATE KEY BLOCK-----",
    r"\bAKIA[0-9A-Z]{16}\b",
    r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b",
    r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b",
    r"(?i)\bauthorization\s*[:=]\s*bearer\s+[A-Za-z0-9._~+/=-]{8,}",
    r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b",
    r#"(?im)^\s*(?:export\s+)?(?:[a-z0-9]+_)*(?:api_key|auth_token|access_token|refresh_token|secret_key|client_secret|password|private_key)\s*=\s*['"]?[^\s'"]{8,}"#,
    r"\b[a-z][a-z0-9+.-]*://[^\s/:@]+:[^\s/@]{8,}@",
    r#"(?i)\b(?:api[_-]?key|(?:access|refresh|client)[_-]?(?:token|secret)|password|passwd|secret|private[_-]?key)\b['"]?\s*[:=]\s*['"]?[A-Za-z0-9/+=._-]{8,}"#,
];

pub struct SecretScanner {
    patterns: RegexSet,
    known_secrets: Vec<String>,
}

impl SecretScanner {
    pub fn new() -> Result<Self> {
        let patterns = RegexSet::new(SECRET_PATTERNS).map_err(|error| {
            LoomError::Internal(format!("invalid secret scanner pattern: {error}"))
        })?;
        Ok(Self {
            patterns,
            known_secrets: Vec::new(),
        })
    }

    /// Nilai sangat pendek akan mencocokkan terlalu banyak teks biasa.
    pub fn with_known_secrets<'a>(mut self, secrets: impl IntoIterator<Item = &'a str>) -> Self {
        self.known_secrets = secrets
            .into_iter()
            .filter(|secret| secret.len() >= 8)
            .map(str::to_owned)
            .collect();
        self.known_secrets.sort_unstable();
        self.known_secrets.dedup();
        self
    }

    /// Only report whether a match exists; never return the detected value.
    pub fn contains_secret(&self, text: &str) -> bool {
        self.patterns.is_match(text)
            || self
                .known_secrets
                .iter()
                .any(|secret| text.contains(secret))
    }

    pub fn request_contains_secret(&self, request: &ChatRequest) -> bool {
        self.contains_secret(&request.model)
            || request
                .messages
                .iter()
                .any(|message| self.message_contains_secret(message))
            || request.tools.iter().any(|tool| {
                self.contains_secret(&tool.name)
                    || self.contains_secret(&tool.description)
                    || self.value_contains_secret(&tool.input_schema)
            })
    }

    pub fn message_contains_secret(&self, message: &Message) -> bool {
        message.content.iter().any(|block| match block {
            ContentBlock::Text { text } => self.contains_secret(text),
            ContentBlock::ToolUse { id, name, input } => {
                self.contains_secret(id)
                    || self.contains_secret(name)
                    || self.value_contains_secret(input)
            }
            ContentBlock::ToolResult {
                tool_call_id,
                content,
                ..
            } => self.contains_secret(tool_call_id) || self.contains_secret(content),
            ContentBlock::Image { mime, data } => {
                self.contains_secret(mime) || self.contains_secret(&String::from_utf8_lossy(data))
            }
            ContentBlock::Document {
                mime,
                filename,
                data,
            } => {
                self.contains_secret(mime)
                    || self.contains_secret(filename)
                    || self.contains_secret(&String::from_utf8_lossy(data))
            }
        })
    }

    fn value_contains_secret(&self, value: &Value) -> bool {
        match value {
            Value::String(text) => self.contains_secret(text),
            Value::Array(items) => items.iter().any(|item| self.value_contains_secret(item)),
            Value::Object(fields) => fields.iter().any(|(key, value)| {
                self.contains_secret(key)
                    || (is_credential_field(key)
                        && value.as_str().is_some_and(|text| text.trim().len() >= 8))
                    || self.value_contains_secret(value)
            }),
            _ => false,
        }
    }
}

fn is_credential_field(key: &str) -> bool {
    matches!(
        key.replace(['_', '-'], "").to_ascii_lowercase().as_str(),
        "apikey"
            | "accesstoken"
            | "refreshtoken"
            | "clientsecret"
            | "password"
            | "passwd"
            | "secret"
            | "privatekey"
            | "authorization"
    )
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

    #[test]
    fn checks_request_metadata_structured_credentials_and_visible_attachment_bytes() {
        use loom_protocol::ToolDefinition;
        use serde_json::json;

        let scanner = SecretScanner::new()
            .unwrap()
            .with_known_secrets(["local-example-token", "x"]);
        let mut request = ChatRequest::new("model-x", vec![]);
        request.tools.push(ToolDefinition {
            name: "query".into(),
            description: "Query the configured service.".into(),
            input_schema: json!({"type":"object","properties":{"password":{"type":"string"}}}),
        });
        assert!(!scanner.request_contains_secret(&request));
        request.tools[0].description = "private local-example-token value".into();
        assert!(scanner.request_contains_secret(&request));
        request.tools[0].description.clear();
        request.tools[0].input_schema =
            json!({"nested":[{"refresh_token":"sample-value with spaces"}]});
        assert!(scanner.request_contains_secret(&request));
        request.tools.clear();
        request.messages.push(Message::with_content(
            Role::User,
            vec![ContentBlock::Document {
                mime: "application/pdf".into(),
                filename: "report.pdf".into(),
                data: b"%PDF\xFF local-example-token".to_vec(),
            }],
        ));
        assert!(scanner.request_contains_secret(&request));
    }
}
