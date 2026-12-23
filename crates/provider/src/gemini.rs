//! Gemini adapter using Google's OpenAI-compatible endpoint.
use crate::openai::OpenAiProvider;
use nonius_config::ProviderConfig;
use nonius_protocol::{NoniusError, Result};

const BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/openai";

pub(crate) fn from_config(config: &ProviderConfig) -> Result<OpenAiProvider> {
    let key = config.api_key().ok_or_else(|| {
        NoniusError::Config(format!(
            "Gemini credentials are unavailable. Check {} or the keyring",
            config.api_key_env.as_deref().unwrap_or("GEMINI_API_KEY")
        ))
    })?;
    Ok(OpenAiProvider::new(Some(key.to_owned()))?
        .with_endpoint(config.base_url.as_deref().unwrap_or(BASE_URL))
        .with_stream_usage(config.prompt_cache))
}
