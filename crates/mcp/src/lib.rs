//! MCP client: stdio + HTTP, list_tools, call_tool
pub mod client;
pub mod http;
pub mod manager;
pub mod oauth;
pub mod stdio;
pub mod tool;
pub mod transport;

pub use manager::{
    McpApprovalHandler, McpConnector, McpManager, McpProvider, McpStartReport, ServerStatus,
};
pub use tool::TOOL_PREFIX;
pub use transport::{describe_server, DefaultConnector};

#[cfg(test)]
pub(crate) mod test_support;
