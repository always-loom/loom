//! Persistent shell processes with per-command approval and workspace isolation.

use crate::{
    bounded_output, parse_arguments, tool_error, Tool, ToolContext, ToolDefinition, ToolOutput,
};
use async_trait::async_trait;
use command_group::{CommandGroup, GroupChild};
use nonius_permission::PermissionRequest;
use nonius_protocol::{NoniusError, Result};
use nonius_sandbox::SandboxLaunch;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Read, Write},
    path::PathBuf,
    process::ChildStdin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

const NAME: &str = "terminal_session";
const BUFFER_LIMIT: usize = 256 * 1024;
const MAX_SESSIONS: usize = 8;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static SESSIONS: OnceLock<Mutex<BTreeMap<String, Session>>> = OnceLock::new();

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    action: String,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    input: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

struct Session {
    workspace: PathBuf,
    child: GroupChild,
    stdin: ChildStdin,
    output: Arc<Mutex<VecDeque<u8>>>,
}

pub struct TerminalSessionTool {
    shell: crate::shell::ShellTool,
}

impl TerminalSessionTool {
    pub fn detect() -> Result<Self> {
        Ok(Self {
            shell: crate::shell::ShellTool::detect()?,
        })
    }
}

#[async_trait]
impl Tool for TerminalSessionTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Start and control a persistent shell process. Use start for servers or REPLs, write to send stdin, read to collect output, and stop to end a session. Each start and input requires shell approval.".into(),
            input_schema: json!({
                "type":"object",
                "properties": {
            "action":{"type":"string","enum":["start","read","write","wait","stop","list"]},
                    "command":{"type":"string"},
                    "session_id":{"type":"string"},
            "input":{"type":"string"},
            "timeout_ms":{"type":"integer","minimum":1,"maximum":300000}
                },
                "required":["action"],"additionalProperties":false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let args: Arguments = parse_arguments(NAME, arguments)?;
        match args.action.as_str() {
            "start" => self.start(args.command, context).await,
            "read" => self.read(args.session_id, context),
            "write" => self.write(args.session_id, args.input, context).await,
            "wait" => self.wait(args.session_id, args.timeout_ms, context).await,
            "stop" => self.stop(args.session_id, context),
            "list" => self.list(context),
            _ => Err(tool_error(
                NAME,
                "action must be start, read, write, wait, stop, or list",
            )),
        }
    }
}

impl TerminalSessionTool {
    async fn start(&self, command: Option<String>, context: &ToolContext) -> Result<ToolOutput> {
        let command = command
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| tool_error(NAME, "start requires a non-empty command"))?;
        context
            .authorize_permission(PermissionRequest::command(NAME, &command))
            .await?;
        if context.cancellation().is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        let sessions = SESSIONS.get_or_init(|| Mutex::new(BTreeMap::new()));
        if sessions
            .lock()
            .map_err(|_| tool_error(NAME, "session registry is unavailable"))?
            .len()
            >= MAX_SESSIONS
        {
            return Err(tool_error(
                NAME,
                format!("at most {MAX_SESSIONS} persistent sessions may run"),
            ));
        }
        let (program, mut args) = self.shell.command_line(&command);
        let launch = SandboxLaunch::prepare(
            context.os(),
            context.sandbox_policy(),
            context.workspace_root(),
            program,
            &args,
        )?;
        let program = launch.program().to_owned();
        args = launch
            .args()
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let os = context.os();
        let workspace = context.workspace_root().to_path_buf();
        let process_workspace = workspace.clone();
        let spawned = tokio::task::spawn_blocking(move || {
            launch.run(move || {
                let mut child = std::process::Command::new(program)
                    .args(args)
                    .env_clear()
                    .envs(nonius_platform::process::safe_child_environment(
                        os,
                        std::env::vars_os(),
                    ))
                    .current_dir(&process_workspace)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .group_spawn()
                    .map_err(|error| {
                        tool_error(NAME, format!("failed to start process: {error}"))
                    })?;
                let stdin = child
                    .inner()
                    .stdin
                    .take()
                    .ok_or_else(|| tool_error(NAME, "process stdin unavailable"))?;
                let stdout = child
                    .inner()
                    .stdout
                    .take()
                    .ok_or_else(|| tool_error(NAME, "process stdout unavailable"))?;
                let stderr = child
                    .inner()
                    .stderr
                    .take()
                    .ok_or_else(|| tool_error(NAME, "process stderr unavailable"))?;
                Ok((child, stdin, stdout, stderr))
            })
        })
        .await
        .map_err(|error| tool_error(NAME, format!("sandbox launcher failed: {error}")))??;
        let (child, stdin, stdout, stderr) = spawned;
        let id = format!("ts-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let output = Arc::new(Mutex::new(VecDeque::new()));
        for mut reader in [Box::new(stdout) as Box<dyn Read + Send>, Box::new(stderr)] {
            let buffer = Arc::clone(&output);
            thread::spawn(move || {
                let mut chunk = [0; 4096];
                while let Ok(count) = reader.read(&mut chunk) {
                    if count == 0 {
                        break;
                    }
                    if let Ok(mut data) = buffer.lock() {
                        for byte in &chunk[..count] {
                            data.push_back(*byte);
                        }
                        while data.len() > BUFFER_LIMIT {
                            data.pop_front();
                        }
                    }
                }
            });
        }
        let mut registry = sessions
            .lock()
            .map_err(|_| tool_error(NAME, "session registry is unavailable"))?;
        if registry.len() >= MAX_SESSIONS {
            drop(registry);
            let mut child = child;
            let _ = child.kill();
            let _ = child.wait();
            return Err(tool_error(NAME, "persistent session limit reached"));
        }
        registry.insert(
            id.clone(),
            Session {
                workspace,
                child,
                stdin,
                output,
            },
        );
        Ok(ToolOutput::new(format!(
            "Started persistent terminal session `{id}`. Use read/write/stop with this session_id."
        )))
    }

    fn read(&self, id: Option<String>, context: &ToolContext) -> Result<ToolOutput> {
        let id = required_id(id)?;
        let mut sessions = session_lock()?;
        let session = scoped_session(&mut sessions, &id, context.workspace_root())?;
        let output = session
            .output
            .lock()
            .map_err(|_| tool_error(NAME, "output buffer unavailable"))?;
        let text =
            String::from_utf8_lossy(&output.iter().copied().collect::<Vec<_>>()).into_owned();
        let status = session
            .child
            .try_wait()
            .ok()
            .flatten()
            .map(|s| {
                format!(
                    "\n[process exited: {}]",
                    s.code()
                        .map_or_else(|| "signal".into(), |code| code.to_string())
                )
            })
            .unwrap_or_default();
        Ok(bounded_output(
            format!("{text}{status}"),
            context.max_output_bytes(),
        ))
    }

    async fn wait(
        &self,
        id: Option<String>,
        timeout_ms: Option<u64>,
        context: &ToolContext,
    ) -> Result<ToolOutput> {
        let id = required_id(id)?;
        let timeout_ms = timeout_ms.unwrap_or(30_000);
        if !(1..=300_000).contains(&timeout_ms) {
            return Err(tool_error(NAME, "timeout_ms must be between 1 and 300000"));
        }
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let exited = {
                let mut sessions = session_lock()?;
                let session = scoped_session(&mut sessions, &id, context.workspace_root())?;
                session
                    .child
                    .try_wait()
                    .map_err(|error| {
                        tool_error(NAME, format!("could not inspect process: {error}"))
                    })?
                    .is_some()
            };
            if exited {
                return self.read(Some(id), context);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(ToolOutput::new(format!(
                    "Process is still running after {timeout_ms} ms.\n{}",
                    self.read(Some(id), context)?.text
                )));
            }
            tokio::select! {
                _ = context.cancellation().cancelled() => return Err(NoniusError::Cancelled),
                _ = tokio::time::sleep(remaining.min(Duration::from_millis(50))) => {}
            }
        }
    }

    async fn write(
        &self,
        id: Option<String>,
        input: Option<String>,
        context: &ToolContext,
    ) -> Result<ToolOutput> {
        let id = required_id(id)?;
        let input = input.ok_or_else(|| tool_error(NAME, "write requires input"))?;
        context
            .authorize_permission(PermissionRequest::command(
                NAME,
                format!("terminal session {id}: {input}"),
            ))
            .await?;
        let mut sessions = session_lock()?;
        let session = scoped_session(&mut sessions, &id, context.workspace_root())?;
        session
            .stdin
            .write_all(input.as_bytes())
            .and_then(|_| session.stdin.flush())
            .map_err(|error| tool_error(NAME, format!("could not write to session: {error}")))?;
        Ok(ToolOutput::new(format!(
            "Wrote {} bytes to `{id}`.",
            input.len()
        )))
    }

    fn stop(&self, id: Option<String>, context: &ToolContext) -> Result<ToolOutput> {
        let id = required_id(id)?;
        let mut sessions = session_lock()?;
        scoped_session(&mut sessions, &id, context.workspace_root())?;
        let mut session = sessions
            .remove(&id)
            .ok_or_else(|| tool_error(NAME, "session not found"))?;
        if session.child.try_wait().ok().flatten().is_none() {
            match session.child.kill() {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {}
                Err(error) => {
                    return Err(tool_error(NAME, format!("could not stop process: {error}")));
                }
            }
            let _ = session.child.wait();
        }
        Ok(ToolOutput::new(format!("Stopped terminal session `{id}`.")))
    }

    fn list(&self, context: &ToolContext) -> Result<ToolOutput> {
        let mut sessions = session_lock()?;
        let ids = sessions
            .iter_mut()
            .filter(|(_, s)| s.workspace == context.workspace_root())
            .map(|(id, s)| {
                format!(
                    "{id}{}",
                    if s.child.try_wait().ok().flatten().is_some() {
                        " (exited)"
                    } else {
                        " (running)"
                    }
                )
            })
            .collect::<Vec<_>>();
        Ok(ToolOutput::new(if ids.is_empty() {
            "No terminal sessions.".into()
        } else {
            ids.join("\n")
        }))
    }
}

fn session_lock() -> Result<std::sync::MutexGuard<'static, BTreeMap<String, Session>>> {
    SESSIONS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .map_err(|_| tool_error(NAME, "session registry is unavailable"))
}

fn scoped_session<'a>(
    sessions: &'a mut BTreeMap<String, Session>,
    id: &str,
    workspace: &std::path::Path,
) -> Result<&'a mut Session> {
    let session = sessions
        .get_mut(id)
        .ok_or_else(|| tool_error(NAME, "session not found"))?;
    if session.workspace != workspace {
        return Err(tool_error(NAME, "session belongs to another workspace"));
    }
    Ok(session)
}

fn required_id(id: Option<String>) -> Result<String> {
    id.filter(|value| !value.trim().is_empty())
        .ok_or_else(|| tool_error(NAME, "this action requires session_id"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{context, TempDir};
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn wait_rejects_timeout_outside_the_supported_range() {
        let workspace = TempDir::new();
        let context = context(workspace.path());
        let tool = TerminalSessionTool::detect().unwrap();
        let error = tool
            .execute(
                json!({"action":"wait","session_id":"missing","timeout_ms":0}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("timeout_ms must be between 1 and 300000"));

        let cancelled = ToolContext::new(workspace.path(), CancellationToken::new())
            .unwrap()
            .with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full);
        let error = tool
            .execute(
                json!({"action":"wait","session_id":"missing","timeout_ms":300001}),
                &cancelled,
            )
            .await
            .unwrap_err();
        assert!(error
            .to_string()
            .contains("timeout_ms must be between 1 and 300000"));
    }

    #[tokio::test]
    async fn start_strips_secret_environment_variables() {
        struct EnvGuard {
            key: &'static str,
            previous: Option<std::ffi::OsString>,
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match &self.previous {
                    Some(value) => std::env::set_var(self.key, value),
                    None => std::env::remove_var(self.key),
                }
            }
        }
        let secret = "nonius-terminal-secret-value-do-not-leak";
        let _guard = EnvGuard {
            key: "OPENAI_API_KEY",
            previous: std::env::var_os("OPENAI_API_KEY"),
        };
        std::env::set_var("OPENAI_API_KEY", secret);

        let workspace = TempDir::new();
        let context = context(workspace.path());
        let tool = TerminalSessionTool::detect().unwrap();
        let command = if cfg!(windows) {
            "echo %OPENAI_API_KEY%"
        } else {
            "printf '%s' \"$OPENAI_API_KEY\""
        };
        context.permissions().resolve(
            &PermissionRequest::command(NAME, command),
            nonius_protocol::op::Approval::Allow,
        );
        let started = tool
            .execute(json!({"action":"start","command":command}), &context)
            .await
            .unwrap();
        let session_id = started
            .text
            .split('`')
            .nth(1)
            .expect("session id in output")
            .to_owned();
        let output = tool
            .execute(
                json!({"action":"wait","session_id":session_id,"timeout_ms":5000}),
                &context,
            )
            .await
            .unwrap();
        let _ = tool
            .execute(json!({"action":"stop","session_id":session_id}), &context)
            .await;
        assert!(
            !output.text.contains(secret),
            "secret leaked into terminal session: {}",
            output.text
        );
    }
}
