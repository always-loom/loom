#![allow(dead_code)]

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::json;

const REDACTED: &str = "[REDACTED]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Json,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportMessage {
    pub role: String,
    pub content: String,
}

pub fn redact_secrets(text: &str) -> String {
    let mut out = text.to_string();
    out = redact_bearer(&out);
    out = redact_url_credentials(&out, "postgres://");
    out = redact_url_credentials(&out, "postgresql://");
    for prefix in ["sk_live_", "sk-", "AIza", "ghp_"] {
        out = redact_token_prefix(&out, prefix);
    }
    out
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=')
}

fn redact_token_prefix(input: &str, prefix: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(prefix) {
        result.push_str(&rest[..idx]);
        let after_prefix = &rest[idx + prefix.len()..];
        let token_len = after_prefix
            .char_indices()
            .take_while(|(_, c)| is_token_char(*c))
            .last()
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);

        // Require at least 4 token chars after prefix to avoid false positives on prose like "sk-".
        if token_len >= 4 {
            result.push_str(REDACTED);
            rest = &after_prefix[token_len..];
        } else {
            result.push_str(prefix);
            rest = after_prefix;
        }
    }
    result.push_str(rest);
    result
}

fn redact_bearer(input: &str) -> String {
    let needle = "Bearer ";
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(needle) {
        result.push_str(&rest[..idx]);
        result.push_str(needle);
        let after = &rest[idx + needle.len()..];
        let token_len = after
            .char_indices()
            .take_while(|(_, c)| is_token_char(*c))
            .last()
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        if token_len > 0 {
            result.push_str(REDACTED);
            rest = &after[token_len..];
        } else {
            rest = after;
        }
    }
    result.push_str(rest);
    result
}

fn redact_url_credentials(input: &str, scheme: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find(scheme) {
        result.push_str(&rest[..idx]);
        result.push_str(scheme);
        let after_scheme = &rest[idx + scheme.len()..];
        let authority_end = after_scheme
            .find(['/', '?', '#', ' ', '\n', '\r', '\t', '"', '\''])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if let Some(at_pos) = authority.rfind('@') {
            if authority[..at_pos].contains(':') {
                result.push_str(REDACTED);
                result.push_str(&authority[at_pos..]);
            } else {
                result.push_str(authority);
            }
        } else {
            result.push_str(authority);
        }
        rest = &after_scheme[authority_end..];
    }
    result.push_str(rest);
    result
}

pub fn format_export_markdown(title: &str, messages: &[ExportMessage], diffs: &[String]) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", redact_secrets(title)));

    for msg in messages {
        out.push_str(&format!("## {}\n\n", redact_secrets(&msg.role)));
        out.push_str(&redact_secrets(&msg.content));
        out.push_str("\n\n");
    }

    if !diffs.is_empty() {
        out.push_str("## Diffs\n\n");
        for diff in diffs {
            out.push_str("```diff\n");
            out.push_str(&redact_secrets(diff));
            if !diff.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("```\n\n");
        }
    }

    out
}

pub fn format_export_json(title: &str, messages: &[ExportMessage], diffs: &[String]) -> String {
    let redacted_messages: Vec<_> = messages
        .iter()
        .map(|msg| {
            json!({
                "role": redact_secrets(&msg.role),
                "content": redact_secrets(&msg.content),
            })
        })
        .collect();
    let redacted_diffs: Vec<_> = diffs.iter().map(|d| redact_secrets(d)).collect();

    let payload = json!({
        "title": redact_secrets(title),
        "messages": redacted_messages,
        "diffs": redacted_diffs,
    });

    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string())
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(c) => out.push(c),
        }
    }
    out
}

pub fn validate_export_path(raw: &str, workspace: &Path) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Export path cannot be empty".to_string());
    }

    let base = normalize_path(workspace);
    let candidate = Path::new(trimmed);
    let joined = if candidate.is_absolute() {
        normalize_path(candidate)
    } else {
        normalize_path(&base.join(candidate))
    };

    if !joined.starts_with(&base) {
        return Err(format!(
            "Export path escapes workspace: {}",
            candidate.display()
        ));
    }

    Ok(joined)
}

pub fn write_export(
    path: &Path,
    workspace: &Path,
    format: ExportFormat,
    title: &str,
    messages: &[ExportMessage],
    diffs: &[String],
) -> Result<PathBuf, String> {
    let raw = path
        .to_str()
        .ok_or_else(|| "Export path is not valid UTF-8".to_string())?;
    let target = validate_export_path(raw, workspace)?;

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("Failed to create export directory: {err}"))?;
    }

    let content = match format {
        ExportFormat::Markdown => format_export_markdown(title, messages, diffs),
        ExportFormat::Json => format_export_json(title, messages, diffs),
    };

    fs::write(&target, content).map_err(|err| format!("Failed to write export file: {err}"))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_secrets() -> Vec<String> {
        vec![
            ["sk-", "test", "1234567890abcdef"].concat(),
            ["sk_live_", "9876543210", "abcdef"].concat(),
            ["AIza", "SyFakeKey", "1234567890"].concat(),
            ["ghp_", "FakeToken", "1234567890"].concat(),
            ["Bearer ", "eyJhbGciOi", "FakeJwtToken"].concat(),
            ["postgres://", "admin:supersecret", "@localhost:5432/nonius"].concat(),
        ]
    }

    #[test]
    fn markdown_export_redacts_secrets() {
        let secrets = sample_secrets();
        let messages = vec![ExportMessage {
            role: "user".to_string(),
            content: secrets.join("\n"),
        }];
        let diffs = vec![format!("+TOKEN={}", secrets[0])];

        let md = format_export_markdown("Session", &messages, &diffs);

        for secret in &secrets {
            let needle = if secret.starts_with("Bearer ") {
                secret.trim_start_matches("Bearer ")
            } else if secret.starts_with("postgres://") {
                "admin:supersecret"
            } else {
                secret.as_str()
            };
            assert!(
                !md.contains(needle),
                "expected markdown to redact secret fragment: {needle}"
            );
        }
        assert!(md.contains(REDACTED));
        assert!(md.contains("# Session"));
        assert!(md.contains("## Diffs"));
    }

    #[test]
    fn json_export_redacts_secrets() {
        let secrets = sample_secrets();
        let messages = vec![ExportMessage {
            role: "assistant".to_string(),
            content: secrets.join(" "),
        }];
        let diffs = vec![format!("-DB={}", secrets[5])];

        let json_str = format_export_json("Export", &messages, &diffs);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("valid json");

        assert_eq!(parsed["title"], "Export");
        let content = parsed["messages"][0]["content"].as_str().expect("string");
        assert!(!content.contains("supersecret"));
        assert!(!content.contains(&secrets[0]));
        assert!(!content.contains(&secrets[1]));
        assert!(!content.contains(&secrets[2]));
        assert!(!content.contains(&secrets[3]));
        assert!(content.contains(REDACTED));
        let diff = parsed["diffs"][0].as_str().expect("string");
        assert!(!diff.contains("admin:supersecret"));
        assert!(diff.contains(REDACTED));
    }

    #[test]
    fn rejects_path_traversal_outside_workspace() {
        let workspace = Path::new("/tmp/nonius-workspace");

        assert!(validate_export_path("../outside.md", workspace).is_err());
        assert!(validate_export_path("sub/../../outside.json", workspace).is_err());
        assert!(validate_export_path("/etc/passwd", workspace).is_err());
        assert_eq!(
            validate_export_path("exports/chat.md", workspace).expect("valid relative"),
            workspace.join("exports/chat.md")
        );
        assert_eq!(
            validate_export_path("/tmp/nonius-workspace/chat.json", workspace)
                .expect("valid absolute inside workspace"),
            workspace.join("chat.json")
        );
    }
}
