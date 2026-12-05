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
