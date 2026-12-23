//! Parallel subagent execution with isolated sessions and optional worktrees.

use crate::{
    definitions::{AgentConfig, DecisionMode, OutboundRequestGuard, SharedSessionStore},
    parallel::{run_parallel_values, ParallelConfig},
    AgentRunner, HookObserver,
};
use async_trait::async_trait;
use nonius_permission::PermissionRequest;
use nonius_protocol::{
    event::{Event, SubagentState},
    op::{Approval, UserInput},
    NoniusError, Result, Role,
};
use nonius_runtime::{ApprovalBroker, EventSink, QuestionBroker, TurnContext, TurnRunner};
use nonius_session::NewSession;
use nonius_tools::{
    registry::ToolRegistry,
    task::{TaskOutcome, TaskRequest, TaskRunner, TaskSpec},
    ToolApprovalHandler,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const DEFAULT_MAX_PARALLEL: usize = 4;
const MAX_PARALLEL: usize = 64;
static WORKTREE_CLEANUP_LOCK: Mutex<()> = Mutex::new(());

/// Limits and defaults for subagent batches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentConfig {
    pub max_parallel: usize,
    pub worktree: bool,
    pub keep_worktrees: bool,
}

impl Default for SubagentConfig {
    fn default() -> Self {
        Self {
            max_parallel: DEFAULT_MAX_PARALLEL,
            worktree: false,
            keep_worktrees: false,
        }
    }
}

impl SubagentConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_parallel(mut self, max_parallel: usize) -> Self {
        self.max_parallel = max_parallel;
        self
    }

    pub fn with_worktree(mut self, enabled: bool) -> Self {
        self.worktree = enabled;
        self
    }

    pub fn with_keep_worktrees(mut self, enabled: bool) -> Self {
        self.keep_worktrees = enabled;
        self
    }
}

/// One delegated unit of work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentSpec {
    pub description: String,
    pub prompt: String,
    pub mode: crate::modes::AgentMode,
    pub worktree: Option<bool>,
}

impl SubagentSpec {
    pub fn new(description: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            description: description.into(),
            prompt: prompt.into(),
            mode: crate::modes::AgentMode::Build,
            worktree: None,
        }
    }

    pub fn plan(description: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            mode: crate::modes::AgentMode::Plan,
            ..Self::new(description, prompt)
        }
    }

    pub fn with_worktree(mut self, enabled: bool) -> Self {
        self.worktree = Some(enabled);
        self
    }

    fn from_task_spec(spec: &TaskSpec) -> Result<Self> {
        let mode = match spec.mode.as_deref() {
            Some("plan") => crate::modes::AgentMode::Plan,
            Some("build") | None => crate::modes::AgentMode::Build,
            Some(other) => {
                return Err(NoniusError::Tool {
                    name: "task".into(),
                    message: format!("unknown subagent mode '{other}'; expected build or plan"),
                })
            }
        };
        Ok(Self {
            description: spec.description.clone(),
            prompt: spec.prompt.clone(),
            mode,
            worktree: spec.worktree,
        })
    }
}

/// Outcome of one subagent. This is the stable shape shared by the manager and
/// the JSON returned by the `task` tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentResult {
    pub id: String,
    pub description: String,
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
    pub duration_ms: u128,
    pub session_id: String,
    pub worktree: Option<String>,
}

impl SubagentResult {
    fn failure(
        id: impl Into<String>,
        description: impl Into<String>,
        session_id: impl Into<String>,
        error: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            description: description.into(),
            success: false,
            output: String::new(),
            error: Some(error.into()),
            duration_ms: 0,
            session_id: session_id.into(),
            worktree: None,
        }
    }
}

impl From<SubagentResult> for TaskOutcome {
    fn from(value: SubagentResult) -> Self {
        Self {
            id: value.id,
            description: value.description,
            success: value.success,
            output: value.output,
            error: value.error,
            duration_ms: value.duration_ms,
            worktree: value.worktree,
        }
    }
}

struct Worktree {
    base: PathBuf,
    path: PathBuf,
    keep: bool,
}

impl Worktree {
    async fn create(base: &Path, id: &str, keep: bool) -> std::result::Result<Self, String> {
        let base = base.to_path_buf();
        let id = id.to_string();
        tokio::task::spawn_blocking(move || create_worktree_sync(&base, &id, keep))
            .await
            .map_err(|error| format!("worktree task failed: {error}"))?
    }

    fn path_string(&self) -> String {
        self.path.display().to_string()
    }
}

fn create_worktree_sync(
    base: &std::path::Path,
    id: &str,
    keep: bool,
) -> std::result::Result<Worktree, String> {
    let head = Command::new("git")
        .arg("-C")
        .arg(base)
        .arg("rev-parse")
        .arg("--verify")
        .arg("HEAD")
        .output()
        .map_err(|error| format!("git is required for worktree isolation: {error}"))?;
    if !head.status.success() {
        return Err("worktree isolation requires a git repository with at least one commit".into());
    }

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("system clock is not available: {error}"))?
        .as_nanos();
    let path = std::env::temp_dir().join(format!("nonius-subagent-{id}-{unique}"));
    if path.exists() {
        return Err(format!("worktree path already exists: {}", path.display()));
    }

    let added = Command::new("git")
        .arg("-C")
        .arg(base)
        .arg("worktree")
        .arg("add")
        .arg("--detach")
        .arg(&path)
        .arg("HEAD")
        .output()
        .map_err(|error| format!("could not run git worktree add: {error}"))?;
    if !added.status.success() {
        return Err(format!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&added.stderr).trim()
        ));
    }

    Ok(Worktree {
        base: base.to_path_buf(),
        path,
        keep,
    })
}

fn dirty_worktree_status(path: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .arg("status")
        .arg("--porcelain")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let status = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if status.is_empty() {
        None
    } else {
        Some(status)
    }
}

/// Snapshot of uncommitted changes inside a kept subagent worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeReview {
    pub name: String,
    pub path: PathBuf,
    pub status: String,
    pub diff: String,
    pub untracked: Vec<PathBuf>,
}

/// Inspects a worktree for uncommitted changes. Returns `None` when clean.
pub fn inspect_worktree(path: &Path) -> Result<Option<WorktreeReview>> {
    let status_out = Command::new("git")
        .arg("-C")
        .arg(path)
        .arg("status")
        .arg("--porcelain")
        .output()
        .map_err(|error| NoniusError::Internal(format!("git status failed: {error}")))?;
    if !status_out.status.success() {
        return Err(NoniusError::Internal(format!(
            "git status failed: {}",
            String::from_utf8_lossy(&status_out.stderr).trim()
        )));
    }
    let diff_out = Command::new("git")
        .arg("-C")
        .arg(path)
        .arg("diff")
        .output()
        .map_err(|error| NoniusError::Internal(format!("git diff failed: {error}")))?;
    if !diff_out.status.success() {
        return Err(NoniusError::Internal(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&diff_out.stderr).trim()
        )));
    }
    let untracked = list_untracked_files(path)?;
    let status = String::from_utf8_lossy(&status_out.stdout)
        .trim()
        .to_owned();
    let diff = String::from_utf8_lossy(&diff_out.stdout).into_owned();
    if status.is_empty() && diff.trim().is_empty() && untracked.is_empty() {
        return Ok(None);
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Some(WorktreeReview {
        name,
        path: path.to_path_buf(),
        status,
        diff,
        untracked,
    }))
}

/// Exports `git diff` and untracked files from `worktree`, validates both,
/// applies the tracked patch via `git apply`, and copies new untracked files
/// into `target_workspace` without overwriting existing targets.
pub fn apply_worktree_diff(worktree: &Path, target_workspace: &Path) -> Result<()> {
    let diff_out = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .arg("diff")
        .output()
        .map_err(|error| NoniusError::Internal(format!("git diff failed: {error}")))?;
    if !diff_out.status.success() {
        return Err(NoniusError::Internal(format!(
            "git diff failed: {}",
            String::from_utf8_lossy(&diff_out.stderr).trim()
        )));
    }
    let untracked = list_untracked_files(worktree)?;
    if diff_out.stdout.is_empty() && untracked.is_empty() {
        return Err(NoniusError::Internal(
            "worktree has no diff or untracked files to apply".into(),
        ));
    }
    if !diff_out.stdout.is_empty() {
        run_git_apply(target_workspace, &diff_out.stdout, true)?;
    }
    let copies = prepare_untracked_copies(worktree, target_workspace, &untracked)?;
    if !diff_out.stdout.is_empty() {
        run_git_apply(target_workspace, &diff_out.stdout, false)?;
    }
    for (src, dst) in copies {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                NoniusError::Internal(format!(
                    "failed to create directory {}: {error}",
                    parent.display()
                ))
            })?;
        }
        let mut reader = File::open(&src).map_err(|error| {
            NoniusError::Internal(format!(
                "failed to open untracked file {}: {error}",
                src.display()
            ))
        })?;
        let mut writer = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dst)
            .map_err(|error| {
                NoniusError::Internal(format!(
                    "failed to create target file {}: {error}",
                    dst.display()
                ))
            })?;
        io::copy(&mut reader, &mut writer).map_err(|error| {
            NoniusError::Internal(format!(
                "failed to copy {} to {}: {error}",
                src.display(),
                dst.display()
            ))
        })?;
    }
    Ok(())
}

fn list_untracked_files(worktree: &Path) -> Result<Vec<PathBuf>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .arg("ls-files")
        .arg("--others")
        .arg("--exclude-standard")
        .arg("-z")
        .output()
        .map_err(|error| NoniusError::Internal(format!("git ls-files failed: {error}")))?;
    if !output.status.success() {
        return Err(NoniusError::Internal(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let mut files = Vec::new();
    for entry in output.stdout.split(|byte| *byte == 0) {
        if entry.is_empty() {
            continue;
        }
        let rel = std::str::from_utf8(entry).map_err(|error| {
            NoniusError::Internal(format!("untracked file path is not valid UTF-8: {error}"))
        })?;
        files.push(PathBuf::from(rel));
    }
    Ok(files)
}

fn validate_untracked_rel_path(rel: &Path) -> Result<()> {
    let raw = rel
        .to_str()
        .ok_or_else(|| NoniusError::Internal("untracked file path is not valid UTF-8".into()))?;
    if raw.is_empty() {
        return Err(NoniusError::Internal("untracked file path is empty".into()));
    }
    if raw.contains('\\') || raw.contains('\0') {
        return Err(NoniusError::Internal(format!(
            "invalid untracked file path '{raw}'"
        )));
    }
    let mut saw_component = false;
    for component in rel.components() {
        match component {
            Component::Normal(_) => saw_component = true,
            _ => {
                return Err(NoniusError::Internal(format!(
                    "untracked file path must be strictly relative: '{raw}'"
                )));
            }
        }
    }
    if !saw_component {
        return Err(NoniusError::Internal(format!(
            "untracked file path is empty: '{raw}'"
        )));
    }
    Ok(())
}

fn prepare_untracked_copies(
    worktree: &Path,
    target_workspace: &Path,
    untracked: &[PathBuf],
) -> Result<Vec<(PathBuf, PathBuf)>> {
    if untracked.is_empty() {
        return Ok(Vec::new());
    }
    let canonical_worktree = fs::canonicalize(worktree).map_err(|error| {
        NoniusError::Internal(format!(
            "failed to canonicalize worktree {}: {error}",
            worktree.display()
        ))
    })?;
    let mut copies = Vec::with_capacity(untracked.len());
    for rel in untracked {
        validate_untracked_rel_path(rel)?;
        let src = worktree.join(rel);
        let meta = fs::symlink_metadata(&src).map_err(|error| {
            NoniusError::Internal(format!(
                "failed to stat untracked file {}: {error}",
                rel.display()
            ))
        })?;
        if meta.file_type().is_symlink() {
            return Err(NoniusError::Internal(format!(
                "refusing to copy symlink untracked file: {}",
                rel.display()
            )));
        }
        if !meta.file_type().is_file() {
            return Err(NoniusError::Internal(format!(
                "refusing to copy non-regular untracked file: {}",
                rel.display()
            )));
        }
        let canonical_src = fs::canonicalize(&src).map_err(|error| {
            NoniusError::Internal(format!(
                "failed to canonicalize untracked file {}: {error}",
                rel.display()
            ))
        })?;
        if !canonical_src.starts_with(&canonical_worktree) || canonical_src == canonical_worktree {
            return Err(NoniusError::Internal(format!(
                "untracked file escapes worktree: {}",
                rel.display()
            )));
        }
        let dst = target_workspace.join(rel);
        validate_target_parent_within(target_workspace, &dst)?;
        if fs::symlink_metadata(&dst).is_ok() {
            return Err(NoniusError::Internal(format!(
                "target file already exists, refusing to overwrite: {}",
                rel.display()
            )));
        }
        copies.push((canonical_src, dst));
    }
    Ok(copies)
}

fn validate_target_parent_within(target_root: &Path, dst: &Path) -> Result<()> {
    let canon_target_root = fs::canonicalize(target_root).map_err(|error| {
        NoniusError::Internal(format!(
            "failed to canonicalize target workspace {}: {error}",
            target_root.display()
        ))
    })?;
    let mut current = dst.parent();
    while let Some(dir) = current {
        match fs::symlink_metadata(dir) {
            Ok(meta) => {
                let canon_ancestor = fs::canonicalize(dir).map_err(|error| {
                    if meta.file_type().is_symlink() {
                        NoniusError::Internal(format!(
                            "refusing to write through unresolvable symlink parent {}: {error}",
                            dir.display()
                        ))
                    } else {
                        NoniusError::Internal(format!(
                            "failed to canonicalize target parent {}: {error}",
                            dir.display()
                        ))
                    }
                })?;
                if !canon_ancestor.starts_with(&canon_target_root) {
                    return Err(NoniusError::Internal(format!(
                        "target parent escapes workspace: {}",
                        dir.display()
                    )));
                }
                return Ok(());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                current = dir.parent();
            }
            Err(error) => {
                return Err(NoniusError::Internal(format!(
                    "failed to stat target parent {}: {error}",
                    dir.display()
                )));
            }
        }
    }
    Err(NoniusError::Internal(format!(
        "target parent has no existing ancestor within workspace: {}",
        dst.display()
    )))
}

fn run_git_apply(target_workspace: &Path, patch: &[u8], check_only: bool) -> Result<()> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(target_workspace).arg("apply");
    if check_only {
        cmd.arg("--check");
    }
    let mut child = cmd
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| NoniusError::Internal(format!("git apply failed to start: {error}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(patch)
            .map_err(|error| NoniusError::Internal(format!("git apply stdin failed: {error}")))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| NoniusError::Internal(format!("git apply wait failed: {error}")))?;
    if !output.status.success() {
        let mode = if check_only { " --check" } else { "" };
        return Err(NoniusError::Internal(format!(
            "git apply{mode} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

/// Removes a worktree and prunes stale metadata under `WORKTREE_CLEANUP_LOCK`.
pub fn discard_worktree(repo_root: &Path, worktree: &Path) -> Result<()> {
    let _guard = WORKTREE_CLEANUP_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let remove = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .arg("worktree")
        .arg("remove")
        .arg("--force")
        .arg(worktree)
        .output()
        .map_err(|error| NoniusError::Internal(format!("git worktree remove failed: {error}")))?;
    if !remove.status.success() {
        return Err(NoniusError::Internal(format!(
            "git worktree remove failed: {}",
            String::from_utf8_lossy(&remove.stderr).trim()
        )));
    }
    let prune = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .arg("worktree")
        .arg("prune")
        .output()
        .map_err(|error| NoniusError::Internal(format!("git worktree prune failed: {error}")))?;
    if !prune.status.success() {
        return Err(NoniusError::Internal(format!(
            "git worktree prune failed: {}",
            String::from_utf8_lossy(&prune.stderr).trim()
        )));
    }
    if worktree.exists() {
        let _ = std::fs::remove_dir_all(worktree);
    }
    Ok(())
}

impl Drop for Worktree {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let _guard = WORKTREE_CLEANUP_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(status) = dirty_worktree_status(&self.path) {
            eprintln!(
                "nonius: removing subagent worktree {} with uncommitted changes:\n{status}",
                self.path.display()
            );
        }
        let _ = Command::new("git")
            .arg("-C")
            .arg(&self.base)
            .arg("worktree")
            .arg("remove")
            .arg("--force")
            .arg(&self.path)
            .status();
        let _ = Command::new("git")
            .arg("-C")
            .arg(&self.base)
            .arg("worktree")
            .arg("prune")
            .status();
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct DenyingApproval;

#[async_trait]
impl ToolApprovalHandler for DenyingApproval {
    async fn request_approval(
        &self,
        _request: &PermissionRequest,
        _reason: &str,
        _diff: Option<&str>,
    ) -> Result<Approval> {
        Err(NoniusError::Tool {
            name: "task".into(),
            message: "subagent approval is not available".into(),
        })
    }
}

/// Runs subagents with the parent provider, tools, session store, and hooks.
pub struct SubagentManager {
    provider: Arc<dyn nonius_provider::LlmProvider>,
    tools: Arc<ToolRegistry>,
    store: SharedSessionStore,
    config: AgentConfig,
    guard: Arc<dyn OutboundRequestGuard>,
    hooks: Option<Arc<dyn HookObserver>>,
    max_parallel: usize,
    worktree: bool,
    keep_worktrees: bool,
    next_id: AtomicU64,
    next_turn: AtomicU64,
}

impl SubagentManager {
    pub fn new(
        provider: Arc<dyn nonius_provider::LlmProvider>,
        tools: Arc<ToolRegistry>,
        store: SharedSessionStore,
        config: AgentConfig,
        guard: Arc<dyn OutboundRequestGuard>,
        settings: SubagentConfig,
    ) -> Result<Self> {
        if settings.max_parallel == 0 || settings.max_parallel > MAX_PARALLEL {
            return Err(NoniusError::Config(format!(
                "subagent max_parallel must be between 1 and {MAX_PARALLEL}"
            )));
        }
        config.validate()?;
        Ok(Self {
            provider,
            tools,
            store,
            config,
            guard,
            hooks: None,
            max_parallel: settings.max_parallel,
            worktree: settings.worktree,
            keep_worktrees: settings.keep_worktrees,
            next_id: AtomicU64::new(1),
            next_turn: AtomicU64::new(1),
        })
    }

    pub fn with_hooks(mut self, hooks: Option<Arc<dyn HookObserver>>) -> Self {
        self.hooks = hooks;
        self
    }

    pub fn set_hooks(&mut self, hooks: Option<Arc<dyn HookObserver>>) {
        self.hooks = hooks;
    }

    pub async fn run_many(
        &self,
        specs: &[SubagentSpec],
        cancel: &CancellationToken,
        approvals: Option<Arc<dyn ToolApprovalHandler>>,
    ) -> Vec<SubagentResult> {
        self.run_many_with_limit(specs, cancel, approvals, self.max_parallel, None)
            .await
    }

    async fn run_many_with_limit(
        &self,
        specs: &[SubagentSpec],
        cancel: &CancellationToken,
        approvals: Option<Arc<dyn ToolApprovalHandler>>,
        max_parallel: usize,
        progress: Option<&TaskProgress>,
    ) -> Vec<SubagentResult> {
        if specs.is_empty() {
            return Vec::new();
        }
        let max_parallel = max_parallel.clamp(1, MAX_PARALLEL);
        let config = ParallelConfig::new(max_parallel);
        let parent_cancel = cancel.clone();
        let tasks = specs
            .iter()
            .map(|spec| {
                let spec = spec.clone();
                let child_cancel = parent_cancel.child_token();
                let approvals = approvals.clone();
                move || {
                    let manager = self;
                    let spec = spec;
                    let child_cancel = child_cancel;
                    let approvals = approvals;
                    async move {
                        let id = format!(
                            "subagent-{}",
                            manager.next_id.fetch_add(1, Ordering::Relaxed)
                        );
                        let child = progress.map(|parent| ChildProgress {
                            parent: parent.clone(),
                            id: id.clone(),
                            description: spec
                                .description
                                .chars()
                                .filter(|c| !c.is_control())
                                .take(120)
                                .collect(),
                        });
                        if let Some(child) = &child {
                            child.emit(SubagentState::Running);
                        }
                        let result = manager
                            .run_one(id, spec, &child_cancel, approvals, child.clone())
                            .await;
                        if let Some(child) = child {
                            child.emit(if child_cancel.is_cancelled() {
                                SubagentState::Cancelled
                            } else if result.error.is_some() {
                                SubagentState::Failed
                            } else {
                                SubagentState::Completed
                            });
                        }
                        result
                    }
                }
            })
            .collect::<Vec<_>>();

        match run_parallel_values(&config, tasks).await {
            Ok(results) => results,
            Err(error) => specs
                .iter()
                .enumerate()
                .map(|(index, spec)| {
                    SubagentResult::failure(
                        format!("subagent-{index}"),
                        spec.description.clone(),
                        "",
                        error.to_string(),
                    )
                })
                .collect(),
        }
    }

    async fn run_one(
        &self,
        id: String,
        spec: SubagentSpec,
        cancel: &CancellationToken,
        approvals: Option<Arc<dyn ToolApprovalHandler>>,
        progress: Option<ChildProgress>,
    ) -> SubagentResult {
        let started = Instant::now();
        if cancel.is_cancelled() {
            return SubagentResult::failure(
                id,
                spec.description,
                "",
                "subagent cancelled before it started",
            );
        }

        let worktree = if spec.worktree.unwrap_or(self.worktree) {
            match Worktree::create(&self.config.workspace_root, &id, self.keep_worktrees).await {
                Ok(worktree) => Some(worktree),
                Err(error) => return SubagentResult::failure(id, spec.description, "", error),
            }
        } else {
            None
        };
        let workspace_root = worktree
            .as_ref()
            .map(|worktree| worktree.path.clone())
            .unwrap_or_else(|| self.config.workspace_root.clone());
        let session_id = format!("{}-{id}", self.config.session_id);
        let created = match self.store.lock() {
            Ok(mut store) => store.create_subagent_session_in_mode(
                NewSession {
                    id: session_id.clone(),
                    cwd: workspace_root.display().to_string(),
                    model: Some(self.config.model.id.clone()),
                    title: Some(spec.description.clone()),
                },
                &self.config.session_id,
                spec.mode.into(),
            ),
            Err(_) => {
                drop(worktree);
                return SubagentResult::failure(
                    id,
                    spec.description,
                    session_id,
                    "subagent session store lock is poisoned",
                );
            }
        };
        if let Err(error) = created {
            drop(worktree);
            return SubagentResult::failure(id, spec.description, session_id, error.to_string());
        }

        let config = subagent_config(
            &self.config,
            session_id.clone(),
            workspace_root.clone(),
            spec.mode,
        );

        let runner = match AgentRunner::new(
            Arc::clone(&self.provider),
            Arc::clone(&self.tools),
            Arc::clone(&self.store),
            config,
            Arc::clone(&self.guard),
        ) {
            Ok(runner) => runner.without_subagents(),
            Err(error) => {
                drop(worktree);
                return SubagentResult::failure(
                    id,
                    spec.description,
                    session_id,
                    error.to_string(),
                );
            }
        };
        let runner = if let Some(hooks) = &self.hooks {
            runner.with_hooks(Some(Arc::clone(hooks)))
        } else {
            runner
        };
        let runner = match approvals {
            Some(approvals) => runner.with_tool_approval_handler(approvals),
            None => runner.with_tool_approval_handler(Arc::new(DenyingApproval)),
        };

        let turn_id = self.next_turn.fetch_add(1, Ordering::Relaxed);
        let mut events = EventSink::new(64);
        if let Some(progress) = progress {
            events = events.with_observer(move |event| match event {
                Event::ToolCallBegin { name, .. } => progress.emit(SubagentState::Tool {
                    name: name.chars().filter(|c| !c.is_control()).take(80).collect(),
                }),
                Event::ToolCallEnd { .. } => progress.emit(SubagentState::Running),
                _ => {}
            });
        }
        let context = TurnContext {
            turn_id,
            events,
            cancel: cancel.clone(),
            approvals: ApprovalBroker::default(),
            questions: QuestionBroker::default(),
        };
        let outcome = runner
            .run_turn(context, UserInput::text(&spec.prompt))
            .await;
        let output = match read_final_text(&self.store, &session_id).await {
            Ok(output) => output,
            Err(error) => {
                drop(worktree);
                return SubagentResult::failure(
                    id,
                    spec.description,
                    session_id,
                    error.to_string(),
                );
            }
        };
        let error = match outcome {
            Ok(()) if output.trim().is_empty() => {
                Some("subagent returned an empty response".to_string())
            }
            Ok(()) => None,
            Err(error) => Some(error.to_string()),
        };
        let duration_ms = started.elapsed().as_millis();
        let worktree_path = if self.keep_worktrees {
            worktree.as_ref().map(|worktree| worktree.path_string())
        } else {
            None
        };
        drop(worktree);

        SubagentResult {
            id,
            description: spec.description,
            success: error.is_none(),
            output,
            error,
            duration_ms,
            session_id,
            worktree: worktree_path,
        }
    }
}

async fn read_final_text(store: &SharedSessionStore, session_id: &str) -> Result<String> {
    let store = store
        .lock()
        .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
    let messages = store
        .messages(session_id)
        .map_err(|error| NoniusError::Internal(format!("session store: {error}")))?;
    Ok(messages
        .iter()
        .rev()
        .find_map(|stored| {
            if stored.message.role == Role::Assistant {
                let text = stored
                    .message
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        nonius_protocol::ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if text.trim().is_empty() {
                    None
                } else {
                    Some(text)
                }
            } else {
                None
            }
        })
        .unwrap_or_default())
}

#[async_trait]
impl TaskRunner for SubagentManager {
    async fn run(
        &self,
        request: TaskRequest,
        cancel: &CancellationToken,
        approvals: Option<Arc<dyn ToolApprovalHandler>>,
    ) -> Result<Vec<TaskOutcome>> {
        self.run_request(request, cancel, approvals, None).await
    }
}

#[derive(Clone)]
struct TaskProgress {
    turn_id: u64,
    events: EventSink,
}

#[derive(Clone)]
struct ChildProgress {
    parent: TaskProgress,
    id: String,
    description: String,
}

impl ChildProgress {
    fn emit(&self, state: SubagentState) {
        self.parent.events.emit(Event::SubagentProgress {
            turn_id: self.parent.turn_id,
            id: self.id.clone(),
            description: self.description.clone(),
            state,
        });
    }
}

struct ReportingTasks {
    manager: Arc<SubagentManager>,
    progress: TaskProgress,
}

#[async_trait]
impl TaskRunner for ReportingTasks {
    async fn run(
        &self,
        request: TaskRequest,
        cancel: &CancellationToken,
        approvals: Option<Arc<dyn ToolApprovalHandler>>,
    ) -> Result<Vec<TaskOutcome>> {
        self.manager
            .run_request(request, cancel, approvals, Some(&self.progress))
            .await
    }
}

impl SubagentManager {
    pub fn for_turn(self: &Arc<Self>, ctx: &TurnContext) -> Arc<dyn TaskRunner> {
        Arc::new(ReportingTasks {
            manager: Arc::clone(self),
            progress: TaskProgress {
                turn_id: ctx.turn_id,
                events: ctx.events.clone(),
            },
        })
    }

    async fn run_request(
        &self,
        request: TaskRequest,
        cancel: &CancellationToken,
        approvals: Option<Arc<dyn ToolApprovalHandler>>,
        progress: Option<&TaskProgress>,
    ) -> Result<Vec<TaskOutcome>> {
        let mut specs = Vec::with_capacity(request.specs.len());
        for spec in &request.specs {
            let mut spec = SubagentSpec::from_task_spec(spec)?;
            if let Some(worktree) = request.worktree {
                if spec.worktree.is_none() {
                    spec.worktree = Some(worktree);
                }
            }
            specs.push(spec);
        }
        let max_parallel = request
            .max_concurrency
            .unwrap_or(self.max_parallel)
            .clamp(1, MAX_PARALLEL);
        let results = self
            .run_many_with_limit(&specs, cancel, approvals, max_parallel, progress)
            .await;
        Ok(results
            .into_iter()
            .map(TaskOutcome::from)
            .collect::<Vec<_>>())
    }
}

fn subagent_config(
    base: &AgentConfig,
    session_id: String,
    workspace_root: PathBuf,
    mode: crate::modes::AgentMode,
) -> AgentConfig {
    let mut config = base.clone();
    config.session_id = session_id;
    config.workspace_root = workspace_root;
    config.mode = mode;
    config.decision_mode = watch::Sender::new(DecisionMode::Ask);
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_defaults_to_ask_mode_not_auto_approve_edits() {
        let parent = AgentConfig::new(
            "parent",
            std::path::Path::new("."),
            nonius_models::ModelInfo::fallback("m"),
        );
        parent
            .decision_mode
            .send_replace(DecisionMode::AutoApproveEdits);

        let child = subagent_config(
            &parent,
            "parent-subagent-1".into(),
            PathBuf::from("."),
            crate::modes::AgentMode::Build,
        );
        assert_eq!(*child.decision_mode.borrow(), DecisionMode::Ask);
        assert_eq!(
            *parent.decision_mode.borrow(),
            DecisionMode::AutoApproveEdits
        );
    }

    #[test]
    fn worktree_inspect_apply_and_discard_round_trip() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let repo =
            std::env::temp_dir().join(format!("nonius-wt-review-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&repo).unwrap();

        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["init"]);
        run_git(&["config", "user.name", "Nonius Test"]);
        run_git(&["config", "user.email", "test@nonius.local"]);
        std::fs::write(repo.join("file.txt"), "hello\n").unwrap();
        run_git(&["add", "file.txt"]);
        run_git(&["commit", "-m", "init"]);

        let wt = create_worktree_sync(&repo, "review-test", true).unwrap();
        assert!(inspect_worktree(&wt.path).unwrap().is_none());

        std::fs::write(wt.path.join("file.txt"), "hello\nworld\n").unwrap();
        let nested_rel = Path::new("nested").join("new_file.txt");
        std::fs::create_dir_all(wt.path.join("nested")).unwrap();
        std::fs::write(wt.path.join(&nested_rel), "fresh\n").unwrap();
        let review = inspect_worktree(&wt.path)
            .unwrap()
            .expect("expected dirty worktree");
        assert!(review.status.contains("file.txt"));
        assert!(review.diff.contains("+world"));
        assert_eq!(review.untracked, vec![nested_rel.clone()]);

        apply_worktree_diff(&wt.path, &repo).unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("file.txt")).unwrap(),
            "hello\nworld\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join(&nested_rel)).unwrap(),
            "fresh\n"
        );

        // Existing conflicting file in target_workspace must fail closed without overwriting.
        std::fs::write(repo.join("file.txt"), "hello\n").unwrap();
        std::fs::write(repo.join(&nested_rel), "keep-me\n").unwrap();
        let conflict_err = apply_worktree_diff(&wt.path, &repo).unwrap_err();
        assert!(
            conflict_err.to_string().contains("already exists"),
            "unexpected conflict error: {conflict_err}"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("file.txt")).unwrap(),
            "hello\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join(&nested_rel)).unwrap(),
            "keep-me\n"
        );

        discard_worktree(&repo, &wt.path).unwrap();
        assert!(!wt.path.exists());

        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn untracked_path_validation_rejects_traversal_and_absolute() {
        assert!(validate_untracked_rel_path(Path::new("nested/file.txt")).is_ok());
        assert!(validate_untracked_rel_path(Path::new("")).is_err());
        assert!(validate_untracked_rel_path(Path::new("../escape.txt")).is_err());
        assert!(validate_untracked_rel_path(Path::new("nested/../escape.txt")).is_err());
        assert!(validate_untracked_rel_path(Path::new("/abs/path.txt")).is_err());
        assert!(validate_untracked_rel_path(Path::new("a\\b.txt")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn apply_worktree_diff_rejects_symlinked_target_parent_outside_repo() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("nonius-wt-symlink-{}-{unique}", std::process::id()));
        let repo = base.join("repo");
        let outside_dir = base.join("outside");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let run_git = |args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run_git(&["init"]);
        run_git(&["config", "user.name", "Nonius Test"]);
        run_git(&["config", "user.email", "test@nonius.local"]);
        std::fs::write(repo.join("file.txt"), "hello\n").unwrap();
        run_git(&["add", "file.txt"]);
        run_git(&["commit", "-m", "init"]);

        std::os::unix::fs::symlink(&outside_dir, repo.join("linkdir")).unwrap();

        let wt = create_worktree_sync(&repo, "symlink-test", true).unwrap();
        std::fs::create_dir_all(wt.path.join("linkdir")).unwrap();
        std::fs::write(wt.path.join("linkdir").join("escape.txt"), "nope\n").unwrap();

        let err = apply_worktree_diff(&wt.path, &repo).unwrap_err();
        assert!(
            err.to_string().contains("escapes workspace"),
            "unexpected error: {err}"
        );
        assert!(!outside_dir.join("escape.txt").exists());

        discard_worktree(&repo, &wt.path).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}
