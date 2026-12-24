//! Durable background jobs queue persisted in the session SQLite database.
//!
//! Safety invariant: jobs that require permission/sandbox/network approval while
//! no interactive approver is attached MUST transition to
//! [`JobStatus::AwaitingApproval`] and NEVER auto-approve.

use crate::store::{timestamp_now, Result, SessionError, SessionStore};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

/// Maximum size of a single background job log file (256 KiB).
pub const MAX_JOB_LOG_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    #[default]
    Queued,
    Running,
    AwaitingApproval,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub const ALL: [Self; 7] = [
        Self::Queued,
        Self::Running,
        Self::AwaitingApproval,
        Self::Paused,
        Self::Completed,
        Self::Failed,
        Self::Cancelled,
    ];

    pub fn as_db(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_db(value: &str) -> Result<Self> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "awaiting_approval" => Ok(Self::AwaitingApproval),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(SessionError::InvalidInput(format!(
                "unknown background job status '{other}'"
            ))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundJob {
    pub id: String,
    pub workspace: String,
    pub command_or_prompt: String,
    pub schedule: Option<String>,
    pub status: JobStatus,
    pub log_path: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub exit_code: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewBackgroundJob {
    pub id: String,
    pub workspace: String,
    pub command_or_prompt: String,
    pub schedule: Option<String>,
    pub log_path: String,
}

/// Resolve the default bounded log path under `$NONIUS_HOME/jobs/<id>.log`.
pub fn default_job_log_path(nonius_home: &Path, job_id: &str) -> PathBuf {
    let safe_id: String = job_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    nonius_home.join("jobs").join(format!("{safe_id}.log"))
}

/// Append `chunk` to `log_path`, capping total file size at `max_bytes`.
/// Returns `Ok(true)` if bytes were written or `Ok(false)` when already at cap.
pub fn append_bounded_job_log(
    log_path: &Path,
    chunk: &[u8],
    max_bytes: u64,
) -> std::io::Result<bool> {
    if let Some(parent) = log_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let current_len = fs::metadata(log_path).map(|m| m.len()).unwrap_or(0);
    if current_len >= max_bytes {
        return Ok(false);
    }
    let allowed = (max_bytes - current_len) as usize;
    let slice = &chunk[..chunk.len().min(allowed)];
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    file.write_all(slice)?;
    Ok(true)
}

impl SessionStore {
    pub fn enqueue_job(&self, input: NewBackgroundJob) -> Result<BackgroundJob> {
        let id = require_non_empty(&input.id, "job id")?;
        let workspace = require_non_empty(&input.workspace, "job workspace")?;
        let cmd = require_non_empty(&input.command_or_prompt, "job command_or_prompt")?;
        let log_path = require_non_empty(&input.log_path, "job log_path")?;
        let now = timestamp_now()?;
        self.connection.execute(
            "INSERT INTO background_jobs(id, workspace, command_or_prompt, schedule, status, log_path, created_at, updated_at, exit_code)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
            params![
                id,
                workspace,
                cmd,
                input.schedule,
                JobStatus::Queued.as_db(),
                log_path,
                now,
                now,
            ],
        )?;
        Ok(BackgroundJob {
            id: id.to_owned(),
            workspace: workspace.to_owned(),
            command_or_prompt: cmd.to_owned(),
            schedule: input.schedule,
            status: JobStatus::Queued,
            log_path: log_path.to_owned(),
            created_at: now,
            updated_at: now,
            exit_code: None,
        })
    }

    pub fn get_job(&self, id: &str) -> Result<Option<BackgroundJob>> {
        self.connection
            .query_row(
                "SELECT id, workspace, command_or_prompt, schedule, status, log_path, created_at, updated_at, exit_code
                 FROM background_jobs WHERE id = ?1",
                params![id],
                job_from_row,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_jobs(&self, workspace: Option<&str>) -> Result<Vec<BackgroundJob>> {
        match workspace {
            Some(ws) => {
                let mut stmt = self.connection.prepare(
                    "SELECT id, workspace, command_or_prompt, schedule, status, log_path, created_at, updated_at, exit_code
                     FROM background_jobs WHERE workspace = ?1 ORDER BY updated_at DESC, id ASC",
                )?;
                let rows = stmt.query_map(params![ws], job_from_row)?;
                rows.collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(Into::into)
            }
            None => {
                let mut stmt = self.connection.prepare(
                    "SELECT id, workspace, command_or_prompt, schedule, status, log_path, created_at, updated_at, exit_code
                     FROM background_jobs ORDER BY updated_at DESC, id ASC",
                )?;
                let rows = stmt.query_map([], job_from_row)?;
                rows.collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(Into::into)
            }
        }
    }

    pub fn update_job_status(
        &self,
        id: &str,
        status: JobStatus,
        exit_code: Option<i64>,
    ) -> Result<bool> {
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE background_jobs SET status = ?1, exit_code = ?2, updated_at = ?3 WHERE id = ?4",
            params![status.as_db(), exit_code, now, id],
        )?;
        Ok(changed > 0)
    }

    /// Pause a background job awaiting explicit user approval (never auto-approve).
    pub fn pause_job_for_approval(&self, id: &str, reason: &str) -> Result<bool> {
        if let Some(job) = self.get_job(id)? {
            let line = format!("[awaiting_approval] {reason}\n");
            let _ = append_bounded_job_log(
                Path::new(&job.log_path),
                line.as_bytes(),
                MAX_JOB_LOG_BYTES,
            );
        }
        self.update_job_status(id, JobStatus::AwaitingApproval, None)
    }

    pub fn cancel_job(&self, id: &str) -> Result<bool> {
        self.update_job_status(id, JobStatus::Cancelled, None)
    }

    pub fn resume_job(&self, id: &str) -> Result<bool> {
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE background_jobs
             SET status = ?1, exit_code = NULL, updated_at = ?2
             WHERE id = ?3 AND status IN ('paused', 'awaiting_approval', 'failed', 'cancelled')",
            params![JobStatus::Queued.as_db(), now, id],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_job(&self, id: &str) -> Result<bool> {
        let changed = self
            .connection
            .execute("DELETE FROM background_jobs WHERE id = ?1", params![id])?;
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

fn job_from_row(row: &Row<'_>) -> rusqlite::Result<BackgroundJob> {
    let status_raw: String = row.get(4)?;
    let status = JobStatus::from_db(&status_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(BackgroundJob {
        id: row.get(0)?,
        workspace: row.get(1)?,
        command_or_prompt: row.get(2)?,
        schedule: row.get(3)?,
        status,
        log_path: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        exit_code: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_enqueue_survive_reopen_pause_cancel_and_resume() {
        let dir = std::env::temp_dir().join(format!(
            "nonius-jobs-test-{}-{}",
            std::process::id(),
            timestamp_now().unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("sessions.sqlite3");
        let log_path = default_job_log_path(&dir, "job/1");

        {
            let store = SessionStore::open(&db).unwrap();
            let job = store
                .enqueue_job(NewBackgroundJob {
                    id: "job-1".into(),
                    workspace: "/ws".into(),
                    command_or_prompt: "cargo test".into(),
                    schedule: Some("0 * * * *".into()),
                    log_path: log_path.to_string_lossy().into_owned(),
                })
                .unwrap();
            assert_eq!(job.status, JobStatus::Queued);
            assert!(store
                .pause_job_for_approval("job-1", "requires shell approval")
                .unwrap());
        }

        // Reopen database and confirm durable state (never auto-approved).
        {
            let store = SessionStore::open(&db).unwrap();
            let job = store.get_job("job-1").unwrap().unwrap();
            assert_eq!(job.status, JobStatus::AwaitingApproval);
            let log = fs::read_to_string(&log_path).unwrap();
            assert!(log.contains("requires shell approval"));

            assert!(store.cancel_job("job-1").unwrap());
            assert_eq!(
                store.get_job("job-1").unwrap().unwrap().status,
                JobStatus::Cancelled
            );

            assert!(store.resume_job("job-1").unwrap());
            assert_eq!(
                store.get_job("job-1").unwrap().unwrap().status,
                JobStatus::Queued
            );
        }

        // Bounded log cap enforcement.
        let capped = dir.join("capped.log");
        assert!(append_bounded_job_log(&capped, b"1234567890", 6).unwrap());
        assert_eq!(fs::read(&capped).unwrap(), b"123456");
        assert!(!append_bounded_job_log(&capped, b"more", 6).unwrap());
        assert_eq!(fs::read(&capped).unwrap(), b"123456");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn job_status_round_trips_all_variants() {
        for status in JobStatus::ALL {
            assert_eq!(JobStatus::from_db(status.as_db()).unwrap(), status);
        }
        assert!(JobStatus::from_db("bogus").is_err());
    }
}
