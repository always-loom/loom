//! Persistent Kanban task board stored in the session SQLite database.

use crate::store::{timestamp_now, Result, SessionError, SessionStore};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Backlog,
    InProgress,
    Review,
    Done,
}

impl TaskStatus {
    pub const ALL: [Self; 4] = [Self::Backlog, Self::InProgress, Self::Review, Self::Done];

    pub fn as_db(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::InProgress => "in_progress",
            Self::Review => "review",
            Self::Done => "done",
        }
    }

    pub fn from_db(value: &str) -> Result<Self> {
        match value {
            "backlog" => Ok(Self::Backlog),
            "in_progress" | "in-progress" => Ok(Self::InProgress),
            "review" => Ok(Self::Review),
            "done" => Ok(Self::Done),
            other => Err(SessionError::InvalidInput(format!(
                "unknown task status '{other}' (expected backlog, in_progress, review, or done)"
            ))),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Backlog => "Backlog",
            Self::InProgress => "In Progress",
            Self::Review => "Review",
            Self::Done => "Done",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Backlog => Self::InProgress,
            Self::InProgress => Self::Review,
            Self::Review => Self::Done,
            Self::Done => Self::Done,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Backlog => Self::Backlog,
            Self::InProgress => Self::Backlog,
            Self::Review => Self::InProgress,
            Self::Done => Self::Review,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub workspace: String,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub assigned_agent: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub parent_task_id: Option<String>,
    pub metadata: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTask {
    pub id: String,
    pub workspace: String,
    pub title: String,
    pub description: String,
    pub status: TaskStatus,
    pub assigned_agent: Option<String>,
    pub parent_task_id: Option<String>,
    pub metadata: Value,
}

impl NewTask {
    pub fn new(
        id: impl Into<String>,
        workspace: impl Into<String>,
        title: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            workspace: workspace.into(),
            title: title.into(),
            description: String::new(),
            status: TaskStatus::Backlog,
            assigned_agent: None,
            parent_task_id: None,
            metadata: Value::Object(serde_json::Map::new()),
        }
    }
}

impl SessionStore {
    pub fn create_task(&self, input: NewTask) -> Result<Task> {
        let id = require_non_empty(&input.id, "task id")?;
        let workspace = require_non_empty(&input.workspace, "task workspace")?;
        let title = require_non_empty(&input.title, "task title")?;
        let now = timestamp_now()?;
        let metadata_json = serde_json::to_string(&input.metadata)?;
        self.connection.execute(
            "INSERT INTO tasks(id, workspace, title, description, status, assigned_agent, created_at, updated_at, parent_task_id, metadata)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                id,
                workspace,
                title,
                input.description,
                input.status.as_db(),
                input.assigned_agent,
                now,
                now,
                input.parent_task_id,
                metadata_json,
            ],
        )?;
        Ok(Task {
            id: id.to_owned(),
            workspace: workspace.to_owned(),
            title: title.to_owned(),
            description: input.description,
            status: input.status,
            assigned_agent: input.assigned_agent,
            created_at: now,
            updated_at: now,
            parent_task_id: input.parent_task_id,
            metadata: input.metadata,
        })
    }

    pub fn get_task(&self, id: &str) -> Result<Option<Task>> {
        self.connection
            .query_row(
                "SELECT id, workspace, title, description, status, assigned_agent, created_at, updated_at, parent_task_id, metadata
                 FROM tasks WHERE id = ?1",
                params![id],
                task_from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_tasks(&self, workspace: &str) -> Result<Vec<Task>> {
        let mut stmt = self.connection.prepare(
            "SELECT id, workspace, title, description, status, assigned_agent, created_at, updated_at, parent_task_id, metadata
             FROM tasks WHERE workspace = ?1 ORDER BY updated_at DESC, id ASC",
        )?;
        let rows = stmt.query_map(params![workspace], task_from_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn update_task(&self, id: &str, title: &str, description: &str) -> Result<bool> {
        let title = require_non_empty(title, "task title")?;
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE tasks SET title = ?1, description = ?2, updated_at = ?3 WHERE id = ?4",
            params![title, description, now, id],
        )?;
        Ok(changed > 0)
    }

    pub fn transition_task(&self, id: &str, status: TaskStatus) -> Result<bool> {
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE tasks SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status.as_db(), now, id],
        )?;
        Ok(changed > 0)
    }

    pub fn assign_task_agent(&self, id: &str, agent: Option<&str>) -> Result<bool> {
        let agent = match agent {
            Some(name) => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_owned())
                }
            }
            None => None,
        };
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE tasks SET assigned_agent = ?1, updated_at = ?2 WHERE id = ?3",
            params![agent, now, id],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_task(&self, id: &str) -> Result<bool> {
        let changed = self
            .connection
            .execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }
}

fn require_non_empty<'a>(value: &'a str, label: &str) -> Result<&'a str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(SessionError::InvalidInput(format!(
            "{label} cannot be empty"
        )));
    }
    Ok(trimmed)
}

fn task_from_row(row: &Row<'_>) -> rusqlite::Result<Task> {
    let status_raw: String = row.get(4)?;
    let status = TaskStatus::from_db(&status_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let metadata_raw: String = row.get(9)?;
    let metadata: Value = serde_json::from_str(&metadata_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Task {
        id: row.get(0)?,
        workspace: row.get(1)?,
        title: row.get(2)?,
        description: row.get(3)?,
        status,
        assigned_agent: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        parent_task_id: row.get(8)?,
        metadata,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_persist_across_reopen_and_support_transitions_and_assignment() {
        let dir = std::env::temp_dir().join(format!(
            "nonius-tasks-test-{}-{}",
            std::process::id(),
            timestamp_now().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("sessions.sqlite3");

        {
            let store = SessionStore::open(&db).unwrap();
            let mut task = NewTask::new("t1", "/ws", "Implement board");
            task.description = "Add Kanban view".into();
            let created = store.create_task(task).unwrap();
            assert_eq!(created.status, TaskStatus::Backlog);
            assert!(store.transition_task("t1", TaskStatus::InProgress).unwrap());
            assert!(store.assign_task_agent("t1", Some("builder-1")).unwrap());
            assert!(store
                .update_task("t1", "Implement Kanban board", "Add TUI view")
                .unwrap());

            let mut child = NewTask::new("t2", "/ws", "Add tests");
            child.parent_task_id = Some("t1".into());
            store.create_task(child).unwrap();
        }

        // Reopen database and verify persistence.
        {
            let store = SessionStore::open(&db).unwrap();
            let t1 = store.get_task("t1").unwrap().unwrap();
            assert_eq!(t1.title, "Implement Kanban board");
            assert_eq!(t1.description, "Add TUI view");
            assert_eq!(t1.status, TaskStatus::InProgress);
            assert_eq!(t1.assigned_agent.as_deref(), Some("builder-1"));

            let t2 = store.get_task("t2").unwrap().unwrap();
            assert_eq!(t2.parent_task_id.as_deref(), Some("t1"));

            assert_eq!(store.list_tasks("/ws").unwrap().len(), 2);
            assert!(store.transition_task("t1", TaskStatus::Done).unwrap());
            assert_eq!(
                store.get_task("t1").unwrap().unwrap().status,
                TaskStatus::Done
            );

            assert!(store.delete_task("t2").unwrap());
            assert!(store.get_task("t2").unwrap().is_none());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_status_round_trips_and_rejects_invalid_values() {
        for status in TaskStatus::ALL {
            assert_eq!(TaskStatus::from_db(status.as_db()).unwrap(), status);
        }
        assert!(TaskStatus::from_db("invalid").is_err());
        assert_eq!(TaskStatus::Backlog.next(), TaskStatus::InProgress);
        assert_eq!(TaskStatus::InProgress.next(), TaskStatus::Review);
        assert_eq!(TaskStatus::Review.next(), TaskStatus::Done);
        assert_eq!(TaskStatus::Done.next(), TaskStatus::Done);
        assert_eq!(TaskStatus::Done.prev(), TaskStatus::Review);
        assert_eq!(TaskStatus::Backlog.prev(), TaskStatus::Backlog);
    }
}
