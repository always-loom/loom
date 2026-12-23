//! Shared bounded process execution for built-in and custom tools.

use command_group::AsyncCommandGroup;
use nonius_protocol::{NoniusError, Result};
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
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
    let deadline = tokio::time::Instant::now() + timeout;
    let stdout_buf = Arc::new(Mutex::new(CapturedOutput::empty()));
    let stderr_buf = Arc::new(Mutex::new(CapturedOutput::empty()));
    let mut stdout_task = tokio::spawn(read_capped(stdout, output_limit, Arc::clone(&stdout_buf)));
    let mut stderr_task = tokio::spawn(read_capped(stderr, output_limit, Arc::clone(&stderr_buf)));

    enum Completion {
        Exited(std::process::ExitStatus),
        TimedOut,
        Cancelled,
    }

    let completion = tokio::select! {
        _ = cancellation.cancelled() => Completion::Cancelled,
        _ = tokio::time::sleep_until(deadline) => Completion::TimedOut,
        status = child.wait() => {
            let status = status.map_err(|error| {
                tool_error(tool, format!("failed while waiting for command: {error}"))
            })?;
            Completion::Exited(status)
        }
    };

    let (status, timed_out) = match completion {
        Completion::Exited(status) => {
            // Leader exited, but background children may still hold stdout/stderr
            // open. Keep monitoring BOTH the shared deadline and cancellation
            // across the entire pipe drain (R3-01).
            enum DrainOutcome {
                Done(io::Result<()>, io::Result<()>),
                TimedOut,
                Cancelled,
            }
            let drain = tokio::select! {
                _ = cancellation.cancelled() => DrainOutcome::Cancelled,
                _ = tokio::time::sleep_until(deadline) => DrainOutcome::TimedOut,
                res = async {
                    let out = (&mut stdout_task).await;
                    let err = (&mut stderr_task).await;
                    (out, err)
                } => {
                    let out = res.0.map_err(|error| {
                        tool_error(tool, format!("failed to collect command output: {error}"))
                    })?;
                    let err = res.1.map_err(|error| {
                        tool_error(tool, format!("failed to collect command output: {error}"))
                    })?;
                    DrainOutcome::Done(out, err)
                }
            };
            match drain {
                DrainOutcome::Done(out, err) => {
                    out.map_err(|error| {
                        tool_error(tool, format!("failed to read command output: {error}"))
                    })?;
                    err.map_err(|error| {
                        tool_error(tool, format!("failed to read command output: {error}"))
                    })?;
                    (Some(status), false)
                }
                DrainOutcome::TimedOut => {
                    terminate_group_force(&mut child, tool).await;
                    stdout_task.abort();
                    stderr_task.abort();
                    let _ = tokio::time::timeout(Duration::from_millis(50), &mut stdout_task).await;
                    let _ = tokio::time::timeout(Duration::from_millis(50), &mut stderr_task).await;
                    (Some(status), true)
                }
                DrainOutcome::Cancelled => {
                    terminate_group_force(&mut child, tool).await;
                    stdout_task.abort();
                    stderr_task.abort();
                    return Err(NoniusError::Cancelled);
                }
            }
        }
        Completion::TimedOut => {
            terminate_group_force(&mut child, tool).await;
            let _ = tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
            stdout_task.abort();
            stderr_task.abort();
            let _ = tokio::time::timeout(Duration::from_millis(50), &mut stdout_task).await;
            let _ = tokio::time::timeout(Duration::from_millis(50), &mut stderr_task).await;
            (None, true)
        }
        Completion::Cancelled => {
            terminate_group_force(&mut child, tool).await;
            let _ = tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
            stdout_task.abort();
            stderr_task.abort();
            return Err(NoniusError::Cancelled);
        }
    };

    let stdout_captured = stdout_buf
        .lock()
        .map(|g| CapturedOutput {
            bytes: g.bytes.clone(),
            truncated: g.truncated,
        })
        .unwrap_or_else(|_| CapturedOutput::empty());
    let stderr_captured = stderr_buf
        .lock()
        .map(|g| CapturedOutput {
            bytes: g.bytes.clone(),
            truncated: g.truncated,
        })
        .unwrap_or_else(|_| CapturedOutput::empty());

    let mut text = String::new();
    if !stdout_captured.bytes.is_empty() {
        text.push_str(&String::from_utf8_lossy(&stdout_captured.bytes));
    }
    if !stderr_captured.bytes.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&String::from_utf8_lossy(&stderr_captured.bytes));
    }
    if timed_out {
        text.push_str("\n[command stopped because it timed out]");
    }
    let exit = if timed_out {
        "timeout".into()
    } else {
        status
            .map(|status| {
                status
                    .code()
                    .map_or_else(|| "signal".into(), |code| code.to_string())
            })
            .unwrap_or_else(|| "unknown".into())
    };
    let mut combined = format!("[exit code: {exit}]\n");
    combined.push_str(&text);
    let mut output = bounded_output(combined, output_limit);
    output.truncated |= stdout_captured.truncated || stderr_captured.truncated;
    Ok(output)
}

/// Kill the entire process group unconditionally with a short bounded deadline,
/// even if the leader already exited, because background descendants may still
/// hold inherited pipes open (R4-05).
async fn terminate_group_force(child: &mut command_group::AsyncGroupChild, tool: &str) {
    match tokio::time::timeout(Duration::from_millis(500), child.kill()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) if error.kind() == io::ErrorKind::InvalidInput => {}
        Ok(Err(error)) => {
            eprintln!("warning: {tool}: failed to stop command process tree: {error}");
        }
        Err(_) => {
            eprintln!("warning: {tool}: timed out stopping command process tree");
        }
    }
}

struct CapturedOutput {
    bytes: Vec<u8>,
    truncated: bool,
}

impl CapturedOutput {
    fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            truncated: false,
        }
    }
}

async fn read_capped<R>(
    mut reader: R,
    max_bytes: usize,
    shared: Arc<Mutex<CapturedOutput>>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
{
    let mut buffer = [0; 8192];
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        if let Ok(mut out) = shared.lock() {
            let remaining = max_bytes.saturating_sub(out.bytes.len());
            let take = remaining.min(count);
            out.bytes.extend_from_slice(&buffer[..take]);
            out.truncated |= take < count;
        }
    }
    Ok(())
}
