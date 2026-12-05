//! Facade for assembling configuration, providers, tools, security, and agent sessions.

use async_trait::async_trait;
use loom_agent::{AgentConfig, AgentMode, AgentRunner, OutboundRequestGuard, SharedSessionStore};
use loom_config::{env::Environment, paths::ConfigPaths, Config, ConfigLoader};
use loom_models::{Catalog, ModelInfo};
use loom_platform::{dirs::loom_home, os::Os};
use loom_protocol::{ChatRequest, LoomError, Result};
use loom_provider::{
    anthropic::AnthropicProvider, openai::OpenAiProvider, LlmProvider, ProviderRegistry,
};
use loom_runtime::{spawn_session, SessionHandle};
use loom_sandbox::SandboxPolicy;
use loom_security::secrets::SecretScanner;
use loom_session::{NewSession, SessionError, SessionStore};
use loom_tools::registry::ToolRegistry;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(0);

/// Core components ready to create agent sessions.
pub struct Core {
    workspace_root: PathBuf,
    model: ModelInfo,
    provider: Arc<dyn LlmProvider>,
    tools: Arc<ToolRegistry>,
    store: SharedSessionStore,
    guard: Arc<dyn OutboundRequestGuard>,
    sandbox_policy: SandboxPolicy,
}

/// Runtime session used by the REPL and one-shot execution.
pub struct CoreSession {
    session_id: String,
    handle: SessionHandle,
}

impl CoreSession {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn handle(&self) -> &SessionHandle {
        &self.handle
    }
}

impl Core {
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
        )?;

        let cwd = self.workspace_root.to_string_lossy().into_owned();
        let model_id = self.model.id.clone();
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
            handle: spawn_session(Arc::new(runner)),
        })
    }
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
        Ok(Self {
            config,
            config_paths,
            workspace_root,
            data_home,
            provider_override: None,
            store_override: None,
            sandbox_policy: SandboxPolicy::WorkspaceWrite,
        })
    }

    /// Create an isolated builder, especially for integration tests without the global environment.
    pub fn from_config(config: Config, workspace_root: impl Into<PathBuf>) -> Self {
        let workspace_root = workspace_root.into();
        let config_paths = ConfigPaths::from_roots(None, Some(&workspace_root));
        Self {
            config,
            config_paths,
            workspace_root,
            data_home: None,
            provider_override: None,
            store_override: None,
            sandbox_policy: SandboxPolicy::WorkspaceWrite,
        }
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

    fn provider_configured(&self, id: &str) -> bool {
        self.config.providers.get(id).is_some_and(|provider| {
            matches!(id, "anthropic" | "openai" | "ollama")
                || (id == "openai-compatible" && provider.base_url.is_some())
                || provider.base_url.is_some()
        })
    }

    pub fn build(self) -> Result<Core> {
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
        let provider = match self.provider_override {
            Some(provider) => provider,
            None => build_provider(&self.config, provider_id)?,
        };
        let mut providers = ProviderRegistry::new();
        providers.register(provider_id, provider)?;
        let provider = providers.for_model(&model)?;
        let tools = Arc::new(ToolRegistry::with_defaults()?);
        let guard = Arc::new(SecretRequestGuard {
            scanner: SecretScanner::new()?,
        });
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

        Ok(Core {
            workspace_root,
            model,
            provider,
            tools,
            store: Arc::new(Mutex::new(store)),
            guard,
            sandbox_policy: self.sandbox_policy,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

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
}
