use nonius_protocol::event::TokenUsage;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelInfo {
    pub id: String,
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

impl ModelInfo {
    /// ID sent to the provider API, without a local name prefix when present.
    pub fn request_id(&self) -> &str {
        self.id
            .strip_prefix(&format!("{}::", self.provider))
            .unwrap_or(&self.id)
    }

    /// A safe value for an unregistered model.
    pub fn fallback(id: &str) -> Self {
        Self {
            id: id.to_string(),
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

    /// Cost in USD; `None` if the input/output price is unknown.
    /// A missing cache price is treated as the input price.
    pub fn cost_usd(&self, u: &TokenUsage) -> Option<f64> {
        let input = self.input_usd_per_mtok?;
        let output = self.output_usd_per_mtok?;
        let cache_read = self.cache_read_usd_per_mtok.unwrap_or(input);
        let cache_write = self.cache_write_usd_per_mtok.unwrap_or(input);
        let per = |tokens: u32, price: f64| f64::from(tokens) / 1_000_000.0 * price;
        Some(
            per(u.input_tokens, input)
                + per(u.output_tokens, output)
                + per(u.cache_read_tokens, cache_read)
                + per(u.cache_write_tokens, cache_write),
        )
    }

    /// Context space for history + prompt (window minus the output reserve).
    pub fn usable_context(&self) -> u32 {
        self.context_window.saturating_sub(self.max_output)
    }
}

#[derive(Debug, Default)]
pub struct Catalog {
    models: HashMap<String, ModelInfo>,
}

impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a catalog from models and prices loaded from configuration.
    pub fn from_config(config: &nonius_config::Config) -> Self {
        let mut catalog = Self::new();
        for (id, model) in &config.models {
            catalog.register(ModelInfo {
                id: id.clone(),
                provider: model.provider.clone(),
                context_window: model.context_window,
                max_output: model.max_output,
                input_usd_per_mtok: model.input_usd_per_mtok,
                output_usd_per_mtok: model.output_usd_per_mtok,
                cache_read_usd_per_mtok: model.cache_read_usd_per_mtok,
                cache_write_usd_per_mtok: model.cache_write_usd_per_mtok,
                supports_images: model.supports_images,
                supports_pdf: model.supports_pdf,
                supports_tools: model.supports_tools,
            });
        }
        catalog
    }

    pub fn register(&mut self, info: ModelInfo) {
        self.models.insert(info.id.clone(), info);
    }

    /// List the IDs explicitly registered in the catalog.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.models.keys().map(String::as_str)
    }

    /// Match exact IDs first, then the longest prefix (e.g. `model-x-20260101` -> `model-x`).
    pub fn get(&self, id: &str) -> Option<&ModelInfo> {
        if let Some(m) = self.models.get(id) {
            return Some(m);
        }
        self.models
            .iter()
            .filter(|(key, _)| id.starts_with(key.as_str()))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, m)| m)
    }

    /// Always return model information; use `fallback` if it is unregistered.
    pub fn resolve(&self, id: &str) -> ModelInfo {
        self.get(id)
            .cloned()
            .unwrap_or_else(|| ModelInfo::fallback(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_model_prices_from_configuration_into_catalog() {
        let mut config = nonius_config::Config::default();
        config.models.insert(
            "model-x".into(),
            nonius_config::ModelConfig {
                provider: "openai".into(),
                input_usd_per_mtok: Some(2.5),
                output_usd_per_mtok: Some(10.0),
                ..nonius_config::ModelConfig::default()
            },
        );

        let model = Catalog::from_config(&config).resolve("model-x");

        assert_eq!(model.provider, "openai");
        assert_eq!(model.input_usd_per_mtok, Some(2.5));
        assert_eq!(model.output_usd_per_mtok, Some(10.0));
    }

    #[test]
    fn qualified_local_id_uses_remote_model_id_for_requests() {
        let mut model = ModelInfo::fallback("second::shared");
        model.provider = "second".into();
        assert_eq!(model.request_id(), "shared");
        model.id = "shared".into();
        assert_eq!(model.request_id(), "shared");
    }
}
