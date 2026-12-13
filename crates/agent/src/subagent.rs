//! Parallel subagent execution with isolated sessions and optional worktrees.

use crate::{
    parallel::{run_parallel_values, ParallelConfig},
    AgentConfig, AgentRunner, HookObserver, OutboundRequestGuard, SharedSessionStore,
};
use async_trait::async_trait;
use loom_permission::PermissionRequest;
use loom_protocol::{
    event::{Event, SubagentState},
    op::{Approval, UserInput},
    LoomError, Result, Role,
};
use loom_runtime::{ApprovalBroker, EventSink, QuestionBroker, TurnContext, TurnRunner};
use loom_session::NewSession;
use loom_tools::{
    registry::ToolRegistry,
    task::{TaskOutcome, TaskRequest, TaskRunner, TaskSpec},
    ToolApprovalHandler,
};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

const DEFAULT_MAX_PARALLEL: usize = 4;
const MAX_PARALLEL: usize = 64;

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
                return Err(LoomError::Tool {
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
    let path = std::env::temp_dir().join(format!("loom-subagent-{id}-{unique}"));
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

impl Drop for Worktree {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let _ = Command::new("git")
            .arg("-C")
            .arg(&self.base)
            .arg("worktree")
            .arg("remove")
            .arg("--force")
            .arg(&self.path)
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
        Err(LoomError::Tool {
            name: "task".into(),
            message: "subagent approval is not available".into(),
        })
    }
}

/// Runs subagents with the parent provider, tools, session store, and hooks.
pub struct SubagentManager {
    provider: Arc<dyn loom_provider::LlmProvider>,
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
        provider: Arc<dyn loom_provider::LlmProvider>,
        tools: Arc<ToolRegistry>,
        store: SharedSessionStore,
        config: AgentConfig,
        guard: Arc<dyn OutboundRequestGuard>,
        settings: SubagentConfig,
    ) -> Result<Self> {
        if settings.max_parallel == 0 || settings.max_parallel > MAX_PARALLEL {
            return Err(LoomError::Config(format!(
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

        let mut config = self.config.clone();
        config.session_id = session_id.clone();
        config.workspace_root = workspace_root.clone();
        config.mode = spec.mode;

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
        .map_err(|_| LoomError::Internal("session store lock is poisoned".into()))?;
    let messages = store
        .messages(session_id)
        .map_err(|error| LoomError::Internal(format!("session store: {error}")))?;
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
                        loom_protocol::ContentBlock::Text { text } => Some(text.as_str()),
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
