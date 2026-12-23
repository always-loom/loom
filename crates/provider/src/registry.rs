//! Provider registry selected by the provider ID in the model configuration.

use crate::LlmProvider;
use nonius_models::ModelInfo;
use nonius_protocol::{NoniusError, Result};
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
pub struct ProviderRegistry {
    providers: HashMap<String, Arc<dyn LlmProvider>>,
}

impl ProviderRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        id: impl Into<String>,
        provider: Arc<dyn LlmProvider>,
    ) -> Result<()> {
        let id = id.into();
        if id.trim().is_empty() {
            return Err(NoniusError::Config("provider ID must not be empty".into()));
        }
        if self.providers.contains_key(&id) {
            return Err(NoniusError::Config(format!(
                "provider '{id}' is already registered"
            )));
        }
        self.providers.insert(id, provider);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn LlmProvider>> {
        self.providers.get(id).cloned()
    }

    pub fn for_model(&self, model: &ModelInfo) -> Result<Arc<dyn LlmProvider>> {
        self.get(&model.provider).ok_or_else(|| {
            NoniusError::Config(format!(
                "provider '{}' for model '{}' is not registered",
                model.provider, model.id
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockProvider;

    fn model(provider: &str) -> ModelInfo {
        ModelInfo {
            id: "model-x".into(),
            provider: provider.into(),
            context_window: 100,
            max_output: 10,
            input_usd_per_mtok: None,
            output_usd_per_mtok: None,
            cache_read_usd_per_mtok: None,
            cache_write_usd_per_mtok: None,
            supports_images: false,
            supports_pdf: false,
            supports_tools: false,
        }
    }

    #[test]
    fn selects_registered_provider_from_model_configuration() {
        let mut registry = ProviderRegistry::new();
        registry
            .register("local", Arc::new(MockProvider::new()))
            .unwrap();

        assert_eq!(registry.for_model(&model("local")).unwrap().name(), "mock");
        assert!(matches!(
            registry.for_model(&model("unknown")),
            Err(NoniusError::Config(_))
        ));
    }

    #[test]
    fn rejects_empty_and_duplicate_provider_ids() {
        let mut registry = ProviderRegistry::new();
        registry
            .register("local", Arc::new(MockProvider::new()))
            .unwrap();
        assert!(matches!(
            registry.register("", Arc::new(MockProvider::new())),
            Err(NoniusError::Config(_))
        ));
        assert!(matches!(
            registry.register("local", Arc::new(MockProvider::new())),
            Err(NoniusError::Config(_))
        ));
    }
}
