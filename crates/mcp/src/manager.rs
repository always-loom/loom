//! Manajemen siklus hidup server MCP.

use crate::client::McpClient;
use async_trait::async_trait;
use loom_config::McpServerConfig;
use loom_protocol::Result;
use loom_sandbox::SandboxPolicy;
use std::path::Path;
use tokio_util::sync::CancellationToken;

/// Konektor yang dapat membuat koneksi MCP untuk satu server.
#[async_trait]
pub trait McpConnector: Send + Sync {
    /// Ringkasan perintah yang akan dijalankan, untuk ditampilkan pada approval.
    fn describe(&self, name: &str, config: &McpServerConfig, workspace: &Path) -> Result<String>;

    /// Jalankan server dan hubungkan klien MCP ke stdin/stdout-nya.
    async fn connect(
        &self,
        name: &str,
        config: &McpServerConfig,
        workspace: &Path,
        policy: SandboxPolicy,
        cancel: &CancellationToken,
    ) -> Result<McpClient>;
}
