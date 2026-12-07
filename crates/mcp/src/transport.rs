//! Dispatcher transport: stdio untuk subprocess lokal, HTTP untuk server remote.

use crate::{client::McpClient, http::HttpConnector, manager::McpConnector, stdio::StdioConnector};
use async_trait::async_trait;
use loom_config::McpServerConfig;
use loom_platform::os::Os;
use loom_protocol::{LoomError, Result};
use loom_sandbox::SandboxPolicy;
use std::{path::Path, path::PathBuf};
use tokio_util::sync::CancellationToken;

const UNSUPPORTED: &str = "this operating system is not supported for MCP servers";

/// Memilih transport berdasarkan config: `url` → HTTP, selain itu stdio.
pub struct DefaultConnector {
    stdio: Option<StdioConnector>,
    http: HttpConnector,
}

impl DefaultConnector {
    pub fn new(os: Option<Os>, oauth_root: Option<PathBuf>) -> Self {
        Self {
            stdio: os.map(StdioConnector::new),
            http: HttpConnector::new(oauth_root),
        }
    }
}

#[async_trait]
impl McpConnector for DefaultConnector {
    fn describe(&self, name: &str, config: &McpServerConfig, workspace: &Path) -> Result<String> {
        if config.url.is_some() {
            return self.http.describe(name, config, workspace);
        }
        match &self.stdio {
            Some(stdio) => stdio.describe(name, config, workspace),
            None => Err(LoomError::Config(UNSUPPORTED.into())),
        }
    }

    async fn connect(
        &self,
        name: &str,
        config: &McpServerConfig,
        workspace: &Path,
        policy: SandboxPolicy,
        cancel: &CancellationToken,
    ) -> Result<McpClient> {
        if config.url.is_some() {
            return self
                .http
                .connect(name, config, workspace, policy, cancel)
                .await;
        }
        match &self.stdio {
            Some(stdio) => stdio.connect(name, config, workspace, policy, cancel).await,
            None => Err(LoomError::Config(UNSUPPORTED.into())),
        }
    }
}

/// Ringkasan server untuk `loom doctor` tanpa memilih konektor penuh.
pub fn describe_server(
    config: &McpServerConfig,
    workspace: &Path,
    os: Option<Os>,
) -> Result<String> {
    if config.url.is_some() {
        crate::http::describe(config)
    } else if let Some(os) = os {
        crate::stdio::describe_server(config, workspace, os)
    } else {
        Err(LoomError::Config(UNSUPPORTED.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::McpConnector;
    use loom_config::McpServerConfig;
    use loom_platform::os::Os;
    use std::path::Path;

    #[test]
    fn describes_http_without_an_os() {
        let mut config = McpServerConfig::default();
        config.url = Some("https://mcp.example.com/mcp".into());
        let summary = DefaultConnector::new(None, None)
            .describe("remote", &config, Path::new("."))
            .unwrap();
        assert!(summary.contains("transport http"), "{summary}");
    }

    #[test]
    fn describes_stdio_with_an_os() {
        let mut config = McpServerConfig::default();
        config.command = Some(std::env::current_exe().unwrap().to_str().unwrap().into());
        let summary = DefaultConnector::new(Os::current(), None)
            .describe("local", &config, Path::new("."))
            .unwrap();
        assert!(summary.contains("command"), "{summary}");
    }

    #[test]
    fn reports_an_unsupported_os_for_stdio() {
        let mut config = McpServerConfig::default();
        config.command = Some("sh".into());
        let error = DefaultConnector::new(None, None)
            .describe("local", &config, Path::new("."))
            .unwrap_err();
        assert!(error.to_string().contains("not supported"), "{error}");
    }
}
