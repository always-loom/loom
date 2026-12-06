//! CLI for agent sessions and Loom installation diagnostics.

mod auth_cmd;
mod commands_cmd;
mod config_cmd;
mod doctor_cmd;
mod mcp_cmd;
mod output;
mod plugin_cmd;
mod skill_cmd;
mod tools_cmd;

use clap::{Parser, Subcommand};
use loom_core::{BuiltinCommand, CoreBuilder, InputCommand};
use loom_protocol::{LoomError, Result};
use output::OutputFormat;
use std::{
    io::{self, Write},
    process::ExitCode,
};

#[derive(Debug, Parser)]
#[command(name = "loom", version, about = "AI agent for local workspaces")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run one task and then exit.
    Exec {
        /// Task for the agent to complete.
        task: String,
        /// Output format: text, json, or stream-json.
        #[arg(long, value_enum, default_value = "text")]
        output_format: OutputFormat,
    },
    /// Show credential status without printing values.
    Auth,
    /// Show the effective configuration and its file locations.
    Config,
    /// Check configuration and runtime capabilities.
    Doctor,
    /// Login/logout OAuth untuk server MCP remote.
    Mcp {
        #[command(subcommand)]
        command: mcp_cmd::McpCommand,
    },
    /// List or load skills.
    Skills {
        #[command(subcommand)]
        command: skill_cmd::SkillCommand,
    },
    /// List registered tools, including custom tools from configuration.
    Tools {
        #[command(subcommand)]
        command: tools_cmd::ToolsCommand,
    },
    /// List or read custom slash commands.
    Commands {
        #[command(subcommand)]
        command: commands_cmd::CommandsCommand,
    },
    /// Install, list, and remove plugins and marketplaces.
    Plugin {
        #[command(subcommand)]
        command: plugin_cmd::PluginCommand,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("loom: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Some(Command::Exec {
            task,
            output_format,
        }) => {
            if task.trim().is_empty() {
                return Err(LoomError::Config("task must not be empty".into()));
            }
            let core = CoreBuilder::discover()?.build()?;
            let session = core.new_session(Some(task.clone())).await?;
            let mut events = session.handle().subscribe();
            let outcome = output::run_turn(&session, &mut events, &task, output_format).await?;
            if outcome.succeeded() {
                Ok(ExitCode::SUCCESS)
            } else {
                Ok(ExitCode::FAILURE)
            }
        }
        Some(Command::Auth) => {
            let builder = CoreBuilder::discover()?;
            auth_cmd::run(&builder);
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Config) => {
            let builder = CoreBuilder::discover()?;
            config_cmd::run(&builder);
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Doctor) => {
            let builder = CoreBuilder::discover()?;
            Ok(if doctor_cmd::run(&builder) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        Some(Command::Mcp { command }) => {
            let builder = CoreBuilder::discover()?;
            mcp_cmd::run(&builder, command).await?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Skills { command }) => {
            let builder = CoreBuilder::discover()?;
            skill_cmd::run(&builder, command)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Tools { command }) => {
            let builder = CoreBuilder::discover()?;
            tools_cmd::run(&builder, command)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Commands { command }) => {
            let builder = CoreBuilder::discover()?;
            commands_cmd::run(&builder, command)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Plugin { command }) => {
            let builder = CoreBuilder::discover()?;
            plugin_cmd::run(&builder, command)?;
            Ok(ExitCode::SUCCESS)
        }
        None => run_repl().await,
    }
}

async fn run_repl() -> Result<ExitCode> {
    let core = CoreBuilder::discover()?.build()?;
    let mut session = core.new_session(None).await?;
    let mut events = session.handle().subscribe();

    println!("Loom — enter a task; use /exit to quit.");
    loop {
        print!("loom> ");
        io::stdout()
            .flush()
            .map_err(|error| LoomError::Internal(format!("failed to write prompt: {error}")))?;
        let mut line = String::new();
        if io::stdin()
            .read_line(&mut line)
            .map_err(|error| LoomError::Internal(format!("failed to read input: {error}")))?
            == 0
        {
            break;
        }
        let task = line.trim();
        if task.is_empty() {
            continue;
        }
        if matches!(task, "/exit" | "/quit") {
            break;
        }
        let prompt = match core.resolve_input(task) {
            Ok(InputCommand::Task(task)) => task,
            Ok(InputCommand::Custom { prompt, .. }) => prompt,
            Ok(InputCommand::ShellCommand(command)) => format!(
                "Execute this exact shell command using the shell tool. Do not alter it or perform unrelated actions:\n\n{command}"
            ),
            Ok(InputCommand::EmptyShellCommand) => {
                eprintln!("Usage: !<shell command>");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Help)) => {
                println!("Commands: /help, /clear, /exit, /quit. Custom commands: /name args from ~/.loom/commands or .loom/commands.");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Clear)) => {
                println!("/clear is a TUI command; the CLI REPL has no transcript to clear.");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Exit)) => break,
            Ok(InputCommand::Builtin(BuiltinCommand::Unknown(name))) => {
                let custom = core.command_names();
                if custom.is_empty() {
                    eprintln!("Unknown command: {name}. Use /help.");
                } else {
                    eprintln!(
                        "Unknown command: {name}. Custom commands: {}. Use /help.",
                        custom.join(", ")
                    );
                }
                continue;
            }
            Err(error) => {
                eprintln!("{error}");
                continue;
            }
        };
        let outcome = output::run_turn(&session, &mut events, &prompt, OutputFormat::Text).await?;
        if !outcome.succeeded() {
            eprintln!("Turn failed; fix the configuration or task, then try again.");
        }
        if outcome.requires_new_session() {
            session
                .handle()
                .submit(loom_protocol::op::Op::Shutdown)
                .await?;
            session = core.new_session(None).await?;
            events = session.handle().subscribe();
            eprintln!("Previous history is no longer in use; a new session has started.");
        }
    }

    session
        .handle()
        .submit(loom_protocol::op::Op::Shutdown)
        .await?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_accepts_exec_json_formats_and_diagnostic_commands() {
        assert!(
            Cli::try_parse_from(["loom", "exec", "edit file", "--output-format", "json"]).is_ok()
        );
        assert!(Cli::try_parse_from([
            "loom",
            "exec",
            "edit file",
            "--output-format",
            "stream-json"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["loom", "auth"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "config"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "doctor"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "tools", "list"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "commands", "list"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "commands", "load", "review"]).is_ok());
    }

    #[test]
    fn cli_accepts_mcp_login_and_logout() {
        assert!(Cli::try_parse_from(["loom", "mcp", "login", "github"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "mcp", "logout", "github"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "mcp", "login"]).is_err());
    }
}
