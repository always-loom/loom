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

/// Resolve a collision-free, case-insensitive-safe bounded log path under
/// `$NONIUS_HOME/jobs/<prefix>-<fnv1a64>.log`.
pub fn default_job_log_path(nonius_home: &Path, job_id: &str) -> PathBuf {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in job_id.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let safe_prefix: String = job_id
        .chars()
        .take(40)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    nonius_home
        .join("jobs")
        .join(format!("{safe_prefix}-{hash:016x}.log"))
}

/// Append `chunk` to `log_path`, capping total file size at `max_bytes`.
/// If `chunk` is valid UTF-8, truncation backs up to a valid UTF-8 character boundary.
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
    let mut end = chunk.len().min(allowed);
    if end < chunk.len() && std::str::from_utf8(chunk).is_ok() {
        while end > 0 && std::str::from_utf8(&chunk[..end]).is_err() {
            end -= 1;
        }
    }
    if end == 0 {
        return Ok(false);
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    file.write_all(&chunk[..end])?;
    Ok(true)
}

/// Read up to `max_bytes` from a job log file using lossy UTF-8 decoding.
/// Returns `Ok(String::new())` only if the file does not exist yet; surfaces other I/O errors.
pub fn read_bounded_job_log(log_path: &Path, max_bytes: u64) -> std::io::Result<String> {
    use std::io::Read;
    let file = match fs::File::open(log_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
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
        let clear_lease = matches!(
            status,
            JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled
        );
        let changed = if clear_lease {
            self.connection.execute(
                "UPDATE background_jobs
                 SET status = ?1, exit_code = ?2, lease_owner = NULL, lease_expires_at = NULL, updated_at = ?3
                 WHERE id = ?4",
                params![status.as_db(), exit_code, now, id],
            )?
        } else {
            self.connection.execute(
                "UPDATE background_jobs SET status = ?1, exit_code = ?2, updated_at = ?3 WHERE id = ?4",
                params![status.as_db(), exit_code, now, id],
            )?
        };
        Ok(changed > 0)
    }

    /// Owner-fenced worker transition to a terminal state (`completed` or `failed`).
    /// Returns `Ok(false)` if another worker reclaimed the job or it is no longer running.
    pub fn finish_job_by_owner(
        &self,
        id: &str,
        owner: &str,
        status: JobStatus,
        exit_code: Option<i64>,
    ) -> Result<bool> {
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE background_jobs
             SET status = ?1, exit_code = ?2, lease_owner = NULL, lease_expires_at = NULL, updated_at = ?3
             WHERE id = ?4 AND status = 'running' AND lease_owner = ?5",
            params![status.as_db(), exit_code, now, id, owner],
        )?;
        Ok(changed > 0)
    }

    /// Owner-fenced pause awaiting explicit approval. Clears lease metadata.
    /// Returns `Ok(false)` if a stale worker attempts to update a job reclaimed by another worker.
    pub fn pause_job_for_approval_by_owner(
        &self,
        id: &str,
        owner: &str,
        reason: &str,
    ) -> Result<bool> {
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE background_jobs
             SET status = ?1, exit_code = NULL, lease_owner = NULL, lease_expires_at = NULL, updated_at = ?2
             WHERE id = ?3 AND status = 'running' AND lease_owner = ?4",
            params![JobStatus::AwaitingApproval.as_db(), now, id, owner],
        )?;
        if changed > 0 {
            if let Some(job) = self.get_job(id)? {
                let line = format!("[awaiting_approval] {reason}\n");
                let _ = append_bounded_job_log(
                    Path::new(&job.log_path),
                    line.as_bytes(),
                    MAX_JOB_LOG_BYTES,
                );
            }
        }
        Ok(changed > 0)
    }

    /// Pause a background job awaiting explicit user approval (never auto-approve).
    /// Only transitions from `queued` or `running`; terminal states are preserved.
    pub fn pause_job_for_approval(&self, id: &str, reason: &str) -> Result<bool> {
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE background_jobs
             SET status = ?1, exit_code = NULL, lease_owner = NULL, lease_expires_at = NULL, updated_at = ?2
             WHERE id = ?3 AND status IN ('queued', 'running')",
            params![JobStatus::AwaitingApproval.as_db(), now, id],
        )?;
        if changed > 0 {
            if let Some(job) = self.get_job(id)? {
                let line = format!("[awaiting_approval] {reason}\n");
                let _ = append_bounded_job_log(
                    Path::new(&job.log_path),
                    line.as_bytes(),
                    MAX_JOB_LOG_BYTES,
                );
            }
        }
        Ok(changed > 0)
    }

    /// Cancel a non-terminal background job. Terminal states (`completed`, `failed`,
    /// `cancelled`) are never overwritten and preserve their `exit_code`.
    pub fn cancel_job(&self, id: &str) -> Result<bool> {
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE background_jobs
             SET status = ?1, lease_owner = NULL, lease_expires_at = NULL, updated_at = ?2
             WHERE id = ?3 AND status IN ('queued', 'running', 'awaiting_approval', 'paused')",
            params![JobStatus::Cancelled.as_db(), now, id],
        )?;
        Ok(changed > 0)
    }

    /// Atomically claim the next queued job for execution with a lease owner and expiry.
    /// Two concurrent workers can never claim the same job.
    pub fn claim_next_queued_job_with_lease(
        &self,
        workspace: Option<&str>,
        owner: &str,
        lease_secs: i64,
    ) -> Result<Option<BackgroundJob>> {
        self.connection.execute_batch("BEGIN IMMEDIATE;")?;
        let outcome = (|| -> Result<Option<BackgroundJob>> {
            let next_id: Option<String> = match workspace {
                Some(ws) => self
                    .connection
                    .query_row(
                        "SELECT id FROM background_jobs
                         WHERE status = 'queued' AND workspace = ?1
                         ORDER BY created_at ASC, id ASC LIMIT 1",
                        params![ws],
                        |r| r.get(0),
                    )
                    .optional()?,
                None => self
                    .connection
                    .query_row(
                        "SELECT id FROM background_jobs
                         WHERE status = 'queued'
                         ORDER BY created_at ASC, id ASC LIMIT 1",
                        [],
                        |r| r.get(0),
                    )
                    .optional()?,
            };
            let Some(id) = next_id else {
                return Ok(None);
            };
            let now = timestamp_now()?;
            let expires_at = now.saturating_add(lease_secs.max(1));
            let updated = self.connection.execute(
                "UPDATE background_jobs
                 SET status = 'running', lease_owner = ?1, lease_expires_at = ?2, updated_at = ?3
                 WHERE id = ?4 AND status = 'queued'",
                params![owner, expires_at, now, id],
            )?;
            if updated > 0 {
                self.connection
                    .query_row(
                        "SELECT id, workspace, command_or_prompt, schedule, status, log_path, created_at, updated_at, exit_code
                         FROM background_jobs WHERE id = ?1",
                        params![id],
                        job_from_row,
                    )
                    .optional()
                    .map_err(Into::into)
            } else {
                Ok(None)
            }
        })();
        match outcome {
            Ok(job) => {
                self.connection.execute_batch("COMMIT;")?;
                Ok(job)
            }
            Err(err) => {
                let _ = self.connection.execute_batch("ROLLBACK;");
                Err(err)
            }
        }
    }

    /// Atomically claim the next queued job with a default 5-minute lease.
    pub fn claim_next_queued_job(&self, workspace: Option<&str>) -> Result<Option<BackgroundJob>> {
        self.claim_next_queued_job_with_lease(workspace, "default", 300)
    }

    /// Extend the lease heartbeat for a running job owned by `owner`.
    pub fn heartbeat_job_lease(&self, id: &str, owner: &str, lease_secs: i64) -> Result<bool> {
        let now = timestamp_now()?;
        let expires_at = now.saturating_add(lease_secs.max(1));
        let changed = self.connection.execute(
            "UPDATE background_jobs
             SET lease_expires_at = ?1, updated_at = ?2
             WHERE id = ?3 AND status = 'running' AND lease_owner = ?4",
            params![expires_at, now, id, owner],
        )?;
        Ok(changed > 0)
    }

    /// Recover jobs left in `running` state whose lease has expired.
    /// Active jobs owned by a live worker (unexpired lease) are NEVER reclaimed.
    pub fn recover_interrupted_jobs(&self) -> Result<usize> {
        let now = timestamp_now()?;
        let changed = self.connection.execute(
            "UPDATE background_jobs
             SET status = 'queued', lease_owner = NULL, lease_expires_at = NULL, updated_at = ?1
             WHERE status = 'running' AND (lease_expires_at IS NULL OR lease_expires_at <= ?1)",
            params![now],
        )?;
        Ok(changed)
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

    #[test]
    fn log_paths_are_collision_free_and_utf8_safe_and_terminal_states_stick() {
        let dir = std::env::temp_dir().join(format!("nonius-jobs-r8-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Collision-free across punctuation & casing.
        let p1 = default_job_log_path(&dir, "job/1");
        let p2 = default_job_log_path(&dir, "job_1");
        let p3 = default_job_log_path(&dir, "JOB_1");
        assert_ne!(p1, p2);
        assert_ne!(p2, p3);

        // UTF-8 boundary-safe truncation (4-byte emoji).
        let utf8_log = dir.join("utf8.log");
        assert!(append_bounded_job_log(&utf8_log, "a😀b".as_bytes(), 3).unwrap());
        let raw = fs::read(&utf8_log).unwrap();
        assert_eq!(std::str::from_utf8(&raw).unwrap(), "a");
        assert_eq!(read_bounded_job_log(&utf8_log, 64).unwrap(), "a");

        // Terminal state cannot be overwritten by cancel or pause.
        let store = SessionStore::open(dir.join("sessions.sqlite3")).unwrap();
        store
            .enqueue_job(NewBackgroundJob {
                id: "done-1".into(),
                workspace: "/ws".into(),
                command_or_prompt: "echo ok".into(),
                schedule: None,
                log_path: p1.to_string_lossy().into_owned(),
            })
            .unwrap();
        assert!(store
            .update_job_status("done-1", JobStatus::Completed, Some(0))
            .unwrap());
        assert!(!store.cancel_job("done-1").unwrap());
        assert!(!store.pause_job_for_approval("done-1", "late").unwrap());
        let job = store.get_job("done-1").unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Completed);
        assert_eq!(job.exit_code, Some(0));

        // Claim & recovery semantics.
        store
            .enqueue_job(NewBackgroundJob {
                id: "q-1".into(),
                workspace: "/ws".into(),
                command_or_prompt: "echo hi".into(),
                schedule: None,
                log_path: p2.to_string_lossy().into_owned(),
            })
            .unwrap();
        let claimed = store
            .claim_next_queued_job_with_lease(Some("/ws"), "worker-a", 60)
            .unwrap()
            .unwrap();
        assert_eq!(claimed.id, "q-1");
        assert_eq!(claimed.status, JobStatus::Running);
        assert!(store.claim_next_queued_job(Some("/ws")).unwrap().is_none());
        // Live lease is NOT reclaimed.
        assert_eq!(store.recover_interrupted_jobs().unwrap(), 0);
        assert!(store.heartbeat_job_lease("q-1", "worker-a", 120).unwrap());
        assert!(!store.heartbeat_job_lease("q-1", "worker-b", 120).unwrap());
        // Force lease expiry and confirm recovery re-queues the job.
        store
            .connection
            .execute(
                "UPDATE background_jobs SET lease_expires_at = 0 WHERE id = 'q-1'",
                [],
            )
            .unwrap();
        assert_eq!(store.recover_interrupted_jobs().unwrap(), 1);
        assert_eq!(
            store.get_job("q-1").unwrap().unwrap().status,
            JobStatus::Queued
        );

        // Stale worker fencing: worker-b reclaims after expiry; worker-a cannot overwrite.
        let reclaimed = store
            .claim_next_queued_job_with_lease(Some("/ws"), "worker-b", 60)
            .unwrap()
            .unwrap();
        assert_eq!(reclaimed.id, "q-1");
        assert!(!store
            .pause_job_for_approval_by_owner("q-1", "worker-a", "stale pause")
            .unwrap());
        assert!(!store
            .finish_job_by_owner("q-1", "worker-a", JobStatus::Completed, Some(0))
            .unwrap());
        assert_eq!(
            store.get_job("q-1").unwrap().unwrap().status,
            JobStatus::Running
        );
        // Active owner worker-b succeeds and clears lease metadata.
        assert!(store
            .finish_job_by_owner("q-1", "worker-b", JobStatus::Completed, Some(0))
            .unwrap());
        assert_eq!(
            store.get_job("q-1").unwrap().unwrap().status,
            JobStatus::Completed
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
