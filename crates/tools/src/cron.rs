//! Persistent workspace cron jobs. Jobs run through Nonius's approved, sandboxed shell.

use crate::{parse_arguments, shell::ShellTool, Tool, ToolContext, ToolDefinition, ToolOutput};
use async_trait::async_trait;
use nonius_permission::{PermissionManager, PermissionOutcome, PermissionRequest};
use nonius_protocol::{op::Approval, NoniusError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

const TOOL: &str = "cronjob_manage";
const STORE: &str = ".nonius/cron/jobs.json";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CronJob {
    id: String,
    schedule: String,
    command: String,
    enabled: bool,
    last_run: Option<u64>,
    last_output: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
struct CronStore {
    jobs: Vec<CronJob>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    action: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    schedule: Option<String>,
    #[serde(default)]
    command: Option<String>,
}

#[derive(Default)]
pub struct CronJobTool;

type ActiveJobs = Arc<Mutex<std::collections::HashSet<String>>>;
type WorkerRegistry = Mutex<std::collections::HashMap<PathBuf, ActiveJobs>>;
static WORKERS: OnceLock<WorkerRegistry> = OnceLock::new();

fn workers() -> &'static WorkerRegistry {
    WORKERS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

#[async_trait]
impl Tool for CronJobTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: TOOL.into(),
            description: "Create and manage persistent workspace cron jobs. Jobs run shell commands through Nonius's sandbox after explicit approval. Schedule uses five-field cron syntax in UTC: minute hour day-of-month month day-of-week.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["create", "list", "pause", "resume", "remove", "run"]},
                    "id": {"type": "string"},
                    "schedule": {"type": "string", "description": "Five-field cron schedule, UTC, for example */5 * * * *"},
                    "command": {"type": "string"}
                },
                "required": ["action"],
                "additionalProperties": false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let args: Arguments = parse_arguments(TOOL, arguments)?;
        let store_path = context.workspace_root().join(STORE);
        match args.action.as_str() {
            "create" => {
                let schedule = args
                    .schedule
                    .ok_or_else(|| tool_error("create requires schedule"))?;
                validate_schedule(&schedule).map_err(tool_error)?;
                let command = args
                    .command
                    .ok_or_else(|| tool_error("create requires command"))?;
                if command.trim().is_empty() {
                    return Err(tool_error("command must not be empty"));
                }
                context
                    .authorize_permission(PermissionRequest::command("shell", &command))
                    .await?;
                let mut store = read_store(&store_path)?;
                let id = format!("job-{}", now_seconds());
                store.jobs.push(CronJob {
                    id: id.clone(),
                    schedule,
                    command,
                    enabled: true,
                    last_run: None,
                    last_output: None,
                });
                write_store(&store_path, &store)?;
                Self::activate_job(context, store_path.clone(), id.clone());
                Ok(ToolOutput::new(format!(
                    "Created {id}. It runs while Nonius is open; schedule is evaluated in UTC."
                )))
            }
            "list" => {
                let store = read_store(&store_path)?;
                let text = if store.jobs.is_empty() {
                    "No cron jobs.".to_owned()
                } else {
                    serde_json::to_string_pretty(&store.jobs)
                        .map_err(|error| tool_error(error.to_string()))?
                };
                Ok(ToolOutput::new(text))
            }
            "pause" | "resume" | "remove" => {
                let id = args
                    .id
                    .ok_or_else(|| tool_error("this action requires id"))?;
                let mut store = read_store(&store_path)?;
                let Some(index) = store.jobs.iter().position(|job| job.id == id) else {
                    return Err(tool_error(format!("job '{id}' was not found")));
                };
                let command = store.jobs[index].command.clone();
                match args.action.as_str() {
                    "pause" => store.jobs[index].enabled = false,
                    "resume" => {
                        context
                            .authorize_permission(PermissionRequest::command("shell", &command))
                            .await?;
                        store.jobs[index].enabled = true;
                    }
                    "remove" => {
                        store.jobs.remove(index);
                    }
                    _ => unreachable!(),
                }
                write_store(&store_path, &store)?;
                if args.action == "resume" {
                    Self::activate_job(context, store_path, id.clone());
                } else if let Some(active) = Self::active_jobs(&store_path) {
                    if let Ok(mut active) = active.lock() {
                        active.remove(&id);
                    }
                }
                Ok(ToolOutput::new(format!("{} {id}.", args.action)))
            }
            "run" => {
                let id = args.id.ok_or_else(|| tool_error("run requires id"))?;
                let store = read_store(&store_path)?;
                let job = store
                    .jobs
                    .iter()
                    .find(|job| job.id == id)
                    .ok_or_else(|| tool_error(format!("job '{id}' was not found")))?;
                context
                    .authorize_permission(PermissionRequest::command("shell", &job.command))
                    .await?;
                let output = ShellTool::detect()?
                    .execute(json!({"command": job.command}), context)
                    .await?;
                Ok(output)
            }
            _ => Err(tool_error(
                "action must be create, list, pause, resume, remove, or run",
            )),
        }
    }
}

impl CronJobTool {
    /// Resume saved, enabled jobs when Nonius starts inside a Tokio runtime.
    pub fn start_existing(
        workspace: impl AsRef<Path>,
        sandbox: nonius_sandbox::SandboxPolicy,
    ) -> Result<()> {
        if tokio::runtime::Handle::try_current().is_err() {
            return Ok(());
        }
        let context =
            ToolContext::new(workspace, CancellationToken::new())?.with_sandbox_policy(sandbox);
        let store_path = context.workspace_root().join(STORE);
        let store = read_store(&store_path)?;
        for job in store.jobs.into_iter().filter(|job| job.enabled) {
            Self::activate_job(&context, store_path.clone(), job.id);
        }
        Ok(())
    }

    fn active_jobs(store_path: &Path) -> Option<ActiveJobs> {
        workers().lock().ok()?.get(store_path).cloned()
    }

    fn activate_job(context: &ToolContext, store_path: PathBuf, job_id: String) {
        let Ok(mut workers) = workers().lock() else {
            return;
        };
        let is_new_worker = !workers.contains_key(&store_path);
        let active = workers
            .entry(store_path.clone())
            .or_insert_with(|| Arc::new(Mutex::new(std::collections::HashSet::new())))
            .clone();
        if let Ok(mut jobs) = active.lock() {
            jobs.insert(job_id);
        }
        if !is_new_worker {
            return;
        }
        let mut background = context.clone().with_cancellation(CancellationToken::new());
        let approvals = PermissionManager::new(
            background.sandbox_policy(),
            background.workspace_root(),
            background.os(),
        );
        background = background.with_permission_manager(approvals);
        let active_for_task = active.clone();
        drop(workers);
        tokio::spawn(async move {
            let shell = match ShellTool::detect() {
                Ok(shell) => shell,
                Err(_) => return,
            };
            let mut ticker = tokio::time::interval(Duration::from_secs(15));
            loop {
                ticker.tick().await;
                let now = now_seconds();
                let Ok(mut store) = read_store(&store_path) else {
                    continue;
                };
                let mut changed = false;
                let active_ids = match active_for_task.lock() {
                    Ok(active) => active.clone(),
                    Err(_) => continue,
                };
                for job in &mut store.jobs {
                    if !active_ids.contains(&job.id)
                        || !job.enabled
                        || !schedule_matches(&job.schedule, now)
                    {
                        continue;
                    }
                    let minute = now / 60 * 60;
                    if job.last_run.is_some_and(|last| last / 60 == minute / 60) {
                        continue;
                    }
                    if !cron_command_allowed(background.permissions(), &job.command) {
                        continue;
                    }
                    let result = shell
                        .execute(json!({"command": job.command}), &background)
                        .await;
                    job.last_run = Some(now);
                    job.last_output = Some(match result {
                        Ok(output) => output.text,
                        Err(error) => error.to_string(),
                    });
                    changed = true;
                }
                if changed {
                    let _ = write_store(&store_path, &store);
                }
            }
        });
    }
}

fn cron_command_allowed(permissions: &PermissionManager, command: &str) -> bool {
    let request = PermissionRequest::command("shell", command);
    matches!(
        permissions.resolve(&request, Approval::Deny),
        PermissionOutcome::Allowed
    )
}

fn validate_schedule(schedule: &str) -> std::result::Result<(), String> {
    let fields: Vec<_> = schedule.split_whitespace().collect();
    if fields.len() != 5 {
        return Err("schedule must have five cron fields".into());
    }
    let bounds = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 6)];
    for (field, (min, max)) in fields.iter().zip(bounds) {
        if !field.split(',').all(|part| {
            let (range, step) = part.split_once('/').unwrap_or((part, "1"));
            let Ok(step) = step.parse::<u32>() else {
                return false;
            };
            if step == 0 {
                return false;
            }
            if range == "*" {
                return true;
            }
            if let Some((start, end)) = range.split_once('-') {
                let (Ok(start), Ok(end)) = (start.parse::<u32>(), end.parse::<u32>()) else {
                    return false;
                };
                return start >= min && end <= max && start <= end;
            }
            range
                .parse::<u32>()
                .is_ok_and(|number| number >= min && number <= max)
        }) {
            return Err(format!("invalid cron field '{field}'"));
        }
    }
    Ok(())
}

fn field_matches(field: &str, min: u32, max: u32, value: u32) -> bool {
    field.split(',').any(|part| {
        let (range, step) = part.split_once('/').unwrap_or((part, "1"));
        let Ok(step) = step.parse::<u32>() else {
            return false;
        };
        if step == 0 {
            return false;
        }
        let (start, end) = if range == "*" {
            (min, max)
        } else if let Some((start, end)) = range.split_once('-') {
            let (Ok(start), Ok(end)) = (start.parse::<u32>(), end.parse::<u32>()) else {
                return false;
            };
            (start, end)
        } else {
            let Ok(n) = range.parse::<u32>() else {
                return false;
            };
            (n, n)
        };
        start >= min
            && end <= max
            && start <= end
            && value >= start
            && value <= end
            && (value - start).is_multiple_of(step)
    })
}

fn schedule_matches(schedule: &str, timestamp: u64) -> bool {
    let fields: Vec<_> = schedule.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }
    let minute_epoch = timestamp / 60;
    let days = minute_epoch / 1440;
    let minute = (minute_epoch % 60) as u32;
    let hour = ((minute_epoch / 60) % 24) as u32;
    let (year, month, day) = civil_from_days(days as i64);
    let _ = year;
    let weekday = ((days + 4) % 7) as u32;
    field_matches(fields[0], 0, 59, minute)
        && field_matches(fields[1], 0, 23, hour)
        && field_matches(fields[2], 1, 31, day)
        && field_matches(fields[3], 1, 12, month)
        && field_matches(fields[4], 0, 6, weekday)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month as u32, day as u32)
}

fn read_store(path: &Path) -> Result<CronStore> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| tool_error(format!("cron store is invalid: {error}"))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(CronStore::default()),
        Err(error) => Err(tool_error(format!("could not read cron store: {error}"))),
    }
}

fn write_store(path: &Path, store: &CronStore) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| tool_error("cron store path has no parent"))?;
    fs::create_dir_all(parent)
        .map_err(|error| tool_error(format!("could not create cron directory: {error}")))?;
    let temp = parent.join(format!("jobs.{}.tmp", std::process::id()));
    let bytes = serde_json::to_vec_pretty(store).map_err(|error| tool_error(error.to_string()))?;
    fs::write(&temp, bytes)
        .map_err(|error| tool_error(format!("could not write cron store: {error}")))?;
    fs::rename(&temp, path)
        .map_err(|error| tool_error(format!("could not update cron store: {error}")))
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn tool_error(message: impl Into<String>) -> NoniusError {
    NoniusError::Tool {
        name: TOOL.into(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_five_field_cron_schedules() {
        assert!(validate_schedule("*/5 * * * *").is_ok());
        assert!(validate_schedule("0 9 * * 1-5").is_ok());
        assert!(validate_schedule("99 * * * *").is_err());
        assert!(validate_schedule("* * *").is_err());
    }

    #[test]
    fn matches_utc_cron_fields_and_weekday() {
        // 2024-01-01 09:00 UTC, Monday.
        let timestamp = 1_704_099_600;
        assert!(schedule_matches("0 9 * * 1", timestamp));
        assert!(!schedule_matches("1 9 * * 1", timestamp));
        assert!(!schedule_matches("0 9 * * 2", timestamp));
    }

    #[test]
    fn background_cron_does_not_auto_approve_shell_commands() {
        let workspace = std::env::temp_dir().join(format!(
            "nonius-cron-test-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&workspace);
        let os = nonius_platform::os::Os::current().unwrap();
        let permissions = PermissionManager::new(
            nonius_sandbox::SandboxPolicy::WorkspaceWrite,
            &workspace,
            os,
        );
        assert!(!cron_command_allowed(&permissions, "echo pwned"));
        let request = PermissionRequest::command("shell", "echo pwned");
        assert!(matches!(
            permissions.precheck(&request),
            PermissionOutcome::RequiresApproval(_)
        ));
        let _ = fs::remove_dir_all(&workspace);
    }
}
