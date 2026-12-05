//! Layered TOML configuration, environment, profiles, providers, and models.

pub mod env;
pub mod keybinds;
pub mod migrate;
pub mod paths;
pub mod profile;

use crate::{
    env::{parse_dotenv, Environment},
    paths::ConfigPaths,
    profile::ProfileConfig,
};
use loom_protocol::{LoomError, Result};
use serde::Deserialize;
use std::{collections::BTreeMap, fmt, fs, io::ErrorKind, path::Path};

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ModelConfig {
    pub provider: String,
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
            return Err(LoomError::Config(
                "model ID in the [models] table must not be empty".into(),
            ));
        }
        if self.provider.trim().is_empty() {
            return Err(LoomError::Config(format!(
                "model '{id}' must specify a provider"
            )));
        }
        if self.context_window == 0 || self.max_output == 0 {
            return Err(LoomError::Config(format!(
                "model '{id}' must have context_window and max_output greater than 0"
            )));
        }
        if self.max_output > self.context_window {
            return Err(LoomError::Config(format!(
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
                return Err(LoomError::Config(format!(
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
    pub api_key_env: Option<String>,
    api_key: Option<String>,
}

impl ProviderConfig {
    /// Return the API key read from the environment, if available.
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderConfig")
            .field("base_url", &self.base_url)
            .field("api_key_env", &self.api_key_env)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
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
        }
    }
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
            copy_on_select: false,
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
        let dotenv_source = read_optional_file(self.paths.dotenv.as_deref())?;

        let mut merged = toml::Value::Table(toml::Table::new());
        if let Some(source) = global_source {
            merge_values(&mut merged, parse_config(&source, "global configuration")?);
        }
        if let Some(source) = project_source {
            merge_values(&mut merged, parse_config(&source, "project configuration")?);
        }

        let dotenv_environment = dotenv_source
            .as_deref()
            .map(parse_dotenv)
            .transpose()?
            .unwrap_or_default();
        let environment = env::merge(dotenv_environment, process_environment);
        let raw: RawConfig = merged.try_into().map_err(|error| {
            LoomError::Config(format!("invalid configuration structure: {error}"))
        })?;
        Config::from_raw(raw, &environment)
    }
}

impl Config {
    fn from_raw(raw: RawConfig, environment: &Environment) -> Result<Self> {
        if raw.version != migrate::CURRENT_CONFIG_VERSION {
            return Err(LoomError::Config(format!(
                "configuration version {} is unsupported; current version is {}",
                raw.version,
                migrate::CURRENT_CONFIG_VERSION
            )));
        }

        for (id, model) in &raw.models {
            model.validate(id)?;
        }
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
                return Err(LoomError::Config(format!(
                    "profile '{name}' has an empty model or provider name"
                )));
            }
        }

        let active_profile =
            non_empty_environment(environment, "LOOM_PROFILE").or(raw.active_profile);
        let profile = active_profile
            .as_deref()
            .map(|name| {
                raw.profiles.get(name).ok_or_else(|| {
                    LoomError::Config(format!(
                        "profile '{name}' was not found; check [profiles.{name}]"
                    ))
                })
            })
            .transpose()?;

        let active_model = non_empty_environment(environment, "LOOM_MODEL")
            .or_else(|| profile.and_then(|profile| profile.model.clone()))
            .or(raw.default_model);
        let active_model_config = active_model
            .as_deref()
            .map(|id| {
                raw.models.get(id).ok_or_else(|| {
                    LoomError::Config(format!(
                        "active model '{id}' was not found; register it in [models.\"{id}\"]"
                    ))
                })
            })
            .transpose()?;

        let active_provider = non_empty_environment(environment, "LOOM_PROVIDER")
            .or_else(|| profile.and_then(|profile| profile.provider.clone()))
            .or_else(|| active_model_config.map(|model| model.provider.clone()));
        if let (Some(provider), Some(model)) = (&active_provider, active_model_config) {
            if provider != &model.provider {
                return Err(LoomError::Config(format!(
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
                    return Err(LoomError::Config(format!(
                        "provider '{id}' has an invalid base_url or api_key_env"
                    )));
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
                        api_key_env: provider.api_key_env,
                        api_key,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;

        Ok(Self {
            version: raw.version,
            active_profile,
            active_model,
            active_provider,
            profiles: raw.profiles,
            providers,
            models: raw.models,
            tui: raw.tui,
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
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawProviderConfig {
    base_url: Option<String>,
    api_key_env: Option<String>,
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
        Err(error) => Err(LoomError::Config(format!(
            "could not read {}: {error}",
            path.display()
        ))),
    }
}

fn parse_config(source: &str, description: &str) -> Result<toml::Value> {
    let mut value: toml::Value = toml::from_str(source)
        .map_err(|error| LoomError::Config(format!("{description} is not valid TOML: {error}")))?;
    migrate::migrate(&mut value)
        .map_err(|error| LoomError::Config(format!("{description}: {error}")))?;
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
            let path =
                std::env::temp_dir().join(format!("loom-config-test-{}-{id}", std::process::id()));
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
            project.join("loom.toml"),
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
            "OPENAI_API_KEY=dotenv-secret\nLOOM_MODEL=shared\n",
        )
        .unwrap();

        let paths = ConfigPaths::from_roots(Some(&global), Some(&project));
        let process_environment = Environment::from([
            ("OPENAI_API_KEY".into(), "process-secret".into()),
            ("LOOM_MODEL".into(), "other".into()),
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
    fn reports_unknown_active_models_and_invalid_toml_with_context() {
        let unknown_model_environment =
            Environment::from([("LOOM_MODEL".into(), "missing".into())]);
        let error = ConfigLoader::new(ConfigPaths::default())
            .load_with_env(&unknown_model_environment)
            .unwrap_err();
        assert!(error.to_string().contains("active model 'missing'"));

        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        let config_path = project.join("loom.toml");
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
            project.join("loom.toml"),
            r#"
version = 1

[tui]
paste_burst = "off"
osc52 = "always"
copy_on_select = true
"#,
        )
        .unwrap();
        let config = ConfigLoader::new(ConfigPaths::from_roots(None, Some(&project)))
            .load_with_env(&Environment::new())
            .unwrap();

        assert_eq!(config.tui.paste_burst, PasteBurstMode::Off);
        assert_eq!(config.tui.osc52, Osc52Mode::Always);
        assert!(config.tui.copy_on_select);
    }

    #[test]
    fn rejects_unknown_tui_clipboard_modes() {
        let temp = TempDir::new();
        let project = temp.0.join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("loom.toml"),
            "version = 1\n[tui]\nosc52 = \"unknown\"\n",
        )
        .unwrap();

        let error = ConfigLoader::new(ConfigPaths::from_roots(None, Some(&project)))
            .load_with_env(&Environment::new())
            .unwrap_err();
        assert!(error.to_string().contains("osc52"));
    }
}
