//! Pemulihan metadata, riwayat, dan pemakaian sesi untuk melanjutkan percakapan.

use crate::store::{Result, Session, SessionStore, StoredMessage, UsageRecord};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumedSession {
    pub session: Session,
    pub messages: Vec<StoredMessage>,
    pub usage: Vec<UsageRecord>,
}

impl SessionStore {
    pub fn resume(&self, session_id: &str) -> Result<Option<ResumedSession>> {
        let Some(session) = self.get_session(session_id)? else {
            return Ok(None);
        };
        Ok(Some(ResumedSession {
            session,
            messages: self.messages(session_id)?,
            usage: self.usage_records(session_id)?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::store::{NewSession, SessionStore};
    use loom_protocol::{Message, Role, TokenUsage};

    #[test]
    fn resume_loads_session_history_and_usage() {
        let mut store = SessionStore::in_memory().unwrap();
        store
            .create_session(NewSession {
                id: "s1".into(),
                cwd: "/workspace".into(),
                model: Some("model-a".into()),
                title: Some("Pekerjaan".into()),
            })
            .unwrap();
        store
            .append_message("s1", Message::new(Role::User, "lanjutkan"))
            .unwrap();
        store
            .record_usage(
                "s1",
                Some("model-a"),
                TokenUsage {
                    input_tokens: 12,
                    output_tokens: 3,
                    ..TokenUsage::default()
                },
            )
            .unwrap();

        let resumed = store.resume("s1").unwrap().unwrap();
        assert_eq!(resumed.session.id, "s1");
        assert_eq!(resumed.messages.len(), 1);
        assert_eq!(
            resumed.messages[0].message,
            Message::new(Role::User, "lanjutkan")
        );
        assert_eq!(resumed.usage[0].usage.input_tokens, 12);
        assert!(store.resume("missing").unwrap().is_none());
    }
}
