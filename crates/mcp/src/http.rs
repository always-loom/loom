//! Streamable HTTP transport for remote MCP servers.

use crate::{client::McpClient, manager::McpConnector};
use async_trait::async_trait;
use loom_config::McpServerConfig;
use loom_protocol::{LoomError, Result};
use loom_sandbox::SandboxPolicy;
use rmcp::{
    service::ClientInitializeError,
    transport::{
        auth::{AuthClient, AuthorizationManager},
        streamable_http_client::{
            StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
        },
    },
};
use std::{collections::HashMap, path::Path, path::PathBuf};
use tokio_util::sync::CancellationToken;

/// Connect to remote MCP servers over Streamable HTTP in the Loom process.
pub struct HttpConnector {
    oauth_root: Option<PathBuf>,
}

impl HttpConnector {
    pub fn new(oauth_root: Option<PathBuf>) -> Self {
        Self { oauth_root }
    }
}

impl Default for HttpConnector {
    fn default() -> Self {
        Self::new(None)
    }
}

#[async_trait]
impl McpConnector for HttpConnector {
    fn describe(&self, name: &str, config: &McpServerConfig, _workspace: &Path) -> Result<String> {
        describe(config).map_err(|error| LoomError::Config(format!("[mcp.servers.{name}] {error}")))
    }

    async fn connect(
        &self,
        name: &str,
        config: &McpServerConfig,
        _workspace: &Path,
        _policy: SandboxPolicy,
        cancel: &CancellationToken,
    ) -> Result<McpClient> {
        if cancel.is_cancelled() {
            return Err(LoomError::Cancelled);
        }
        let transport_config = transport_config(config)
            .map_err(|error| LoomError::Config(format!("[mcp.servers.{name}] {error}")))?;
        if let Some(transport) = authorized_transport(
            self.oauth_root.as_deref(),
            name,
            config,
            transport_config.clone(),
        )
        .await
        {
            let result = tokio::select! {
                _ = cancel.cancelled() => Err(LoomError::Cancelled),
                result = McpClient::connect_http(name, transport) => result,
            };
            return redact_connection(name, config, result)
                .map(|client| client.with_authentication("OAuth"));
        }
        if config.oauth_client_id.is_some() {
            return Err(LoomError::Config(format!(
                "MCP OAuth credentials for '{name}' are unavailable. Unlock the OS keyring or run loom mcp login {name}."
            )));
        }
        let transport =
            StreamableHttpClientTransport::<reqwest::Client>::from_config(transport_config);
        let result = tokio::select! {
            _ = cancel.cancelled() => Err(LoomError::Cancelled),
            result = McpClient::connect_http(name, transport) => result,
        };
        let auth = if !uses_oauth(config) {
            "configured HTTP credentials"
        } else if !config.headers.is_empty() {
            "configured HTTP headers"
        } else {
            "anonymous HTTP"
        };
        redact_connection(name, config, result).map(|client| client.with_authentication(auth))
    }
}

fn redact_connection(
    _name: &str,
    config: &McpServerConfig,
    result: Result<McpClient>,
) -> Result<McpClient> {
    result.map_err(|error| match error {
        LoomError::Network(message) => LoomError::Network(config.redact_secrets(&message)),
        other => other,
    })
}

fn uses_oauth(config: &McpServerConfig) -> bool {
    config.url.is_some()
        && config.bearer_token_env.is_none()
        && config.bearer_token().is_none()
        && !config
            .headers
            .keys()
            .any(|header| header.eq_ignore_ascii_case("authorization"))
}

/// Try stored OAuth credentials. Missing credentials, failed discovery, or
/// an issuer mismatch return `None` so the caller can use unauthenticated transport.
async fn authorized_transport(
    oauth_root: Option<&Path>,
    name: &str,
    config: &McpServerConfig,
    transport_config: StreamableHttpClientTransportConfig,
) -> Option<StreamableHttpClientTransport<AuthClient<reqwest::Client>>> {
    let url = config.url.as_deref()?;
    if url.trim().is_empty() {
        return None;
    }
    let root = oauth_root?;
    if !uses_oauth(config) {
        return None;
    }
    let store = crate::oauth::OAuthStore::new(root, name, url)
        .with_registered_client(config.oauth_client_id.as_deref());
    if !store.has_credentials().await {
        return None;
    }

    let mut manager = match AuthorizationManager::new(url).await {
        Ok(manager) => manager,
        Err(_) => return None,
    };
    manager.set_credential_store(store);
    if !manager.initialize_from_store().await.unwrap_or(false) {
        return None;
    }

    let auth_client = AuthClient::new(reqwest::Client::default(), manager);
    Some(StreamableHttpClientTransport::with_client(
        auth_client,
        transport_config,
    ))
}

/// Endpoint summary for approval and `loom doctor`, with secret values omitted.
pub fn describe(config: &McpServerConfig) -> Result<String> {
    let endpoint = config
        .display_url()
        .ok_or_else(|| LoomError::Config("MCP server requires a URL".into()))?;
    if let Some(variable) = config.bearer_token_env.as_deref() {
        if config.bearer_token().is_none() {
            return Err(LoomError::Config(format!(
                "MCP server requires the '{variable}' environment variable for its bearer token"
            )));
        }
    }
    let mut lines = vec!["transport http".to_string(), format!("endpoint {endpoint}")];
    if !config.headers.is_empty() {
        lines.push(format!(
            "header keys: {}",
            config
                .headers
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(variable) = config.bearer_token_env.as_deref() {
        lines.push(format!("bearer token env: {variable}"));
    }
    Ok(lines.join("\n"))
}

fn transport_config(config: &McpServerConfig) -> Result<StreamableHttpClientTransportConfig> {
    let uri = config
        .url
        .as_deref()
        .filter(|url| !url.trim().is_empty())
        .ok_or_else(|| LoomError::Config("MCP server requires a URL".into()))?;
    let mut custom_headers = HashMap::new();
    for (header, raw_value) in &config.headers {
        let header_name = http::HeaderName::from_bytes(header.as_bytes()).map_err(|_| {
            LoomError::Config(format!("MCP server has an invalid header name '{header}'"))
        })?;
        let value = http::HeaderValue::from_str(raw_value).map_err(|_| {
            LoomError::Config(format!(
                "MCP server has an invalid value for header '{header}'"
            ))
        })?;
        custom_headers.insert(header_name, value);
    }
    let mut transport = StreamableHttpClientTransportConfig::with_uri(uri);
    if let Some(token) = config.bearer_token() {
        transport = transport.auth_header(token);
    }
    Ok(transport.custom_headers(custom_headers))
}

/// True when initialization fails because the server requires authentication (401 or 403).
pub(crate) fn is_authentication_required(error: &ClientInitializeError) -> bool {
    error.auth_challenge().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderName;
    use loom_sandbox::SandboxPolicy;
    use std::path::Path;
    use tokio_util::sync::CancellationToken;

    #[test]
    fn builds_a_transport_config_from_url_headers_and_token() {
        let mut config = McpServerConfig::default();
        config.url = Some("https://mcp.example.com/mcp".into());
        config.headers.insert("X-Tenant".into(), "acme".into());
        let config = config.with_bearer_token(Some("secret-token".into()));

        let transport = transport_config(&config).unwrap();
        assert_eq!(&*transport.uri, "https://mcp.example.com/mcp");
        assert_eq!(transport.auth_header.as_deref(), Some("secret-token"));
        let value = transport
            .custom_headers
            .get(&HeaderName::from_static("x-tenant"))
            .unwrap();
        assert_eq!(value.to_str().unwrap(), "acme");
    }

    #[test]
    fn rejects_headers_that_bypass_config_validation() {
        let mut config = McpServerConfig::default();
        config.url = Some("https://mcp.example.com/mcp".into());
        config.headers.insert("bad name".into(), "v".into());
        let error = transport_config(&config).unwrap_err();
        assert!(error.to_string().contains("bad name"), "{error}");
    }

    #[test]
    fn describes_the_endpoint_without_revealing_secrets() {
        let mut config = McpServerConfig::default();
        config.url = Some("https://mcp.example.com/mcp?token=query-secret".into());
        config
            .headers
            .insert("X-Tenant".into(), "header-secret".into());
        config.bearer_token_env = Some("LOOM_TEST_MCP_TOKEN".into());
        let config = config.with_bearer_token(Some("bearer-secret".into()));

        let summary = describe(&config).unwrap();
        assert!(summary.contains("transport http"), "{summary}");
        assert!(summary.contains("?redacted"), "{summary}");
        assert!(summary.contains("X-Tenant"), "{summary}");
        assert!(summary.contains("LOOM_TEST_MCP_TOKEN"), "{summary}");
        for secret in ["query-secret", "header-secret", "bearer-secret"] {
            assert!(!summary.contains(secret), "{summary}");
        }
    }

    #[test]
    fn describe_requires_the_configured_token_variable() {
        let mut config = McpServerConfig::default();
        config.url = Some("https://mcp.example.com/mcp".into());
        config.bearer_token_env = Some("LOOM_TEST_MCP_TOKEN".into());
        let error = describe(&config).unwrap_err();
        assert!(error.to_string().contains("LOOM_TEST_MCP_TOKEN"), "{error}");
    }

    #[test]
    fn recognizes_authentication_challenges() {
        let inner = rmcp::transport::streamable_http_client::StreamableHttpError::<
            reqwest::Error,
        >::AuthRequired(rmcp::transport::streamable_http_client::AuthRequiredError::new(
            "Bearer realm=\"mcp\"".into(),
        ));
        let error = rmcp::service::ClientInitializeError::TransportError {
            error: rmcp::transport::DynamicTransportError::from_parts(
                "streamable-http",
                std::any::TypeId::of::<u8>(),
                Box::new(inner),
            ),
            context: "initialize".into(),
        };
        assert!(is_authentication_required(&error));
        assert!(!is_authentication_required(
            &rmcp::service::ClientInitializeError::ConnectionClosed("closed".into())
        ));
    }

    #[test]
    fn oauth_is_used_only_without_static_credentials() {
        let mut config = McpServerConfig::default();
        config.url = Some("https://mcp.example.com/mcp".into());
        assert!(uses_oauth(&config));

        let mut bearer_env = config.clone();
        bearer_env.bearer_token_env = Some("TOKEN".into());
        assert!(!uses_oauth(&bearer_env));

        let mut bearer = config.clone();
        bearer = bearer.with_bearer_token(Some("token".into()));
        assert!(!uses_oauth(&bearer));

        let mut header = McpServerConfig::default();
        header.url = Some("https://mcp.example.com/mcp".into());
        header
            .headers
            .insert("Authorization".into(), "Bearer x".into());
        assert!(!uses_oauth(&header));
    }

    #[tokio::test]
    async fn a_cancelled_token_stops_before_connecting() {
        let mut config = McpServerConfig::default();
        config.url = Some("https://mcp.example.com/mcp".into());
        let cancel = CancellationToken::new();
        cancel.cancel();
        let error = HttpConnector::new(None)
            .connect(
                "remote",
                &config,
                Path::new("."),
                SandboxPolicy::Full,
                &cancel,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, LoomError::Cancelled));
    }
}
