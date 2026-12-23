//! Local HTTP and WebSocket server.
mod auth_middleware;
mod events;
mod routes;

use nonius_core::CoreBuilder;
use std::{error::Error, net::SocketAddr, sync::Arc};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    if let Some(code) = nonius_core::run_sandbox_worker() {
        std::process::exit(code);
    }
    let token = std::env::var("NONIUS_SERVER_TOKEN")?;
    if token.len() < 32 || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(
            "NONIUS_SERVER_TOKEN requires at least 32 ASCII characters with no whitespace".into(),
        );
    }
    let address: SocketAddr = std::env::var("NONIUS_SERVER_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:9375".into())
        .parse()?;
    let allow_non_loopback =
        std::env::var("NONIUS_SERVER_ALLOW_NON_LOOPBACK").as_deref() == Ok("1");
    if !address.ip().is_loopback() && !allow_non_loopback {
        return Err("NONIUS_SERVER_ADDR must use a loopback address".into());
    }
    let core = Arc::new(RwLock::new(CoreBuilder::discover()?.build()?));
    let listener = tokio::net::TcpListener::bind(address).await?;
    let stop = CancellationToken::new();
    let router = routes::router(core, token, stop.clone());
    eprintln!("nonius-server is listening on {}", listener.local_addr()?);
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            stop.cancel();
        })
        .await?;
    Ok(())
}
