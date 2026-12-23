//! SQLite note storage isolated by workspace path.

use nonius_protocol::{NoniusError, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_NOTE_BYTES: usize = 512;
const MAX_NOTES: u32 = 64;
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS notes (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        workspace BLOB NOT NULL,
        text TEXT NOT NULL CHECK(length(CAST(text AS BLOB)) BETWEEN 1 AND 512),
        UNIQUE(workspace, text)
    );
    CREATE INDEX IF NOT EXISTS notes_workspace_id ON notes(workspace, id);
";

#[derive(Debug, PartialEq, Eq)]
pub struct MemoryNote {
    pub id: i64,
    pub text: String,
}

#[derive(Clone)]
pub struct MemoryStore {
    database: PathBuf,
    workspace: PathBuf,
}

impl MemoryStore {
    /// Prepare the path. The database is created on the first write.
    pub fn new(data_home: &Path, workspace: &Path) -> Result<Self> {
        let workspace = fs::canonicalize(workspace).map_err(|error| {
            NoniusError::Config(format!("memory workspace is unavailable: {error}"))
        })?;
        Ok(Self {
            database: data_home.join("memory.sqlite3"),
            workspace,
        })
    }

    pub(crate) fn workspace(&self) -> &Path {
        &self.workspace
    }

    fn workspace_key(&self) -> &[u8] {
        self.workspace.as_os_str().as_encoded_bytes()
    }

    pub fn list(&self) -> Result<Vec<MemoryNote>> {
        self.latest(MAX_NOTES)
    }

    pub(crate) fn latest(&self, limit: u32) -> Result<Vec<MemoryNote>> {
        if !self.exists()? {
            return Ok(Vec::new());
        }
        let mut connection = self.connect(OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let transaction = connection.transaction().map_err(database_error)?;
        // Readers may see the new file before the first transaction creates the schema.
        if !has_schema(&transaction)? {
            return Ok(Vec::new());
        }
        let mut query = transaction
            .prepare("SELECT id, text FROM notes WHERE workspace = ?1 ORDER BY id DESC LIMIT ?2")
            .map_err(database_error)?;
        let rows = query
            .query_map(params![self.workspace_key(), limit], |row| {
                Ok(MemoryNote {
                    id: row.get(0)?,
                    text: row.get(1)?,
                })
            })
            .map_err(database_error)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(database_error)
    }

    pub fn forget(&self, id: i64) -> Result<bool> {
        if !self.exists()? {
            return Ok(false);
        }
        let mut connection = self.connect(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        if !has_schema(&transaction)? {
            return Ok(false);
        }
        let removed = transaction
            .execute(
                "DELETE FROM notes WHERE workspace = ?1 AND id = ?2",
                params![self.workspace_key(), id],
            )
            .map_err(database_error)?;
        transaction.commit().map_err(database_error)?;
        Ok(removed != 0)
    }

    pub(crate) fn save(&self, note: &str, cancel: &CancellationToken) -> Result<i64> {
        if cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        if let Some(parent) = self
            .database
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            #[cfg(unix)]
            let parent_existed = parent.exists();
            fs::create_dir_all(parent).map_err(|error| {
                NoniusError::Internal(format!("memory data directory: {error}"))
            })?;
            #[cfg(unix)]
            if !parent_existed {
                set_private_mode(parent, 0o700)?;
            }
        }
        let mut connection =
            self.connect(OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE)?;
        #[cfg(unix)]
        set_private_mode(&self.database, 0o600)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;
        if cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        transaction.execute_batch(SCHEMA).map_err(database_error)?;
        let workspace = self.workspace_key();
        let existing = transaction
            .query_row(
                "SELECT id FROM notes WHERE workspace = ?1 AND text = ?2",
                params![workspace, note],
                |row| row.get(0),
            )
            .optional()
            .map_err(database_error)?;
        if let Some(id) = existing {
            return Ok(id);
        }
        let count: u32 = transaction
            .query_row(
                "SELECT count(*) FROM notes WHERE workspace = ?1",
                [workspace],
                |row| row.get(0),
            )
            .map_err(database_error)?;
        if count >= MAX_NOTES {
            return Err(NoniusError::Tool {
                name: "memory".into(),
                message: format!(
                    "workspace memory is full ({MAX_NOTES} notes); use `nonius memory forget <id>`"
                ),
            });
        }
        transaction
            .execute(
                "INSERT INTO notes (workspace, text) VALUES (?1, ?2)",
                params![workspace, note],
            )
            .map_err(database_error)?;
        let id = transaction.last_insert_rowid();
        if cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        transaction.commit().map_err(database_error)?;
        Ok(id)
    }

    fn exists(&self) -> Result<bool> {
        self.database
            .try_exists()
            .map_err(|error| NoniusError::Internal(format!("memory database: {error}")))
    }

    fn connect(&self, flags: OpenFlags) -> Result<Connection> {
        let connection =
            Connection::open_with_flags(&self.database, flags).map_err(database_error)?;
        connection
            .busy_timeout(Duration::from_secs(1))
            .map_err(database_error)?;
        Ok(connection)
    }
}

fn has_schema(connection: &Connection) -> Result<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'notes')",
            [],
            |row| row.get(0),
        )
        .map_err(database_error)
}

fn database_error(error: rusqlite::Error) -> NoniusError {
    NoniusError::Internal(format!("memory database: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestHome(PathBuf);

    impl TestHome {
        fn new() -> Self {
            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "nonius-memory-test-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn recalls_only_the_latest_notes_in_the_workspace() {
        let home = TestHome::new();
        let other_workspace = home.0.join("other");
        fs::create_dir(&other_workspace).unwrap();
        let left = MemoryStore::new(&home.0, &home.0).unwrap();
        let right = MemoryStore::new(&home.0, &other_workspace).unwrap();
        let cancel = CancellationToken::new();
        assert!(left.list().unwrap().is_empty());
        assert!(!left.forget(1).unwrap());
        assert!(!left.database.exists());

        for index in 1..=10 {
            left.save(&format!("note {index}"), &cancel).unwrap();
        }
        let other_id = right.save("other workspace note", &cancel).unwrap();
        assert!(!left.forget(other_id).unwrap());
        let reopened = MemoryStore::new(&home.0, &home.0.join(".")).unwrap();
        let notes = crate::recall::recall(reopened.clone(), &cancel)
            .await
            .unwrap();
        assert_eq!(
            notes,
            (3..=10)
                .rev()
                .map(|index| format!("note {index}"))
                .collect::<Vec<_>>()
        );
        assert!(right.forget(other_id).unwrap());
        assert!(!right.forget(other_id).unwrap());

        cancel.cancel();
        assert!(matches!(
            crate::recall::recall(reopened, &cancel).await,
            Err(NoniusError::Cancelled)
        ));
        assert!(matches!(
            left.save("cancelled note", &cancel),
            Err(NoniusError::Cancelled)
        ));
        assert_eq!(left.list().unwrap().len(), 10);
    }

    #[test]
    fn concurrent_writes_deduplicate_and_limits_do_not_evict() {
        let home = TestHome::new();
        let store = MemoryStore::new(&home.0, &home.0).unwrap();
        let cancel = CancellationToken::new();
        let left = store.clone();
        let first =
            std::thread::spawn(move || left.save("same note", &CancellationToken::new()).unwrap());
        let id = store.save("same note", &cancel).unwrap();
        assert_eq!(id, first.join().unwrap());

        for index in 1..MAX_NOTES {
            store.save(&format!("note {index}"), &cancel).unwrap();
        }
        assert!(store.save("one too many", &cancel).is_err());
        assert_eq!(store.save("same note", &cancel).unwrap(), id);
        assert!(store.forget(id).unwrap());
        assert!(store.save("one more", &cancel).unwrap() > id);
        assert_eq!(store.list().unwrap().len(), MAX_NOTES as usize);
    }

    #[cfg(unix)]
    #[test]
    fn save_sets_private_permissions_on_dir_and_db() {
        use std::os::unix::fs::PermissionsExt;

        let home = TestHome::new();
        let nested = home.0.join("private");
        let store = MemoryStore::new(&nested, &home.0).unwrap();
        let cancel = CancellationToken::new();
        store.save("secret note", &cancel).unwrap();

        let dir_mode = fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        let db_mode = fs::metadata(&store.database).unwrap().permissions().mode() & 0o777;
        assert_eq!(db_mode, 0o600);
    }
}

#[cfg(unix)]
fn set_private_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| NoniusError::Internal(format!("memory permissions: {error}")))
}
