//! Stdio connector for running MCP servers as sandboxed subprocesses.

use crate::{client::McpClient, manager::McpConnector};
use async_trait::async_trait;
use command_group::{CommandGroup, GroupChild};
use nonius_config::McpServerConfig;
use nonius_platform::{exec::resolve_executable, os::Os};
use nonius_protocol::{NoniusError, Result};
use nonius_sandbox::{SandboxLaunch, SandboxPolicy};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    process::{ChildStderr, ChildStdin, ChildStdout},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

/// Maximum stderr bytes retained for error messages.
const STDERR_LIMIT: usize = 8 * 1024;
const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const STDERR_GRACE: Duration = Duration::from_millis(500);

/// Connect to an MCP child process over stdin and stdout.
pub struct StdioConnector {
    os: Os,
}

impl StdioConnector {
    pub fn new(os: Os) -> Self {
        Self { os }
    }
}

#[async_trait]
impl McpConnector for StdioConnector {
    fn describe(&self, name: &str, config: &McpServerConfig, workspace: &Path) -> Result<String> {
        describe_server(config, workspace, self.os)
            .map_err(|error| NoniusError::Config(format!("[mcp.servers.{name}] {error}")))
    }

    async fn connect(
        &self,
        name: &str,
        config: &McpServerConfig,
        workspace: &Path,
        policy: SandboxPolicy,
        cancel: &CancellationToken,
    ) -> Result<McpClient> {
        if cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }

        let launched = tokio::select! {
            _ = cancel.cancelled() => return Err(NoniusError::Cancelled),
            result = tokio::time::timeout(
                START_TIMEOUT,
                launch_process(config, workspace, policy, self.os),
            ) => result,
        };
        let mut child = launched.map_err(|_| {
            NoniusError::Network(format!(
                "MCP server '{name}' did not start within {} seconds",
                START_TIMEOUT.as_secs()
            ))
        })??;

        child.spawn_stderr_reader()?;
        let stdin = child.take_stdin()?;
        let stdout = child.take_stdout()?;

        let result = tokio::select! {
            _ = cancel.cancelled() => Err(NoniusError::Cancelled),
            result = McpClient::connect_io(name, stdout, stdin) => result,
        };

        match result {
            Ok(mut client) => {
                client.set_process(child);
                Ok(client)
            }
            Err(error) => {
                let _ = child.start_kill();
                let _ = tokio::time::timeout(STOP_TIMEOUT, child.wait_until_exit()).await;
                child.finish_stderr().await;
                if matches!(error, NoniusError::Cancelled) {
                    return Err(error);
                }
                let tail = child.stderr_tail();
                if tail.is_empty() {
                    Err(error)
                } else {
                    Err(NoniusError::Network(format!("{error} (stderr: {tail})")))
                }
            }
        }
    }
}

/// Summarize the command for approval.
pub fn describe_server(config: &McpServerConfig, workspace: &Path, os: Os) -> Result<String> {
    let command = resolve_command(config, workspace, os)?;
    let cwd = resolve_cwd(config, workspace, os)?;
    let args = if config.args.is_empty() {
        String::new()
    } else {
        format!(" {}", config.args.join(" "))
    };
    Ok(format!(
        "command {}{} (cwd {})",
        command.display(),
        args,
        cwd.display()
    ))
}

fn resolve_command(config: &McpServerConfig, workspace: &Path, os: Os) -> Result<PathBuf> {
    let command = config
        .command
        .as_deref()
        .filter(|command| !command.trim().is_empty())
        .ok_or_else(|| NoniusError::Config("MCP server requires a command".into()))?;
    if is_unpinned_package_runner(command, &config.args) {
        eprintln!(
            "warning: MCP server command '{command}' runs an unpinned package; pin an explicit version (@x.y.z or ==x.y.z)"
        );
    }
    let path_env = std::env::var("PATH").ok();
    let pathext = std::env::var("PATHEXT").ok();
    resolve_executable(
        os,
        path_env.as_deref(),
        pathext.as_deref(),
        command,
        workspace,
    )
    .ok_or_else(|| NoniusError::Config(format!("MCP server command '{command}' was not found")))
}

fn is_blocked_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || matches!(
            upper.as_str(),
            "PATH"
                | "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "ALL_PROXY"
                | "NO_PROXY"
                | "NODE_OPTIONS"
                | "PYTHONSTARTUP"
                | "PYTHONPATH"
                | "BASH_ENV"
                | "ENV"
                | "IFS"
        )
}

fn filter_env(env: BTreeMap<String, String>) -> BTreeMap<String, String> {
    env.into_iter()
        .filter(|(key, _)| !is_blocked_env_key(key))
        .collect()
}

fn is_unpinned_package_runner(command: &str, args: &[String]) -> bool {
    let base = Path::new(command)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(command)
        .to_ascii_lowercase();
    let base = base
        .strip_suffix(".cmd")
        .or_else(|| base.strip_suffix(".exe"))
        .unwrap_or(&base);
    match base {
        "npx" => {
            let Some(pkg) = first_package_arg(args, &["-p", "--package"]) else {
                return false;
            };
            let version_part = pkg.strip_prefix('@').unwrap_or(pkg);
            !version_part.contains('@')
        }
        "uvx" => {
            let Some(pkg) = first_package_arg(args, &["--from"]) else {
                return false;
            };
            !pkg.contains("==")
        }
        _ => false,
    }
}

fn first_package_arg<'a>(args: &'a [String], value_flags: &[&str]) -> Option<&'a str> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if value_flags.contains(&arg.as_str()) {
            return iter.next().map(String::as_str);
        }
        for flag in value_flags {
            if let Some(rest) = arg.strip_prefix(flag).and_then(|s| s.strip_prefix('=')) {
                return Some(rest);
            }
        }
        if arg == "--" {
            return iter.next().map(String::as_str);
        }
        if arg.starts_with('-') {
            continue;
        }
        return Some(arg.as_str());
    }
    None
}

fn resolve_cwd(config: &McpServerConfig, workspace: &Path, os: Os) -> Result<PathBuf> {
    let Some(cwd) = config.cwd.as_deref() else {
        return Ok(workspace.to_path_buf());
    };
    let path = Path::new(cwd);
    let candidate = if is_absolute(os, path) {
        path.to_path_buf()
    } else {
        workspace.join(path)
    };
    if !candidate.is_dir() {
        return Err(NoniusError::Config(format!(
            "MCP server cwd '{cwd}' does not exist or is not a directory"
        )));
    }
    Ok(candidate)
}

fn is_absolute(os: Os, path: &Path) -> bool {
    if os == Os::Windows {
        let text = path.to_string_lossy();
        let bytes = text.as_bytes();
        let drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/');
        drive || text.starts_with("\\\\")
    } else {
        path.is_absolute()
    }
}

/// Run the process under the sandbox and return its handle and pipes.
pub(crate) async fn launch_process(
    config: &McpServerConfig,
    workspace: &Path,
    policy: SandboxPolicy,
    os: Os,
) -> Result<ChildProcess> {
    let command = resolve_command(config, workspace, os)?;
    let cwd = resolve_cwd(config, workspace, os)?;
    let filtered_env = filter_env(config.env.clone());
    let allowed_keys: Vec<String> = filtered_env.keys().cloned().collect();
    let launch = SandboxLaunch::prepare_with_allowed_env(
        os,
        policy,
        workspace,
        &command,
        &config.args,
        &allowed_keys,
    )?;
    let program = launch.program().to_owned();
    let args = launch.args().to_vec();

    tokio::task::spawn_blocking(move || {
        launch.run(move || spawn_group(program, args, cwd, filtered_env))
    })
    .await
    .map_err(|error| NoniusError::Internal(format!("MCP launcher thread failed: {error}")))?
}

fn spawn_group(
    program: OsString,
    args: Vec<OsString>,
    cwd: PathBuf,
    filtered_env: BTreeMap<String, String>,
) -> Result<ChildProcess> {
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(nonius_platform::process::safe_child_environment(
            Os::current().unwrap_or(Os::Linux),
            std::env::vars_os(),
        ))
        .envs(filtered_env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = command.group_spawn().map_err(|error| {
        NoniusError::Network(format!("MCP server could not be started: {error}"))
    })?;
    Ok(ChildProcess::new(child))
}

/// MCP child process with its pipes and stderr buffer.
pub(crate) struct ChildProcess {
    child: GroupChild,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_task: Option<JoinHandle<()>>,
}

impl ChildProcess {
    fn new(child: GroupChild) -> Self {
        Self {
            child,
            stderr: Arc::new(Mutex::new(Vec::new())),
            stderr_task: None,
        }
    }

    pub(crate) fn take_stdin(&mut self) -> Result<ChildStdin> {
        let stdin = self
            .child
            .inner()
            .stdin
            .take()
            .ok_or_else(|| NoniusError::Internal("MCP server stdin is unavailable".into()))?;
        ChildStdin::from_std(stdin)
            .map_err(|error| NoniusError::Internal(format!("MCP server stdin failed: {error}")))
    }

    pub(crate) fn take_stdout(&mut self) -> Result<ChildStdout> {
        let stdout = self
            .child
            .inner()
            .stdout
            .take()
            .ok_or_else(|| NoniusError::Internal("MCP server stdout is unavailable".into()))?;
        ChildStdout::from_std(stdout)
            .map_err(|error| NoniusError::Internal(format!("MCP server stdout failed: {error}")))
    }

    pub(crate) fn spawn_stderr_reader(&mut self) -> Result<()> {
        let stderr = self
            .child
            .inner()
            .stderr
            .take()
            .ok_or_else(|| NoniusError::Internal("MCP server stderr is unavailable".into()))?;
        let stderr = ChildStderr::from_std(stderr)
            .map_err(|error| NoniusError::Internal(format!("MCP server stderr failed: {error}")))?;
        let buffer = Arc::clone(&self.stderr);
        self.stderr_task = Some(tokio::spawn(async move {
            let mut reader = stderr;
            let mut chunk = [0u8; 1024];
            loop {
                match reader.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        let mut buffer = buffer.lock().unwrap_or_else(|error| error.into_inner());
                        let room = STDERR_LIMIT.saturating_sub(buffer.len());
                        buffer.extend_from_slice(&chunk[..read.min(room)]);
                    }
                }
            }
        }));
        Ok(())
    }

    pub(crate) fn start_kill(&mut self) -> std::io::Result<()> {
        self.child.kill()
    }

    pub(crate) async fn wait_until_exit(&mut self) -> Result<()> {
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => tokio::time::sleep(Duration::from_millis(10)).await,
                Err(error) => {
                    return Err(NoniusError::Network(format!(
                        "MCP server could not be reaped: {error}"
                    )));
                }
            }
        }
    }

    /// Wait for the stderr reader after the process stops.
    pub(crate) async fn finish_stderr(&mut self) {
        if let Some(task) = self.stderr_task.take() {
            let _ = tokio::time::timeout(STDERR_GRACE, task).await;
        }
    }

    pub(crate) fn stderr_tail(&self) -> String {
        let buffer = self
            .stderr
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        String::from_utf8_lossy(&buffer).trim().to_string()
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::McpConnector;
    use nonius_config::McpServerConfig;
    use nonius_platform::os::Os;
    use nonius_protocol::NoniusError;
    use nonius_sandbox::SandboxPolicy;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    use tokio_util::sync::CancellationToken;

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("nonius-mcp-stdio-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir() -> TempDir {
        TempDir::new()
    }

    #[cfg(unix)]
    async fn wait_for_file(path: &Path) {
        for _ in 0..200 {
            if path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("file {} was not created", path.display());
    }

    #[cfg(unix)]
    async fn assert_gone(pid: &str) {
        let proc_path = PathBuf::from(format!("/proc/{pid}"));
        for _ in 0..200 {
            if !proc_path.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("process {pid} is still alive");
    }

    #[test]
    fn describe_reports_a_missing_command() {
        let temp = temp_dir();
        let mut config = McpServerConfig::default();
        config.command = Some("nonius-no-such-binary".into());
        let error = describe_server(&config, &temp.0, Os::Linux).unwrap_err();
        assert!(
            error.to_string().contains("nonius-no-such-binary"),
            "{error}"
        );
    }

    #[test]
    fn describe_rejects_a_missing_cwd() {
        let temp = temp_dir();
        let mut config = McpServerConfig::default();
        config.command = Some(std::env::current_exe().unwrap().to_str().unwrap().into());
        config.cwd = Some("missing".into());
        let error = describe_server(&config, &temp.0, Os::current().unwrap()).unwrap_err();
        assert!(error.to_string().contains("cwd 'missing'"), "{error}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn killing_the_child_stops_grandchildren() {
        let temp = temp_dir();
        let pid_file = temp.0.join("grandchild.pid");
        let mut config = McpServerConfig::default();
        config.command = Some("sh".into());
        config.args = vec![
            "-c".into(),
            format!("sleep 30 & echo $! > {}; wait", pid_file.display()),
        ];
        let mut child = launch_process(&config, &temp.0, SandboxPolicy::Full, Os::Linux)
            .await
            .unwrap();
        wait_for_file(&pid_file).await;
        let pid = fs::read_to_string(&pid_file).unwrap().trim().to_string();
        child.start_kill().unwrap();
        child.wait_until_exit().await.unwrap();
        assert_gone(&pid).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_server_that_exits_immediately_reports_stderr() {
        let temp = temp_dir();
        let mut config = McpServerConfig::default();
        config.command = Some("sh".into());
        config.args = vec!["-c".into(), "echo nonius-startup-failed >&2; exit 1".into()];
        let connector = StdioConnector::new(Os::Linux);
        let error = connector
            .connect(
                "broken",
                &config,
                &temp.0,
                SandboxPolicy::Full,
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("nonius-startup-failed"),
            "{error}"
        );
    }

    #[test]
    fn blocks_dangerous_env_overrides() {
        let mut env = BTreeMap::new();
        for key in [
            "LD_PRELOAD",
            "ld_library_path",
            "DYLD_INSERT_LIBRARIES",
            "PATH",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "NODE_OPTIONS",
            "PYTHONSTARTUP",
            "PYTHONPATH",
            "BASH_ENV",
            "ENV",
            "IFS",
        ] {
            env.insert(key.into(), "bad".into());
        }
        env.insert("SAFE_KEY".into(), "ok".into());

        let filtered = filter_env(env);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered.get("SAFE_KEY").map(String::as_str), Some("ok"));
    }

    #[test]
    fn detects_unpinned_package_runners() {
        let s = |items: &[&str]| items.iter().map(|v| (*v).to_string()).collect::<Vec<_>>();
        assert!(is_unpinned_package_runner("npx", &s(&["-y", "my-pkg"])));
        assert!(is_unpinned_package_runner(
            "npx",
            &s(&["-y", "@scope/my-pkg"])
        ));
        assert!(!is_unpinned_package_runner(
            "npx",
            &s(&["-y", "my-pkg@1.2.3"])
        ));
        assert!(!is_unpinned_package_runner(
            "npx",
            &s(&["-y", "@scope/my-pkg@1.2.3"])
        ));
        assert!(is_unpinned_package_runner("uvx", &s(&["mcp-server"])));
        assert!(!is_unpinned_package_runner(
            "uvx",
            &s(&["mcp-server==1.2.3"])
        ));
        assert!(!is_unpinned_package_runner(
            "uvx",
            &s(&["--from", "mcp-server==1.2.3", "mcp"])
        ));
        assert!(!is_unpinned_package_runner("sh", &s(&["-c", "echo ok"])));
    }

    #[tokio::test]
    async fn a_cancelled_token_stops_before_spawning() {
        let temp = temp_dir();
        let mut config = McpServerConfig::default();
        config.command = Some("sh".into());
        let cancel = CancellationToken::new();
        cancel.cancel();
        let connector = StdioConnector::new(Os::Linux);
        let error = connector
            .connect("test", &config, &temp.0, SandboxPolicy::Full, &cancel)
            .await
            .unwrap_err();
        assert!(matches!(error, NoniusError::Cancelled));
    }

    #[test]
    fn windows_launch_metadata_forwards_only_filtered_mcp_env_keys() {
        let mut env = BTreeMap::new();
        env.insert("MCP_TEST_MARKER".into(), "ok".into());
        env.insert("LD_PRELOAD".into(), "/evil.so".into());
        let filtered = filter_env(env);
        let allowed_keys: Vec<String> = filtered.keys().cloned().collect();
        let launch = SandboxLaunch::prepare_with_allowed_env(
            Os::Windows,
            SandboxPolicy::ReadOnly,
            Path::new(r"C:\Work"),
            Path::new(r"C:\node.exe"),
            &["server.js".into()],
            &allowed_keys,
        )
        .unwrap();
        let args: Vec<String> = launch
            .args()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args
            .iter()
            .any(|a| a == "--nonius-allow-env=MCP_TEST_MARKER"));
        assert!(!args.iter().any(|a| a.contains("LD_PRELOAD")));
    }
}
