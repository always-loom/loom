//! Layered TOML configuration, environment, profiles, providers, and models.

pub mod env;
pub mod external_mcp;
pub mod keybinds;
pub mod migrate;
pub mod paths;
pub mod profile;
pub mod schema;
pub mod update;

use crate::{
    env::{parse_dotenv, Environment},
    paths::ConfigPaths,
    profile::ProfileConfig,
};
use nonius_protocol::{NoniusError, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    io::{ErrorKind, Write},
    path::Path,
};

/// Richly documented default configuration template shipped with Nonius.
pub const DEFAULT_CONFIG_TEMPLATE: &str = include_str!("../../../config.example.toml");

/// Ensure `path` exists by writing [`DEFAULT_CONFIG_TEMPLATE`] if missing.
///
/// Creates missing parent directories automatically. Uses `create_new(true)` so
/// an existing file is never overwritten or modified. Returns `Ok(true)` when
/// the file was created, or `Ok(false)` when it already existed.
pub fn ensure_default_global_config(path: &Path) -> std::io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            #[cfg(unix)]
            let created_parent = !parent.exists();
            fs::create_dir_all(parent)?;
            #[cfg(unix)]
            if created_parent {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
            }
        }
    }
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => {
            if let Err(error) = file.write_all(DEFAULT_CONFIG_TEMPLATE.as_bytes()) {
                drop(file);
                let _ = fs::remove_file(path);
                return Err(error);
            }
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ModelConfig {
    pub provider: String,
    pub fallback_models: Vec<String>,
    pub context_window: u32,
    pub max_output: u32,
    pub input_usd_per_mtok: Option<f64>,
    pub output_usd_per_mtok: Option<f64>,
    pub cache_read_usd_per_mtok: Option<f64>,
    pub cache_write_usd_per_mtok: Option<f64>,
    pub supports_images: bool,
    pub supports_pdf: bool,
    pub supports_tools: bool,
}

impl ModelConfig {
    fn validate(&self, id: &str) -> Result<()> {
        if id.trim().is_empty() {
            return Err(NoniusError::Config(
                "model ID in the [models] table must not be empty".into(),
            ));
        }
        if self.provider.trim().is_empty() {
            return Err(NoniusError::Config(format!(
                "model '{id}' must specify a provider"
            )));
        }
        if self.context_window == 0 || self.max_output == 0 {
            return Err(NoniusError::Config(format!(
                "model '{id}' must have context_window and max_output greater than 0"
            )));
        }
        if self.max_output > self.context_window {
            return Err(NoniusError::Config(format!(
                "model '{id}' max_output must not exceed context_window"
            )));
        }
        for (field, price) in [
            ("input_usd_per_mtok", self.input_usd_per_mtok),
            ("output_usd_per_mtok", self.output_usd_per_mtok),
            ("cache_read_usd_per_mtok", self.cache_read_usd_per_mtok),
            ("cache_write_usd_per_mtok", self.cache_write_usd_per_mtok),
        ] {
            if price.is_some_and(|price| !price.is_finite() || price < 0.0) {
                return Err(NoniusError::Config(format!(
                    "model '{id}' price {field} must be a valid non-negative number"
                )));
            }
        }
        Ok(())
    }
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            provider: String::new(),
            fallback_models: Vec::new(),
            context_window: 128_000,
            max_output: 8_192,
            input_usd_per_mtok: None,
            output_usd_per_mtok: None,
            cache_read_usd_per_mtok: None,
            cache_write_usd_per_mtok: None,
            supports_images: false,
            supports_pdf: false,
            supports_tools: true,
        }
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct ProviderConfig {
    pub base_url: Option<String>,
    pub protocol: Option<String>,
    pub api_key_env: Option<String>,
    pub api_key_keyring: bool,
    pub prompt_cache: bool,
    api_key: Option<String>,
}

impl ProviderConfig {
    /// Return the API key read from the environment, if available.
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    pub fn set_resolved_keyring_key(&mut self, key: Option<String>) {
        if self.api_key.is_none() {
            self.api_key = key;
        }
    }
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderConfig")
            .field("base_url", &self.base_url)
            .field("protocol", &self.protocol)
            .field("api_key_env", &self.api_key_env)
            .field("api_key_keyring", &self.api_key_keyring)
            .field("prompt_cache", &self.prompt_cache)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CustomToolSettings {
    #[serde(default)]
    pub tools: Vec<CustomToolConfig>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct CustomToolConfig {
    pub name: String,
    pub description: String,
    pub command: String,
    pub input_schema: String,
}

/// Event that can run a hook.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    /// Runs once when a build turn starts.
    #[default]
    SessionStart,
    /// Runs before each tool call; a non-zero exit blocks the tool.
    BeforeTool,
    /// Runs after each tool call, including failed ones.
    AfterTool,
    /// Runs after each assistant message that has text.
    OnMessage,
}

impl HookEvent {
    /// Parse a hook event name; unknown values return `None`.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "session_start" => Some(Self::SessionStart),
            "before_tool" => Some(Self::BeforeTool),
            "after_tool" => Some(Self::AfterTool),
            "on_message" => Some(Self::OnMessage),
            _ => None,
        }
    }

    /// Return the TOML/JSON name of the event.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::BeforeTool => "before_tool",
            Self::AfterTool => "after_tool",
            Self::OnMessage => "on_message",
        }
    }
}

/// One entry in the top-level `[[hooks]]` configuration array.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HookConfig {
    /// Event that runs the hook (`session_start`, `before_tool`, `after_tool`, `on_message`).
    pub event: String,
    /// Shell command executed with the hook payload as JSON on stdin.
    pub command: String,
    /// Tool name or `|`-separated glob patterns; only applies to tool events.
    #[serde(rename = "match", default)]
    pub matcher: Option<String>,
    /// Run the hook; disabled entries are ignored. Defaults to true.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Timeout in milliseconds; defaults to 10 seconds.
    #[serde(default = "default_hook_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_true() -> bool {
    true
}

fn default_hook_timeout_ms() -> u64 {
    10_000
}

#[derive(Clone, Debug)]
pub struct Config {
    pub version: u32,
    pub active_profile: Option<String>,
    pub active_model: Option<String>,
    pub active_provider: Option<String>,
    pub profiles: BTreeMap<String, ProfileConfig>,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub models: BTreeMap<String, ModelConfig>,
    pub tui: TuiConfig,
    pub sandbox: SandboxSettings,
    pub security: SecuritySettings,
    pub mcp: McpSettings,
    pub custom_tools: CustomToolSettings,
    pub hooks: Vec<HookConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: migrate::CURRENT_CONFIG_VERSION,
            active_profile: None,
            active_model: None,
            active_provider: None,
            profiles: BTreeMap::new(),
            providers: BTreeMap::new(),
            models: BTreeMap::new(),
            tui: TuiConfig::default(),
            sandbox: SandboxSettings::default(),
            security: SecuritySettings::default(),
            mcp: McpSettings::default(),
            custom_tools: CustomToolSettings::default(),
            hooks: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxSetting {
    ReadOnly,
    #[default]
    WorkspaceWrite,
    Full,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SandboxSettings {
    pub policy: SandboxSetting,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SecuritySettings {
    pub audit_log: bool,
    pub max_session_cost_usd: Option<f64>,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            audit_log: true,
            max_session_cost_usd: None,
        }
    }
}

impl SecuritySettings {
    pub fn validate(&self) -> Result<()> {
        if self
            .max_session_cost_usd
            .is_some_and(|cap| !cap.is_finite() || cap <= 0.0)
        {
            return Err(NoniusError::Config(
                "security.max_session_cost_usd must be finite and greater than zero".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpSettings {
    pub servers: BTreeMap<String, McpServerConfig>,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpServerConfig {
    pub enabled: bool,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: Option<String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub bearer_token_env: Option<String>,
    pub oauth_client_id: Option<String>,
    pub oauth_callback_port: Option<u16>,
    #[serde(skip)]
    bearer_token: Option<String>,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
            url: None,
            headers: BTreeMap::new(),
            bearer_token_env: None,
            oauth_client_id: None,
            oauth_callback_port: None,
            bearer_token: None,
        }
    }
}

impl McpServerConfig {
    pub fn bearer_token(&self) -> Option<&str> {
        self.bearer_token.as_deref()
    }

    /// Builder for the config loader and tests. Empty tokens are treated as absent.
    pub fn with_bearer_token(mut self, token: Option<String>) -> Self {
        self.bearer_token = token.filter(|token| !token.is_empty());
        self
    }

    /// Display URL with the query redacted because it may contain a token.
    pub fn display_url(&self) -> Option<String> {
        let mut url = url::Url::parse(self.url.as_deref()?).ok()?;
        let _ = url.set_username("");
        let _ = url.set_password(None);
        if url.query().is_some() {
            url.set_query(Some("redacted"));
        }
        Some(url.to_string())
    }

    /// Remove the raw URL and its query from third-party error messages.
    pub fn redact_secrets(&self, message: &str) -> String {
        let Some(raw) = self.url.as_deref() else {
            return message.to_string();
        };
        let Ok(parsed) = url::Url::parse(raw) else {
            return message.to_string();
        };
        let mut redacted = message.to_string();
        if let Some(query) = parsed.query().filter(|query| !query.is_empty()) {
            redacted = redacted.replace(&format!("?{query}"), "?redacted");
            redacted = redacted.replace(query, "redacted");
        }
        if let Some(display) = self.display_url() {
            redacted = redacted.replace(raw, &display);
        }
        redacted
    }

    /// True when the server URL uses `http://` to a non-loopback host.
    pub fn url_is_remote_plain_http(&self) -> bool {
        let Some(url) = self
            .url
            .as_deref()
            .and_then(|url| url::Url::parse(url).ok())
        else {
            return false;
        };
        url.scheme() == "http" && !is_loopback_host(&url)
    }

    /// True when a token or header is sent over `http://` to a non-loopback host.
    pub fn sends_secrets_over_plain_http(&self) -> bool {
        (self.bearer_token.is_some() || !self.headers.is_empty()) && self.url_is_remote_plain_http()
    }
}

fn is_loopback_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        Some(url::Host::Domain(domain)) => domain == "localhost" || domain.ends_with(".localhost"),
        None => false,
    }
}

impl std::fmt::Debug for McpServerConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = formatter.debug_struct("McpServerConfig");
        debug
            .field("enabled", &self.enabled)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("env_keys", &self.env.keys().collect::<Vec<_>>())
            .field("env_values", &"[REDACTED]")
            .field("cwd", &self.cwd)
            .field("url", &self.display_url())
            .field("header_keys", &self.headers.keys().collect::<Vec<_>>());
        if !self.headers.is_empty() {
            debug.field("header_values", &"[REDACTED]");
        }
        debug
            .field("bearer_token_env", &self.bearer_token_env)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

const RESERVED_MCP_HEADERS: [&str; 4] = [
    "accept",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];

fn validate_mcp_settings(settings: &mut McpSettings, environment: &Environment) -> Result<()> {
    for (name, server) in &mut settings.servers {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err(NoniusError::Config(format!(
                "MCP server name '{name}' is invalid"
            )));
        }
        if !server.enabled {
            continue;
        }
        let command = server
            .command
            .as_deref()
            .filter(|command| !command.trim().is_empty())
            .map(str::to_string);
        let url = server
            .url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .map(str::to_string);
        if server.oauth_callback_port == Some(0)
            || server.oauth_callback_port.is_some() && server.oauth_client_id.is_none()
            || server.oauth_client_id.as_deref().is_some_and(|id| {
                id.trim().is_empty()
                    || id.contains(char::is_whitespace)
                    || id.contains(char::is_control)
                    || server.url.is_none()
                    || server.bearer_token_env.is_some()
                    || server
                        .headers
                        .keys()
                        .any(|header| header.eq_ignore_ascii_case("authorization"))
                    || server.url_is_remote_plain_http()
            })
        {
            return Err(NoniusError::Config(format!(
                "[mcp.servers.{name}] invalid registered OAuth client settings"
            )));
        }
        match (command.as_deref(), url.as_deref()) {
            (Some(command), None) => {
                if command.contains('\0') {
                    return Err(NoniusError::Config(format!(
                        "[mcp.servers.{name}] has an invalid command"
                    )));
                }
                if !server.headers.is_empty() {
                    return Err(NoniusError::Config(format!(
                        "[mcp.servers.{name}] headers require a url transport"
                    )));
                }
                if server.bearer_token_env.is_some() {
                    return Err(NoniusError::Config(format!(
                        "[mcp.servers.{name}] bearer_token_env requires a url transport"
                    )));
                }
                if server.cwd.as_deref().is_some_and(|cwd| cwd.contains('\0')) {
                    return Err(NoniusError::Config(format!(
                        "[mcp.servers.{name}] has an invalid cwd"
                    )));
                }
                for (key, value) in &server.env {
                    if !valid_environment_name(key) {
                        return Err(NoniusError::Config(format!(
                            "[mcp.servers.{name}] has invalid environment name '{key}'"
                        )));
                    }
                    if value.contains('\0') {
                        return Err(NoniusError::Config(format!(
                            "[mcp.servers.{name}] has an invalid value for environment '{key}'"
                        )));
                    }
                }
            }
            (None, Some(url)) => validate_http_mcp_server(name, url, server, environment)?,
            (Some(_), Some(_)) => {
                return Err(NoniusError::Config(format!(
                    "[mcp.servers.{name}] must set exactly one of command or url"
                )));
            }
            (None, None) => {
                return Err(NoniusError::Config(format!(
                    "[mcp.servers.{name}] requires a non-empty command or url"
                )));
            }
        }
    }
    Ok(())
}

fn validate_http_mcp_server(
    name: &str,
    raw_url: &str,
    server: &mut McpServerConfig,
    environment: &Environment,
) -> Result<()> {
    if !server.args.is_empty() {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] args require a command transport"
        )));
    }
    if !server.env.is_empty() {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] env requires a command transport"
        )));
    }
    if server.cwd.is_some() {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] cwd requires a command transport"
        )));
    }

    let url = url::Url::parse(raw_url)
        .map_err(|_| NoniusError::Config(format!("[mcp.servers.{name}] has an invalid url")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] url must use http or https"
        )));
    }
    if url.host().is_none() {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] url requires a host"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] url must not contain credentials"
        )));
    }
    if url.fragment().is_some() {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] url must not contain a fragment"
        )));
    }

    let mut seen = BTreeSet::new();
    for (header, value) in &server.headers {
        let header_name = http::HeaderName::from_bytes(header.as_bytes()).map_err(|_| {
            NoniusError::Config(format!(
                "[mcp.servers.{name}] has an invalid header name '{header}'"
            ))
        })?;
        http::HeaderValue::from_str(value).map_err(|_| {
            NoniusError::Config(format!(
                "[mcp.servers.{name}] has an invalid value for header '{header}'"
            ))
        })?;
        if RESERVED_MCP_HEADERS.contains(&header_name.as_str()) {
            return Err(NoniusError::Config(format!(
                "[mcp.servers.{name}] header '{header}' is managed by the transport"
            )));
        }
        if !seen.insert(header_name.as_str().to_string()) {
            return Err(NoniusError::Config(format!(
                "[mcp.servers.{name}] has duplicate header '{header}'"
            )));
        }
    }

    let Some(variable) = server.bearer_token_env.as_deref() else {
        return Ok(());
    };
    if !valid_environment_name(variable) {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] has invalid bearer token environment name '{variable}'"
        )));
    }
    if seen.contains("authorization") {
        return Err(NoniusError::Config(format!(
            "[mcp.servers.{name}] cannot combine an Authorization header with bearer_token_env"
        )));
    }
    server.bearer_token = environment
        .get(variable)
        .filter(|token| !token.is_empty())
        .cloned();
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum PasteBurstMode {
    #[default]
    Auto,
    Off,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Osc52Mode {
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TuiConfig {
    pub paste_burst: PasteBurstMode,
    pub osc52: Osc52Mode,
    pub copy_on_select: bool,
    pub submit_key: keybinds::SubmitKey,
}

impl TuiConfig {
    pub fn paste_burst_enabled(&self, bracketed_paste: bool) -> bool {
        match self.paste_burst {
            PasteBurstMode::Auto => !bracketed_paste,
            PasteBurstMode::Off => false,
        }
    }

    pub fn osc52_enabled(&self) -> bool {
        self.osc52 != Osc52Mode::Never
    }

    pub fn osc52_always(&self) -> bool {
        self.osc52 == Osc52Mode::Always
    }
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            paste_burst: PasteBurstMode::Auto,
            osc52: Osc52Mode::Auto,
            copy_on_select: true,
            submit_key: keybinds::SubmitKey::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConfigLoader {
    paths: ConfigPaths,
}

impl ConfigLoader {
    pub fn new(paths: ConfigPaths) -> Self {
        Self { paths }
    }

    /// Read configuration using the actual process environment.
    pub fn load(&self) -> Result<Config> {
        let process_environment = std::env::vars().collect();
        self.load_with_env(&process_environment)
    }

    /// Read configuration using an injected environment for easier testing.
    pub fn load_with_env(&self, process_environment: &Environment) -> Result<Config> {
        let global_source = read_optional_file(self.paths.global_config.as_deref())?;
        let project_source = read_optional_file(self.paths.project_config.as_deref())?;
        self.load_with_overrides(
            global_source.as_deref(),
            project_source.as_deref(),
            process_environment,
        )
    }

    /// Read configuration from in-memory sources merged with the project `.env`.
    ///
    /// `None` means the file does not exist; callers planning file changes
    /// pass `Some(source)`.
    pub fn load_with_overrides(
        &self,
        global_source: Option<&str>,
        project_source: Option<&str>,
        process_environment: &Environment,
    ) -> Result<Config> {
        let dotenv_source = read_optional_file(self.paths.dotenv.as_deref())?;

        let mut merged = toml::Value::Table(toml::Table::new());
        if let Some(source) = global_source {
            merge_values(&mut merged, parse_config(source, "global configuration")?);
        }
        if let Some(source) = project_source {
            merge_values(&mut merged, parse_config(source, "project configuration")?);
        }

        let dotenv_environment = dotenv_source
            .as_deref()
            .map(parse_dotenv)
            .transpose()?
            .unwrap_or_default();
        let environment = env::merge(dotenv_environment, process_environment);
        let raw: RawConfig = merged.try_into().map_err(|error| {
            NoniusError::Config(format!("invalid configuration structure: {error}"))
        })?;
        Config::from_raw(raw, &environment)
    }
}

impl Config {
    /// Fallback routes reference explicit model IDs and are tried in list order.
    pub fn validate_fallback_models(models: &BTreeMap<String, ModelConfig>) -> Result<()> {
        for (id, model) in models {
            let mut seen = BTreeSet::new();
            for fallback in &model.fallback_models {
                if fallback == id || !seen.insert(fallback) || !models.contains_key(fallback) {
                    return Err(NoniusError::Config(format!(
                        "model '{id}' has invalid fallback '{fallback}'; use distinct registered model IDs other than '{id}'"
                    )));
                }
            }
        }
        Ok(())
    }

    fn from_raw(mut raw: RawConfig, environment: &Environment) -> Result<Self> {
        if raw.version != migrate::CURRENT_CONFIG_VERSION {
            return Err(NoniusError::Config(format!(
                "configuration version {} is unsupported; current version is {}",
                raw.version,
                migrate::CURRENT_CONFIG_VERSION
            )));
        }

        for (id, model) in &raw.models {
            model.validate(id)?;
        }
        Self::validate_fallback_models(&raw.models)?;
        for (name, profile) in &raw.profiles {
            if name.trim().is_empty()
                || profile
                    .model
                    .as_deref()
                    .is_some_and(|model| model.trim().is_empty())
                || profile
                    .provider
                    .as_deref()
                    .is_some_and(|provider| provider.trim().is_empty())
            {
                return Err(NoniusError::Config(format!(
                    "profile '{name}' has an empty model or provider name"
                )));
            }
        }

        let active_profile =
            non_empty_environment(environment, "NONIUS_PROFILE").or(raw.active_profile);
        let profile = active_profile
            .as_deref()
            .map(|name| {
                raw.profiles.get(name).ok_or_else(|| {
                    NoniusError::Config(format!(
                        "profile '{name}' was not found; check [profiles.{name}]"
                    ))
                })
            })
            .transpose()?;

        let configured_model = profile
            .and_then(|profile| profile.model.clone())
            .or(raw.default_model);
        let active_model =
            non_empty_environment(environment, "NONIUS_MODEL").or_else(|| configured_model.clone());
        let active_model_config = active_model
            .as_deref()
            .map(|id| {
                raw.models.get(id).ok_or_else(|| {
                    NoniusError::Config(format!(
                        "active model '{id}' was not found; register it in [models.\"{id}\"]"
                    ))
                })
            })
            .transpose()?;

        let active_provider = non_empty_environment(environment, "NONIUS_PROVIDER")
            .or_else(|| {
                profile
                    .filter(|_| active_model == configured_model)
                    .and_then(|profile| profile.provider.clone())
            })
            .or_else(|| active_model_config.map(|model| model.provider.clone()));
        if let (Some(provider), Some(model)) = (&active_provider, active_model_config) {
            if provider != &model.provider {
                return Err(NoniusError::Config(format!(
                    "active provider '{provider}' does not match provider '{}' for the active model",
                    model.provider
                )));
            }
        }

        let providers = raw
            .providers
            .into_iter()
            .map(|(id, provider)| {
                if id.trim().is_empty()
                    || provider
                        .base_url
                        .as_deref()
                        .is_some_and(|url| url.trim().is_empty())
                    || provider
                        .api_key_env
                        .as_deref()
                        .is_some_and(|name| !valid_environment_name(name))
                {
                    return Err(NoniusError::Config(format!(
                        "provider '{id}' has an invalid base_url or api_key_env"
                    )));
                }
                if let Some(protocol) = provider.protocol.as_deref() {
                    if !matches!(protocol, "openai" | "anthropic") {
                        return Err(NoniusError::Config(format!(
                            "provider '{id}' has unsupported protocol '{protocol}'; use \"openai\" or \"anthropic\""
                        )));
                    }
                }
                let api_key = provider
                    .api_key_env
                    .as_deref()
                    .and_then(|name| environment.get(name))
                    .filter(|value| !value.is_empty())
                    .cloned();
                Ok((
                    id,
                    ProviderConfig {
                        base_url: provider.base_url,
                        protocol: provider.protocol,
                        api_key_env: provider.api_key_env,
                        api_key_keyring: provider.api_key_keyring,
                        prompt_cache: provider.prompt_cache,
                        api_key,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;

        validate_mcp_settings(&mut raw.mcp, environment)?;
        validate_custom_tools(&raw.custom_tools)?;
        validate_hooks(&raw.hooks)?;
        raw.security.validate()?;
        Ok(Self {
            version: raw.version,
            active_profile,
            active_model,
            active_provider,
            profiles: raw.profiles,
            providers,
            models: raw.models,
            tui: raw.tui,
            sandbox: raw.sandbox,
            security: raw.security,
            mcp: raw.mcp,
            custom_tools: CustomToolSettings {
                tools: raw.custom_tools,
            },
            hooks: raw.hooks,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawConfig {
    version: u32,
    active_profile: Option<String>,
    default_model: Option<String>,
    providers: BTreeMap<String, RawProviderConfig>,
    models: BTreeMap<String, ModelConfig>,
    profiles: BTreeMap<String, ProfileConfig>,
    tui: TuiConfig,
    sandbox: SandboxSettings,
    security: SecuritySettings,
    mcp: McpSettings,
    #[serde(rename = "tools")]
    custom_tools: Vec<CustomToolConfig>,
    #[serde(default)]
    hooks: Vec<HookConfig>,
}

impl Default for RawConfig {
    fn default() -> Self {
        Self {
            version: migrate::CURRENT_CONFIG_VERSION,
            active_profile: None,
            default_model: None,
            providers: BTreeMap::new(),
            models: BTreeMap::new(),
            profiles: BTreeMap::new(),
            tui: TuiConfig::default(),
            sandbox: SandboxSettings::default(),
            security: SecuritySettings::default(),
            mcp: McpSettings::default(),
            custom_tools: Vec::new(),
            hooks: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawProviderConfig {
    base_url: Option<String>,
    protocol: Option<String>,
    api_key_env: Option<String>,
    api_key_keyring: bool,
    prompt_cache: bool,
}

fn validate_custom_tools(tools: &[CustomToolConfig]) -> Result<()> {
    let mut names = BTreeSet::new();
    for tool in tools {
        let name = tool.name.trim();
        let valid_name = !name.is_empty()
            && name.chars().count() <= 64
            && name
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_alphanumeric())
            && name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_');
        if !valid_name {
            return Err(NoniusError::Config(format!(
                "custom tool name '{name}' must be 1-64 ASCII letters, digits, or underscores, starting with a letter or digit"
            )));
        }
        if !names.insert(name.to_owned()) {
            return Err(NoniusError::Config(format!(
                "duplicate custom tool name '{name}'"
            )));
        }
        if tool.description.trim().is_empty() {
            return Err(NoniusError::Config(format!(
                "custom tool '{name}' must have a description"
            )));
        }
        if tool.description.chars().count() > 2_000 {
            return Err(NoniusError::Config(format!(
                "custom tool '{name}' description must not exceed 2000 characters"
            )));
        }
        if tool.command.trim().is_empty() {
            return Err(NoniusError::Config(format!(
                "custom tool '{name}' command must not be empty"
            )));
        }
        if tool.command.chars().count() > 8_192 {
            return Err(NoniusError::Config(format!(
                "custom tool '{name}' command must not exceed 8192 characters"
            )));
        }
        if tool.input_schema.trim().is_empty() {
            return Err(NoniusError::Config(format!(
                "custom tool '{name}' input_schema must not be empty"
            )));
        }
        let schema = match serde_json::from_str::<serde_json::Value>(&tool.input_schema) {
            Ok(schema) => schema,
            Err(error) => {
                return Err(NoniusError::Config(format!(
                    "custom tool '{name}' input_schema is not valid JSON: {error}"
                )))
            }
        };
        if !schema.is_object() {
            return Err(NoniusError::Config(format!(
                "custom tool '{name}' input_schema must be a JSON object"
            )));
        }
    }
    Ok(())
}

fn validate_hooks(hooks: &[HookConfig]) -> Result<()> {
    for hook in hooks {
        if !hook.enabled {
            continue;
        }
        let event = HookEvent::parse(&hook.event).ok_or_else(|| {
            NoniusError::Config(format!(
                "hook '{}' has unknown event '{}'; expected session_start, before_tool, after_tool, or on_message",
                hook.command.trim(),
                hook.event
            ))
        })?;
        if hook.command.trim().is_empty() {
            return Err(NoniusError::Config(format!(
                "hook for {} must not have an empty command",
                event.as_str()
            )));
        }
        if hook.command.chars().count() > 8_192 {
            return Err(NoniusError::Config(format!(
                "hook for {} command must not exceed 8192 characters",
                event.as_str()
            )));
        }
        if let Some(matcher) = &hook.matcher {
            if matcher.chars().count() > 512 {
                return Err(NoniusError::Config(format!(
                    "hook for {} 'match' must not exceed 512 characters",
                    event.as_str()
                )));
            }
            if matcher
                .chars()
                .any(|character| matches!(character, '\n' | '\r' | '\0'))
            {
                return Err(NoniusError::Config(format!(
                    "hook for {} 'match' must not contain control characters",
                    event.as_str()
                )));
            }
        }
        if !(100..=600_000).contains(&hook.timeout_ms) {
            return Err(NoniusError::Config(format!(
                "hook for {} timeout_ms must be between 100 and 600000",
                event.as_str()
            )));
        }
    }
    Ok(())
}

fn non_empty_environment(environment: &Environment, key: &str) -> Option<String> {
    environment
        .get(key)
        .filter(|value| !value.trim().is_empty())
        .cloned()
}

fn valid_environment_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn read_optional_file(path: Option<&Path>) -> Result<Option<String>> {
    let Some(path) = path else {
        return Ok(None);
    };
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(NoniusError::Config(format!(
            "could not read {}: {error}",
            path.display()
        ))),
    }
}

fn parse_config(source: &str, description: &str) -> Result<toml::Value> {
    let mut value: toml::Value = toml::from_str(source).map_err(|error| {
        NoniusError::Config(format!("{description} is not valid TOML: {error}"))
    })?;
    migrate::migrate(&mut value)
        .map_err(|error| NoniusError::Config(format!("{description}: {error}")))?;
    Ok(value)
}

fn merge_values(target: &mut toml::Value, overlay: toml::Value) {
    match (target, overlay) {
        (toml::Value::Table(target), toml::Value::Table(overlay)) => {
            for (key, value) in overlay {
                if let Some(existing) = target.get_mut(&key) {
                    merge_values(existing, value);
                } else {
                    target.insert(key, value);
                }
            }
        }
        (target, overlay) => *target = overlay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("nonius-config-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn loads_precedence_profiles_and_redacts_provider_secrets() {
        let temp = TempDir::new();
        let global = temp.0.join("global");
        let project = temp.0.join("project");
        fs::create_dir_all(&global).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(
            global.join("config.toml"),
            r#"
version = 1
default_model = "shared"
active_profile = "work"

[providers.openai]
base_url = "https://global.example/v1"
api_key_env = "OPENAI_API_KEY"

[models.shared]
provider = "openai"
context_window = 1000
max_output = 100
input_usd_per_mtok = 1.0

[models.other]
provider = "openai"

[profiles.work]
provider = "openai"
model = "shared"
"#,
        )
        .unwrap();
        fs::write(
            project.join("nonius.toml"),
            r#"
version = 1

[providers.openai]
base_url = "https://project.example/v1"

[models.shared]
context_window = 2000
output_usd_per_mtok = 3.0
"#,
        )
        .unwrap();
        fs::write(
            project.join(".env"),
            "OPENAI_API_KEY=dotenv-secret\nNONIUS_MODEL=shared\n",
        )
        .unwrap();

        let paths = ConfigPaths::from_roots(Some(&global), Some(&project));
        let process_environment = Environment::from([
            ("OPENAI_API_KEY".into(), "process-secret".into()),
            ("NONIUS_MODEL".into(), "other".into()),
        ]);
        let config = ConfigLoader::new(paths)
            .load_with_env(&process_environment)
            .unwrap();

        assert_eq!(config.active_profile.as_deref(), Some("work"));
        assert_eq!(config.active_model.as_deref(), Some("other"));
        assert_eq!(config.active_provider.as_deref(), Some("openai"));
        assert_eq!(
            config.providers["openai"].base_url.as_deref(),
            Some("https://project.example/v1")
        );
        assert_eq!(config.providers["openai"].api_key(), Some("process-secret"));
        assert_eq!(config.models["shared"].context_window, 2000);
        assert_eq!(config.models["shared"].input_usd_per_mtok, Some(1.0));
        assert_eq!(config.models["shared"].output_usd_per_mtok, Some(3.0));
        assert!(!format!("{config:?}").contains("process-secret"));
    }

    #[test]
    fn missing_configuration_files_produce_an_empty_valid_configuration() {
        let config = ConfigLoader::new(ConfigPaths::default())
            .load_with_env(&Environment::new())
            .unwrap();

        assert_eq!(config.version, migrate::CURRENT_CONFIG_VERSION);
        assert_eq!(config.active_model, None);
        assert!(config.models.is_empty());
    }

    #[test]
    fn model_override_routes_across_providers_and_checks_explicit_provider() {
        let raw = || {
            toml::from_str(
                r#"
version = 1
active_profile = "work"

[profiles.work]
model = "remote"
provider = "openai"

[models.remote]
provider = "openai"

[models.local]
provider = "ollama"
"#,
            )
            .unwrap()
        };
        let mut environment = Environment::from([("NONIUS_MODEL".into(), "local".into())]);
        let config = Config::from_raw(raw(), &environment).unwrap();
        assert_eq!(config.active_model.as_deref(), Some("local"));
        assert_eq!(config.active_provider.as_deref(), Some("ollama"));

        environment.insert("NONIUS_PROVIDER".into(), "openai".into());
        let error = Config::from_raw(raw(), &environment).unwrap_err();
        assert!(error
            .to_string()
            .contains("does not match provider 'ollama'"));
    }

    #[test]
    fn fallback_models_use_ordered_exact_ids_without_duplicates() {
        let source = r#"
version = 1
default_model = "primary"

[models.primary]
provider = "openai"
fallback_models = ["backup-b", "backup-a"]

[models.backup-a]
provider = "anthropic"

[models.backup-b]
provider = "ollama"
"#;
        assert_eq!(
            load(source).models["primary"].fallback_models,
            ["backup-b", "backup-a"]
        );
        for ids in [
            r#"["missing"]"#,
            r#"["primary"]"#,
            r#"["backup-a", "backup-a"]"#,
        ] {
            let invalid = source.replace(r#"["backup-b", "backup-a"]"#, ids);
            assert!(load_error(&invalid).contains("model 'primary' has invalid fallback"));
        }
    }

    #[test]
    fn prompt_cache_is_opt_in_for_each_provider() {
        let config = load(
            r#"
version = 1

[providers.anthropic]
prompt_cache = true

[providers.openai]

[providers.ollama]
prompt_cache = false
"#,
        );
        assert!(config.providers["anthropic"].prompt_cache);
        assert!(!config.providers["openai"].prompt_cache);
        assert!(!config.providers["ollama"].prompt_cache);
    }

    #[test]
    fn loads_security_defaults_and_rejects_invalid_cost_limits() {
        assert!(load("version = 1").security.audit_log);
        let config =
            load("version = 1\n[security]\naudit_log = false\nmax_session_cost_usd = 0.50");
        assert!(!config.security.audit_log);
        assert_eq!(config.security.max_session_cost_usd, Some(0.5));
        for limit in ["-1", "0", "inf", "nan"] {
            assert!(load_error(&format!(
                "version = 1\n[security]\nmax_session_cost_usd = {limit}"
            ))
            .contains("security.max_session_cost_usd"));
        }
    }

    #[test]
    fn reports_unknown_active_models_and_invalid_toml_with_context() {
        let unknown_model_environment =
            Environment::from([("NONIUS_MODEL".into(), "missing".into())]);
        let error = ConfigLoader::new(ConfigPaths::default())
            .load_with_env(&unknown_model_environment)
            .unwrap_err();
        assert!(error.to_string().contains("active model 'missing'"));

        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        let config_path = project.join("nonius.toml");
        fs::write(&config_path, "version = 'invalid'\n").unwrap();
        let paths = ConfigPaths::from_roots(None, Some(&project));
        let error = ConfigLoader::new(paths)
            .load_with_env(&Environment::new())
            .unwrap_err();
        assert!(error.to_string().contains("project configuration"));
        assert!(error.to_string().contains("integer"));
    }

    #[test]
    fn loads_tui_clipboard_settings_and_keeps_safe_defaults() {
        let defaults = ConfigLoader::new(ConfigPaths::default())
            .load_with_env(&Environment::new())
            .unwrap();
        assert_eq!(defaults.tui, TuiConfig::default());

        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("nonius.toml"),
            r#"
version = 1

[tui]
paste_burst = "off"
osc52 = "always"
copy_on_select = true
submit_key = "alt+enter"
"#,
        )
        .unwrap();
        let config = ConfigLoader::new(ConfigPaths::from_roots(None, Some(&project)))
            .load_with_env(&Environment::new())
            .unwrap();

        assert_eq!(config.tui.paste_burst, PasteBurstMode::Off);
        assert_eq!(config.tui.osc52, Osc52Mode::Always);
        assert!(config.tui.copy_on_select);
        assert_eq!(config.tui.submit_key, keybinds::SubmitKey::Alt);
    }

    #[test]
    fn rejects_unknown_tui_clipboard_modes() {
        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("nonius.toml"),
            "version = 1\n[tui]\nosc52 = \"unknown\"\n",
        )
        .unwrap();

        let error = ConfigLoader::new(ConfigPaths::from_roots(None, Some(&project)))
            .load_with_env(&Environment::new())
            .unwrap_err();
        assert!(error.to_string().contains("osc52"));
    }

    fn load(source: &str) -> Config {
        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("nonius.toml"), source).unwrap();
        ConfigLoader::new(ConfigPaths::from_roots(None, Some(&project)))
            .load_with_env(&Environment::new())
            .unwrap()
    }

    fn load_error(source: &str) -> String {
        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("nonius.toml"), source).unwrap();
        ConfigLoader::new(ConfigPaths::from_roots(None, Some(&project)))
            .load_with_env(&Environment::new())
            .unwrap_err()
            .to_string()
    }

    fn load_with(source: &str, environment: &[(&str, &str)]) -> Config {
        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("nonius.toml"), source).unwrap();
        let environment: Environment = environment
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        ConfigLoader::new(ConfigPaths::from_roots(None, Some(&project)))
            .load_with_env(&Environment::from_iter(environment))
            .unwrap()
    }

    #[test]
    fn parses_custom_tools() {
        let config = load(
            r#"
version = 1
[[tools]]
name = "deploy"
description = "Deploy an environment"
command = "./scripts/deploy.sh {env}"
input_schema = '''
{"type":"object","properties":{"env":{"type":"string"}},"required":["env"]}
'''
"#,
        );
        let tool = &config.custom_tools.tools[0];
        assert_eq!(tool.name, "deploy");
        assert_eq!(tool.command, "./scripts/deploy.sh {env}");
        let schema: serde_json::Value = serde_json::from_str(&tool.input_schema).unwrap();
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["required"][0], "env");
    }

    #[test]
    fn rejects_duplicate_custom_tools() {
        let error = load_error(
            r#"
version = 1
[[tools]]
name = "deploy"
description = "Deploy"
command = "./deploy.sh"
input_schema = '{"type":"object"}'
[[tools]]
name = "deploy"
description = "Deploy again"
command = "./deploy.sh"
input_schema = '{"type":"object"}'
"#,
        );
        assert!(
            error.contains("duplicate custom tool name 'deploy'"),
            "{error}"
        );
    }

    #[test]
    fn rejects_invalid_custom_tool_fields() {
        let error = load_error(
            r#"
version = 1
[[tools]]
name = "bad name"
description = "Deploy"
command = "./deploy.sh"
input_schema = '{"type":"object"}'
"#,
        );
        assert!(error.contains("custom tool name 'bad name'"), "{error}");

        let error = load_error(
            r#"
version = 1
[[tools]]
name = "deploy"
description = "Deploy"
command = "./deploy.sh"
input_schema = 'not-json'
"#,
        );
        assert!(error.contains("not valid JSON"), "{error}");

        let error = load_error(
            r#"
version = 1
[[tools]]
name = "deploy"
description = "Deploy"
command = "./deploy.sh"
input_schema = '[1,2]'
"#,
        );
        assert!(error.contains("must be a JSON object"), "{error}");
    }

    #[test]
    fn parses_http_mcp_server_and_resolves_its_token() {
        let config = load_with(
            r#"
version = 1
[mcp.servers.remote]
url = "https://mcp.example.com/mcp?tenant=acme"
headers = { "X-Tenant" = "acme" }
bearer_token_env = "NONIUS_TEST_MCP_TOKEN"
"#,
            &[("NONIUS_TEST_MCP_TOKEN", "secret-token")],
        );
        let server = &config.mcp.servers["remote"];
        assert_eq!(
            server.url.as_deref(),
            Some("https://mcp.example.com/mcp?tenant=acme")
        );
        assert_eq!(server.headers["X-Tenant"], "acme");
        assert_eq!(
            server.bearer_token_env.as_deref(),
            Some("NONIUS_TEST_MCP_TOKEN")
        );
        assert_eq!(server.bearer_token(), Some("secret-token"));
        assert_eq!(
            server.display_url().as_deref(),
            Some("https://mcp.example.com/mcp?redacted")
        );
    }

    #[test]
    fn rejects_ambiguous_or_incomplete_mcp_transports() {
        for source in [
            "version = 1\n[mcp.servers.bad]\n",
            "version = 1\n[mcp.servers.bad]\ncommand = \"x\"\nurl = \"https://example.com/mcp\"\n",
        ] {
            let error = load_error(source);
            assert!(error.contains("[mcp.servers.bad]"), "{error}");
        }
    }

    #[test]
    fn rejects_fields_from_the_other_transport() {
        for extra in ["args = [\"x\"]", "env = { A = \"b\" }", "cwd = \".\""] {
            let source = format!(
                "version = 1\n[mcp.servers.bad]\nurl = \"https://example.com/mcp\"\n{extra}\n"
            );
            let error = load_error(&source);
            assert!(error.contains("[mcp.servers.bad]"), "{extra}: {error}");
        }
        for extra in [
            "headers = { \"X-A\" = \"v\" }",
            "bearer_token_env = \"TOKEN\"",
        ] {
            let source = format!("version = 1\n[mcp.servers.bad]\ncommand = \"x\"\n{extra}\n");
            let error = load_error(&source);
            assert!(error.contains("[mcp.servers.bad]"), "{extra}: {error}");
        }
    }

    #[test]
    fn rejects_invalid_http_urls() {
        for url in [
            "ftp://example.com/mcp",
            "https://user:pass@example.com/mcp",
            "https://example.com/mcp#frag",
            "not a url",
        ] {
            let source = format!("version = 1\n[mcp.servers.bad]\nurl = \"{url}\"\n");
            let error = load_error(&source);
            assert!(error.contains("[mcp.servers.bad]"), "{url}: {error}");
        }
    }

    #[test]
    fn rejects_invalid_duplicate_and_reserved_headers() {
        for header in [
            "headers = { \"bad name\" = \"v\" }",
            "headers = { \"X-A\" = \"value\\r\\nX-B: v\" }",
            "headers = { \"Accept\" = \"text/plain\" }",
            "headers = { \"X-A\" = \"1\", \"x-a\" = \"2\" }",
            "headers = { \"Authorization\" = \"Bearer x\" }\nbearer_token_env = \"TOKEN\"",
        ] {
            let source = format!(
                "version = 1\n[mcp.servers.bad]\nurl = \"https://example.com/mcp\"\n{header}\n"
            );
            let error = load_error(&source);
            assert!(error.contains("[mcp.servers.bad]"), "{header}: {error}");
        }

        let error = load_error(
            "version = 1\n[mcp.servers.bad]\nurl = \"https://example.com/mcp\"\nbearer_token_env = \"1BAD\"\n",
        );
        assert!(error.contains("1BAD"), "{error}");
    }

    #[test]
    fn redacts_the_raw_url_and_query_from_messages() {
        let config = load_with(
            "version = 1\n[mcp.servers.remote]\nurl = \"https://mcp.example.com/mcp?token=query-secret\"\n",
            &[],
        );
        let message = "request failed for https://mcp.example.com/mcp?token=query-secret (token=query-secret)";
        let redacted = config.mcp.servers["remote"].redact_secrets(message);
        assert!(!redacted.contains("query-secret"), "{redacted}");
        assert!(redacted.contains("?redacted"), "{redacted}");
    }

    #[test]
    fn resolves_bearer_tokens_from_dotenv_and_treats_empty_as_absent() {
        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("nonius.toml"),
            "version = 1\n[mcp.servers.remote]\nurl = \"https://example.com/mcp\"\nbearer_token_env = \"NONIUS_TEST_MCP_TOKEN\"\n",
        )
        .unwrap();
        fs::write(project.join(".env"), "NONIUS_TEST_MCP_TOKEN=from-dotenv\n").unwrap();
        let config = ConfigLoader::new(ConfigPaths::from_roots(None, Some(&project)))
            .load_with_env(&Environment::new())
            .unwrap();
        assert_eq!(
            config.mcp.servers["remote"].bearer_token(),
            Some("from-dotenv")
        );

        let config = load_with(
            "version = 1\n[mcp.servers.remote]\nurl = \"https://example.com/mcp\"\nbearer_token_env = \"NONIUS_TEST_MCP_TOKEN\"\n",
            &[("NONIUS_TEST_MCP_TOKEN", "")],
        );
        assert_eq!(config.mcp.servers["remote"].bearer_token(), None);
    }

    #[test]
    fn marks_plain_http_with_credentials_for_doctor() {
        let config = load_with(
            "version = 1\n[mcp.servers.remote]\nurl = \"http://192.0.2.10/mcp\"\nheaders = { \"X-Tenant\" = \"acme\" }\n",
            &[],
        );
        assert!(config.mcp.servers["remote"].sends_secrets_over_plain_http());

        let config = load_with(
            "version = 1\n[mcp.servers.local]\nurl = \"http://127.0.0.1:8080/mcp\"\nheaders = { \"X-Tenant\" = \"acme\" }\n",
            &[],
        );
        assert!(!config.mcp.servers["local"].sends_secrets_over_plain_http());
    }

    #[test]
    fn detects_plain_http_to_a_remote_host_without_secrets() {
        let config = load_with(
            "version = 1\n[mcp.servers.remote]\nurl = \"http://192.0.2.10/mcp\"\n",
            &[],
        );
        assert!(config.mcp.servers["remote"].url_is_remote_plain_http());

        let config = load_with(
            "version = 1\n[mcp.servers.local]\nurl = \"http://127.0.0.1:8080/mcp\"\n",
            &[],
        );
        assert!(!config.mcp.servers["local"].url_is_remote_plain_http());
    }

    #[test]
    fn accepts_registered_oauth_only_for_compatible_http_servers() {
        let config = load_with(
            r#"version = 1
[mcp.servers.remote]
url = "https://example.com/mcp"
oauth_client_id = "registered"
oauth_callback_port = 41237
"#,
            &[],
        );
        let settings = &config.mcp.servers["remote"];
        assert_eq!(settings.oauth_client_id.as_deref(), Some("registered"));
        assert_eq!(settings.oauth_callback_port, Some(41237));
        let error = load_error(
            r#"version = 1
[mcp.servers.remote]
url = "https://example.com/mcp"
oauth_client_id = "registered"
bearer_token_env = "NONIUS_TEST_TOKEN"
"#,
        );
        assert!(error.contains("registered OAuth"));
    }

    #[test]
    fn mcp_server_debug_redacts_headers_and_token() {
        let mut headers = std::collections::BTreeMap::new();
        headers.insert("X-Secret".to_string(), "header-secret".to_string());
        let server = McpServerConfig {
            headers,
            bearer_token_env: Some("TOKEN".to_string()),
            ..McpServerConfig::default()
        }
        .with_bearer_token(Some("bearer-secret".to_string()));
        let text = format!("{server:?}");
        assert!(!text.contains("header-secret"), "{text}");
        assert!(!text.contains("bearer-secret"), "{text}");
        assert!(text.contains("[REDACTED]"), "{text}");
    }

    #[test]
    fn parses_mcp_and_sandbox_settings() {
        let config = load(
            r#"
version = 1
[sandbox]
policy = "read-only"
[mcp.servers.filesystem]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
env = { TOKEN = "secret" }
cwd = "sub"
[mcp.servers.off]
enabled = false
"#,
        );
        assert_eq!(config.sandbox.policy, SandboxSetting::ReadOnly);
        let filesystem = &config.mcp.servers["filesystem"];
        assert!(filesystem.enabled);
        assert_eq!(filesystem.command.as_deref(), Some("npx"));
        assert_eq!(filesystem.args.len(), 3);
        assert_eq!(filesystem.env["TOKEN"], "secret");
        assert_eq!(filesystem.cwd.as_deref(), Some("sub"));
        assert!(!config.mcp.servers["off"].enabled);
    }

    #[test]
    fn rejects_an_enabled_mcp_server_without_command() {
        let error = load_error("version = 1\n[mcp.servers.bad]\nargs = []\n");
        assert!(error.contains("[mcp.servers.bad]"), "{error}");
    }

    #[test]
    fn rejects_invalid_mcp_env_names_and_unknown_policy() {
        let error = load_error(
            "version = 1\n[mcp.servers.bad]\ncommand = \"x\"\nenv = { \"1BAD\" = \"v\" }\n",
        );
        assert!(error.contains("1BAD"), "{error}");
        let error = load_error("version = 1\n[sandbox]\npolicy = \"sandboxed\"\n");
        assert!(error.contains("sandbox"), "{error}");
    }

    #[test]
    fn mcp_server_debug_redacts_env_values() {
        let mut env = std::collections::BTreeMap::new();
        env.insert("TOKEN".to_string(), "super-secret".to_string());
        let server = McpServerConfig {
            env,
            ..McpServerConfig::default()
        };
        let text = format!("{server:?}");
        assert!(!text.contains("super-secret"), "{text}");
        assert!(text.contains("[REDACTED]"), "{text}");
    }

    const OVERRIDE_GLOBAL: &str = r#"
version = 1
default_model = "m"

[providers.mine]

[models.m]
provider = "mine"
"#;

    #[test]
    fn load_with_overrides_merges_project_over_global() {
        let project = r#"
version = 1

[providers.project]

[models.m]
provider = "project"
"#;
        let temp = TempDir::new();
        let loader =
            ConfigLoader::new(ConfigPaths::from_roots(None, Some(&temp.0.join("project"))));

        let config = loader
            .load_with_overrides(Some(OVERRIDE_GLOBAL), Some(project), &Environment::new())
            .unwrap();

        assert_eq!(config.active_model.as_deref(), Some("m"));
        assert_eq!(config.active_provider.as_deref(), Some("project"));
        assert_eq!(config.providers.len(), 2);
    }

    #[test]
    fn load_with_overrides_rejects_an_active_provider_mismatch() {
        let loader = ConfigLoader::new(ConfigPaths::from_roots(None, Some(Path::new("project"))));
        let environment = Environment::from([("NONIUS_PROVIDER".into(), "other".into())]);
        let error = loader
            .load_with_overrides(Some(OVERRIDE_GLOBAL), None, &environment)
            .unwrap_err();
        assert!(error.to_string().contains("does not match"));
    }

    #[test]
    fn config_example_template_parses_with_unconfigured_defaults() {
        let template = include_str!("../../../config.example.toml");
        let loader = ConfigLoader::new(ConfigPaths::from_roots(None, None));
        let config = loader
            .load_with_overrides(Some(template), None, &Environment::new())
            .expect("config.example.toml must parse cleanly");

        assert_eq!(config.version, migrate::CURRENT_CONFIG_VERSION);
        assert!(config.active_profile.is_none());
        assert!(config.active_model.is_none());
        assert!(config.active_provider.is_none());
        assert!(config.providers.is_empty());
        assert!(config.models.is_empty());
        assert_eq!(config.sandbox.policy, SandboxSetting::WorkspaceWrite);
        assert!(config.security.audit_log);
        assert!(config.security.max_session_cost_usd.is_none());
        assert_eq!(config.tui.submit_key, keybinds::SubmitKey::Enter);
        assert_eq!(config.tui.paste_burst, PasteBurstMode::Auto);
        assert_eq!(config.tui.osc52, Osc52Mode::Auto);
        assert!(config.tui.copy_on_select);
        assert!(config.mcp.servers.is_empty());
        assert!(config.custom_tools.tools.is_empty());
        assert!(config.hooks.is_empty());
    }

    #[test]
    fn ensure_default_global_config_creates_once_and_preserves_existing() {
        let temp = TempDir::new();
        let path = temp.0.join("nested").join("config.toml");

        assert!(ensure_default_global_config(&path).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700);
        }
        let created = fs::read_to_string(&path).unwrap();
        assert_eq!(created, DEFAULT_CONFIG_TEMPLATE);

        let loader = ConfigLoader::new(ConfigPaths::from_roots(path.parent(), None));
        let parsed = loader.load_with_env(&Environment::new()).unwrap();
        assert_eq!(parsed.version, migrate::CURRENT_CONFIG_VERSION);
        assert!(parsed.active_model.is_none());
        assert!(parsed.active_provider.is_none());
        assert!(parsed.providers.is_empty());

        // Existing file is never overwritten or modified.
        let custom = "version = 1\n# user custom content\n";
        fs::write(&path, custom).unwrap();
        assert!(!ensure_default_global_config(&path).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), custom);
    }

    #[test]
    fn ensure_default_global_config_returns_err_when_parent_is_a_file() {
        let temp = TempDir::new();
        let blocker = temp.0.join("not-a-dir");
        fs::write(&blocker, "blocker").unwrap();
        let path = blocker.join("config.toml");

        let result = ensure_default_global_config(&path);
        assert!(result.is_err());
    }
}
