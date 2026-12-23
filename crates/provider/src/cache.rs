//! Normalize cached token usage from provider streams.

use nonius_protocol::TokenUsage;

/// Cumulative usage snapshots may repeat or omit some fields.
#[derive(Default)]
pub(crate) struct CumulativeUsage {
    reported: TokenUsage,
}

impl CumulativeUsage {
    pub(crate) fn update(&mut self, total: TokenUsage) -> TokenUsage {
        let delta = TokenUsage {
            input_tokens: total
                .input_tokens
                .saturating_sub(self.reported.input_tokens),
            output_tokens: total
                .output_tokens
                .saturating_sub(self.reported.output_tokens),
            cache_read_tokens: total
                .cache_read_tokens
                .saturating_sub(self.reported.cache_read_tokens),
            cache_write_tokens: total
                .cache_write_tokens
                .saturating_sub(self.reported.cache_write_tokens),
        };
        self.reported.merge(&delta);
        delta
    }
}

/// OpenAI includes cached tokens in the prompt total. Split it into Nonius billing categories.
pub(crate) fn partition_usage(
    prompt_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    cache_write_tokens: u32,
) -> TokenUsage {
    let cache_read_tokens = cache_read_tokens.min(prompt_tokens);
    let remaining = prompt_tokens - cache_read_tokens;
    let cache_write_tokens = cache_write_tokens.min(remaining);
    TokenUsage {
        input_tokens: remaining - cache_write_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
    }
}
