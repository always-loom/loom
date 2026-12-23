#![allow(dead_code)]

use std::collections::BTreeMap;

/// Linear fallback chain across models.
///
/// Advances forward on retryable errors (e.g., rate limit or timeout) so a
/// failing model is not retried in a loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FallbackRouter {
    models: Vec<String>,
    active: usize,
}

impl FallbackRouter {
    pub fn new(models: Vec<String>) -> Self {
        Self { models, active: 0 }
    }

    pub fn active_model(&self) -> Option<&str> {
        self.models.get(self.active).map(String::as_str)
    }

    /// Switches to the next fallback model when `is_retryable` is true.
    ///
    /// Returns the newly active model, or `None` if the error is not retryable
    /// or the chain is exhausted.
    pub fn advance_on_error(&mut self, is_retryable: bool) -> Option<&str> {
        if !is_retryable {
            return None;
        }
        let next = self.active.saturating_add(1);
        if next >= self.models.len() {
            return None;
        }
        self.active = next;
        self.active_model()
    }

    pub fn reset(&mut self) {
        self.active = 0;
    }
}

/// Per-provider token and cache counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderCacheStats {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Aggregates token usage and cache hit/miss counts per provider.
#[derive(Clone, Debug, Default)]
pub struct SessionStatsTracker {
    by_provider: BTreeMap<String, ProviderCacheStats>,
}

impl SessionStatsTracker {
    pub fn record(
        &mut self,
        provider: &str,
        input: u64,
        output: u64,
        cache_hit: bool,
        cache_miss: bool,
    ) {
        let entry = self.by_provider.entry(provider.to_string()).or_default();
        entry.input_tokens = entry.input_tokens.saturating_add(input);
        entry.output_tokens = entry.output_tokens.saturating_add(output);
        if cache_hit {
            entry.cache_hits = entry.cache_hits.saturating_add(1);
        }
        if cache_miss {
            entry.cache_misses = entry.cache_misses.saturating_add(1);
        }
    }

    pub fn total_tokens(&self) -> (u64, u64) {
        self.by_provider
            .values()
            .fold((0, 0), |(in_acc, out_acc), s| {
                (
                    in_acc.saturating_add(s.input_tokens),
                    out_acc.saturating_add(s.output_tokens),
                )
            })
    }

    pub fn format_stats(&self) -> String {
        if self.by_provider.is_empty() {
            return "no provider stats".to_string();
        }
        let mut lines = Vec::with_capacity(self.by_provider.len() + 1);
        for (provider, stats) in &self.by_provider {
            lines.push(format!(
                "{provider}: in={} out={} hits={} misses={}",
                stats.input_tokens, stats.output_tokens, stats.cache_hits, stats.cache_misses
            ));
        }
        let (total_in, total_out) = self.total_tokens();
        lines.push(format!("total: in={total_in} out={total_out}"));
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_router_advances_without_looping() {
        let mut router = FallbackRouter::new(vec![
            "model-a".to_string(),
            "model-b".to_string(),
            "model-c".to_string(),
        ]);

        assert_eq!(router.active_model(), Some("model-a"));
        assert_eq!(router.advance_on_error(false), None);
        assert_eq!(router.active_model(), Some("model-a"));

        assert_eq!(router.advance_on_error(true), Some("model-b"));
        assert_eq!(router.advance_on_error(true), Some("model-c"));
        assert_eq!(router.advance_on_error(true), None);
        assert_eq!(router.active_model(), Some("model-c"));

        router.reset();
        assert_eq!(router.active_model(), Some("model-a"));
    }

    #[test]
    fn cache_stats_track_hits_and_misses_per_provider() {
        let mut tracker = SessionStatsTracker::default();
        tracker.record("anthropic", 100, 50, true, false);
        tracker.record("anthropic", 80, 20, false, true);
        tracker.record("openai", 200, 40, false, true);

        assert_eq!(tracker.total_tokens(), (380, 110));

        let formatted = tracker.format_stats();
        assert!(formatted.contains("anthropic: in=180 out=70 hits=1 misses=1"));
        assert!(formatted.contains("openai: in=200 out=40 hits=0 misses=1"));
        assert!(formatted.contains("total: in=380 out=110"));
    }
}
