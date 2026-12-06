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
    Auth {
        #[command(subcommand)]
        command: Option<auth_cmd::AuthCommand>,
    },
    /// Jalankan protokol ACP untuk integrasi IDE melalui stdin/stdout.
    Acp,
    /// Periksa status, branch, commit staged, atau buka pull request.
    Git {
        #[command(subcommand)]
        command: GitCommand,
    },
    /// Ambil diagnostik atau simbol dokumen dari server LSP lokal.
    Lsp {
        #[arg(value_enum)]
        query: LspQuery,
        path: std::path::PathBuf,
        #[arg(long)]
        server: Option<std::ffi::OsString>,
        #[arg(long, requires = "server")]
        language: Option<String>,
        #[arg(long = "server-arg", allow_hyphen_values = true, requires = "server")]
        server_args: Vec<std::ffi::OsString>,
    },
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
    /// List or delete saved memory for this workspace.
    Memory {
        #[command(subcommand)]
        command: MemoryCommand,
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

#[derive(Debug, Subcommand)]
enum GitCommand {
    Status,
    Branch {
        name: Option<String>,
    },
    Commit {
        #[arg(short, long)]
        message: String,
    },
    Pr {
        #[arg(long)]
        head: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        body: String,
    },
}

#[derive(Clone, Debug, clap::ValueEnum)]
enum LspQuery {
    Diagnostics,
    Symbols,
}

#[derive(Debug, Subcommand)]
enum MemoryCommand {
    /// List saved notes, newest first.
    List,
    /// Delete the note with this ID.
    Forget { id: i64 },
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
        Some(Command::Auth { command }) => {
            if let Some(command) = command {
                auth_cmd::change(command).await?;
            } else {
                auth_cmd::run(&CoreBuilder::discover()?);
            }
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Acp) => {
            loom_core::serve_acp(std::sync::Arc::new(CoreBuilder::discover()?.build()?)).await?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Git { command }) => {
            use loom_core::git;
            let root = current_dir()?;
            let result = match command {
                GitCommand::Status => git::status(&root).await?,
                GitCommand::Branch { name: Some(name) } => {
                    git::branch::create(&root, &name).await?
                }
                GitCommand::Branch { name: None } => git::branch::list(&root).await?,
                GitCommand::Commit { message } => git::commit::staged(&root, &message).await?,
                GitCommand::Pr { head, title, body } => {
                    git::pull_request::create(&root, &head, &title, &body).await?
                }
            };
            print!("{result}");
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Lsp {
            query,
            path,
            server,
            language,
            server_args,
        }) => {
            use loom_core::lsp::{client, servers};
            let workdir = current_dir()?;
            let path = workdir.join(path);
            let root = loom_core::workspace_root_for(&workdir)?;
            let detected = servers::for_file(&path);
            let server = match server {
                Some(program) => servers::Server {
                    program,
                    args: server_args,
                    language: language
                        .or_else(|| detected.map(|server| server.language))
                        .ok_or_else(|| {
                            LoomError::Config("tentukan --language untuk ekstensi ini".into())
                        })?,
                },
                None => detected.ok_or_else(|| {
                    LoomError::Config("tentukan --server dan --language untuk ekstensi ini".into())
                })?,
            };
            let query = match query {
                LspQuery::Diagnostics => client::Query::Diagnostics,
                LspQuery::Symbols => client::Query::Symbols,
            };
            let result = tokio::select! {
                result = client::query(&root, &path, &server, query) => result?,
                _ = tokio::signal::ctrl_c() => return Err(LoomError::Cancelled),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&result)
                    .map_err(|_| LoomError::Internal("gagal menyandikan hasil LSP".into()))?
            );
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
        Some(Command::Memory { command }) => {
            let builder = CoreBuilder::discover()?;
            match command {
                MemoryCommand::List => {
                    let notes = builder.memory_notes()?;
                    if notes.is_empty() {
                        println!("No saved memory for this workspace.");
                    }
                    for note in notes {
                        println!("{}\t{}", note.id, note.text);
                    }
                }
                MemoryCommand::Forget { id } => {
                    if !builder.forget_memory(id)? {
                        return Err(LoomError::Config(format!(
                            "memory note #{id} was not found in this workspace"
                        )));
                    }
                    println!("Forgot workspace memory #{id}.");
                }
            }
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

fn current_dir() -> Result<std::path::PathBuf> {
    std::env::current_dir()
        .map_err(|error| LoomError::Config(format!("direktori kerja tidak tersedia: {error}")))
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
        let prompt: Option<String> = match core.resolve_input(task) {
            Ok(InputCommand::Task(task)) => Some(task),
            Ok(InputCommand::Custom { prompt, .. }) => Some(prompt),
            Ok(InputCommand::ShellCommand(command)) => Some(format!(
                "Execute this exact shell command using the shell tool. Do not alter it or perform unrelated actions:\n\n{command}"
            )),
            Ok(InputCommand::EmptyShellCommand) => {
                eprintln!("Usage: !<shell command>");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Help)) => {
                println!("Commands: /help, /clear, /undo, /rewind, /exit, /quit. Custom commands: /name args from ~/.loom/commands or .loom/commands.");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Clear)) => {
                println!("/clear is a TUI command; the CLI REPL has no transcript to clear.");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Exit)) => break,
            Ok(InputCommand::Builtin(BuiltinCommand::Undo)) => {
                match core.checkpoint_undo() {
                    Ok(info) => println!(
                        "Undo complete: restored to {} ({}).",
                        info.short_id, info.message
                    ),
                    Err(error) => eprintln!("{error}"),
                }
                None
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Rewind(target))) => {
                let result = match target {
                    Some(target) => core
                        .checkpoint_rewind(&target)
                        .map(|info| format!("Rewind complete: restored to {} ({}).", info.short_id, info.message)),
                    None => match core.checkpoints(10) {
                        Ok(items) if items.is_empty() => {
                            eprintln!("No checkpoints yet.");
                            continue;
                        }
                        Ok(items) => {
                            let lines = items
                                .iter()
                                .enumerate()
                                .map(|(index, info)| {
                                    format!(
                                        "{}. {} — {}",
                                        index + 1,
                                        info.short_id,
                                        info.message
                                    )
                                })
                                .collect::<Vec<_>>();
                            Ok(format!("Checkpoints (newest first):\n{}", lines.join("\n")))
                        }
                        Err(error) => Err(error),
                    },
                };
                match result {
                    Ok(message) => println!("{message}"),
                    Err(error) => eprintln!("{error}"),
                }
                None
            }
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
        let Some(prompt) = prompt else {
            continue;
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
