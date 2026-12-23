//! Deterministic provider for tests and simulations without network access.

use crate::{LlmProvider, ProviderCapabilities, ProviderStream};
use async_trait::async_trait;
use futures_util::stream;
use nonius_protocol::{ChatRequest, NoniusError, Result, StreamEvent};
use std::{collections::VecDeque, sync::Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub struct MockProvider {
    script: Mutex<VecDeque<Result<Vec<StreamEvent>>>>,
}

impl MockProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_responses(responses: impl IntoIterator<Item = Vec<StreamEvent>>) -> Self {
        Self {
            script: Mutex::new(responses.into_iter().map(Ok).collect()),
        }
    }

    pub fn push_response(&self, events: Vec<StreamEvent>) -> Result<()> {
        self.push_script(Ok(events))
    }

    pub fn push_error(&self, error: NoniusError) -> Result<()> {
        self.push_script(Err(error))
    }

    fn push_script(&self, response: Result<Vec<StreamEvent>>) -> Result<()> {
        self.script
            .lock()
            .map_err(|_| NoniusError::Internal("mock response queue lock is poisoned".into()))?
            .push_back(response);
        Ok(())
    }
}

#[async_trait]
impl LlmProvider for MockProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: true,
            tools: true,
            images: true,
            pdf: true,
        }
    }

    async fn stream(
        &self,
        _request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ProviderStream> {
        if cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        let response = self
            .script
            .lock()
            .map_err(|_| NoniusError::Internal("mock response queue lock is poisoned".into()))?
            .pop_front()
            .ok_or_else(|| NoniusError::Provider("skrip mock habis".into()))??;
        Ok(Box::pin(stream::unfold(
            (VecDeque::from(response), cancel, false),
            |(mut events, cancel, finished)| async move {
                if finished {
                    return None;
                }
                if cancel.is_cancelled() {
                    return Some((Err(NoniusError::Cancelled), (events, cancel, true)));
                }
                events
                    .pop_front()
                    .map(|event| (Ok(event), (events, cancel, false)))
            },
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    fn request() -> ChatRequest {
        ChatRequest::new("mock-model", Vec::new())
    }

    #[tokio::test]
    async fn returns_scripted_events_then_ends() {
        let provider = MockProvider::with_responses([vec![
            StreamEvent::TextDelta {
                text: "hello".into(),
            },
            StreamEvent::Finished { reason: None },
        ]]);
        let mut stream = provider
            .stream(request(), CancellationToken::new())
            .await
            .unwrap();

        assert_eq!(
            stream.next().await,
            Some(Ok(StreamEvent::TextDelta {
                text: "hello".into()
            }))
        );
        assert_eq!(
            stream.next().await,
            Some(Ok(StreamEvent::Finished { reason: None }))
        );
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn reports_exhausted_script_and_cancelled_stream() {
        let provider = MockProvider::new();
        assert!(matches!(
            provider.stream(request(), CancellationToken::new()).await,
            Err(NoniusError::Provider(_))
        ));

        provider
            .push_response(vec![StreamEvent::TextDelta { text: "x".into() }])
            .unwrap();
        let cancel = CancellationToken::new();
        let mut stream = provider.stream(request(), cancel.clone()).await.unwrap();
        assert!(matches!(stream.next().await, Some(Ok(_))));
        cancel.cancel();
        assert_eq!(stream.next().await, Some(Err(NoniusError::Cancelled)));
        assert!(stream.next().await.is_none());
    }

    #[tokio::test]
    async fn reports_scripted_provider_errors() {
        let provider = MockProvider::new();
        provider
            .push_error(NoniusError::Provider("fixture error".into()))
            .unwrap();
        assert!(matches!(
            provider.stream(request(), CancellationToken::new()).await,
            Err(NoniusError::Provider(message)) if message == "fixture error"
        ));
    }
}
