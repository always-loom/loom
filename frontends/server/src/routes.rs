//! Health and WebSocket upgrade endpoints.
use crate::{auth_middleware, events};
use axum::{
    extract::{ConnectInfo, Extension, State, WebSocketUpgrade},
    http::{
        header::{HOST, ORIGIN},
        HeaderMap, StatusCode,
    },
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use nonius_core::Core;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
};
use tokio::sync::{RwLock, Semaphore};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct Server {
    core: Arc<RwLock<Core>>,
    token: Arc<str>,
    allowed_origins: Arc<[String]>,
    rate_limiter: Arc<auth_middleware::RateLimiter>,
    slots: Arc<Semaphore>,
    stop: CancellationToken,
}

pub fn router(core: Arc<RwLock<Core>>, token: String, stop: CancellationToken) -> Router {
    let allowed_origins = std::env::var("NONIUS_SERVER_ALLOWED_ORIGINS")
        .ok()
        .map(|raw| parse_allowed_origins(&raw))
        .unwrap_or_default();
    router_with_allowed_origins(core, token, stop, allowed_origins)
}

fn router_with_allowed_origins(
    core: Arc<RwLock<Core>>,
    token: String,
    stop: CancellationToken,
    allowed_origins: Vec<String>,
) -> Router {
    Router::new()
        .route("/health", get(|| async { StatusCode::NO_CONTENT }))
        .route("/ws", get(upgrade))
        .with_state(Server {
            core,
            token: token.into(),
            allowed_origins: allowed_origins.into(),
            rate_limiter: Arc::new(auth_middleware::RateLimiter::default()),
            slots: Arc::new(Semaphore::new(16)),
            stop,
        })
}

fn parse_allowed_origins(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

fn is_loopback_authority(authority: &str) -> bool {
    let host = if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return false;
        };
        if let Some(port) = tail.strip_prefix(':') {
            if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return false;
            }
        } else if !tail.is_empty() {
            return false;
        }
        return ipv6
            .parse::<Ipv6Addr>()
            .is_ok_and(|addr| addr.is_loopback());
    } else if let Some((host, port)) = authority.split_once(':') {
        if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        host
    } else {
        authority
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<Ipv4Addr>()
            .is_ok_and(|addr| addr.is_loopback())
}

fn origin_allowed(headers: &HeaderMap, allowed_origins: &[String]) -> bool {
    let mut origins = headers.get_all(ORIGIN).iter();
    let Some(first) = origins.next() else {
        return true;
    };
    if origins.next().is_some() {
        return false;
    }
    let Ok(origin) = first.to_str() else {
        return false;
    };
    if origin.is_empty() || origin.eq_ignore_ascii_case("null") {
        return false;
    }
    if allowed_origins.iter().any(|allowed| allowed == origin) {
        return true;
    }
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| matches!(b, b'/' | b'?' | b'#' | b'@') || b.is_ascii_whitespace())
    {
        return false;
    }
    if is_loopback_authority(authority) {
        return true;
    }
    if scheme.eq_ignore_ascii_case("https") {
        let mut hosts = headers.get_all(HOST).iter();
        if let (Some(host), None) = (hosts.next().and_then(|v| v.to_str().ok()), hosts.next()) {
            return authority.eq_ignore_ascii_case(host);
        }
    }
    false
}

async fn upgrade(
    State(server): State<Server>,
    client: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let client_ip = client
        .map(|Extension(ConnectInfo(addr))| addr.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    if server.rate_limiter.is_limited(client_ip) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    if !origin_allowed(&headers, &server.allowed_origins) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !auth_middleware::accepts(&headers, &server.token) {
        server.rate_limiter.record_failure(client_ip);
        return StatusCode::UNAUTHORIZED.into_response();
    }
    server.rate_limiter.clear(client_ip);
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
    use axum::http::HeaderValue;
    use futures_util::{SinkExt, StreamExt};
    use nonius_config::{env::Environment, paths::ConfigPaths, ConfigLoader};
    use nonius_core::CoreBuilder;
    use nonius_provider::mock::MockProvider;
    use nonius_session::SessionStore;
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Error as WsError, Message};

    fn test_core(label: &str) -> (Core, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("nonius-server-{label}-{}", std::process::id()));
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
        (core, dir)
    }

    #[test]
    fn origin_check_allows_loopback_absent_and_allowlist_and_rejects_cross_origin() {
        let mut headers = HeaderMap::new();
        assert!(origin_allowed(&headers, &[]));

        for allowed in [
            "http://127.0.0.1:9375",
            "http://localhost:3000",
            "http://[::1]:8080",
            "https://127.0.0.1:9375",
        ] {
            headers.insert(ORIGIN, HeaderValue::from_str(allowed).unwrap());
            assert!(origin_allowed(&headers, &[]), "{allowed}");
        }

        for rejected in [
            "null",
            "https://evil.example",
            "http://127.0.0.1.evil.example",
            "http://127.0.0.1@evil.example",
            "http://localhost/path",
        ] {
            headers.insert(ORIGIN, HeaderValue::from_str(rejected).unwrap());
            assert!(!origin_allowed(&headers, &[]), "{rejected}");
        }

        headers.insert(ORIGIN, HeaderValue::from_static("https://ui.example"));
        assert!(origin_allowed(&headers, &["https://ui.example".into()]));

        headers.insert(HOST, HeaderValue::from_static("ui.example"));
        assert!(origin_allowed(&headers, &[]));
    }

    #[tokio::test]
    async fn ws_rejects_cross_origin_allows_loopback_and_rate_limits_failures() {
        let (core, dir) = test_core("guards");
        let stop = CancellationToken::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let token = "test-token-with-at-least-32-characters";
        let app = router_with_allowed_origins(
            Arc::new(RwLock::new(core)),
            token.into(),
            stop.clone(),
            Vec::new(),
        );
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });

        let mut evil = format!("ws://{addr}/ws").into_client_request().unwrap();
        evil.headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        evil.headers_mut()
            .insert("origin", "https://evil.example".parse().unwrap());
        match tokio_tungstenite::connect_async(evil).await {
            Err(WsError::Http(resp)) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
            other => panic!("expected 403 Forbidden, got {other:?}"),
        }

        let mut loopback = format!("ws://{addr}/ws").into_client_request().unwrap();
        loopback
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        loopback
            .headers_mut()
            .insert("origin", "http://127.0.0.1:9375".parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(loopback).await.unwrap();
        let _ = ws.close(None).await;

        for _ in 0..10 {
            let mut bad = format!("ws://{addr}/ws").into_client_request().unwrap();
            bad.headers_mut()
                .insert("authorization", "Bearer wrong-token".parse().unwrap());
            match tokio_tungstenite::connect_async(bad).await {
                Err(WsError::Http(resp)) => assert_eq!(resp.status(), StatusCode::UNAUTHORIZED),
                other => panic!("expected 401 Unauthorized, got {other:?}"),
            }
        }

        let mut limited = format!("ws://{addr}/ws").into_client_request().unwrap();
        limited
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        match tokio_tungstenite::connect_async(limited).await {
            Err(WsError::Http(resp)) => assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS),
            other => panic!("expected 429 Too Many Requests, got {other:?}"),
        }

        stop.cancel();
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ws_e2e_handles_list_models_switch_model_compact_and_add_provider() {
        let (core, dir) = test_core("e2e");
        let stop = CancellationToken::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = router(
            Arc::new(RwLock::new(core)),
            "test-token-with-at-least-32-characters".into(),
            stop.clone(),
        );
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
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
            text.contains("\"error\"") && text.contains("disabled"),
            "{text}"
        );

        let _ = ws.close(None).await;
        stop.cancel();
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
