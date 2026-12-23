//! Execute a validated custom tool as a sandboxed process.

use async_trait::async_trait;
use nonius_permission::PermissionRequest;
use nonius_protocol::{NoniusError, Result};
use nonius_sandbox::SandboxLaunch;
use nonius_tools::{run_process, Tool, ToolContext, ToolDefinition, ToolOutput};
use serde_json::Value;
use std::path::Path;

use crate::spec::{substitute, CustomToolSpec};

/// A tool backed by a config command template.
pub struct CustomTool {
    spec: CustomToolSpec,
}

impl CustomTool {
    /// Parse and validate a custom tool from config fields.
    pub fn new(name: &str, description: &str, command: &str, input_schema: &str) -> Result<Self> {
        Ok(Self {
            spec: CustomToolSpec::new(name, description, command, input_schema)?,
        })
    }
}

#[async_trait]
impl Tool for CustomTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.spec.name().to_owned(),
            description: self.spec.description().to_owned(),
            input_schema: self.spec.input_schema().clone(),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        crate::spec::validate_input(&self.spec, &arguments)?;
        let arguments = arguments
            .as_object()
            .ok_or_else(|| tool_error(self.spec.name(), "arguments must be a JSON object"))?;
        let argv: Vec<String> = self
            .spec
            .argv()
            .iter()
            .map(|token| substitute(token, arguments, self.spec.name()))
            .collect::<Result<Vec<_>>>()?;
        let program = argv
            .first()
            .cloned()
            .ok_or_else(|| tool_error(self.spec.name(), "command has no program"))?;
        let program = resolve_program(&program, context.workspace_root());
        let display = display_command(&argv);

        if context.cancellation().is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        context
            .authorize_permission(PermissionRequest::command(self.spec.name(), &display))
            .await?;
        if context.cancellation().is_cancelled() {
            return Err(NoniusError::Cancelled);
        }

        let workspace = context.workspace_root().to_path_buf();
        let os = context.os();
        let policy = context.sandbox_policy();
        let cancellation = context.cancellation().clone();
        let timeout = context.command_timeout();
        let output_limit = context.max_output_bytes();
        let name = self.spec.name().to_owned();
        let runtime_name = name.clone();

        tokio::task::spawn_blocking(move || {
            let launch = SandboxLaunch::prepare(os, policy, &workspace, &program, &argv[1..])
                .map_err(|error| {
                    tool_error(&runtime_name, format!("failed to prepare sandbox: {error}"))
                })?;
            let program = launch.program().to_owned();
            let args = launch.args().to_vec();
            launch.run(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| {
                        tool_error(&runtime_name, format!("failed to create runtime: {error}"))
                    })?;
                runtime.block_on(run_process(
                    &runtime_name,
                    &program,
                    &args,
                    &workspace,
                    &cancellation,
                    timeout,
                    output_limit,
                ))
            })
        })
        .await
        .map_err(|error| tool_error(&name, format!("custom tool runtime failed: {error}")))?
    }
}

fn resolve_program(program: &str, workspace: &Path) -> String {
    let path = Path::new(program);
    if path.is_absolute() || (!program.contains('/') && !program.contains('\\')) {
        program.to_owned()
    } else {
        workspace.join(path).to_string_lossy().into_owned()
    }
}

fn display_command(argv: &[String]) -> String {
    argv.iter()
        .map(|argument| quote_argument(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_argument(value: &str) -> String {
    if value.is_empty() {
        return "''".into();
    }
    if value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "-_./=:@+,%".contains(character))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn tool_error(tool: &str, message: impl Into<String>) -> NoniusError {
    NoniusError::Tool {
        name: tool.into(),
        message: message.into(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use nonius_permission::PermissionOutcome;
    use nonius_protocol::op::Approval;
    use serde_json::json;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;
    use tokio_util::sync::CancellationToken;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "nonius-custom-tools-test-{}-{id}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn schema(properties: &str, required: &[&str]) -> String {
        format!(
            r#"{{"type":"object","properties":{properties},"required":{required:?},"additionalProperties":false}}"#
        )
    }

    fn context(workspace: &Path) -> ToolContext {
        ToolContext::new(workspace, CancellationToken::new()).unwrap()
    }

    #[cfg(target_os = "linux")]
    fn has_required_landlock(workspace: &Path) -> bool {
        match nonius_sandbox::linux::run_in_restricted_thread(
            nonius_sandbox::SandboxPolicy::WorkspaceWrite,
            workspace,
            || Ok::<_, NoniusError>(()),
        ) {
            Ok(()) => true,
            Err(error)
                if error
                    .to_string()
                    .contains("kernel does not support all required Landlock rules") =>
            {
                eprintln!("skipping sandbox test on unsupported Landlock kernel: {error}");
                false
            }
            Err(error) => panic!("Landlock preflight failed unexpectedly: {error}"),
        }
    }

    fn approve(context: &ToolContext, tool: &str, command: &str) {
        let outcome = context
            .permissions()
            .resolve(&PermissionRequest::command(tool, command), Approval::Allow);
        assert!(matches!(outcome, PermissionOutcome::Allowed));
    }

    fn display_for(tool: &CustomTool, arguments: &Value) -> String {
        let arguments = arguments.as_object().unwrap();
        let argv = tool
            .spec
            .argv()
            .iter()
            .map(|token| substitute(token, arguments, tool.spec.name()))
            .collect::<Result<Vec<_>>>()
            .unwrap();
        display_command(&argv)
    }

    #[tokio::test]
    async fn executes_arguments_without_resplitting() {
        let workspace = TempDir::new();
        let tool = CustomTool::new(
            "echo_arg",
            "Print one argument",
            "/usr/bin/printf '%s\\n' {value}",
            &schema(r#"{"value":{"type":"string"}}"#, &["value"]),
        )
        .unwrap();
        let context =
            context(workspace.path()).with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full);
        let arguments = json!({"value": "hello world"});
        approve(&context, "echo_arg", &display_for(&tool, &arguments));
        let output = tool.execute(arguments, &context).await.unwrap();
        assert_eq!(output.text, "[exit code: 0]\nhello world\n");
        assert!(!output.truncated);
    }

    #[tokio::test]
    async fn runs_relative_program_from_workspace() {
        let workspace = TempDir::new();
        let script = workspace.path().join("print.sh");
        fs::write(&script, "#!/bin/sh\nprintf '%s\\n' \"$1\"\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let tool = CustomTool::new(
            "print_arg",
            "Print an argument",
            "./print.sh {value}",
            &schema(r#"{"value":{"type":"string"}}"#, &["value"]),
        )
        .unwrap();
        let context =
            context(workspace.path()).with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full);
        let arguments = json!({"value": "relative works"});
        approve(&context, "print_arg", &display_for(&tool, &arguments));
        let output = tool.execute(arguments, &context).await.unwrap();
        assert!(output.text.contains("relative works"));
    }

    #[tokio::test]
    async fn schema_errors_happen_before_execution() {
        let workspace = TempDir::new();
        let tool = CustomTool::new(
            "must_not_run",
            "Should not run",
            "/bin/sh -c 'touch should_not_exist'",
            &schema(r#"{"value":{"type":"string"}}"#, &["value"]),
        )
        .unwrap();
        let context = context(workspace.path());
        let error = tool.execute(json!({}), &context).await.unwrap_err();
        assert!(error
            .to_string()
            .contains("missing required argument 'value'"));
        assert!(!workspace.path().join("should_not_exist").exists());
    }

    #[tokio::test]
    async fn reports_nonzero_exit_as_output() {
        let workspace = TempDir::new();
        let tool = CustomTool::new(
            "fail",
            "Fail with a code",
            "/bin/sh -c 'exit 3'",
            &schema("{}", &[]),
        )
        .unwrap();
        let context =
            context(workspace.path()).with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full);
        let arguments = json!({});
        approve(&context, "fail", &display_for(&tool, &arguments));
        let output = tool.execute(arguments, &context).await.unwrap();
        assert!(output.text.starts_with("[exit code: 3]"));
    }

    #[tokio::test]
    async fn requires_approval() {
        let workspace = TempDir::new();
        let tool = CustomTool::new(
            "needs_approval",
            "Needs approval",
            "/bin/true",
            &schema("{}", &[]),
        )
        .unwrap();
        let context = context(workspace.path());
        let error = tool.execute(json!({}), &context).await.unwrap_err();
        assert!(error.to_string().contains("approval required"));
    }

    #[tokio::test]
    async fn timeout_stops_the_process() {
        let workspace = TempDir::new();
        let tool = CustomTool::new(
            "slow",
            "Slow command",
            "/bin/sh -c 'sleep 10'",
            &schema("{}", &[]),
        )
        .unwrap();
        let context = context(workspace.path())
            .with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full)
            .with_limits(1024, std::time::Duration::from_millis(100));
        let arguments = json!({});
        approve(&context, "slow", &display_for(&tool, &arguments));
        let output = tool.execute(arguments, &context).await.unwrap();
        assert!(output.text.contains("timed out"));
    }

    #[tokio::test]
    async fn cancellation_stops_the_process() {
        let workspace = TempDir::new();
        let tool = CustomTool::new(
            "slow_cancel",
            "Slow command",
            "/bin/sh -c 'sleep 10'",
            &schema("{}", &[]),
        )
        .unwrap();
        let token = CancellationToken::new();
        let context = ToolContext::new(workspace.path(), token.clone())
            .unwrap()
            .with_sandbox_policy(nonius_sandbox::SandboxPolicy::Full)
            .with_limits(1024, std::time::Duration::from_secs(10));
        let arguments = json!({});
        approve(&context, "slow_cancel", &display_for(&tool, &arguments));
        let task = tokio::spawn({
            let context = context;
            let token = token.clone();
            async move {
                if token.is_cancelled() {
                    return Err(NoniusError::Cancelled);
                }
                tool.execute(json!({}), &context).await
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        token.cancel();
        let error = tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(matches!(error, NoniusError::Cancelled));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn sandbox_blocks_writes_outside_workspace() {
        let workspace = TempDir::new();
        if !has_required_landlock(workspace.path()) {
            return;
        }
        let outside = TempDir::new();
        let target = outside.path().join("blocked.txt");
        let script = workspace.path().join("write.sh");
        fs::write(
            &script,
            format!("#!/bin/sh\nprintf blocked > {}\n", target.display()),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let tool = CustomTool::new(
            "write_outside",
            "Writes outside",
            "./write.sh",
            &schema("{}", &[]),
        )
        .unwrap();
        let context = context(workspace.path());
        let arguments = json!({});
        approve(&context, "write_outside", &display_for(&tool, &arguments));
        let output = tool.execute(arguments, &context).await.unwrap();
        assert!(!target.exists(), "target exists; output: {}", output.text);
        assert!(!output.text.starts_with("[exit code: 0]"));
    }
}
