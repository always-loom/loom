//! SQLite storage for sessions, messages, and token usage.

use crate::migrations::{self, MigrateError};
use nonius_protocol::{ContentBlock, Message, Role, TokenUsage};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::Path,
    time::{SystemTime, SystemTimeError, UNIX_EPOCH},
};
use thiserror::Error;

const CONTENT_PREFIX: &str = "nonius:blocks:v1:";

pub type Result<T> = std::result::Result<T, SessionError>;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database migration: {0}")]
    Migration(#[from] MigrateError),
    #[error("JSON serialization: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("invalid session request: {0}")]
    InvalidInput(String),
    #[error("session '{0}' was not found")]
    SessionNotFound(String),
    #[error("invalid system clock: {0}")]
    Clock(#[from] SystemTimeError),
    #[error("session timestamp exceeds the SQLite range")]
    TimestampOutOfRange,
    #[error("unknown message role: {0}")]
    UnknownRole(String),
    #[error("{0}")]
    Budget(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionMode {
    #[default]
    Build,
    Plan,
    PlanOnly,
}

impl SessionMode {
    fn as_db(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Plan => "plan",
            Self::PlanOnly => "plan-only",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: Option<String>,
    pub cwd: String,
    pub model: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub mode: SessionMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSession {
    pub id: String,
    pub cwd: String,
    pub model: Option<String>,
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: i64,
    pub session_id: String,
    pub message: Message,
    pub created_at: i64,
}

impl StoredMessage {
    pub fn can_fork_after(&self) -> bool {
        matches!(self.message.role, Role::User | Role::Assistant)
            && !self.message.content.iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::ToolUse { .. } | ContentBlock::ToolResult { .. }
                )
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub id: i64,
    pub session_id: String,
    pub model: Option<String>,
    pub usage: TokenUsage,
    pub created_at: i64,
}

pub struct SessionStore {
    pub(crate) connection: Connection,
}

impl SessionStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if !parent.exists() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    SessionError::InvalidInput(format!(
                        "could not create session directory {}: {error}",
                        parent.display()
                    ))
                })?;
                #[cfg(unix)]
                set_private_mode(parent, 0o700)?;
            }
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        let _: String = connection.query_row("PRAGMA journal_mode = WAL;", [], |row| row.get(0))?;
        #[cfg(unix)]
        restrict_sqlite_permissions(path)?;
        migrations::migrate(&mut connection)?;
        #[cfg(unix)]
        restrict_sqlite_permissions(path)?;
        Ok(Self { connection })
    }

    pub fn in_memory() -> Result<Self> {
        let mut connection = Connection::open_in_memory()?;
        migrations::migrate(&mut connection)?;
        Ok(Self { connection })
    }

    pub fn create_session(&mut self, new_session: NewSession) -> Result<Session> {
        self.create_session_in_mode(new_session, SessionMode::Build)
    }

    pub fn create_session_in_mode(
        &mut self,
        new_session: NewSession,
        mode: SessionMode,
    ) -> Result<Session> {
        self.create_session_with_parent(new_session, None, mode)
    }

    pub fn create_subagent_session(
        &mut self,
        new_session: NewSession,
        parent: &str,
    ) -> Result<Session> {
        self.create_subagent_session_in_mode(new_session, parent, SessionMode::Build)
    }

    pub fn create_subagent_session_in_mode(
        &mut self,
        new_session: NewSession,
        parent: &str,
        mode: SessionMode,
    ) -> Result<Session> {
        let owner = self
            .connection
            .query_row(
                "SELECT COALESCE(parent_session_id, id) FROM sessions WHERE id = ?1",
                [parent],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .ok_or_else(|| SessionError::SessionNotFound(parent.to_owned()))?;
        self.create_session_with_parent(new_session, Some(&owner), mode)
    }

    fn create_session_with_parent(
        &mut self,
        new_session: NewSession,
        parent: Option<&str>,
        mode: SessionMode,
    ) -> Result<Session> {
        insert_session(&self.connection, &new_session, parent, mode)?;
        self.get_session(&new_session.id)?
            .ok_or_else(|| SessionError::SessionNotFound(new_session.id))
    }

    /// Save metadata and history in one transaction with a new local ID.
    pub fn create_history_session(
        &mut self,
        new_session: NewSession,
        mode: SessionMode,
        messages: Vec<StoredMessage>,
    ) -> Result<()> {
        let transaction = self.connection.transaction()?;
        insert_session(&transaction, &new_session, None, mode)?;
        for message in messages {
            insert_message(
                &transaction,
                &new_session.id,
                message.message,
                message.created_at,
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>> {
        self.connection
            .query_row(
                "SELECT id, title, cwd, model, created_at, updated_at, mode
                 FROM sessions WHERE id = ?1",
                [id],
                session_from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_sessions(&self) -> Result<Vec<Session>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, cwd, model, created_at, updated_at, mode
             FROM sessions ORDER BY updated_at DESC, id ASC",
        )?;
        let sessions = statement
            .query_map([], session_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(sessions)
    }

    /// List sessions that belong to a workspace, newest first.
    pub fn list_workspace_sessions(&self, cwd: &str) -> Result<Vec<Session>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, cwd, model, created_at, updated_at, mode
             FROM sessions WHERE cwd = ?1 ORDER BY updated_at DESC, id ASC",
        )?;
        let sessions = statement
            .query_map([cwd], session_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(sessions)
    }

    /// Replace the title, working directory, and model; preserve `created_at`.
    pub fn update_session(&mut self, session: &Session) -> Result<bool> {
        if session.id.trim().is_empty() || session.cwd.trim().is_empty() {
            return Err(SessionError::InvalidInput(
                "session ID and working directory must not be empty".into(),
            ));
        }
        let changed = self.connection.execute(
            "UPDATE sessions SET title = ?1, cwd = ?2, model = ?3, updated_at = ?4
             WHERE id = ?5",
            params![
                session.title,
                session.cwd,
                session.model,
                timestamp_now()?,
                session.id
            ],
        )?;
        Ok(changed != 0)
    }

    /// Update the model without replacing the session's other metadata.
    pub fn set_session_model(&mut self, id: &str, cwd: &str, model: &str) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE sessions SET model = ?1, updated_at = ?2 WHERE id = ?3 AND cwd = ?4",
            params![model, timestamp_now()?, id, cwd],
        )? != 0)
    }

    /// Update the agent mode without replacing the session's other metadata.
    pub fn set_session_mode(&mut self, id: &str, cwd: &str, mode: SessionMode) -> Result<bool> {
        Ok(self.connection.execute(
            "UPDATE sessions SET mode = ?1, updated_at = ?2 WHERE id = ?3 AND cwd = ?4",
            params![mode.as_db(), timestamp_now()?, id, cwd],
        )? != 0)
    }

    pub fn delete_session(&mut self, id: &str) -> Result<bool> {
        Ok(self
            .connection
            .execute("DELETE FROM sessions WHERE id = ?1", [id])?
            != 0)
    }

    pub fn append_message(&mut self, session_id: &str, message: Message) -> Result<StoredMessage> {
        let mut stored = self.append_messages(session_id, [message])?;
        stored
            .pop()
            .ok_or_else(|| SessionError::InvalidInput("message was not stored".into()))
    }

    /// Add a batch in one transaction so a tool exchange isn't partially visible.
    pub fn append_messages(
        &mut self,
        session_id: &str,
        messages: impl IntoIterator<Item = Message>,
    ) -> Result<Vec<StoredMessage>> {
        let created_at = timestamp_now()?;
        let transaction = self.connection.transaction()?;
        let stored = messages
            .into_iter()
            .map(|message| insert_message(&transaction, session_id, message, created_at))
            .collect::<Result<Vec<_>>>()?;
        transaction.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            params![created_at, session_id],
        )?;
        transaction.commit()?;
        Ok(stored)
    }

    pub fn messages(&self, session_id: &str) -> Result<Vec<StoredMessage>> {
        let mut statement = self.connection.prepare(
            "SELECT id, session_id, role, content, content_blocks, created_at
             FROM messages WHERE session_id = ?1 ORDER BY id ASC",
        )?;
        let messages = statement
            .query_map([session_id], stored_message_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(messages)
    }

    /// Atomically replace history after a compaction summary has been created.
    pub fn replace_messages(
        &mut self,
        session_id: &str,
        messages: Vec<Message>,
    ) -> Result<Vec<StoredMessage>> {
        let updated_at = timestamp_now()?;
        let transaction = self.connection.transaction()?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            [session_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(SessionError::SessionNotFound(session_id.into()));
        }
        transaction.execute("DELETE FROM messages WHERE session_id = ?1", [session_id])?;

        let stored = messages
            .into_iter()
            .map(|message| insert_message(&transaction, session_id, message, updated_at))
            .collect::<Result<Vec<_>>>()?;
        transaction.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            params![updated_at, session_id],
        )?;
        transaction.commit()?;
        Ok(stored)
    }
}

fn insert_session(
    connection: &Connection,
    new_session: &NewSession,
    parent: Option<&str>,
    mode: SessionMode,
) -> Result<()> {
    if new_session.id.trim().is_empty() {
        return Err(SessionError::InvalidInput(
            "session ID must not be empty".into(),
        ));
    }
    if new_session.cwd.trim().is_empty() {
        return Err(SessionError::InvalidInput(
            "session working directory must not be empty".into(),
        ));
    }
    let now = timestamp_now()?;
    connection.execute(
            "INSERT INTO sessions(id, title, cwd, model, created_at, updated_at, parent_session_id, mode)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7)",
            params![
                new_session.id,
                new_session.title,
                new_session.cwd,
                new_session.model,
                now,
                parent,
                mode.as_db(),
            ],
        )?;
    Ok(())
}

fn insert_message(
    connection: &Connection,
    session_id: &str,
    message: Message,
    created_at: i64,
) -> Result<StoredMessage> {
    let role = role_to_db(message.role);
    let content = searchable_text(&message.content);
    let content_blocks = format!(
        "{CONTENT_PREFIX}{}",
        serde_json::to_string(&message.content)?
    );
    connection.execute(
        "INSERT INTO messages(session_id, role, content, content_blocks, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session_id, role, content, content_blocks, created_at],
    )?;
    if message.role == Role::User {
        if let Some(title) = auto_title(&content) {
            connection.execute(
                "UPDATE sessions SET title = ?1 WHERE id = ?2 AND (title IS NULL OR title = '')",
                params![title, session_id],
            )?;
        }
    }
    Ok(StoredMessage {
        id: connection.last_insert_rowid(),
        session_id: session_id.into(),
        message,
        created_at,
    })
}

fn auto_title(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    const MAX_CHARS: usize = 60;
    if collapsed.chars().count() <= MAX_CHARS {
        return Some(collapsed);
    }
    let truncated: String = collapsed.chars().take(MAX_CHARS - 1).collect();
    Some(format!("{}…", truncated.trim_end()))
}

pub(crate) fn timestamp_now() -> Result<i64> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    i64::try_from(seconds).map_err(|_| SessionError::TimestampOutOfRange)
}

pub(crate) fn session_from_row(row: &Row<'_>) -> rusqlite::Result<Session> {
    let mode = match row.get::<_, String>(6)?.as_str() {
        "build" => SessionMode::Build,
        "plan" => SessionMode::Plan,
        "plan-only" => SessionMode::PlanOnly,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(Session {
        id: row.get(0)?,
        title: row.get(1)?,
        cwd: row.get(2)?,
        model: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        mode,
    })
}

pub(crate) fn stored_message_from_row(row: &Row<'_>) -> rusqlite::Result<StoredMessage> {
    let role_text: String = row.get(2)?;
    let role = role_from_db(&role_text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let searchable_content: String = row.get(3)?;
    let stored_content: Option<String> = row.get(4)?;
    let content = match stored_content {
        Some(stored_content) => {
            let encoded = stored_content.strip_prefix(CONTENT_PREFIX).ok_or_else(|| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(SessionError::InvalidInput(
                        "unknown message block format marker".into(),
                    )),
                )
            })?;
            serde_json::from_str::<Vec<ContentBlock>>(encoded).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?
        }
        None => vec![ContentBlock::Text {
            text: searchable_content,
        }],
    };

    Ok(StoredMessage {
        id: row.get(0)?,
        session_id: row.get(1)?,
        message: Message::with_content(role, content),
        created_at: row.get(5)?,
    })
}

fn searchable_text(content: &[ContentBlock]) -> String {
    let mut parts = Vec::new();
    for block in content {
        match block {
            ContentBlock::Text { text } | ContentBlock::ToolResult { content: text, .. } => {
                parts.push(text.clone());
            }
            ContentBlock::Image { .. } => {}
            ContentBlock::Document { filename, .. } => parts.push(filename.clone()),
            ContentBlock::ToolUse { name, input, .. } => {
                parts.push(name.clone());
                collect_searchable_value(input, &mut parts);
            }
        }
    }
    parts.join(" ")
}

fn collect_searchable_value(value: &Value, parts: &mut Vec<String>) {
    match value {
        Value::String(value) => parts.push(value.clone()),
        Value::Number(value) => parts.push(value.to_string()),
        Value::Bool(value) => parts.push(value.to_string()),
        Value::Array(values) => {
            for value in values {
                collect_searchable_value(value, parts);
            }
        }
        Value::Object(values) => {
            for value in values.values() {
                collect_searchable_value(value, parts);
            }
        }
        Value::Null => {}
    }
}

pub(crate) fn role_to_db(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

pub(crate) fn role_from_db(role: &str) -> std::result::Result<Role, SessionError> {
    match role {
        "system" => Ok(Role::System),
        "user" => Ok(Role::User),
        "assistant" => Ok(Role::Assistant),
        "tool" => Ok(Role::Tool),
        _ => Err(SessionError::UnknownRole(role.into())),
    }
}

#[cfg(unix)]
fn set_private_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(|error| {
        SessionError::InvalidInput(format!(
            "could not set permissions on {}: {error}",
            path.display()
        ))
    })
}

#[cfg(unix)]
fn restrict_sqlite_permissions(path: &Path) -> Result<()> {
    if path.exists() {
        set_private_mode(path, 0o600)?;
    }
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        let sidecar_path = std::path::PathBuf::from(sidecar);
        if sidecar_path.exists() {
            set_private_mode(&sidecar_path, 0o600)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nonius_protocol::ContentBlock;
    use serde_json::json;

    fn new_session(id: &str) -> NewSession {
        NewSession {
            id: id.into(),
            cwd: "/workspace".into(),
            model: Some("model-a".into()),
            title: Some("Task".into()),
        }
    }

    #[test]
    fn creates_reads_updates_and_deletes_sessions_and_messages() {
        let mut store = SessionStore::in_memory().unwrap();
        let created = store.create_session(new_session("s1")).unwrap();
        assert_eq!(store.get_session("s1").unwrap(), Some(created.clone()));
        assert_eq!(store.list_sessions().unwrap(), vec![created.clone()]);

        let message = Message::with_content(
            Role::Assistant,
            vec![
                ContentBlock::Text {
                    text: "done".into(),
                },
                ContentBlock::ToolUse {
                    id: "call-1".into(),
                    name: "read_file".into(),
                    input: json!({"path": "src/lib.rs"}),
                },
            ],
        );
        let saved_message = store.append_message("s1", message.clone()).unwrap();
        assert_eq!(saved_message.message, message);
        assert_eq!(store.messages("s1").unwrap(), vec![saved_message]);

        let mut changed = created.clone();
        changed.title = Some("New title".into());
        changed.cwd = "/workspace/nonius".into();
        changed.model = None;
        assert!(store.update_session(&changed).unwrap());
        let updated = store.get_session("s1").unwrap().unwrap();
        assert_eq!(updated.title.as_deref(), Some("New title"));
        assert_eq!(updated.cwd, "/workspace/nonius");
        assert_eq!(updated.model, None);
        assert_eq!(updated.created_at, created.created_at);

        assert!(store.delete_session("s1").unwrap());
        assert!(!store.delete_session("s1").unwrap());
        assert!(store.messages("s1").unwrap().is_empty());
    }

    #[test]
    fn rejects_invalid_and_duplicate_sessions_and_missing_message_parent() {
        let mut store = SessionStore::in_memory().unwrap();
        assert!(matches!(
            store.create_session(NewSession {
                id: " ".into(),
                cwd: "/workspace".into(),
                model: None,
                title: None,
            }),
            Err(SessionError::InvalidInput(_))
        ));

        store.create_session(new_session("s1")).unwrap();
        assert!(matches!(
            store.create_session(new_session("s1")),
            Err(SessionError::Sqlite(_))
        ));
        assert!(matches!(
            store.append_message("missing", Message::new(Role::User, "hello")),
            Err(SessionError::Sqlite(_))
        ));
        assert!(!store
            .update_session(&Session {
                id: "missing".into(),
                title: None,
                cwd: "/workspace".into(),
                model: None,
                created_at: 0,
                updated_at: 0,
                mode: SessionMode::Build,
            })
            .unwrap());
    }

    #[test]
    fn reads_legacy_plain_text_message_content() {
        let mut store = SessionStore::in_memory().unwrap();
        store.create_session(new_session("s1")).unwrap();
        store
            .connection
            .execute(
                "INSERT INTO messages(session_id, role, content, created_at)
                 VALUES ('s1', 'user', 'old text', 1)",
                [],
            )
            .unwrap();

        assert_eq!(
            store.messages("s1").unwrap()[0].message,
            Message::new(Role::User, "old text")
        );
    }

    #[test]
    fn reports_corrupt_versioned_message_content() {
        let mut store = SessionStore::in_memory().unwrap();
        store.create_session(new_session("s1")).unwrap();
        store
            .connection
            .execute(
                "INSERT INTO messages(session_id, role, content, content_blocks, created_at)
                 VALUES ('s1', 'user', 'corrupt text', 'nonius:blocks:v1:not-json', 1)",
                [],
            )
            .unwrap();

        assert!(matches!(store.messages("s1"), Err(SessionError::Sqlite(_))));
    }

    #[test]
    fn replaces_history_atomically_and_updates_full_text_index() {
        let mut store = SessionStore::in_memory().unwrap();
        store.create_session(new_session("s1")).unwrap();
        store
            .append_message("s1", Message::new(Role::User, "old searchable phrase"))
            .unwrap();

        let replaced = store
            .replace_messages(
                "s1",
                vec![
                    Message::new(Role::Assistant, "summary"),
                    Message::new(Role::User, "recent request"),
                ],
            )
            .unwrap();

        assert_eq!(
            replaced
                .iter()
                .map(|stored| stored.message.clone())
                .collect::<Vec<_>>(),
            vec![
                Message::new(Role::Assistant, "summary"),
                Message::new(Role::User, "recent request"),
            ]
        );
        assert!(store.search_messages("old", 10).unwrap().is_empty());
        assert_eq!(store.search_messages("recent", 10).unwrap().len(), 1);
    }

    #[test]
    fn refuses_to_replace_history_for_missing_session() {
        let mut store = SessionStore::in_memory().unwrap();

        assert!(matches!(
            store.replace_messages("missing", vec![Message::new(Role::Assistant, "summary")]),
            Err(SessionError::SessionNotFound(id)) if id == "missing"
        ));
    }

    #[test]
    fn auto_names_session_title_from_first_user_message() {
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
            .append_message("s1", Message::new(Role::User, "  fix   login bug\nmore"))
            .unwrap();
        store
            .append_message("s1", Message::new(Role::User, "second message"))
            .unwrap();
        assert_eq!(
            store.get_session("s1").unwrap().unwrap().title.as_deref(),
            Some("fix login bug")
        );

        store
            .create_session(NewSession {
                id: "s2".into(),
                cwd: "/workspace".into(),
                model: None,
                title: Some("Custom".into()),
            })
            .unwrap();
        store
            .append_message("s2", Message::new(Role::User, "should not overwrite"))
            .unwrap();
        assert_eq!(
            store.get_session("s2").unwrap().unwrap().title.as_deref(),
            Some("Custom")
        );
    }

    #[cfg(unix)]
    #[test]
    fn open_sets_private_permissions_on_dir_and_db() {
        use std::os::unix::fs::PermissionsExt;

        let temp = std::env::temp_dir().join(format!(
            "nonius-session-perms-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let nested = temp.join("private");
        let db_path = nested.join("sessions.sqlite3");
        let _store = SessionStore::open(&db_path).unwrap();

        let dir_mode = std::fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
        let db_mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&temp);
        assert_eq!(dir_mode, 0o700);
        assert_eq!(db_mode, 0o600);
    }

    #[test]
    fn open_enables_wal_and_busy_timeout() {
        let temp = std::env::temp_dir().join(format!(
            "nonius-session-wal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db_path = temp.join("sessions.sqlite3");
        let store = SessionStore::open(&db_path).unwrap();

        let journal_mode: String = store
            .connection
            .query_row("PRAGMA journal_mode;", [], |row| row.get(0))
            .unwrap();
        let busy_timeout_ms: i64 = store
            .connection
            .query_row("PRAGMA busy_timeout;", [], |row| row.get(0))
            .unwrap();
        drop(store);
        let _ = std::fs::remove_dir_all(&temp);
        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        assert!(busy_timeout_ms >= 5_000);
    }
}
