//! OAuth sign-in and sign-out commands for remote MCP servers.

use clap::Subcommand;
use nonius_core::CoreBuilder;
use nonius_mcp::oauth::{
    begin_login, complete_login, logout, open_browser, prepare_login, CallbackListener, OAuthStore,
};
use nonius_protocol::{NoniusError, Result};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Subcommand)]
pub enum McpCommand {
    /// Import servers from a client JSON file into the project config.
    Import { path: std::path::PathBuf },
    /// Add a reviewed browser or media MCP provider to project config.
    Preset { name: String },
    /// Handshake with one MCP server and list its tools.
    Test {
        server: String,
        /// Approve startup for the server named in this command.
        #[arg(long)]
        yes: bool,
    },
    /// Sign in to a remote MCP server with OAuth.
    Login { server: String },
    /// Remove OAuth credentials for an MCP server.
    Logout { server: String },
}

pub async fn run(builder: &CoreBuilder, command: McpCommand) -> Result<()> {
    match command {
        McpCommand::Import { path } => {
            let source = std::fs::read_to_string(&path).map_err(|error| {
                NoniusError::Config(format!(
                    "could not read MCP config '{}': {error}",
                    path.display()
                ))
            })?;
            let count = builder.import_mcp_json(&source)?;
            println!("Imported {count} MCP server(s) into project config. Review env/header values before commit.");
            Ok(())
        }
        McpCommand::Preset { name } => {
            let source = match name.as_str() {
                "browser" => r#"{"mcpServers":{"playwright":{"command":"npx","args":["--yes","github:microsoft/playwright-mcp#a01a6ab31664b05cae989d2037fa3aa373002f46"]}}}"#,
                "media" => r#"{"mcpServers":{"elevenlabs":{"type":"http","url":"https://api.elevenlabs.io/v1/mcp-creative"}}}"#,
                _ => return Err(NoniusError::Config("MCP preset must be `browser` or `media`; desktop requires a locally reviewed MCP binary".into())),
            };
            let count = builder.import_mcp_json(source)?;
            if name == "media" {
                println!("Added official ElevenLabs remote MCP. Run `nonius mcp login elevenlabs`; media generation consumes account credits.");
            } else {
                println!("Added Microsoft Playwright MCP pinned to commit a01a6ab. Node.js 20+ and npm/npx are required; first launch asks approval.");
            }
            println!("Added {count} server. Review nonius.toml before starting it.");
            Ok(())
        }
        McpCommand::Test { server, yes } => test_connection(builder, &server, yes).await,
        McpCommand::Login { server } => login(builder, &server).await,
        McpCommand::Logout { server } => {
            let home = builder.data_home().ok_or_else(|| {
                NoniusError::Config("data directory not found; set NONIUS_HOME or HOME".into())
            })?;
            let root = home.join("mcp-oauth");
            let registered = builder
                .mcp_server(&server)
                .and_then(|config| config.oauth_client_id.as_deref());
            if registered.is_some() {
                OAuthStore::new(&root, &server, "")
                    .with_registered_client(registered)
                    .remove_registered_credentials()
                    .await?;
            }
            let removed = logout(&root, &server)? || registered.is_some();
            if removed {
                println!("Removed OAuth credentials for '{server}'.");
            } else {
                println!("No OAuth credentials are stored for '{server}'.");
            }
            Ok(())
        }
    }
}

async fn test_connection(builder: &CoreBuilder, server: &str, yes: bool) -> Result<()> {
    use std::io::{IsTerminal, Write};
    let summary = builder.describe_mcp_test(server)?;
    println!(
        "{}",
        summary.replace(|ch: char| ch.is_control() && ch != '\n', "�")
    );
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err(NoniusError::Config(
                "Use --yes to approve starting this MCP server.".into(),
            ));
        }
        print!("Start this server once? [y/N] ");
        std::io::stdout()
            .flush()
            .map_err(|error| NoniusError::Internal(error.to_string()))?;
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|error| NoniusError::Internal(error.to_string()))?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Err(NoniusError::Cancelled);
        }
    }
    let cancel = CancellationToken::new();
    let (auth, tools) = tokio::select! {
        result = builder.test_mcp_connection(server, &cancel) => result?,
        _ = tokio::signal::ctrl_c() => {
            cancel.cancel();
            return Err(NoniusError::Cancelled);
        }
    };
    println!("Handshake OK · {auth} · {} tool(s)", tools.len());
    for name in tools {
        println!("  {name}");
    }
    Ok(())
}

async fn login(builder: &CoreBuilder, server: &str) -> Result<()> {
    let config = builder
        .mcp_server(server)
        .ok_or_else(|| NoniusError::Config(format!("MCP server '{server}' is not configured")))?;
    let target = prepare_login(server, config)?;
    let home = builder.data_home().ok_or_else(|| {
        NoniusError::Config("data directory not found; set NONIUS_HOME or HOME".into())
    })?;
    let root = home.join("mcp-oauth");
    let store = OAuthStore::new(root, server, &target.url);

    let listener = match target.callback_port {
        Some(port) => CallbackListener::bind_on(port).await?,
        None => CallbackListener::bind().await?,
    };
    let pending = begin_login(&target, store, listener.redirect_uri().to_string()).await?;

    println!("Opening the browser to authorize '{server}'...");
    println!(
        "If the browser does not open, visit:\n  {}",
        pending.auth_url()
    );
    println!(
        "Waiting for a callback at {} for up to 5 minutes...",
        pending.redirect_uri()
    );
    open_browser(pending.auth_url());

    let cancel = CancellationToken::new();
    let wait_cancel = cancel.clone();
    let callback = tokio::select! {
        result = listener.wait(&wait_cancel) => result?,
        _ = tokio::signal::ctrl_c() => {
            cancel.cancel();
            return Err(NoniusError::Cancelled);
        }
    };

    complete_login(pending, &callback).await?;
    println!("Signed in to '{server}' and saved its credentials.");
    Ok(())
}
