//! Perintah `loom mcp login/logout` untuk OAuth server remote.

use clap::Subcommand;
use loom_core::CoreBuilder;
use loom_mcp::oauth::{
    begin_login, complete_login, logout, open_browser, prepare_login, CallbackListener, OAuthStore,
};
use loom_protocol::{LoomError, Result};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Subcommand)]
pub enum McpCommand {
    /// Login OAuth untuk server MCP remote.
    Login { server: String },
    /// Hapus kredensial OAuth server MCP.
    Logout { server: String },
}

pub async fn run(builder: &CoreBuilder, command: McpCommand) -> Result<()> {
    match command {
        McpCommand::Login { server } => login(builder, &server).await,
        McpCommand::Logout { server } => {
            let home = builder.data_home().ok_or_else(|| {
                LoomError::Config("data directory not found; set LOOM_HOME or HOME".into())
            })?;
            let removed = logout(&home.join("mcp-oauth"), &server)?;
            if removed {
                println!("Kredensial OAuth '{server}' dihapus.");
            } else {
                println!("Tidak ada kredensial OAuth tersimpan untuk '{server}'.");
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

    println!("Membuka browser untuk otorisasi '{server}'...");
    println!(
        "Jika browser tidak terbuka, buka URL berikut:\n  {}",
        pending.auth_url()
    );
    println!(
        "Menunggu callback di {} (batas 5 menit)...",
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
    println!("Login '{server}' berhasil; kredensial tersimpan.");
    Ok(())
}
