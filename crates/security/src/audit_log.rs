//! JSON Lines audit log for tool calls containing only permitted metadata.

use crate::secrets::SecretScanner;
use nonius_protocol::{NoniusError, Result};
use serde::Serialize;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct AuditLog {
    path: PathBuf,
    scanner: Arc<SecretScanner>,
}

impl std::fmt::Debug for AuditLog {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuditLog")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct ToolAudit {
    id: String,
    session_id: String,
    turn_id: u64,
    tool: String,
    timestamp_ms: u64,
    outcome: ToolOutcome,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOutcome {
    Started,
    Succeeded,
    Failed,
    Blocked,
    Cancelled,
}

impl AuditLog {
    pub fn new(path: PathBuf, scanner: Arc<SecretScanner>) -> Self {
        Self { path, scanner }
    }

    pub async fn begin(&self, session_id: &str, turn_id: u64, tool: &str) -> Result<ToolAudit> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| NoniusError::Internal(format!("audit clock: {error}")))?;
        let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let record = ToolAudit {
            id: format!("{}-{}-{sequence}", std::process::id(), time.as_nanos()),
            session_id: self.label(session_id),
            turn_id,
            tool: self.label(tool),
            timestamp_ms: u64::try_from(time.as_millis()).unwrap_or(u64::MAX),
            outcome: ToolOutcome::Started,
        };
        self.append(record.clone()).await?;
        Ok(record)
    }

    fn label(&self, value: &str) -> String {
        self.scanner.redact(value)
    }

    pub async fn finish(&self, mut record: ToolAudit, outcome: ToolOutcome) -> Result<()> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| NoniusError::Internal(format!("audit clock: {error}")))?;
        record.timestamp_ms = u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        record.outcome = outcome;
        self.append(record).await
    }

    async fn append(&self, record: ToolAudit) -> Result<()> {
        let path = self.path.clone();
        let scanner = Arc::clone(&self.scanner);
        tokio::task::spawn_blocking(move || {
            let json = serde_json::to_string(&record)
                .map_err(|error| NoniusError::Internal(format!("audit serialization: {error}")))?;
            let mut line = scanner.redact(&json).into_bytes();
            line.push(b'\n');
            write_line(&path, &line).map_err(|error| {
                NoniusError::Internal(format!("audit log could not be written: {error}"))
            })
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("audit log task failed: {error}")))?
    }
}

fn write_line(path: &std::path::Path, line: &[u8]) -> io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    loop {
        match fs4::FileExt::try_lock(&file) {
            Ok(()) => return file.write_all(line),
            Err(fs4::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_appends_keep_each_json_record_intact() {
        let path = std::env::temp_dir().join(format!(
            "nonius-audit-test-{}-{}.jsonl",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::thread::scope(|scope| {
            for worker in 0..4 {
                let path = &path;
                scope.spawn(move || {
                    for sequence in 0..10 {
                        let line = format!("{{\"worker\":{worker},\"sequence\":{sequence}}}\n");
                        write_line(path, line.as_bytes()).unwrap();
                    }
                });
            }
        });
        let contents = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let keys = contents
            .lines()
            .map(|line| {
                let record: serde_json::Value = serde_json::from_str(line).unwrap();
                (
                    record["worker"].as_u64().unwrap(),
                    record["sequence"].as_u64().unwrap(),
                )
            })
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(keys.len(), 40);
    }

    #[test]
    fn redacts_secret_tokens_in_written_audit_log() {
        let path = std::env::temp_dir().join(format!(
            "nonius-audit-redact-{}-{}.jsonl",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let scanner = Arc::new(SecretScanner::new().unwrap());
        let log = AuditLog::new(path.clone(), scanner);
        let secret = format!("sk-{}", "a1B2c3D4e5F6g7H8i9J0k1L2");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let record = log
                .begin(&format!("sess-{secret}"), 1, &format!("tool:{secret}"))
                .await
                .unwrap();
            log.finish(record, ToolOutcome::Succeeded).await.unwrap();
        });
        let contents = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(!contents.contains(&secret), "secret leaked: {contents}");
        assert!(
            contents.contains("[REDACTED]"),
            "expected [REDACTED]: {contents}"
        );
        for line in contents.lines() {
            let parsed: serde_json::Value = serde_json::from_str(line).unwrap();
            assert!(parsed["session_id"]
                .as_str()
                .unwrap()
                .contains("[REDACTED]"));
            assert!(parsed["tool"].as_str().unwrap().contains("[REDACTED]"));
        }
    }
}
