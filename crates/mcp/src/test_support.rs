//! Server MCP in-memory untuk pengujian klien tanpa proses eksternal.

use crate::client::McpClient;
use rmcp::{
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock,
        GetPromptRequestParams, GetPromptResponse, GetPromptResult, ListPromptsResult,
        ListResourcesResult, ListToolsResult, PaginatedRequestParams, Prompt, PromptMessage,
        ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
        ResourceContents, Role, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
    transport::async_rw::AsyncRwTransport,
    ErrorData, RoleServer, ServerHandler, ServiceExt,
};
use serde_json::{json, Map, Value};

struct TestServer;

impl ServerHandler for TestServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_prompts()
                .enable_resources()
                .enable_tools()
                .build(),
        )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(vec![
            Tool::new("echo", "Echo the provided text.", schema()),
            Tool::new("boom", "Always fail.", schema()),
        ]))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        match request.name.as_ref() {
            "echo" => {
                let text = request
                    .arguments
                    .and_then(|arguments| arguments.get("text").cloned())
                    .and_then(|value| value.as_str().map(str::to_string))
                    .unwrap_or_default();
                Ok(CallToolResult::success(vec![ContentBlock::text(text)]).into())
            }
            "boom" => Ok(CallToolResult::error(vec![ContentBlock::text("boom failed")]).into()),
            other => Err(ErrorData::invalid_params(
                format!("unknown tool {other}"),
                None,
            )),
        }
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        Ok(ListPromptsResult::with_all_items(vec![Prompt::new(
            "greet",
            Some("Sapa pengguna"),
            None,
        )]))
    }

    async fn get_prompt(
        &self,
        _request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        Ok(GetPromptResult::new(vec![PromptMessage::new_text(Role::User, "halo")]).into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult::with_all_items(vec![Resource::new(
            "test://resource",
            "resource",
        )]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        Ok(ReadResourceResult::new(vec![ResourceContents::text("isi", request.uri)]).into())
    }
}

fn schema() -> Map<String, Value> {
    let Value::Object(schema) = json!({
        "type": "object",
        "properties": {"text": {"type": "string"}}
    }) else {
        unreachable!("literal object");
    };
    schema
}

/// Hubungkan klien ke server in-memory; handle server harus tetap hidup selama tes.
pub(crate) async fn duplex_client(name: &str) -> (McpClient, tokio::task::JoinHandle<()>) {
    let (client_side, server_side) = tokio::io::duplex(16 * 1024);
    let (client_read, client_write) = tokio::io::split(client_side);
    let (server_read, server_write) = tokio::io::split(server_side);
    let server = tokio::spawn(async move {
        let transport = AsyncRwTransport::new_server(server_read, server_write);
        match TestServer.serve(transport).await {
            Ok(running) => {
                let _ = running.waiting().await;
            }
            Err(error) => panic!("test server failed to start: {error}"),
        }
    });
    let client = McpClient::connect_io(name, client_read, client_write)
        .await
        .expect("client should connect to the in-memory server");
    (client, server)
}

/// Klien yang servernya berhenti setelah handshake, untuk menguji penarikan tool.
pub(crate) async fn closing_client(name: &str) -> McpClient {
    let (client_side, server_side) = tokio::io::duplex(16 * 1024);
    let (client_read, client_write) = tokio::io::split(client_side);
    let (server_read, server_write) = tokio::io::split(server_side);
    let (stop, stopped) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let transport = AsyncRwTransport::new_server(server_read, server_write);
        match TestServer.serve(transport).await {
            Ok(running) => {
                let _ = stopped.await;
                let _ = running.cancel().await;
            }
            Err(error) => panic!("test server failed to start: {error}"),
        }
    });
    let client = McpClient::connect_io(name, client_read, client_write)
        .await
        .expect("client should connect to the in-memory server");
    let _ = stop.send(());
    client
}
