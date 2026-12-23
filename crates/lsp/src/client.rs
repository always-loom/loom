//! Stdio LSP client for document requests.
use crate::{diagnostics, servers::Server, symbols::DOCUMENT_SYMBOL};
use command_group::{AsyncCommandGroup, AsyncGroupChild};
use nonius_protocol::{NoniusError, Result};
use nonius_sandbox::SandboxLaunch;
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout, Command},
    time::timeout,
};
use url::Url;

const MAX_MESSAGE: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
pub enum Query {
    Diagnostics,
    Symbols,
}

pub async fn query(root: &Path, file: &Path, server: &Server, query: Query) -> Result<Value> {
    query_with_launch(root, file, server, query, None).await
}

pub async fn query_sandboxed(
    root: &Path,
    file: &Path,
    server: &Server,
    query: Query,
    launch: SandboxLaunch,
) -> Result<Value> {
    query_with_launch(root, file, server, query, Some(launch)).await
}

async fn query_with_launch(
    root: &Path,
    file: &Path,
    server: &Server,
    query: Query,
    launch: Option<SandboxLaunch>,
) -> Result<Value> {
    timeout(
        Duration::from_secs(45),
        run(root, file, server, query, launch),
    )
    .await
    .map_err(|_| lsp_error("LSP server timed out"))?
}

async fn run(
    root: &Path,
    file: &Path,
    server: &Server,
    query: Query,
    launch: Option<SandboxLaunch>,
) -> Result<Value> {
    let root = tokio::fs::canonicalize(root).await.map_err(io_error)?;
    let path = tokio::fs::canonicalize(root.join(file))
        .await
        .map_err(io_error)?;
    if !path.starts_with(&root)
        || !tokio::fs::metadata(&path)
            .await
            .map_err(io_error)?
            .is_file()
    {
        return Err(lsp_error(
            "the document must be a file inside the workspace",
        ));
    }
    let root_uri =
        Url::from_directory_path(&root).map_err(|_| lsp_error("invalid workspace URI"))?;
    let uri = Url::from_file_path(&path).map_err(|_| lsp_error("invalid document URI"))?;
    let mut bytes = Vec::new();
    tokio::fs::File::open(path)
        .await
        .map_err(io_error)?
        .take((MAX_MESSAGE / 4) as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(io_error)?;
    if bytes.len() > MAX_MESSAGE / 4 {
        return Err(lsp_error("LSP document is too large"));
    }
    let source = String::from_utf8(bytes).map_err(|_| lsp_error("LSP documents must use UTF-8"))?;
    let child = match launch {
        Some(launch) => {
            let runtime = tokio::runtime::Handle::current();
            let program = launch.program().to_owned();
            let args = launch.args().to_vec();
            let root = root.clone();
            tokio::task::spawn_blocking(move || {
                launch.run(move || {
                    let _runtime = runtime.enter();
                    spawn(&root, &program, &args, true)
                })
            })
            .await
            .map_err(|_| lsp_error("LSP sandbox launcher stopped"))??
        }
        None => spawn(&root, &server.program, &server.args, false)?,
    };
    let mut child = child;
    let mut rpc = Rpc {
        input: child
            .0
            .inner()
            .stdin
            .take()
            .ok_or_else(|| lsp_error("LSP server stdin is unavailable"))?,
        output: BufReader::new(
            child
                .0
                .inner()
                .stdout
                .take()
                .ok_or_else(|| lsp_error("LSP server stdout is unavailable"))?,
        ),
    };
    let uri = uri.as_str();
    rpc.send(json!({
        "id": 1, "method":"initialize", "params":{
            "processId":std::process::id(), "rootUri":root_uri.as_str(), "capabilities":{
                "textDocument":{"publishDiagnostics":{},"diagnostic":{},"documentSymbol":{"hierarchicalDocumentSymbolSupport":true}}
            }
        }
    })).await?;
    let init = rpc.response(1).await?;
    rpc.send(json!({"method":"initialized","params":{}}))
        .await?;
    rpc.send(
        json!({"method":"textDocument/didOpen","params":{"textDocument":{
            "uri":uri, "languageId":server.language, "version":1, "text":source
        }}}),
    )
    .await?;
    let doc = json!({"textDocument":{"uri":uri}});
    let result = match query {
        Query::Symbols => {
            rpc.send(json!({"id":2,"method":DOCUMENT_SYMBOL,"params":doc}))
                .await?;
            rpc.response(2).await?
        }
        Query::Diagnostics if init["capabilities"]["diagnosticProvider"].is_object() => {
            rpc.send(json!({"id":2,"method":"textDocument/diagnostic","params":doc}))
                .await?;
            rpc.response(2).await?["items"].clone()
        }
        Query::Diagnostics => loop {
            let incoming = rpc.receive().await?;
            if let Some(diagnostics) = diagnostics::published(&incoming, uri) {
                break diagnostics;
            }
        },
    };
    // Use a short timeout so servers that ignore shutdown are still stopped.
    let _ = timeout(Duration::from_secs(2), async {
        rpc.send(json!({"method":"textDocument/didClose","params":doc}))
            .await?;
        rpc.send(json!({"id":3,"method":"shutdown"})).await?;
        rpc.response(3).await?;
        rpc.send(json!({"method":"exit"})).await?;
        child.0.wait().await.map_err(io_error)?;
        child.1 = false;
        Ok::<(), NoniusError>(())
    })
    .await;
    Ok(result)
}

fn spawn(
    root: &Path,
    program: &std::ffi::OsStr,
    args: &[std::ffi::OsString],
    sandboxed: bool,
) -> Result<ServerProcess> {
    let mut command = Command::new(program);
    if sandboxed {
        let variables = [
            "PATH",
            "PATHEXT",
            "HOME",
            "USERPROFILE",
            "SYSTEMROOT",
            "WINDIR",
            "TEMP",
            "TMP",
            "TMPDIR",
            "XDG_CACHE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "CARGO_HOME",
            "RUSTUP_HOME",
        ];
        command.env_clear().envs(
            variables
                .into_iter()
                .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
        );
    }
    command
        .args(args)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .group_spawn()
        .map(|child| ServerProcess(child, true))
        .map_err(io_error)
}

struct ServerProcess(AsyncGroupChild, bool);

impl Drop for ServerProcess {
    fn drop(&mut self) {
        if self.1 {
            let _ = self.0.start_kill();
        }
    }
}

struct Rpc {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Rpc {
    async fn send(&mut self, mut message: Value) -> Result<()> {
        message["jsonrpc"] = json!("2.0");
        let body = serde_json::to_vec(&message)
            .map_err(|_| lsp_error("failed to encode the LSP message"))?;
        if body.len() > MAX_MESSAGE {
            return Err(lsp_error("LSP message is too large"));
        }
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        self.input
            .write_all(header.as_bytes())
            .await
            .map_err(io_error)?;
        self.input.write_all(&body).await.map_err(io_error)?;
        self.input.flush().await.map_err(io_error)
    }

    async fn response(&mut self, id: u64) -> Result<Value> {
        loop {
            let message = self.receive().await?;
            if message["id"] == id {
                return message
                    .get("result")
                    .cloned()
                    .ok_or_else(|| lsp_error("the server rejected the LSP request"));
            }
        }
    }

    async fn receive(&mut self) -> Result<Value> {
        loop {
            let message = read_frame(&mut self.output).await?;
            if message.get("method").is_some() {
                if let Some(id) = message.get("id") {
                    self.send(
                        json!({"id":id,"error":{"code":-32601,"message":"Method not supported"}}),
                    )
                    .await?;
                    continue;
                }
            }
            return Ok(message);
        }
    }
}

async fn read_frame(reader: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Result<Value> {
    let mut length = None;
    let mut headers = reader.take(8192);
    loop {
        let mut header = String::new();
        if headers.read_line(&mut header).await.map_err(io_error)? == 0 {
            return Err(lsp_error(
                "the LSP server closed the stream or the header is too large",
            ));
        }
        if header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                if length.is_some() {
                    return Err(lsp_error("duplicate Content-Length header"));
                }
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let length = length
        .filter(|length| *length <= MAX_MESSAGE)
        .ok_or_else(|| lsp_error("invalid LSP Content-Length"))?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.map_err(io_error)?;
    serde_json::from_slice(&body).map_err(|_| lsp_error("the LSP payload is not valid JSON"))
}

fn io_error(error: std::io::Error) -> NoniusError {
    lsp_error(&error.to_string())
}

fn lsp_error(message: &str) -> NoniusError {
    NoniusError::Tool {
        name: "lsp".into(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepts_framed_json_and_rejects_oversized_message() {
        let frame = b"Content-Length: 10\r\n\r\n{\"id\": 42}";
        assert_eq!(read_frame(&mut frame.as_slice()).await.unwrap()["id"], 42);
        let invalid = b"Content-Length: 999999999999\r\n\r\n";
        assert!(read_frame(&mut invalid.as_slice()).await.is_err());
    }
}
