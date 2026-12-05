use loom_protocol::event::TokenUsage;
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
    /// Nilai aman untuk model yang belum terdaftar.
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

    /// Biaya dalam USD; `None` bila harga input/output belum diketahui.
    /// Harga cache yang kosong dianggap sama dengan harga input.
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

    /// Ruang konteks untuk riwayat + prompt (jendela dikurangi cadangan output).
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

    pub fn register(&mut self, info: ModelInfo) {
        self.models.insert(info.id.clone(), info);
    }

    /// Cocokkan persis, lalu awalan terpanjang (mis. `model-x-20260101` -> `model-x`).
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

    /// Selalu mengembalikan info; memakai `fallback` bila tidak terdaftar.
    pub fn resolve(&self, id: &str) -> ModelInfo {
        self.get(id)
            .cloned()
            .unwrap_or_else(|| ModelInfo::fallback(id))
    }
}
