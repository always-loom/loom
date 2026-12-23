//! Provider setup orchestration: presets, provider IDs, key storage, model
//! discovery, and configuration writes.
//!
//! The CLI and TUI provide only the UI. This module owns endpoint normalization,
//! ID/model conflicts, credential preflight, and save-key-before-write ordering
//! so both entry points behave consistently.

pub use nonius_config::update::ModelMetadata;
use nonius_config::{
    env::{merge, parse_dotenv, Environment},
    paths::ConfigPaths,
    update::{self, CredentialFields, ProviderUpdate},
    Config, ConfigLoader,
};
use nonius_protocol::{NoniusError, Result};
pub use nonius_provider::discovery::DiscoveredModel;
use nonius_provider::discovery::{self, Flavor};
use std::{fs, io::ErrorKind, path::Path};

/// Provider preset available to users.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    OpenAi,
    Anthropic,
    Gemini,
    Ollama,
    Custom,
    CustomAnthropic,
}

/// All presets in display order.
pub const PRESETS: [Preset; 6] = [
    Preset::OpenAi,
    Preset::Anthropic,
    Preset::Gemini,
    Preset::Ollama,
    Preset::Custom,
    Preset::CustomAnthropic,
];

impl Preset {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "openai" => Ok(Self::OpenAi),
            "anthropic" => Ok(Self::Anthropic),
            "gemini" | "google" => Ok(Self::Gemini),
            "ollama" => Ok(Self::Ollama),
            "custom" => Ok(Self::Custom),
            "custom-anthropic" | "anthropic-compatible" => Ok(Self::CustomAnthropic),
            other => Err(NoniusError::Config(format!(
                "unknown provider '{other}'; choose openai, anthropic, gemini, ollama, custom, or custom-anthropic"
            ))),
        }
    }

    /// Fixed provider ID for built-in presets; `None` for Custom.
    pub fn fixed_id(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("openai"),
            Self::Anthropic => Some("anthropic"),
            Self::Gemini => Some("gemini"),
            Self::Ollama => Some("ollama"),
            Self::Custom | Self::CustomAnthropic => None,
        }
    }

    pub fn flavor(self) -> Flavor {
        match self {
            Self::OpenAi | Self::Custom => Flavor::OpenAi,
            Self::Anthropic | Self::CustomAnthropic => Flavor::Anthropic,
            Self::Gemini => Flavor::Gemini,
            Self::Ollama => Flavor::Ollama,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Gemini => "Google Gemini",
            Self::Ollama => "Ollama (local)",
            Self::Custom => "Custom endpoint (OpenAI-compatible)",
            Self::CustomAnthropic => "Custom endpoint (Anthropic-compatible)",
        }
    }

    /// Standard environment variable for a built-in preset key.
    pub fn env_var(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("OPENAI_API_KEY"),
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::Gemini => Some("GEMINI_API_KEY"),
            Self::Ollama | Self::Custom | Self::CustomAnthropic => None,
        }
    }

    /// Default model offered when discovery fails.
    pub fn default_model(self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("gpt-4.1"),
            Self::Anthropic => Some("claude-sonnet-4-5"),
            Self::Gemini => Some("gemini-2.5-pro"),
            Self::Ollama => Some("llama3.2"),
            Self::Custom | Self::CustomAnthropic => None,
        }
    }

    /// Whether this preset is a custom endpoint that requires a URL.
    pub fn is_custom(self) -> bool {
        matches!(self, Self::Custom | Self::CustomAnthropic)
    }

    /// Default chat base URL for this preset.
    pub fn default_endpoint(self) -> &'static str {
        discovery::default_chat_root(self.flavor())
    }
}

/// API key source selected by the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Credential {
    /// New key to save in the OS keyring.
    Key(String),
    /// Name of the environment variable containing the key.
    Env(String),
    /// Key already stored in the keyring, or no key for Ollama.
    Existing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddProviderRequest {
    pub preset: Preset,
    pub endpoint: Option<String>,
    pub id: Option<String>,
    pub credential: Credential,
}

/// Key location recorded in the configuration after setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeySource {
    Keyring,
    Environment(String),
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddProviderOutcome {
    pub provider_id: String,
    pub base_url: Option<String>,
    pub model: String,
    pub key_source: KeySource,
    pub warnings: Vec<String>,
}

/// Saved provider shown in the "Add model…" dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderChoice {
    pub id: String,
    pub base_url: Option<String>,
}

/// Everything needed to request a model list without borrowing `Core`.
#[derive(Clone)]
pub struct DiscoveryTarget {
    pub flavor: Flavor,
    pub endpoint: Option<String>,
    pub key: Option<String>,
}

impl std::fmt::Debug for DiscoveryTarget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DiscoveryTarget")
            .field("flavor", &self.flavor)
            .field("endpoint", &self.endpoint)
            .field("key", &self.key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Key storage that can be replaced in tests.
pub trait KeyStore: Send + Sync {
    fn store(&self, provider_id: &str, key: &str) -> Result<()>;
    fn load(&self, provider_id: &str) -> Result<Option<String>>;
}

/// `KeyStore` berbasis OS keyring.
pub struct KeyringStore;

impl KeyStore for KeyringStore {
    fn store(&self, provider_id: &str, key: &str) -> Result<()> {
        nonius_auth::keyring::store(provider_id, key.to_owned(), None)
    }

    fn load(&self, provider_id: &str) -> Result<Option<String>> {
        nonius_auth::keyring::load(provider_id)
    }
}

/// Provider ID and `base_url` to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedProvider {
    pub id: String,
    pub base_url: Option<String>,
}

/// Preset chat base URL; normalize the default endpoint to `None`.
pub fn chat_base(preset: Preset, endpoint: Option<&str>) -> Result<Option<String>> {
    let endpoint = endpoint.map(str::trim).filter(|value| !value.is_empty());
    if preset.is_custom() && endpoint.is_none() {
        return Err(NoniusError::Config(
            "a custom provider needs an endpoint URL, e.g. https://api.example.com/v1".into(),
        ));
    }
    let root = discovery::chat_root(preset.flavor(), endpoint)?;
    if !preset.is_custom() {
        let default = discovery::default_chat_root(preset.flavor());
        if root.as_deref().map(trim_slash) == Some(trim_slash(default)) {
            return Ok(None);
        }
    }
    Ok(root)
}

/// Custom provider ID derived from the endpoint host and port.
pub fn slug_for(endpoint: &str) -> Result<String> {
    let url = reqwest_url(endpoint)?;
    let host = url.host_str().unwrap_or_default();
    let mut raw = format!("custom-{host}");
    if let Some(port) = url.port() {
        raw.push_str(&format!("-{port}"));
    }
    let mut slug = String::with_capacity(raw.len());
    for character in raw.chars() {
        let character = if character.is_ascii_alphanumeric() {
            character.to_ascii_lowercase()
        } else {
            '-'
        };
        if !(character == '-' && slug.ends_with('-')) {
            slug.push(character);
        }
    }
    Ok(slug.trim_matches('-').to_owned())
}

/// Determine the provider ID and `base_url` without writing anything.
pub fn prepare_provider(config: &Config, request: &AddProviderRequest) -> Result<PreparedProvider> {
    let root = chat_base(request.preset, request.endpoint.as_deref())?;
    if let Some(id) = request.preset.fixed_id() {
        let Some(existing) = config.providers.get(id) else {
            return Ok(PreparedProvider {
                id: id.to_owned(),
                base_url: root,
            });
        };
        let existing_root = chat_base(request.preset, existing.base_url.as_deref())
            .unwrap_or_else(|_| existing.base_url.clone());
        // An empty endpoint means the saved endpoint is used.
        let endpoint_given = request
            .endpoint
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty());
        if endpoint_given
            && root.as_deref().map(trim_slash) != existing_root.as_deref().map(trim_slash)
        {
            return Err(NoniusError::Config(format!(
                "provider '{id}' is already configured with a different endpoint; use the custom preset with --id to add another endpoint"
            )));
        }
        return Ok(PreparedProvider {
            id: id.to_owned(),
            base_url: existing.base_url.clone(),
        });
    }

    let root = root.unwrap_or_default();
    if let Some(id) = request.id.as_deref().map(str::trim) {
        validate_provider_id(id)?;
        return match config.providers.get(id) {
            None => Ok(PreparedProvider {
                id: id.to_owned(),
                base_url: Some(root),
            }),
            Some(existing) if provider_root(id, existing) == trim_slash(&root) => {
                Ok(PreparedProvider {
                    id: id.to_owned(),
                    base_url: existing.base_url.clone(),
                })
            }
            Some(_) => Err(NoniusError::Config(format!(
                "provider '{id}' already uses a different endpoint; choose another --id"
            ))),
        };
    }

    if let Some((id, existing)) = config
        .providers
        .iter()
        .find(|(id, provider)| provider_root(id, provider) == trim_slash(&root))
    {
        return Ok(PreparedProvider {
            id: id.clone(),
            base_url: existing.base_url.clone(),
        });
    }
    let slug = slug_for(&root)?;
    if config.providers.contains_key(&slug) {
        return Err(NoniusError::Config(format!(
            "provider '{slug}' already uses a different endpoint; pass --id to choose another provider ID"
        )));
    }
    Ok(PreparedProvider {
        id: slug,
        base_url: Some(root),
    })
}

/// Merge the process environment with the project `.env` in the working directory.
pub fn local_environment() -> Result<Environment> {
    let process: Environment = std::env::vars().collect();
    let paths = local_paths()?;
    let dotenv = match paths.dotenv.as_deref().map(read_optional).transpose()? {
        Some(Some(source)) => parse_dotenv(&source)?,
        _ => Environment::new(),
    };
    Ok(merge(dotenv, &process))
}

pub fn local_paths() -> Result<ConfigPaths> {
    ConfigPaths::discover(&std::env::vars().collect(), None)
}

pub fn load_config_here() -> Result<Config> {
    ConfigLoader::new(local_paths()?).load_with_env(&std::env::vars().collect())
}

/// Load effective local configuration, including keys from the OS keyring.
pub fn load_config_resolved_here() -> Result<Config> {
    let mut config = load_config_here()?;
    nonius_auth::api_keys::resolve_keyring(&mut config)?;
    Ok(config)
}

pub fn prepare_provider_here(request: &AddProviderRequest) -> Result<PreparedProvider> {
    prepare_provider(&load_config_here()?, request)
}

/// Request the model list from the discovery target.
pub async fn discover_target(target: DiscoveryTarget) -> Result<Vec<String>> {
    discovery::discover_models(
        target.flavor,
        target.endpoint.as_deref(),
        target.key.as_deref(),
    )
    .await
}

/// Request the model list and metadata from the discovery target.
pub async fn discover_target_details(target: DiscoveryTarget) -> Result<Vec<DiscoveredModel>> {
    discovery::discover_model_details(
        target.flavor,
        target.endpoint.as_deref(),
        target.key.as_deref(),
    )
    .await
}

/// Convert discovered metadata into [`ModelMetadata`] for TOML.
pub fn metadata_from_discovered(model: &DiscoveredModel) -> ModelMetadata {
    ModelMetadata {
        context_window: model.context_window,
        max_output: model.max_output,
        supports_images: model.supports_images,
        supports_pdf: model.supports_pdf,
        // Discovery gateways often omit reliable tool-support metadata.
        // New models default to config support (true); users can disable it in TOML.
        supports_tools: None,
    }
}

pub fn target_for_request(request: &AddProviderRequest, key: Option<String>) -> DiscoveryTarget {
    DiscoveryTarget {
        flavor: request.preset.flavor(),
        endpoint: request
            .endpoint
            .clone()
            .filter(|value| !value.trim().is_empty()),
        key,
    }
}

/// Discovery target for a provider already in the configuration.
pub fn target_for_saved(config: &Config, provider_id: &str) -> Result<DiscoveryTarget> {
    let provider = config.providers.get(provider_id).ok_or_else(|| {
        NoniusError::Config(format!("provider '{provider_id}' is not configured"))
    })?;
    let flavor = flavor_for_config(config, provider_id);
    let key = provider.api_key().map(str::to_owned);
    if key.is_none() && flavor != Flavor::Ollama {
        return Err(NoniusError::Config(format!(
            "No API key available for provider '{provider_id}'; run `nonius auth store {provider_id}` or set api_key_env"
        )));
    }
    Ok(DiscoveryTarget {
        flavor,
        endpoint: provider.base_url.clone(),
        key,
    })
}

/// Protocol used by the router for a provider ID.
pub fn flavor_for_provider(provider_id: &str) -> Flavor {
    match provider_id {
        "anthropic" => Flavor::Anthropic,
        "gemini" => Flavor::Gemini,
        "ollama" => Flavor::Ollama,
        _ => Flavor::OpenAi,
    }
}

/// Effective protocol from `[providers.<id>]`, accounting for the `protocol` field.
pub fn flavor_for_config(config: &Config, provider_id: &str) -> Flavor {
    if config
        .providers
        .get(provider_id)
        .and_then(|provider| provider.protocol.as_deref())
        == Some("anthropic")
    {
        return Flavor::Anthropic;
    }
    flavor_for_provider(provider_id)
}

/// Reject model IDs that are unsafe to write to TOML or use in the CLI/TUI.
pub fn validate_model_id(model: &str) -> Result<()> {
    let valid = !model.trim().is_empty()
        && model.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | ':' | '/')
        });
    if valid {
        Ok(())
    } else {
        Err(NoniusError::Config(format!(
            "model ID '{model}' is invalid; use letters, digits, '.', '-', '_', ':', or '/'"
        )))
    }
}

/// Generate a unique local name; prefix it with the provider when another provider owns the remote ID.
pub fn local_model_id(config: &Config, provider_id: &str, model: &str) -> Result<String> {
    validate_model_id(model)?;
    if config
        .models
        .get(model)
        .is_none_or(|existing| existing.provider == provider_id)
    {
        return Ok(model.to_owned());
    }
    let qualified = format!("{provider_id}::{model}");
    if config
        .models
        .get(&qualified)
        .is_some_and(|existing| existing.provider != provider_id)
    {
        return Err(NoniusError::Config(format!(
            "model '{qualified}' is already registered for another provider"
        )));
    }
    Ok(qualified)
}

/// Save the provider and first model to global configuration after preflight succeeds.
pub fn install_provider(
    paths: &ConfigPaths,
    environment: &Environment,
    request: &AddProviderRequest,
    model: &str,
    key_store: &dyn KeyStore,
) -> Result<AddProviderOutcome> {
    install_provider_with_metadata(
        paths,
        environment,
        request,
        model,
        &ModelMetadata::default(),
        key_store,
    )
}

/// [`install_provider`] variant that also saves discovered model metadata.
pub fn install_provider_with_metadata(
    paths: &ConfigPaths,
    environment: &Environment,
    request: &AddProviderRequest,
    model: &str,
    metadata: &ModelMetadata,
    key_store: &dyn KeyStore,
) -> Result<AddProviderOutcome> {
    install_provider_batch_with_metadata(
        paths,
        environment,
        request,
        &[(model.to_owned(), metadata.clone())],
        key_store,
    )
}

/// Save the provider and all selected models in one configuration write.
pub fn install_provider_batch_with_metadata(
    paths: &ConfigPaths,
    environment: &Environment,
    request: &AddProviderRequest,
    models: &[(String, ModelMetadata)],
    key_store: &dyn KeyStore,
) -> Result<AddProviderOutcome> {
    let (model, metadata) = models
        .first()
        .ok_or_else(|| NoniusError::Config("select at least one model".into()))?;
    let global_path = paths.global_config.as_deref().ok_or_else(|| {
        NoniusError::Config("cannot find the Nonius config directory; set NONIUS_HOME".into())
    })?;
    let global = read_optional(global_path)?;
    let project = paths
        .project_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let loader = ConfigLoader::new(paths.clone());
    let current = loader.load_with_overrides(global.as_deref(), project.as_deref(), environment)?;

    let prepared = prepare_provider(&current, request)?;
    let model = local_model_id(&current, &prepared.id, model)?;

    let flavor = request.preset.flavor();
    let (fields, key_source) = match &request.credential {
        Credential::Key(_) => (CredentialFields::Keyring, KeySource::Keyring),
        Credential::Env(variable) => (
            CredentialFields::Environment(variable),
            KeySource::Environment(variable.clone()),
        ),
        Credential::Existing if flavor == Flavor::Ollama => {
            (CredentialFields::None, KeySource::None)
        }
        Credential::Existing => (CredentialFields::Keyring, KeySource::Keyring),
    };
    let mut proposed = update::apply_provider_with_metadata(
        global.as_deref(),
        &ProviderUpdate {
            id: &prepared.id,
            base_url: prepared.base_url.as_deref(),
            protocol: (request.preset == Preset::CustomAnthropic).then_some("anthropic"),
            credential: fields,
            model: &model,
        },
        metadata,
    )?;
    for (additional, metadata) in models.iter().skip(1) {
        let additional = local_model_id(&current, &prepared.id, additional)?;
        proposed =
            update::apply_model_with_metadata(&proposed, &prepared.id, &additional, metadata)?;
    }
    let validated = loader.load_with_overrides(Some(&proposed), project.as_deref(), environment)?;

    // Preflight credentials before saving the key or touching files.
    match &request.credential {
        Credential::Key(key) if key.trim().is_empty() || key.contains(char::is_control) => {
            return Err(NoniusError::Config(
                "the API key is empty or invalid".into(),
            ));
        }
        Credential::Key(_) => {}
        Credential::Env(variable) => {
            let available = validated
                .providers
                .get(&prepared.id)
                .and_then(|provider| provider.api_key())
                .is_some();
            if !available && flavor != Flavor::Ollama {
                return Err(NoniusError::Config(format!(
                    "environment variable '{variable}' is not set or empty"
                )));
            }
        }
        Credential::Existing if flavor == Flavor::Ollama => {}
        Credential::Existing => {
            if key_store.load(&prepared.id)?.is_none() {
                return Err(NoniusError::Config(format!(
                    "no stored API key for provider '{}'; enter a key or set api_key_env",
                    prepared.id
                )));
            }
        }
    }

    if let Credential::Key(key) = &request.credential {
        key_store.store(&prepared.id, key.trim()).map_err(|error| {
            NoniusError::Config(format!(
                "the credential store is unavailable ({error}); unlock it or set `api_key_env`"
            ))
        })?;
    }
    update::write_atomic(global_path, &proposed).map_err(|error| {
        NoniusError::Config(format!(
            "could not write {}: {error}",
            global_path.display()
        ))
    })?;

    let mut warnings = Vec::new();
    if validated.active_model.as_deref() != Some(model.as_str()) {
        warnings.push(format!(
            "the active model is still '{}' because NONIUS_MODEL, a profile, or the project config overrides default_model",
            validated.active_model.as_deref().unwrap_or("none")
        ));
    }
    Ok(AddProviderOutcome {
        provider_id: prepared.id,
        base_url: prepared.base_url,
        model,
        key_source,
        warnings,
    })
}

pub fn install_provider_here(
    request: &AddProviderRequest,
    model: &str,
    key_store: &dyn KeyStore,
) -> Result<AddProviderOutcome> {
    install_provider(
        &local_paths()?,
        &local_environment()?,
        request,
        model,
        key_store,
    )
}

pub fn install_provider_here_with_metadata(
    request: &AddProviderRequest,
    model: &str,
    metadata: &ModelMetadata,
    key_store: &dyn KeyStore,
) -> Result<AddProviderOutcome> {
    install_provider_with_metadata(
        &local_paths()?,
        &local_environment()?,
        request,
        model,
        metadata,
        key_store,
    )
}

/// Add a model to a saved provider without changing the provider or default.
pub fn install_model(
    paths: &ConfigPaths,
    environment: &Environment,
    provider_id: &str,
    model: &str,
) -> Result<()> {
    install_model_with_metadata(
        paths,
        environment,
        provider_id,
        model,
        &ModelMetadata::default(),
    )
}

/// [`install_model`] variant that also saves discovered model metadata.
pub fn install_model_with_metadata(
    paths: &ConfigPaths,
    environment: &Environment,
    provider_id: &str,
    model: &str,
    metadata: &ModelMetadata,
) -> Result<()> {
    install_model_batch_with_metadata(
        paths,
        environment,
        provider_id,
        &[(model.to_owned(), metadata.clone())],
    )
}

/// Add all models to a saved provider in one configuration write.
pub fn install_model_batch_with_metadata(
    paths: &ConfigPaths,
    environment: &Environment,
    provider_id: &str,
    models: &[(String, ModelMetadata)],
) -> Result<()> {
    let (model, metadata) = models
        .first()
        .ok_or_else(|| NoniusError::Config("select at least one model".into()))?;
    let global = paths
        .global_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let project = paths
        .project_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let loader = ConfigLoader::new(paths.clone());
    let current = loader.load_with_overrides(global.as_deref(), project.as_deref(), environment)?;
    let model = local_model_id(&current, provider_id, model)?;

    let global_defines = global
        .as_deref()
        .is_some_and(|source| update::defines_provider(source, provider_id));
    let project_defines = project
        .as_deref()
        .is_some_and(|source| update::defines_provider(source, provider_id));
    let (path, proposed, validated) = if global_defines {
        let mut proposed = update::apply_model_with_metadata(
            global.as_deref().unwrap_or_default(),
            provider_id,
            &model,
            metadata,
        )?;
        for (additional, metadata) in models.iter().skip(1) {
            let additional = local_model_id(&current, provider_id, additional)?;
            proposed =
                update::apply_model_with_metadata(&proposed, provider_id, &additional, metadata)?;
        }
        let validated =
            loader.load_with_overrides(Some(&proposed), project.as_deref(), environment);
        (paths.global_config.as_deref(), proposed, validated)
    } else if project_defines {
        let mut proposed = update::apply_model_with_metadata(
            project.as_deref().unwrap_or_default(),
            provider_id,
            &model,
            metadata,
        )?;
        for (additional, metadata) in models.iter().skip(1) {
            let additional = local_model_id(&current, provider_id, additional)?;
            proposed =
                update::apply_model_with_metadata(&proposed, provider_id, &additional, metadata)?;
        }
        let validated = loader.load_with_overrides(global.as_deref(), Some(&proposed), environment);
        (paths.project_config.as_deref(), proposed, validated)
    } else {
        return Err(NoniusError::Config(format!(
            "provider '{provider_id}' is not configured; add it with /provider or `nonius provider add`"
        )));
    };
    validated?;
    let path = path.ok_or_else(|| NoniusError::Internal("config path disappeared".into()))?;
    update::write_atomic(path, &proposed).map_err(|error| {
        NoniusError::Config(format!("could not write {}: {error}", path.display()))
    })
}

/// Remove a provider and its models from the configuration layer that defines it.
pub fn remove_provider(
    paths: &ConfigPaths,
    environment: &Environment,
    provider_id: &str,
) -> Result<()> {
    let global = paths
        .global_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let project = paths
        .project_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let loader = ConfigLoader::new(paths.clone());

    let (path, proposed, validated) = if global
        .as_deref()
        .is_some_and(|source| update::defines_provider(source, provider_id))
    {
        let proposed = update::remove_provider(global.as_deref().unwrap_or_default(), provider_id)?;
        let validated =
            loader.load_with_overrides(Some(&proposed), project.as_deref(), environment);
        (paths.global_config.as_deref(), proposed, validated)
    } else if project
        .as_deref()
        .is_some_and(|source| update::defines_provider(source, provider_id))
    {
        let proposed =
            update::remove_provider(project.as_deref().unwrap_or_default(), provider_id)?;
        let validated = loader.load_with_overrides(global.as_deref(), Some(&proposed), environment);
        (paths.project_config.as_deref(), proposed, validated)
    } else {
        return Err(NoniusError::Config(format!(
            "provider '{provider_id}' is not configured"
        )));
    };
    validated?;
    let path = path.ok_or_else(|| NoniusError::Internal("config path disappeared".into()))?;
    update::write_atomic(path, &proposed).map_err(|error| {
        NoniusError::Config(format!("could not write {}: {error}", path.display()))
    })
}

pub fn remove_provider_here(provider_id: &str) -> Result<()> {
    remove_provider(&local_paths()?, &local_environment()?, provider_id)
}

/// Remove a model from the layer that defines it (global first, then project).
pub fn remove_model(paths: &ConfigPaths, environment: &Environment, model: &str) -> Result<()> {
    let global = paths
        .global_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let project = paths
        .project_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let loader = ConfigLoader::new(paths.clone());

    let (path, proposed, validated) = if let Some(source) = global.as_deref() {
        match update::remove_model(source, model) {
            Ok(proposed) => {
                let validated =
                    loader.load_with_overrides(Some(&proposed), project.as_deref(), environment);
                (paths.global_config.as_deref(), proposed, validated)
            }
            Err(_) => {
                let project_src = project.as_deref().ok_or_else(|| {
                    NoniusError::Config(format!("model '{model}' is not configured"))
                })?;
                let proposed = update::remove_model(project_src, model)?;
                let validated =
                    loader.load_with_overrides(global.as_deref(), Some(&proposed), environment);
                (paths.project_config.as_deref(), proposed, validated)
            }
        }
    } else if let Some(project_src) = project.as_deref() {
        let proposed = update::remove_model(project_src, model)?;
        let validated = loader.load_with_overrides(global.as_deref(), Some(&proposed), environment);
        (paths.project_config.as_deref(), proposed, validated)
    } else {
        return Err(NoniusError::Config(format!(
            "model '{model}' is not configured"
        )));
    };
    validated?;
    let path = path.ok_or_else(|| NoniusError::Internal("config path disappeared".into()))?;
    update::write_atomic(path, &proposed).map_err(|error| {
        NoniusError::Config(format!("could not write {}: {error}", path.display()))
    })
}

pub fn remove_model_here(model: &str) -> Result<()> {
    remove_model(&local_paths()?, &local_environment()?, model)
}

/// Set `default_model` in global configuration, or project configuration if global is absent.
pub fn set_default_model(
    paths: &ConfigPaths,
    environment: &Environment,
    model: &str,
) -> Result<()> {
    validate_model_id(model)?;
    let global = paths
        .global_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let project = paths
        .project_config
        .as_deref()
        .map(read_optional)
        .transpose()?
        .flatten();
    let loader = ConfigLoader::new(paths.clone());
    let current = loader.load_with_overrides(global.as_deref(), project.as_deref(), environment)?;
    if !current.models.contains_key(model) {
        return Err(NoniusError::Config(format!(
            "model '{model}' is not configured; add it first with `nonius provider add`"
        )));
    }
    let (path, proposed, validated) = if global.is_some() || paths.global_config.is_some() {
        let proposed = update::set_default_model(global.as_deref(), model)?;
        let validated =
            loader.load_with_overrides(Some(&proposed), project.as_deref(), environment);
        (paths.global_config.as_deref(), proposed, validated)
    } else {
        let proposed = update::set_default_model(project.as_deref(), model)?;
        let validated = loader.load_with_overrides(global.as_deref(), Some(&proposed), environment);
        (paths.project_config.as_deref(), proposed, validated)
    };
    validated?;
    let path = path.ok_or_else(|| NoniusError::Config("no configuration path available".into()))?;
    update::write_atomic(path, &proposed).map_err(|error| {
        NoniusError::Config(format!("could not write {}: {error}", path.display()))
    })
}

pub fn set_default_model_here(model: &str) -> Result<()> {
    set_default_model(&local_paths()?, &local_environment()?, model)
}

fn validate_provider_id(id: &str) -> Result<()> {
    let valid = !id.is_empty()
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'));
    if valid {
        Ok(())
    } else {
        Err(NoniusError::Config(format!(
            "provider ID '{id}' is invalid; use letters, digits, '-', or '_'"
        )))
    }
}

fn provider_root<'a>(id: &str, provider: &'a nonius_config::ProviderConfig) -> &'a str {
    match provider.base_url.as_deref() {
        Some(base_url) => trim_slash(base_url),
        None => trim_slash(discovery::default_chat_root(flavor_for_provider(id))),
    }
}

fn trim_slash(value: &str) -> &str {
    value.trim_end_matches('/')
}

fn reqwest_url(endpoint: &str) -> Result<url::Url> {
    url::Url::parse(endpoint.trim())
        .ok()
        .filter(|url| url.host_str().is_some_and(|host| !host.is_empty()))
        .ok_or_else(|| NoniusError::Config(format!("invalid endpoint '{endpoint}'")))
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(source) => Ok(Some(source)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(NoniusError::Config(format!(
            "could not read {}: {error}",
            path.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        path::PathBuf,
        sync::{
            atomic::{AtomicU64, Ordering},
            Mutex,
        },
    };

    #[test]
    fn discovered_tool_support_uses_enabled_default() {
        let metadata = metadata_from_discovered(&DiscoveredModel {
            id: "solar-mini4".into(),
            supports_tools: Some(false),
            ..DiscoveredModel::default()
        });

        assert_eq!(metadata.supports_tools, None);
        assert!(nonius_config::ModelConfig::default().supports_tools);
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "nonius-provider-setup-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(path.join("home")).unwrap();
            fs::create_dir_all(path.join("project")).unwrap();
            Self(path)
        }

        fn paths(&self) -> ConfigPaths {
            ConfigPaths::from_roots(Some(&self.0.join("home")), Some(&self.0.join("project")))
        }

        fn global(&self) -> PathBuf {
            self.0.join("home").join("config.toml")
        }

        fn project(&self) -> PathBuf {
            self.0.join("project").join("nonius.toml")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Default)]
    struct MemoryKeyStore {
        keys: Mutex<BTreeMap<String, String>>,
        fail: bool,
    }

    impl KeyStore for MemoryKeyStore {
        fn store(&self, provider_id: &str, key: &str) -> Result<()> {
            if self.fail {
                return Err(NoniusError::Config("keyring locked".into()));
            }
            self.keys
                .lock()
                .unwrap()
                .insert(provider_id.into(), key.into());
            Ok(())
        }

        fn load(&self, provider_id: &str) -> Result<Option<String>> {
            Ok(self.keys.lock().unwrap().get(provider_id).cloned())
        }
    }

    fn config_from(source: &str) -> Config {
        ConfigLoader::new(ConfigPaths::default())
            .load_with_overrides(Some(source), None, &Environment::new())
            .unwrap()
    }

    fn custom(endpoint: &str, id: Option<&str>) -> AddProviderRequest {
        AddProviderRequest {
            preset: Preset::Custom,
            endpoint: Some(endpoint.into()),
            id: id.map(str::to_owned),
            credential: Credential::Key("secret".into()),
        }
    }

    fn openai_key() -> AddProviderRequest {
        AddProviderRequest {
            preset: Preset::OpenAi,
            endpoint: None,
            id: None,
            credential: Credential::Key("sk-test".into()),
        }
    }

    #[test]
    fn presets_map_to_provider_ids_and_flavors() {
        assert_eq!(Preset::OpenAi.fixed_id(), Some("openai"));
        assert_eq!(Preset::Custom.fixed_id(), None);
        assert_eq!(Preset::Custom.flavor(), Flavor::OpenAi);
        assert_eq!(Preset::parse("Anthropic").unwrap(), Preset::Anthropic);
        assert!(Preset::parse("nope").is_err());
        assert_eq!(Preset::Gemini.env_var(), Some("GEMINI_API_KEY"));
        assert_eq!(Preset::Custom.env_var(), None);
    }

    #[test]
    fn slug_uses_host_and_port() {
        assert_eq!(
            slug_for("https://api.example.com/v1").unwrap(),
            "custom-api-example-com"
        );
        assert_eq!(
            slug_for("http://192.168.1.5:11434").unwrap(),
            "custom-192-168-1-5-11434"
        );
    }

    #[test]
    fn reuses_an_existing_provider_with_the_same_endpoint() {
        let config = config_from(
            "version = 1\n[providers.custom-api-example-com]\nbase_url = \"https://api.example.com/v1\"\n",
        );
        let prepared =
            prepare_provider(&config, &custom("https://api.example.com/v1/", None)).unwrap();
        assert_eq!(prepared.id, "custom-api-example-com");
        assert_eq!(
            prepared.base_url.as_deref(),
            Some("https://api.example.com/v1")
        );
    }

    #[test]
    fn rejects_a_different_endpoint_on_the_same_provider_id() {
        let config = config_from(
            "version = 1\n[providers.custom-api-example-com]\nbase_url = \"https://api.example.com/v2\"\n",
        );
        let error = prepare_provider(&config, &custom("https://api.example.com/v1", None))
            .unwrap_err()
            .to_string();
        assert!(error.contains("--id"), "{error}");
    }

    #[test]
    fn honors_an_explicit_custom_id_and_rejects_invalid_ids() {
        let config = Config::default();
        let prepared = prepare_provider(
            &config,
            &custom("https://api.example.com/v1", Some("team-gateway")),
        )
        .unwrap();
        assert_eq!(prepared.id, "team-gateway");
        assert!(
            prepare_provider(&config, &custom("https://a.example/v1", Some("bad/id"))).is_err()
        );
        assert!(
            prepare_provider(&config, &custom("https://a.example/v1", Some("bad.id"))).is_err()
        );
    }

    #[test]
    fn explicit_custom_id_reuses_the_same_endpoint_and_rejects_a_different_one() {
        let config = config_from(
            "version = 1\n[providers.team-gateway]\nbase_url = \"https://api.example.com/v1\"\n",
        );
        let prepared = prepare_provider(
            &config,
            &custom("https://api.example.com/v1", Some("team-gateway")),
        )
        .unwrap();
        assert_eq!(
            prepared.base_url.as_deref(),
            Some("https://api.example.com/v1")
        );
        let error = prepare_provider(
            &config,
            &custom("https://other.example/v1", Some("team-gateway")),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("another --id"), "{error}");
    }

    #[test]
    fn treats_the_default_endpoint_as_no_base_url() {
        assert_eq!(
            chat_base(Preset::OpenAi, Some("https://api.openai.com/v1")).unwrap(),
            None
        );
        assert_eq!(
            chat_base(Preset::Ollama, Some("http://localhost:11434/v1")).unwrap(),
            None
        );
        assert_eq!(
            chat_base(Preset::Ollama, Some("http://10.0.0.2:11434")).unwrap(),
            Some("http://10.0.0.2:11434/v1".into())
        );
        assert!(chat_base(Preset::Custom, None).is_err());
    }

    #[test]
    fn writes_the_key_before_writing_config() {
        let dir = TempDir::new();
        let store = MemoryKeyStore::default();
        let outcome = install_provider(
            &dir.paths(),
            &Environment::new(),
            &openai_key(),
            "gpt-4o",
            &store,
        )
        .unwrap();
        assert_eq!(outcome.provider_id, "openai");
        assert_eq!(outcome.key_source, KeySource::Keyring);
        assert!(outcome.warnings.is_empty());
        assert_eq!(store.load("openai").unwrap().as_deref(), Some("sk-test"));
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(written.contains("[providers.openai]"), "{written}");
        assert!(written.contains("api_key_keyring = true"), "{written}");
        assert!(written.contains("default_model = \"gpt-4o\""), "{written}");
        assert!(!written.contains("sk-test"), "{written}");
    }

    #[test]
    fn batch_provider_install_writes_all_models_or_none() {
        let dir = TempDir::new();
        let store = MemoryKeyStore::default();
        let models = vec![
            ("one".into(), ModelMetadata::default()),
            ("invalid model".into(), ModelMetadata::default()),
        ];
        assert!(install_provider_batch_with_metadata(
            &dir.paths(),
            &Environment::new(),
            &openai_key(),
            &models,
            &store,
        )
        .is_err());
        assert!(!dir.global().exists());
        let models = vec![
            ("one".into(), ModelMetadata::default()),
            ("two".into(), ModelMetadata::default()),
        ];
        install_provider_batch_with_metadata(
            &dir.paths(),
            &Environment::new(),
            &openai_key(),
            &models,
            &store,
        )
        .unwrap();
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(written.contains("[models.\"one\"]"));
        assert!(written.contains("[models.\"two\"]"));
    }

    #[test]
    fn does_not_store_the_key_when_preflight_fails() {
        let dir = TempDir::new();
        let store = MemoryKeyStore::default();
        let environment = Environment::from([("NONIUS_PROVIDER".into(), "other".into())]);
        assert!(
            install_provider(&dir.paths(), &environment, &openai_key(), "gpt-4o", &store).is_err()
        );
        assert!(store.keys.lock().unwrap().is_empty());
        assert!(!dir.global().exists());
    }

    #[test]
    fn key_store_failure_mentions_api_key_env_and_leaves_the_config_untouched() {
        let dir = TempDir::new();
        let store = MemoryKeyStore {
            fail: true,
            ..Default::default()
        };
        let error = install_provider(
            &dir.paths(),
            &Environment::new(),
            &openai_key(),
            "gpt-4o",
            &store,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("api_key_env"), "{error}");
        assert!(!dir.global().exists());
    }

    #[test]
    fn rejects_a_missing_env_key_before_writing() {
        let dir = TempDir::new();
        let request = AddProviderRequest {
            credential: Credential::Env("MISSING_NONIUS_KEY".into()),
            ..openai_key()
        };
        let error = install_provider(
            &dir.paths(),
            &Environment::new(),
            &request,
            "gpt-4o",
            &MemoryKeyStore::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("MISSING_NONIUS_KEY"), "{error}");
        assert!(!dir.global().exists());

        let environment = Environment::from([("MISSING_NONIUS_KEY".into(), "value".into())]);
        let outcome = install_provider(
            &dir.paths(),
            &environment,
            &request,
            "gpt-4o",
            &MemoryKeyStore::default(),
        )
        .unwrap();
        assert_eq!(
            outcome.key_source,
            KeySource::Environment("MISSING_NONIUS_KEY".into())
        );
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(
            written.contains("api_key_env = \"MISSING_NONIUS_KEY\""),
            "{written}"
        );
    }

    #[test]
    fn rejects_a_missing_existing_key_before_writing() {
        let dir = TempDir::new();
        let request = AddProviderRequest {
            credential: Credential::Existing,
            ..openai_key()
        };
        assert!(install_provider(
            &dir.paths(),
            &Environment::new(),
            &request,
            "gpt-4o",
            &MemoryKeyStore::default()
        )
        .is_err());
        assert!(!dir.global().exists());
    }

    #[test]
    fn ollama_without_key_writes_no_credential_fields() {
        let dir = TempDir::new();
        let request = AddProviderRequest {
            preset: Preset::Ollama,
            endpoint: Some("http://10.0.0.2:11434".into()),
            id: None,
            credential: Credential::Existing,
        };
        let outcome = install_provider(
            &dir.paths(),
            &Environment::new(),
            &request,
            "llama3.2:latest",
            &MemoryKeyStore::default(),
        )
        .unwrap();
        assert_eq!(outcome.key_source, KeySource::None);
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(
            written.contains("base_url = \"http://10.0.0.2:11434/v1\""),
            "{written}"
        );
        assert!(!written.contains("api_key"), "{written}");
    }

    #[test]
    fn qualifies_a_model_registered_to_another_provider() {
        let dir = TempDir::new();
        let source = "version = 1\n[providers.other]\nbase_url = \"https://other.example/v1\"\n[models.\"m\"]\nprovider = \"other\"\n";
        fs::write(dir.global(), source).unwrap();
        let store = MemoryKeyStore::default();
        let outcome = install_provider(
            &dir.paths(),
            &Environment::new(),
            &openai_key(),
            "m",
            &store,
        )
        .unwrap();
        assert_eq!(outcome.model, "openai::m");
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(written.contains("[models.\"m\"]"));
        assert!(written.contains("[models.\"openai::m\"]"));
        assert_eq!(store.load("openai").unwrap().as_deref(), Some("sk-test"));
    }

    #[test]
    fn warns_when_project_or_environment_overrides_the_default_model() {
        let dir = TempDir::new();
        fs::write(
            dir.global(),
            "version = 1\n[providers.openai]\napi_key_keyring = true\n[models.\"other\"]\nprovider = \"openai\"\n",
        )
        .unwrap();
        let environment = Environment::from([("NONIUS_MODEL".into(), "other".into())]);
        let outcome = install_provider(
            &dir.paths(),
            &environment,
            &openai_key(),
            "gpt-4o",
            &MemoryKeyStore::default(),
        )
        .unwrap();
        assert!(!outcome.warnings.is_empty());
    }

    #[test]
    fn accepts_a_config_without_a_default_model() {
        let dir = TempDir::new();
        fs::write(dir.global(), "# my settings\nversion = 1\n").unwrap();
        install_provider(
            &dir.paths(),
            &Environment::new(),
            &openai_key(),
            "gpt-4o",
            &MemoryKeyStore::default(),
        )
        .unwrap();
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(written.starts_with("# my settings"), "{written}");
        assert!(written.contains("default_model = \"gpt-4o\""), "{written}");
    }

    #[test]
    fn install_model_uses_the_layer_that_defines_the_provider() {
        let dir = TempDir::new();
        let global = "version = 1\n[providers.openai]\napi_key_env = \"OPENAI_API_KEY\"\n";
        fs::write(dir.global(), global).unwrap();
        fs::write(
            dir.project(),
            "[providers.local]\nbase_url = \"http://127.0.0.1:8080/v1\"\n[models.\"one\"]\nprovider = \"local\"\n",
        )
        .unwrap();
        install_model(&dir.paths(), &Environment::new(), "local", "two").unwrap();
        assert!(fs::read_to_string(dir.project())
            .unwrap()
            .contains("[models.\"two\"]"));
        assert_eq!(fs::read_to_string(dir.global()).unwrap(), global);

        install_model(&dir.paths(), &Environment::new(), "openai", "gpt-4o").unwrap();
        assert!(fs::read_to_string(dir.global())
            .unwrap()
            .contains("[models.\"gpt-4o\"]"));
        assert!(install_model(&dir.paths(), &Environment::new(), "missing", "x").is_err());
    }

    #[test]
    fn install_model_qualifies_a_cross_provider_model() {
        let dir = TempDir::new();
        fs::write(
            dir.global(),
            "version = 1\n[providers.a]\nbase_url = \"https://a.example/v1\"\n[providers.b]\nbase_url = \"https://b.example/v1\"\n[models.\"m\"]\nprovider = \"a\"\n",
        )
        .unwrap();
        install_model(&dir.paths(), &Environment::new(), "b", "m").unwrap();
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(written.contains("[models.\"b::m\"]"), "{written}");
        install_model(&dir.paths(), &Environment::new(), "a", "m").unwrap();
    }

    #[test]
    fn install_model_keeps_default_model_unchanged() {
        let dir = TempDir::new();
        fs::write(
            dir.global(),
            "version = 1\ndefault_model = \"one\"\n[providers.a]\nbase_url = \"https://a.example/v1\"\n[models.\"one\"]\nprovider = \"a\"\n",
        )
        .unwrap();
        install_model(&dir.paths(), &Environment::new(), "a", "two").unwrap();
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(written.contains("default_model = \"one\""), "{written}");
        assert!(written.contains("[models.\"two\"]"), "{written}");
    }

    #[test]
    fn saved_targets_require_a_key_except_for_ollama() {
        let config = config_from(
            "version = 1\n[providers.openai]\napi_key_keyring = true\n[providers.ollama]\n",
        );
        assert!(target_for_saved(&config, "openai").is_err());
        let target = target_for_saved(&config, "ollama").unwrap();
        assert_eq!(target.flavor, Flavor::Ollama);
        assert!(target_for_saved(&config, "missing").is_err());
    }

    #[test]
    fn rejects_unsafe_model_ids() {
        assert!(validate_model_id("gpt-4.1").is_ok());
        assert!(validate_model_id("org/model:tag").is_ok());
        assert!(validate_model_id("").is_err());
        assert!(validate_model_id("bad\"id").is_err());
        assert!(validate_model_id("has space").is_err());
    }

    #[test]
    fn custom_anthropic_records_protocol_and_uses_anthropic_flavor() {
        let dir = TempDir::new();
        let store = MemoryKeyStore::default();
        let request = AddProviderRequest {
            preset: Preset::CustomAnthropic,
            endpoint: Some("https://proxy.example/v1/messages".into()),
            id: Some("anthro-proxy".into()),
            credential: Credential::Key("sk-ant-proxy".into()),
        };
        let outcome = install_provider(
            &dir.paths(),
            &Environment::new(),
            &request,
            "claude-sonnet-4-5",
            &store,
        )
        .unwrap();
        assert_eq!(outcome.base_url.as_deref(), Some("https://proxy.example"));
        let written = fs::read_to_string(dir.global()).unwrap();
        assert!(written.contains("protocol = \"anthropic\""), "{written}");

        let mut config = ConfigLoader::new(dir.paths())
            .load_with_overrides(Some(&written), None, &Environment::new())
            .unwrap();
        config
            .providers
            .get_mut("anthro-proxy")
            .unwrap()
            .set_resolved_keyring_key(Some("sk-ant-proxy".into()));
        let target = target_for_saved(&config, "anthro-proxy").unwrap();
        assert_eq!(target.flavor, Flavor::Anthropic);
        assert_eq!(target.endpoint.as_deref(), Some("https://proxy.example"));
    }
}
