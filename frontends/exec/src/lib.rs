//! Shared single-turn execution and output for `loom exec` and `loom-exec`.
pub mod output;
mod stdin_input;

use clap::Args;
use loom_core::CoreBuilder;
use loom_protocol::{op::Op, LoomError, Result};
use output::OutputFormat;
use std::process::ExitCode;

#[derive(Debug, Args)]
pub struct ExecArgs {
    /// Prompt for a single turn.
    #[arg(required_unless_present = "stdin", conflicts_with = "stdin")]
    task: Option<String>,
    /// Read a UTF-8 prompt from piped or redirected stdin.
    #[arg(long)]
    stdin: bool,
    /// Output format.
    #[arg(long, value_enum, default_value = "text")]
    output_format: OutputFormat,
}

impl ExecArgs {
    pub async fn execute(self) -> Result<ExitCode> {
        let task = match self.task {
            Some(task) => task,
            None if self.stdin => tokio::task::spawn_blocking(stdin_input::task_from_stdin)
                .await
                .map_err(|error| {
                    LoomError::Internal(format!("stdin reader task failed: {error}"))
                })??,
            None => return Err(LoomError::Config("a prompt is required".into())),
        };
        if task.trim().is_empty() {
            return Err(LoomError::Config("the prompt must not be empty".into()));
        }

        let core = CoreBuilder::discover()?.build()?;
        // Keep titles concise for prompts from multiline documents.
        let title = if self.stdin {
            task.trim()
                .lines()
                .next()
                .map(|line| line.chars().take(120).collect())
        } else {
            Some(task.clone())
        };
        let session = core.new_session(title).await?;
        let mut events = session.handle().subscribe();
        let turn = output::run_turn(&session, &mut events, &task, self.output_format).await;
        let shutdown = session.handle().submit(Op::Shutdown).await;
        let outcome = turn?;
        shutdown?;
        Ok(if outcome.succeeded() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }
}
