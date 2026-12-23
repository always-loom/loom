//! Streamable HTTP transport for remote MCP servers.

use crate::{client::McpClient, manager::McpConnector};
use async_trait::async_trait;
use nonius_config::McpServerConfig;
use nonius_protocol::{NoniusError, Result};
use nonius_sandbox::SandboxPolicy;
use rmcp::{
    service::ClientInitializeError,
    transport::{
        auth::{AuthClient, AuthorizationManager},
        streamable_http_client::{
            StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
        },
    },
};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;
use url::{Host, Url};

/// Connect to remote MCP servers over Streamable HTTP in the Nonius process.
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
        describe(config)
            .map_err(|error| NoniusError::Config(format!("[mcp.servers.{name}] {error}")))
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
            return Err(NoniusError::Cancelled);
        }
        let transport_config = transport_config(config)
            .map_err(|error| NoniusError::Config(format!("[mcp.servers.{name}] {error}")))?;
        if let Some(transport) = authorized_transport(
            self.oauth_root.as_deref(),
            name,
            config,
            transport_config.clone(),
        )
        .await
        {
            let result = tokio::select! {
                _ = cancel.cancelled() => Err(NoniusError::Cancelled),
                result = McpClient::connect_http(name, transport) => result,
            };
            return redact_connection(name, config, result)
                .map(|client| client.with_authentication("OAuth"));
        }
        if config.oauth_client_id.is_some() {
            return Err(NoniusError::Config(format!(
                "MCP OAuth credentials for '{name}' are unavailable. Unlock the OS keyring or run nonius mcp login {name}."
            )));
        }
        let transport =
            StreamableHttpClientTransport::<reqwest::Client>::from_config(transport_config);
        let result = tokio::select! {
            _ = cancel.cancelled() => Err(NoniusError::Cancelled),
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
        NoniusError::Network(message) => NoniusError::Network(config.redact_secrets(&message)),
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
    if url.trim().is_empty() || validate_endpoint_url(url).is_err() {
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

/// Endpoint summary for approval and `nonius doctor`, with secret values omitted.
pub fn describe(config: &McpServerConfig) -> Result<String> {
    let endpoint = config
        .display_url()
        .ok_or_else(|| NoniusError::Config("MCP server requires a URL".into()))?;
    if let Some(variable) = config.bearer_token_env.as_deref() {
        if config.bearer_token().is_none() {
            return Err(NoniusError::Config(format!(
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
        .ok_or_else(|| NoniusError::Config("MCP server requires a URL".into()))?;
    validate_endpoint_url(uri)?;
    let mut custom_headers = HashMap::new();
    for (header, raw_value) in &config.headers {
        let header_name = http::HeaderName::from_bytes(header.as_bytes()).map_err(|_| {
            NoniusError::Config(format!("MCP server has an invalid header name '{header}'"))
        })?;
        let value = http::HeaderValue::from_str(raw_value).map_err(|_| {
            NoniusError::Config(format!(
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

fn validate_endpoint_url(raw_url: &str) -> Result<()> {
    let parsed = Url::parse(raw_url)
        .map_err(|error| NoniusError::Config(format!("MCP server has an invalid URL: {error}")))?;
    let explicit_localhost = is_explicit_localhost(&parsed);
    match parsed.scheme() {
        "https" => {}
        "http" if explicit_localhost => {}
        "http" => {
            return Err(NoniusError::Config(
                "MCP server URL must use https:// (http:// is allowed only for localhost, 127.0.0.1, or [::1])".into(),
            ));
        }
        scheme => {
            return Err(NoniusError::Config(format!(
                "MCP server URL scheme '{scheme}' is not allowed; use https://"
            )));
        }
    }
    if explicit_localhost {
        return Ok(());
    }
    match parsed.host() {
        Some(Host::Ipv4(ip)) if is_blocked_ipv4(ip) => {
            return Err(NoniusError::Config(format!(
                "MCP server URL targets blocked IP address '{ip}'"
            )));
        }
        Some(Host::Ipv6(ip)) if is_blocked_ip(IpAddr::V6(ip)) => {
            return Err(NoniusError::Config(format!(
                "MCP server URL targets blocked IP address '{ip}'"
            )));
        }
        Some(Host::Domain(domain)) => {
            let port = parsed.port_or_known_default().unwrap_or(443);
            if let Ok(addrs) = (domain, port).to_socket_addrs() {
                for addr in addrs {
                    if is_blocked_ip(addr.ip()) {
                        return Err(NoniusError::Config(format!(
                            "MCP server URL host '{domain}' resolves to blocked IP address '{}'",
                            addr.ip()
                        )));
                    }
                }
            }
        }
        Some(Host::Ipv4(_)) | Some(Host::Ipv6(_)) => {}
        None => {
            return Err(NoniusError::Config("MCP server URL requires a host".into()));
        }
    }
    Ok(())
}

fn is_explicit_localhost(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip == Ipv4Addr::LOCALHOST,
        Some(Host::Ipv6(ip)) => ip == Ipv6Addr::LOCALHOST,
        None => false,
    }
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_ipv4(mapped);
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn is_blocked_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_multicast()
        || v4.is_broadcast()
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
}

/// True when initialization fails because the server requires authentication (401 or 403).
pub(crate) fn is_authentication_required(error: &ClientInitializeError) -> bool {
    error.auth_challenge().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderName;
    use nonius_sandbox::SandboxPolicy;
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
        config.bearer_token_env = Some("NONIUS_TEST_MCP_TOKEN".into());
        let config = config.with_bearer_token(Some("bearer-secret".into()));

        let summary = describe(&config).unwrap();
        assert!(summary.contains("transport http"), "{summary}");
        assert!(summary.contains("?redacted"), "{summary}");
        assert!(summary.contains("X-Tenant"), "{summary}");
        assert!(summary.contains("NONIUS_TEST_MCP_TOKEN"), "{summary}");
        for secret in ["query-secret", "header-secret", "bearer-secret"] {
            assert!(!summary.contains(secret), "{summary}");
        }
    }

    #[test]
    fn describe_requires_the_configured_token_variable() {
        let mut config = McpServerConfig::default();
        config.url = Some("https://mcp.example.com/mcp".into());
        config.bearer_token_env = Some("NONIUS_TEST_MCP_TOKEN".into());
        let error = describe(&config).unwrap_err();
        assert!(
            error.to_string().contains("NONIUS_TEST_MCP_TOKEN"),
            "{error}"
        );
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

    #[test]
    fn rejects_plain_http_non_localhost_and_blocked_ips() {
        for bad in [
            "http://mcp.example.com/mcp",
            "http://169.254.169.254/latest/meta-data",
            "https://169.254.169.254/mcp",
            "https://10.0.0.1/mcp",
            "https://172.16.0.1/mcp",
            "https://192.168.1.1/mcp",
            "https://0.0.0.0/mcp",
            "https://[fd00::1]/mcp",
            "https://[fe80::1]/mcp",
            "https://[::ffff:169.254.169.254]/mcp",
            "https://[::ffff:10.0.0.1]/mcp",
        ] {
            let mut config = McpServerConfig::default();
            config.url = Some(bad.into());
            assert!(
                transport_config(&config).is_err(),
                "expected rejection for {bad}"
            );
        }

        for ok in [
            "http://127.0.0.1:8080/mcp",
            "http://localhost:8080/mcp",
            "http://[::1]:8080/mcp",
            "https://mcp.example.com/mcp",
        ] {
            let mut config = McpServerConfig::default();
            config.url = Some(ok.into());
            assert!(
                transport_config(&config).is_ok(),
                "expected allowed URL {ok}"
            );
        }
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
        assert!(matches!(error, NoniusError::Cancelled));
    }
}
