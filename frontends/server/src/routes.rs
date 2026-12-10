//! Health and WebSocket upgrade endpoints.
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
use tokio::sync::{RwLock, Semaphore};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct Server {
    core: Arc<RwLock<Core>>,
    token: Arc<str>,
    slots: Arc<Semaphore>,
    stop: CancellationToken,
}

pub fn router(core: Arc<RwLock<Core>>, token: String, stop: CancellationToken) -> Router {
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use loom_config::{env::Environment, paths::ConfigPaths, ConfigLoader};
    use loom_core::CoreBuilder;
    use loom_provider::mock::MockProvider;
    use loom_session::SessionStore;
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

    #[tokio::test]
    async fn ws_e2e_handles_list_models_switch_model_compact_and_add_provider() {
        let dir = std::env::temp_dir().join(format!("loom-server-e2e-{}", std::process::id()));
        let home = dir.join("home");
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let paths = ConfigPaths::from_roots(Some(&home), Some(&workspace));
        std::fs::write(
            paths.global_config.as_deref().unwrap(),
            "version = 1\ndefault_model = \"alpha\"\n[providers.mock]\nbase_url = \"https://mock.example/v1\"\n[models.\"alpha\"]\nprovider = \"mock\"\n[models.\"beta\"]\nprovider = \"mock\"\n",
        )
        .unwrap();
        let config = ConfigLoader::new(paths.clone())
            .load_with_env(&Environment::new())
            .unwrap();
        let core = CoreBuilder::from_config(config, &workspace)
            .with_provider(Arc::new(MockProvider::new()))
            .with_config_paths(paths)
            .with_environment(Environment::new())
            .with_session_store(SessionStore::in_memory().unwrap())
            .build()
            .unwrap();

        let stop = CancellationToken::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = router(
            Arc::new(RwLock::new(core)),
            "test-token-with-at-least-32-characters".into(),
            stop.clone(),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let mut request = format!("ws://{addr}/ws").into_client_request().unwrap();
        request.headers_mut().insert(
            "authorization",
            "Bearer test-token-with-at-least-32-characters"
                .parse()
                .unwrap(),
        );
        let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();

        ws.send(Message::Text(r#"{"type":"list_models"}"#.into()))
            .await
            .unwrap();
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = msg.into_text().unwrap();
        assert!(text.contains("\"models\""), "{text}");
        assert!(text.contains("alpha") && text.contains("beta"), "{text}");

        ws.send(Message::Text(
            r#"{"type":"switch_model","model":"beta"}"#.into(),
        ))
        .await
        .unwrap();
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = msg.into_text().unwrap();
        assert!(
            text.contains("model_switched") && text.contains("beta"),
            "{text}"
        );

        ws.send(Message::Text(r#"{"type":"compact"}"#.into()))
            .await
            .unwrap();
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = msg.into_text().unwrap();
        assert!(text.contains("compacted"), "{text}");

        ws.send(Message::Text(
            r#"{"type":"add_provider","preset":"ollama","model":"llama3.2"}"#.into(),
        ))
        .await
        .unwrap();
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = msg.into_text().unwrap();
        assert!(
            text.contains("provider_added") && text.contains("llama3.2"),
            "{text}"
        );

        let _ = ws.close(None).await;
        stop.cancel();
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
