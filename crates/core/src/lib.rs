//! Facade for assembling configuration, providers, tools, security, and agent sessions.

use async_trait::async_trait;
use loom_agent::{
    AgentConfig, AgentMode, AgentRunner, HookObserver, HookOutcome, HookRequest,
    OutboundRequestGuard, SharedSessionStore,
};
use loom_attachments::{
    detect::{detect, AttachmentKind},
    limits::AttachmentLimits,
    path_resolver::resolve_mentions,
    PreparedAttachment,
};
use loom_checkpoint::{workspace_id, CheckpointStore};
use loom_clipboard::{
    backend::{
        copy_with_fallback, paste_with_fallback, ClipboardContent, CopyOutcome, NativeClipboard,
    },
    image::encode_resized_png,
    osc52,
};
use loom_commands::{expand_arguments, parse_invocation, CommandIndex, CommandRoot};
use loom_config::{
    env::Environment, paths::ConfigPaths, Config, ConfigLoader, SandboxSetting, TuiConfig,
};
use loom_hooks::HookRunner;
use loom_mcp::{McpManager, McpProvider};
use loom_models::{Catalog, ModelInfo};
use loom_platform::{dirs::loom_home, os::Os};
use loom_protocol::{attachment::Attachment, ChatRequest, LoomError, Result};
use loom_provider::{
    anthropic::AnthropicProvider, openai::OpenAiProvider, LlmProvider, ProviderRegistry,
};
use loom_runtime::{spawn_session, CancellationToken, SessionHandle};
use loom_sandbox::SandboxPolicy;
use loom_security::secrets::SecretScanner;
use loom_session::{NewSession, SessionError, SessionStore};
use loom_skills::{SkillIndex, SkillRoot};
use loom_tools::{
    checkpoint_tool::{CheckpointApi, CheckpointInfo, CheckpointTool},
    registry::ToolRegistry,
};
use loom_workspace::file_index::FileIndex;
use std::{
    collections::HashMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub use loom_clipboard::input::{sanitize_paste, InputAction, InputNormalizer};
pub use loom_clipboard::paste::PasteBuffer;
pub use loom_clipboard::selection::{ScreenMap, Selection, TextPosition};
pub use loom_commands::builtin::{BuiltinCommand, InputCommand};

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(0);
static NEXT_COPY_ID: AtomicU64 = AtomicU64::new(0);

/// Core components ready to create agent sessions.
pub struct Core {
    workspace_root: PathBuf,
    model: ModelInfo,
    provider: Arc<dyn LlmProvider>,
    tools: Arc<ToolRegistry>,
    skills: Arc<SkillIndex>,
    commands: Arc<CommandIndex>,
    hooks: Option<Arc<dyn HookObserver>>,
    store: SharedSessionStore,
    guard: Arc<dyn OutboundRequestGuard>,
    sandbox_policy: SandboxPolicy,
    mcp: Arc<dyn McpProvider>,
    file_index: Arc<FileIndex>,
    tui_config: TuiConfig,
    config: Config,
    clipboard: Mutex<NativeClipboard>,
    doctor_report: Vec<DoctorCheck>,
    checkpoint: Option<Arc<CheckpointStore>>,
    checkpoint_error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipboardPaste {
    Text(String),
    Image(Vec<u8>),
}

/// One saved session shown by the session picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub model: Option<String>,
    pub updated_at: i64,
}

/// A resumed session plus the history needed to repaint the transcript.
pub struct ResumedCoreSession {
    pub session: CoreSession,
    pub model: String,
    pub messages: Vec<loom_protocol::Message>,
}

/// Runtime session used by the REPL and one-shot execution.
pub struct CoreSession {
    session_id: String,
    model: String,
    handle: SessionHandle,
}

impl CoreSession {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn model_id(&self) -> &str {
        &self.model
    }

    pub fn handle(&self) -> &SessionHandle {
        &self.handle
    }
}

impl Core {
    pub fn bracketed_paste_supported(&self) -> bool {
        !matches!(Os::current(), Some(Os::Windows) | None)
    }

    pub fn input_normalizer(&self, bracketed_paste: bool) -> InputNormalizer {
        InputNormalizer::new(
            self.tui_config.paste_burst_enabled(bracketed_paste),
            std::time::Duration::from_millis(10),
            3,
        )
    }

    pub fn resolve_pasted_paths(&self, text: &str) -> Option<String> {
        let style = Os::current()?.path_style();
        let paths =
            loom_clipboard::paste::resolve_workspace_paths(text, &self.workspace_root, style)?;
        Some(self.format_path_mentions(paths))
    }

    fn format_path_mentions(&self, paths: Vec<PathBuf>) -> String {
        paths
            .iter()
            .map(|path| self.format_file_mention(&path.to_string_lossy()))
            .collect::<String>()
    }

    pub fn tui_config(&self) -> &TuiConfig {
        &self.tui_config
    }

    pub fn model_supports_images(&self) -> bool {
        self.model.supports_images && self.provider.capabilities().images
    }

    /// Whether the active model and provider can accept inline document attachments (e.g. PDFs).
    pub fn model_supports_pdf(&self) -> bool {
        self.model.supports_pdf && self.provider.capabilities().pdf
    }

    /// Prepare `@path` mentions in `text` as attachments.
    ///
    /// Large or unreadable files are reported as warnings and skipped; the remaining mentions stay
    /// available to the agent as plain text so it can read them with a tool.
    pub fn prepare_mentions(&self, text: &str) -> (Vec<Attachment>, Vec<String>) {
        let limits = AttachmentLimits::default();
        let mut attachments = Vec::new();
        let mut warnings = Vec::new();
        for path in resolve_mentions(text, &self.workspace_root) {
            if !should_prepare_attachment(&path) {
                continue;
            }
            match loom_attachments::prepare_file(&path, &self.workspace_root, &limits) {
                Ok(prepared) => {
                    let attachment = self.attachment_from_prepared(prepared);
                    if matches!(attachment, Attachment::Image { .. })
                        && !self.model_supports_images()
                    {
                        warnings.push(format!(
                            "Skipped attachment {}: the active model does not accept images",
                            path.display()
                        ));
                        continue;
                    }
                    attachments.push(attachment);
                }
                Err(error) => {
                    warnings.push(format!("Skipped attachment {}: {error}", path.display()))
                }
            }
        }
        (attachments, warnings)
    }

    fn attachment_from_prepared(&self, prepared: PreparedAttachment) -> Attachment {
        map_prepared_attachment(prepared, self.model_supports_pdf())
    }

    pub fn tui_doctor_report(&self) -> Vec<DoctorCheck> {
        let mut checks = self.doctor_report.clone();
        let environment = std::env::vars().collect::<HashMap<_, _>>();
        let terminal_environment = environment
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let terminal = loom_platform::terminal::detect_terminal(&terminal_environment);
        checks.push(DoctorCheck {
            name: "terminal".into(),
            status: CheckStatus::Pass,
            detail: format!(
                "OS: {}; arch: {}; program: {}; TERM: {}; SSH: {}; multiplexer: {}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                terminal.program.as_deref().unwrap_or("unknown"),
                terminal.term.as_deref().unwrap_or("unknown"),
                terminal.is_ssh,
                terminal.is_multiplexed
            ),
        });
        let bracketed_paste = self.bracketed_paste_supported();
        checks.push(DoctorCheck {
            name: "paste input".into(),
            status: CheckStatus::Pass,
            detail: format!(
                "bracketed paste: {}; paste burst: {}",
                bracketed_paste,
                self.tui_config.paste_burst_enabled(bracketed_paste)
            ),
        });
        let mut native = NativeClipboard::new();
        let native_status = match native.is_available() {
            Ok(()) => "available".to_owned(),
            Err(error) => format!("unavailable ({error})"),
        };
        let native_available = native_status == "available";
        let osc52_available = self.tui_config.osc52_enabled()
            && osc52::is_allowed(&environment, self.tui_config.osc52_always());
        let keyboard_enhancement = match crossterm::terminal::supports_keyboard_enhancement() {
            Ok(true) => "supported, disabled".to_owned(),
            Ok(false) => "unsupported".to_owned(),
            Err(error) => format!("could not be queried ({error})"),
        };
        checks.push(DoctorCheck {
            name: "clipboard".into(),
            status: if native_available || osc52_available {
                CheckStatus::Pass
            } else {
                CheckStatus::Warning
            },
            detail: format!(
                "native: {native_status}; OSC 52: {}; keyboard enhancement: {keyboard_enhancement}",
                if osc52_available {
                    "allowed by terminal/config"
                } else {
                    "disabled or terminal not allowlisted"
                }
            ),
        });
        checks.push(DoctorCheck {
            name: "image input".into(),
            status: if self.model_supports_images() {
                CheckStatus::Pass
            } else {
                CheckStatus::Warning
            },
            detail: if self.model_supports_images() {
                "the active model accepts image attachments".into()
            } else {
                "the active model is not configured to accept image attachments".into()
            },
        });
        checks
    }

    pub fn copy_text(&self, text: &str) -> CopyOutcome {
        let environment = std::env::vars().collect::<HashMap<_, _>>();
        let osc52_allowed = self.tui_config.osc52_enabled()
            && osc52::is_allowed(&environment, self.tui_config.osc52_always());
        let Ok(mut clipboard) = self.clipboard.lock() else {
            return CopyOutcome {
                method: None,
                message: "Clipboard access failed because its lock is unavailable.".into(),
            };
        };
        copy_with_fallback(
            &mut *clipboard,
            osc52_allowed,
            &mut io::stdout().lock(),
            text,
            environment.contains_key("TMUX"),
        )
    }

    pub fn save_copy_to_file(&self, text: &str) -> Result<PathBuf> {
        save_copy_to_directory(&self.workspace_root, text)
    }

    pub fn paste_from_clipboard(&self) -> Result<ClipboardPaste> {
        let mut clipboard = self
            .clipboard
            .lock()
            .map_err(|_| LoomError::Internal("clipboard lock is poisoned".into()))?;
        match paste_with_fallback(&mut *clipboard).map_err(LoomError::Internal)? {
            ClipboardContent::Files(paths) => {
                let paths = loom_clipboard::paste::resolve_workspace_file_paths(
                    paths,
                    &self.workspace_root,
                )
                .ok_or_else(|| {
                    LoomError::Internal(
                        "clipboard file paths must refer to existing files inside the workspace"
                            .into(),
                    )
                })?;
                Ok(ClipboardPaste::Text(self.format_path_mentions(paths)))
            }
            ClipboardContent::Image(image) => encode_resized_png(image, 2048)
                .map(ClipboardPaste::Image)
                .map_err(LoomError::Internal),
            ClipboardContent::Text(text) => Ok(ClipboardPaste::Text(text)),
        }
    }

    pub fn parse_user_input(&self, input: &str) -> InputCommand {
        loom_commands::builtin::parse_input(input)
    }

    /// Resolve input, expanding a custom slash command into its prompt.
    pub fn resolve_input(&self, input: &str) -> Result<InputCommand> {
        if let Some(invocation) = parse_invocation(input) {
            if let Some(command) = self.commands.get(&invocation.name) {
                let prompt = expand_arguments(&command.body, &invocation.args);
                let prompt = prompt.trim();
                if prompt.is_empty() {
                    return Err(LoomError::Config(format!(
                        "command '/{}' needs arguments; see `loom commands load {}`",
                        invocation.name, invocation.name
                    )));
                }
                return Ok(InputCommand::Custom {
                    name: command.name.clone(),
                    args: invocation.args,
                    prompt: prompt.to_string(),
                });
            }
        }
        Ok(self.parse_user_input(input))
    }

    /// Names of custom slash commands, for error messages and help.
    pub fn command_names(&self) -> Vec<String> {
        self.commands.names().map(str::to_owned).collect()
    }

    /// The checkpoint store when this Core was built with a data home.
    pub fn checkpoint(&self) -> Result<&CheckpointStore> {
        self.checkpoint
            .as_ref()
            .map(|store| store.as_ref())
            .ok_or_else(|| {
                LoomError::Internal(self.checkpoint_error.clone().unwrap_or_else(|| {
                    "checkpoint is not available; set LOOM_HOME or HOME and install git".into()
                }))
            })
    }

    /// Whether checkpointing is available in this Core.
    pub fn checkpoint_available(&self) -> bool {
        self.checkpoint.is_some()
    }

    /// Newest checkpoints first.
    pub fn checkpoints(&self, limit: usize) -> Result<Vec<CheckpointInfo>> {
        self.checkpoint()?
            .list(limit)
            .map(|checkpoints| checkpoints.into_iter().map(checkpoint_info).collect())
    }

    /// Restore the workspace to the newest checkpoint.
    pub fn checkpoint_undo(&self) -> Result<CheckpointInfo> {
        self.checkpoint()?.undo().map(checkpoint_info)
    }

    /// Restore the workspace to a checkpoint selected by id, prefix, message,
    /// or 1-based newest-first index.
    pub fn checkpoint_rewind(&self, target: &str) -> Result<CheckpointInfo> {
        self.checkpoint()?.rewind(target).map(checkpoint_info)
    }

    pub fn should_open_file_picker(&self, previous: Option<char>) -> bool {
        loom_workspace::mentions::should_open_file_picker(previous)
    }

    pub fn format_file_mention(&self, path: &str) -> String {
        loom_workspace::mentions::format_file_mention(path)
    }

    /// Search workspace paths for the TUI file picker.
    pub async fn search_workspace_files(&self, query: String, limit: usize) -> Result<Vec<String>> {
        let file_index = Arc::clone(&self.file_index);
        tokio::task::spawn_blocking(move || file_index.search(&query, limit))
            .await
            .map_err(|error| {
                LoomError::Internal(format!("workspace file search thread failed: {error}"))
            })?
    }

    /// Create a new session and store its metadata before accepting input.
    pub async fn new_session(&self, title: Option<String>) -> Result<CoreSession> {
        let session_id = next_session_id()?;
        let mut agent_config =
            AgentConfig::new(&session_id, &self.workspace_root, self.model.clone());
        agent_config.sandbox_policy = self.sandbox_policy;
        agent_config.mode = AgentMode::Build;
        let runner = AgentRunner::new(
            Arc::clone(&self.provider),
            Arc::clone(&self.tools),
            Arc::clone(&self.store),
            agent_config,
            Arc::clone(&self.guard),
        )?
        .with_mcp(Arc::clone(&self.mcp))
        .with_skills(Arc::clone(&self.skills))
        .with_hooks(self.hooks.clone());

        let cwd = self.workspace_root.to_string_lossy().into_owned();
        let model_id = self.model.id.clone();
        let current_model = model_id.clone();
        let store = Arc::clone(&self.store);
        let record_id = session_id.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = store
                .lock()
                .map_err(|_| LoomError::Internal("session store lock is poisoned".into()))?;
            store
                .create_session(NewSession {
                    id: record_id,
                    cwd,
                    model: Some(model_id),
                    title,
                })
                .map_err(session_error)
        })
        .await
        .map_err(|error| LoomError::Internal(format!("session store thread failed: {error}")))??;

        Ok(CoreSession {
            session_id,
            model: current_model,
            handle: spawn_session(Arc::new(runner)),
        })
    }

    /// Model identifiers available from the active configuration.
    pub fn available_models(&self) -> Vec<String> {
        let mut models = self.config.models.keys().cloned().collect::<Vec<_>>();
        models.sort();
        models
    }

    /// List saved sessions, newest first.
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let store = Arc::clone(&self.store);
        let sessions = tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| LoomError::Internal("session store lock is poisoned".into()))?;
            store.list_sessions().map_err(session_error)
        })
        .await
        .map_err(|error| LoomError::Internal(format!("session store thread failed: {error}")))??;
        Ok(sessions
            .into_iter()
            .map(|session| SessionSummary {
                id: session.id,
                title: session.title.unwrap_or_else(|| "Untitled session".into()),
                model: session.model,
                updated_at: session.updated_at,
            })
            .collect())
    }

    /// Resume a stored session with its recorded model and repaintable history.
    pub async fn resume_session(&self, session_id: &str) -> Result<ResumedCoreSession> {
        let store = Arc::clone(&self.store);
        let requested = session_id.to_owned();
        let resumed = tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| LoomError::Internal("session store lock is poisoned".into()))?;
            store.resume(&requested).map_err(session_error)
        })
        .await
        .map_err(|error| LoomError::Internal(format!("session store thread failed: {error}")))??;
        let resumed = resumed
            .ok_or_else(|| LoomError::Config(format!("session '{session_id}' was not found")))?;
        let model_id = resumed
            .session
            .model
            .clone()
            .unwrap_or_else(|| self.model.id.clone());
        let messages = resumed
            .messages
            .into_iter()
            .map(|stored| stored.message)
            .collect();
        let session = self.open_session(session_id.to_owned(), &model_id).await?;
        Ok(ResumedCoreSession {
            session,
            model: model_id,
            messages,
        })
    }

    /// Rebuild the runner for an existing session so the next turn uses `model_id`.
    pub async fn session_with_model(
        &self,
        session_id: &str,
        model_id: &str,
    ) -> Result<CoreSession> {
        let session = self.open_session(session_id.to_owned(), model_id).await?;
        self.record_session_model(session_id, model_id).await?;
        Ok(session)
    }

    async fn record_session_model(&self, session_id: &str, model_id: &str) -> Result<()> {
        let store = Arc::clone(&self.store);
        let id = session_id.to_owned();
        let model = model_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut store = store
                .lock()
                .map_err(|_| LoomError::Internal("session store lock is poisoned".into()))?;
            let mut session = store
                .get_session(&id)
                .map_err(session_error)?
                .ok_or_else(|| LoomError::Config(format!("session '{id}' was not found")))?;
            session.model = Some(model);
            store.update_session(&session).map_err(session_error)?;
            Ok(())
        })
        .await
        .map_err(|error| LoomError::Internal(format!("session store thread failed: {error}")))?
    }

    async fn open_session(&self, session_id: String, model_id: &str) -> Result<CoreSession> {
        let model = if model_id == self.model.id {
            self.model.clone()
        } else {
            Catalog::from_config(&self.config)
                .get(model_id)
                .cloned()
                .ok_or_else(|| LoomError::Config(format!("model '{model_id}' is not registered")))?
        };
        let provider = if model.id == self.model.id {
            Arc::clone(&self.provider)
        } else {
            build_provider(&self.config, &model.provider)?
        };
        let mut agent_config = AgentConfig::new(&session_id, &self.workspace_root, model);
        agent_config.sandbox_policy = self.sandbox_policy;
        agent_config.mode = AgentMode::Build;
        let runner = AgentRunner::new(
            provider,
            Arc::clone(&self.tools),
            Arc::clone(&self.store),
            agent_config,
            Arc::clone(&self.guard),
        )?
        .with_mcp(Arc::clone(&self.mcp))
        .with_skills(Arc::clone(&self.skills))
        .with_hooks(self.hooks.clone());
        Ok(CoreSession {
            session_id,
            model: model_id.to_owned(),
            handle: spawn_session(Arc::new(runner)),
        })
    }
}

fn sandbox_policy(setting: SandboxSetting) -> SandboxPolicy {
    match setting {
        SandboxSetting::ReadOnly => SandboxPolicy::ReadOnly,
        SandboxSetting::WorkspaceWrite => SandboxPolicy::WorkspaceWrite,
        SandboxSetting::Full => SandboxPolicy::Full,
    }
}

fn sandbox_setting_label(setting: SandboxSetting) -> &'static str {
    match setting {
        SandboxSetting::ReadOnly => "read-only",
        SandboxSetting::WorkspaceWrite => "workspace-write",
        SandboxSetting::Full => "full",
    }
}

/// Periksa server MCP aktif dan peringatkan bila sandbox dimatikan penuh.
fn mcp_doctor_checks(config: &Config, workspace: &Path) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();
    let os = Os::current();
    for (name, server) in &config.mcp.servers {
        if !server.enabled {
            continue;
        }
        let check = match loom_mcp::describe_server(server, workspace, os) {
            Ok(summary) if server.sends_secrets_over_plain_http() => DoctorCheck {
                name: format!("mcp {name}"),
                status: CheckStatus::Warning,
                detail: format!("{summary}; credentials are sent over plain http"),
            },
            Ok(summary) => DoctorCheck {
                name: format!("mcp {name}"),
                status: CheckStatus::Pass,
                detail: summary,
            },
            Err(error) => DoctorCheck {
                name: format!("mcp {name}"),
                status: CheckStatus::Warning,
                detail: error.to_string(),
            },
        };
        checks.push(check);
    }
    if config.sandbox.policy == SandboxSetting::Full {
        checks.push(DoctorCheck {
            name: "sandbox policy".into(),
            status: CheckStatus::Warning,
            detail: "policy = \"full\" disables OS sandboxing for shell and MCP; use it only when needed".into(),
        });
    }
    checks
}

/// Run diagnostics without opening a database or creating an HTTP provider.
pub struct CoreBuilder {
    config: Config,
    config_paths: ConfigPaths,
    workspace_root: PathBuf,
    data_home: Option<PathBuf>,
    provider_override: Option<Arc<dyn LlmProvider>>,
    store_override: Option<SessionStore>,
    sandbox_policy: SandboxPolicy,
    plugins: Vec<loom_plugin::Plugin>,
}

impl CoreBuilder {
    /// Load global and project configuration, `.env`, and the process environment.
    pub fn discover() -> Result<Self> {
        let environment: Environment = std::env::vars().collect();
        let workspace_root = std::env::current_dir().map_err(|error| {
            LoomError::Config(format!("working directory is unavailable: {error}"))
        })?;
        let config_paths = ConfigPaths::discover(&environment, Some(&workspace_root))?;
        let config = ConfigLoader::new(config_paths.clone()).load_with_env(&environment)?;
        let data_home = Os::current().and_then(|os| loom_home(os, &environment));
        let plugins = data_home
            .as_ref()
            .map(|home| loom_plugin::Plugin::load_all(home.join("plugins")).unwrap_or_default())
            .unwrap_or_default();
        let sandbox_policy = sandbox_policy(config.sandbox.policy);
        Ok(Self {
            config,
            config_paths,
            workspace_root,
            data_home,
            provider_override: None,
            store_override: None,
            sandbox_policy,
            plugins,
        })
    }

    /// Create an isolated builder, especially for integration tests without the global environment.
    pub fn from_config(config: Config, workspace_root: impl Into<PathBuf>) -> Self {
        let workspace_root = workspace_root.into();
        let config_paths = ConfigPaths::from_roots(None, Some(&workspace_root));
        let sandbox_policy = sandbox_policy(config.sandbox.policy);
        Self {
            config,
            config_paths,
            workspace_root,
            data_home: None,
            provider_override: None,
            store_override: None,
            sandbox_policy,
            plugins: Vec::new(),
        }
    }

    /// Add plugins to load into skills, commands, hooks, and MCP.
    pub fn with_plugins(mut self, plugins: Vec<loom_plugin::Plugin>) -> Self {
        self.plugins.extend(plugins);
        self
    }

    pub fn with_provider(mut self, provider: Arc<dyn LlmProvider>) -> Self {
        self.provider_override = Some(provider);
        self
    }

    pub fn with_session_store(mut self, store: SessionStore) -> Self {
        self.store_override = Some(store);
        self
    }

    pub fn with_sandbox_policy(mut self, policy: SandboxPolicy) -> Self {
        self.sandbox_policy = policy;
        self
    }

    /// Override the user data directory, mainly for tests and isolated installs.
    pub fn with_data_home(mut self, data_home: Option<PathBuf>) -> Self {
        self.data_home = data_home;
        self
    }

    /// Load global and project skills. Project skills override global ones with the same name.
    pub fn skills_index(&self) -> Result<Arc<SkillIndex>> {
        let mut roots = Vec::new();
        if let Some(home) = self.data_home.as_deref() {
            roots.push(SkillRoot::global(home.join("skills")));
        }
        for plugin in &self.plugins {
            if let Some(root) = plugin.skill_root() {
                roots.push(root);
            }
        }
        roots.push(SkillRoot::project(
            self.workspace_root.join(".loom").join("skills"),
        ));
        let index = SkillIndex::load(&roots)
            .map_err(|error| LoomError::Config(format!("could not load skills: {error}")))?;
        Ok(Arc::new(index))
    }

    /// Load global and project slash commands. Project commands override global ones.
    pub fn command_index(&self) -> Result<Arc<CommandIndex>> {
        let mut roots = Vec::new();
        if let Some(home) = self.data_home.as_deref() {
            roots.push(CommandRoot::global(home.join("commands")));
        }
        for plugin in &self.plugins {
            if let Some(root) = plugin.command_root() {
                roots.push(root);
            }
        }
        roots.push(CommandRoot::project(
            self.workspace_root.join(".loom").join("commands"),
        ));
        let index = CommandIndex::load(&roots).map_err(|error| {
            LoomError::Config(format!("could not load slash commands: {error}"))
        })?;
        Ok(Arc::new(index))
    }

    /// Direktori data pengguna (`LOOM_HOME`), bila dapat ditentukan.
    pub fn data_home(&self) -> Option<&Path> {
        self.data_home.as_deref()
    }

    /// Configurasi server MCP berdasarkan nama, untuk perintah seperti login.
    pub fn mcp_server(&self, name: &str) -> Option<&loom_config::McpServerConfig> {
        self.config.mcp.servers.get(name)
    }

    /// Daftar tool yang sudah terdaftar, termasuk custom tool dari konfigurasi.
    pub fn tool_registry(&self) -> Result<Arc<ToolRegistry>> {
        let skills = self.skills_index()?;
        Ok(Arc::new(Self::register_custom_tools(
            ToolRegistry::with_skills(skills)?,
            &self.config.custom_tools.tools,
        )?))
    }

    /// Tambahkan custom tool ke registry yang sudah ada; nama harus unik.
    pub fn register_custom_tools(
        registry: ToolRegistry,
        tools: &[loom_config::CustomToolConfig],
    ) -> Result<ToolRegistry> {
        let mut registry = registry;
        for config in tools {
            let tool = loom_custom_tools::CustomTool::new(
                &config.name,
                &config.description,
                &config.command,
                &config.input_schema,
            )
            .map_err(|error| {
                LoomError::Config(format!("custom tool '{}': {error}", config.name))
            })?;
            registry.register(tool).map_err(|error| {
                LoomError::Config(format!("custom tool '{}': {error}", config.name))
            })?;
        }
        Ok(registry)
    }

    pub fn config_summary(&self) -> ConfigSummary {
        ConfigSummary {
            version: self.config.version,
            active_profile: self.config.active_profile.clone(),
            active_model: self.config.active_model.clone(),
            active_provider: self.config.active_provider.clone(),
            providers: self.config.providers.keys().cloned().collect(),
            models: self.config.models.keys().cloned().collect(),
            global_config: display_path(self.config_paths.global_config.as_deref()),
            project_config: display_path(self.config_paths.project_config.as_deref()),
            dotenv: display_path(self.config_paths.dotenv.as_deref()),
            sandbox_policy: sandbox_setting_label(self.config.sandbox.policy).into(),
            mcp_servers: self
                .config
                .mcp
                .servers
                .iter()
                .map(|(name, server)| {
                    if server.enabled {
                        name.clone()
                    } else {
                        format!("{name} (disabled)")
                    }
                })
                .collect(),
            custom_tools: self
                .config
                .custom_tools
                .tools
                .iter()
                .map(|tool| tool.name.clone())
                .collect(),
        }
    }

    /// Return credential status without ever reading or printing the values.
    pub fn auth_status(&self) -> Vec<AuthStatus> {
        let mut statuses = self
            .config
            .providers
            .iter()
            .map(|(id, provider)| AuthStatus {
                provider: id.clone(),
                active: self.config.active_provider.as_deref() == Some(id),
                api_key_env: provider.api_key_env.clone(),
                configured: provider.api_key().is_some(),
                optional: id == "ollama",
            })
            .collect::<Vec<_>>();
        if let Some(active) = self.config.active_provider.as_ref() {
            if !self.config.providers.contains_key(active) {
                statuses.push(AuthStatus {
                    provider: active.clone(),
                    active: true,
                    api_key_env: None,
                    configured: false,
                    optional: active == "ollama",
                });
            }
        }
        statuses
    }

    pub fn doctor_report(&self) -> Vec<DoctorCheck> {
        let mut checks = vec![DoctorCheck {
            name: "workspace".into(),
            status: if self.workspace_root.is_dir() {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            detail: self.workspace_root.display().to_string(),
        }];

        let summary = self.config_summary();
        checks.push(self.checkpoint_doctor_check());
        let model_value = summary.active_model.clone();
        let model_status = match model_value.as_deref() {
            Some(id) if self.config.models.contains_key(id) => CheckStatus::Pass,
            Some(_) => CheckStatus::Fail,
            None => CheckStatus::Warning,
        };
        checks.push(DoctorCheck {
            name: "model".into(),
            status: model_status,
            detail: model_value
                .unwrap_or_else(|| "not selected; set default_model or LOOM_MODEL".into()),
        });
        let provider_value = summary.active_provider.clone();
        let provider_status = match provider_value.as_deref() {
            Some(id) if self.provider_configured(id) => CheckStatus::Pass,
            Some(_) => CheckStatus::Fail,
            None => CheckStatus::Warning,
        };
        checks.push(DoctorCheck {
            name: "provider".into(),
            status: provider_status,
            detail: provider_value
                .unwrap_or_else(|| "not selected; set the model provider or LOOM_PROVIDER".into()),
        });
        checks.push(DoctorCheck {
            name: "secret scanner".into(),
            status: CheckStatus::Pass,
            detail: "common token and private key patterns are checked before requests are sent; this does not guarantee detection of every secret".into(),
        });

        match Os::current() {
            Some(Os::Linux) => checks.push(DoctorCheck {
                name: "sandbox".into(),
                status: CheckStatus::Pass,
                detail: "Landlock will be applied when the shell tool runs; the kernel may reject it if the ABI is insufficient".into(),
            }),
            Some(Os::Macos) => checks.push(DoctorCheck {
                name: "sandbox".into(),
                status: CheckStatus::Warning,
                detail: "Seatbelt uses deprecated sandbox-exec; the launcher is checked when the shell runs".into(),
            }),
            Some(Os::Windows) => checks.push(DoctorCheck {
                name: "sandbox".into(),
                status: CheckStatus::Warning,
                detail: "path policy and shell approval; OS-level filesystem isolation is not yet available".into(),
            }),
            None => checks.push(DoctorCheck {
                name: "sandbox".into(),
                status: CheckStatus::Fail,
                detail: "this operating system is not supported".into(),
            }),
        }

        checks.extend(mcp_doctor_checks(&self.config, &self.workspace_root));

        let active_auth = self.auth_status().into_iter().find(|status| status.active);
        let (status, detail) = match active_auth {
            Some(auth) if auth.configured => (
                CheckStatus::Pass,
                format!(
                    "credentials are available through {}",
                    auth.api_key_env.unwrap_or_default()
                ),
            ),
            Some(auth) if auth.optional => (
                CheckStatus::Pass,
                "local provider does not require an API key".into(),
            ),
            Some(auth) => (
                CheckStatus::Warning,
                auth.api_key_env
                    .map(|name| format!("set {name} in the environment or .env"))
                    .unwrap_or_else(|| "api_key_env is not configured".into()),
            ),
            None => (
                CheckStatus::Warning,
                "select a provider and set credentials before running the agent".into(),
            ),
        };
        checks.push(DoctorCheck {
            name: "auth".into(),
            status,
            detail,
        });

        let (store_status, store_detail) = match self.data_home.as_deref() {
            Some(path) if path.is_dir() => (
                CheckStatus::Pass,
                path.join("sessions.sqlite3").display().to_string(),
            ),
            Some(path) if !path.exists() => (
                CheckStatus::Warning,
                format!("{} will be created when Loom starts", path.display()),
            ),
            Some(path) => (
                CheckStatus::Fail,
                format!("{} is not a valid data directory", path.display()),
            ),
            None => (
                CheckStatus::Fail,
                "home directory not found; set LOOM_HOME".into(),
            ),
        };
        checks.push(DoctorCheck {
            name: "session data directory".into(),
            status: store_status,
            detail: store_detail,
        });
        checks
    }

    fn checkpoint_doctor_check(&self) -> DoctorCheck {
        let Some(home) = self.data_home.as_deref() else {
            return DoctorCheck {
                name: "checkpoint".into(),
                status: CheckStatus::Warning,
                detail: "checkpoints are disabled; set LOOM_HOME or HOME".into(),
            };
        };
        if !git_available() {
            return DoctorCheck {
                name: "checkpoint".into(),
                status: CheckStatus::Fail,
                detail: "git executable not found; install git to use checkpoints".into(),
            };
        }
        let root = home
            .join("checkpoints")
            .join(workspace_id(&self.workspace_root));
        let detail = if root.join("repo/HEAD").exists() {
            format!("shadow repository at {}", root.display())
        } else {
            format!("will be created at {}", root.display())
        };
        DoctorCheck {
            name: "checkpoint".into(),
            status: CheckStatus::Pass,
            detail,
        }
    }

    fn provider_configured(&self, id: &str) -> bool {
        self.config.providers.get(id).is_some_and(|provider| {
            matches!(id, "anthropic" | "openai" | "ollama")
                || (id == "openai-compatible" && provider.base_url.is_some())
                || provider.base_url.is_some()
        })
    }

    pub fn build(self) -> Result<Core> {
        let doctor_report = self.doctor_report();
        let workspace_root = fs::canonicalize(&self.workspace_root).map_err(|error| {
            LoomError::Config(format!(
                "workspace {} could not be opened: {error}",
                self.workspace_root.display()
            ))
        })?;
        if !workspace_root.is_dir() {
            return Err(LoomError::Config(
                "workspace path is not a directory".into(),
            ));
        }
        let data_home = self.data_home.clone();
        let (checkpoint, checkpoint_error) = match data_home.as_deref() {
            Some(home) => match CheckpointStore::open(&workspace_root, home) {
                Ok(store) => (Some(Arc::new(store)), None),
                Err(error) => (None, Some(error.to_string())),
            },
            None => (None, None),
        };

        let model_id = self
            .config
            .active_model
            .as_deref()
            .ok_or_else(|| LoomError::Config("no model selected; run `loom config`".into()))?;
        let model = Catalog::from_config(&self.config)
            .get(model_id)
            .cloned()
            .ok_or_else(|| {
                LoomError::Config(format!(
                    "active model '{model_id}' is not registered in the configuration"
                ))
            })?;
        let provider_id = self
            .config
            .active_provider
            .as_deref()
            .unwrap_or(&model.provider);
        if provider_id != model.provider {
            return Err(LoomError::Config(format!(
                "active provider '{provider_id}' does not match model '{}'",
                model.id
            )));
        }
        let skills = self.skills_index()?;
        let commands = self.command_index()?;
        let mut hook_configs = self.config.hooks.clone();
        for plugin in &self.plugins {
            hook_configs.extend(loom_plugin::hook_bridge::bridge(plugin));
        }
        let hooks = if let Some(checkpoint) = &checkpoint {
            let inner = if hook_configs.is_empty() {
                None
            } else {
                let runner = HookRunner::new(hook_configs)?;
                Some(Arc::new(CoreHookObserver::new(Arc::new(runner))) as Arc<dyn HookObserver>)
            };
            Some(Arc::new(CheckpointObserver {
                checkpoint: Arc::clone(checkpoint),
                inner,
            }) as Arc<dyn HookObserver>)
        } else if hook_configs.is_empty() {
            None
        } else {
            let runner = HookRunner::new(hook_configs)?;
            Some(Arc::new(CoreHookObserver::new(Arc::new(runner))) as Arc<dyn HookObserver>)
        };
        let mut registry = Self::register_custom_tools(
            ToolRegistry::with_skills(Arc::clone(&skills))?,
            &self.config.custom_tools.tools,
        )?;
        if let Some(checkpoint) = &checkpoint {
            registry.register(CheckpointTool::new(StoreCheckpointApi(Arc::clone(
                checkpoint,
            ))))?;
        }
        let tools = Arc::new(registry);
        let provider = match self.provider_override {
            Some(provider) => provider,
            None => build_provider(&self.config, provider_id)?,
        };
        let mut providers = ProviderRegistry::new();
        providers.register(provider_id, provider)?;
        let provider = providers.for_model(&model)?;
        let guard = Arc::new(SecretRequestGuard {
            scanner: SecretScanner::new()?,
        });
        let oauth_root = self.data_home.as_deref().map(|home| home.join("mcp-oauth"));
        let store = match self.store_override {
            Some(store) => store,
            None => {
                let home = self.data_home.ok_or_else(|| {
                    LoomError::Config("data directory not found; set LOOM_HOME or HOME".into())
                })?;
                fs::create_dir_all(&home).map_err(|error| {
                    LoomError::Config(format!(
                        "data directory {} could not be created: {error}",
                        home.display()
                    ))
                })?;
                SessionStore::open(home.join("sessions.sqlite3")).map_err(session_error)?
            }
        };

        let tui_config = self.config.tui.clone();
        let mut mcp_settings = self.config.mcp.clone();
        for plugin in &self.plugins {
            for (name, server) in plugin.mcp_servers() {
                mcp_settings.servers.insert(name.clone(), server.clone());
            }
        }
        let mcp: Arc<dyn McpProvider> = Arc::new(McpManager::new(
            mcp_settings,
            workspace_root.clone(),
            self.sandbox_policy,
            oauth_root,
        ));
        Ok(Core {
            file_index: Arc::new(FileIndex::new(workspace_root.clone())),
            workspace_root,
            model,
            provider,
            tools,
            skills,
            commands,
            hooks,
            store: Arc::new(Mutex::new(store)),
            guard,
            sandbox_policy: self.sandbox_policy,
            mcp,
            tui_config,
            config: self.config,
            clipboard: Mutex::new(NativeClipboard::new()),
            doctor_report,
            checkpoint,
            checkpoint_error,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigSummary {
    pub version: u32,
    pub active_profile: Option<String>,
    pub active_model: Option<String>,
    pub active_provider: Option<String>,
    pub providers: Vec<String>,
    pub models: Vec<String>,
    pub global_config: Option<String>,
    pub project_config: Option<String>,
    pub dotenv: Option<String>,
    pub sandbox_policy: String,
    pub mcp_servers: Vec<String>,
    pub custom_tools: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthStatus {
    pub provider: String,
    pub active: bool,
    pub api_key_env: Option<String>,
    pub configured: bool,
    pub optional: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warning,
    Fail,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoctorCheck {
    pub name: String,
    pub status: CheckStatus,
    pub detail: String,
}

struct SecretRequestGuard {
    scanner: SecretScanner,
}

#[async_trait]
impl OutboundRequestGuard for SecretRequestGuard {
    async fn sanitize(&self, request: ChatRequest) -> Result<ChatRequest> {
        let is_user_input =
            request.messages.len() == 1 && request.messages[0].role == loom_protocol::Role::User;
        if request
            .messages
            .iter()
            .any(|message| self.scanner.message_contains_secret(message))
        {
            let message = if is_user_input {
                "input was blocked because a credential pattern was detected and was not stored"
            } else {
                "request was blocked because a credential pattern was detected; remove the secret from the prompt or file"
            };
            return Err(LoomError::Provider(message.into()));
        }
        Ok(request)
    }
}

fn build_provider(config: &Config, provider_id: &str) -> Result<Arc<dyn LlmProvider>> {
    let provider_config = config.providers.get(provider_id).ok_or_else(|| {
        LoomError::Config(format!(
            "provider '{provider_id}' was not found in the [providers] table"
        ))
    })?;
    let api_key = provider_config.api_key().map(str::to_owned);
    match provider_id {
        "anthropic" => {
            let api_key = api_key.ok_or_else(|| {
                LoomError::Config(format!(
                    "Anthropic API key is unavailable; set {}",
                    provider_config
                        .api_key_env
                        .as_deref()
                        .unwrap_or("ANTHROPIC_API_KEY")
                ))
            })?;
            let mut provider = AnthropicProvider::new(api_key)?;
            if let Some(base_url) = provider_config.base_url.as_deref() {
                provider = provider.with_endpoint(anthropic_endpoint(base_url));
            }
            Ok(Arc::new(provider))
        }
        "openai" => {
            let mut provider = OpenAiProvider::new(api_key)?;
            if let Some(base_url) = provider_config.base_url.as_deref() {
                provider = provider.with_endpoint(base_url);
            }
            Ok(Arc::new(provider))
        }
        "ollama" => {
            let endpoint = provider_config
                .base_url
                .as_deref()
                .unwrap_or("http://localhost:11434/v1");
            Ok(Arc::new(
                OpenAiProvider::new(api_key)?.with_endpoint(endpoint),
            ))
        }
        "openai-compatible" => {
            let base_url = provider_config.base_url.as_deref().ok_or_else(|| {
                LoomError::Config("provider 'openai-compatible' must have base_url".into())
            })?;
            Ok(Arc::new(
                OpenAiProvider::new(api_key)?.with_endpoint(base_url),
            ))
        }
        _ => {
            let base_url = provider_config.base_url.as_deref().ok_or_else(|| {
                LoomError::Config(format!(
                    "OpenAI-compatible provider '{provider_id}' must have base_url"
                ))
            })?;
            Ok(Arc::new(
                OpenAiProvider::new(api_key)?.with_endpoint(base_url),
            ))
        }
    }
}

fn anthropic_endpoint(base_url: &str) -> String {
    let base_url = base_url.trim_end_matches('/');
    if base_url.ends_with("/v1/messages") {
        base_url.to_owned()
    } else if base_url.ends_with("/v1") {
        format!("{base_url}/messages")
    } else {
        format!("{base_url}/v1/messages")
    }
}

fn display_path(path: Option<&Path>) -> Option<String> {
    path.map(|path| path.display().to_string())
}

fn save_copy_to_directory(directory: &Path, text: &str) -> Result<PathBuf> {
    for _ in 0..100 {
        let sequence = NEXT_COPY_ID.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("loom-copy-{sequence}.txt"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(error) = file.write_all(text.as_bytes()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(LoomError::Internal(format!(
                        "could not save response to {}: {error}",
                        path.display()
                    )));
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(LoomError::Internal(format!(
                    "could not save response in the workspace: {error}"
                )));
            }
        }
    }
    Err(LoomError::Internal(
        "could not allocate a unique response filename".into(),
    ))
}

fn should_prepare_attachment(path: &Path) -> bool {
    !matches!(
        detect(path),
        AttachmentKind::Text | AttachmentKind::Unsupported
    )
}

fn map_prepared_attachment(prepared: PreparedAttachment, supports_pdf: bool) -> Attachment {
    match prepared {
        PreparedAttachment::Image { mime, data } => Attachment::Image { mime, data },
        PreparedAttachment::Pdf {
            mime,
            filename,
            data,
            extracted_text,
        } => {
            if supports_pdf {
                Attachment::Document {
                    mime,
                    filename,
                    data,
                }
            } else {
                Attachment::Text {
                    filename,
                    content: extracted_text,
                }
            }
        }
        PreparedAttachment::Text { filename, content } => Attachment::Text { filename, content },
        PreparedAttachment::Reference { path } => Attachment::File { path },
    }
}

fn session_error(error: SessionError) -> LoomError {
    LoomError::Internal(format!("session store: {error}"))
}

fn next_session_id() -> Result<String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| LoomError::Internal(format!("system clock is invalid: {error}")))?
        .as_nanos();
    let sequence = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    Ok(format!("{}-{timestamp}-{sequence}", std::process::id()))
}

struct CoreHookObserver {
    runner: Arc<HookRunner>,
}

impl CoreHookObserver {
    fn new(runner: Arc<HookRunner>) -> Self {
        Self { runner }
    }
}

#[async_trait]
impl HookObserver for CoreHookObserver {
    async fn dispatch(
        &self,
        request: &HookRequest<'_>,
        cancel: &CancellationToken,
    ) -> Result<HookOutcome> {
        let event = loom_config::HookEvent::parse(request.event).ok_or_else(|| {
            LoomError::Internal(format!("unknown hook event '{}'", request.event))
        })?;
        let mut input =
            loom_hooks::HookInput::new(event, request.session_id).with_turn_id(request.turn_id);
        if let Some(tool) = request.tool {
            input = input.with_tool(tool);
        }
        if let Some(arguments) = request.input {
            input = input.with_input(arguments.clone());
        }
        if let Some(result) = request.result {
            input = input.with_result(result, request.is_error.unwrap_or(false));
        }
        if let Some(message) = request.message {
            input = input.with_message(message);
        }
        let report = self.runner.dispatch(&input, cancel).await?;
        Ok(HookOutcome {
            denial: report.denial,
            failures: report.failures,
        })
    }
}

struct CheckpointObserver {
    checkpoint: Arc<CheckpointStore>,
    inner: Option<Arc<dyn HookObserver>>,
}

#[async_trait]
impl HookObserver for CheckpointObserver {
    async fn dispatch(
        &self,
        request: &HookRequest<'_>,
        cancel: &CancellationToken,
    ) -> Result<HookOutcome> {
        if request.event == "before_tool"
            && request.tool.is_some_and(|tool| !is_read_only_tool(tool))
            && !cancel.is_cancelled()
        {
            let checkpoint = Arc::clone(&self.checkpoint);
            let tool = request.tool.unwrap_or("checkpoint").to_owned();
            let token = cancel.clone();
            let snapshot = tokio::task::spawn_blocking(move || {
                if token.is_cancelled() {
                    return Err(LoomError::Cancelled);
                }
                checkpoint.snapshot(&format!("before {tool}"))
            })
            .await;
            match snapshot {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => return Err(error),
                Err(error) => {
                    return Err(LoomError::Internal(format!(
                        "checkpoint: snapshot task failed: {error}"
                    )))
                }
            }
        }
        match &self.inner {
            Some(inner) => inner.dispatch(request, cancel).await,
            None => Ok(HookOutcome::default()),
        }
    }
}

fn is_read_only_tool(tool: &str) -> bool {
    matches!(
        tool,
        "read"
            | "grep"
            | "glob"
            | "skill"
            | "web_search"
            | "web_fetch"
            | "lsp_diagnostics"
            | "checkpoint"
    )
}

struct StoreCheckpointApi(Arc<CheckpointStore>);

impl CheckpointApi for StoreCheckpointApi {
    fn save(&self, message: &str) -> Result<Option<CheckpointInfo>> {
        self.0
            .snapshot(message)
            .map(|checkpoint| checkpoint.map(checkpoint_info))
    }

    fn list(&self, limit: usize) -> Result<Vec<CheckpointInfo>> {
        self.0
            .list(limit)
            .map(|checkpoints| checkpoints.into_iter().map(checkpoint_info).collect())
    }

    fn undo(&self) -> Result<CheckpointInfo> {
        self.0.undo().map(checkpoint_info)
    }

    fn rewind(&self, target: &str) -> Result<CheckpointInfo> {
        self.0.rewind(target).map(checkpoint_info)
    }
}

fn checkpoint_info(checkpoint: loom_checkpoint::Checkpoint) -> CheckpointInfo {
    CheckpointInfo {
        id: checkpoint.id,
        short_id: checkpoint.short_id,
        message: checkpoint.message,
        created_at: checkpoint.created_at,
    }
}

fn git_available() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "loom-core-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_skill(root: &Path, name: &str, description: &str) {
        let directory = root.join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n\nBody.\n"),
        )
        .unwrap();
    }

    #[test]
    fn builder_registers_custom_tools() {
        let root = TestDir::new();
        let mut config = Config::default();
        config
            .custom_tools
            .tools
            .push(loom_config::CustomToolConfig {
                name: "deploy".into(),
                description: "Deploy an environment".into(),
                command: "./deploy.sh {env}".into(),
                input_schema:
                    r#"{"type":"object","properties":{"env":{"type":"string"}},"required":["env"]}"#
                        .into(),
            });
        let builder = CoreBuilder::from_config(config, root.path());
        let registry = builder.tool_registry().unwrap();
        let definitions: Vec<_> = registry
            .definitions()
            .into_iter()
            .filter(|definition| definition.name == "deploy")
            .collect();
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions[0].description, "Deploy an environment");
        assert_eq!(
            definitions[0]
                .input_schema
                .get("type")
                .and_then(|value| value.as_str()),
            Some("object")
        );
    }

    #[test]
    fn normalizes_anthropic_base_urls_without_duplicate_paths() {
        assert_eq!(
            anthropic_endpoint("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            anthropic_endpoint("https://proxy.example/v1/"),
            "https://proxy.example/v1/messages"
        );
        assert_eq!(
            anthropic_endpoint("https://proxy.example/v1/messages/"),
            "https://proxy.example/v1/messages"
        );
    }

    #[test]
    fn config_provider_factory_uses_local_ollama_without_api_key() {
        static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "loom-core-provider-test-{}-{}",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let config_path = directory.join("loom.toml");
        fs::write(
            &config_path,
            r#"
version = 1
default_model = "local-model"

[providers.ollama]

[models.local-model]
provider = "ollama"
"#,
        )
        .unwrap();
        let paths = ConfigPaths::from_roots(None, Some(&directory));
        let config = ConfigLoader::new(paths)
            .load_with_env(&Environment::new())
            .unwrap();
        let provider = build_provider(&config, "ollama").unwrap();

        assert_eq!(provider.name(), "openai-compatible");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn only_prepares_mentions_needing_conversion() {
        assert!(should_prepare_attachment(Path::new("photo.png")));
        assert!(should_prepare_attachment(Path::new("report.pdf")));
        assert!(should_prepare_attachment(Path::new("budget.xlsx")));
        assert!(should_prepare_attachment(Path::new("data.csv")));
        assert!(!should_prepare_attachment(Path::new("src/main.rs")));
        assert!(!should_prepare_attachment(Path::new("archive.bin")));
    }

    #[test]
    fn maps_prepared_pdf_to_document_or_extracted_text() {
        let pdf = || PreparedAttachment::Pdf {
            mime: "application/pdf".into(),
            filename: "report.pdf".into(),
            data: vec![1, 2],
            extracted_text: "hello".into(),
        };
        assert_eq!(
            map_prepared_attachment(pdf(), true),
            Attachment::Document {
                mime: "application/pdf".into(),
                filename: "report.pdf".into(),
                data: vec![1, 2],
            }
        );
        assert_eq!(
            map_prepared_attachment(pdf(), false),
            Attachment::Text {
                filename: "report.pdf".into(),
                content: "hello".into(),
            }
        );
        assert_eq!(
            map_prepared_attachment(
                PreparedAttachment::Reference {
                    path: PathBuf::from("archive.bin"),
                },
                true,
            ),
            Attachment::File {
                path: PathBuf::from("archive.bin"),
            }
        );
    }

    #[test]
    fn saves_copied_text_inside_workspace_without_overwriting() {
        let directory =
            std::env::temp_dir().join(format!("loom-core-copy-test-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let first = save_copy_to_directory(&directory, "response").unwrap();
        let second = save_copy_to_directory(&directory, "another response").unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read_to_string(first).unwrap(), "response");
        assert_eq!(fs::read_to_string(second).unwrap(), "another response");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn config_summary_lists_sandbox_policy_and_mcp_servers() {
        use loom_config::McpServerConfig;

        let mut config = Config::default();
        config.sandbox.policy = SandboxSetting::ReadOnly;
        config.mcp.servers.insert("fs".into(), {
            let mut server = McpServerConfig::default();
            server.command = Some("server".into());
            server
        });
        config.mcp.servers.insert("off".into(), {
            let mut server = McpServerConfig::default();
            server.enabled = false;
            server
        });
        let summary = CoreBuilder::from_config(config, "/tmp").config_summary();
        assert_eq!(summary.sandbox_policy, "read-only");
        assert!(summary.mcp_servers.contains(&"fs".to_string()));
        assert!(summary.mcp_servers.contains(&"off (disabled)".to_string()));
    }

    #[test]
    fn builder_passes_the_configured_sandbox_policy() {
        let mut config = Config::default();
        config.sandbox.policy = SandboxSetting::ReadOnly;
        let builder = CoreBuilder::from_config(config, "/tmp");
        assert_eq!(builder.sandbox_policy, SandboxPolicy::ReadOnly);
    }

    #[test]
    fn builder_exposes_mcp_login_inputs() {
        let mut config = Config::default();
        config.mcp.servers.insert("remote".into(), {
            let mut server = loom_config::McpServerConfig::default();
            server.url = Some("https://mcp.example.com/mcp".into());
            server
        });
        let builder = CoreBuilder::from_config(config, ".");
        assert!(builder.mcp_server("remote").is_some());
        assert!(builder.mcp_server("missing").is_none());
        assert!(builder.data_home().is_none());
    }

    #[test]
    fn skills_index_combines_global_and_project_roots_with_project_precedence() {
        let temp = TestDir::new();
        let global = temp.path().join("home/skills");
        let project = temp.path().join("project/.loom/skills");
        fs::create_dir_all(&global).unwrap();
        fs::create_dir_all(&project).unwrap();
        write_skill(&global, "dup", "Global description.");
        write_skill(&project, "dup", "Project description.");
        write_skill(&project, "local", "Local description.");

        let builder = CoreBuilder::from_config(Config::default(), temp.path().join("project"))
            .with_data_home(Some(temp.path().join("home")));
        let index = builder.skills_index().unwrap();

        assert_eq!(index.available_count(), 2);
        assert_eq!(
            index.get("dup").unwrap().description,
            "Project description."
        );
        assert_eq!(index.load_content("dup").unwrap(), "Body.");
        assert_eq!(
            index.get("local").unwrap().description,
            "Local description."
        );
        assert_eq!(index.load_content("local").unwrap(), "Body.");
    }

    #[test]
    fn doctor_reports_an_unresolvable_mcp_command_and_full_policy_warning() {
        use loom_config::McpServerConfig;

        let temp = std::env::temp_dir();
        let mut config = Config::default();
        config.sandbox.policy = SandboxSetting::Full;
        config.mcp.servers.insert("bad".into(), {
            let mut server = McpServerConfig::default();
            server.command = Some("loom-no-such-binary".into());
            server
        });
        let checks = mcp_doctor_checks(&config, &temp);
        assert!(checks.iter().any(|check| {
            check.name.contains("bad")
                && check.status == CheckStatus::Warning
                && check.detail.contains("loom-no-such-binary")
        }));
        assert!(checks.iter().any(|check| {
            check.name.contains("sandbox")
                && check.status == CheckStatus::Warning
                && check.detail.contains("full")
        }));
    }

    #[test]
    fn doctor_reports_http_transport_and_missing_tokens() {
        use loom_config::McpServerConfig;

        let temp = std::env::temp_dir();
        let mut config = Config::default();

        let mut remote = McpServerConfig::default();
        remote.url = Some("https://mcp.example.com/mcp".into());
        config.mcp.servers.insert("remote".into(), remote);

        let mut locked = McpServerConfig::default();
        locked.url = Some("https://mcp.example.com/mcp".into());
        locked.bearer_token_env = Some("LOOM_TEST_MCP_TOKEN".into());
        config.mcp.servers.insert("locked".into(), locked);

        let mut plain = McpServerConfig::default();
        plain.url = Some("http://192.0.2.10/mcp".into());
        plain = plain.with_bearer_token(Some("secret".into()));
        config.mcp.servers.insert("plain".into(), plain);

        let checks = mcp_doctor_checks(&config, &temp);
        assert!(checks
            .iter()
            .any(|check| { check.name == "mcp remote" && check.status == CheckStatus::Pass }));
        assert!(checks.iter().any(|check| {
            check.name == "mcp locked"
                && check.status == CheckStatus::Warning
                && check.detail.contains("LOOM_TEST_MCP_TOKEN")
        }));
        assert!(checks.iter().any(|check| {
            check.name == "mcp plain"
                && check.status == CheckStatus::Warning
                && check.detail.contains("plain http")
        }));
    }
}
