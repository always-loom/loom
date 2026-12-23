//! Import MCP JSON configuration from other clients.

use crate::McpServerConfig;
use nonius_protocol::{NoniusError, Result};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalFile {
    #[serde(rename = "mcpServers")]
    servers: BTreeMap<String, ExternalServer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalServer {
    #[serde(rename = "type")]
    transport: Option<String>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    cwd: Option<String>,
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    disabled: bool,
}

/// Parse the common `mcpServers` JSON shape into Nonius server settings.
pub fn parse(source: &str) -> Result<BTreeMap<String, McpServerConfig>> {
    let imported: ExternalFile = serde_json::from_str(source)
        .map_err(|error| NoniusError::Config(format!("invalid MCP JSON configuration: {error}")))?;
    if imported.servers.is_empty() {
        return Err(NoniusError::Config(
            "MCP JSON configuration contains no servers".into(),
        ));
    }

    imported
        .servers
        .into_iter()
        .map(|(name, server)| {
            if let Some(transport) = server.transport.as_deref() {
                if !matches!(transport, "stdio" | "http") {
                    return Err(NoniusError::Config(format!(
                        "MCP server '{name}' uses unsupported transport '{transport}'"
                    )));
                }
            }
            if name.trim().is_empty() {
                return Err(NoniusError::Config(
                    "MCP server names must not be empty".into(),
                ));
            }
            let config = McpServerConfig {
                enabled: !server.disabled,
                command: server.command,
                args: server.args,
                env: server.env,
                cwd: server.cwd,
                url: server.url,
                headers: server.headers,
                bearer_token_env: None,
                oauth_client_id: None,
                oauth_callback_port: None,
                bearer_token: None,
            };
            match (
                server.transport.as_deref(),
                config.command.is_some(),
                config.url.is_some(),
            ) {
                (Some("stdio"), true, false)
                | (Some("http"), false, true)
                | (None, true, false)
                | (None, false, true) => Ok((name, config)),
                _ => Err(NoniusError::Config(format!(
                    "MCP server '{name}' must define exactly one supported transport"
                ))),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stdio_and_http_servers() {
        let servers = parse(
            r#"{"mcpServers":{"local":{"command":"npx","args":["-y","server"],"env":{"TOKEN":"value"}},"remote":{"type":"http","url":"https://example.com/mcp","headers":{"Authorization":"Bearer token"}}}}"#,
        )
        .unwrap();

        assert_eq!(servers["local"].command.as_deref(), Some("npx"));
        assert_eq!(servers["local"].env["TOKEN"], "value");
        assert_eq!(
            servers["remote"].url.as_deref(),
            Some("https://example.com/mcp")
        );
    }

    #[test]
    fn rejects_unknown_fields_and_ambiguous_transport() {
        assert!(parse(r#"{"mcpServers":{"local":{"command":"x","secret":true}}}"#).is_err());
        assert!(
            parse(r#"{"mcpServers":{"local":{"command":"x","url":"https://example.com"}}}"#)
                .is_err()
        );
    }
}
