//! LLM provider abstractions and vendor API adapters.
use async_trait::async_trait;
use futures_util::Stream;
use nonius_protocol::{ChatRequest, NoniusError, Result, StreamEvent};
use std::pin::Pin;
use tokio_util::sync::CancellationToken;

pub mod anthropic;
pub mod cache;
pub mod capabilities;
pub mod discovery;
pub mod fallback;
pub mod gemini;
mod http;
pub mod mock;
pub mod ollama;
pub mod openai;
pub mod registry;
pub mod retry;
pub mod router;

mod sse;

pub use capabilities::ProviderCapabilities;
pub use registry::ProviderRegistry;

pub type ProviderStream = Pin<Box<dyn Stream<Item = Result<StreamEvent>> + Send + 'static>>;

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn name(&self) -> &str;

    fn capabilities(&self) -> ProviderCapabilities;

    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ProviderStream>;
}

pub(crate) fn map_reqwest_error(error: reqwest::Error) -> NoniusError {
    if error.is_builder() {
        NoniusError::Config("invalid provider request configuration".into())
    } else {
        NoniusError::Network(error.to_string())
    }
}
