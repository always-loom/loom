//! CLI subcommands for durable background jobs (`nonius jobs ...`).

use clap::Subcommand;
use nonius_core::{default_job_log_path, open_default_session_store, NewBackgroundJob};
use nonius_protocol::{NoniusError, Result};
use std::{fs, path::Path, process::ExitCode};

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
            let text = fs::read_to_string(&job.log_path).unwrap_or_default();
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
    }
}
