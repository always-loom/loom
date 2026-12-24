//! CLI for agent sessions and Nonius installation diagnostics.

mod auth_cmd;
mod commands_cmd;
mod config_cmd;
mod doctor_cmd;
mod doctor_diag;
mod exec_watch;
mod jobs_cmd;
mod mcp_cmd;
mod model_cmd;
mod plugin_cmd;
mod provider_cmd;
mod resume_cmd;
mod setup_cmd;
mod skill_cmd;
mod tools_cmd;
mod trust_cmd;
mod update_cmd;

use clap::{Parser, Subcommand};
use nonius_core::{BuiltinCommand, CoreBuilder, InputCommand};
use nonius_exec::{
    output::{self, OutputFormat},
    ExecArgs,
};
use nonius_protocol::{NoniusError, Result};
use std::{
    io::{self, Write},
    process::ExitCode,
};

#[derive(Debug, Parser)]
#[command(
    name = "nonius",
    version,
    long_version = concat!(
        env!("CARGO_PKG_VERSION"), " (", env!("NONIUS_COMMIT"), " ", env!("NONIUS_TARGET"), ")"
    ),
    about = "AI agent for local workspaces",
    after_help = "Run nonius without a command to open the interactive TUI."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run one task and then exit.
    Exec(ExecArgs),
    /// Choose a provider, model, and credentials interactively.
    Setup {
        /// Create a project nonius.toml for this Ollama model without prompting.
        #[arg(long)]
        model: Option<String>,
    },
    /// Add, list, test, or remove model providers.
    Provider {
        #[command(subcommand)]
        command: provider_cmd::ProviderCommand,
    },
    /// List, set default, or remove configured models.
    Model {
        #[command(subcommand)]
        command: model_cmd::ModelCommand,
    },
    /// Install the latest stable release.
    Update,
    /// List saved sessions or resume one by ID.
    Resume {
        id: Option<String>,
        /// Search session messages using SQLite FTS5.
        #[arg(long)]
        search: Option<String>,
    },
    /// Show uncommitted git changes in the workspace.
    Diff,
    /// Show total token usage and estimated cost across workspace sessions.
    Usage,
    /// Export a saved session as JSON.
    Export {
        /// Session ID to export.
        id: String,
        /// Write JSON to this file instead of standard output.
        #[arg(long)]
        output: Option<std::path::PathBuf>,
    },
    /// Show credential status without printing values.
    Auth {
        #[command(subcommand)]
        command: Option<auth_cmd::AuthCommand>,
    },
    /// Run ACP over stdin and stdout for IDE integration.
    Acp,
    /// Check Git status, manage branches, commit staged changes, or open a pull request.
    Git {
        #[command(subcommand)]
        command: GitCommand,
    },
    /// Get document diagnostics or symbols from a local LSP server.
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
    Config {
        /// Print the JSON Schema for config.toml / nonius.toml and exit.
        #[arg(long)]
        schema: bool,
    },
    /// Generate shell completion scripts to stdout.
    Completions {
        /// Shell to generate completions for.
        shell: clap_complete::Shell,
    },
    /// Check configuration and runtime capabilities.
    Doctor,
    /// Sign in to or out of a remote MCP server with OAuth.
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
    /// Trust the current workspace for project configuration.
    Trust {
        /// Show trust status and list trusted workspaces.
        #[arg(long)]
        status: bool,
    },
    /// Remove trust for the current workspace.
    Untrust,
    /// Manage durable background jobs (list, enqueue, logs, cancel, resume).
    Jobs {
        #[command(subcommand)]
        command: jobs_cmd::JobsCommand,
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
    if let Some(code) = nonius_core::run_sandbox_worker() {
        std::process::exit(code);
    }
    match run().await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("nonius: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<ExitCode> {
    let command = Cli::parse().command;
    if !matches!(
        command,
        None | Some(Command::Config { schema: true } | Command::Completions { .. })
    ) {
        if let Some(notice) = nonius_core::ensure_default_global_config_with_notice() {
            eprintln!("{notice}");
        }
    }
    match command {
        Some(Command::Exec(args)) => args.execute().await,
        Some(Command::Setup { model }) => {
            let project_root = current_dir()?;
            if let Some(model) = model {
                setup_cmd::project_ollama(&project_root, &model)?;
            } else {
                provider_cmd::interactive_setup(&project_root).await?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Provider { command }) => {
            provider_cmd::run(command).await?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Model { command }) => {
            model_cmd::run(command)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Update) => {
            update_cmd::run().await?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Resume { id, search }) => {
            let core = CoreBuilder::discover()?.build()?;
            match resume_cmd::select(&core, id.as_deref(), search.as_deref()).await? {
                Some(session) => run_session(&core, session).await,
                None => Ok(ExitCode::SUCCESS),
            }
        }
        Some(Command::Diff) => {
            let root = nonius_core::workspace_root_for(&current_dir()?)?;
            let status = nonius_core::git::status(&root).await?;
            let diff = nonius_core::git::diff(&root).await?;
            if diff.trim().is_empty() {
                print!("{status}");
            } else {
                print!("{status}\n{diff}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Usage) => {
            let core = CoreBuilder::discover()?.build()?;
            let cost = core.workspace_cost().await?;
            println!("{}", cost.format_report("Workspace usage"));
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Export { id, output }) => {
            let core = CoreBuilder::discover()?.build()?;
            let json = core.export_session(&id).await?;
            match output {
                Some(path) => {
                    std::fs::write(&path, &json).map_err(|error| {
                        NoniusError::Config(format!("failed to write {}: {error}", path.display()))
                    })?;
                    println!("Exported session to {}.", path.display());
                }
                None => println!("{json}"),
            }
            Ok(ExitCode::SUCCESS)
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
            nonius_core::serve_acp(CoreBuilder::discover()?.build()?).await?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Jobs { command }) => {
            let root = current_dir()?;
            jobs_cmd::run(command, &root)
        }
        Some(Command::Git { command }) => {
            use nonius_core::git;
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
            use nonius_core::lsp::{client, servers};
            let workdir = current_dir()?;
            let path = workdir.join(path);
            let root = nonius_core::workspace_root_for(&workdir)?;
            let detected = servers::for_file(&path);
            let server = match server {
                Some(program) => servers::Server {
                    program,
                    args: server_args,
                    language: language
                        .or_else(|| detected.map(|server| server.language))
                        .ok_or_else(|| {
                            NoniusError::Config("specify --language for this extension".into())
                        })?,
                },
                None => detected.ok_or_else(|| {
                    NoniusError::Config("specify --server and --language for this extension".into())
                })?,
            };
            let query = match query {
                LspQuery::Diagnostics => client::Query::Diagnostics,
                LspQuery::Symbols => client::Query::Symbols,
            };
            let result = tokio::select! {
                result = client::query(&root, &path, &server, query) => result?,
                _ = tokio::signal::ctrl_c() => return Err(NoniusError::Cancelled),
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&result).map_err(|_| NoniusError::Internal(
                    "failed to encode the LSP results".into()
                ))?
            );
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Config { schema }) => {
            if schema {
                let text = serde_json::to_string_pretty(&nonius_core::config_json_schema())
                    .map_err(|error| NoniusError::Internal(format!("schema error: {error}")))?;
                println!("{text}");
            } else {
                let builder = CoreBuilder::discover()?;
                config_cmd::run(&builder);
            }
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Completions { shell }) => {
            use clap::CommandFactory;
            let mut cmd = Cli::command();
            let mut buf = Vec::new();
            clap_complete::generate(shell, &mut cmd, "nonius", &mut buf);
            if let Err(error) = io::stdout().write_all(&buf) {
                if error.kind() != io::ErrorKind::BrokenPipe {
                    return Err(NoniusError::Internal(format!(
                        "failed to write completions: {error}"
                    )));
                }
            }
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
                        return Err(NoniusError::Config(format!(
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
        Some(Command::Trust { status }) => {
            trust_cmd::run_trust(status)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Untrust) => {
            trust_cmd::run_untrust()?;
            Ok(ExitCode::SUCCESS)
        }
        None => {
            nonius_tui::run().await?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn current_dir() -> Result<std::path::PathBuf> {
    std::env::current_dir()
        .map_err(|error| NoniusError::Config(format!("working directory is unavailable: {error}")))
}

async fn run_session(
    core: &nonius_core::Core,
    mut session: nonius_core::CoreSession,
) -> Result<ExitCode> {
    let mut events = session.handle().subscribe();

    println!("Nonius — enter a task; use /exit to quit.");
    loop {
        print!("nonius> ");
        io::stdout()
            .flush()
            .map_err(|error| NoniusError::Internal(format!("failed to write prompt: {error}")))?;
        let mut line = String::new();
        if io::stdin()
            .read_line(&mut line)
            .map_err(|error| NoniusError::Internal(format!("failed to read input: {error}")))?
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
            Ok(InputCommand::Task(task)) => match core.expand_skill_mentions(&task) {
                Ok(task) => Some(task),
                Err(error) => {
                    eprintln!("{error}");
                    continue;
                }
            },
            Ok(InputCommand::Custom { prompt, .. } | InputCommand::Skill { prompt, .. }) => {
                match core.expand_skill_mentions(&prompt) {
                    Ok(prompt) => Some(prompt),
                    Err(error) => {
                        eprintln!("{error}");
                        continue;
                    }
                }
            }
            Ok(InputCommand::Tool { name, arguments }) => {
                match output::run_tool(&session, &mut events, &name, &arguments, OutputFormat::Text)
                    .await
                {
                    Ok(outcome) if outcome.succeeded() => {}
                    Ok(_) => eprintln!("Tool invocation did not complete."),
                    Err(error) => eprintln!("{error}"),
                }
                continue;
            }
            Ok(InputCommand::ShellCommand(command)) => {
                let arguments = serde_json::json!({ "command": command }).to_string();
                match output::run_tool(
                    &session,
                    &mut events,
                    "shell",
                    &arguments,
                    OutputFormat::Text,
                )
                .await
                {
                    Ok(outcome) if outcome.succeeded() => {}
                    Ok(_) => eprintln!("Shell command did not complete."),
                    Err(error) => eprintln!("{error}"),
                }
                continue;
            }
            Ok(InputCommand::EmptyShellCommand) => {
                eprintln!("Usage: !<shell command>");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Help)) => {
                println!("Commands: /help, /clear, /undo, /rewind, /exit, /quit. Custom commands: /name args from ~/.nonius/commands or .nonius/commands. Tools and skills can be invoked by name, for example /read Cargo.toml or /<skill> args.");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Clear)) => {
                println!("/clear is a TUI command; the CLI REPL has no transcript to clear.");
                continue;
            }
            Ok(InputCommand::Builtin(BuiltinCommand::Exit)) => break,
            Ok(InputCommand::Builtin(BuiltinCommand::Undo)) => {
                match core.checkpoints(1) {
                    Ok(items) if items.is_empty() => eprintln!("No checkpoints yet."),
                    Ok(items) => println!(
                        "Undo preview: restore {} ({}). Run /undo confirm to continue.",
                        items[0].short_id, items[0].message
                    ),
                    Err(error) => eprintln!("{error}"),
                }
                None
            }
            Ok(InputCommand::Builtin(BuiltinCommand::UndoConfirm)) => {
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
                    Some(target) => Ok(format!("Rewind preview: restore checkpoint '{target}'. Confirm with /rewind {target} --confirm.")),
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
            Ok(InputCommand::Builtin(BuiltinCommand::RewindConfirm(target))) => {
                match core.checkpoint_rewind(&target) {
                    Ok(info) => println!(
                        "Rewind complete: restored to {} ({}).",
                        info.short_id, info.message
                    ),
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
                .submit(nonius_protocol::op::Op::Shutdown)
                .await?;
            session = core.new_session(None).await?;
            events = session.handle().subscribe();
            eprintln!("Previous history is no longer in use; a new session has started.");
        }
    }

    session
        .handle()
        .submit(nonius_protocol::op::Op::Shutdown)
        .await?;
    Ok(ExitCode::SUCCESS)
}

#[allow(dead_code)]
fn format_exec_json_summary(
    ok: bool,
    timed_out: bool,
    denied: bool,
    input: u64,
    output: u64,
    cache_read: u64,
    modified_files: Vec<String>,
) -> String {
    let report = exec_watch::ExecJsonReport {
        schema_version: 1,
        ok,
        exit_code: exec_watch::exit_code_for_outcome(ok, timed_out, denied),
        events: Vec::new(),
        modified_files,
        tokens: exec_watch::ExecTokenSummary {
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cache_read,
        },
    };
    report.to_json()
}

#[allow(dead_code)]
fn new_watch_guard(debounce_ms: u64, max_iterations: usize) -> exec_watch::WatchGuard {
    exec_watch::WatchGuard::new(
        std::time::Duration::from_millis(debounce_ms),
        max_iterations,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_accepts_exec_json_formats_and_diagnostic_commands() {
        assert!(
            Cli::try_parse_from(["nonius", "exec", "edit file", "--output-format", "json"]).is_ok()
        );
        assert!(Cli::try_parse_from([
            "nonius",
            "exec",
            "edit file",
            "--output-format",
            "stream-json"
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["nonius", "exec", "--stdin"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "exec", "task", "--stdin"]).is_err());
        assert!(Cli::try_parse_from(["nonius", "auth"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "config"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "doctor"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "tools", "list"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "commands", "list"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "commands", "load", "review"]).is_ok());
    }

    #[test]
    fn cli_accepts_named_mcp_connection_test() {
        let cli = Cli::try_parse_from(["nonius", "mcp", "test", "example", "--yes"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Mcp {
            command: mcp_cmd::McpCommand::Test { server, yes: true },
        }) if server == "example"));
    }

    #[test]
    fn cli_accepts_mcp_login_and_logout() {
        assert!(Cli::try_parse_from(["nonius", "mcp", "login", "github"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "mcp", "logout", "github"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "mcp", "import", ".mcp.json"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "mcp", "preset", "browser"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "mcp", "preset", "browser"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "mcp", "login"]).is_err());
    }

    #[test]
    fn parses_provider_add_flags() {
        let cli = Cli::try_parse_from([
            "nonius",
            "provider",
            "add",
            "--provider",
            "custom",
            "--endpoint",
            "https://api.example.com/v1",
            "--id",
            "team-gw",
            "--key-stdin",
            "--model",
            "m",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Provider {
                command: provider_cmd::ProviderCommand::Add(args),
            }) => {
                assert_eq!(args.provider.as_deref(), Some("custom"));
                assert_eq!(args.endpoint.as_deref(), Some("https://api.example.com/v1"));
                assert_eq!(args.id.as_deref(), Some("team-gw"));
                assert_eq!(args.model.as_deref(), Some("m"));
                assert!(args.key_stdin);
                assert!(args.key_env.is_none());
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parses_provider_model_and_config_schema_subcommands() {
        assert!(Cli::try_parse_from(["nonius", "provider", "list"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "provider", "remove", "openai"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "provider", "test", "openai"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "model", "list"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "model", "default", "gpt-4o"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "model", "remove", "gpt-4o"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "config", "--schema"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "completions", "bash"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "completions", "zsh"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "completions", "fish"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "export", "sess-1"]).is_ok());
        assert!(
            Cli::try_parse_from(["nonius", "export", "sess-1", "--output", "out.json"]).is_ok()
        );
        assert!(Cli::try_parse_from(["nonius", "resume", "--search", "login"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "diff"]).is_ok());
        assert!(Cli::try_parse_from(["nonius", "usage"]).is_ok());
    }
}
