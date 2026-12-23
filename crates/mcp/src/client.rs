//! MCP client built on rmcp with safe tool names and bounded results.

use crate::stdio::ChildProcess;
use crate::tool::{assign_routes, render_result, tool_definition, McpToolRoute};
use nonius_protocol::{NoniusError, Result};
use nonius_tools::ToolOutput;
use rmcp::{
    model::{
        CallToolRequestParams, GetPromptRequestParams, GetPromptResult, Prompt,
        ReadResourceRequestParams, ReadResourceResult, Resource, Tool,
    },
    service::{ClientInitializeError, RunningService, ServiceError},
    transport::async_rw::AsyncRwTransport,
    RoleClient, ServiceExt,
};
use serde_json::{Map, Value};
use std::{sync::Mutex, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};

/// Timeout for the child process to exit during shutdown.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// A live MCP connection and its published tools.
pub struct McpClient {
    service: RunningService<RoleClient, ()>,
    server: String,
    authentication: &'static str,
    tools: Vec<Tool>,
    routes: Vec<McpToolRoute>,
    process: Mutex<Option<ChildProcess>>,
}

impl std::fmt::Debug for McpClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpClient")
            .field("server", &self.server)
            .field("tools", &self.tools.len())
            .field("closed", &self.service.is_closed())
            .finish()
    }
}

impl McpClient {
    /// Attach the client to a read/write transport connected to an MCP server.
    pub async fn connect_io<N, R, W>(name: N, read: R, write: W) -> Result<Self>
    where
        N: Into<String>,
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let server = name.into();
        let transport = AsyncRwTransport::new_client(read, write);
        let service =
            ().serve(transport)
                .await
                .map_err(|error| initialization_error(&server, error))?;
        Self::finish(server, service).await
    }

    /// Connect the client to a remote MCP server over Streamable HTTP.
    pub async fn connect_http<C>(
        name: impl Into<String>,
        transport: rmcp::transport::streamable_http_client::StreamableHttpClientTransport<C>,
    ) -> Result<Self>
    where
        C: rmcp::transport::streamable_http_client::StreamableHttpClient,
    {
        let server = name.into();
        let service =
            ().serve(transport)
                .await
                .map_err(|error| initialization_error(&server, error))?;
        Self::finish(server, service).await
    }

    async fn finish(server: String, service: RunningService<RoleClient, ()>) -> Result<Self> {
        let tools = service
            .peer()
            .list_all_tools()
            .await
            .map_err(|error| request_error(&server, "tools/list", error))?;
        let routes = assign_routes(&server, &tools);
        Ok(Self {
            service,
            server,
            authentication: "stdio",
            tools,
            routes,
            process: Mutex::new(None),
        })
    }

    pub(crate) fn with_authentication(mut self, authentication: &'static str) -> Self {
        self.authentication = authentication;
        self
    }

    pub fn authentication(&self) -> &'static str {
        self.authentication
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    /// Tool definitions with mapped names for the model.
    pub fn definitions(&self) -> Vec<nonius_tools::ToolDefinition> {
        self.tools
            .iter()
            .zip(&self.routes)
            .map(|(tool, route)| tool_definition(&self.server, tool, &route.qualified))
            .collect()
    }

    pub fn tool_count(&self) -> usize {
        self.tools.len()
    }

    pub fn contains(&self, qualified: &str) -> bool {
        self.routes.iter().any(|route| route.qualified == qualified)
    }

    /// Look up the original server tool name for a mapped name.
    pub fn original_name(&self, qualified: &str) -> Option<&str> {
        self.routes
            .iter()
            .find(|route| route.qualified == qualified)
            .map(|route| route.original.as_str())
    }

    pub async fn call(
        &self,
        qualified: &str,
        arguments: Value,
        limit: usize,
    ) -> Result<ToolOutput> {
        let route = self
            .routes
            .iter()
            .find(|route| route.qualified == qualified)
            .ok_or_else(|| NoniusError::Tool {
                name: qualified.to_string(),
                message: format!("MCP server '{}' does not provide this tool", self.server),
            })?;
        if self.is_closed() {
            return Err(closed_error(&self.server, qualified));
        }
        let arguments = arguments_object(qualified, arguments)?;
        let params = CallToolRequestParams::new(route.original.clone()).with_arguments(arguments);
        let result = self
            .service
            .peer()
            .call_tool(params)
            .await
            .map_err(|error| NoniusError::Tool {
                name: qualified.to_string(),
                message: format!(
                    "MCP server '{}' failed to run '{}': {error}",
                    self.server, route.original
                ),
            })?;
        let (text, truncated) = render_result(&result, limit);
        if result.is_error == Some(true) {
            return Err(NoniusError::Tool {
                name: qualified.to_string(),
                message: text,
            });
        }
        Ok(ToolOutput { text, truncated })
    }

    pub async fn list_prompts(&self) -> Result<Vec<Prompt>> {
        self.service
            .peer()
            .list_all_prompts()
            .await
            .map_err(|error| request_error(&self.server, "prompts/list", error))
    }

    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: Option<Map<String, Value>>,
    ) -> Result<GetPromptResult> {
        let mut params = GetPromptRequestParams::new(name);
        if let Some(arguments) = arguments {
            params = params.with_arguments(arguments);
        }
        self.service
            .peer()
            .get_prompt(params)
            .await
            .map_err(|error| request_error(&self.server, "prompts/get", error))
    }

    pub async fn list_resources(&self) -> Result<Vec<Resource>> {
        self.service
            .peer()
            .list_all_resources()
            .await
            .map_err(|error| request_error(&self.server, "resources/list", error))
    }

    pub async fn read_resource(&self, uri: &str) -> Result<ReadResourceResult> {
        self.service
            .peer()
            .read_resource(ReadResourceRequestParams::new(uri))
            .await
            .map_err(|error| request_error(&self.server, "resources/read", error))
    }

    /// True when the service has stopped or the server transport is closed.
    pub fn is_closed(&self) -> bool {
        self.service.is_closed() || self.service.is_transport_closed()
    }

    /// Retain process ownership so dropping the client stops the child process group.
    pub(crate) fn set_process(&mut self, process: ChildProcess) {
        *self
            .process
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(process);
    }

    pub async fn shutdown(self) {
        let _ = self.service.cancel().await;
        let process = {
            let mut slot = self
                .process
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            slot.take()
        };
        if let Some(mut process) = process {
            let _ = process.start_kill();
            let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, process.wait_until_exit()).await;
            process.finish_stderr().await;
        }
    }
}

fn arguments_object(qualified: &str, arguments: Value) -> Result<Map<String, Value>> {
    match arguments {
        Value::Null => Ok(Map::new()),
        Value::Object(arguments) => Ok(arguments),
        _ => Err(NoniusError::Tool {
            name: qualified.to_string(),
            message: "MCP tool arguments must be a JSON object".into(),
        }),
    }
}

fn initialization_error(server: &str, error: ClientInitializeError) -> NoniusError {
    if crate::http::is_authentication_required(&error) {
        return NoniusError::Network(format!(
            "MCP server '{server}' requires authentication; run `nonius mcp login {server}`"
        ));
    }
    NoniusError::Network(format!(
        "MCP server '{server}' failed to initialize: {error}"
    ))
}

fn request_error(server: &str, action: &str, error: ServiceError) -> NoniusError {
    NoniusError::Network(format!(
        "MCP server '{server}' failed during {action}: {error}"
    ))
}

fn closed_error(server: &str, qualified: &str) -> NoniusError {
    NoniusError::Tool {
        name: qualified.to_string(),
        message: format!("MCP server '{server}' is no longer running"),
    }
}

#[cfg(test)]
mod tests {
    use super::initialization_error;
    use crate::test_support;
    use nonius_protocol::NoniusError;
    use serde_json::json;

    #[tokio::test]
    async fn lists_tools_with_qualified_names() {
        let (client, _server) = test_support::duplex_client("test").await;
        let definitions = client.definitions();
        assert!(definitions.iter().any(|d| d.name == "mcp__test__echo"));
        assert!(client.contains("mcp__test__boom"));
        assert!(!client.contains("echo"));
    }

    #[tokio::test]
    async fn calls_a_tool_and_maps_errors() {
        let (client, _server) = test_support::duplex_client("test").await;
        let output = client
            .call("mcp__test__echo", json!({"text": "hi"}), 1024)
            .await
            .unwrap();
        assert!(output.text.contains("hi"));
        assert!(!output.truncated);

        let error = client
            .call("mcp__test__boom", json!({}), 1024)
            .await
            .unwrap_err();
        assert!(matches!(error, NoniusError::Tool { .. }), "{error}");

        let error = client
            .call("mcp__test__missing", json!({}), 1024)
            .await
            .unwrap_err();
        assert!(matches!(error, NoniusError::Tool { .. }), "{error}");
    }

    #[tokio::test]
    async fn error_content_respects_the_output_limit() {
        let (client, _server) = test_support::duplex_client("test").await;
        let error = client
            .call("mcp__test__boom", json!({}), 3)
            .await
            .unwrap_err();
        let NoniusError::Tool { message, .. } = error else {
            panic!("expected a tool error");
        };
        assert!(message.len() <= 3, "{message:?}");
    }

    #[tokio::test]
    async fn lists_and_reads_prompts_and_resources() {
        let (client, _server) = test_support::duplex_client("test").await;
        assert_eq!(client.list_prompts().await.unwrap()[0].name, "greet");
        let prompt = client.get_prompt("greet", None).await.unwrap();
        assert!(!prompt.messages.is_empty());

        assert_eq!(
            client.list_resources().await.unwrap()[0].uri,
            "test://resource"
        );
        let resource = client.read_resource("test://resource").await.unwrap();
        assert!(!resource.contents.is_empty());
    }

    #[test]
    fn authentication_errors_point_to_the_login_command() {
        let inner = rmcp::transport::streamable_http_client::StreamableHttpError::<
            reqwest::Error,
        >::AuthRequired(
            rmcp::transport::streamable_http_client::AuthRequiredError::new("Bearer".into()),
        );
        let error = rmcp::service::ClientInitializeError::TransportError {
            error: rmcp::transport::DynamicTransportError::from_parts(
                "streamable-http",
                std::any::TypeId::of::<u8>(),
                Box::new(inner),
            ),
            context: "initialize".into(),
        };
        let message = initialization_error("github", error).to_string();
        assert!(message.contains("nonius mcp login github"), "{message}");
    }
}
