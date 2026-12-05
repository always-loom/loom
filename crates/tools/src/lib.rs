//! Tool workspace: kontrak, registry, utilitas path aman, dan tool bawaan.

pub mod apply_patch;
pub mod checkpoint_tool;
pub mod edit;
pub mod glob;
pub mod grep;
pub mod lsp_diagnostics;
pub mod read;
pub mod read_media;
pub mod registry;
pub mod shell;
pub mod task;
pub mod todo;
pub mod web_fetch;
pub mod web_search;
pub mod write;

use async_trait::async_trait;
use loom_permission::{PermissionAction, PermissionManager, PermissionOutcome, PermissionRequest};
use loom_platform::os::{Os, PathStyle};
use loom_protocol::{op::Approval, LoomError, Result};
use loom_sandbox::SandboxPolicy;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolOutput {
    pub text: String,
    pub truncated: bool,
}

impl ToolOutput {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            truncated: false,
        }
    }
}

#[derive(Clone)]
pub struct ToolContext {
    workspace_root: PathBuf,
    cancellation: CancellationToken,
    command_timeout: Duration,
    max_output_bytes: usize,
    os: Os,
    sandbox_policy: SandboxPolicy,
    permissions: PermissionManager,
    approval_handler: Option<Arc<dyn ToolApprovalHandler>>,
}

impl ToolContext {
    /// Membuat konteks dengan direktori kerja yang sudah dikanonisasi.
    pub fn new(workspace_root: impl AsRef<Path>, cancellation: CancellationToken) -> Result<Self> {
        let os = Os::current().ok_or_else(|| {
            LoomError::Internal("sistem operasi ini belum didukung oleh loom-tools".into())
        })?;
        Self::with_os(workspace_root, cancellation, os)
    }

    fn with_os(
        workspace_root: impl AsRef<Path>,
        cancellation: CancellationToken,
        os: Os,
    ) -> Result<Self> {
        let workspace_root =
            fs::canonicalize(workspace_root.as_ref()).map_err(|error| LoomError::Tool {
                name: "context".into(),
                message: format!("workspace tidak dapat dibuka: {error}"),
            })?;
        if !workspace_root.is_dir() {
            return Err(LoomError::Tool {
                name: "context".into(),
                message: "workspace harus berupa direktori".into(),
            });
        }
        let permissions =
            PermissionManager::new(SandboxPolicy::WorkspaceWrite, workspace_root.clone(), os);
        Ok(Self {
            workspace_root,
            cancellation,
            command_timeout: Duration::from_secs(120),
            max_output_bytes: 32 * 1024,
            os,
            sandbox_policy: SandboxPolicy::WorkspaceWrite,
            permissions,
            approval_handler: None,
        })
    }

    pub fn with_limits(mut self, max_output_bytes: usize, command_timeout: Duration) -> Self {
        self.max_output_bytes = max_output_bytes;
        self.command_timeout = command_timeout;
        self
    }

    pub fn with_sandbox_policy(mut self, policy: SandboxPolicy) -> Self {
        self.sandbox_policy = policy;
        self.permissions = PermissionManager::new(policy, self.workspace_root.clone(), self.os);
        self
    }

    pub fn with_permission_manager(mut self, permissions: PermissionManager) -> Self {
        self.permissions = permissions;
        self
    }

    pub fn with_approval_handler(mut self, handler: Arc<dyn ToolApprovalHandler>) -> Self {
        self.approval_handler = Some(handler);
        self
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    pub fn max_output_bytes(&self) -> usize {
        self.max_output_bytes
    }

    pub fn command_timeout(&self) -> Duration {
        self.command_timeout
    }

    pub fn os(&self) -> Os {
        self.os
    }

    pub fn sandbox_policy(&self) -> SandboxPolicy {
        self.sandbox_policy
    }

    pub fn permissions(&self) -> &PermissionManager {
        &self.permissions
    }

    pub(crate) async fn authorize_file_write(&self, tool: &str, path: &Path) -> Result<()> {
        let request = PermissionRequest::file(tool, PermissionAction::Write, path);
        self.authorize_permission(request).await
    }

    pub(crate) async fn authorize_permission(&self, request: PermissionRequest) -> Result<()> {
        if self.cancellation.is_cancelled() {
            return Err(LoomError::Cancelled);
        }
        match self.permissions.precheck(&request) {
            PermissionOutcome::Allowed => self.permissions.authorize(&request),
            PermissionOutcome::Denied(reason) => Err(permission_error(&request, reason)),
            PermissionOutcome::RequiresApproval(reason) => {
                let Some(handler) = &self.approval_handler else {
                    return Err(tool_error(
                        &request.tool,
                        format!("approval diperlukan: {reason}"),
                    ));
                };
                let decision = tokio::select! {
                    _ = self.cancellation.cancelled() => return Err(LoomError::Cancelled),
                    decision = handler.request_approval(&request, &reason) => decision?,
                };
                if self.cancellation.is_cancelled() {
                    return Err(LoomError::Cancelled);
                }
                match self.permissions.resolve(&request, decision) {
                    PermissionOutcome::Allowed => self.permissions.authorize(&request),
                    PermissionOutcome::RequiresApproval(reason) => Err(tool_error(
                        &request.tool,
                        format!("approval diperlukan: {reason}"),
                    )),
                    PermissionOutcome::Denied(reason) => Err(permission_error(&request, reason)),
                }
            }
        }
    }
}

#[async_trait]
pub trait ToolApprovalHandler: Send + Sync {
    async fn request_approval(&self, request: &PermissionRequest, reason: &str)
        -> Result<Approval>;
}

fn permission_error(request: &PermissionRequest, reason: String) -> LoomError {
    tool_error(&request.tool, format!("akses ditolak: {reason}"))
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn definition(&self) -> ToolDefinition;

    fn runtime_context(&self) -> Option<String> {
        None
    }

    async fn execute(&self, arguments: Value, context: &ToolContext) -> Result<ToolOutput>;
}

pub(crate) fn parse_arguments<T: DeserializeOwned>(tool: &str, arguments: Value) -> Result<T> {
    serde_json::from_value(arguments).map_err(|error| LoomError::Tool {
        name: tool.into(),
        message: format!("argumen tidak valid: {error}"),
    })
}

pub(crate) fn tool_error(tool: &str, message: impl Into<String>) -> LoomError {
    LoomError::Tool {
        name: tool.into(),
        message: message.into(),
    }
}

pub(crate) fn io_error(tool: &str, action: &str, error: std::io::Error) -> LoomError {
    tool_error(tool, format!("{action}: {error}"))
}

pub(crate) fn ensure_not_cancelled(context: &ToolContext) -> Result<()> {
    if context.cancellation.is_cancelled() {
        Err(LoomError::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) fn bounded_output(text: String, max_bytes: usize) -> ToolOutput {
    if text.len() <= max_bytes {
        return ToolOutput::new(text);
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    ToolOutput {
        text: text[..end].to_owned(),
        truncated: true,
    }
}

pub(crate) fn validate_relative_path(
    raw: &str,
    path_style: PathStyle,
    tool: &str,
) -> Result<PathBuf> {
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(tool_error(
            tool,
            "path harus berupa path relatif yang tidak kosong",
        ));
    }
    if raw.starts_with(['/', '\\'])
        || (raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':')
    {
        return Err(tool_error(
            tool,
            "path absolut di luar workspace tidak diizinkan",
        ));
    }

    let path = Path::new(raw);
    if path.components().any(|component| {
        matches!(
            component,
            Component::Prefix(_) | Component::RootDir | Component::ParentDir
        )
    }) || raw.split(['/', '\\']).any(|component| component == "..")
    {
        return Err(tool_error(
            tool,
            "path tidak boleh keluar dari workspace dengan '..'",
        ));
    }
    if path_style == PathStyle::Windows {
        validate_windows_path(raw, tool)?;
    }
    Ok(path.to_path_buf())
}

fn validate_windows_path(raw: &str, tool: &str) -> Result<()> {
    for component in raw.split(['/', '\\']) {
        if component.is_empty() {
            continue;
        }
        if component.ends_with([' ', '.'])
            || component
                .chars()
                .any(|character| matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        {
            return Err(tool_error(
                tool,
                "path mengandung nama file atau karakter yang tidak valid di Windows",
            ));
        }
        let basename = component
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if matches!(
            basename.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            basename.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
        }) {
            return Err(tool_error(
                tool,
                "path memakai nama perangkat yang dicadangkan Windows",
            ));
        }
    }
    Ok(())
}

pub(crate) async fn resolve_existing_path(
    context: &ToolContext,
    raw: &str,
    tool: &str,
) -> Result<PathBuf> {
    ensure_not_cancelled(context)?;
    let relative = validate_relative_path(raw, context.os.path_style(), tool)?;
    let candidate = context.workspace_root.join(relative);
    let resolved = tokio::select! {
        _ = context.cancellation.cancelled() => return Err(LoomError::Cancelled),
        result = tokio::fs::canonicalize(&candidate) => {
            result.map_err(|error| io_error(tool, "tidak dapat mengakses path", error))?
        }
    };
    if !path_is_within(&context.workspace_root, &resolved, context.os) {
        return Err(tool_error(tool, "path mengarah ke luar workspace"));
    }
    let request = PermissionRequest::file(tool, PermissionAction::Read, &resolved);
    context.permissions.authorize(&request)?;
    Ok(resolved)
}

pub(crate) async fn resolve_write_path(
    context: &ToolContext,
    raw: &str,
    tool: &str,
) -> Result<PathBuf> {
    ensure_not_cancelled(context)?;
    let relative = validate_relative_path(raw, context.os.path_style(), tool)?;
    let candidate = context.workspace_root.join(relative);
    let parent = candidate
        .parent()
        .ok_or_else(|| tool_error(tool, "path harus menunjuk ke sebuah file"))?;
    let canonical_parent = tokio::fs::canonicalize(parent)
        .await
        .map_err(|error| io_error(tool, "direktori tujuan tidak dapat diakses", error))?;
    if !path_is_within(&context.workspace_root, &canonical_parent, context.os) {
        return Err(tool_error(
            tool,
            "direktori tujuan berada di luar workspace",
        ));
    }
    let filename = candidate
        .file_name()
        .ok_or_else(|| tool_error(tool, "path harus memiliki nama file"))?;
    let target = canonical_parent.join(filename);
    match tokio::fs::canonicalize(&target).await {
        Ok(resolved) if path_is_within(&context.workspace_root, &resolved, context.os) => {
            Ok(resolved)
        }
        Ok(_) => Err(tool_error(tool, "path mengarah ke luar workspace")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(target),
        Err(error) => Err(io_error(tool, "tidak dapat memeriksa path tujuan", error)),
    }
}

fn path_is_within(root: &Path, candidate: &Path, os: Os) -> bool {
    let ignore_case = matches!(os, Os::Windows | Os::Macos);
    let mut root_components = root.components();
    let mut candidate_components = candidate.components();
    loop {
        match root_components.next() {
            Some(root_component) => {
                let Some(candidate_component) = candidate_components.next() else {
                    return false;
                };
                let root = root_component.as_os_str().to_string_lossy();
                let candidate = candidate_component.as_os_str().to_string_lossy();
                if if ignore_case {
                    !root.eq_ignore_ascii_case(&candidate)
                } else {
                    root != candidate
                } {
                    return false;
                }
            }
            None => return true,
        }
    }
}

pub(crate) async fn read_text_file(
    context: &ToolContext,
    path: &Path,
    tool: &str,
) -> Result<String> {
    const MAX_TEXT_FILE_BYTES: u64 = 8 * 1024 * 1024;
    ensure_not_cancelled(context)?;
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|error| io_error(tool, "gagal membuka file", error))?;
    let mut reader = file.take(MAX_TEXT_FILE_BYTES + 1);
    let mut bytes = Vec::new();
    tokio::select! {
        _ = context.cancellation.cancelled() => return Err(LoomError::Cancelled),
        result = reader.read_to_end(&mut bytes) => {
            result.map_err(|error| io_error(tool, "gagal membaca file", error))?;
        }
    };
    if bytes.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(tool_error(
            tool,
            "file terlalu besar untuk operasi teks (maksimum 8 MiB)",
        ));
    }
    decode_text(bytes, tool)
}

pub(crate) fn decode_text(mut bytes: Vec<u8>, tool: &str) -> Result<String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        bytes.drain(..3);
    }
    String::from_utf8(bytes).map_err(|_| tool_error(tool, "file bukan UTF-8 yang valid"))
}

pub(crate) async fn write_file_atomically(
    context: &ToolContext,
    path: &Path,
    contents: &[u8],
    tool: &str,
) -> Result<()> {
    ensure_not_cancelled(context)?;
    let parent = path
        .parent()
        .ok_or_else(|| tool_error(tool, "file tidak memiliki direktori induk"))?;
    let mut temporary = None;
    let mut file = None;
    for _ in 0..16 {
        let id = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".loom-{}-{id}.tmp", std::process::id()));
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
            .await
        {
            Ok(created) => {
                temporary = Some(candidate);
                file = Some(created);
                break;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(tool, "gagal membuat file sementara", error)),
        }
    }
    let temporary =
        temporary.ok_or_else(|| tool_error(tool, "gagal membuat nama file sementara yang unik"))?;
    let mut file = file.ok_or_else(|| tool_error(tool, "gagal membuka file sementara"))?;

    let write_result = async {
        tokio::select! {
            _ = context.cancellation.cancelled() => return Err(LoomError::Cancelled),
            result = file.write_all(contents) => {
                result.map_err(|error| io_error(tool, "gagal menulis file sementara", error))?
            }
        }
        tokio::select! {
            _ = context.cancellation.cancelled() => return Err(LoomError::Cancelled),
            result = file.flush() => {
                result.map_err(|error| io_error(tool, "gagal menyelesaikan penulisan", error))?
            }
        }
        tokio::select! {
            _ = context.cancellation.cancelled() => return Err(LoomError::Cancelled),
            result = file.sync_all() => {
                result.map_err(|error| io_error(tool, "gagal menyinkronkan file sementara", error))?
            }
        }
        Ok(())
    }
    .await;
    drop(file);
    if let Err(error) = write_result {
        return cleanup_temporary(&temporary, tool, error).await;
    }

    for attempt in 0..5 {
        let rename = tokio::select! {
            _ = context.cancellation.cancelled() => {
                return cleanup_temporary(&temporary, tool, LoomError::Cancelled).await;
            }
            result = tokio::fs::rename(&temporary, path) => result,
        };
        match rename {
            Ok(()) => return Ok(()),
            Err(error) => {
                let retryable = error.kind() == ErrorKind::PermissionDenied
                    || error.kind() == ErrorKind::WouldBlock;
                if retryable && attempt < 4 {
                    tokio::select! {
                        _ = context.cancellation.cancelled() => {
                            return cleanup_temporary(&temporary, tool, LoomError::Cancelled).await;
                        }
                        _ = tokio::time::sleep(Duration::from_millis(10 * (attempt + 1))) => {}
                    }
                } else {
                    return cleanup_temporary(
                        &temporary,
                        tool,
                        io_error(tool, "gagal mengganti file tujuan", error),
                    )
                    .await;
                }
            }
        }
    }
    cleanup_temporary(
        &temporary,
        tool,
        tool_error(tool, "rename gagal setelah percobaan ulang"),
    )
    .await
}

async fn cleanup_temporary(path: &Path, tool: &str, original: LoomError) -> Result<()> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Err(original),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(original),
        Err(error) => Err(tool_error(
            tool,
            format!("{original}; file sementara gagal dihapus: {error}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_absolute_parent_and_windows_device_paths() {
        for path in [
            "/outside",
            "../outside",
            "folder/../../outside",
            "C:\\outside",
        ] {
            assert!(validate_relative_path(path, PathStyle::Windows, "test").is_err());
        }
        for path in ["CON", "nul.txt", "folder/LPT1.log", "trailing."] {
            assert!(validate_relative_path(path, PathStyle::Windows, "test").is_err());
        }
        assert!(validate_relative_path("src/main.rs", PathStyle::Windows, "test").is_ok());
    }

    #[test]
    fn path_containment_is_component_based_and_case_sensitive_only_on_linux() {
        assert!(path_is_within(
            Path::new("/workspace/project"),
            Path::new("/workspace/project/src/main.rs"),
            Os::Linux
        ));
        assert!(!path_is_within(
            Path::new("/workspace/project"),
            Path::new("/workspace/project-old/file.rs"),
            Os::Linux
        ));
        assert!(!path_is_within(
            Path::new("/workspace/project"),
            Path::new("/workspace/Project/file.rs"),
            Os::Linux
        ));
        assert!(path_is_within(
            Path::new("/workspace/project"),
            Path::new("/WORKSPACE/PROJECT/file.rs"),
            Os::Macos
        ));
    }

    #[test]
    fn bounded_output_stops_at_a_utf8_boundary() {
        let output = bounded_output("aéz".into(), 2);

        assert_eq!(output.text, "a");
        assert!(output.truncated);
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("loom-tools-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub fn context(path: &Path) -> ToolContext {
        ToolContext::new(path, CancellationToken::new())
            .unwrap()
            .with_sandbox_policy(SandboxPolicy::Full)
    }
}
