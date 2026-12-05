//! Riwayat dan pencarian pesan melalui indeks FTS5.

use crate::store::{stored_message_from_row, Result, SessionError, SessionStore, StoredMessage};
use rusqlite::params;

const MAX_SEARCH_RESULTS: usize = 500;

impl SessionStore {
    /// Mencari frasa di seluruh sesi. Tanda kutip diperlakukan sebagai teks biasa.
    pub fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<StoredMessage>> {
        let query = query.trim();
        if query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        if limit > MAX_SEARCH_RESULTS {
            return Err(SessionError::InvalidInput(format!(
                "batas hasil pencarian tidak boleh melebihi {MAX_SEARCH_RESULTS}"
            )));
        }
        let limit = i64::try_from(limit).map_err(|_| {
            SessionError::InvalidInput("batas hasil pencarian di luar rentang".into())
        })?;
        let phrase = format!("\"{}\"", query.replace('"', "\"\""));

        let mut statement = self.connection.prepare(
            "SELECT m.id, m.session_id, m.role, m.content, m.content_blocks, m.created_at
             FROM messages_fts
             JOIN messages AS m ON m.id = messages_fts.rowid
             WHERE messages_fts MATCH ?1
             ORDER BY m.id DESC
             LIMIT ?2",
        )?;
        let messages = statement
            .query_map(params![phrase, limit], stored_message_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(messages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewSession, SessionStore};
    use loom_protocol::{Message, Role};

    #[test]
    fn full_text_search_finds_message_and_obeys_limit() {
        let mut store = SessionStore::in_memory().unwrap();
        for id in ["s1", "s2"] {
            store
                .create_session(NewSession {
                    id: id.into(),
                    cwd: "/workspace".into(),
                    model: None,
                    title: None,
                })
                .unwrap();
            store
                .append_message(
                    id,
                    Message::new(Role::User, format!("perbaiki bug login untuk {id}")),
                )
                .unwrap();
        }

        let results = store.search_messages("login", 1).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].session_id, "s2");
        assert!(store.search_messages("login", 0).unwrap().is_empty());
        assert!(store.search_messages("   ", 10).unwrap().is_empty());
        assert!(store.search_messages("text", 10).unwrap().is_empty());
    }

    #[test]
    fn quotes_are_searched_as_phrase_text_and_limits_are_validated() {
        let mut store = SessionStore::in_memory().unwrap();
        store
            .create_session(NewSession {
                id: "s1".into(),
                cwd: "/workspace".into(),
                model: None,
                title: None,
            })
            .unwrap();
        store
            .append_message("s1", Message::new(Role::User, "teks dengan \"kutipan\""))
            .unwrap();

        assert_eq!(store.search_messages("\"kutipan\"", 10).unwrap().len(), 1);
        assert!(matches!(
            store.search_messages("teks", MAX_SEARCH_RESULTS + 1),
            Err(SessionError::InvalidInput(_))
        ));
    }
}
