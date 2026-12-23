//! Export sessions as portable JSON.

use crate::{
    resume::ResumedSession,
    store::{Result, SessionError, SessionStore},
};
use nonius_protocol::ContentBlock;
use nonius_security::secrets::SecretScanner;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionExport {
    pub session: crate::store::Session,
    pub messages: Vec<crate::store::StoredMessage>,
    pub usage: Vec<crate::store::UsageRecord>,
}

impl From<ResumedSession> for SessionExport {
    fn from(resumed: ResumedSession) -> Self {
        Self {
            session: resumed.session,
            messages: resumed.messages,
            usage: resumed.usage,
        }
    }
}

impl SessionExport {
    /// Read a Nonius export. Security and cost metadata remain inactive.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let mut exported: Self = serde_json::from_slice(bytes)?;
        if exported.session.id.trim().is_empty()
            || exported
                .messages
                .iter()
                .any(|message| message.session_id != exported.session.id)
            || exported
                .messages
                .windows(2)
                .any(|pair| pair[0].id >= pair[1].id)
            || exported
                .usage
                .iter()
                .any(|usage| usage.session_id != exported.session.id)
        {
            return Err(SessionError::InvalidInput(
                "export contains inconsistent session history".into(),
            ));
        }
        for stored in &mut exported.messages {
            if stored.message.role == nonius_protocol::Role::System {
                stored.message.role = nonius_protocol::Role::User;
            }
        }
        Ok(exported)
    }
}

impl SessionStore {
    pub fn export_json(&self, session_id: &str) -> Result<String> {
        let scanner =
            SecretScanner::new().map_err(|error| SessionError::InvalidInput(error.to_string()))?;
        self.export_json_redacted(session_id, &scanner)
    }

    pub fn export_json_redacted(
        &self,
        session_id: &str,
        scanner: &SecretScanner,
    ) -> Result<String> {
        let resumed = self
            .resume(session_id)?
            .ok_or_else(|| SessionError::SessionNotFound(session_id.into()))?;
        let mut exported = SessionExport::from(resumed);
        redact_export(&mut exported, scanner);
        Ok(serde_json::to_string_pretty(&exported)?)
    }
}

fn redact_export(exported: &mut SessionExport, scanner: &SecretScanner) {
    if let Some(title) = exported.session.title.as_deref() {
        exported.session.title = Some(scanner.redact(title));
    }
    exported.session.cwd = scanner.redact(&exported.session.cwd);
    if let Some(model) = exported.session.model.as_deref() {
        exported.session.model = Some(scanner.redact(model));
    }
    for stored in &mut exported.messages {
        for block in &mut stored.message.content {
            redact_block(block, scanner);
        }
    }
}

fn redact_block(block: &mut ContentBlock, scanner: &SecretScanner) {
    match block {
        ContentBlock::Text { text } => {
            *text = scanner.redact(text);
        }
        ContentBlock::ToolUse { id, name, input } => {
            *id = scanner.redact(id);
            *name = scanner.redact(name);
            redact_value(input, scanner);
        }
        ContentBlock::ToolResult {
            tool_call_id,
            content,
            ..
        } => {
            *tool_call_id = scanner.redact(tool_call_id);
            *content = scanner.redact(content);
        }
        ContentBlock::Image { mime, .. } => {
            *mime = scanner.redact(mime);
        }
        ContentBlock::Document { mime, filename, .. } => {
            *mime = scanner.redact(mime);
            *filename = scanner.redact(filename);
        }
    }
}

fn redact_value(value: &mut Value, scanner: &SecretScanner) {
    match value {
        Value::String(text) => {
            *text = scanner.redact(text);
        }
        Value::Array(items) => {
            for item in items {
                redact_value(item, scanner);
            }
        }
        Value::Object(fields) => {
            for val in fields.values_mut() {
                redact_value(val, scanner);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewSession, SessionStore};
    use nonius_protocol::{Message, Role};

    #[test]
    fn export_json_round_trips_session_messages_and_usage() {
        let mut store = SessionStore::in_memory().unwrap();
        store
            .create_session(NewSession {
                id: "s1".into(),
                cwd: "/workspace".into(),
                model: Some("model-a".into()),
                title: None,
            })
            .unwrap();
        store
            .append_message("s1", Message::new(Role::User, "hello"))
            .unwrap();

        let json = store.export_json("s1").unwrap();
        let exported: SessionExport = serde_json::from_str(&json).unwrap();
        assert_eq!(exported.session.id, "s1");
        assert_eq!(
            exported.messages[0].message,
            Message::new(Role::User, "hello")
        );
        assert!(exported.usage.is_empty());
        assert!(matches!(
            store.export_json("missing"),
            Err(SessionError::SessionNotFound(_))
        ));
    }

    #[test]
    fn export_json_redacts_secrets_in_messages_and_title() {
        let mut store = SessionStore::in_memory().unwrap();
        let openai = format!("sk-{}", "a1B2c3D4e5F6g7H8i9J0k1L2");
        let google = format!("AIza{}", "0123456789abcdefghijABCDEFGHIJ_-123");
        let dsn = "postgres://admin:s3cretpw@localhost:5432/app";
        store
            .create_session(NewSession {
                id: "s2".into(),
                cwd: "/workspace".into(),
                model: Some("model-a".into()),
                title: Some(format!("debug {openai}")),
            })
            .unwrap();
        store
            .append_message(
                "s2",
                Message::new(Role::User, format!("keys: {openai} {google} {dsn}")),
            )
            .unwrap();

        let json = store.export_json("s2").unwrap();
        assert!(!json.contains(&openai), "openai key leaked: {json}");
        assert!(!json.contains(&google), "google key leaked: {json}");
        assert!(!json.contains("s3cretpw"), "dsn password leaked: {json}");
        assert!(json.contains("[REDACTED]"), "expected [REDACTED]: {json}");

        let exported: SessionExport = serde_json::from_str(&json).unwrap();
        assert_eq!(exported.session.title.as_deref(), Some("debug [REDACTED]"));
        assert!(matches!(
            &exported.messages[0].message.content[0],
            ContentBlock::Text { text } if text.contains("[REDACTED]")
        ));
    }
}
