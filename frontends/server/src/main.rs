//! Server HTTP/WebSocket lokal.
mod auth_middleware;
mod events;
mod routes;

use loom_core::CoreBuilder;
use std::{error::Error, net::SocketAddr, sync::Arc};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = std::env::var("LOOM_SERVER_TOKEN")?;
    if token.len() < 32 || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(
            "LOOM_SERVER_TOKEN memerlukan sedikitnya 32 karakter ASCII tanpa whitespace".into(),
        );
    }
    let address: SocketAddr = std::env::var("LOOM_SERVER_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:9375".into())
        .parse()?;
    if !address.ip().is_loopback() {
        return Err("LOOM_SERVER_ADDR harus memakai alamat loopback".into());
    }
    let core = Arc::new(CoreBuilder::discover()?.build()?);
    let listener = tokio::net::TcpListener::bind(address).await?;
    let stop = CancellationToken::new();
    let router = routes::router(core, token, stop.clone());
    eprintln!("loom-server mendengarkan pada {}", listener.local_addr()?);
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            stop.cancel();
        })
        .await?;
    Ok(())
}
