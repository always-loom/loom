//! Workspace tools: contracts, registry, safe path utilities, and built-in tools.

pub mod analyze_data_stats;
pub mod apply_patch;
pub mod ask_question;
pub mod checkpoint_tool;
pub mod cron;
pub mod edit;
pub mod glob;
pub mod grep;
pub mod hermes_compat;
pub mod parse_markdown;
pub mod process;
pub mod read;
pub mod read_config;
pub mod read_media;
pub mod registry;
pub mod shell;
pub mod skill;
pub mod tail_log;
pub mod task;
pub mod terminal_session;
pub mod todo;
#[cfg(feature = "web-tools")]
pub mod web_fetch;
#[cfg(feature = "web-tools")]
pub mod web_search;
pub mod write;

pub use process::run_process;
pub use skill::SkillTool;

use async_trait::async_trait;
use nonius_permission::{
    PermissionAction, PermissionManager, PermissionOutcome, PermissionRequest,
};
use nonius_platform::os::{Os, PathStyle};
use nonius_protocol::{op::Approval, NoniusError, Result};
use nonius_sandbox::SandboxPolicy;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    fs,
    io::{self, ErrorKind},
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
    workspace_dir: Arc<cap_std::fs::Dir>,
    cancellation: CancellationToken,
    command_timeout: Duration,
    max_output_bytes: usize,
    os: Os,
    sandbox_policy: SandboxPolicy,
    permissions: PermissionManager,
    approval_handler: Option<Arc<dyn ToolApprovalHandler>>,
    task_approval_handler: Option<Arc<dyn ToolApprovalHandler>>,
    question_handler: Option<Arc<dyn QuestionHandler>>,
    todos: todo::TodoList,
    external_file_trust: Option<nonius_permission::path_trust::PathTrust>,
}

impl ToolContext {
    /// Create a context with a canonicalized working directory.
    pub fn new(workspace_root: impl AsRef<Path>, cancellation: CancellationToken) -> Result<Self> {
        let os = Os::current().ok_or_else(|| {
            NoniusError::Internal("this operating system is not supported by nonius-tools".into())
        })?;
        Self::with_os(workspace_root, cancellation, os)
    }

    fn with_os(
        workspace_root: impl AsRef<Path>,
        cancellation: CancellationToken,
        os: Os,
    ) -> Result<Self> {
        let workspace_root =
            fs::canonicalize(workspace_root.as_ref()).map_err(|error| NoniusError::Tool {
                name: "context".into(),
                message: format!("workspace could not be opened: {error}"),
            })?;
        if !workspace_root.is_dir() {
            return Err(NoniusError::Tool {
                name: "context".into(),
                message: "workspace must be a directory".into(),
            });
        }
        let workspace_dir =
            cap_std::fs::Dir::open_ambient_dir(&workspace_root, cap_std::ambient_authority())
                .map_err(|error| NoniusError::Tool {
                    name: "context".into(),
                    message: format!("workspace could not be anchored: {error}"),
                })?;
        let permissions =
            PermissionManager::new(SandboxPolicy::WorkspaceWrite, workspace_root.clone(), os);
        Ok(Self {
            workspace_root,
            workspace_dir: Arc::new(workspace_dir),
            cancellation,
            command_timeout: Duration::from_secs(120),
            max_output_bytes: 32 * 1024,
            os,
            sandbox_policy: SandboxPolicy::WorkspaceWrite,
            permissions,
            approval_handler: None,
            task_approval_handler: None,
            question_handler: None,
            todos: todo::TodoList::default(),
            external_file_trust: None,
        })
    }

    pub fn with_limits(mut self, max_output_bytes: usize, command_timeout: Duration) -> Self {
        self.max_output_bytes = max_output_bytes;
        self.command_timeout = command_timeout;
        self
    }

    pub fn with_external_file_trust(
        mut self,
        trust: Option<nonius_permission::path_trust::PathTrust>,
    ) -> Self {
        self.external_file_trust = trust;
        self
    }

    async fn authorize_external_file(&self, tool: &str, path: &Path) -> Result<bool> {
        if !self
            .external_file_trust
            .as_ref()
            .is_some_and(|trust| trust.contains(path))
        {
            let handler = self.approval_handler.as_ref().ok_or_else(|| {
                tool_error(
                    tool,
                    "path resolves outside the workspace and requires approval",
                )
            })?;
            let request = PermissionRequest::file(
                nonius_protocol::op::EXTERNAL_FILE_APPROVAL,
                PermissionAction::Read,
                path,
            );
            if path.to_str().is_none() {
                return Err(tool_error(tool, "external file path must be valid UTF-8"));
            }
            let reason = if tool == "attachment" {
                "This attachment may be sent to the model. Deny skips this file.".to_owned()
            } else {
                format!("Requested by {tool}. This may send file contents to the model.")
            };
            let decision = handler.request_approval(&request, &reason, None).await?;
            ensure_not_cancelled(self)?;
            if matches!(decision, Approval::Deny | Approval::AllowHunks(_)) {
                return Ok(false);
            }
            if tokio::fs::canonicalize(path).await.ok().as_deref() != Some(path) || !path.is_file()
            {
                return Err(tool_error(tool, "external file changed during approval"));
            }
            if decision == Approval::TrustPath {
                let trust = self
                    .external_file_trust
                    .as_ref()
                    .ok_or_else(|| tool_error(tool, "persistent file trust is unavailable"))?;
                trust
                    .grant(path)
                    .map_err(|error| io_error(tool, "could not save file trust", error))?;
            }
        }
        Ok(true)
    }

    /// Use a detached cancellation token for work that outlives the current turn.
    pub fn with_cancellation(mut self, cancellation: CancellationToken) -> Self {
        self.cancellation = cancellation;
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

    /// Dedicated handler for the `task` tool so subagents use the parent turn's approval handler.
    pub fn with_task_approval_handler(
        mut self,
        handler: Option<Arc<dyn ToolApprovalHandler>>,
    ) -> Self {
        self.task_approval_handler = handler;
        self
    }

    pub fn with_todos(mut self, todos: todo::TodoList) -> Self {
        self.todos = todos;
        self
    }

    pub fn with_question_handler(mut self, handler: Arc<dyn QuestionHandler>) -> Self {
        self.question_handler = Some(handler);
        self
    }

    pub async fn ask_question(
        &self,
        question: &str,
        options: Vec<String>,
        allow_custom: bool,
    ) -> Result<Option<String>> {
        let handler = self
            .question_handler
            .as_ref()
            .ok_or_else(|| NoniusError::Tool {
                name: "ask_question".into(),
                message: "interactive questions are not available in this context".into(),
            })?;
        handler.ask(question, options, allow_custom).await
    }

    pub fn task_approval_handler(&self) -> Option<&Arc<dyn ToolApprovalHandler>> {
        self.task_approval_handler.as_ref()
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub async fn try_open_resolved_file(
        &self,
        path: &Path,
        tool: &str,
    ) -> Result<Option<fs::File>> {
        let workspace_root = self.workspace_root.clone();
        let workspace_dir = Arc::clone(&self.workspace_dir);
        let path = path.to_path_buf();
        let file = tokio::task::spawn_blocking(move || {
            if path.starts_with(&workspace_root) {
                let relative = path
                    .strip_prefix(&workspace_root)
                    .map_err(|error| io::Error::new(ErrorKind::InvalidInput, error))?;
                workspace_dir.open(relative)
            } else {
                let parent = path.parent().ok_or_else(|| {
                    io::Error::new(ErrorKind::InvalidInput, "external file has no parent")
                })?;
                let name = path.file_name().ok_or_else(|| {
                    io::Error::new(ErrorKind::InvalidInput, "external file has no name")
                })?;
                cap_std::fs::Dir::open_ambient_dir(parent, cap_std::ambient_authority())?.open(name)
            }
        })
        .await
        .map_err(|error| tool_error(tool, format!("file open task failed: {error}")))?;
        let file = match file {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(io_error(
                    tool,
                    "failed to open file within approved directory",
                    error,
                ));
            }
        };
        let metadata = file
            .metadata()
            .map_err(|error| io_error(tool, "failed to inspect opened file", error))?;
        if !metadata.is_file() {
            return Err(tool_error(tool, "path is not a regular file"));
        }
        Ok(Some(file.into_std()))
    }

    pub async fn open_resolved_file(&self, path: &Path, tool: &str) -> Result<fs::File> {
        self.try_open_resolved_file(path, tool)
            .await?
            .ok_or_else(|| tool_error(tool, "file no longer exists"))
    }

    async fn open_write_parent(
        &self,
        path: &Path,
        tool: &str,
    ) -> Result<(cap_std::fs::Dir, PathBuf)> {
        let workspace_root = self.workspace_root.clone();
        let workspace_dir = Arc::clone(&self.workspace_dir);
        let relative = path
            .strip_prefix(&workspace_root)
            .map_err(|_| tool_error(tool, "write path is outside the workspace"))?
            .to_path_buf();
        tokio::task::spawn_blocking(move || {
            let parent = relative.parent().unwrap_or_else(|| Path::new("."));
            let dir = if parent.as_os_str().is_empty() || parent == Path::new(".") {
                workspace_dir.try_clone()?
            } else {
                workspace_dir.open_dir(parent)?
            };
            let name = relative
                .file_name()
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "file has no name"))?
                .into();
            Ok((dir, name))
        })
        .await
        .map_err(|error| tool_error(tool, format!("directory open task failed: {error}")))?
        .map_err(|error| io_error(tool, "failed to open directory within workspace", error))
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

    pub fn network_policy(&self) -> &nonius_sandbox::NetworkPolicy {
        self.permissions.network_policy()
    }

    pub(crate) async fn authorize_file_write_preview(
        &self,
        tool: &str,
        path: &Path,
        display_path: &str,
        before: Option<&str>,
        before_raw: Option<&[u8]>,
        after: Option<&str>,
    ) -> Result<Option<String>> {
        let diff = before.and_then(|before| {
            nonius_permission::diff::TextDiff::new(before, after.unwrap_or_default()).ok()
        });
        let preview = diff
            .as_ref()
            .map(|diff| diff.preview(Path::new(display_path)))
            .filter(|diff| !diff.is_empty());
        let supports_hunks = after.is_some()
            && diff
                .as_ref()
                .is_some_and(nonius_permission::diff::TextDiff::is_selectable);
        let request = PermissionRequest::file(tool, PermissionAction::Write, path);
        let selected = self
            .authorize_permission_preview(request, preview, supports_hunks)
            .await?;
        let Some(selected) = selected else {
            return Ok(None);
        };
        let contents = diff
            .ok_or_else(|| tool_error(tool, "no diff preview is available"))?
            .apply_hunks(&selected)?;
        let expected_raw = before_raw.unwrap_or_else(|| before.unwrap_or_default().as_bytes());
        verify_preview_source_bytes(self, tool, path, expected_raw).await?;
        Ok(Some(contents))
    }

    pub async fn authorize_permission(&self, request: PermissionRequest) -> Result<()> {
        self.authorize_permission_preview(request, None, false)
            .await
            .map(|_| ())
    }

    async fn authorize_permission_preview(
        &self,
        request: PermissionRequest,
        diff: Option<String>,
        supports_hunks: bool,
    ) -> Result<Option<Vec<usize>>> {
        if self.cancellation.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        match self.permissions.precheck(&request) {
            PermissionOutcome::Allowed => self.permissions.authorize(&request).map(|_| None),
            PermissionOutcome::Denied(reason) => Err(permission_error(&request, reason)),
            PermissionOutcome::RequiresApproval(reason) => {
                let Some(handler) = &self.approval_handler else {
                    return Err(tool_error(
                        &request.tool,
                        format!("approval required: {reason}"),
                    ));
                };
                let decision = tokio::select! {
                    _ = self.cancellation.cancelled() => return Err(NoniusError::Cancelled),
                    decision = handler.request_approval(&request, &reason, diff.as_deref()) => decision?,
                };
                if self.cancellation.is_cancelled() {
                    return Err(NoniusError::Cancelled);
                }
                if let Approval::AllowHunks(hunks) = decision {
                    if !supports_hunks || diff.is_none() {
                        return Err(permission_error(&request, "no selectable diff".into()));
                    }
                    self.permissions.authorize_selected_hunks(&request)?;
                    return Ok(Some(hunks));
                }
                match self.permissions.resolve(&request, decision) {
                    PermissionOutcome::Allowed => {
                        self.permissions.authorize(&request).map(|_| None)
                    }
                    PermissionOutcome::RequiresApproval(reason) => Err(tool_error(
                        &request.tool,
                        format!("approval required: {reason}"),
                    )),
                    PermissionOutcome::Denied(reason) => Err(permission_error(&request, reason)),
                }
            }
        }
    }
}

#[async_trait]
pub trait ToolApprovalHandler: Send + Sync {
    async fn request_approval(
        &self,
        request: &PermissionRequest,
        reason: &str,
        diff: Option<&str>,
    ) -> Result<Approval>;
}

#[async_trait]
pub trait QuestionHandler: Send + Sync {
    async fn ask(
        &self,
        question: &str,
        options: Vec<String>,
        allow_custom: bool,
    ) -> Result<Option<String>>;
}

pub(crate) async fn hash_resolved_file(
    context: &ToolContext,
    path: &Path,
    tool: &str,
) -> Result<([u8; 32], u64)> {
    use sha2::{Digest, Sha256};
    ensure_not_cancelled(context)?;
    let file = context.open_resolved_file(path, tool).await?;
    let mut file = tokio::fs::File::from_std(file);
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        tokio::select! {
            _ = context.cancellation.cancelled() => return Err(NoniusError::Cancelled),
            read = file.read(&mut buf) => {
                let n = read.map_err(|error| io_error(tool, "failed to read file", error))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                total += n as u64;
            }
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    Ok((digest, total))
}

pub(crate) async fn verify_file_digest(
    context: &ToolContext,
    path: &Path,
    tool: &str,
    expected: ([u8; 32], u64),
) -> Result<()> {
    let changed = || tool_error(tool, "file changed during diff approval");
    let current = hash_resolved_file(context, path, tool)
        .await
        .map_err(|_| changed())?;
    if current != expected {
        return Err(changed());
    }
    Ok(())
}

pub(crate) async fn verify_preview_source_bytes(
    context: &ToolContext,
    tool: &str,
    path: &Path,
    expected_raw: &[u8],
) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let changed = || tool_error(tool, "file changed during diff approval");
    let file = context
        .open_resolved_file(path, tool)
        .await
        .map_err(|_| changed())?;
    let file = tokio::fs::File::from_std(file);
    let mut contents = Vec::with_capacity(expected_raw.len());
    file.take(expected_raw.len() as u64 + 1)
        .read_to_end(&mut contents)
        .await
        .map_err(|_| changed())?;
    if contents != expected_raw {
        return Err(changed());
    }
    Ok(())
}

fn permission_error(request: &PermissionRequest, reason: String) -> NoniusError {
    tool_error(&request.tool, format!("access denied: {reason}"))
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
    serde_json::from_value(arguments).map_err(|error| NoniusError::Tool {
        name: tool.into(),
        message: format!("invalid arguments: {error}"),
    })
}

pub(crate) fn tool_error(tool: &str, message: impl Into<String>) -> NoniusError {
    NoniusError::Tool {
        name: tool.into(),
        message: message.into(),
    }
}

pub(crate) fn io_error(tool: &str, action: &str, error: std::io::Error) -> NoniusError {
    tool_error(tool, format!("{action}: {error}"))
}

pub(crate) fn ensure_not_cancelled(context: &ToolContext) -> Result<()> {
    if context.cancellation.is_cancelled() {
        Err(NoniusError::Cancelled)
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
        return Err(tool_error(tool, "path must be a non-empty relative path"));
    }
    if raw.starts_with(['/', '\\'])
        || (raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':')
    {
        return Err(tool_error(
            tool,
            "absolute paths outside the workspace are not allowed",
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
            "path must not escape the workspace using '..'",
        ));
    }
    if path_style == PathStyle::Windows {
        validate_windows_path(raw, tool)?;
    }
    Ok(path.to_path_buf())
}

fn validate_windows_path(raw: &str, tool: &str) -> Result<()> {
    for component in raw.split(['/', '\\']) {
        if component.is_empty() || component == "." {
            continue;
        }
        if component.ends_with([' ', '.'])
            || component
                .chars()
                .any(|character| matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        {
            return Err(tool_error(
                tool,
                "path contains a reserved file name or characters that are invalid on Windows",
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
            return Err(tool_error(tool, "path uses a reserved Windows device name"));
        }
    }
    Ok(())
}

/// Resolve a read path, requesting approval for individual files outside the workspace.
pub async fn resolve_existing_path(
    context: &ToolContext,
    raw: &str,
    tool: &str,
) -> Result<PathBuf> {
    let (path, allowed) = resolve_read_path(context, raw, tool, true).await?;
    if allowed {
        Ok(path)
    } else {
        Err(tool_error(tool, "external file access denied"))
    }
}

/// Return the canonical file and whether the user allowed the attachment to be read.
pub async fn resolve_attachment_path(context: &ToolContext, raw: &str) -> Result<(PathBuf, bool)> {
    resolve_read_path(context, raw, "attachment", true).await
}

/// Resolve an existing workspace path for tools that may modify it afterward.
pub async fn resolve_workspace_existing_path(
    context: &ToolContext,
    raw: &str,
    tool: &str,
) -> Result<PathBuf> {
    resolve_read_path(context, raw, tool, false)
        .await
        .map(|(path, _)| path)
}

async fn resolve_read_path(
    context: &ToolContext,
    raw: &str,
    tool: &str,
    allow_external: bool,
) -> Result<(PathBuf, bool)> {
    ensure_not_cancelled(context)?;
    let supplied = Path::new(raw);
    let candidate = if supplied.is_absolute() {
        supplied.to_path_buf()
    } else {
        context
            .workspace_root
            .join(validate_relative_path(raw, context.os.path_style(), tool)?)
    };
    let resolved = tokio::select! {
        _ = context.cancellation.cancelled() => return Err(NoniusError::Cancelled),
        result = tokio::fs::canonicalize(&candidate) => {
            result.map_err(|error| io_error(tool, "could not access path", error))?
        }
    };
    if supplied.is_absolute() && !resolved.is_file() {
        return Err(tool_error(tool, "path is not a regular file"));
    }
    let allowed = if resolved.starts_with(&context.workspace_root) {
        context.permissions.authorize(&PermissionRequest::file(
            tool,
            PermissionAction::Read,
            &resolved,
        ))?;
        true
    } else if allow_external && resolved.is_file() {
        context.authorize_external_file(tool, &resolved).await?
    } else {
        return Err(tool_error(tool, "path resolves outside the workspace"));
    };
    Ok((resolved, allowed))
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
        .ok_or_else(|| tool_error(tool, "path must point to a file"))?;
    let canonical_parent = tokio::fs::canonicalize(parent)
        .await
        .map_err(|error| io_error(tool, "destination directory could not be accessed", error))?;
    if !path_is_within(&context.workspace_root, &canonical_parent, context.os) {
        return Err(tool_error(
            tool,
            "destination directory is outside the workspace",
        ));
    }
    let filename = candidate
        .file_name()
        .ok_or_else(|| tool_error(tool, "path must have a file name"))?;
    let target = canonical_parent.join(filename);
    match tokio::fs::canonicalize(&target).await {
        Ok(resolved) if path_is_within(&context.workspace_root, &resolved, context.os) => {
            Ok(resolved)
        }
        Ok(_) => Err(tool_error(tool, "path resolves outside the workspace")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(target),
        Err(error) => Err(io_error(tool, "could not inspect destination path", error)),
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

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

pub(crate) struct TextFile {
    pub raw: Vec<u8>,
    pub text: String,
}

pub(crate) async fn read_text_file_with_raw(
    context: &ToolContext,
    path: &Path,
    tool: &str,
) -> Result<TextFile> {
    const MAX_TEXT_FILE_BYTES: u64 = 8 * 1024 * 1024;
    ensure_not_cancelled(context)?;
    let file = context.open_resolved_file(path, tool).await?;
    let file = tokio::fs::File::from_std(file);
    let mut reader = file.take(MAX_TEXT_FILE_BYTES + 1);
    let mut bytes = Vec::new();
    tokio::select! {
        _ = context.cancellation.cancelled() => return Err(NoniusError::Cancelled),
        result = reader.read_to_end(&mut bytes) => {
            result.map_err(|error| io_error(tool, "failed to read file", error))?;
        }
    };
    if bytes.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(tool_error(
            tool,
            "file is too large for text operations (maximum 8 MiB)",
        ));
    }
    let text = decode_text(bytes.clone(), tool)?;
    Ok(TextFile { raw: bytes, text })
}

pub(crate) async fn read_text_file(
    context: &ToolContext,
    path: &Path,
    tool: &str,
) -> Result<String> {
    read_text_file_with_raw(context, path, tool)
        .await
        .map(|file| file.text)
}

pub(crate) fn decode_text(mut bytes: Vec<u8>, tool: &str) -> Result<String> {
    if bytes.starts_with(&UTF8_BOM) {
        bytes.drain(..3);
    }
    String::from_utf8(bytes).map_err(|_| tool_error(tool, "file is not valid UTF-8"))
}

pub(crate) async fn write_file_atomically(
    context: &ToolContext,
    path: &Path,
    contents: &[u8],
    tool: &str,
) -> Result<()> {
    ensure_not_cancelled(context)?;
    let (parent, filename) = context.open_write_parent(path, tool).await?;
    let mut temporary = None;
    let mut file = None;
    for _ in 0..16 {
        let id = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
        let candidate = PathBuf::from(format!(".nonius-{}-{id}.tmp", std::process::id()));
        match parent.open_with(
            &candidate,
            cap_std::fs::OpenOptions::new().write(true).create_new(true),
        ) {
            Ok(created) => {
                temporary = Some(candidate);
                file = Some(tokio::fs::File::from_std(created.into_std()));
                break;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error(tool, "failed to create temporary file", error)),
        }
    }
    let temporary = temporary
        .ok_or_else(|| tool_error(tool, "failed to create a unique temporary file name"))?;
    let mut file = file.ok_or_else(|| tool_error(tool, "failed to open temporary file"))?;

    let write_result = async {
        tokio::select! {
            _ = context.cancellation.cancelled() => return Err(NoniusError::Cancelled),
            result = file.write_all(contents) => {
                result.map_err(|error| io_error(tool, "failed to write temporary file", error))?
            }
        }
        tokio::select! {
            _ = context.cancellation.cancelled() => return Err(NoniusError::Cancelled),
            result = file.flush() => {
                result.map_err(|error| io_error(tool, "failed to finish writing", error))?
            }
        }
        tokio::select! {
            _ = context.cancellation.cancelled() => return Err(NoniusError::Cancelled),
            result = file.sync_all() => {
                result.map_err(|error| io_error(tool, "failed to sync temporary file", error))?
            }
        }
        Ok(())
    }
    .await;
    drop(file);
    if let Err(error) = write_result {
        let _ = parent.remove_file(&temporary);
        return Err(error);
    }

    for attempt in 0..5 {
        let rename = tokio::select! {
            _ = context.cancellation.cancelled() => {
                let _ = parent.remove_file(&temporary);
                return Err(NoniusError::Cancelled);
            }
            result = rename_capability(&parent, &temporary, &filename) => result,
        };
        match rename {
            Ok(()) => return Ok(()),
            Err(error) => {
                let retryable = error.kind() == ErrorKind::PermissionDenied
                    || error.kind() == ErrorKind::WouldBlock;
                if retryable && attempt < 4 {
                    tokio::select! {
                        _ = context.cancellation.cancelled() => {
                            let _ = parent.remove_file(&temporary);
                            return Err(NoniusError::Cancelled);
                        }
                        _ = tokio::time::sleep(Duration::from_millis(10 * (attempt + 1))) => {}
                    }
                } else {
                    let _ = parent.remove_file(&temporary);
                    return Err(io_error(tool, "failed to replace destination file", error));
                }
            }
        }
    }
    let _ = parent.remove_file(&temporary);
    Err(tool_error(tool, "rename failed after retrying"))
}

async fn rename_capability(parent: &cap_std::fs::Dir, from: &Path, to: &Path) -> io::Result<()> {
    let parent = parent.try_clone()?;
    let from = from.to_path_buf();
    let to = to.to_path_buf();
    tokio::task::spawn_blocking(move || parent.rename(from, &parent, to))
        .await
        .map_err(|error| io::Error::other(format!("rename task failed: {error}")))?
}

pub(crate) async fn remove_resolved_file(
    context: &ToolContext,
    path: &Path,
    tool: &str,
) -> Result<()> {
    let (parent, filename) = context.open_write_parent(path, tool).await?;
    tokio::task::spawn_blocking(move || parent.remove_file(filename))
        .await
        .map_err(|error| tool_error(tool, format!("file removal task failed: {error}")))?
        .map_err(|error| io_error(tool, "failed to remove file within workspace", error))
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
        assert!(validate_relative_path(".", PathStyle::Windows, "test").is_ok());
        assert!(validate_relative_path("./src/main.rs", PathStyle::Windows, "test").is_ok());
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

    #[tokio::test]
    async fn full_policy_requires_shell_approval_only_on_windows() {
        let temp = test_support::TempDir::new();
        for os in [Os::Linux, Os::Macos, Os::Windows] {
            let context = ToolContext::with_os(temp.path(), CancellationToken::new(), os)
                .unwrap()
                .with_sandbox_policy(SandboxPolicy::Full);
            let request = PermissionRequest::command("test", "echo hi");
            let result = context.authorize_permission(request.clone()).await;
            if os == Os::Windows {
                let error = result.unwrap_err();
                assert!(error.to_string().contains("approval required"), "{error}");
                assert!(matches!(
                    context.permissions().resolve(&request, Approval::Allow),
                    PermissionOutcome::Allowed
                ));
                context.authorize_permission(request).await.unwrap();
            } else {
                result.unwrap();
            }
        }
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
                std::env::temp_dir().join(format!("nonius-tools-test-{}-{id}", std::process::id()));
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
