use crate::catalog::ModelInfo;
use loom_protocol::{ContentBlock, Message, ToolDefinition};

/// Rough token count estimate (without a real tokenizer):
/// ~4 ASCII characters per token; each non-ASCII character counts as one token.
/// Sufficient for compaction decisions, but not for billing.
pub fn estimate_tokens(text: &str) -> u32 {
    let mut ascii: u64 = 0;
    let mut other: u64 = 0;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            other += 1;
        }
    }
    let total = ascii.div_ceil(4) + other;
    u32::try_from(total).unwrap_or(u32::MAX)
}

/// Perkirakan jumlah token prompt dan skema tool dengan heuristik katalog.
///
/// Ukuran token gambar dan dokumen bergantung pada model dan provider.
pub fn estimate_prompt_tokens(
    system_prompt: &str,
    tools: &[ToolDefinition],
    messages: &[Message],
) -> u32 {
    let mut estimate = u64::from(estimate_tokens(system_prompt));
    for tool in tools {
        estimate = estimate
            .saturating_add(u64::from(estimate_tokens(&tool.name)))
            .saturating_add(u64::from(estimate_tokens(&tool.description)))
            .saturating_add(u64::from(estimate_tokens(&tool.input_schema.to_string())));
    }
    for message in messages {
        estimate = estimate.saturating_add(4);
        for block in &message.content {
            let block_tokens = match block {
                ContentBlock::Text { text } => estimate_tokens(text),
                ContentBlock::Image { mime, .. } => estimate_tokens(mime).saturating_add(1),
                ContentBlock::Document { mime, filename, .. } => estimate_tokens(mime)
                    .saturating_add(estimate_tokens(filename))
                    .saturating_add(1),
                ContentBlock::ToolUse { id, name, input } => estimate_tokens(id)
                    .saturating_add(estimate_tokens(name))
                    .saturating_add(estimate_tokens(&input.to_string())),
                ContentBlock::ToolResult {
                    tool_call_id,
                    content,
                    is_error,
                } => estimate_tokens(tool_call_id)
                    .saturating_add(u32::from(*is_error))
                    .saturating_add(estimate_tokens(content)),
            };
            estimate = estimate.saturating_add(u64::from(block_tokens));
        }
    }
    estimate.min(u64::from(u32::MAX)) as u32
}

/// `true` if usage has passed `threshold` (0.0..=1.0) of the usable context.
/// Uses integer arithmetic (per mille) to avoid floating-point rounding errors.
pub fn should_compact(used_tokens: u32, model: &ModelInfo, threshold: f32) -> bool {
    let permille = (threshold.clamp(0.0, 1.0) * 1000.0).round() as u64;
    let limit = u64::from(model.usable_context()) * permille / 1000;
    u64::from(used_tokens) >= limit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use loom_protocol::event::TokenUsage;

    fn model(id: &str) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            provider: "test".into(),
            context_window: 100_000,
            max_output: 10_000,
            input_usd_per_mtok: Some(2.0),
            output_usd_per_mtok: Some(10.0),
            cache_read_usd_per_mtok: None,
            cache_write_usd_per_mtok: None,
            supports_images: true,
            supports_pdf: false,
            supports_tools: true,
        }
    }

    #[test]
    fn estimate_basic() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("日本語"), 3);
    }

    #[test]
    fn compaction_threshold() {
        let m = model("m"); // usable = 90_000
        assert!(!should_compact(10_000, &m, 0.8));
        assert!(should_compact(72_000, &m, 0.8));
        assert!(should_compact(90_000, &m, 5.0)); // threshold di-clamp ke 1.0
    }

    #[test]
    fn cost_uses_input_price_for_unset_cache_prices() {
        let m = model("m");
        let u = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_read_tokens: 1_000_000,
            cache_write_tokens: 0,
        };
        // 2 + 10 + 2 (cache_read uses the input price)
        assert!((m.cost_usd(&u).unwrap() - 14.0).abs() < 1e-9);
        assert_eq!(ModelInfo::fallback("x").cost_usd(&u), None);
    }

    #[test]
    fn catalog_prefix_match_prefers_longest() {
        let mut c = Catalog::new();
        c.register(model("model-x"));
        c.register(model("model-x-mini"));
        assert_eq!(c.get("model-x-20260101").unwrap().id, "model-x");
        assert_eq!(c.get("model-x-mini-20260101").unwrap().id, "model-x-mini");
        assert!(c.get("lain").is_none());
        assert_eq!(c.resolve("lain").context_window, 128_000);
    }
}
