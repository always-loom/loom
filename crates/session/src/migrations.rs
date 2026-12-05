//! Migrasi skema SQLite berbasis `PRAGMA user_version`.
//!
//! Aturan: jangan ubah migrasi yang sudah dirilis; tambahkan versi baru di akhir `MIGRATIONS`.
use rusqlite::Connection;
use std::fmt;

pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "sessions_messages_usage",
        sql: "
        CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            title TEXT,
            cwd TEXT NOT NULL,
            model TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX idx_messages_session ON messages(session_id, id);
        CREATE TABLE usage (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            model TEXT,
            input_tokens INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            cache_read_tokens INTEGER NOT NULL DEFAULT 0,
            cache_write_tokens INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX idx_usage_session ON usage(session_id);
        ",
    },
    Migration {
        version: 2,
        name: "messages_fts",
        sql: "
        CREATE VIRTUAL TABLE messages_fts USING fts5(content, content='messages', content_rowid='id');
        CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
            INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content);
        END;
        CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
            INSERT INTO messages_fts(messages_fts, rowid, content) VALUES ('delete', old.id, old.content);
        END;
        CREATE TRIGGER messages_au AFTER UPDATE ON messages BEGIN
            INSERT INTO messages_fts(messages_fts, rowid, content) VALUES ('delete', old.id, old.content);
            INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content);
        END;
        INSERT INTO messages_fts(messages_fts) VALUES ('rebuild');
        ",
    },
    Migration {
        version: 3,
        name: "structured_message_content",
        sql: "
        ALTER TABLE messages ADD COLUMN content_blocks TEXT;
        ",
    },
];

#[derive(Debug)]
pub enum MigrateError {
    Sqlite(rusqlite::Error),
    /// Database dibuat oleh versi loom yang lebih baru.
    TooNew {
        db: u32,
        app: u32,
    },
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MigrateError::Sqlite(e) => write!(f, "sqlite: {e}"),
            MigrateError::TooNew { db, app } => write!(
                f,
                "database versi {db} lebih baru dari aplikasi (versi {app}); perbarui loom"
            ),
        }
    }
}

impl std::error::Error for MigrateError {}

impl From<rusqlite::Error> for MigrateError {
    fn from(e: rusqlite::Error) -> Self {
        MigrateError::Sqlite(e)
    }
}

pub fn latest_version() -> u32 {
    MIGRATIONS.last().map_or(0, |m| m.version)
}

pub fn current_version(conn: &Connection) -> rusqlite::Result<u32> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

/// Terapkan migrasi yang belum jalan (masing-masing dalam satu transaksi).
/// Mengembalikan versi skema setelah migrasi.
pub fn migrate(conn: &mut Connection) -> Result<u32, MigrateError> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let current = current_version(conn)?;
    if current > latest_version() {
        return Err(MigrateError::TooNew {
            db: current,
            app: latest_version(),
        });
    }
    for m in MIGRATIONS.iter().filter(|m| m.version > current) {
        let tx = conn.transaction()?;
        tx.execute_batch(m.sql)?;
        tx.pragma_update(None, "user_version", m.version)?;
        tx.commit()?;
    }
    Ok(current_version(conn)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        migrate(&mut c).unwrap();
        c
    }

    #[test]
    fn versions_are_contiguous_from_one() {
        for (i, m) in MIGRATIONS.iter().enumerate() {
            assert_eq!(
                m.version as usize,
                i + 1,
                "migrasi {} tidak berurutan",
                m.name
            );
        }
    }

    #[test]
    fn migrate_is_idempotent() {
        let mut c = Connection::open_in_memory().unwrap();
        assert_eq!(migrate(&mut c).unwrap(), latest_version());
        assert_eq!(migrate(&mut c).unwrap(), latest_version());
    }

    #[test]
    fn full_text_search_finds_messages() {
        let c = fresh();
        c.execute(
            "INSERT INTO sessions(id, cwd, created_at, updated_at) VALUES ('s1','/tmp',0,0)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO messages(session_id, role, content, created_at) VALUES ('s1','user','tolong perbaiki bug login',0)", []).unwrap();
        let hits: i64 = c
            .query_row(
                "SELECT count(*) FROM messages_fts WHERE messages_fts MATCH 'login'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
        c.execute("DELETE FROM messages", []).unwrap();
        let hits: i64 = c
            .query_row(
                "SELECT count(*) FROM messages_fts WHERE messages_fts MATCH 'login'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 0);
    }

    #[test]
    fn deleting_session_cascades() {
        let c = fresh();
        c.execute(
            "INSERT INTO sessions(id, cwd, created_at, updated_at) VALUES ('s1','/tmp',0,0)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO messages(session_id, role, content, created_at) VALUES ('s1','user','x',0)", []).unwrap();
        c.execute("DELETE FROM sessions WHERE id='s1'", []).unwrap();
        let n: i64 = c
            .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn refuses_database_from_newer_app() {
        let mut c = Connection::open_in_memory().unwrap();
        c.pragma_update(None, "user_version", latest_version() + 1)
            .unwrap();
        assert!(matches!(migrate(&mut c), Err(MigrateError::TooNew { .. })));
    }

    #[test]
    fn migration_from_v2_preserves_existing_fts_and_adds_content_blocks() {
        let mut connection = Connection::open_in_memory().unwrap();
        for migration in MIGRATIONS.iter().take(2) {
            connection.execute_batch(migration.sql).unwrap();
            connection
                .pragma_update(None, "user_version", migration.version)
                .unwrap();
        }
        connection
            .execute(
                "INSERT INTO sessions(id, cwd, created_at, updated_at)
                 VALUES ('s1', '/workspace', 1, 1)",
                [],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO messages(session_id, role, content, created_at)
                 VALUES ('s1', 'user', 'legacy search phrase', 1)",
                [],
            )
            .unwrap();

        assert_eq!(migrate(&mut connection).unwrap(), 3);
        let content_blocks_column: i64 = connection
            .query_row(
                "SELECT count(*) FROM pragma_table_info('messages')
             WHERE name = 'content_blocks'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(content_blocks_column, 1);
        let legacy_hit: i64 = connection
            .query_row(
                "SELECT count(*) FROM messages_fts WHERE messages_fts MATCH 'phrase'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(legacy_hit, 1);
    }
}
