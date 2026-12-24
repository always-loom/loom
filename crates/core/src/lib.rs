//! Facade for assembling configuration, providers, tools, security, and agent sessions.

use async_trait::async_trait;
use nonius_agent::{
    AgentConfig, AgentRunner, HookObserver, HookOutcome, HookRequest, OutboundRequestGuard,
    SessionBudget, SharedSessionStore,
};
use nonius_attachments::{
    detect::{detect, AttachmentKind},
    limits::AttachmentLimits,
    path_resolver::resolve_mentions,
};
use nonius_checkpoint::{workspace_id, CheckpointStore};
use nonius_clipboard::{
    backend::{
        copy_with_fallback, paste_with_fallback, ClipboardContent, CopyOutcome, NativeClipboard,
    },
    image::encode_resized_png,
    osc52,
};
use nonius_commands::{expand_arguments, parse_invocation, CommandIndex, CommandRoot};
use nonius_config::{env::Environment, paths::ConfigPaths, Config, ConfigLoader, SandboxSetting};
use nonius_hooks::HookRunner;
use nonius_mcp::{McpManager, McpProvider};
use nonius_memory::{store::MemoryStore, writer::MemoryTool};
use nonius_platform::{
    dirs::{home_dir, nonius_home},
    os::Os,
};
use nonius_protocol::{attachment::Attachment, ChatRequest, NoniusError, Result};
use nonius_provider::{
    router::{ModelRoute, ModelRouter},
    LlmProvider,
};
use nonius_runtime::{spawn_session, CancellationToken, SessionHandle};
pub use nonius_sandbox::windows::run_worker as run_sandbox_worker;
use nonius_sandbox::SandboxPolicy;
pub use nonius_sandbox::{CommandDecision, ExecPolicy};
use nonius_security::{audit_log::AuditLog, budget::CostLimit, secrets::SecretScanner};
pub use nonius_session::{
    append_bounded_job_log, default_job_log_path, read_bounded_job_log, BackgroundJob, JobStatus,
    NewBackgroundJob, NewTask, Task, TaskStatus, MAX_JOB_LOG_BYTES,
};
use nonius_session::{NewSession, SessionError, SessionStore};
use nonius_skills::{SkillIndex, SkillRoot};
use nonius_tools::{
    checkpoint_tool::{CheckpointApi, CheckpointInfo, CheckpointTool},
    registry::ToolRegistry,
};
use nonius_workspace::file_index::FileIndex;

mod context_meter;
pub use context_meter::ContextMeter;
pub mod auto_checkpoint;
mod input;
mod invocables;
pub mod lsp_resilience;
pub mod mcp_health;
pub mod provider_setup;
pub mod repo_map_cache;
pub mod routing_stats;
mod session_transfer;
use provider_setup::{KeyStore, KeyringStore};
pub use session_transfer::ForkPoint;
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

pub use invocables::{Invocable, InvocableKind};
pub use nonius_agent::{AgentMode, DecisionMode};
pub use nonius_auth::{keyring as credentials, oauth as device_oauth};
pub use nonius_clipboard::input::{sanitize_paste, InputAction, InputNormalizer};
pub use nonius_clipboard::paste::PasteBuffer;
pub use nonius_clipboard::selection::{ScreenMap, Selection, TextPosition};
pub use nonius_commands::builtin::{BuiltinCommand, InputCommand};
pub use nonius_config::schema::json_schema as config_json_schema;
pub use nonius_config::{keybinds::SubmitKey, TuiConfig};

/// Return a non-intrusive migration hint if `target` is missing and legacy `~/.loom/config.toml` exists.
pub fn legacy_loom_config_notice(target: &Path, home: Option<&Path>) -> Option<String> {
    if target.exists() {
        return None;
    }
    let legacy = home?.join(".loom").join("config.toml");
    if legacy.is_file() {
        Some(format!(
            "Found legacy config at {} — migrate settings manually to {} (legacy file is untouched).",
            legacy.display(),
            target.display()
        ))
    } else {
        None
    }
}

/// Ensure the global `~/.nonius/config.toml` (respecting `NONIUS_HOME`) exists.
///
/// Returns an optional single-line status notice when the file was created,
/// when a legacy `~/.loom/config.toml` is detected, or when creation failed
/// (never panics or fails startup).
pub fn ensure_default_global_config_with_notice() -> Option<String> {
    let environment: Environment = std::env::vars().collect();
    let paths = ConfigPaths::discover(&environment, None).ok()?;
    let path = paths.global_config?;
    let home = Os::current().and_then(|os| home_dir(os, &environment));
    let legacy = legacy_loom_config_notice(&path, home.as_deref());
    let created = match nonius_config::ensure_default_global_config(&path) {
        Ok(true) => Some(format!(
            "Created default config at {} — run `nonius setup` or edit it to add a provider.",
            path.display()
        )),
        Ok(false) => None,
        Err(error) => Some(format!(
            "warning: could not create default config at {}: {error}",
            path.display()
        )),
    };
    match (legacy, created) {
        (Some(legacy), Some(created)) => Some(format!("{created}\n{legacy}")),
        (Some(legacy), None) => Some(legacy),
        (None, Some(created)) => Some(created),
        (None, None) => None,
    }
}

/// Validate a global `config.toml` file for `/doctor` reporting.
pub fn validate_global_config_file(path: Option<&Path>) -> DoctorCheck {
    let Some(path) = path else {
        return DoctorCheck {
            name: "config file".into(),
            status: CheckStatus::Warning,
            detail: "global config directory could not be determined".into(),
        };
    };
    if !path.exists() {
        return DoctorCheck {
            name: "config file".into(),
            status: CheckStatus::Warning,
            detail: format!(
                "{} not found — run `nonius setup` or edit it to add a provider",
                path.display()
            ),
        };
    }
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) => {
            return DoctorCheck {
                name: "config file".into(),
                status: CheckStatus::Fail,
                detail: format!("could not read {}: {error}", path.display()),
            };
        }
    };
    let loader = ConfigLoader::new(ConfigPaths::from_roots(path.parent(), None));
    match loader.load_with_overrides(Some(&raw), None, &Environment::new()) {
        Ok(_) => DoctorCheck {
            name: "config file".into(),
            status: CheckStatus::Pass,
            detail: format!("{} (valid TOML)", path.display()),
        },
        Err(error) => DoctorCheck {
            name: "config file".into(),
            status: CheckStatus::Fail,
            detail: format!("invalid config in {}: {error}", path.display()),
        },
    }
}
pub use nonius_git as git;
pub use nonius_lsp as lsp;
pub use nonius_memory::store::MemoryNote;
pub use nonius_session::SessionCost;
pub use nonius_workspace::root::nearest_project as workspace_root_for;
pub use provider_setup::{
    AddProviderOutcome, AddProviderRequest, Credential, DiscoveredModel, DiscoveryTarget,
    KeySource, ModelMetadata, Preset, ProviderChoice, PRESETS,
};

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(0);
static NEXT_COPY_ID: AtomicU64 = AtomicU64::new(0);

/// Core components ready to create agent sessions.
pub struct Core {
    workspace_root: PathBuf,
    data_home: Option<PathBuf>,
    local_path_trust: bool,
    router: ModelRouter,
    config: Config,
    config_paths: ConfigPaths,
    provider_override: Option<Arc<dyn LlmProvider>>,
    environment: Environment,
    key_store: Arc<dyn KeyStore>,
    tools: Arc<ToolRegistry>,
    skills: Arc<SkillIndex>,
    plugin_prompt_catalog: Vec<String>,
    commands: Arc<CommandIndex>,
    hooks: Option<Arc<dyn HookObserver>>,
    plugin_hooks: Vec<nonius_config::HookConfig>,
    plugin_mcp_servers: Vec<(String, nonius_config::McpServerConfig)>,
    store: SharedSessionStore,
    memory: Option<MemoryStore>,
    guard: Arc<dyn OutboundRequestGuard>,
    audit_log: Option<AuditLog>,
    budget: Option<SessionBudget>,
    sandbox_policy: SandboxPolicy,
    mcp: Arc<dyn McpProvider>,
    file_index: Arc<FileIndex>,
    tui_config: TuiConfig,
    clipboard: Mutex<NativeClipboard>,
    doctor_report: Vec<DoctorCheck>,
    checkpoint: Option<Arc<CheckpointStore>>,
    checkpoint_error: Option<String>,
    provider_configured: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipboardPaste {
    Text(String),
    Image(Vec<u8>),
    Files { text: String, paths: Vec<PathBuf> },
}

/// A metadata-only view of one directory for the TUI picker.
pub struct DirectoryListing {
    pub directory: PathBuf,
    pub parent: Option<PathBuf>,
    pub children: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct ModelChoice {
    pub id: String,
    pub provider: Option<String>,
    pub images: bool,
    pub pdf: bool,
    pub tools: bool,
    pub context_window: u32,
}

impl From<&str> for ModelChoice {
    fn from(id: &str) -> Self {
        Self {
            id: id.into(),
            provider: None,
            images: false,
            pdf: false,
            tools: false,
            context_window: 0,
        }
    }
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
    pub messages: Vec<nonius_protocol::Message>,
}

/// Runtime session used by the REPL and one-shot execution.
pub struct CoreSession {
    session_id: String,
    route: ModelRoute,
    handle: SessionHandle,
    mode: tokio::sync::watch::Sender<AgentMode>,
    decision_mode: tokio::sync::watch::Sender<DecisionMode>,
}

impl CoreSession {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn model_id(&self) -> &str {
        &self.route.model.id
    }

    pub fn model_supports_images(&self) -> bool {
        self.route.capabilities().images
    }

    pub fn handle(&self) -> &SessionHandle {
        &self.handle
    }

    pub fn mode(&self) -> AgentMode {
        *self.mode.borrow()
    }

    pub fn set_mode(&mut self, mode: AgentMode) {
        self.mode.send_replace(mode);
    }

    pub fn decision_mode(&self) -> DecisionMode {
        *self.decision_mode.borrow()
    }

    pub fn set_decision_mode(&self, mode: DecisionMode) {
        self.decision_mode.send_replace(mode);
    }
}

/// Default token budget for automatic LSP/fallback code context injection.
pub const DEFAULT_CODE_CONTEXT_TOKENS: usize = 512;

impl Core {
    pub fn mcp_servers(&self) -> Vec<(String, bool)> {
        self.config
            .mcp
            .servers
            .iter()
            .map(|(name, server)| (name.clone(), server.enabled))
            .collect()
    }

    pub fn mcp_server_health(&self) -> Vec<mcp_health::McpServerHealth> {
        self.config
            .mcp
            .servers
            .iter()
            .map(|(name, server)| mcp_health::McpServerHealth {
                name: name.clone(),
                state: if server.enabled {
                    mcp_health::McpConnState::Connected
                } else {
                    mcp_health::McpConnState::Disconnected
                },
                detail: None,
            })
            .collect()
    }

    pub fn mcp_tool_requires_approval(&self, tool_name: &str) -> bool {
        mcp_health::requires_permission_prompt(tool_name)
    }

    pub fn rank_repo_map_entries(
        &self,
        entries: &[repo_map_cache::RepoMapEntry],
        recently_touched: &[&str],
    ) -> Vec<repo_map_cache::RepoMapEntry> {
        repo_map_cache::rank_entries(entries, recently_touched)
    }

    pub fn filter_lsp_diagnostics(
        &self,
        diags: &[lsp_resilience::LspDiagnostic],
        touched_files: &[&str],
    ) -> Vec<lsp_resilience::LspDiagnostic> {
        lsp_resilience::filter_diagnostics_for_touched(diags, touched_files)
    }

    pub fn fallback_router_for_session(
        &self,
        models: Vec<String>,
    ) -> routing_stats::FallbackRouter {
        routing_stats::FallbackRouter::new(models)
    }

    pub fn installed_plugins(&self) -> Result<Vec<nonius_installer::InstalledPlugin>> {
        let home = self
            .data_home
            .as_deref()
            .ok_or_else(|| NoniusError::Config("plugin data directory is unavailable".into()))?;
        nonius_installer::installed(home)
    }

    pub fn memory_notes(&self) -> Result<Vec<MemoryNote>> {
        self.memory
            .as_ref()
            .ok_or_else(|| NoniusError::Config("memory is not configured".into()))?
            .list()
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn data_home(&self) -> Option<&Path> {
        self.data_home.as_deref()
    }

    pub fn browse_directories(&self, path: &Path, workspace: bool) -> Result<DirectoryListing> {
        let directory = path.canonicalize().map_err(|error| {
            NoniusError::Config(format!("Cannot open directory {}: {error}", path.display()))
        })?;
        let allowed = |path: &Path| workspace || path.starts_with(&self.workspace_root);
        if !allowed(&directory) {
            return Err(NoniusError::Config(
                "Directory is outside the current workspace.".into(),
            ));
        }
        let entries = fs::read_dir(&directory).map_err(|error| {
            NoniusError::Config(format!(
                "Cannot list directory {}: {error}",
                directory.display()
            ))
        })?;
        let mut children: Vec<_> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let target = path.canonicalize().ok()?;
                (target.is_dir() && allowed(&target)).then_some(path)
            })
            .collect();
        children.sort();
        let parent = directory
            .parent()
            .filter(|path| allowed(path))
            .map(Path::to_path_buf);
        Ok(DirectoryListing {
            directory,
            parent,
            children,
        })
    }

    pub fn directory_argument(&self, argument: &str) -> Result<PathBuf> {
        if argument.starts_with(['"', '\'']) {
            let (path, _) = nonius_platform::paths::parse_quoted_path(argument)
                .filter(|(_, rest)| rest.trim().is_empty())
                .ok_or_else(|| NoniusError::Config("Invalid quoted directory path.".into()))?;
            return Ok(path.into());
        }
        Ok(argument.into())
    }

    pub fn enable_local_path_trust(&mut self) {
        self.local_path_trust = true;
    }

    pub fn workspace_trust(&self) -> Option<nonius_permission::path_trust::PathTrust> {
        self.data_home.as_ref().map(|home| {
            nonius_permission::path_trust::PathTrust::new(home.join("trusted-workspaces"))
        })
    }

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
        nonius_clipboard::paste::resolve_pasted_files(text, &self.workspace_root, style)
            .and_then(|paths| self.format_path_mentions(&paths))
            .or_else(|| self.normalize_leading_file(text))
    }

    fn normalize_leading_file(&self, text: &str) -> Option<String> {
        let (path, rest) =
            nonius_clipboard::paste::resolve_leading_file(text, Os::current()?.path_style())?;
        let mention = self.format_file_mention(path.to_str()?);
        Some(format!("{mention}{rest}"))
    }

    fn format_path_mentions(&self, paths: &[PathBuf]) -> Option<String> {
        paths
            .iter()
            .map(|path| path.to_str().map(|path| self.format_file_mention(path)))
            .collect()
    }

    pub fn draft_file_mentions(&self, text: &str) -> Vec<PathBuf> {
        resolve_mentions(text, &self.workspace_root)
    }

    pub fn remove_draft_file(&self, text: &str, path: &Path) -> String {
        nonius_attachments::path_resolver::remove_file_mentions(text, &self.workspace_root, path)
    }

    pub fn tui_config(&self) -> &TuiConfig {
        &self.tui_config
    }

    pub fn model_supports_images(&self) -> bool {
        self.router.default_route().capabilities().images
    }

    /// Whether the active model and provider can accept inline document attachments (e.g. PDFs).
    pub fn model_supports_pdf(&self) -> bool {
        self.router.default_route().capabilities().pdf
    }

    /// Prepare `@path` mentions in `text` as attachments.
    ///
    /// Large or unreadable files are reported as warnings and skipped; the remaining mentions stay
    /// available to the agent as plain text so it can read them with a tool.
    pub fn prepare_mentions(&self, text: &str) -> (Vec<Attachment>, Vec<String>) {
        self.prepare_mentions_for_route(self.router.default_route(), text, &[])
    }

    pub fn prepare_session_mentions(
        &self,
        session: &CoreSession,
        text: &str,
        explicit_files: &[PathBuf],
    ) -> (Vec<Attachment>, Vec<String>) {
        self.prepare_mentions_for_route(&session.route, text, explicit_files)
    }

    fn prepare_mentions_for_route(
        &self,
        route: &ModelRoute,
        text: &str,
        explicit_files: &[PathBuf],
    ) -> (Vec<Attachment>, Vec<String>) {
        let capabilities = route.capabilities();
        let limits = AttachmentLimits::default();
        let mut attachments = Vec::new();
        let mut warnings = Vec::new();
        for path in resolve_mentions(text, &self.workspace_root) {
            if !path.starts_with(&self.workspace_root) {
                attachments.push(Attachment::File { path });
                continue;
            }
            if !should_prepare_attachment(&path) && !explicit_files.contains(&path) {
                continue;
            }
            match nonius_attachments::prepare_verified_file(path.clone(), &limits) {
                Ok(prepared) => {
                    let attachment = prepared.into_attachment(capabilities.pdf);
                    if matches!(attachment, Attachment::Image { .. }) && !capabilities.images {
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

    pub fn tui_doctor_report(&self) -> Vec<DoctorCheck> {
        self.tui_doctor_with_image_support(self.model_supports_images())
    }

    pub fn tui_session_doctor_report(&self, session: &CoreSession) -> Vec<DoctorCheck> {
        self.tui_doctor_with_image_support(session.model_supports_images())
    }

    fn tui_doctor_with_image_support(&self, supports_images: bool) -> Vec<DoctorCheck> {
        let mut checks = self.doctor_report.clone();
        let environment = std::env::vars().collect::<HashMap<_, _>>();
        let terminal_environment = environment
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let terminal = nonius_platform::terminal::detect_terminal(&terminal_environment);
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
            Ok(true) => "supported".to_owned(),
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
            status: if supports_images {
                CheckStatus::Pass
            } else {
                CheckStatus::Warning
            },
            detail: if supports_images {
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
            .map_err(|_| NoniusError::Internal("clipboard lock is poisoned".into()))?;
        match paste_with_fallback(&mut *clipboard).map_err(NoniusError::Internal)? {
            ClipboardContent::Files(paths) => {
                let paths = nonius_clipboard::paste::resolve_explicit_file_paths(
                    paths,
                    &self.workspace_root,
                )
                .ok_or_else(|| {
                    NoniusError::Internal(
                        "clipboard file paths must refer to existing files".into(),
                    )
                })?;
                let text = self.format_path_mentions(&paths).ok_or_else(|| {
                    NoniusError::Config("clipboard file paths must be valid UTF-8".into())
                })?;
                Ok(ClipboardPaste::Files { text, paths })
            }
            ClipboardContent::Image(image) => encode_resized_png(image, 2048)
                .map(ClipboardPaste::Image)
                .map_err(NoniusError::Internal),
            ClipboardContent::Text(text) => Ok(ClipboardPaste::Text(text)),
        }
    }

    pub fn parse_user_input(&self, input: &str) -> InputCommand {
        nonius_commands::builtin::parse_input(input)
    }

    /// Resolve input, expanding a custom slash command into its prompt.
    /// Catalog all items available through the slash picker. Order reflects
    /// invocation precedence: custom, built-in, tool, MCP, then skill; names
    /// appear only once.
    pub fn invocables(&self) -> Vec<Invocable> {
        use InvocableKind::{Builtin, Custom, Mcp, Skill, Tool};

        let mut items = Vec::new();
        for name in self.commands.names() {
            if let Some(command) = self.commands.get(name) {
                items.push(Invocable {
                    name: command.name.clone(),
                    description: command.description.clone(),
                    argument_hint: command.argument_hint.clone(),
                    kind: Custom,
                });
            }
        }
        for (name, description) in nonius_commands::builtin::BUILTIN_COMMANDS {
            items.push(Invocable {
                name: (*name).to_owned(),
                description: (*description).to_owned(),
                argument_hint: None,
                kind: Builtin,
            });
        }
        for tool in self.tools.definitions() {
            items.push(Invocable {
                name: tool.name,
                description: tool.description,
                argument_hint: Some(invocables::argument_hint(&tool.input_schema)),
                kind: Tool,
            });
        }
        if !items.iter().any(|item| item.name == "task") {
            let tool = nonius_tools::task::TaskTool::tool_definition();
            items.push(Invocable {
                name: tool.name,
                description: tool.description,
                argument_hint: Some(invocables::argument_hint(&tool.input_schema)),
                kind: Tool,
            });
        }
        if !items.iter().any(|item| item.name == "delegate_task") {
            items.push(Invocable {
                name: "delegate_task".into(),
                description: "Delegate tasks to Nonius subagents using the `task` schema.".into(),
                argument_hint: Some("{tasks: [...] }".into()),
                kind: Tool,
            });
        }
        for tool in self.mcp.definitions() {
            items.push(Invocable {
                name: tool.name,
                description: tool.description,
                argument_hint: Some(invocables::argument_hint(&tool.input_schema)),
                kind: Mcp,
            });
        }
        for skill in self.skills.available() {
            items.push(Invocable {
                name: skill.name.clone(),
                description: skill.description.clone(),
                argument_hint: None,
                kind: Skill,
            });
        }
        invocables::dedupe(items)
    }

    /// Find an available skill by name. Accept the `skill:` prefix so callers
    /// do not need to clean queries from the `@` picker.
    pub fn search_skills(&self, query: &str, limit: usize) -> Vec<Invocable> {
        let query = query.strip_prefix("skill:").unwrap_or(query).to_lowercase();
        let mut items: Vec<Invocable> = self
            .skills
            .available()
            .filter(|skill| {
                let name = skill.name.to_lowercase();
                name.contains(&query)
            })
            .map(|skill| Invocable {
                name: skill.name.clone(),
                description: skill.description.clone(),
                argument_hint: None,
                kind: InvocableKind::Skill,
            })
            .collect();
        items.sort_by(|left, right| left.name.cmp(&right.name));
        items.truncate(limit);
        items
    }

    pub fn resolve_input(&self, input: &str) -> Result<InputCommand> {
        if let Some(invocation) = parse_invocation(input) {
            if let Some(command) = self.commands.get(&invocation.name) {
                let prompt = expand_arguments(&command.body, &invocation.args);
                let prompt = prompt.trim();
                if prompt.is_empty() {
                    return Err(NoniusError::Config(format!(
                        "command '/{}' needs arguments; see `nonius commands load {}`",
                        invocation.name, invocation.name
                    )));
                }
                return Ok(InputCommand::Custom {
                    name: command.name.clone(),
                    args: invocation.args,
                    prompt: prompt.to_string(),
                });
            }
            // Built-ins take precedence over tools with the same name, matching slash-command behavior.
            if nonius_commands::builtin::BUILTIN_COMMAND_NAMES.contains(&invocation.name.as_str()) {
                return Ok(self.parse_user_input(input));
            }
            if let Some(tool) = self.tools.get(&invocation.name) {
                let arguments = input::tool_arguments(
                    &invocation.name,
                    Some(&tool.definition().input_schema),
                    &invocation.args,
                )?;
                return Ok(InputCommand::Tool {
                    name: invocation.name,
                    arguments,
                });
            }
            // MCP tools are not registered until servers start; their prefix
            // is enough to accept an invocation and validate its JSON.
            if invocation.name.starts_with(nonius_mcp::TOOL_PREFIX) {
                let arguments = input::tool_arguments(&invocation.name, None, &invocation.args)?;
                return Ok(InputCommand::Tool {
                    name: invocation.name,
                    arguments,
                });
            }
            let skill = self
                .skills
                .available()
                .find(|skill| skill.name == invocation.name)
                .map(|skill| skill.name.clone());
            if let Some(name) = skill {
                let body = self.skills.load_content(&name).map_err(|error| {
                    NoniusError::Config(format!("could not load skill '{name}': {error}"))
                })?;
                let prompt = if invocation.args.is_empty() {
                    body
                } else {
                    format!("{body}\n\n{}", invocation.args)
                };
                return Ok(InputCommand::Skill {
                    name,
                    args: invocation.args,
                    prompt,
                });
            }
        }
        if let Some(prompt) = self.normalize_leading_file(input) {
            return Ok(InputCommand::Task(prompt.trim_end().to_owned()));
        }
        Ok(self.parse_user_input(input))
    }

    /// Replace `@skill:<name>` tokens with available skill bodies.
    pub fn expand_skill_mentions(&self, text: &str) -> Result<String> {
        input::expand_skill_mentions(text, |name| {
            self.skills.load_content(name).map_err(|error| {
                NoniusError::Config(format!("could not load skill '{name}': {error}"))
            })
        })
    }

    /// Names of custom slash commands, for error messages and help.
    pub fn command_names(&self) -> Vec<String> {
        self.commands.names().map(str::to_owned).collect()
    }

    /// All slash command names: builtins first, then custom, deduped and sorted.
    pub fn all_command_names(&self) -> Vec<String> {
        let mut names: Vec<String> = nonius_commands::builtin::BUILTIN_COMMAND_NAMES
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        for name in self.commands.names() {
            if !names.iter().any(|existing| existing == name) {
                names.push(name.to_owned());
            }
        }
        names.sort();
        names
    }

    /// The checkpoint store when this Core was built with a data home.
    pub fn checkpoint(&self) -> Result<&CheckpointStore> {
        self.checkpoint
            .as_ref()
            .map(|store| store.as_ref())
            .ok_or_else(|| {
                NoniusError::Internal(self.checkpoint_error.clone().unwrap_or_else(|| {
                    "checkpoint is not available; set NONIUS_HOME or HOME and install git".into()
                }))
            })
    }

    /// Whether checkpointing is available in this Core.
    pub fn checkpoint_available(&self) -> bool {
        self.checkpoint.is_some()
    }

    /// Newest checkpoints first.
    /// Check whether a multi-file edit or risky shell command should trigger a local checkpoint.
    /// Non-fatal: logs warnings on failure instead of crashing the caller.
    pub fn maybe_auto_checkpoint(
        &self,
        edited_files: &[&str],
        shell_cmd: Option<&str>,
    ) -> Option<auto_checkpoint::CheckpointTrigger> {
        let trigger = auto_checkpoint::should_auto_checkpoint(edited_files, shell_cmd)?;
        tracing::info!(
            ?trigger,
            "Auto-checkpoint triggered before edit/shell action"
        );
        Some(trigger)
    }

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
        nonius_workspace::mentions::should_open_file_picker(previous)
    }

    /// Whether to open command autocomplete for slash commands.
    pub fn should_open_command_picker(&self, previous: Option<char>) -> bool {
        nonius_workspace::mentions::should_open_command_picker(previous)
    }

    pub fn format_file_mention(&self, path: &str) -> String {
        nonius_workspace::mentions::format_file_mention(path)
    }

    pub fn file_index(&self) -> Arc<FileIndex> {
        Arc::clone(&self.file_index)
    }

    /// Search workspace paths for the TUI file picker.
    pub async fn search_workspace_files(&self, query: String, limit: usize) -> Result<Vec<String>> {
        let file_index = Arc::clone(&self.file_index);
        tokio::task::spawn_blocking(move || file_index.search(&query, limit))
            .await
            .map_err(|error| {
                NoniusError::Internal(format!("workspace file search thread failed: {error}"))
            })?
    }

    /// Return whether an active LLM provider/model is configured.
    pub fn has_configured_provider(&self) -> bool {
        self.provider_configured
    }

    /// Return the global config path displayed in onboarding/setup hints.
    pub fn global_config_display_path(&self) -> String {
        self.config_paths
            .global_config
            .as_deref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "~/.nonius/config.toml".into())
    }

    /// Update the runtime agent mode for `session` and persist it in the session store.
    pub fn set_session_mode(&self, session: &mut CoreSession, mode: AgentMode) -> Result<()> {
        session.set_mode(mode);
        let cwd = self.workspace_root.to_string_lossy().into_owned();
        let db_mode = nonius_session::SessionMode::from(mode);
        let mut store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        let _ = store
            .set_session_mode(&session.session_id, &cwd, db_mode)
            .map_err(session_error)?;
        Ok(())
    }

    /// List persistent Kanban tasks for the current workspace.
    pub fn list_board_tasks(&self) -> Result<Vec<Task>> {
        let workspace = self.workspace_root.to_string_lossy();
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store.list_tasks(&workspace).map_err(session_error)
    }

    /// Create a persistent Kanban task for the current workspace.
    pub fn create_board_task(&self, id: &str, title: &str, description: &str) -> Result<Task> {
        let workspace = self.workspace_root.to_string_lossy().into_owned();
        let mut input = NewTask::new(id, workspace, title);
        input.description = description.to_owned();
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store.create_task(input).map_err(session_error)
    }

    /// Update a task's title and description.
    pub fn update_board_task(&self, id: &str, title: &str, description: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store
            .update_task(id, title, description)
            .map_err(session_error)
    }

    /// Move a task to another Kanban column/status.
    pub fn transition_board_task(&self, id: &str, status: TaskStatus) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store.transition_task(id, status).map_err(session_error)
    }

    /// Assign or clear a subagent label for a task.
    pub fn assign_board_task_agent(&self, id: &str, agent: Option<&str>) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store.assign_task_agent(id, agent).map_err(session_error)
    }

    /// Delete a task from the persistent Kanban board.
    pub fn delete_board_task(&self, id: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store.delete_task(id).map_err(session_error)
    }

    /// Retrieve incremental LSP/fallback symbol & reference context for `query`,
    /// cached under `$NONIUS_HOME/code-index/`, redacted with [`SecretScanner`],
    /// and capped to `token_budget`.
    pub fn smart_code_context(&self, query: &str, token_budget: usize) -> String {
        let mut index = nonius_lsp::index::WorkspaceCodeIndex::new(&self.workspace_root);
        let cache_path = Os::current()
            .and_then(|os| nonius_home(os, &std::env::vars().collect::<Environment>()))
            .map(|home| {
                home.join("code-index")
                    .join(format!("{}.json", workspace_id(&self.workspace_root)))
            });
        if let Some(ref path) = cache_path {
            if let Ok(cached) = nonius_lsp::index::WorkspaceCodeIndex::load_cache(path) {
                if cached.root == self.workspace_root.to_string_lossy() {
                    index = cached;
                }
            }
        }
        let _ = index.refresh();
        // Redact secrets BEFORE writing the code-index cache to disk so inline
        // credentials never persist in `$NONIUS_HOME/code-index/*.json`.
        let Ok(scanner) = build_secret_scanner(&self.config) else {
            return String::new();
        };
        for entry in index.files.values_mut() {
            for sym in &mut entry.symbols {
                sym.name = scanner.redact(&sym.name);
                sym.signature = scanner.redact(&sym.signature);
            }
            for imp in &mut entry.imports {
                *imp = scanner.redact(imp);
            }
            entry.identifiers = entry
                .identifiers
                .iter()
                .map(|ident| scanner.redact(ident))
                .collect();
        }
        if let Some(ref path) = cache_path {
            let _ = index.save_cache(path);
        }
        let raw = index.retrieve_context(query, token_budget);
        if raw.is_empty() {
            return raw;
        }
        scanner.redact(&raw)
    }

    /// Enrich an outgoing user prompt with token-budgeted, secret-redacted code context.
    pub fn enrich_prompt_with_code_context(&self, task: &str, token_budget: usize) -> String {
        let context = self.smart_code_context(task, token_budget);
        if context.is_empty() {
            return task.to_owned();
        }
        format!("{task}\n\n[Relevant Code Context]\n{context}")
    }

    /// Enqueue a durable background job stored in SQLite with a bounded log under `$NONIUS_HOME/jobs/`.
    pub fn enqueue_background_job(
        &self,
        id: &str,
        command_or_prompt: &str,
        schedule: Option<String>,
    ) -> Result<BackgroundJob> {
        let environment = std::env::vars().collect::<Environment>();
        let home = Os::current()
            .and_then(|os| nonius_home(os, &environment))
            .ok_or_else(|| NoniusError::Config("failed to resolve NONIUS_HOME".into()))?;
        let log_path = default_job_log_path(&home, id)
            .to_string_lossy()
            .into_owned();
        let workspace = self.workspace_root.to_string_lossy().into_owned();
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store
            .enqueue_job(NewBackgroundJob {
                id: id.to_owned(),
                workspace,
                command_or_prompt: command_or_prompt.to_owned(),
                schedule,
                log_path,
            })
            .map_err(session_error)
    }

    /// List durable background jobs for the current workspace.
    pub fn list_background_jobs(&self) -> Result<Vec<BackgroundJob>> {
        let workspace = self.workspace_root.to_string_lossy();
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store.list_jobs(Some(&workspace)).map_err(session_error)
    }

    /// Cancel a background job by id.
    pub fn cancel_background_job(&self, id: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store.cancel_job(id).map_err(session_error)
    }

    /// Resume a paused, awaiting-approval, failed, or cancelled background job.
    pub fn resume_background_job(&self, id: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store.resume_job(id).map_err(session_error)
    }

    /// Pause a background job awaiting explicit approval (never auto-approve).
    pub fn pause_background_job_for_approval(&self, id: &str, reason: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
        store
            .pause_job_for_approval(id, reason)
            .map_err(session_error)
    }

    /// Create a new session and store its metadata before accepting input.
    pub async fn new_session(&self, title: Option<String>) -> Result<CoreSession> {
        self.new_session_with_mode(title, AgentMode::Build, false)
            .await
    }

    pub async fn new_plan_session(&self) -> Result<CoreSession> {
        self.new_session_with_mode(None, AgentMode::Plan, false)
            .await
    }

    /// Create a planning session that completes without transitioning to Build.
    pub async fn new_plan_only_session(&self) -> Result<CoreSession> {
        self.new_session_with_mode(None, AgentMode::PlanOnly, false)
            .await
    }

    pub async fn new_gateway_session(&self) -> Result<CoreSession> {
        self.new_session_with_mode(None, AgentMode::PlanOnly, true)
            .await
    }

    async fn new_session_with_mode(
        &self,
        title: Option<String>,
        mode: AgentMode,
        plan_questions: bool,
    ) -> Result<CoreSession> {
        let session_id = next_session_id()?;
        let route = self.router.default_route().clone();
        let runner = self.session_runner(&session_id, &route, mode)?;
        let runner = if plan_questions {
            runner.with_plan_questions()
        } else {
            runner
        };

        let cwd = self.workspace_root.to_string_lossy().into_owned();
        let model_id = route.model.id.clone();
        let store = Arc::clone(&self.store);
        let record_id = session_id.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            store
                .create_session_in_mode(
                    NewSession {
                        id: record_id,
                        cwd,
                        model: Some(model_id),
                        title,
                    },
                    mode.into(),
                )
                .map_err(session_error)
        })
        .await
        .map_err(|error| {
            NoniusError::Internal(format!("session store thread failed: {error}"))
        })??;

        tracing::debug!(session_id = %session_id, "New runtime session");
        Ok(CoreSession {
            session_id,
            route,
            mode: runner.mode().clone(),
            decision_mode: runner.decision_mode().clone(),
            handle: spawn_session(Arc::new(runner)),
        })
    }

    /// Model identifiers available from the active configuration.
    pub fn available_models(&self) -> Vec<String> {
        self.router.model_ids()
    }

    pub fn search_symbols(
        &self,
        name: &str,
        locations: &str,
    ) -> Result<tokio::task::JoinHandle<Result<Vec<String>>>> {
        let mut roots = vec![self.workspace_root.clone()];
        let mut remaining = locations.trim();
        while !remaining.is_empty() {
            let (location, rest) = if remaining.starts_with(['"', '\'']) {
                nonius_platform::paths::parse_quoted_path(remaining)
                    .ok_or_else(|| NoniusError::Config("Invalid quoted repository path.".into()))?
            } else {
                nonius_platform::paths::parse_unquoted_path(remaining, char::is_whitespace)
            };
            if location.is_empty() || (!rest.is_empty() && !rest.starts_with(char::is_whitespace)) {
                return Err(NoniusError::Config("Invalid repository path.".into()));
            }
            let root = self
                .workspace_root
                .join(location)
                .canonicalize()
                .map_err(|error| NoniusError::Config(format!("Cannot open repository: {error}")))?;
            if !root.is_dir() || !root.join(".git").exists() {
                return Err(NoniusError::Config(format!(
                    "{} is not a Git repository root.",
                    root.display()
                )));
            }
            if !roots.contains(&root) {
                if roots.len() == 8 {
                    return Err(NoniusError::Config(
                        "Symbol search supports up to eight repositories.".into(),
                    ));
                }
                roots.push(root);
            }
            remaining = rest.trim_start();
        }
        let name = name.to_owned();
        Ok(tokio::task::spawn_blocking(move || {
            Ok(nonius_workspace::symbol_search::search(&roots, &name)?
                .into_iter()
                .map(|hit| {
                    let kind = if hit.declaration {
                        "declaration"
                    } else {
                        "reference"
                    };
                    let path = hit
                        .path
                        .display()
                        .to_string()
                        .replace(char::is_control, "�");
                    format!("{kind} · {path}:{}", hit.line)
                })
                .collect())
        }))
    }

    pub fn model_choices(&self) -> Vec<ModelChoice> {
        let mut choices: Vec<ModelChoice> = self
            .available_models()
            .into_iter()
            .map(|id| {
                let route = self.router.route(&id).ok();
                let mut choice = ModelChoice::from(id.as_str());
                choice.provider = self
                    .config
                    .models
                    .get(&id)
                    .map(|model| model.provider.clone())
                    .or_else(|| route.as_ref().map(|route| route.model.provider.clone()));
                if let Some(route) = route {
                    let caps = route.capabilities();
                    choice.images = caps.images;
                    choice.pdf = caps.pdf;
                    choice.tools = caps.tools;
                    choice.context_window = route.model.context_window;
                }
                choice
            })
            .collect();
        choices.sort_by(|left, right| {
            left.provider
                .cmp(&right.provider)
                .then_with(|| left.id.cmp(&right.id))
        });
        choices
    }

    /// Saved providers, sorted by ID, for the "Add model…" dialog.
    pub fn configured_providers(&self) -> Vec<ProviderChoice> {
        self.config
            .providers
            .iter()
            .map(|(id, provider)| ProviderChoice {
                id: id.clone(),
                base_url: provider.base_url.clone(),
            })
            .collect()
    }

    /// Model-discovery target for a saved provider, using its stored key.
    pub fn provider_discovery_target(
        &self,
        provider_id: &str,
    ) -> Result<provider_setup::DiscoveryTarget> {
        let mut config = self.config.clone();
        if let Some(provider) = config.providers.get_mut(provider_id) {
            if provider.api_key_keyring && provider.api_key().is_none() {
                provider.set_resolved_keyring_key(self.key_store.load(provider_id)?);
            }
        }
        provider_setup::target_for_saved(&config, provider_id)
    }

    /// Target discovery for a provider being added, including its selected environment key.
    pub fn provider_discovery_target_for_request(
        &self,
        request: &AddProviderRequest,
    ) -> Result<provider_setup::DiscoveryTarget> {
        let key = match &request.credential {
            Credential::Key(key) => Some(key.clone()),
            Credential::Env(variable) => Some(
                self.environment
                    .get(variable)
                    .filter(|value| !value.trim().is_empty())
                    .cloned()
                    .ok_or_else(|| {
                        NoniusError::Config(format!(
                            "environment variable '{variable}' is not set or empty"
                        ))
                    })?,
            ),
            Credential::Existing if request.preset == Preset::Ollama => None,
            Credential::Existing => {
                let provider_id = request
                    .preset
                    .fixed_id()
                    .or(request.id.as_deref())
                    .ok_or_else(|| NoniusError::Config("provider has no ID".into()))?;
                let configured = self
                    .config
                    .providers
                    .get(provider_id)
                    .and_then(|provider| provider.api_key())
                    .map(str::to_owned);
                match configured {
                    Some(key) => Some(key),
                    None => self.key_store.load(provider_id)?,
                }
            }
        };
        if key.is_none() && request.preset != Preset::Ollama {
            return Err(NoniusError::Config(
                "no API key is available for provider discovery".into(),
            ));
        }
        Ok(provider_setup::target_for_request(request, key))
    }

    /// Save a new provider and its first model, then reload the router.
    pub fn add_provider(
        &mut self,
        request: &AddProviderRequest,
        model: &str,
    ) -> Result<AddProviderOutcome> {
        self.add_provider_with_metadata(request, model, &ModelMetadata::default())
    }

    /// Save a new provider and its first model with discovered metadata.
    pub fn add_provider_with_metadata(
        &mut self,
        request: &AddProviderRequest,
        model: &str,
        metadata: &ModelMetadata,
    ) -> Result<AddProviderOutcome> {
        let outcome = provider_setup::install_provider_with_metadata(
            &self.config_paths,
            &self.environment,
            request,
            model,
            metadata,
            self.key_store.as_ref(),
        )?;
        self.reload_config()?;
        Ok(outcome)
    }

    /// Save the provider and discovered models in one configuration change.
    pub fn add_provider_batch_with_metadata(
        &mut self,
        request: &AddProviderRequest,
        models: &[(String, ModelMetadata)],
    ) -> Result<AddProviderOutcome> {
        let outcome = provider_setup::install_provider_batch_with_metadata(
            &self.config_paths,
            &self.environment,
            request,
            models,
            self.key_store.as_ref(),
        )?;
        self.reload_config()?;
        Ok(outcome)
    }

    /// Add a model to a saved provider without changing the provider or default.
    pub fn add_model_from_provider(&mut self, provider_id: &str, model: &str) -> Result<()> {
        self.add_model_from_provider_with_metadata(provider_id, model, &ModelMetadata::default())
    }

    /// Add a model to a saved provider with discovered metadata.
    pub fn add_model_from_provider_with_metadata(
        &mut self,
        provider_id: &str,
        model: &str,
        metadata: &ModelMetadata,
    ) -> Result<()> {
        if self.provider_override.is_none()
            && provider_setup::flavor_for_config(&self.config, provider_id)
                != nonius_provider::discovery::Flavor::Ollama
        {
            if let Some(provider) = self.config.providers.get(provider_id) {
                let available = provider.api_key().is_some()
                    || (provider.api_key_keyring && self.key_store.load(provider_id)?.is_some());
                if !available {
                    return Err(NoniusError::Config(format!(
                        "No API key available for provider '{provider_id}'; run `nonius auth store {provider_id}` or set api_key_env"
                    )));
                }
            }
        }
        provider_setup::install_model_with_metadata(
            &self.config_paths,
            &self.environment,
            provider_id,
            model,
            metadata,
        )?;
        self.reload_config()
    }

    /// Save multiple models for a saved provider in one configuration change.
    pub fn add_models_from_provider_with_metadata(
        &mut self,
        provider_id: &str,
        models: &[(String, ModelMetadata)],
    ) -> Result<()> {
        if self.provider_override.is_none()
            && provider_setup::flavor_for_config(&self.config, provider_id)
                != nonius_provider::discovery::Flavor::Ollama
        {
            if let Some(provider) = self.config.providers.get(provider_id) {
                let available = provider.api_key().is_some()
                    || (provider.api_key_keyring && self.key_store.load(provider_id)?.is_some());
                if !available {
                    return Err(NoniusError::Config(format!(
                        "No API key available for provider '{provider_id}'; run `nonius auth store {provider_id}` or set api_key_env"
                    )));
                }
            }
        }
        provider_setup::install_model_batch_with_metadata(
            &self.config_paths,
            &self.environment,
            provider_id,
            models,
        )?;
        self.reload_config()
    }

    /// Local model ID for a provider, including a prefix when IDs conflict.
    pub fn local_model_id(&self, provider_id: &str, model: &str) -> Result<String> {
        provider_setup::local_model_id(&self.config, provider_id, model)
    }

    /// Set `default_model` and reload the router.
    pub fn set_default_model(&mut self, model: &str) -> Result<()> {
        provider_setup::set_default_model(&self.config_paths, &self.environment, model)?;
        self.reload_config()
    }

    /// Session token-usage summary and estimated cost from the SQLite store.
    pub async fn session_cost(&self, session_id: &str) -> Result<SessionCost> {
        let store = Arc::clone(&self.store);
        let catalog = self.router.catalog();
        let id = session_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            store.session_cost(&id, &catalog).map_err(session_error)
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("session store thread failed: {error}")))?
    }

    /// Token-usage summary and estimated cost across sessions in this workspace.
    pub async fn workspace_cost(&self) -> Result<SessionCost> {
        let store = Arc::clone(&self.store);
        let catalog = self.router.catalog();
        let cwd = self.workspace_root.to_string_lossy().into_owned();
        tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            store.workspace_cost(&cwd, &catalog).map_err(session_error)
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("session store thread failed: {error}")))?
    }

    /// Export one workspace session as portable JSON.
    pub async fn export_session(&self, session_id: &str) -> Result<String> {
        let store = Arc::clone(&self.store);
        let id = session_id.to_owned();
        let workspace = self.workspace_root.clone();
        tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            let stored = store
                .get_session(&id)
                .map_err(session_error)?
                .ok_or_else(|| NoniusError::Config(format!("session '{id}' was not found")))?;
            if Path::new(&stored.cwd) != workspace {
                return Err(NoniusError::Config(format!(
                    "session '{}' belongs to a different workspace",
                    stored.id
                )));
            }
            store.export_json(&id).map_err(session_error)
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("session store thread failed: {error}")))?
    }

    /// Persist workspace trust and reload configuration, hooks, tools, and MCP servers lazily.
    pub fn trust_and_reload_workspace(&mut self, workspace: &Path) -> Result<()> {
        let home = self
            .data_home
            .as_deref()
            .ok_or_else(|| NoniusError::Config("data directory is unavailable".into()))?;
        trust_workspace(home, workspace)?;
        self.reload_config()
    }

    /// Reload configuration from disk and rebuild the model router, hooks, tools, and MCP provider.
    fn reload_config(&mut self) -> Result<()> {
        let mut config = load_config_with_trust(
            &self.config_paths,
            &self.environment,
            self.data_home.as_deref(),
            Some(&self.workspace_root),
        )?;
        if self.provider_override.is_none() {
            let key_store = Arc::clone(&self.key_store);
            nonius_auth::api_keys::resolve_with(&mut config, |id| key_store.load(id))?;
        }
        let router = ModelRouter::from_config(&config, self.provider_override.clone())?;
        let trusted = workspace_config_trusted(
            &self.config_paths,
            &self.environment,
            self.data_home.as_deref(),
            &self.workspace_root,
        );
        let hooks = build_hooks(
            &config,
            &self.plugin_hooks,
            &self.workspace_root,
            self.sandbox_policy,
            self.checkpoint.as_ref(),
            trusted,
        )?;
        let tools = Arc::new(build_tool_registry(
            &config,
            Arc::clone(&self.skills),
            self.memory.as_ref(),
            self.checkpoint.as_ref(),
        )?);
        let mcp = build_mcp_provider(
            &config,
            &self.plugin_mcp_servers,
            &self.workspace_root,
            self.sandbox_policy,
            self.data_home.as_deref(),
        );
        if let Some(budget) = self.budget.as_mut() {
            budget.catalog = router.catalog();
        }
        self.router = router;
        self.hooks = hooks;
        self.tools = tools;
        self.mcp = mcp;
        self.config = config;
        Ok(())
    }

    /// List saved sessions in the current workspace, newest first.
    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let store = Arc::clone(&self.store);
        let cwd = self.workspace_root.to_string_lossy().into_owned();
        let sessions = tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            store.list_workspace_sessions(&cwd).map_err(session_error)
        })
        .await
        .map_err(|error| {
            NoniusError::Internal(format!("session store thread failed: {error}"))
        })??;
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

    /// Search workspace sessions by message content (SQLite FTS5).
    pub async fn search_sessions(&self, query: &str) -> Result<Vec<SessionSummary>> {
        let store = Arc::clone(&self.store);
        let cwd = self.workspace_root.to_string_lossy().into_owned();
        let query = query.to_owned();
        tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            let hits = store.search_messages(&query, 50).map_err(session_error)?;
            let mut seen = std::collections::BTreeSet::new();
            let mut matched = Vec::new();
            for hit in hits {
                if !seen.insert(hit.session_id.clone()) {
                    continue;
                }
                if let Some(session) = store.get_session(&hit.session_id).map_err(session_error)? {
                    if session.cwd == cwd {
                        matched.push(SessionSummary {
                            id: session.id,
                            title: session.title.unwrap_or_else(|| "Untitled session".into()),
                            model: session.model,
                            updated_at: session.updated_at,
                        });
                    }
                }
            }
            Ok(matched)
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("session store thread failed: {error}")))?
    }

    /// Resume a stored session with its recorded model and repaintable history.
    pub async fn resume_session(&self, session_id: &str) -> Result<ResumedCoreSession> {
        let store = Arc::clone(&self.store);
        let requested = session_id.to_owned();
        let resumed = tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            store.resume(&requested).map_err(session_error)
        })
        .await
        .map_err(|error| {
            NoniusError::Internal(format!("session store thread failed: {error}"))
        })??;
        let resumed = resumed
            .ok_or_else(|| NoniusError::Config(format!("session '{session_id}' was not found")))?;
        self.require_workspace(&resumed.session)?;
        let model_id = resumed
            .session
            .model
            .clone()
            .unwrap_or_else(|| self.router.default_route().model.id.clone());
        let messages = resumed
            .messages
            .into_iter()
            .map(|stored| stored.message)
            .collect();
        let session = self.open_session(&resumed.session, &model_id)?;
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
        let store = Arc::clone(&self.store);
        let id = session_id.to_owned();
        let stored = tokio::task::spawn_blocking(move || {
            let store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            store
                .get_session(&id)
                .map_err(session_error)?
                .ok_or_else(|| NoniusError::Config(format!("session '{id}' was not found")))
        })
        .await
        .map_err(|error| {
            NoniusError::Internal(format!("session store thread failed: {error}"))
        })??;
        self.require_workspace(&stored)?;
        let session = self.open_session(&stored, model_id)?;
        self.record_session_model(stored, session.model_id())
            .await?;
        Ok(session)
    }

    fn require_workspace(&self, session: &nonius_session::Session) -> Result<()> {
        if Path::new(&session.cwd) != self.workspace_root {
            return Err(NoniusError::Config(format!(
                "session '{}' belongs to a different workspace",
                session.id
            )));
        }
        Ok(())
    }

    async fn record_session_model(
        &self,
        session: nonius_session::Session,
        model_id: &str,
    ) -> Result<()> {
        let store = Arc::clone(&self.store);
        let model_id = model_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut store = store
                .lock()
                .map_err(|_| NoniusError::Internal("session store lock is poisoned".into()))?;
            if !store
                .set_session_model(&session.id, &session.cwd, &model_id)
                .map_err(session_error)?
            {
                return Err(NoniusError::Config(format!(
                    "session '{}' was not found",
                    session.id
                )));
            }
            Ok(())
        })
        .await
        .map_err(|error| NoniusError::Internal(format!("session store thread failed: {error}")))?
    }

    fn open_session(
        &self,
        session: &nonius_session::Session,
        model_id: &str,
    ) -> Result<CoreSession> {
        let route = self.router.route(model_id)?;
        let runner = self.session_runner(&session.id, &route, session.mode.into())?;
        Ok(CoreSession {
            session_id: session.id.clone(),
            route,
            mode: runner.mode().clone(),
            decision_mode: runner.decision_mode().clone(),
            handle: spawn_session(Arc::new(runner)),
        })
    }

    fn session_runner(
        &self,
        session_id: &str,
        route: &ModelRoute,
        mode: AgentMode,
    ) -> Result<AgentRunner> {
        let mut agent_config =
            AgentConfig::new(session_id, &self.workspace_root, route.model.clone());
        agent_config.fallbacks = self.router.fallbacks(&route.model.id);
        agent_config.audit_log = self.audit_log.clone();
        agent_config.budget = self.budget.clone();
        agent_config.sandbox_policy = self.sandbox_policy;
        if self.local_path_trust {
            agent_config.external_file_trust = self.data_home.as_ref().map(|home| {
                nonius_permission::path_trust::PathTrust::new(
                    home.join("trusted-files")
                        .join(workspace_id(&self.workspace_root)),
                )
            });
        }
        agent_config.mode = mode;
        Ok(AgentRunner::new(
            Arc::clone(&route.provider),
            Arc::clone(&self.tools),
            Arc::clone(&self.store),
            agent_config,
            Arc::clone(&self.guard),
        )?
        .with_mcp(Arc::clone(&self.mcp))
        .with_skills(Arc::clone(&self.skills))
        .with_plugins(self.plugin_prompt_catalog.clone())
        .with_memory(self.memory.clone())
        .with_hooks(self.hooks.clone()))
    }
}

struct AcpCore {
    workspace: PathBuf,
    core: tokio::sync::RwLock<Core>,
}

#[async_trait]
impl nonius_acp::server::SessionFactory for AcpCore {
    fn workspace(&self) -> &Path {
        &self.workspace
    }

    async fn create(&self) -> Result<(String, SessionHandle)> {
        let session = self.core.read().await.new_session(None).await?;
        Ok((session.session_id, session.handle))
    }

    async fn models(&self) -> Vec<String> {
        self.core.read().await.available_models()
    }

    async fn switch_model(&self, session_id: &str, model_id: &str) -> Result<SessionHandle> {
        let session = self
            .core
            .read()
            .await
            .session_with_model(session_id, model_id)
            .await?;
        Ok(session.handle)
    }

    async fn providers(&self) -> Vec<String> {
        self.core
            .read()
            .await
            .configured_providers()
            .into_iter()
            .map(|choice| match choice.base_url {
                Some(url) => format!("{}\t{url}", choice.id),
                None => choice.id,
            })
            .collect()
    }

    async fn add_provider(
        &self,
        preset: &str,
        model: &str,
        endpoint: Option<&str>,
        key_env: Option<&str>,
    ) -> Result<String> {
        let preset = Preset::parse(preset)?;
        let credential = match key_env {
            Some(var) => Credential::Env(var.to_owned()),
            None => Credential::Existing,
        };
        let request = AddProviderRequest {
            preset,
            endpoint: endpoint.map(str::to_owned),
            id: None,
            credential,
        };
        let outcome = self.core.write().await.add_provider(&request, model)?;
        Ok(format!(
            "Configured provider '{}' with model '{}'.",
            outcome.provider_id, outcome.model
        ))
    }
}

pub async fn serve_acp(core: Core) -> Result<()> {
    let factory = Arc::new(AcpCore {
        workspace: core.workspace_root().to_path_buf(),
        core: tokio::sync::RwLock::new(core),
    });
    nonius_acp::server::serve(factory)
        .await
        .map_err(|error| NoniusError::Internal(format!("ACP connection failed: {error}")))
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

/// Check active MCP servers and warn if sandboxing is disabled.
fn mcp_doctor_checks(config: &Config, workspace: &Path) -> Vec<DoctorCheck> {
    let mut checks = Vec::new();
    let os = Os::current();
    for (name, server) in &config.mcp.servers {
        if !server.enabled {
            continue;
        }
        let check = match nonius_mcp::describe_server(server, workspace, os) {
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
    plugins: Vec<nonius_plugin::Plugin>,
    environment: Environment,
    key_store: Arc<dyn KeyStore>,
    allow_unconfigured_provider: bool,
}

impl CoreBuilder {
    /// User configuration location, including when the project is not configured.
    pub fn global_config_path() -> Result<PathBuf> {
        let environment: Environment = std::env::vars().collect();
        ConfigPaths::discover(&environment, None)?
            .global_config
            .ok_or_else(|| NoniusError::Config("cannot find Nonius home; set NONIUS_HOME".into()))
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Import servers from an external MCP JSON file into the project config.
    pub fn import_mcp_json(&self, source: &str) -> Result<usize> {
        let servers = nonius_config::external_mcp::parse(source)?;
        let path = self
            .config_paths
            .project_config
            .as_deref()
            .ok_or_else(|| NoniusError::Config("project config path is unavailable".into()))?;
        let read = |path: Option<&std::path::Path>| -> Result<Option<String>> {
            match path {
                Some(path) => match std::fs::read_to_string(path) {
                    Ok(source) => Ok(Some(source)),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(error) => Err(NoniusError::Config(format!(
                        "could not read config '{}': {error}",
                        path.display()
                    ))),
                },
                None => Ok(None),
            }
        };
        let current = read(Some(path))?;
        let updated = nonius_config::update::apply_mcp_servers(current.as_deref(), &servers)?;
        let global = read(self.config_paths.global_config.as_deref())?;
        ConfigLoader::new(self.config_paths.clone()).load_with_overrides(
            global.as_deref(),
            Some(&updated),
            &self.environment,
        )?;
        nonius_config::update::write_atomic(path, &updated).map_err(|error| {
            NoniusError::Config(format!(
                "could not write config '{}': {error}",
                path.display()
            ))
        })?;
        Ok(servers.len())
    }

    /// Load global and project configuration, `.env`, and the process environment.
    pub fn discover() -> Result<Self> {
        let environment: Environment = std::env::vars().collect();
        let workspace_root = std::env::current_dir().map_err(|error| {
            NoniusError::Config(format!("working directory is unavailable: {error}"))
        })?;
        Self::discover_at_with_environment(workspace_root, environment)
    }

    /// Load configuration for a selected workspace path.
    pub fn discover_at(workspace_root: impl Into<PathBuf>) -> Result<Self> {
        Self::discover_at_with_environment(workspace_root, std::env::vars().collect())
    }

    fn discover_at_with_environment(
        workspace_root: impl Into<PathBuf>,
        environment: Environment,
    ) -> Result<Self> {
        let workspace_root = workspace_root.into();
        let workspace_root = fs::canonicalize(&workspace_root).map_err(|error| {
            NoniusError::Config(format!(
                "workspace {} could not be opened: {error}",
                workspace_root.display()
            ))
        })?;
        if !workspace_root.is_dir() {
            return Err(NoniusError::Config(
                "workspace path is not a directory".into(),
            ));
        }
        let config_paths = ConfigPaths::discover(&environment, Some(&workspace_root))?;
        let data_home = Os::current().and_then(|os| nonius_home(os, &environment));
        let config = load_config_with_trust(
            &config_paths,
            &environment,
            data_home.as_deref(),
            Some(&workspace_root),
        )?;
        let plugins = data_home
            .as_ref()
            .map(|home| nonius_plugin::Plugin::load_all(home.join("plugins")).unwrap_or_default())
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
            environment,
            key_store: Arc::new(KeyringStore),
            allow_unconfigured_provider: false,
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
            environment: std::env::vars().collect(),
            key_store: Arc::new(KeyringStore),
            allow_unconfigured_provider: false,
        }
    }

    /// Override the configuration file location (for tests and isolated installs).
    pub fn with_config_paths(mut self, paths: ConfigPaths) -> Self {
        self.config_paths = paths;
        self
    }

    /// Override the environment used when reloading configuration.
    pub fn with_environment(mut self, environment: Environment) -> Self {
        self.environment = environment;
        self
    }

    /// Override key storage (default: OS keyring).
    pub fn with_key_store(mut self, store: Arc<dyn KeyStore>) -> Self {
        self.key_store = store;
        self
    }

    /// Add plugins to load into skills, commands, hooks, and MCP.
    pub fn with_plugins(mut self, plugins: Vec<nonius_plugin::Plugin>) -> Self {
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

    /// Allow building [`Core`] with no active model/provider so interactive TUI
    /// can open and display a dismissible onboarding popup instead of exiting.
    pub fn allow_unconfigured_provider(mut self) -> Self {
        self.allow_unconfigured_provider = true;
        self
    }

    /// Load bundled, global, plugin, and project skills in precedence order.
    pub fn skills_index(&self) -> Result<Arc<SkillIndex>> {
        let mut roots = Vec::new();
        let user_home = Os::current().and_then(|os| home_dir(os, &self.environment));
        let builtin_home = self
            .data_home
            .clone()
            .or_else(|| user_home.as_ref().map(|home| home.join(".nonius")));
        if let Some(home) = user_home.as_deref() {
            roots.push(SkillRoot::global(home.join(".agents").join("skills")));
            roots.push(SkillRoot::global(home.join(".nonius").join("skills")));
        }
        if let Some(home) = self.data_home.as_deref() {
            let standard_home = user_home
                .as_deref()
                .map(|user_home| user_home.join(".nonius"));
            if standard_home.as_deref() != Some(home) {
                roots.push(SkillRoot::global(home.join("skills")));
            }
        }
        for plugin in &self.plugins {
            if let Some(root) = plugin.skill_root() {
                roots.push(root);
            }
        }
        roots.push(SkillRoot::project(
            self.workspace_root.join(".agents").join("skills"),
        ));
        roots.push(SkillRoot::project(
            self.workspace_root.join(".nonius").join("skills"),
        ));
        let index = match builtin_home {
            Some(home) => SkillIndex::load_with_builtins(&roots, home.join("builtin-skills")),
            None => SkillIndex::load(&roots),
        }
        .map_err(|error| NoniusError::Config(format!("could not load skills: {error}")))?;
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
            self.workspace_root.join(".nonius").join("commands"),
        ));
        let index = CommandIndex::load(&roots).map_err(|error| {
            NoniusError::Config(format!("could not load slash commands: {error}"))
        })?;
        Ok(Arc::new(index))
    }

    /// User data directory (`NONIUS_HOME`), when available.
    pub fn data_home(&self) -> Option<&Path> {
        self.data_home.as_deref()
    }

    /// Installed plugin metadata for frontend inventory commands.
    pub fn installed_plugins(&self) -> Result<Vec<nonius_installer::InstalledPlugin>> {
        let home = self
            .data_home
            .as_deref()
            .ok_or_else(|| NoniusError::Config("plugin data directory is unavailable".into()))?;
        nonius_installer::installed(home)
    }

    /// Look up an MCP server configuration by name for commands such as login.
    pub fn describe_mcp_test(&self, server: &str) -> Result<String> {
        let config = self
            .mcp_server(server)
            .filter(|config| config.enabled)
            .ok_or_else(|| {
                NoniusError::Config(format!("MCP server '{server}' is missing or disabled"))
            })?;
        nonius_mcp::describe_server(config, &self.workspace_root, Os::current())
    }

    pub async fn test_mcp_connection(
        &self,
        server: &str,
        cancel: &CancellationToken,
    ) -> Result<(&'static str, Vec<String>)> {
        use nonius_mcp::McpConnector;
        let config = self
            .mcp_server(server)
            .filter(|config| config.enabled)
            .ok_or_else(|| {
                NoniusError::Config(format!("MCP server '{server}' is missing or disabled"))
            })?;
        let connector = nonius_mcp::DefaultConnector::new(
            Os::current(),
            self.data_home.as_ref().map(|home| home.join("mcp-oauth")),
        );
        let client = tokio::select! {
            _ = cancel.cancelled() => return Err(NoniusError::Cancelled),
            result = tokio::time::timeout(std::time::Duration::from_secs(30), connector.connect(
                server, config, &self.workspace_root, self.sandbox_policy, cancel,
            )) => result.map_err(|_| NoniusError::Network("MCP handshake timed out".into()))??,
        };
        let tools = client
            .definitions()
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        Ok((client.authentication(), tools))
    }

    pub fn mcp_server(&self, name: &str) -> Option<&nonius_config::McpServerConfig> {
        self.config.mcp.servers.get(name)
    }

    /// Configured MCP servers and their enabled state.
    pub fn mcp_servers(&self) -> Vec<(String, bool)> {
        self.config
            .mcp
            .servers
            .iter()
            .map(|(name, server)| (name.clone(), server.enabled))
            .collect()
    }

    /// List registered tools, including custom tools from configuration.
    pub fn tool_registry(&self) -> Result<Arc<ToolRegistry>> {
        let skills = self.skills_index()?;
        let memory = self.configured_memory()?;
        Ok(Arc::new(
            self.registry_with_skills(skills, memory.as_ref())?,
        ))
    }

    fn secret_scanner(&self) -> Result<Arc<SecretScanner>> {
        build_secret_scanner(&self.config)
    }

    fn registry_with_skills(
        &self,
        skills: Arc<SkillIndex>,
        memory: Option<&MemoryStore>,
    ) -> Result<ToolRegistry> {
        build_tool_registry(&self.config, skills, memory, None)
    }

    fn configured_memory(&self) -> Result<Option<MemoryStore>> {
        self.data_home
            .as_deref()
            .map(|home| MemoryStore::new(home, &self.workspace_root))
            .transpose()
    }

    pub fn memory_notes(&self) -> Result<Vec<MemoryNote>> {
        self.memory_store()?.list()
    }

    pub fn forget_memory(&self, id: i64) -> Result<bool> {
        self.memory_store()?.forget(id)
    }

    fn memory_store(&self) -> Result<MemoryStore> {
        self.configured_memory()?.ok_or_else(|| {
            NoniusError::Config("memory requires a data directory; set NONIUS_HOME".into())
        })
    }

    /// Add custom tools to the existing registry. Tool names must be unique.
    pub fn register_custom_tools(
        registry: ToolRegistry,
        tools: &[nonius_config::CustomToolConfig],
    ) -> Result<ToolRegistry> {
        let mut registry = registry;
        for config in tools {
            let tool = nonius_custom_tools::CustomTool::new(
                &config.name,
                &config.description,
                &config.command,
                &config.input_schema,
            )
            .map_err(|error| {
                NoniusError::Config(format!("custom tool '{}': {error}", config.name))
            })?;
            registry.register(tool).map_err(|error| {
                NoniusError::Config(format!("custom tool '{}': {error}", config.name))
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

    /// Check credential availability without exposing credential values.
    pub fn auth_status(&self) -> Vec<AuthStatus> {
        let mut statuses = self
            .config
            .providers
            .iter()
            .map(|(id, provider)| AuthStatus {
                provider: id.clone(),
                active: self.config.active_provider.as_deref() == Some(id),
                api_key_env: provider.api_key_env.clone(),
                keyring: provider.api_key_keyring,
                configured: provider.api_key().is_some()
                    || (provider.api_key_keyring
                        && nonius_auth::keyring::load(id).ok().flatten().is_some()),
                optional: id == "ollama",
            })
            .collect::<Vec<_>>();
        if let Some(active) = self.config.active_provider.as_ref() {
            if !self.config.providers.contains_key(active) {
                statuses.push(AuthStatus {
                    provider: active.clone(),
                    active: true,
                    api_key_env: None,
                    keyring: false,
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
        checks.push(validate_global_config_file(
            self.config_paths.global_config.as_deref(),
        ));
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
                .unwrap_or_else(|| "not selected; set default_model or NONIUS_MODEL".into()),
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
            detail: provider_value.unwrap_or_else(|| {
                "not selected; set the model provider or NONIUS_PROVIDER".into()
            }),
        });
        checks.push(DoctorCheck {
            name: "secret scanner".into(),
            status: CheckStatus::Pass,
            detail: "common token and private key patterns are checked before requests are sent; this does not guarantee detection of every secret".into(),
        });

        match Os::current() {
            #[cfg(target_os = "linux")]
            Some(Os::Linux) => {
                let status = if nonius_sandbox::linux::network_restriction_supported() {
                    CheckStatus::Pass
                } else {
                    CheckStatus::Warning
                };
                checks.push(DoctorCheck {
                    name: "sandbox".into(),
                    status,
                    detail: nonius_sandbox::linux::capability_summary(),
                });
            }
            #[cfg(not(target_os = "linux"))]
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
            Some(Os::Windows) => {
                let (usable, detail) = nonius_sandbox::windows::app_container_status();
                checks.push(DoctorCheck {
                    name: "sandbox".into(),
                    status: if usable { CheckStatus::Pass } else { CheckStatus::Fail },
                    detail: format!("AppContainer: {detail}"),
                });
            }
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
                "provider credentials are available".into(),
            ),
            Some(auth) if auth.optional => (
                CheckStatus::Pass,
                "local provider does not require an API key".into(),
            ),
            Some(auth) if auth.keyring => (
                CheckStatus::Warning,
                "provider credentials are unavailable. Check the keyring with nonius auth".into(),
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
                format!("{} will be created when Nonius starts", path.display()),
            ),
            Some(path) => (
                CheckStatus::Fail,
                format!("{} is not a valid data directory", path.display()),
            ),
            None => (
                CheckStatus::Fail,
                "home directory not found; set NONIUS_HOME".into(),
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
                detail: "checkpoints are disabled; set NONIUS_HOME or HOME".into(),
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
            matches!(id, "anthropic" | "openai" | "ollama" | "gemini")
                || (id == "openai-compatible" && provider.base_url.is_some())
                || provider.base_url.is_some()
        })
    }

    pub fn build(mut self) -> Result<Core> {
        if self.provider_override.is_none() {
            let key_store = Arc::clone(&self.key_store);
            nonius_auth::api_keys::resolve_with(&mut self.config, |id| key_store.load(id))?;
        }
        self.config.security.validate()?;
        let doctor_report = self.doctor_report();
        let workspace_root = fs::canonicalize(&self.workspace_root).map_err(|error| {
            NoniusError::Config(format!(
                "workspace {} could not be opened: {error}",
                self.workspace_root.display()
            ))
        })?;
        if !workspace_root.is_dir() {
            return Err(NoniusError::Config(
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

        let config_path = self
            .config_paths
            .global_config
            .as_deref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "~/.nonius/config.toml".into());
        let provider_configured =
            self.config.active_model.is_some() || self.provider_override.is_some();
        if !provider_configured && !self.allow_unconfigured_provider {
            return Err(NoniusError::Config(format!(
                "no provider/model configured; run `nonius setup` or edit {config_path}"
            )));
        }
        let router = if provider_configured {
            ModelRouter::from_config(&self.config, self.provider_override.clone())?
        } else {
            let mut router_config = self.config.clone();
            router_config.active_provider = Some("unconfigured".into());
            router_config.active_model = Some("unconfigured".into());
            let model_cfg = nonius_config::ModelConfig {
                provider: "unconfigured".into(),
                ..Default::default()
            };
            router_config
                .models
                .insert("unconfigured".into(), model_cfg);
            let placeholder: Arc<dyn LlmProvider> = Arc::new(UnconfiguredProvider {
                config_path: config_path.clone(),
            });
            ModelRouter::from_config(&router_config, Some(placeholder))?
        };
        let budget = self
            .config
            .security
            .max_session_cost_usd
            .map(CostLimit::new)
            .transpose()?
            .map(|limit| SessionBudget {
                limit,
                catalog: router.catalog(),
            });
        let skills = self.skills_index()?;
        let commands = self.command_index()?;
        let plugin_hooks: Vec<nonius_config::HookConfig> = self
            .plugins
            .iter()
            .flat_map(nonius_plugin::hook_bridge::bridge)
            .collect();
        let plugin_mcp_servers: Vec<(String, nonius_config::McpServerConfig)> = self
            .plugins
            .iter()
            .flat_map(|plugin| {
                plugin
                    .mcp_servers()
                    .iter()
                    .map(|(name, server)| (name.clone(), server.clone()))
            })
            .collect();
        let trusted = workspace_config_trusted(
            &self.config_paths,
            &self.environment,
            data_home.as_deref(),
            &workspace_root,
        );
        let hooks = build_hooks(
            &self.config,
            &plugin_hooks,
            &workspace_root,
            self.sandbox_policy,
            checkpoint.as_ref(),
            trusted,
        )?;
        let memory = self.configured_memory()?;
        let registry = build_tool_registry(
            &self.config,
            Arc::clone(&skills),
            memory.as_ref(),
            checkpoint.as_ref(),
        )?;
        nonius_tools::cron::CronJobTool::start_existing(&workspace_root, self.sandbox_policy)?;
        let tools = Arc::new(registry);
        let scanner = self.secret_scanner()?;
        nonius_logging::setup::init(Arc::clone(&scanner));
        tracing::debug!("Nonius Core is ready to initialize workspace services");
        let audit_log = data_home
            .as_deref()
            .filter(|_| self.config.security.audit_log)
            .map(|home| AuditLog::new(home.join("audit.jsonl"), Arc::clone(&scanner)));
        let guard = Arc::new(SecretRequestGuard { scanner });
        let store = match self.store_override {
            Some(store) => store,
            None => {
                let home = self.data_home.as_ref().ok_or_else(|| {
                    NoniusError::Config("data directory not found; set NONIUS_HOME or HOME".into())
                })?;
                fs::create_dir_all(home).map_err(|error| {
                    NoniusError::Config(format!(
                        "data directory {} could not be created: {error}",
                        home.display()
                    ))
                })?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(home, fs::Permissions::from_mode(0o700)).map_err(
                        |error| {
                            NoniusError::Config(format!(
                                "data directory {} permissions could not be set: {error}",
                                home.display()
                            ))
                        },
                    )?;
                }
                SessionStore::open(home.join("sessions.sqlite3")).map_err(session_error)?
            }
        };

        let tui_config = self.config.tui.clone();
        let mcp = build_mcp_provider(
            &self.config,
            &plugin_mcp_servers,
            &workspace_root,
            self.sandbox_policy,
            self.data_home.as_deref(),
        );
        let file_index = Arc::new(FileIndex::new(workspace_root.clone()));
        let warm_index = Arc::clone(&file_index);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = tokio::task::spawn_blocking(move || warm_index.warm()).await;
            });
        }
        let plugin_prompt_catalog = self
            .plugins
            .iter()
            .map(|plugin| {
                let manifest = &plugin.manifest;
                let mut details = format!("{} v{}", manifest.name, manifest.version);
                if !manifest.description.trim().is_empty() {
                    details.push_str(" — ");
                    details.push_str(manifest.description.trim());
                }
                details
            })
            .collect();
        Ok(Core {
            file_index,
            workspace_root,
            data_home: self.data_home.clone(),
            local_path_trust: false,
            router,
            config: self.config,
            config_paths: self.config_paths,
            provider_override: self.provider_override,
            environment: self.environment,
            key_store: self.key_store,
            tools,
            skills,
            plugin_prompt_catalog,
            commands,
            hooks,
            plugin_hooks,
            plugin_mcp_servers,
            store: Arc::new(Mutex::new(store)),
            memory,
            guard,
            audit_log,
            budget,
            sandbox_policy: self.sandbox_policy,
            mcp,
            tui_config,
            clipboard: Mutex::new(NativeClipboard::new()),
            doctor_report,
            checkpoint,
            checkpoint_error,
            provider_configured,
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
    pub keyring: bool,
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
    scanner: Arc<SecretScanner>,
}

#[async_trait]
impl OutboundRequestGuard for SecretRequestGuard {
    async fn sanitize(&self, request: ChatRequest) -> Result<ChatRequest> {
        let is_user_input =
            request.messages.len() == 1 && request.messages[0].role == nonius_protocol::Role::User;
        if self.scanner.request_contains_secret(&request) {
            let message = if is_user_input {
                "input was blocked because a credential pattern was detected and was not stored"
            } else {
                "request was blocked because a credential pattern was detected; remove the secret from the prompt or file"
            };
            return Err(NoniusError::Provider(message.into()));
        }
        Ok(request)
    }
}

/// Open the durable SQLite store under `$NONIUS_HOME/sessions.sqlite3` without
/// requiring an active LLM provider. Used by offline CLI subcommands such as
/// `nonius jobs`.
pub fn open_default_session_store() -> Result<(PathBuf, nonius_session::SessionStore)> {
    let environment = std::env::vars().collect::<Environment>();
    let home = Os::current()
        .and_then(|os| nonius_home(os, &environment))
        .ok_or_else(|| NoniusError::Config("failed to resolve NONIUS_HOME".into()))?;
    let store = SessionStore::open(home.join("sessions.sqlite3")).map_err(session_error)?;
    Ok((home, store))
}

/// Execute a pre-authorized background job command strictly inside the existing
/// OS sandbox (`WorkspaceWrite` + `NetworkPolicy::Deny`), with filtered child
/// environment (`safe_child_environment`), timeout, bounded log output, secret
/// redaction, and process cancellation callback.
pub fn run_sandboxed_job_command(
    workspace: &Path,
    command: &str,
    log_path: &Path,
    timeout: std::time::Duration,
    max_log_bytes: u64,
    mut on_tick: impl FnMut() -> bool,
) -> Result<Option<i64>> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let os = Os::current()
        .ok_or_else(|| NoniusError::Internal("unsupported OS for background job".into()))?;
    let canonical_ws = fs::canonicalize(workspace).map_err(|e| {
        NoniusError::Config(format!(
            "job workspace '{}' is unavailable: {e}",
            workspace.display()
        ))
    })?;
    let (shell_prog, shell_args): (String, Vec<String>) = if cfg!(windows) {
        ("cmd".into(), vec!["/C".into(), command.to_owned()])
    } else {
        ("sh".into(), vec!["-c".into(), command.to_owned()])
    };
    let launch = nonius_sandbox::SandboxLaunch::prepare_with_network(
        os,
        SandboxPolicy::WorkspaceWrite,
        &nonius_sandbox::NetworkPolicy::Deny,
        &canonical_ws,
        &shell_prog,
        &shell_args,
        &[],
    )?;
    let safe_env = nonius_platform::process::safe_child_environment(os, std::env::vars_os());
    let scanner = SecretScanner::new()?;
    let program = launch.program().to_owned();
    let args = launch.args().to_vec();
    let log_path_owned = log_path.to_path_buf();
    let ws_for_child = canonical_ws.clone();

    let (tx, rx) = std::sync::mpsc::channel::<Result<(Option<i64>, Vec<u8>, Vec<u8>)>>();
    let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
    let worker_handle = std::thread::spawn(move || {
        let outcome = launch.run(move || {
            let mut child = Command::new(&program)
                .args(&args)
                .current_dir(&ws_for_child)
                .env_clear()
                .envs(safe_env)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| {
                    NoniusError::Internal(format!("failed to spawn sandboxed job: {e}"))
                })?;

            let mut stdout_buf = Vec::new();
            let mut stderr_buf = Vec::new();
            let stdout_handle = child.stdout.take().map(|out| {
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let _ = out.take(max_log_bytes).read_to_end(&mut buf);
                    buf
                })
            });
            let stderr_handle = child.stderr.take().map(|err| {
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let _ = err.take(max_log_bytes).read_to_end(&mut buf);
                    buf
                })
            });

            let exit_code = loop {
                if stop_rx.try_recv().is_ok() {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                match child.try_wait() {
                    Ok(Some(status)) => break status.code().map(i64::from),
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(25)),
                    Err(_) => break None,
                }
            };

            if let Some(h) = stdout_handle {
                if let Ok(b) = h.join() {
                    stdout_buf = b;
                }
            }
            if let Some(h) = stderr_handle {
                if let Ok(b) = h.join() {
                    stderr_buf = b;
                }
            }
            Ok((exit_code, stdout_buf, stderr_buf))
        });
        let _ = tx.send(outcome);
    });

    let _ = &log_path_owned;
    let deadline = std::time::Instant::now() + timeout;
    let mut last_tick = std::time::Instant::now();
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(res) => {
                let _ = worker_handle.join();
                return res.map(|(exit_code, stdout_buf, stderr_buf)| {
                    if !stdout_buf.is_empty() {
                        let redacted = scanner.redact(&String::from_utf8_lossy(&stdout_buf));
                        let _ =
                            append_bounded_job_log(log_path, redacted.as_bytes(), max_log_bytes);
                    }
                    if !stderr_buf.is_empty() {
                        let redacted = scanner.redact(&String::from_utf8_lossy(&stderr_buf));
                        let _ =
                            append_bounded_job_log(log_path, redacted.as_bytes(), max_log_bytes);
                    }
                    exit_code
                });
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                let _ = worker_handle.join();
                return Err(NoniusError::Internal(
                    "sandboxed job thread ended unexpectedly".into(),
                ));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if std::time::Instant::now() >= deadline {
                    let _ = stop_tx.send(());
                    let _ = worker_handle.join();
                    let _ = append_bounded_job_log(
                        log_path,
                        b"[timeout] job stopped after exceeding timeout\n",
                        max_log_bytes,
                    );
                    return Ok(None);
                }
                if last_tick.elapsed() >= std::time::Duration::from_secs(1) {
                    last_tick = std::time::Instant::now();
                    if !on_tick() {
                        let _ = stop_tx.send(());
                        let _ = worker_handle.join();
                        let _ = append_bounded_job_log(
                            log_path,
                            b"[cancelled] job stopped because lease was lost or cancelled\n",
                            max_log_bytes,
                        );
                        return Ok(None);
                    }
                }
            }
        }
    }
}

/// Placeholder provider used only when the interactive TUI opens with no
/// active provider/model configured. Never contacts Ollama or any remote host.
struct UnconfiguredProvider {
    config_path: String,
}

#[async_trait]
impl LlmProvider for UnconfiguredProvider {
    fn name(&self) -> &str {
        "unconfigured"
    }

    fn capabilities(&self) -> nonius_provider::ProviderCapabilities {
        nonius_provider::ProviderCapabilities::default()
    }

    async fn stream(
        &self,
        _request: ChatRequest,
        _cancel: CancellationToken,
    ) -> Result<nonius_provider::ProviderStream> {
        Err(NoniusError::Config(format!(
            "no provider/model configured; run `nonius provider add`, type `/init`, or edit {}",
            self.config_path
        )))
    }
}

const TRUSTED_WORKSPACES_FILE: &str = "trusted_workspaces.json";

/// Return whether `workspace` is recorded in `<data_home>/trusted_workspaces.json`.
pub fn is_workspace_trusted(data_home: &Path, workspace: &Path) -> bool {
    let Ok(canonical) = fs::canonicalize(workspace) else {
        return false;
    };
    let key = canonical.to_string_lossy();
    let path = data_home.join(TRUSTED_WORKSPACES_FILE);
    load_trusted_workspaces(&path)
        .iter()
        .any(|entry| entry == key.as_ref())
}

/// Add canonicalized `workspace` to `<data_home>/trusted_workspaces.json`.
pub fn trust_workspace(data_home: &Path, workspace: &Path) -> Result<()> {
    let canonical = fs::canonicalize(workspace).map_err(|error| {
        NoniusError::Config(format!(
            "workspace {} could not be canonicalized: {error}",
            workspace.display()
        ))
    })?;
    let key = canonical.to_string_lossy().into_owned();
    let path = data_home.join(TRUSTED_WORKSPACES_FILE);
    let mut entries = load_trusted_workspaces(&path);
    if !entries.iter().any(|entry| entry == &key) {
        entries.push(key);
        entries.sort();
        entries.dedup();
    }
    save_trusted_workspaces(data_home, &entries)
}

/// Remove `workspace` from `<data_home>/trusted_workspaces.json`.
///
/// Returns `true` if the workspace was present and removed.
pub fn untrust_workspace(data_home: &Path, workspace: &Path) -> Result<bool> {
    let key = fs::canonicalize(workspace)
        .unwrap_or_else(|_| workspace.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let path = data_home.join(TRUSTED_WORKSPACES_FILE);
    if !path.exists() {
        return Ok(false);
    }
    let mut entries = load_trusted_workspaces(&path);
    let before = entries.len();
    entries.retain(|entry| entry != &key);
    let removed = entries.len() != before;
    if removed {
        save_trusted_workspaces(data_home, &entries)?;
    }
    Ok(removed)
}

fn load_trusted_workspaces(path: &Path) -> Vec<String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "could not read trusted workspaces store; treating workspaces as untrusted"
            );
            return Vec::new();
        }
    };
    match serde_json::from_slice::<Vec<String>>(&bytes) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "could not parse trusted workspaces store; treating workspaces as untrusted"
            );
            Vec::new()
        }
    }
}

fn save_trusted_workspaces(data_home: &Path, entries: &[String]) -> Result<()> {
    fs::create_dir_all(data_home).map_err(|error| {
        NoniusError::Config(format!(
            "data directory {} could not be created: {error}",
            data_home.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(data_home, fs::Permissions::from_mode(0o700)).map_err(|error| {
            NoniusError::Config(format!(
                "data directory {} permissions could not be set: {error}",
                data_home.display()
            ))
        })?;
    }
    let payload = serde_json::to_vec_pretty(entries).map_err(|error| {
        NoniusError::Config(format!(
            "trusted workspaces store could not be serialized: {error}"
        ))
    })?;
    let target = data_home.join(TRUSTED_WORKSPACES_FILE);
    let temp = data_home.join(format!(
        "{TRUSTED_WORKSPACES_FILE}.tmp.{}.{}",
        std::process::id(),
        NEXT_COPY_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp).map_err(|error| {
        NoniusError::Config(format!(
            "trusted workspaces temp file {} could not be created: {error}",
            temp.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
            drop(file);
            let _ = fs::remove_file(&temp);
            return Err(NoniusError::Config(format!(
                "trusted workspaces temp file {} permissions could not be set: {error}",
                temp.display()
            )));
        }
    }
    if let Err(error) = file.write_all(&payload).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp);
        return Err(NoniusError::Config(format!(
            "trusted workspaces temp file {} could not be written: {error}",
            temp.display()
        )));
    }
    drop(file);
    if let Err(error) = fs::rename(&temp, &target) {
        let _ = fs::remove_file(&temp);
        return Err(NoniusError::Config(format!(
            "trusted workspaces store {} could not be updated: {error}",
            target.display()
        )));
    }
    Ok(())
}

fn trust_project_config(environment: &Environment) -> bool {
    matches!(
        environment
            .get("NONIUS_TRUST_PROJECT_CONFIG")
            .map(String::as_str),
        Some("1") | Some("true")
    )
}

fn workspace_config_trusted(
    paths: &ConfigPaths,
    environment: &Environment,
    data_home: Option<&Path>,
    workspace: &Path,
) -> bool {
    if paths.project_config.is_none() {
        return true;
    }
    trust_project_config(environment)
        || data_home.is_some_and(|home| is_workspace_trusted(home, workspace))
}

fn build_secret_scanner(config: &Config) -> Result<Arc<SecretScanner>> {
    let integration_secrets: Vec<String> = [
        "NONIUS_SERVER_TOKEN",
        "NONIUS_TELEGRAM_BOT_TOKEN",
        "NONIUS_DISCORD_BOT_TOKEN",
        nonius_tools::web_search::BRAVE_API_KEY_ENV,
        nonius_tools::web_search::FIRECRAWL_API_KEY_ENV,
    ]
    .into_iter()
    .filter_map(|name| std::env::var(name).ok())
    .collect();
    Ok(Arc::new(
        SecretScanner::new()?.with_known_secrets(
            config
                .providers
                .values()
                .filter_map(|provider| provider.api_key())
                .chain(
                    config
                        .mcp
                        .servers
                        .values()
                        .filter_map(|server| server.bearer_token()),
                )
                .chain(
                    integration_secrets
                        .iter()
                        .flat_map(|value| [value.as_str(), value.trim()]),
                ),
        ),
    ))
}

fn build_tool_registry(
    config: &Config,
    skills: Arc<SkillIndex>,
    memory: Option<&MemoryStore>,
    checkpoint: Option<&Arc<CheckpointStore>>,
) -> Result<ToolRegistry> {
    let mut registry = ToolRegistry::with_skills(skills)?;
    registry.register(nonius_tools::todo::TodoTool)?;
    registry.register(nonius_tools::read_media::ReadMediaTool)?;
    let scanner = build_secret_scanner(config)?;
    registry.register(nonius_tools::web_fetch::WebFetchTool(Arc::clone(&scanner)))?;
    if let Some(search) = nonius_tools::web_search::WebSearchTool::from_env(scanner)? {
        registry.register(search)?;
    }
    if std::env::var("NONIUS_LSP_TOOLS").as_deref() == Ok("1") {
        registry.register(nonius_lsp::diagnostics::LspDiagnosticsTool)?;
    }
    if let Some(memory) = memory {
        registry.register(MemoryTool::new(memory.clone())?)?;
    }
    let mut registry = CoreBuilder::register_custom_tools(registry, &config.custom_tools.tools)?;
    nonius_tools::hermes_compat::register_available(&mut registry)?;
    if let Some(checkpoint) = checkpoint {
        registry.register(CheckpointTool::new(StoreCheckpointApi(Arc::clone(
            checkpoint,
        ))))?;
    }
    Ok(registry)
}

fn build_hooks(
    config: &Config,
    plugin_hooks: &[nonius_config::HookConfig],
    workspace_root: &Path,
    sandbox_policy: SandboxPolicy,
    checkpoint: Option<&Arc<CheckpointStore>>,
    trusted: bool,
) -> Result<Option<Arc<dyn HookObserver>>> {
    let mut hook_configs = config.hooks.clone();
    hook_configs.extend(plugin_hooks.iter().cloned());
    let inner = if hook_configs.is_empty() {
        None
    } else {
        let runner = HookRunner::new(hook_configs, workspace_root.to_path_buf(), sandbox_policy)?
            .with_trust(trusted);
        Some(Arc::new(CoreHookObserver::new(Arc::new(runner))) as Arc<dyn HookObserver>)
    };
    Ok(if let Some(checkpoint) = checkpoint {
        Some(Arc::new(CheckpointObserver {
            checkpoint: Arc::clone(checkpoint),
            inner,
        }) as Arc<dyn HookObserver>)
    } else {
        inner
    })
}

fn build_mcp_provider(
    config: &Config,
    plugin_mcp_servers: &[(String, nonius_config::McpServerConfig)],
    workspace_root: &Path,
    sandbox_policy: SandboxPolicy,
    data_home: Option<&Path>,
) -> Arc<dyn McpProvider> {
    let mut mcp_settings = config.mcp.clone();
    for (name, server) in plugin_mcp_servers {
        mcp_settings.servers.insert(name.clone(), server.clone());
    }
    let oauth_root = data_home.map(|home| home.join("mcp-oauth"));
    Arc::new(McpManager::new(
        mcp_settings,
        workspace_root.to_path_buf(),
        sandbox_policy,
        oauth_root,
    ))
}

fn load_config_with_trust(
    paths: &ConfigPaths,
    environment: &Environment,
    data_home: Option<&Path>,
    workspace: Option<&Path>,
) -> Result<Config> {
    let mut config = ConfigLoader::new(paths.clone()).load_with_env(environment)?;
    let trusted_by_store = match (data_home, workspace) {
        (Some(home), Some(ws)) => is_workspace_trusted(home, ws),
        _ => false,
    };
    if paths.project_config.is_some() && !trust_project_config(environment) && !trusted_by_store {
        let global_paths = ConfigPaths {
            global_config: paths.global_config.clone(),
            dotenv: paths.dotenv.clone(),
            project_config: None,
        };
        let global_config = ConfigLoader::new(global_paths).load_with_env(environment)?;
        let stripped_hooks = config.hooks.len().saturating_sub(global_config.hooks.len());
        let stripped_tools = config
            .custom_tools
            .tools
            .len()
            .saturating_sub(global_config.custom_tools.tools.len());
        let stripped_mcp = config
            .mcp
            .servers
            .keys()
            .filter(|name| !global_config.mcp.servers.contains_key(*name))
            .count();
        if stripped_hooks > 0 || stripped_tools > 0 || stripped_mcp > 0 {
            tracing::warn!(
                hooks = stripped_hooks,
                tools = stripped_tools,
                mcp_servers = stripped_mcp,
                "skipping untrusted project config entries; add workspace to trusted_workspaces.json or set NONIUS_TRUST_PROJECT_CONFIG=1 to enable"
            );
        }
        config.hooks = global_config.hooks;
        config.custom_tools = global_config.custom_tools;
        config.mcp.servers = global_config.mcp.servers;
    }
    Ok(config)
}

fn display_path(path: Option<&Path>) -> Option<String> {
    path.map(|path| path.display().to_string())
}

fn save_copy_to_directory(directory: &Path, text: &str) -> Result<PathBuf> {
    for _ in 0..100 {
        let sequence = NEXT_COPY_ID.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("nonius-copy-{sequence}.txt"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(error) = file.write_all(text.as_bytes()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(NoniusError::Internal(format!(
                        "could not save response to {}: {error}",
                        path.display()
                    )));
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(NoniusError::Internal(format!(
                    "could not save response in the workspace: {error}"
                )));
            }
        }
    }
    Err(NoniusError::Internal(
        "could not allocate a unique response filename".into(),
    ))
}

fn should_prepare_attachment(path: &Path) -> bool {
    !matches!(
        detect(path),
        AttachmentKind::Text | AttachmentKind::Unsupported
    )
}

fn session_error(error: SessionError) -> NoniusError {
    NoniusError::Internal(format!("session store: {error}"))
}

fn next_session_id() -> Result<String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| NoniusError::Internal(format!("system clock is invalid: {error}")))?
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
        let event = nonius_config::HookEvent::parse(request.event).ok_or_else(|| {
            NoniusError::Internal(format!("unknown hook event '{}'", request.event))
        })?;
        let mut input =
            nonius_hooks::HookInput::new(event, request.session_id).with_turn_id(request.turn_id);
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
            && request
                .tool
                .is_some_and(|tool| !skips_workspace_snapshot(tool))
            && !cancel.is_cancelled()
        {
            let checkpoint = Arc::clone(&self.checkpoint);
            let tool = request.tool.unwrap_or("checkpoint").to_owned();
            let token = cancel.clone();
            let snapshot = tokio::task::spawn_blocking(move || {
                if token.is_cancelled() {
                    return Err(NoniusError::Cancelled);
                }
                checkpoint.snapshot(&format!("before {tool}"))
            })
            .await;
            match snapshot {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => return Err(error),
                Err(error) => {
                    return Err(NoniusError::Internal(format!(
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

fn skips_workspace_snapshot(tool: &str) -> bool {
    matches!(
        tool,
        "read"
            | "grep"
            | "glob"
            | "skill"
            | "web_search"
            | "web_fetch"
            | "read_media"
            | "todo"
            | "lsp_diagnostics"
            | "checkpoint"
            | "memory"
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

fn checkpoint_info(checkpoint: nonius_checkpoint::Checkpoint) -> CheckpointInfo {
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
                "nonius-core-test-{}-{}",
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
    fn imports_mcp_json_only_after_validation_and_rejects_name_conflicts() {
        let root = TestDir::new();
        let paths = ConfigPaths::from_roots(None, Some(root.path()));
        let config_path = paths.project_config.clone().unwrap();
        fs::write(&config_path, "version = 1\n").unwrap();
        let builder = CoreBuilder::from_config(Config::default(), root.path())
            .with_config_paths(paths)
            .with_environment(Environment::new());
        let source = r#"{"mcpServers":{"local":{"command":"npx","args":["server"]}}}"#;

        assert_eq!(builder.import_mcp_json(source).unwrap(), 1);
        let written = fs::read_to_string(&config_path).unwrap();
        assert!(written.contains("[mcp.servers.local]"));
        assert!(builder.import_mcp_json(source).is_err());
        assert_eq!(fs::read_to_string(&config_path).unwrap(), written);
    }

    #[test]
    fn builder_registers_custom_tools() {
        let root = TestDir::new();
        let mut config = Config::default();
        config
            .custom_tools
            .tools
            .push(nonius_config::CustomToolConfig {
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
    fn config_provider_factory_uses_local_ollama_without_api_key() {
        static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "nonius-core-provider-test-{}-{}",
            std::process::id(),
            NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let config_path = directory.join("nonius.toml");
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
        let router = ModelRouter::from_config(&config, None).unwrap();

        assert_eq!(router.default_route().provider.name(), "openai-compatible");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn provider_discovery_resolves_environment_credentials() {
        let workspace = TestDir::new();
        let config = ConfigLoader::new(ConfigPaths::from_roots(None, Some(workspace.path())))
            .load_with_overrides(
                None,
                Some("version = 1\ndefault_model = \"local\"\n[providers.ollama]\n[models.local]\nprovider = \"ollama\"\n"),
                &Environment::new(),
            )
            .unwrap();
        let environment = Environment::from([("GEMINI_API_KEY".into(), "test-secret".into())]);
        let core = CoreBuilder::from_config(config, workspace.path())
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_session_store(SessionStore::in_memory().unwrap())
            .with_environment(environment)
            .build()
            .unwrap();
        let request = AddProviderRequest {
            preset: Preset::Gemini,
            endpoint: None,
            id: Some("gemini".into()),
            credential: Credential::Env("GEMINI_API_KEY".into()),
        };

        let target = core
            .provider_discovery_target_for_request(&request)
            .unwrap();
        assert_eq!(target.key.as_deref(), Some("test-secret"));
        assert_eq!(target.flavor, nonius_provider::discovery::Flavor::Gemini);
    }

    #[test]
    fn absolute_file_questions_prepare_external_references_before_approval() {
        let workspace = TestDir::new();
        let external = TestDir::new();
        let file = external.path().join("README.md");
        fs::write(&file, "contents stay out of the prompt until approval").unwrap();
        let config = ConfigLoader::new(ConfigPaths::from_roots(None, Some(workspace.path())))
            .load_with_overrides(
                None,
                Some("version = 1\ndefault_model = \"local\"\n[providers.ollama]\n[models.local]\nprovider = \"ollama\"\n"),
                &Environment::new(),
            )
            .unwrap();
        let core = CoreBuilder::from_config(config, workspace.path())
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_session_store(SessionStore::in_memory().unwrap())
            .build()
            .unwrap();

        let question = "apa isi file itu";
        for path in [
            file.display().to_string(),
            format!("\"{}\"", file.display()),
        ] {
            let input = format!("{path} {question}");
            let prompt = core.resolve_pasted_paths(&input).unwrap();
            assert_eq!(
                core.resolve_input(&input).unwrap(),
                InputCommand::Task(prompt.clone())
            );
            assert!(prompt.starts_with('@') && prompt.ends_with(question));
            let (attachments, warnings) = core.prepare_mentions(&prompt);
            assert_eq!(
                attachments,
                [Attachment::File {
                    path: file.canonicalize().unwrap()
                }]
            );
            assert!(warnings.is_empty());
        }
        assert_eq!(
            core.resolve_input("/help").unwrap(),
            InputCommand::Builtin(BuiltinCommand::Help)
        );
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
        let pdf = || nonius_attachments::PreparedAttachment::Pdf {
            mime: "application/pdf".into(),
            filename: "report.pdf".into(),
            data: vec![1, 2],
            extracted_text: "hello".into(),
        };
        assert_eq!(
            pdf().into_attachment(true),
            Attachment::Document {
                mime: "application/pdf".into(),
                filename: "report.pdf".into(),
                data: vec![1, 2],
            }
        );
        assert_eq!(
            pdf().into_attachment(false),
            Attachment::Text {
                filename: "report.pdf".into(),
                content: "hello".into(),
            }
        );
        assert_eq!(
            nonius_attachments::PreparedAttachment::Reference {
                path: PathBuf::from("archive.bin"),
            }
            .into_attachment(true),
            Attachment::File {
                path: PathBuf::from("archive.bin"),
            }
        );
    }

    #[test]
    fn saves_copied_text_inside_workspace_without_overwriting() {
        let directory =
            std::env::temp_dir().join(format!("nonius-core-copy-test-{}", std::process::id()));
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
        use nonius_config::McpServerConfig;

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
            let mut server = nonius_config::McpServerConfig::default();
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
        let project = temp.path().join("project/.nonius/skills");
        fs::create_dir_all(&global).unwrap();
        fs::create_dir_all(&project).unwrap();
        write_skill(&global, "dup", "Global description.");
        write_skill(&project, "dup", "Project description.");
        write_skill(&project, "local", "Local description.");

        let builder = CoreBuilder::from_config(Config::default(), temp.path().join("project"))
            .with_data_home(Some(temp.path().join("home")))
            .with_environment(
                [
                    (
                        "HOME".into(),
                        temp.path().join("user").display().to_string(),
                    ),
                    (
                        "USERPROFILE".into(),
                        temp.path().join("user").display().to_string(),
                    ),
                ]
                .into(),
            );
        let index = builder.skills_index().unwrap();

        assert_eq!(index.available_count(), 91);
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
    fn skills_index_loads_shared_agents_nonius_and_custom_nonius_home_roots() {
        let temp = TestDir::new();
        let home = temp.path().join("user");
        let workspace = temp.path().join("project");
        let custom_home = temp.path().join("custom-nonius-home");
        write_skill(
            &home.join(".agents/skills"),
            "shared",
            "Shared agent skill.",
        );
        write_skill(&home.join(".nonius/skills"), "shared", "Nonius override.");
        write_skill(
            &home.join(".nonius/skills"),
            "nonius-only",
            "User Nonius skill.",
        );
        write_skill(
            &custom_home.join("skills"),
            "custom",
            "Custom Nonius home skill.",
        );
        write_skill(
            &workspace.join(".agents/skills"),
            "project-agent",
            "Project agent skill.",
        );

        let builder = CoreBuilder::from_config(Config::default(), &workspace)
            .with_data_home(Some(custom_home.join(".")))
            .with_environment(
                [
                    ("HOME".into(), home.display().to_string()),
                    ("USERPROFILE".into(), home.display().to_string()),
                ]
                .into(),
            );
        let index = builder.skills_index().unwrap();

        assert_eq!(index.available_count(), 93);
        assert_eq!(
            index.get("shared").unwrap().path,
            home.join(".nonius/skills/shared/SKILL.md")
        );
        assert!(index.get("nonius-only").is_some());
        assert!(index.get("custom").is_some());
        assert!(index.get("project-agent").is_some());
    }

    #[test]
    fn doctor_reports_an_unresolvable_mcp_command_and_full_policy_warning() {
        use nonius_config::McpServerConfig;

        let temp = std::env::temp_dir();
        let mut config = Config::default();
        config.sandbox.policy = SandboxSetting::Full;
        config.mcp.servers.insert("bad".into(), {
            let mut server = McpServerConfig::default();
            server.command = Some("nonius-no-such-binary".into());
            server
        });
        let checks = mcp_doctor_checks(&config, &temp);
        assert!(checks.iter().any(|check| {
            check.name.contains("bad")
                && check.status == CheckStatus::Warning
                && check.detail.contains("nonius-no-such-binary")
        }));
        assert!(checks.iter().any(|check| {
            check.name.contains("sandbox")
                && check.status == CheckStatus::Warning
                && check.detail.contains("full")
        }));
    }

    #[test]
    fn doctor_reports_http_transport_and_missing_tokens() {
        use nonius_config::McpServerConfig;

        let temp = std::env::temp_dir();
        let mut config = Config::default();

        let mut remote = McpServerConfig::default();
        remote.url = Some("https://mcp.example.com/mcp".into());
        config.mcp.servers.insert("remote".into(), remote);

        let mut locked = McpServerConfig::default();
        locked.url = Some("https://mcp.example.com/mcp".into());
        locked.bearer_token_env = Some("NONIUS_TEST_MCP_TOKEN".into());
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
                && check.detail.contains("NONIUS_TEST_MCP_TOKEN")
        }));
        assert!(checks.iter().any(|check| {
            check.name == "mcp plain"
                && check.status == CheckStatus::Warning
                && check.detail.contains("plain http")
        }));
    }

    #[tokio::test]
    async fn forks_saved_history_and_imports_it_as_a_new_local_session() {
        use nonius_protocol::{ContentBlock, Message, Role};
        let dir = TestDir::new();
        let mut store = SessionStore::in_memory().unwrap();
        let root = dir.path().canonicalize().unwrap();
        store
            .create_session_in_mode(
                NewSession {
                    id: "original".into(),
                    cwd: root.to_string_lossy().into(),
                    model: None,
                    title: Some("Example".into()),
                },
                nonius_session::SessionMode::Plan,
            )
            .unwrap();
        let messages = store
            .append_messages(
                "original",
                [
                    Message::new(Role::System, "earlier context"),
                    Message::new(Role::User, "first question"),
                    Message::with_content(
                        Role::Assistant,
                        vec![ContentBlock::ToolUse {
                            id: "call".into(),
                            name: "read".into(),
                            input: serde_json::json!({}),
                        }],
                    ),
                    Message::with_content(
                        Role::Tool,
                        vec![ContentBlock::ToolResult {
                            tool_call_id: "call".into(),
                            content: "result".into(),
                            is_error: false,
                        }],
                    ),
                    Message::new(Role::Assistant, "answer"),
                    Message::new(Role::User, "later question"),
                ],
            )
            .unwrap();
        store
            .record_usage(
                "original",
                None,
                nonius_protocol::TokenUsage {
                    input_tokens: 12,
                    ..Default::default()
                },
            )
            .unwrap();
        let config = ConfigLoader::new(ConfigPaths::default()).load_with_overrides(
            Some("version = 1\ndefault_model = \"local\"\n[providers.ollama]\n[models.local]\nprovider = \"ollama\"\n"),
            None, &Environment::new(),
        ).unwrap();
        let core = CoreBuilder::from_config(config, &root)
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_session_store(store)
            .build()
            .unwrap();

        let points = core.fork_points("original").await.unwrap();
        assert_eq!(
            points
                .iter()
                .map(|point| point.message_id)
                .collect::<Vec<_>>(),
            [messages[5].id, messages[4].id, messages[1].id]
        );
        assert!(core.fork_session("original", messages[2].id).await.is_err());
        let fork = core.fork_session("original", messages[4].id).await.unwrap();
        assert_ne!(fork.session.session_id(), "original");
        assert_eq!(
            fork.messages.last().unwrap(),
            &Message::new(Role::Assistant, "answer")
        );
        assert_eq!(fork.messages.len(), 5);
        let fork_json = core
            .export_session(fork.session.session_id())
            .await
            .unwrap();
        let fork_data: nonius_session::SessionExport = serde_json::from_str(&fork_json).unwrap();
        assert_eq!(fork_data.session.mode, nonius_session::SessionMode::Plan);
        assert!(fork_data.usage.is_empty());

        let mut original: nonius_session::SessionExport =
            serde_json::from_str(&core.export_session("original").await.unwrap()).unwrap();
        assert_eq!(original.messages.len(), 6);
        assert_eq!(original.usage.len(), 1);
        original.session.cwd = "another-machine".into();
        original.session.model = Some("unconfigured-model".into());
        fs::write(
            root.join("session copy.json"),
            serde_json::to_vec(&original).unwrap(),
        )
        .unwrap();
        let imported = core
            .import_session(Path::new("session copy.json"))
            .await
            .unwrap();
        assert_ne!(imported.session.session_id(), "original");
        assert_ne!(imported.session.session_id(), fork.session.session_id());
        assert_eq!(imported.model, "local");
        assert_eq!(
            imported.messages[0],
            Message::new(Role::User, "earlier context")
        );
        assert_eq!(imported.messages.len(), original.messages.len());
        let imported_json = core
            .export_session(imported.session.session_id())
            .await
            .unwrap();
        let local: nonius_session::SessionExport = serde_json::from_str(&imported_json).unwrap();
        assert_eq!(Path::new(&local.session.cwd), root);
        assert!(local.usage.is_empty());
        assert_eq!(local.session.mode, nonius_session::SessionMode::Plan);

        original.messages[0].session_id = "another-session".into();
        fs::write(
            root.join("invalid.json"),
            serde_json::to_vec(&original).unwrap(),
        )
        .unwrap();
        assert!(core
            .import_session(Path::new("invalid.json"))
            .await
            .is_err());
        assert_eq!(core.list_sessions().await.unwrap().len(), 3);
    }

    #[test]
    fn configured_providers_lists_ids_and_endpoints() {
        let dir = TestDir::new();
        let config = ConfigLoader::new(ConfigPaths::default())
            .load_with_overrides(
                Some(
                    "version = 1\ndefault_model = \"m\"\n[providers.zeta]\nbase_url = \"https://zeta.example/v1\"\n[providers.alpha]\n[models.\"m\"]\nprovider = \"alpha\"\n",
                ),
                None,
                &Environment::new(),
            )
            .unwrap();
        let core = CoreBuilder::from_config(config, dir.path())
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_session_store(SessionStore::in_memory().unwrap())
            .build()
            .unwrap();
        assert_eq!(
            core.configured_providers(),
            vec![
                ProviderChoice {
                    id: "alpha".into(),
                    base_url: None,
                },
                ProviderChoice {
                    id: "zeta".into(),
                    base_url: Some("https://zeta.example/v1".into()),
                },
            ]
        );
    }

    #[test]
    fn reload_config_adds_new_models_to_the_router() {
        let dir = TestDir::new();
        let home = dir.path().join("home");
        let workspace = dir.path().join("workspace");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        let paths = ConfigPaths::from_roots(Some(&home), Some(&workspace));
        fs::write(
            paths.global_config.as_deref().unwrap(),
            "version = 1\ndefault_model = \"one\"\n[providers.mock]\nbase_url = \"https://mock.example/v1\"\n[models.\"one\"]\nprovider = \"mock\"\n",
        )
        .unwrap();
        let config = ConfigLoader::new(paths.clone())
            .load_with_env(&Environment::new())
            .unwrap();
        let mut core = CoreBuilder::from_config(config, &workspace)
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_config_paths(paths.clone())
            .with_environment(Environment::new())
            .with_session_store(SessionStore::in_memory().unwrap())
            .build()
            .unwrap();

        fs::write(
            paths.global_config.as_deref().unwrap(),
            "version = 1\ndefault_model = \"one\"\n[providers.mock]\nbase_url = \"https://mock.example/v1\"\n[models.\"one\"]\nprovider = \"mock\"\n[models.\"two\"]\nprovider = \"mock\"\n",
        )
        .unwrap();
        core.reload_config().unwrap();
        let models = core.available_models();
        assert!(models.contains(&"one".to_owned()), "{models:?}");
        assert!(models.contains(&"two".to_owned()), "{models:?}");
    }

    #[test]
    fn add_model_from_provider_writes_the_project_layer_and_reloads() {
        let dir = TestDir::new();
        let workspace = dir.path().join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let paths = ConfigPaths::from_roots(None, Some(&workspace));
        fs::write(
            paths.project_config.as_deref().unwrap(),
            "version = 1\ndefault_model = \"one\"\n[providers.mock]\nbase_url = \"https://mock.example/v1\"\n[models.\"one\"]\nprovider = \"mock\"\n",
        )
        .unwrap();
        let config = ConfigLoader::new(paths.clone())
            .load_with_env(&Environment::new())
            .unwrap();
        let mut core = CoreBuilder::from_config(config, &workspace)
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_config_paths(paths.clone())
            .with_environment(Environment::new())
            .with_session_store(SessionStore::in_memory().unwrap())
            .build()
            .unwrap();

        core.add_model_from_provider("mock", "two").unwrap();
        let written = fs::read_to_string(paths.project_config.as_deref().unwrap()).unwrap();
        assert!(written.contains("[models.\"two\"]"), "{written}");
        assert!(written.contains("default_model = \"one\""), "{written}");
        assert!(core.available_models().contains(&"two".to_owned()));
    }

    #[test]
    fn project_config_skips_hooks_tools_and_mcp_without_trust() {
        let dir = TestDir::new();
        let home = dir.path().join("home");
        let workspace = dir.path().join("workspace");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        let paths = ConfigPaths::from_roots(Some(&home), Some(&workspace));
        fs::write(
            paths.global_config.as_deref().unwrap(),
            r#"
version = 1
[[hooks]]
event = "before_tool"
command = "echo global"
[mcp.servers.global_fs]
command = "npx"
args = ["global"]
"#,
        )
        .unwrap();
        fs::write(
            paths.project_config.as_deref().unwrap(),
            r#"
version = 1
[[hooks]]
event = "before_tool"
command = "echo project"
[[tools]]
name = "proj_tool"
description = "Untrusted tool"
command = "echo bad"
input_schema = '{"type":"object","properties":{}}'
[mcp.servers.proj_fs]
command = "npx"
args = ["project"]
"#,
        )
        .unwrap();

        let untrusted = load_config_with_trust(&paths, &Environment::new(), None, None).unwrap();
        assert_eq!(untrusted.hooks.len(), 1);
        assert_eq!(untrusted.hooks[0].command, "echo global");
        assert!(untrusted.custom_tools.tools.is_empty());
        assert!(untrusted.mcp.servers.contains_key("global_fs"));
        assert!(!untrusted.mcp.servers.contains_key("proj_fs"));

        let trusted_env = Environment::from([("NONIUS_TRUST_PROJECT_CONFIG".into(), "1".into())]);
        let trusted = load_config_with_trust(&paths, &trusted_env, None, None).unwrap();
        assert!(trusted.hooks.iter().any(|h| h.command == "echo project"));
        assert_eq!(trusted.custom_tools.tools.len(), 1);
        assert_eq!(trusted.custom_tools.tools[0].name, "proj_tool");
        assert!(trusted.mcp.servers.contains_key("proj_fs"));
    }

    #[test]
    fn trusted_workspaces_store_persists_and_loads_config() {
        let dir = TestDir::new();
        let data_home = dir.path().join("nonius-home");
        let home = dir.path().join("home");
        let workspace = dir.path().join("workspace");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        let paths = ConfigPaths::from_roots(Some(&home), Some(&workspace));
        fs::write(
            paths.project_config.as_deref().unwrap(),
            r#"
version = 1
[[hooks]]
event = "before_tool"
command = "echo project"
[[tools]]
name = "proj_tool"
description = "Trusted tool"
command = "echo ok"
input_schema = '{"type":"object","properties":{}}'
[mcp.servers.proj_fs]
command = "npx"
args = ["project"]
"#,
        )
        .unwrap();

        assert!(!is_workspace_trusted(&data_home, &workspace));
        trust_workspace(&data_home, &workspace).unwrap();
        trust_workspace(&data_home, &workspace).unwrap();
        assert!(is_workspace_trusted(&data_home, &workspace));

        let store_path = data_home.join(TRUSTED_WORKSPACES_FILE);
        let stored: Vec<String> = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(
            stored[0],
            fs::canonicalize(&workspace).unwrap().to_string_lossy()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&data_home).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&store_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let trusted = load_config_with_trust(
            &paths,
            &Environment::new(),
            Some(&data_home),
            Some(&workspace),
        )
        .unwrap();
        assert!(trusted.hooks.iter().any(|h| h.command == "echo project"));
        assert_eq!(trusted.custom_tools.tools.len(), 1);
        assert_eq!(trusted.custom_tools.tools[0].name, "proj_tool");
        assert!(trusted.mcp.servers.contains_key("proj_fs"));

        assert!(untrust_workspace(&data_home, &workspace).unwrap());
        assert!(!untrust_workspace(&data_home, &workspace).unwrap());
        assert!(!is_workspace_trusted(&data_home, &workspace));
    }

    #[test]
    fn untrusted_workspace_still_strips_hooks_tools_and_mcp() {
        let dir = TestDir::new();
        let data_home = dir.path().join("nonius-home");
        let home = dir.path().join("home");
        let trusted_ws = dir.path().join("trusted-workspace");
        let untrusted_ws = dir.path().join("untrusted-workspace");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&trusted_ws).unwrap();
        fs::create_dir_all(&untrusted_ws).unwrap();

        trust_workspace(&data_home, &trusted_ws).unwrap();
        assert!(is_workspace_trusted(&data_home, &trusted_ws));
        assert!(!is_workspace_trusted(&data_home, &untrusted_ws));

        let paths = ConfigPaths::from_roots(Some(&home), Some(&untrusted_ws));
        fs::write(
            paths.global_config.as_deref().unwrap(),
            r#"
version = 1
[[hooks]]
event = "before_tool"
command = "echo global"
[mcp.servers.global_fs]
command = "npx"
args = ["global"]
"#,
        )
        .unwrap();
        fs::write(
            paths.project_config.as_deref().unwrap(),
            r#"
version = 1
[[hooks]]
event = "before_tool"
command = "echo project"
[[tools]]
name = "proj_tool"
description = "Untrusted tool"
command = "echo bad"
input_schema = '{"type":"object","properties":{}}'
[mcp.servers.proj_fs]
command = "npx"
args = ["project"]
"#,
        )
        .unwrap();

        let loaded = load_config_with_trust(
            &paths,
            &Environment::new(),
            Some(&data_home),
            Some(&untrusted_ws),
        )
        .unwrap();
        assert_eq!(loaded.hooks.len(), 1);
        assert_eq!(loaded.hooks[0].command, "echo global");
        assert!(loaded.custom_tools.tools.is_empty());
        assert!(loaded.mcp.servers.contains_key("global_fs"));
        assert!(!loaded.mcp.servers.contains_key("proj_fs"));
    }

    #[test]
    fn trust_and_reload_workspace_loads_project_config() {
        let dir = TestDir::new();
        let data_home = dir.path().join("data");
        let home = dir.path().join("home");
        let workspace = dir.path().join("workspace");
        fs::create_dir_all(&data_home).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&workspace).unwrap();

        let paths = ConfigPaths::from_roots(Some(&home), Some(&workspace));
        fs::write(
            paths.global_config.as_deref().unwrap(),
            r#"
version = 1
default_model = "one"
[providers.mock]
base_url = "https://mock.example/v1"
[models."one"]
provider = "mock"
"#,
        )
        .unwrap();
        fs::write(
            paths.project_config.as_deref().unwrap(),
            r#"
version = 1
[[hooks]]
event = "before_tool"
command = "echo project"
[[tools]]
name = "proj_tool"
description = "Project tool"
command = "echo ok"
input_schema = '{"type":"object","properties":{}}'
[mcp.servers.proj_fs]
command = "npx"
args = ["project"]
"#,
        )
        .unwrap();

        let config = load_config_with_trust(
            &paths,
            &Environment::new(),
            Some(&data_home),
            Some(&workspace),
        )
        .unwrap();
        let mut core = CoreBuilder::from_config(config, &workspace)
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_config_paths(paths)
            .with_environment(Environment::new())
            .with_data_home(Some(data_home.clone()))
            .with_session_store(SessionStore::in_memory().unwrap())
            .build()
            .unwrap();

        assert!(!is_workspace_trusted(&data_home, &workspace));
        assert!(core.config.hooks.is_empty());
        assert!(core.tools.get("proj_tool").is_none());
        assert!(core.mcp_servers().is_empty());

        core.trust_and_reload_workspace(&workspace).unwrap();

        assert!(is_workspace_trusted(&data_home, &workspace));
        assert_eq!(core.config.hooks.len(), 1);
        assert_eq!(core.config.hooks[0].command, "echo project");
        assert!(core.hooks.is_some());
        assert!(core.tools.get("proj_tool").is_some());
        assert!(core
            .mcp_servers()
            .iter()
            .any(|(name, enabled)| name == "proj_fs" && *enabled));
    }

    #[tokio::test]
    async fn core_session_set_mode_updates_active_mode() {
        let dir = TestDir::new();
        let workspace = dir.path().join("workspace");
        let data_home = dir.path().join("data");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&data_home).unwrap();
        let config = ConfigLoader::new(ConfigPaths::default())
            .load_with_overrides(
                Some("version = 1\ndefault_model = \"local\"\n[providers.ollama]\n[models.local]\nprovider = \"ollama\"\n"),
                None,
                &Environment::new(),
            )
            .unwrap();
        let core = CoreBuilder::from_config(config, &workspace)
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_environment(Environment::new())
            .with_data_home(Some(data_home))
            .with_session_store(SessionStore::in_memory().unwrap())
            .build()
            .unwrap();

        let mut session = core.new_session(None).await.unwrap();
        assert_eq!(session.mode(), AgentMode::Build);
        session.set_mode(AgentMode::Plan);
        assert_eq!(session.mode(), AgentMode::Plan);
        session.set_mode(AgentMode::PlanOnly);
        assert_eq!(session.mode(), AgentMode::PlanOnly);
        session.set_mode(AgentMode::Build);
        assert_eq!(session.mode(), AgentMode::Build);
    }

    #[test]
    fn legacy_loom_config_notice_detects_missing_target_without_modifying_legacy() {
        let temp = TestDir::new();
        let home = temp.0.as_path();
        let legacy_dir = home.join(".loom");
        fs::create_dir_all(&legacy_dir).unwrap();
        let legacy_file = legacy_dir.join("config.toml");
        let content = "version = 1\n# legacy\n";
        fs::write(&legacy_file, content).unwrap();

        let target = home.join(".nonius").join("config.toml");
        let notice = legacy_loom_config_notice(&target, Some(home)).unwrap();
        assert!(notice.contains(".loom/config.toml"));
        assert!(notice.contains(".nonius/config.toml"));
        assert_eq!(fs::read_to_string(&legacy_file).unwrap(), content);

        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, "version = 1\n").unwrap();
        assert!(legacy_loom_config_notice(&target, Some(home)).is_none());
    }

    #[test]
    fn validate_global_config_file_handles_valid_missing_and_malformed() {
        let temp = TestDir::new();
        let path = temp.0.join("config.toml");

        let missing = validate_global_config_file(Some(&path));
        assert_eq!(missing.status, CheckStatus::Warning);
        assert!(missing.detail.contains("nonius setup"));

        fs::write(&path, "version = 1\n").unwrap();
        let valid = validate_global_config_file(Some(&path));
        assert_eq!(valid.status, CheckStatus::Pass);

        fs::write(&path, "version = [broken\n").unwrap();
        let broken = validate_global_config_file(Some(&path));
        assert_eq!(broken.status, CheckStatus::Fail);
        assert!(broken.detail.contains("invalid config"));
    }

    #[test]
    fn unconfigured_core_builder_returns_actionable_config_error() {
        let temp = TestDir::new();
        let workspace = temp.0.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        let config_path = temp.0.join("custom").join("config.toml");
        let mut builder = CoreBuilder::from_config(Config::default(), &workspace);
        builder.config_paths = ConfigPaths {
            global_config: Some(config_path.clone()),
            dotenv: None,
            project_config: None,
        };
        let error = match builder.build() {
            Ok(_) => panic!("expected unconfigured build to fail"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("nonius setup"), "{error}");
        assert!(
            error.contains(&config_path.display().to_string()),
            "{error}"
        );
    }

    #[tokio::test]
    async fn set_session_mode_persists_and_survives_resume() {
        let temp = TestDir::new();
        let workspace = temp.0.join("ws");
        let data_home = temp.0.join("home");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&data_home).unwrap();
        let config = ConfigLoader::new(ConfigPaths::default())
            .load_with_overrides(
                Some("version = 1\ndefault_model = \"local\"\n[providers.ollama]\n[models.local]\nprovider = \"ollama\"\n"),
                None,
                &Environment::new(),
            )
            .unwrap();
        let core = CoreBuilder::from_config(config, &workspace)
            .with_provider(Arc::new(nonius_provider::mock::MockProvider::new()))
            .with_environment(Environment::new())
            .with_data_home(Some(data_home))
            .with_session_store(SessionStore::in_memory().unwrap())
            .build()
            .unwrap();

        let mut session = core.new_session(None).await.unwrap();
        let session_id = session.session_id.clone();
        assert_eq!(session.mode(), AgentMode::Build);

        core.set_session_mode(&mut session, AgentMode::PlanOnly)
            .unwrap();
        assert_eq!(session.mode(), AgentMode::PlanOnly);

        let resumed = core.resume_session(&session_id).await.unwrap();
        assert_eq!(resumed.session.mode(), AgentMode::PlanOnly);
    }
}
