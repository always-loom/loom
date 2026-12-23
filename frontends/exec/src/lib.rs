//! Shared single-turn execution and output for `nonius exec` and `nonius-exec`.
pub mod output;
mod stdin_input;

use clap::Args;
use nonius_core::CoreBuilder;
use nonius_protocol::{op::Op, NoniusError, Result};
use nonius_sandbox::SandboxPolicy;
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
    /// Sandbox policy override: read-only, workspace-write, or full.
    #[arg(long, value_name = "POLICY")]
    sandbox: Option<String>,
    /// Explicitly allow non-interactive tool approvals.
    #[arg(long)]
    yes: bool,
    /// Comma-separated list of allowed tool names.
    #[arg(long, value_name = "TOOL1,TOOL2", value_delimiter = ',')]
    allow_tools: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
struct ExecPolicy<'a> {
    sandbox: Option<&'a str>,
    yes: bool,
    allow_tools: Vec<String>,
}

impl ExecArgs {
    fn validate_policy(&self) -> Result<ExecPolicy<'_>> {
        let sandbox = match self.sandbox.as_deref() {
            Some(value) => Some(validate_sandbox_policy(value)?),
            None => None,
        };
        let allow_tools = normalize_allow_tools(&self.allow_tools)?;
        Ok(ExecPolicy {
            sandbox,
            yes: self.yes,
            allow_tools,
        })
    }

    pub async fn execute(self) -> Result<ExitCode> {
        let policy = self.validate_policy()?;
        let sandbox = policy.sandbox.map(parse_sandbox_policy).transpose()?;
        let yes = policy.yes;
        let allow_tools = policy.allow_tools;

        let task = match self.task {
            Some(task) => task,
            None if self.stdin => tokio::task::spawn_blocking(stdin_input::task_from_stdin)
                .await
                .map_err(|error| {
                    NoniusError::Internal(format!("stdin reader task failed: {error}"))
                })??,
            None => return Err(NoniusError::Config("a prompt is required".into())),
        };
        if task.trim().is_empty() {
            return Err(NoniusError::Config("the prompt must not be empty".into()));
        }

        let mut builder = CoreBuilder::discover()?;
        if let Some(sandbox) = sandbox {
            builder = builder.with_sandbox_policy(sandbox);
        }
        let core = builder.build()?;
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
        let turn = output::run_turn_with_policy(
            &session,
            &mut events,
            &task,
            self.output_format,
            yes,
            &allow_tools,
        )
        .await;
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

fn validate_sandbox_policy(raw: &str) -> Result<&str> {
    parse_sandbox_policy(raw)?;
    Ok(raw)
}

fn parse_sandbox_policy(raw: &str) -> Result<SandboxPolicy> {
    match raw {
        "read-only" => Ok(SandboxPolicy::ReadOnly),
        "workspace-write" => Ok(SandboxPolicy::WorkspaceWrite),
        "full" => Ok(SandboxPolicy::Full),
        other => Err(NoniusError::Config(format!(
            "invalid --sandbox policy {other:?}; expected read-only, workspace-write, or full"
        ))),
    }
}

fn normalize_allow_tools(raw: &[String]) -> Result<Vec<String>> {
    raw.iter()
        .map(|entry| {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                return Err(NoniusError::Config(
                    "--allow-tools entries must not be empty".into(),
                ));
            }
            Ok(trimmed.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct TestCli {
        #[command(flatten)]
        args: ExecArgs,
    }

    #[test]
    fn defaults_keep_safe_policy() {
        let cli = TestCli::try_parse_from(["nonius-exec", "hello"]).unwrap();
        assert_eq!(
            cli.args.validate_policy().unwrap(),
            ExecPolicy {
                sandbox: None,
                yes: false,
                allow_tools: Vec::new(),
            }
        );
    }

    #[test]
    fn parses_sandbox_yes_and_allow_tools_flags() {
        let cli = TestCli::try_parse_from([
            "nonius-exec",
            "--sandbox",
            "read-only",
            "--yes",
            "--allow-tools",
            "read_file, list_dir",
            "inspect",
        ])
        .unwrap();
        assert_eq!(
            cli.args.validate_policy().unwrap(),
            ExecPolicy {
                sandbox: Some("read-only"),
                yes: true,
                allow_tools: vec!["read_file".into(), "list_dir".into()],
            }
        );
    }

    #[test]
    fn accepts_all_supported_sandbox_policies() {
        for policy in ["read-only", "workspace-write", "full"] {
            let cli = TestCli::try_parse_from(["nonius-exec", "--sandbox", policy, "hi"]).unwrap();
            assert_eq!(cli.args.validate_policy().unwrap().sandbox, Some(policy));
        }
    }

    #[test]
    fn rejects_invalid_sandbox_and_empty_allow_tools() {
        let bad_sandbox =
            TestCli::try_parse_from(["nonius-exec", "--sandbox", "none", "hi"]).unwrap();
        assert!(bad_sandbox.args.validate_policy().is_err());

        let empty_tool =
            TestCli::try_parse_from(["nonius-exec", "--allow-tools", "read_file,", "hi"]).unwrap();
        assert!(empty_tool.args.validate_policy().is_err());
    }

    #[test]
    fn approval_policy_matches_yes_or_allow_tools() {
        let allow_tools = vec!["read_file".to_owned(), "list_dir".to_owned()];
        assert!(!output::should_auto_approve(false, &[], "shell"));
        assert!(output::should_auto_approve(true, &[], "shell"));
        assert!(output::should_auto_approve(
            false,
            &allow_tools,
            "read_file"
        ));
        assert!(!output::should_auto_approve(false, &allow_tools, "shell"));
    }
}
