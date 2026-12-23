//! Local and remote Ollama adapter using Chat Completions.
use crate::openai::OpenAiProvider;
use nonius_config::ProviderConfig;
use nonius_protocol::Result;

const BASE_URL: &str = "http://localhost:11434/v1";

pub(crate) fn from_config(config: &ProviderConfig) -> Result<OpenAiProvider> {
    Ok(OpenAiProvider::new(config.api_key().map(str::to_owned))?
        .with_endpoint(config.base_url.as_deref().unwrap_or(BASE_URL))
        .with_stream_usage(config.prompt_cache))
}
