//! Shared bounded process execution for built-in and custom tools.

use command_group::AsyncCommandGroup;
use nonius_protocol::{NoniusError, Result};
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

use crate::{bounded_output, tool_error, ToolOutput};

/// Run a process with a bounded output cap, timeout, cancellation, and process-tree cleanup.
///
/// stdout and stderr are captured, combined as `stdout\nstderr`, and prefixed with the exit
/// code. Non-zero exits are returned as [`ToolOutput`]; cancellation and spawn/wait errors are
/// returned as errors. The caller is responsible for applying any sandbox launch.
pub async fn run_process(
    tool: &str,
    program: &std::ffi::OsStr,
    args: &[OsString],
    workspace: &Path,
    cancellation: &CancellationToken,
    timeout: Duration,
    output_limit: usize,
) -> Result<ToolOutput> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(nonius_platform::process::safe_child_environment(
            nonius_platform::os::Os::current().unwrap_or(nonius_platform::os::Os::Linux),
            std::env::vars_os(),
        ))
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = command
        .group_spawn()
        .map_err(|error| tool_error(tool, format!("failed to start command: {error}")))?;
    let stdout = child
        .inner()
        .stdout
        .take()
        .ok_or_else(|| tool_error(tool, "command stdout is unavailable"))?;
    let stderr = child
        .inner()
        .stderr
        .take()
        .ok_or_else(|| tool_error(tool, "command stderr is unavailable"))?;
    let stdout_task = tokio::spawn(read_capped(stdout, output_limit));
    let stderr_task = tokio::spawn(read_capped(stderr, output_limit));

    enum Completion {
        Exited(std::process::ExitStatus),
        TimedOut,
        Cancelled,
    }

    let completion = tokio::select! {
        _ = cancellation.cancelled() => Completion::Cancelled,
        _ = tokio::time::sleep(timeout) => Completion::TimedOut,
        status = child.wait() => {
            let status = status.map_err(|error| {
                tool_error(tool, format!("failed while waiting for command: {error}"))
            })?;
            Completion::Exited(status)
        }
    };

    let (status, timed_out) = match completion {
        Completion::Exited(status) => (Some(status), false),
        Completion::TimedOut => {
            terminate_group(&mut child, tool).await?;
            (child.wait().await.ok(), true)
        }
        Completion::Cancelled => {
            terminate_group(&mut child, tool).await?;
            let _ = join_output(stdout_task, tool).await?;
            let _ = join_output(stderr_task, tool).await?;
            return Err(NoniusError::Cancelled);
        }
    };

    let stdout = join_output(stdout_task, tool).await?;
    let stderr = join_output(stderr_task, tool).await?;
    let mut text = String::new();
    if !stdout.bytes.is_empty() {
        text.push_str(&String::from_utf8_lossy(&stdout.bytes));
    }
    if !stderr.bytes.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(&stderr.bytes));
    }
    if timed_out {
        text.push_str("\n[command stopped because it timed out]");
    }
    let exit = status
        .map(|status| {
            status
                .code()
                .map_or_else(|| "signal".into(), |code| code.to_string())
        })
        .unwrap_or_else(|| "unknown".into());
    let mut combined = format!("[exit code: {exit}]\n");
    combined.push_str(&text);
    let mut output = bounded_output(combined, output_limit);
    output.truncated |= stdout.truncated || stderr.truncated;
    Ok(output)
}

async fn terminate_group(child: &mut command_group::AsyncGroupChild, tool: &str) -> Result<()> {
    if child
        .try_wait()
        .map_err(|error| tool_error(tool, format!("failed to inspect command process: {error}")))?
        .is_some()
    {
        return Ok(());
    }
    match child.kill().await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => Ok(()),
        Err(error) => Err(tool_error(
            tool,
            format!("failed to stop command process tree: {error}"),
        )),
    }
}

struct CapturedOutput {
    bytes: Vec<u8>,
    truncated: bool,
}

async fn read_capped<R>(mut reader: R, max_bytes: usize) -> io::Result<CapturedOutput>
where
    R: AsyncRead + Unpin,
{
    let mut output = Vec::new();
    let mut buffer = [0; 8192];
    let mut truncated = false;
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        let remaining = max_bytes.saturating_sub(output.len());
        let take = remaining.min(count);
        output.extend_from_slice(&buffer[..take]);
        truncated |= take < count;
    }
    Ok(CapturedOutput {
        bytes: output,
        truncated,
    })
}

async fn join_output(
    task: tokio::task::JoinHandle<io::Result<CapturedOutput>>,
    tool: &str,
) -> Result<CapturedOutput> {
    task.await
        .map_err(|error| tool_error(tool, format!("failed to collect command output: {error}")))?
        .map_err(|error| tool_error(tool, format!("failed to read command output: {error}")))
}
