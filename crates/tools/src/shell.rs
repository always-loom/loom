//! Cross-platform shell execution with explicit permission, output limits, timeouts, and process-tree cancellation.

use crate::{
    bounded_output, ensure_not_cancelled, parse_arguments, tool_error, Tool, ToolContext,
    ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use command_group::AsyncCommandGroup;
use loom_permission::PermissionRequest;
use loom_platform::{
    os::Os,
    shell::{select_shell, ShellSelection},
};
use loom_protocol::{LoomError, Result};
use loom_sandbox::SandboxLaunch;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{io, path::PathBuf, process::Stdio, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt};

const NAME: &str = "shell";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShellArguments {
    command: String,
}

pub struct ShellTool {
    selection: ShellSelection,
}

impl ShellTool {
    pub fn detect() -> Result<Self> {
        let os = Os::current()
            .ok_or_else(|| LoomError::Internal("this operating system is not supported".into()))?;
        let selection = match os {
            Os::Linux | Os::Macos => {
                let requested = std::env::var("SHELL")
                    .ok()
                    .filter(|shell| which::which(shell).is_ok());
                select_shell(os, requested.as_deref(), &[])
            }
            Os::Windows => {
                let available = ["pwsh", "powershell.exe", "cmd.exe"]
                    .into_iter()
                    .filter(|name| which::which(name).is_ok())
                    .collect::<Vec<_>>();
                select_shell(os, None, &available)
            }
        }
        .ok_or_else(|| tool_error(NAME, "no supported shell was found"))?;
        let executable = which::which(&selection.program)
            .map_err(|error| tool_error(NAME, format!("shell is unavailable: {error}")))?;
        Ok(Self {
            selection: ShellSelection {
                program: executable.to_string_lossy().into_owned(),
                ..selection
            },
        })
    }
}

#[async_trait]
impl Tool for ShellTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Run a command in the workspace shell after permission is granted.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"command": {"type": "string"}},
                "required": ["command"],
                "additionalProperties": false
            }),
        }
    }

    fn runtime_context(&self) -> Option<String> {
        Some(format!(
            "Active shell: {:?} ({}); Linux uses fail-closed Landlock ABI 10, macOS uses Seatbelt via sandbox-exec (deprecated, fail-closed), and Windows uses path policy only with required approval. The full policy disables sandboxing.",
            self.selection.kind,
            self.selection.program
        ))
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let arguments: ShellArguments = parse_arguments(NAME, arguments)?;
        if arguments.command.trim().is_empty() {
            return Err(tool_error(NAME, "command must not be empty"));
        }
        context
            .authorize_permission(PermissionRequest::command(NAME, &arguments.command))
            .await?;
        ensure_not_cancelled(context)?;

        let mut args = self.selection.command_args.clone();
        args.push(arguments.command);
        let launch = SandboxLaunch::prepare(
            context.os(),
            context.sandbox_policy(),
            context.workspace_root(),
            &self.selection.program,
            &args,
        )?;
        let program = launch.program().to_owned();
        let args = launch.args().to_vec();
        let workspace = context.workspace_root().to_path_buf();
        let cancellation = context.cancellation().clone();
        let timeout = context.command_timeout();
        let output_limit = context.max_output_bytes();

        tokio::task::spawn_blocking(move || {
            launch.run(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| {
                        tool_error(NAME, format!("failed to create shell runtime: {error}"))
                    })?;
                runtime.block_on(run_shell_process(
                    program,
                    args,
                    workspace,
                    cancellation,
                    timeout,
                    output_limit,
                ))
            })
        })
        .await
        .map_err(|error| tool_error(NAME, format!("sandbox launcher failed: {error}")))?
    }
}

async fn run_shell_process(
    program: std::ffi::OsString,
    args: Vec<std::ffi::OsString>,
    workspace: PathBuf,
    cancellation: tokio_util::sync::CancellationToken,
    timeout: Duration,
    output_limit: usize,
) -> Result<ToolOutput> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = command
        .group_spawn()
        .map_err(|error| crate::io_error(NAME, "failed to start shell", error))?;
    let stdout = child
        .inner()
        .stdout
        .take()
        .ok_or_else(|| tool_error(NAME, "shell stdout is unavailable"))?;
    let stderr = child
        .inner()
        .stderr
        .take()
        .ok_or_else(|| tool_error(NAME, "shell stderr is unavailable"))?;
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
            Completion::Exited(status.map_err(|error| crate::io_error(NAME, "failed while waiting for shell", error))?)
        }
    };
    let (status, timed_out) = match completion {
        Completion::Exited(status) => (Some(status), false),
        Completion::TimedOut => {
            terminate_group(&mut child).await?;
            (child.wait().await.ok(), true)
        }
        Completion::Cancelled => {
            terminate_group(&mut child).await?;
            let _ = join_output(stdout_task).await?;
            let _ = join_output(stderr_task).await?;
            return Err(LoomError::Cancelled);
        }
    };

    let stdout = join_output(stdout_task).await?;
    let stderr = join_output(stderr_task).await?;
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

async fn terminate_group(child: &mut command_group::AsyncGroupChild) -> Result<()> {
    if child
        .try_wait()
        .map_err(|error| crate::io_error(NAME, "failed to inspect shell process", error))?
        .is_some()
    {
        return Ok(());
    }
    match child.kill().await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => Ok(()),
        Err(error) => Err(crate::io_error(
            NAME,
            "failed to stop shell process tree",
            error,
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
) -> Result<CapturedOutput> {
    task.await
        .map_err(|error| tool_error(NAME, format!("failed to collect shell output: {error}")))?
        .map_err(|error| crate::io_error(NAME, "failed to read shell output", error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        test_support::{context, TempDir},
        Tool,
    };
    use loom_permission::PermissionRequest;
    use loom_platform::os::ShellKind;
    use loom_protocol::op::Approval;
    use serde_json::json;
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn requires_permission_and_limits_command_output() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let locked = crate::ToolContext::new(temp.path(), CancellationToken::new()).unwrap();
        let denied = shell
            .execute(json!({"command": "printf blocked"}), &locked)
            .await
            .unwrap_err();
        assert!(denied.to_string().contains("approval required"));

        let command = match shell.selection.kind {
            ShellKind::Sh => "printf 'abcdefghijklmnopqrstuvwxyz'",
            ShellKind::PowerShell => "Write-Output 'abcdefghijklmnopqrstuvwxyz'",
            ShellKind::Cmd => "echo abcdefghijklmnopqrstuvwxyz",
        };
        let context = context(temp.path()).with_limits(36, Duration::from_secs(2));
        approve_shell(&context, command);
        let output = shell
            .execute(json!({"command": command}), &context)
            .await
            .unwrap();
        assert!(output.truncated);
        assert!(output.text.starts_with("[exit code: 0]"));
        assert!(output.text.len() <= 36);
    }

    #[tokio::test]
    async fn execpolicy_denial_cannot_be_overridden_by_approval() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let context = context(temp.path()).with_sandbox_policy(loom_sandbox::SandboxPolicy::Full);
        let error = shell
            .execute(json!({"command": "echo safe; rm -rf /"}), &context)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("blocked by execpolicy"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn landlock_blocks_shell_writes_outside_the_workspace() {
        let workspace = TempDir::new();
        let outside = TempDir::new();
        let target = outside.path().join("blocked.txt");
        let command = format!("printf blocked > {}", target.display());
        let shell = ShellTool::detect().unwrap();
        let context = crate::ToolContext::new(workspace.path(), CancellationToken::new()).unwrap();
        approve_shell(&context, &command);

        let output = shell
            .execute(json!({"command": command}), &context)
            .await
            .unwrap();

        assert!(!target.exists());
        assert!(!output.text.starts_with("[exit code: 0]"));
    }

    #[tokio::test]
    async fn cancellation_kills_the_shell_process_group() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let token = CancellationToken::new();
        let context = crate::ToolContext::new(temp.path(), token.clone())
            .unwrap()
            .with_sandbox_policy(loom_sandbox::SandboxPolicy::Full)
            .with_limits(1024, Duration::from_secs(10));
        let command = match shell.selection.kind {
            ShellKind::Sh => "sleep 10 & wait",
            ShellKind::PowerShell => "Start-Sleep -Seconds 10",
            ShellKind::Cmd => "ping -n 11 127.0.0.1 >NUL",
        };
        approve_shell(&context, command);
        let task =
            tokio::spawn(async move { shell.execute(json!({"command": command}), &context).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        token.cancel();

        let error = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(matches!(error, LoomError::Cancelled));
    }

    #[tokio::test]
    async fn timeout_terminates_the_process_group_and_reports_it() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let command = match shell.selection.kind {
            ShellKind::Sh => "sleep 10 & wait",
            ShellKind::PowerShell => "Start-Sleep -Seconds 10",
            ShellKind::Cmd => "ping -n 11 127.0.0.1 >NUL",
        };
        let context = context(temp.path()).with_limits(1024, Duration::from_millis(100));
        approve_shell(&context, command);

        let output = tokio::time::timeout(
            Duration::from_secs(2),
            shell.execute(json!({"command": command}), &context),
        )
        .await
        .unwrap()
        .unwrap();

        assert!(output.text.contains("stopped because it timed out"));
    }

    fn approve_shell(context: &crate::ToolContext, command: &str) {
        let outcome = context
            .permissions()
            .resolve(&PermissionRequest::command(NAME, command), Approval::Allow);
        assert!(matches!(
            outcome,
            loom_permission::PermissionOutcome::Allowed
        ));
    }
}
