//! Diagnostics for a single document.
use serde_json::Value;

pub(crate) fn published(message: &Value, uri: &str) -> Option<Value> {
    let params = message.get("params")?;
    (message["method"] == "textDocument/publishDiagnostics" && params["uri"] == uri)
        .then(|| params.get("diagnostics").cloned())
        .flatten()
}

use crate::{
    client::{query_sandboxed, Query},
    servers::for_file,
};
use async_trait::async_trait;
use nonius_permission::PermissionRequest;
use nonius_protocol::{NoniusError, Result};
use nonius_sandbox::SandboxLaunch;
use nonius_tools::{
    resolve_workspace_existing_path, Tool, ToolContext, ToolDefinition, ToolOutput,
};
use serde::Deserialize;
use serde_json::json;

const NAME: &str = "lsp_diagnostics";
pub struct LspDiagnosticsTool;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    path: String,
}

#[async_trait]
impl Tool for LspDiagnosticsTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.into(),
            description: "Get language server diagnostics for one workspace file.".into(),
            input_schema: json!({
                "type":"object", "properties":{"path":{"type":"string"}},
                "required":["path"], "additionalProperties":false
            }),
        }
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput> {
        let args: Args =
            serde_json::from_value(arguments).map_err(|_| tool_error("invalid path argument"))?;
        let path = resolve_workspace_existing_path(context, &args.path, NAME).await?;
        let server = for_file(&path).ok_or_else(|| tool_error("unsupported file extension"))?;
        let executable = which::which(&server.program)
            .map_err(|_| tool_error("language server is not available on PATH"))?;
        let program = executable
            .canonicalize()
            .map_err(|_| tool_error("language server path is unavailable"))?;
        let args = server
            .args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let command = format!("{} {}", program.display(), args.join(" "));
        context
            .authorize_permission(PermissionRequest::command(NAME, command.trim()))
            .await?;
        let launch = SandboxLaunch::prepare(
            context.os(),
            context.sandbox_policy(),
            context.workspace_root(),
            &program,
            &args,
        )?;
        let result = tokio::select! {
            _ = context.cancellation().cancelled() => return Err(NoniusError::Cancelled),
            result = query_sandboxed(context.workspace_root(), &path, &server, Query::Diagnostics, launch) => result?,
        };
        let mut text =
            serde_json::to_string(&result).map_err(|_| tool_error("invalid LSP result"))?;
        let limit = context.max_output_bytes();
        let truncated = text.len() > limit;
        if truncated {
            let mut end = limit;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        Ok(ToolOutput { text, truncated })
    }
}

fn tool_error(message: &str) -> NoniusError {
    NoniusError::Tool {
        name: NAME.into(),
        message: message.into(),
    }
}
