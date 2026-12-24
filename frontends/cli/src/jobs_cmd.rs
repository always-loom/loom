//! CLI subcommands for durable background jobs (`nonius jobs ...`).

use clap::Subcommand;
use nonius_core::{
    append_bounded_job_log, default_job_log_path, open_default_session_store, read_bounded_job_log,
    run_sandboxed_job_command, CommandDecision, ExecPolicy, JobStatus, NewBackgroundJob,
    MAX_JOB_LOG_BYTES,
};
use nonius_protocol::{NoniusError, Result};
use std::{path::Path, process::ExitCode, time::Duration};

#[derive(Debug, Subcommand)]
pub enum JobsCommand {
    /// List durable background jobs for the current workspace.
    List {
        /// Show jobs from all workspaces instead of only the current directory.
        #[arg(long)]
        all: bool,
    },
    /// Enqueue a background command or prompt job.
    Enqueue {
        /// Job identifier (must be unique).
        id: String,
        /// Command or prompt to queue.
        command_or_prompt: String,
        /// Optional cron schedule expression.
        #[arg(long)]
        schedule: Option<String>,
    },
    /// View the bounded log file for a background job.
    Logs { id: String },
    /// Cancel a queued, running, or paused background job.
    Cancel { id: String },
    /// Resume/retry a paused, awaiting-approval, failed, or cancelled job.
    Resume { id: String },
    /// Run the durable background job worker loop (never auto-approves gated jobs).
    Worker {
        /// Process at most one pass of currently queued jobs and exit.
        #[arg(long)]
        once: bool,
        /// Poll interval in milliseconds when running continuously.
        #[arg(long, default_value_t = 500)]
        poll_ms: u64,
        /// Explicitly allow executing ExecPolicy-allowed commands inside the OS sandbox
        /// (`WorkspaceWrite` + `NetworkPolicy::Deny`, filtered env, timeout, bounded redacted logs).
        /// Without this flag, all queued jobs pause in `awaiting_approval`.
        #[arg(long)]
        allow_sandboxed_exec: bool,
    },
}

pub fn run(command: JobsCommand, cwd: &Path) -> Result<ExitCode> {
    let (home, store) = open_default_session_store()?;

    match command {
        JobsCommand::List { all } => {
            let ws = cwd.to_string_lossy();
            let jobs = store
                .list_jobs(if all { None } else { Some(ws.as_ref()) })
                .map_err(|e| NoniusError::Internal(e.to_string()))?;
            if jobs.is_empty() {
                println!("No background jobs.");
                return Ok(ExitCode::SUCCESS);
            }
            for job in jobs {
                let code = job
                    .exit_code
                    .map(|c| format!(" (exit {c})"))
                    .unwrap_or_default();
                let sched = job
                    .schedule
                    .as_deref()
                    .map(|s| format!(" [{s}]"))
                    .unwrap_or_default();
                println!(
                    "{}\t{}{}{}\t{}",
                    job.id,
                    job.status.as_db(),
                    code,
                    sched,
                    job.command_or_prompt
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        JobsCommand::Enqueue {
            id,
            command_or_prompt,
            schedule,
        } => {
            let log_path = default_job_log_path(&home, &id)
                .to_string_lossy()
                .into_owned();
            let job = store
                .enqueue_job(NewBackgroundJob {
                    id,
                    workspace: cwd.to_string_lossy().into_owned(),
                    command_or_prompt,
                    schedule,
                    log_path,
                })
                .map_err(|e| NoniusError::Internal(e.to_string()))?;
            println!("Enqueued {} ({})", job.id, job.status.as_db());
            Ok(ExitCode::SUCCESS)
        }
        JobsCommand::Logs { id } => {
            let job = store
                .get_job(&id)
                .map_err(|e| NoniusError::Internal(e.to_string()))?
                .ok_or_else(|| NoniusError::Config(format!("job '{id}' not found")))?;
            let text =
                read_bounded_job_log(Path::new(&job.log_path), MAX_JOB_LOG_BYTES).map_err(|e| {
                    NoniusError::Internal(format!("failed to read log '{}': {e}", job.log_path))
                })?;
            if text.is_empty() {
                println!("(no log output yet for '{}')", job.id);
            } else {
                print!("{text}");
            }
            Ok(ExitCode::SUCCESS)
        }
        JobsCommand::Cancel { id } => {
            let changed = store
                .cancel_job(&id)
                .map_err(|e| NoniusError::Internal(e.to_string()))?;
            if changed {
                println!("Cancelled {id}");
                Ok(ExitCode::SUCCESS)
            } else {
                Err(NoniusError::Config(format!("job '{id}' not found")))
            }
        }
        JobsCommand::Resume { id } => {
            let changed = store
                .resume_job(&id)
                .map_err(|e| NoniusError::Internal(e.to_string()))?;
            if changed {
                println!("Re-queued {id}");
                Ok(ExitCode::SUCCESS)
            } else {
                Err(NoniusError::Config(format!(
                    "job '{id}' not found or not resumable"
                )))
            }
        }
        JobsCommand::Worker {
            once,
            poll_ms,
            allow_sandboxed_exec,
        } => {
            let recovered = store
                .recover_interrupted_jobs()
                .map_err(|e| NoniusError::Internal(e.to_string()))?;
            if recovered > 0 {
                println!("Recovered {recovered} interrupted job(s) to queued.");
            }
            let exec_policy = ExecPolicy::default();
            let worker_id = format!("worker-{}", std::process::id());
            loop {
                let Some(job) = store
                    .claim_next_queued_job_with_lease(None, &worker_id, 300)
                    .map_err(|e| NoniusError::Internal(e.to_string()))?
                else {
                    if once {
                        return Ok(ExitCode::SUCCESS);
                    }
                    std::thread::sleep(Duration::from_millis(poll_ms.max(50)));
                    continue;
                };
                if !allow_sandboxed_exec {
                    let msg = format!(
                        "unattended worker paused '{}': pass --allow-sandboxed-exec to run allowlisted commands inside the OS sandbox",
                        job.command_or_prompt
                    );
                    let _ = store
                        .pause_job_for_approval_by_owner(&job.id, &worker_id, &msg)
                        .map_err(|e| NoniusError::Internal(e.to_string()))?;
                    println!(
                        "Paused {} -> {}",
                        job.id,
                        JobStatus::AwaitingApproval.as_db()
                    );
                    continue;
                }
                match exec_policy.evaluate(&job.command_or_prompt) {
                    CommandDecision::Allow => {
                        let log_path = Path::new(&job.log_path);
                        let job_id = job.id.clone();
                        let wid = worker_id.clone();
                        let run_result = run_sandboxed_job_command(
                            Path::new(&job.workspace),
                            &job.command_or_prompt,
                            log_path,
                            Duration::from_secs(60),
                            MAX_JOB_LOG_BYTES,
                            || {
                                store
                                    .heartbeat_job_lease(&job_id, &wid, 300)
                                    .unwrap_or(false)
                            },
                        );
                        let (status, exit_code) = match run_result {
                            Ok(Some(0)) => (JobStatus::Completed, Some(0)),
                            Ok(code) => (JobStatus::Failed, code),
                            Err(err) => {
                                let line = format!("[sandbox_error] {err}\n");
                                let _ = append_bounded_job_log(
                                    log_path,
                                    line.as_bytes(),
                                    MAX_JOB_LOG_BYTES,
                                );
                                (JobStatus::Failed, None)
                            }
                        };
                        let finished = store
                            .finish_job_by_owner(&job.id, &worker_id, status, exit_code)
                            .map_err(|e| NoniusError::Internal(e.to_string()))?;
                        if finished {
                            println!(
                                "Finished {} -> {} (exit {:?})",
                                job.id,
                                status.as_db(),
                                exit_code
                            );
                        }
                    }
                    CommandDecision::RequiresApproval(reason) | CommandDecision::Deny(reason) => {
                        let msg = format!(
                            "unattended worker paused '{}': {reason}",
                            job.command_or_prompt
                        );
                        let _ = store
                            .pause_job_for_approval_by_owner(&job.id, &worker_id, &msg)
                            .map_err(|e| NoniusError::Internal(e.to_string()))?;
                        println!(
                            "Paused {} -> {}",
                            job.id,
                            JobStatus::AwaitingApproval.as_db()
                        );
                    }
                }
            }
        }
    }
}
