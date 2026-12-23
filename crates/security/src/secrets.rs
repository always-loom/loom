//! Detect common credential patterns in content sent to a provider.

use nonius_protocol::{ChatRequest, ContentBlock, Message, NoniusError, Result};
use regex::{Regex, RegexSet};
use serde_json::Value;

const SECRET_PATTERNS: &[&str] = &[
    r"-----BEGIN (RSA |EC |OPENSSH |ENCRYPTED )?PRIVATE KEY-----",
    r"-----BEGIN PGP PRIVATE KEY BLOCK-----",
    r"\bAKIA[0-9A-Z]{16}\b",
    r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b",
    r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b",
    r"\bsk-ant-[A-Za-z0-9_-]{20,}\b",
    r"\bsk-(?:proj-)?[A-Za-z0-9_-]{20,}\b",
    r"\bAIza[0-9A-Za-z_-]{35}\b",
    r"\bsk_live_[0-9A-Za-z]{20,}\b",
    r"(?i)\b(?:postgres|postgresql|mysql|mongodb|redis)://[^:\s/]+:[^@\s]+@",
    r"(?i)\bauthorization\s*[:=]\s*bearer\s+[A-Za-z0-9._~+/=-]{8,}",
    r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b",
    r#"(?im)^\s*(?:export\s+)?(?:[a-z0-9]+_)*(?:api_key|auth_token|access_token|refresh_token|secret_key|client_secret|password|private_key)\s*=\s*['"]?[^\s'"]{8,}"#,
    r"\b[a-z][a-z0-9+.-]*://[^\s/:@]+:[^\s/@]{8,}@",
    r#"(?i)\b(?:api[_-]?key|(?:access|refresh|client)[_-]?(?:token|secret)|password|passwd|secret|private[_-]?key)\b['"]?\s*[:=]\s*['"]?[A-Za-z0-9/+=._-]{8,}"#,
];

const REDACTED: &str = "[REDACTED]";
const MIN_ENTROPY_TOKEN_LEN: usize = 32;
const MIN_SHANNON_ENTROPY: f64 = 4.5;

pub struct SecretScanner {
    patterns: RegexSet,
    replace_patterns: Vec<Regex>,
    known_secrets: Vec<String>,
}

impl SecretScanner {
    pub fn new() -> Result<Self> {
        let patterns = RegexSet::new(SECRET_PATTERNS).map_err(|error| {
            NoniusError::Internal(format!("invalid secret scanner pattern: {error}"))
        })?;
        let replace_patterns = SECRET_PATTERNS
            .iter()
            .map(|pattern| {
                Regex::new(pattern).map_err(|error| {
                    NoniusError::Internal(format!("invalid secret scanner pattern: {error}"))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            patterns,
            replace_patterns,
            known_secrets: Vec::new(),
        })
    }

    /// Very short values would match too much ordinary text.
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

    /// Return `text` with matched secret patterns and known secrets replaced by `[REDACTED]`.
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for regex in &self.replace_patterns {
            out = regex.replace_all(&out, REDACTED).into_owned();
        }
        for secret in &self.known_secrets {
            if out.contains(secret) {
                out = out.replace(secret, REDACTED);
            }
        }
        out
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
            | "token"
            | "bearer"
            | "cookie"
            | "sessionid"
            | "dsn"
            | "connectionstring"
    )
}

fn is_token_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '\'' | '"' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ':'
        )
}

fn is_high_entropy_token(token: &str) -> bool {
    if token.len() < MIN_ENTROPY_TOKEN_LEN {
        return false;
    }
    if token.contains("://")
        || token.contains('.')
        || token.contains("::")
        || token.starts_with('/')
        || token.starts_with("./")
        || token.starts_with("../")
    {
        return false;
    }
    if !token
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'_' | b'-'))
    {
        return false;
    }
    // Skip path-like segments containing multiple slashes when not obviously dense secrets.
    if token.bytes().filter(|&b| b == b'/').count() > 2
        && !token.contains('+')
        && !token.contains('=')
    {
        return false;
    }
    let has_lower = token.bytes().any(|b| b.is_ascii_lowercase());
    let has_upper = token.bytes().any(|b| b.is_ascii_uppercase());
    let has_digit = token.bytes().any(|b| b.is_ascii_digit());
    if !(has_lower && has_upper && has_digit) {
        return false;
    }
    shannon_entropy(token) >= MIN_SHANNON_ENTROPY
}

fn shannon_entropy(text: &str) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    let mut counts = [0u32; 256];
    let bytes = text.as_bytes();
    for &byte in bytes {
        counts[byte as usize] += 1;
    }
    let len = bytes.len() as f64;
    counts
        .iter()
        .filter(|&&count| count > 0)
        .map(|&count| {
            let p = f64::from(count) / len;
            -p * p.log2()
        })
        .sum()
}

/// Return true if `text` contains a standalone high-entropy token likely to be a secret.
pub fn has_high_entropy_token(text: &str) -> bool {
    text.split(is_token_delimiter).any(is_high_entropy_token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nonius_protocol::{Message, Role};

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
    fn detects_provider_key_prefixes_and_dsns() {
        let scanner = SecretScanner::new().unwrap();
        let openai = format!("sk-{}", "a1B2c3D4e5F6g7H8i9J0k1L2");
        let openai_proj = format!("sk-proj-{}", "a1B2c3D4e5F6g7H8i9J0k1L2");
        let anthropic = format!("sk-ant-{}", "api03-abcdefghijklmno1234567890");
        let google = format!("AIza{}", "0123456789abcdefghijABCDEFGHIJ_-123");
        let stripe = format!("sk_live_{}", "0123456789abcdefghijABCD");
        assert!(scanner.contains_secret(&openai));
        assert!(scanner.contains_secret(&openai_proj));
        assert!(scanner.contains_secret(&anthropic));
        assert!(scanner.contains_secret(&google));
        assert!(scanner.contains_secret(&stripe));
        assert!(scanner.contains_secret("postgres://admin:s3cr@localhost:5432/app"));
        assert!(scanner.contains_secret("postgresql://u:pw@db.internal/prod"));
        assert!(scanner.contains_secret("mysql://root:pass@127.0.0.1/test"));
        assert!(scanner.contains_secret("mongodb://svc:pw@cluster.local/db"));
        assert!(scanner.contains_secret("redis://default:pw@cache.local:6379"));
    }

    #[test]
    fn does_not_flag_or_redact_hashes_uuids_or_identifiers() {
        let scanner = SecretScanner::new().unwrap();
        let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4";
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let random_id = "a9F3kL8mN2pQ7rS1tU6vW4xY0zB5cD8e";
        let camel = "getAllRegisteredServiceHandlerFactoryProviders";
        for sample in [sha, uuid, random_id, camel] {
            assert!(
                !scanner.contains_secret(sample),
                "unexpectedly flagged: {sample}"
            );
            assert_eq!(scanner.redact(sample), sample);
        }
    }

    #[test]
    fn redacts_secrets_without_corrupting_high_entropy_tokens() {
        let scanner = SecretScanner::new()
            .unwrap()
            .with_known_secrets(["local-example-token"]);
        let stripe_key = format!("{}_{}", "sk_live", "0123456789abcdefghijABCD");
        let input = format!(
            "dsn=postgres://admin:pw@localhost/db key={stripe_key} openai=sk-{} anthropic=sk-ant-{} google=AIza{} entropy=a9F3kL8mN2pQ7rS1tU6vW4xY0zB5cD8e known=local-example-token ok=hello",
            "a1B2c3D4e5F6g7H8i9J0k1L2",
            "api03-abcdefghijklmno1234567890",
            "0123456789abcdefghijABCDEFGHIJ_-123",
        );
        let redacted = scanner.redact(&input);
        assert!(redacted.contains(REDACTED));
        assert!(!redacted.contains("postgres://admin:pw@"));
        assert!(!redacted.contains(&stripe_key));
        assert!(!redacted.contains("sk-a1B2c3D4e5F6g7H8i9J0k1L2"));
        assert!(!redacted.contains("sk-ant-api03-abcdefghijklmno1234567890"));
        assert!(!redacted.contains("AIza0123456789abcdefghijABCDEFGHIJ_-123"));
        assert!(!redacted.contains("local-example-token"));
        assert!(redacted.contains("entropy=a9F3kL8mN2pQ7rS1tU6vW4xY0zB5cD8e"));
        assert!(redacted.contains("ok=hello"));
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
        use nonius_protocol::ToolDefinition;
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
        for field in [
            "token",
            "bearer",
            "cookie",
            "session_id",
            "dsn",
            "connection_string",
        ] {
            assert!(
                is_credential_field(field),
                "expected credential field: {field}"
            );
        }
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
