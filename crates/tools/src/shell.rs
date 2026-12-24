//! Cross-platform shell execution with explicit permission, output limits, timeouts, and process-tree cancellation.

use crate::{
    ensure_not_cancelled, parse_arguments, run_process, tool_error, Tool, ToolContext,
    ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use nonius_permission::PermissionRequest;
use nonius_platform::{
    os::Os,
    shell::{select_shell, ShellSelection},
};
use nonius_protocol::{NoniusError, Result};
use nonius_sandbox::SandboxLaunch;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

const NAME: &str = "shell";
const POSIX_SHELLS: &[&str] = &["sh", "bash", "dash", "ash"];

fn select_unix_shell(env_shell: Option<&str>) -> Option<&str> {
    let requested = env_shell?;
    let name = requested
        .rsplit('/')
        .next()
        .unwrap_or(requested)
        .to_ascii_lowercase();
    POSIX_SHELLS.contains(&name.as_str()).then_some(requested)
}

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
        let os = Os::current().ok_or_else(|| {
            NoniusError::Internal("this operating system is not supported".into())
        })?;
        let selection = match os {
            Os::Linux | Os::Macos => {
                let env_shell = std::env::var("SHELL").ok();
                let requested = select_unix_shell(env_shell.as_deref())
                    .filter(|shell| which::which(shell).is_ok());
                select_shell(os, requested, &[])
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

    pub(crate) fn command_line(&self, command: &str) -> (&str, Vec<String>) {
        let mut args = self.selection.command_args.clone();
        args.push(command.to_owned());
        (&self.selection.program, args)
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
            "Active shell: {:?} ({}); Linux uses fail-closed Landlock (ABI 4-9: TCP rules; ABI 10: TCP+UDP rules; ABI 1-3 refused without explicit opt-in), macOS uses Seatbelt via sandbox-exec (deprecated, fail-closed), and Windows uses AppContainer without network capabilities and still requires shell approval. The full policy disables sandboxing.",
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
        let launch = SandboxLaunch::prepare_with_network(
            context.os(),
            context.sandbox_policy(),
            context.network_policy(),
            context.workspace_root(),
            &self.selection.program,
            &args,
            &[],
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
    run_process(
        NAME,
        &program,
        &args,
        &workspace,
        &cancellation,
        timeout,
        output_limit,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        test_support::{context, TempDir},
        Tool,
    };
    use nonius_permission::PermissionRequest;
    use nonius_platform::os::ShellKind;
    use nonius_protocol::op::Approval;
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

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn df_h_returns_output_instead_of_hanging() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let context = context(temp.path()).with_limits(4096, Duration::from_secs(10));
        approve_shell(&context, "df -h");

        let output = tokio::time::timeout(
            Duration::from_secs(12),
            shell.execute(json!({"command": "df -h"}), &context),
        )
        .await
        .expect("df -h must complete promptly")
        .unwrap();
        assert!(output.text.contains("Filesystem"), "{}", output.text);
    }

    #[tokio::test]
    async fn execpolicy_denial_cannot_be_overridden_by_approval() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let context = context(temp.path()).with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full);
        let error = shell
            .execute(json!({"command": "echo safe; rm -rf /"}), &context)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("blocked by execpolicy"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn landlock_blocks_shell_writes_outside_the_workspace() {
        let probe = TempDir::new();
        let probe_path = probe.path().to_path_buf();
        let supported = std::thread::spawn(move || {
            nonius_sandbox::linux::apply(nonius_sandbox::SandboxPolicy::WorkspaceWrite, &probe_path)
        })
        .join()
        .expect("Landlock probe thread must exit");
        if supported.is_err() {
            eprintln!("skipping: runner does not provide the required Landlock rights");
            return;
        }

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
            .with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full)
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
        assert!(matches!(error, NoniusError::Cancelled));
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

    #[cfg(unix)]
    #[tokio::test]
    async fn shell_timeout_must_cover_pipe_read_after_parent_exits() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let command = "sleep 2 & exit 0";
        let context = context(temp.path()).with_limits(1024, Duration::from_millis(150));
        approve_shell(&context, command);

        let started = std::time::Instant::now();
        let output = shell
            .execute(json!({"command": command}), &context)
            .await
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "timeout took too long: {:?}",
            started.elapsed()
        );
        assert!(
            output.text.contains("stopped because it timed out"),
            "unexpected output: {}",
            output.text
        );
        assert!(
            !output.text.contains("[exit code: 0]"),
            "must not report false success: {}",
            output.text
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_must_cover_pipe_read_after_parent_exits() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let command = "sleep 2 & exit 0";
        let token = CancellationToken::new();
        let context = crate::ToolContext::new(temp.path(), token.clone())
            .unwrap()
            .with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full)
            .with_limits(1024, Duration::from_secs(5));
        approve_shell(&context, command);

        let cancel_trigger = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            cancel_trigger.cancel();
        });

        let started = std::time::Instant::now();
        let error = shell
            .execute(json!({"command": command}), &context)
            .await
            .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "cancellation took too long: {:?}",
            started.elapsed()
        );
        assert!(
            matches!(error, NoniusError::Cancelled),
            "expected Cancelled, got: {error}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_preserves_partial_output_before_hang() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let command = "printf 'synthetic diagnostic\\n'; sleep 2";
        let context = context(temp.path())
            .with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full)
            .with_limits(1024, Duration::from_millis(300));
        approve_shell(&context, command);

        let output = shell
            .execute(json!({"command": command}), &context)
            .await
            .unwrap();
        assert!(
            output.text.contains("synthetic diagnostic"),
            "missing partial output: {}",
            output.text
        );
        assert!(
            output.text.contains("stopped because it timed out"),
            "missing timeout marker: {}",
            output.text
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_after_leader_exit_with_only_stderr_open_does_not_panic() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let command = "sleep 2 >/dev/null & exit 0";
        let context = context(temp.path())
            .with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full)
            .with_limits(1024, Duration::from_millis(200));
        approve_shell(&context, command);

        let output = shell
            .execute(json!({"command": command}), &context)
            .await
            .unwrap();
        assert!(output.text.contains("stopped because it timed out"));
        assert!(!output.text.contains("[exit code: 0]"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_after_leader_exit_with_only_stdout_open_does_not_panic() {
        let temp = TempDir::new();
        let shell = ShellTool::detect().unwrap();
        let command = "sleep 2 2>/dev/null & exit 0";
        let context = context(temp.path())
            .with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full)
            .with_limits(1024, Duration::from_millis(200));
        approve_shell(&context, command);

        let output = shell
            .execute(json!({"command": command}), &context)
            .await
            .unwrap();
        assert!(output.text.contains("stopped because it timed out"));
        assert!(!output.text.contains("[exit code: 0]"));
    }

    fn approve_shell(context: &crate::ToolContext, command: &str) {
        let outcome = context
            .permissions()
            .resolve(&PermissionRequest::command(NAME, command), Approval::Allow);
        assert!(matches!(
            outcome,
            nonius_permission::PermissionOutcome::Allowed
        ));
    }

    #[test]
    fn detect_ignores_non_posix_shell_env() {
        assert_eq!(select_unix_shell(Some("/bin/bash")), Some("/bin/bash"));
        assert_eq!(select_unix_shell(Some("/bin/sh")), Some("/bin/sh"));
        assert_eq!(
            select_unix_shell(Some("/usr/bin/dash")),
            Some("/usr/bin/dash")
        );
        assert_eq!(select_unix_shell(Some("/bin/ash")), Some("/bin/ash"));
        assert_eq!(select_unix_shell(Some("/usr/bin/fish")), None);
        assert_eq!(select_unix_shell(Some("/usr/bin/zsh")), None);
        assert_eq!(select_unix_shell(Some("/usr/local/bin/nu")), None);
        assert_eq!(select_unix_shell(None), None);
    }
}
