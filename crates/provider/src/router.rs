//! Resolve models to provider adapters using project configuration.

use crate::{
    anthropic::AnthropicProvider, fallback::FallbackChain, openai::OpenAiProvider, LlmProvider,
    ProviderCapabilities, ProviderRegistry,
};
use nonius_config::{Config, ProviderConfig};
use nonius_models::{Catalog, ModelInfo};
use nonius_protocol::{NoniusError, Result};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub struct ModelRoute {
    pub model: ModelInfo,
    pub provider: Arc<dyn LlmProvider>,
}

impl ModelRoute {
    /// Capabilities supported by both the model and the adapter.
    pub fn capabilities(&self) -> ProviderCapabilities {
        let provider = self.provider.capabilities();
        ProviderCapabilities {
            streaming: provider.streaming,
            tools: self.model.supports_tools && provider.tools,
            images: self.model.supports_images && provider.images,
            pdf: self.model.supports_pdf && provider.pdf,
        }
    }
}

pub struct ModelRouter {
    catalog: Arc<Catalog>,
    providers: BTreeMap<String, ProviderConfig>,
    fallback_models: BTreeMap<String, Vec<String>>,
    registry: Mutex<ProviderRegistry>,
    default_route: ModelRoute,
}

impl ModelRouter {
    /// Validate the default route at startup. Create other adapters when selected.
    pub fn from_config(
        config: &Config,
        provider_override: Option<Arc<dyn LlmProvider>>,
    ) -> Result<Self> {
        Config::validate_fallback_models(&config.models)?;
        let catalog = Catalog::from_config(config);
        let model_id = config
            .active_model
            .as_deref()
            .ok_or_else(|| {
                NoniusError::Config(
                    "no provider/model configured; run /init (or `nonius`) or edit ~/.nonius/config.toml"
                        .into(),
                )
            })?;
        let model = resolve_model(&catalog, model_id)?;
        if let Some(provider_id) = &config.active_provider {
            if provider_id != &model.provider {
                return Err(NoniusError::Config(format!(
                    "active provider '{provider_id}' does not match model '{}'",
                    model.id
                )));
            }
        }
        let provider = match provider_override {
            Some(provider) => provider,
            None => build_provider(&config.providers, &model.provider)?,
        };
        let mut registry = ProviderRegistry::new();
        registry.register(&model.provider, Arc::clone(&provider))?;
        Ok(Self {
            catalog: Arc::new(catalog),
            providers: config.providers.clone(),
            fallback_models: config
                .models
                .iter()
                .filter(|(_, model)| !model.fallback_models.is_empty())
                .map(|(id, model)| (id.clone(), model.fallback_models.clone()))
                .collect(),
            registry: Mutex::new(registry),
            default_route: ModelRoute { model, provider },
        })
    }

    pub fn default_route(&self) -> &ModelRoute {
        &self.default_route
    }

    pub fn catalog(&self) -> Arc<Catalog> {
        Arc::clone(&self.catalog)
    }

    pub fn model_ids(&self) -> Vec<String> {
        let mut ids = self.catalog.ids().map(str::to_owned).collect::<Vec<_>>();
        ids.sort_unstable();
        ids
    }

    pub fn route(&self, model_id: &str) -> Result<ModelRoute> {
        if model_id == self.default_route.model.id {
            return Ok(self.default_route.clone());
        }
        let model = resolve_model(&self.catalog, model_id)?;
        let mut registry = self
            .registry
            .lock()
            .map_err(|_| NoniusError::Internal("provider registry is unavailable".into()))?;
        let provider = match registry.get(&model.provider) {
            Some(provider) => provider,
            None => {
                let provider = build_provider(&self.providers, &model.provider)?;
                registry.register(&model.provider, Arc::clone(&provider))?;
                provider
            }
        };
        Ok(ModelRoute { model, provider })
    }

    /// Prepare the fallback routes available for this session. A failed fallback adapter
    /// leaves the primary route available. Nested fallback lists are not expanded.
    pub fn fallbacks(&self, model_id: &str) -> FallbackChain {
        let routes = self
            .catalog
            .get(model_id)
            .and_then(|model| self.fallback_models.get(&model.id))
            .into_iter()
            .flatten()
            .filter_map(|id| self.route(id).ok())
            .collect();
        FallbackChain::new(routes)
    }
}

fn resolve_model(catalog: &Catalog, id: &str) -> Result<ModelInfo> {
    let mut model = catalog
        .get(id)
        .cloned()
        .ok_or_else(|| NoniusError::Config(format!("model '{id}' is not registered")))?;
    // Use metadata from the longest matching prefix and send the selected ID to the provider.
    if model.id != id {
        model.id = id.to_owned();
    }
    Ok(model)
}

fn build_provider(
    providers: &BTreeMap<String, ProviderConfig>,
    provider_id: &str,
) -> Result<Arc<dyn LlmProvider>> {
    let config = providers.get(provider_id).ok_or_else(|| {
        NoniusError::Config(format!(
            "provider '{provider_id}' was not found in the [providers] table"
        ))
    })?;
    let api_key = config.api_key().map(str::to_owned);
    if provider_id == "anthropic" || config.protocol.as_deref() == Some("anthropic") {
        let api_key = api_key.ok_or_else(|| {
            NoniusError::Config(format!(
                "Anthropic API key is unavailable; set {}",
                config.api_key_env.as_deref().unwrap_or("ANTHROPIC_API_KEY")
            ))
        })?;
        let mut provider = AnthropicProvider::new(api_key)?.with_prompt_cache(config.prompt_cache);
        if let Some(base_url) = &config.base_url {
            provider = provider.with_endpoint(anthropic_endpoint(base_url));
        }
        return Ok(Arc::new(provider));
    }

    let endpoint = match provider_id {
        "gemini" => return Ok(Arc::new(crate::gemini::from_config(config)?)),
        "ollama" => return Ok(Arc::new(crate::ollama::from_config(config)?)),
        "openai" => config.base_url.as_deref(),
        _ => Some(config.base_url.as_deref().ok_or_else(|| {
            NoniusError::Config(format!(
                "OpenAI-compatible provider '{provider_id}' must have base_url"
            ))
        })?),
    };
    let mut provider = OpenAiProvider::new(api_key)?.with_stream_usage(true);
    if let Some(endpoint) = endpoint {
        provider = provider.with_endpoint(endpoint);
    }
    Ok(Arc::new(provider))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockProvider;
    use nonius_config::ModelConfig;

    fn config() -> Config {
        Config {
            active_model: Some("model".into()),
            providers: [
                ("ollama".into(), ProviderConfig::default()),
                ("anthropic".into(), ProviderConfig::default()),
            ]
            .into(),
            models: [
                (
                    "model".into(),
                    ModelConfig {
                        provider: "mock".into(),
                        ..ModelConfig::default()
                    },
                ),
                (
                    "model-fast".into(),
                    ModelConfig {
                        provider: "ollama".into(),
                        max_output: 200,
                        supports_pdf: true,
                        ..ModelConfig::default()
                    },
                ),
                (
                    "local".into(),
                    ModelConfig {
                        provider: "ollama".into(),
                        ..ModelConfig::default()
                    },
                ),
                (
                    "remote".into(),
                    ModelConfig {
                        provider: "anthropic".into(),
                        ..ModelConfig::default()
                    },
                ),
            ]
            .into(),
            ..Config::default()
        }
    }

    #[test]
    fn routes_exact_ids_and_versioned_ids_with_the_longest_matching_prefix() {
        let mock: Arc<dyn LlmProvider> = Arc::new(MockProvider::new());
        let router = ModelRouter::from_config(&config(), Some(Arc::clone(&mock))).unwrap();
        let exact = router.route("model").unwrap();
        assert!(Arc::ptr_eq(&exact.provider, &mock));
        assert_eq!(
            router.model_ids(),
            ["local", "model", "model-fast", "remote"]
        );

        let versioned = router.route("model-fast-2026").unwrap();
        assert_eq!(versioned.model.id, "model-fast-2026");
        assert_eq!(versioned.model.provider, "ollama");
        assert_eq!(versioned.model.max_output, 200);
        assert!(!Arc::ptr_eq(&versioned.provider, &mock));
        assert!(!versioned.capabilities().pdf);
        assert!(versioned.capabilities().tools);

        let other = router.route("local").unwrap();
        assert!(Arc::ptr_eq(&other.provider, &versioned.provider));
    }

    #[test]
    fn validates_the_default_and_builds_other_providers_on_demand() {
        let mut config = config();
        let router =
            ModelRouter::from_config(&config, Some(Arc::new(MockProvider::new()))).unwrap();
        assert!(router.registry.lock().unwrap().get("ollama").is_none());
        assert!(
            matches!(router.route("unknown"), Err(NoniusError::Config(message)) if message.contains("unknown"))
        );
        assert!(
            matches!(router.route("remote"), Err(NoniusError::Config(message)) if message.contains("Anthropic API key is unavailable"))
        );
        assert!(router.route("model").is_ok());

        config.active_provider = Some("ollama".into());
        assert!(
            matches!(ModelRouter::from_config(&config, None), Err(NoniusError::Config(message)) if message.contains("does not match"))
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
    fn routes_gemini_with_a_configured_key() {
        let mut config = config();
        config.active_model = Some("gemini-test".into());
        config.models.insert(
            "gemini-test".into(),
            ModelConfig {
                provider: "gemini".into(),
                ..ModelConfig::default()
            },
        );
        let mut provider = ProviderConfig::default();
        config.providers.insert("gemini".into(), provider.clone());
        assert!(
            matches!(ModelRouter::from_config(&config, None), Err(NoniusError::Config(message)) if message.contains("GEMINI_API_KEY"))
        );
        provider.set_resolved_keyring_key(Some("synthetic-gemini-key".into()));
        config.providers.insert("gemini".into(), provider);
        let router = ModelRouter::from_config(&config, None).unwrap();
        assert_eq!(router.default_route().model.provider, "gemini");
    }
}
