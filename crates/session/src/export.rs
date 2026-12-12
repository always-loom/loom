//! Export sessions as portable JSON.

use crate::{
    resume::ResumedSession,
    store::{Result, SessionError, SessionStore},
};
use serde::{Deserialize, Serialize};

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
    /// Baca format ekspor Loom. Metadata keamanan dan biaya tidak ikut diaktifkan.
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
            if stored.message.role == loom_protocol::Role::System {
                stored.message.role = loom_protocol::Role::User;
            }
        }
        Ok(exported)
    }
}

impl SessionStore {
    pub fn export_json(&self, session_id: &str) -> Result<String> {
        let resumed = self
            .resume(session_id)?
            .ok_or_else(|| SessionError::SessionNotFound(session_id.into()))?;
        Ok(serde_json::to_string_pretty(&SessionExport::from(resumed))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewSession, SessionStore};
    use loom_protocol::{Message, Role};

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
}
