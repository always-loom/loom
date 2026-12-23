//! Execute configured hooks as short-lived shell commands.

use crate::{
    events::{HookInput, HookReport},
    matcher,
};
use command_group::{CommandGroup, GroupChild};
use nonius_config::{HookConfig, HookEvent};
use nonius_platform::{
    exec::resolve_executable,
    os::Os,
    process::safe_child_environment,
    shell::{select_shell, ShellSelection},
};
use nonius_protocol::{NoniusError, Result};
use nonius_sandbox::{SandboxLaunch, SandboxPolicy};
use std::{
    collections::BTreeMap,
    io,
    path::Path,
    process::{Command as StdCommand, ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{ChildStderr, ChildStdin, ChildStdout},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

/// Maximum bytes kept from each hook output stream.
const OUTPUT_LIMIT: usize = 64 * 1024;
/// Maximum size of the JSON payload written to a hook.
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Maximum length of a reason shown to the agent or terminal.
const MAX_REASON_CHARS: usize = 4_000;

/// A hook invocation result.
struct HookRun {
    /// True when the hook refused to continue (non-zero exit or timeout).
    denied: bool,
    /// Human-readable reason when denied, otherwise empty.
    message: String,
}

impl HookRun {
    fn allowed() -> Self {
        Self {
            denied: false,
            message: String::new(),
        }
    }
}

/// Runs the hooks configured in `[[hooks]]`.
///
/// Hooks run sequentially under the workspace sandbox policy.
/// The `full` policy intentionally runs them without OS confinement.
pub struct HookRunner {
    hooks: Vec<HookConfig>,
    os: Os,
    workspace: std::path::PathBuf,
    policy: SandboxPolicy,
    trusted: bool,
}

impl HookRunner {
    /// Build a runner for the current operating system.
    pub fn new(
        hooks: Vec<HookConfig>,
        workspace: impl Into<std::path::PathBuf>,
        policy: SandboxPolicy,
    ) -> Result<Self> {
        let os = Os::current().ok_or_else(|| {
            NoniusError::Internal("this operating system is not supported by nonius-hooks".into())
        })?;
        Ok(Self {
            hooks,
            os,
            workspace: workspace.into(),
            policy,
            trusted: true,
        })
    }

    /// Mark whether hooks from this runner are trusted to execute.
    pub fn with_trust(mut self, trusted: bool) -> Self {
        self.trusted = trusted;
        self
    }

    /// True when no enabled hook is configured.
    pub fn is_empty(&self) -> bool {
        !self.hooks.iter().any(|hook| hook.enabled)
    }

    /// Run every hook matching `input`.
    ///
    /// A `before_tool` hook that exits non-zero (or times out, or cannot start)
    /// produces a denial and stops later hooks; other hook failures are
    /// collected without changing the result.
    pub async fn dispatch(
        &self,
        input: &HookInput,
        cancel: &CancellationToken,
    ) -> Result<HookReport> {
        let mut report = HookReport::default();
        for hook in &self.hooks {
            if !hook.enabled {
                continue;
            }
            let event = HookEvent::parse(&hook.event).ok_or_else(|| {
                NoniusError::Config(format!(
                    "hook '{}' has unknown event '{}'",
                    hook.command.trim(),
                    hook.event
                ))
            })?;
            if event != input.event {
                continue;
            }
            if matches!(event, HookEvent::BeforeTool | HookEvent::AfterTool) {
                let Some(tool) = input.tool.as_deref() else {
                    continue;
                };
                if let Some(pattern) = hook
                    .matcher
                    .as_deref()
                    .filter(|pattern| !pattern.trim().is_empty())
                {
                    if !matcher::matches(pattern, tool) {
                        continue;
                    }
                }
            }

            match self.run(hook, input, cancel).await {
                Ok(run) if run.denied => {
                    if event == HookEvent::BeforeTool {
                        report.denial = Some(run.message);
                        break;
                    }
                    report.failures.push(format!(
                        "hook `{}` ({}): {}",
                        hook.command.trim(),
                        event.as_str(),
                        run.message
                    ));
                }
                Ok(_) => {}
                Err(error) => {
                    if event == HookEvent::BeforeTool {
                        // Fail closed: a hook that cannot run must not silently allow its tool.
                        report.denial = Some(format!("hook could not run: {error}"));
                        break;
                    }
                    report.failures.push(format!(
                        "hook `{}` ({}): {error}",
                        hook.command.trim(),
                        event.as_str()
                    ));
                }
            }
        }
        Ok(report)
    }

    async fn run(
        &self,
        hook: &HookConfig,
        input: &HookInput,
        cancel: &CancellationToken,
    ) -> Result<HookRun> {
        if !self.trusted {
            return Err(NoniusError::Config(
                "refusing to execute untrusted hook; add workspace to trusted_workspaces.json or set NONIUS_TRUST_PROJECT_CONFIG=1 to trust project config".into(),
            ));
        }
        let payload = serde_json::to_vec(input).map_err(|error| {
            NoniusError::Internal(format!("could not serialize hook payload: {error}"))
        })?;
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(NoniusError::Internal(
                "hook payload exceeds the 1 MiB limit".into(),
            ));
        }

        let shell = self.shell()?;
        let mut args = shell.command_args;
        args.push(hook.command.clone());
        let launch =
            SandboxLaunch::prepare(self.os, self.policy, &self.workspace, &shell.program, &args)?;
        let program = launch.program().to_owned();
        let args = launch.args().to_vec();
        let workspace = self.workspace.clone();
        let os = self.os;
        let child = tokio::task::spawn_blocking(move || {
            launch.run(move || {
                let mut command = StdCommand::new(program);
                command
                    .args(args)
                    .current_dir(workspace)
                    .env_clear()
                    .envs(safe_child_environment(os, std::env::vars_os()))
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                command
                    .group_spawn()
                    .map_err(|error| NoniusError::Internal(format!("failed to start hook: {error}")))
            })
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("hook launcher task failed: {error}")))??;
        let mut child = child;
        let mut stdin = ChildStdin::from_std(
            child
                .inner()
                .stdin
                .take()
                .ok_or_else(|| NoniusError::Internal("hook stdin is unavailable".to_string()))?,
        )
        .map_err(|error| NoniusError::Internal(format!("hook stdin failed: {error}")))?;
        let stdout = ChildStdout::from_std(
            child
                .inner()
                .stdout
                .take()
                .ok_or_else(|| NoniusError::Internal("hook stdout is unavailable".to_string()))?,
        )
        .map_err(|error| NoniusError::Internal(format!("hook stdout failed: {error}")))?;
        let stderr = ChildStderr::from_std(
            child
                .inner()
                .stderr
                .take()
                .ok_or_else(|| NoniusError::Internal("hook stderr is unavailable".to_string()))?,
        )
        .map_err(|error| NoniusError::Internal(format!("hook stderr failed: {error}")))?;

        let stdout_task = tokio::spawn(read_capped(stdout, OUTPUT_LIMIT));
        let stderr_task = tokio::spawn(read_capped(stderr, OUTPUT_LIMIT));

        enum Completion {
            Exited(ExitStatus),
            TimedOut,
            Cancelled,
        }

        let completion = tokio::select! {
            _ = cancel.cancelled() => Completion::Cancelled,
            _ = tokio::time::sleep(Duration::from_millis(hook.timeout_ms)) => Completion::TimedOut,
            result = async {
                if let Err(error) = stdin.write_all(&payload).await {
                    if error.kind() != std::io::ErrorKind::BrokenPipe {
                        return Err(error);
                    }
                }
                drop(stdin);
                wait_for_hook(&mut child).await
            } => match result {
                Ok(status) => Completion::Exited(status),
                Err(error) => return Err(NoniusError::Internal(format!(
                    "hook process failed: {error}"
                ))),
            },
        };

        let status = match completion {
            Completion::Exited(status) => status,
            Completion::TimedOut => {
                terminate(&mut child).await?;
                return Ok(HookRun {
                    denied: true,
                    message: format!("hook timed out after {} ms", hook.timeout_ms),
                });
            }
            Completion::Cancelled => {
                terminate(&mut child).await?;
                return Err(NoniusError::Cancelled);
            }
        };

        let (stdout, _) = join_output(stdout_task).await?;
        let (stderr, _) = join_output(stderr_task).await?;

        if status.success() {
            return Ok(HookRun::allowed());
        }

        let stderr = summarize(&String::from_utf8_lossy(&stderr), "");
        let stdout = summarize(&String::from_utf8_lossy(&stdout), "");
        let message = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit code {}", status.code().unwrap_or(-1))
        };
        Ok(HookRun {
            denied: true,
            message,
        })
    }

    fn shell(&self) -> Result<ShellSelection> {
        let environment: BTreeMap<String, String> = std::env::vars().collect();
        let available: Vec<String> = if self.os == Os::Windows {
            ["pwsh", "powershell.exe", "cmd.exe"]
                .iter()
                .filter_map(|candidate| {
                    resolve_executable(
                        self.os,
                        environment.get("PATH").map(String::as_str),
                        environment.get("PATHEXT").map(String::as_str),
                        candidate,
                        Path::new("."),
                    )
                    .map(|_| (*candidate).to_owned())
                })
                .collect()
        } else {
            Vec::new()
        };
        let available: Vec<&str> = available.iter().map(String::as_str).collect();
        select_shell(
            self.os,
            environment.get("SHELL").map(String::as_str),
            &available,
        )
        .ok_or_else(|| NoniusError::Internal("no shell available to run a hook".to_string()))
    }
}

async fn wait_for_hook(child: &mut GroupChild) -> io::Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn terminate(child: &mut GroupChild) -> Result<()> {
    if child
        .try_wait()
        .map_err(|error| NoniusError::Internal(format!("failed to inspect hook process: {error}")))?
        .is_some()
    {
        return Ok(());
    }
    match child.kill() {
        Ok(()) => wait_for_hook(child).await.map(|_| ()).map_err(|error| {
            NoniusError::Internal(format!("failed to wait for the stopped hook: {error}"))
        }),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => Ok(()),
        Err(error) => Err(NoniusError::Internal(format!(
            "failed to stop hook process tree: {error}"
        ))),
    }
}

struct Captured {
    bytes: Vec<u8>,
    truncated: bool,
}

async fn read_capped<R>(mut reader: R, max_bytes: usize) -> std::io::Result<Captured>
where
    R: AsyncRead + Unpin,
{
    let mut captured = Captured {
        bytes: Vec::new(),
        truncated: false,
    };
    let mut buffer = [0_u8; 8192];
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        let remaining = max_bytes.saturating_sub(captured.bytes.len());
        let take = remaining.min(count);
        captured.bytes.extend_from_slice(&buffer[..take]);
        captured.truncated |= take < count;
    }
    Ok(captured)
}

async fn join_output(
    task: tokio::task::JoinHandle<std::io::Result<Captured>>,
) -> Result<(Vec<u8>, bool)> {
    let captured = timeout(Duration::from_secs(2), task)
        .await
        .map_err(|_| NoniusError::Internal("hook did not finish writing output".into()))?
        .map_err(|error| NoniusError::Internal(format!("hook output task failed: {error}")))?
        .map_err(|error| NoniusError::Internal(format!("failed to read hook output: {error}")))?;
    Ok((captured.bytes, captured.truncated))
}

fn summarize(text: &str, fallback: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let characters: Vec<char> = trimmed.chars().collect();
    if characters.len() <= MAX_REASON_CHARS {
        return trimmed.to_string();
    }
    characters[..MAX_REASON_CHARS].iter().collect::<String>() + "…"
}

#[cfg(test)]
mod tests {
    use super::*;
    use nonius_config::HookEvent;
    use nonius_platform::os::ShellKind;
    use serde_json::json;

    fn hook(event: &str, matcher: Option<&str>, command: &str) -> HookConfig {
        HookConfig {
            event: event.to_owned(),
            command: command.to_owned(),
            matcher: matcher.map(str::to_owned),
            enabled: true,
            timeout_ms: 5_000,
        }
    }

    fn before_tool(tool: &str) -> HookInput {
        HookInput::new(HookEvent::BeforeTool, "session-1")
            .with_turn_id(7)
            .with_tool(tool)
            .with_input(json!({"path": "a.txt"}))
    }

    fn test_runner(hooks: Vec<HookConfig>) -> HookRunner {
        HookRunner::new(hooks, std::env::current_dir().unwrap(), SandboxPolicy::Full).unwrap()
    }

    #[cfg(target_os = "linux")]
    fn has_required_landlock(workspace: &Path) -> bool {
        match nonius_sandbox::linux::run_in_restricted_thread(
            SandboxPolicy::WorkspaceWrite,
            workspace,
            || Ok::<_, NoniusError>(()),
        ) {
            Ok(()) => true,
            Err(error)
                if error
                    .to_string()
                    .contains("kernel does not support all required Landlock rules") =>
            {
                eprintln!("skipping hook sandbox test on unsupported Landlock kernel: {error}");
                false
            }
            Err(error) => panic!("Landlock preflight failed unexpectedly: {error}"),
        }
    }

    fn denial_runner(denials: &[(&str, u8)]) -> HookRunner {
        let mut runner = test_runner(Vec::new());
        let shell = runner.shell().unwrap().kind;
        runner.hooks = denials
            .iter()
            .map(|(reason, code)| {
                let command = match shell {
                    ShellKind::Sh => format!("echo {reason} >&2; exit {code}"),
                    ShellKind::PowerShell => {
                        format!("[Console]::Error.WriteLine('{reason}'); exit {code}")
                    }
                    ShellKind::Cmd => format!("echo {reason} 1>&2 & exit /b {code}"),
                };
                hook("before_tool", Some("write"), &command)
            })
            .collect();
        runner
    }

    #[tokio::test]
    async fn before_tool_denial_returns_reason_and_stops_later_hooks() {
        let runner = denial_runner(&[("denied", 3), ("should-not-run", 9)]);
        let report = runner
            .dispatch(&before_tool("write"), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(report.denial.as_deref(), Some("denied"));
        assert!(report.failures.is_empty());
    }

    #[tokio::test]
    async fn matcher_only_filters_matching_tools() {
        let runner = denial_runner(&[("denied", 1)]);
        let report = runner
            .dispatch(&before_tool("shell"), &CancellationToken::new())
            .await
            .unwrap();
        assert!(report.is_clean());

        let report = runner
            .dispatch(&before_tool("write"), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(report.denial.as_deref(), Some("denied"));
    }

    #[tokio::test]
    async fn after_tool_failure_is_reported_but_does_not_deny() {
        let runner = test_runner(vec![hook("after_tool", None, "exit 7")]);
        let input = HookInput::new(HookEvent::AfterTool, "session-1")
            .with_tool("write")
            .with_result("ok".to_string(), false);
        let report = runner
            .dispatch(&input, &CancellationToken::new())
            .await
            .unwrap();
        assert!(report.denial.is_none());
        assert_eq!(report.failures.len(), 1);
        assert!(
            report.failures[0].contains("exit code 7"),
            "{}",
            report.failures[0]
        );
    }

    #[tokio::test]
    async fn disabled_and_non_matching_hooks_are_skipped() {
        let runner = test_runner(vec![
            {
                let mut disabled = hook("before_tool", None, "exit 1");
                disabled.enabled = false;
                disabled
            },
            hook("before_tool", Some("read"), "exit 1"),
        ]);
        let report = runner
            .dispatch(&before_tool("write"), &CancellationToken::new())
            .await
            .unwrap();
        assert!(report.is_clean());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn before_tool_timeout_denies() {
        let runner = test_runner(vec![HookConfig {
            event: "before_tool".into(),
            command: "sleep 5".into(),
            matcher: None,
            enabled: true,
            timeout_ms: 100,
        }]);
        let report = runner
            .dispatch(&before_tool("write"), &CancellationToken::new())
            .await
            .unwrap();
        assert!(report.denial.is_some());
        assert!(report.denial.unwrap().contains("timed out"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn workspace_policy_blocks_hook_writes_outside_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        if !has_required_landlock(workspace.path()) {
            return;
        }
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("hook-output.txt");
        let runner = HookRunner::new(
            vec![hook(
                "before_tool",
                Some("write"),
                &format!("printf unsafe > '{}'", target.display()),
            )],
            workspace.path(),
            SandboxPolicy::WorkspaceWrite,
        )
        .unwrap();

        let report = runner
            .dispatch(&before_tool("write"), &CancellationToken::new())
            .await
            .unwrap();

        assert!(report.denial.is_some());
        assert!(!target.exists());
    }

    #[test]
    fn payload_contains_event_tool_and_input_and_omits_empty_fields() {
        let input = before_tool("write");
        let value = serde_json::to_value(&input).unwrap();
        assert_eq!(value["event"], "before_tool");
        assert_eq!(value["session_id"], "session-1");
        assert_eq!(value["turn_id"], 7);
        assert_eq!(value["tool"], "write");
        assert_eq!(value["input"]["path"], "a.txt");
        assert!(value.get("result").is_none());
        assert!(value.get("message").is_none());
    }

    #[tokio::test]
    async fn untrusted_runner_refuses_to_execute_hook() {
        let runner = test_runner(vec![hook("before_tool", Some("write"), "exit 0")])
            .with_trust(false);
        let report = runner
            .dispatch(&before_tool("write"), &CancellationToken::new())
            .await
            .unwrap();
        assert!(report
            .denial
            .as_deref()
            .is_some_and(|msg| msg.contains("untrusted hook")));
    }
}
