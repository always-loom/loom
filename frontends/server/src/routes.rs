//! Endpoint kesehatan dan upgrade WebSocket.
use crate::{auth_middleware, events};
use axum::{
    extract::{State, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use loom_core::Core;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct Server {
    core: Arc<Core>,
    token: Arc<str>,
    slots: Arc<Semaphore>,
    stop: CancellationToken,
}

pub fn router(core: Arc<Core>, token: String, stop: CancellationToken) -> Router {
    Router::new()
        .route("/health", get(|| async { StatusCode::NO_CONTENT }))
        .route("/ws", get(upgrade))
        .with_state(Server {
            core,
            token: token.into(),
            slots: Arc::new(Semaphore::new(16)),
            stop,
        })
}

async fn upgrade(
    State(server): State<Server>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !auth_middleware::accepts(&headers, &server.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(slot) = server.slots.try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_frame_size(65536)
        .max_message_size(65536)
        .on_upgrade(move |socket| async move {
            let _slot = slot;
            events::bridge(socket, server.core, server.stop).await;
        })
}
