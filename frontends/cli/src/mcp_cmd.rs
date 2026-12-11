//! OAuth sign-in and sign-out commands for remote MCP servers.

use clap::Subcommand;
use loom_core::CoreBuilder;
use loom_mcp::oauth::{
    begin_login, complete_login, logout, open_browser, prepare_login, CallbackListener, OAuthStore,
};
use loom_protocol::{LoomError, Result};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Subcommand)]
pub enum McpCommand {
    /// Import servers from a client JSON file into the project config.
    Import { path: std::path::PathBuf },
    /// Sign in to a remote MCP server with OAuth.
    Login { server: String },
    /// Remove OAuth credentials for an MCP server.
    Logout { server: String },
}

pub async fn run(builder: &CoreBuilder, command: McpCommand) -> Result<()> {
    match command {
        McpCommand::Import { path } => {
            let source = std::fs::read_to_string(&path).map_err(|error| {
                LoomError::Config(format!(
                    "could not read MCP config '{}': {error}",
                    path.display()
                ))
            })?;
            let count = builder.import_mcp_json(&source)?;
            println!("Imported {count} MCP server(s) into project config. Review env/header values before commit.");
            Ok(())
        }
        McpCommand::Login { server } => login(builder, &server).await,
        McpCommand::Logout { server } => {
            let home = builder.data_home().ok_or_else(|| {
                LoomError::Config("data directory not found; set LOOM_HOME or HOME".into())
            })?;
            let removed = logout(&home.join("mcp-oauth"), &server)?;
            if removed {
                println!("Removed OAuth credentials for '{server}'.");
            } else {
                println!("No OAuth credentials are stored for '{server}'.");
            }
            Ok(())
        }
    }
}

async fn login(builder: &CoreBuilder, server: &str) -> Result<()> {
    let config = builder
        .mcp_server(server)
        .ok_or_else(|| LoomError::Config(format!("MCP server '{server}' is not configured")))?;
    let target = prepare_login(server, config)?;
    let home = builder.data_home().ok_or_else(|| {
        LoomError::Config("data directory not found; set LOOM_HOME or HOME".into())
    })?;
    let root = home.join("mcp-oauth");
    let store = OAuthStore::new(root, server, &target.url);

    let listener = CallbackListener::bind().await?;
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
            return Err(LoomError::Cancelled);
        }
    };

    complete_login(pending, &callback).await?;
    println!("Signed in to '{server}' and saved its credentials.");
    Ok(())
}
