//! Try fallback providers before the first response arrives.

use crate::{retry::is_retryable, router::ModelRoute, LlmProvider, ProviderStream};
use futures_util::{stream, StreamExt};
use nonius_models::estimate_prompt_tokens;
use nonius_protocol::{ChatRequest, ContentBlock, NoniusError, Result};
use std::{fmt, future::Future, sync::Arc};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub struct FallbackChain {
    routes: Arc<[ModelRoute]>,
}

impl fmt::Debug for FallbackChain {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_list()
            .entries(self.routes.iter().map(|route| &route.model.id))
            .finish()
    }
}

pub struct StartedStream {
    pub model_id: String,
    pub stream: ProviderStream,
    pub fallback: Option<FallbackNotice>,
}

pub struct FallbackNotice {
    pub from_model: String,
    pub provider: String,
}

impl FallbackChain {
    pub fn new(routes: Vec<ModelRoute>) -> Self {
        Self {
            routes: routes.into(),
        }
    }

    /// Apply outbound checks to every attempt, including when the destination changes.
    pub async fn start<F, Fut>(
        &self,
        primary: &dyn LlmProvider,
        request: ChatRequest,
        cancel: &CancellationToken,
        sanitize: F,
    ) -> Result<StartedStream>
    where
        F: Fn(ChatRequest) -> Fut,
        Fut: Future<Output = Result<ChatRequest>>,
    {
        self.start_with_admission(primary, request, None, cancel, sanitize, |_| {
            std::future::ready(Ok(()))
        })
        .await
    }

    /// Run the final check before sending each request to the adapter.
    pub async fn start_with_admission<F, Fut, A, Admission>(
        &self,
        primary: &dyn LlmProvider,
        request: ChatRequest,
        primary_remote_id: Option<&str>,
        cancel: &CancellationToken,
        sanitize: F,
        admit: A,
    ) -> Result<StartedStream>
    where
        F: Fn(ChatRequest) -> Fut,
        Fut: Future<Output = Result<ChatRequest>>,
        A: Fn(&ChatRequest) -> Admission,
        Admission: Future<Output = Result<()>>,
    {
        if self.routes.is_empty() {
            let request = checked_request(sanitize, request, cancel).await?;
            admit(&request).await?;
            let model_id = request.model.clone();
            let mut outbound = request;
            if let Some(remote_id) = primary_remote_id {
                outbound.model = remote_id.to_owned();
            }
            let stream = open(primary, outbound, cancel).await?;
            return Ok(StartedStream {
                model_id,
                stream,
                fallback: None,
            });
        }

        let primary_request = checked_request(&sanitize, request.clone(), cancel).await?;
        admit(&primary_request).await?;
        let primary_id = primary_request.model.clone();
        let mut outbound = primary_request;
        if let Some(remote_id) = primary_remote_id {
            outbound.model = remote_id.to_owned();
        }
        let mut error = match open_and_confirm(primary, outbound, cancel).await {
            Ok(stream) => {
                return Ok(StartedStream {
                    model_id: primary_id,
                    stream,
                    fallback: None,
                })
            }
            Err(error) => error,
        };
        for route in self.routes.iter() {
            if !is_retryable(&error) {
                break;
            }
            if route.model.id == primary_id || !supports_request(route, &request) {
                continue;
            }
            let mut candidate = request.clone();
            candidate.model.clone_from(&route.model.id);
            candidate.max_tokens = Some(
                candidate
                    .max_tokens
                    .unwrap_or(route.model.max_output)
                    .min(route.model.max_output),
            );
            let mut candidate = checked_request(&sanitize, candidate, cancel).await?;
            if candidate.model != route.model.id {
                return Err(NoniusError::Config(
                    "security guard changed the fallback model ID".into(),
                ));
            }
            if !supports_request(route, &candidate) {
                continue;
            }
            let input_tokens = estimate_prompt_tokens("", &candidate.tools, &candidate.messages);
            let available = route.model.context_window.saturating_sub(input_tokens);
            let limit = candidate
                .max_tokens
                .unwrap_or(route.model.max_output)
                .min(route.model.max_output)
                .min(available);
            if limit == 0 {
                continue;
            }
            candidate.max_tokens = Some(limit);
            admit(&candidate).await?;
            candidate.model = route.model.request_id().to_owned();
            match open_and_confirm(route.provider.as_ref(), candidate, cancel).await {
                Ok(stream) => {
                    return Ok(StartedStream {
                        model_id: route.model.id.clone(),
                        stream,
                        fallback: Some(FallbackNotice {
                            from_model: primary_id,
                            provider: route.model.provider.clone(),
                        }),
                    })
                }
                Err(failure) => error = failure,
            }
        }
        if cancel.is_cancelled() {
            Err(NoniusError::Cancelled)
        } else {
            Err(error)
        }
    }
}

fn supports_request(route: &ModelRoute, request: &ChatRequest) -> bool {
    let capabilities = route.capabilities();
    capabilities.streaming
        && (capabilities.tools || request.tools.is_empty())
        && request
            .messages
            .iter()
            .flat_map(|message| &message.content)
            .all(|block| match block {
                ContentBlock::Text { .. } => true,
                ContentBlock::Image { .. } => capabilities.images,
                ContentBlock::Document { .. } => capabilities.pdf,
                ContentBlock::ToolUse { .. } | ContentBlock::ToolResult { .. } => {
                    capabilities.tools
                }
            })
}

async fn checked_request<F, Fut>(
    sanitize: F,
    request: ChatRequest,
    cancel: &CancellationToken,
) -> Result<ChatRequest>
where
    F: FnOnce(ChatRequest) -> Fut,
    Fut: Future<Output = Result<ChatRequest>>,
{
    let request = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(NoniusError::Cancelled),
        result = sanitize(request) => result?,
    };
    if request.model.trim().is_empty() {
        return Err(NoniusError::Config(
            "security guard returned an empty model ID".into(),
        ));
    }
    Ok(request)
}

async fn open(
    provider: &dyn LlmProvider,
    request: ChatRequest,
    cancel: &CancellationToken,
) -> Result<ProviderStream> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(NoniusError::Cancelled),
        result = provider.stream(request, cancel.clone()) => result,
    }
}

async fn open_and_confirm(
    provider: &dyn LlmProvider,
    request: ChatRequest,
    cancel: &CancellationToken,
) -> Result<ProviderStream> {
    let mut stream = open(provider, request, cancel).await?;
    let first = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(NoniusError::Cancelled),
        item = stream.next() => item,
    };
    // Usage also locks the route so the cost estimate stays associated with the correct model.
    let first = first
        .ok_or_else(|| NoniusError::Network("provider stream ended before any event".into()))??;
    Ok(Box::pin(stream::iter([Ok(first)]).chain(stream)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mock::MockProvider, ProviderCapabilities};
    use async_trait::async_trait;
    use nonius_models::ModelInfo;
    use nonius_protocol::{Message, Role, StreamEvent, TokenUsage};
    use std::{future, sync::Mutex, time::Duration};

    struct RecordingProvider {
        attempts: Mutex<Vec<ChatRequest>>,
        script: MockProvider,
    }

    impl RecordingProvider {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                attempts: Mutex::default(),
                script: MockProvider::new(),
            })
        }
    }

    #[async_trait]
    impl LlmProvider for RecordingProvider {
        fn name(&self) -> &str {
            "recording"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            self.script.capabilities()
        }

        async fn stream(
            &self,
            request: ChatRequest,
            cancel: CancellationToken,
        ) -> Result<ProviderStream> {
            self.attempts.lock().unwrap().push(request.clone());
            self.script.stream(request, cancel).await
        }
    }

    fn route(id: &str, provider: Arc<dyn LlmProvider>) -> ModelRoute {
        let mut model = ModelInfo::fallback(id);
        model.provider = format!("provider-{id}");
        ModelRoute { model, provider }
    }

    fn transient() -> NoniusError {
        NoniusError::Http {
            status: 503,
            message: "unavailable".into(),
            retry_after_secs: None,
        }
    }

    #[tokio::test]
    async fn primary_uses_local_id_for_checks_and_remote_id_for_adapter() {
        let primary = RecordingProvider::new();
        primary
            .script
            .push_response(vec![StreamEvent::TextDelta { text: "ok".into() }])
            .unwrap();
        let seen = Mutex::new(Vec::new());
        let started = FallbackChain::default()
            .start_with_admission(
                primary.as_ref(),
                ChatRequest::new("second::shared", vec![]),
                Some("shared"),
                &CancellationToken::new(),
                |request| future::ready(Ok(request)),
                |request| {
                    seen.lock().unwrap().push(request.model.clone());
                    future::ready(Ok(()))
                },
            )
            .await
            .unwrap();
        assert_eq!(started.model_id, "second::shared");
        assert_eq!(*seen.lock().unwrap(), vec!["second::shared"]);
        assert_eq!(primary.attempts.lock().unwrap()[0].model, "shared");
    }

    #[tokio::test]
    async fn tries_eligible_routes_in_order_and_checks_each_outbound_request() {
        let primary = MockProvider::new();
        primary.push_error(transient()).unwrap();
        let incompatible = RecordingProvider::new();
        let mut too_small = route("tiny", incompatible.clone());
        too_small.model.context_window = 10;
        too_small.model.supports_images = true;
        let first = RecordingProvider::new();
        first.script.push_error(transient()).unwrap();
        let second = RecordingProvider::new();
        second
            .script
            .push_response(vec![StreamEvent::TextDelta {
                text: "answer".into(),
            }])
            .unwrap();
        let mut first_route = route("first", first.clone());
        first_route.model.supports_images = true;
        let mut second_route = route("second", second.clone());
        second_route.model.supports_images = true;
        second_route.model.max_output = 25;
        // 1073 - (4 for the role, 20 for text, and 1027 for image) = 22.
        second_route.model.context_window = 1073;
        let chain = FallbackChain::new(vec![
            route("text-only", incompatible.clone()),
            too_small,
            first_route,
            second_route,
        ]);
        let checked = Mutex::new(Vec::new());
        let mut request = ChatRequest::new(
            "primary",
            vec![Message::with_content(
                Role::User,
                vec![
                    ContentBlock::Text {
                        text: "test".repeat(20),
                    },
                    ContentBlock::Image {
                        mime: "image/png".into(),
                        data: vec![1],
                    },
                ],
            )],
        );
        request.max_tokens = Some(99);
        let mut started = chain
            .start(&primary, request, &CancellationToken::new(), |request| {
                checked.lock().unwrap().push(request.model.clone());
                future::ready(Ok(request))
            })
            .await
            .unwrap();
        assert_eq!(started.model_id, "second");
        assert_eq!(started.fallback.unwrap().provider, "provider-second");
        assert_eq!(
            started.stream.next().await,
            Some(Ok(StreamEvent::TextDelta {
                text: "answer".into()
            }))
        );
        assert!(incompatible.attempts.lock().unwrap().is_empty());
        assert_eq!(first.attempts.lock().unwrap()[0].model, "first");
        assert_eq!(second.attempts.lock().unwrap()[0].max_tokens, Some(22));
        assert_eq!(
            *checked.lock().unwrap(),
            ["primary", "tiny", "first", "second"]
        );
    }

    #[tokio::test]
    async fn stops_on_non_retryable_errors_and_guard_denials() {
        let primary = MockProvider::new();
        let auth_error = NoniusError::Http {
            status: 401,
            message: "unauthorized".into(),
            retry_after_secs: None,
        };
        primary.push_error(auth_error.clone()).unwrap();
        primary.push_error(transient()).unwrap();
        let backup = RecordingProvider::new();
        let chain = FallbackChain::new(vec![route("backup", backup.clone())]);
        let cancel = CancellationToken::new();
        let result = chain
            .start(
                &primary,
                ChatRequest::new("primary", vec![]),
                &cancel,
                |request| future::ready(Ok(request)),
            )
            .await;
        assert!(matches!(result, Err(error) if error == auth_error));

        let result = chain
            .start(
                &primary,
                ChatRequest::new("primary", vec![]),
                &cancel,
                |request| {
                    future::ready(if request.model == "backup" {
                        Err(NoniusError::Provider("policy denied destination".into()))
                    } else {
                        Ok(request)
                    })
                },
            )
            .await;
        assert!(
            matches!(result, Err(NoniusError::Provider(message)) if message == "policy denied destination")
        );
        assert!(backup.attempts.lock().unwrap().is_empty());
    }

    struct InterruptedStream(Option<StreamEvent>);

    #[async_trait]
    impl LlmProvider for InterruptedStream {
        fn name(&self) -> &str {
            "interrupted"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::text_streaming()
        }

        async fn stream(&self, _: ChatRequest, _: CancellationToken) -> Result<ProviderStream> {
            Ok(Box::pin(stream::iter(self.0.clone().map(Ok)).chain(
                stream::iter([Err(NoniusError::Network("disconnected".into()))]),
            )))
        }
    }

    #[tokio::test]
    async fn retries_a_stream_with_no_events_and_keeps_the_first_successful_event() {
        let backup = MockProvider::with_responses([vec![StreamEvent::Finished { reason: None }]]);
        let chain = FallbackChain::new(vec![route("backup", Arc::new(backup))]);
        let started = chain
            .start(
                &InterruptedStream(None),
                ChatRequest::new("primary", vec![]),
                &CancellationToken::new(),
                |request| future::ready(Ok(request)),
            )
            .await
            .unwrap();
        assert_eq!(started.model_id, "backup");
        assert_eq!(
            started.stream.collect::<Vec<_>>().await,
            vec![Ok(StreamEvent::Finished { reason: None })]
        );
    }

    #[tokio::test]
    async fn usage_text_and_tool_events_each_lock_the_stream_to_its_provider() {
        let backup = RecordingProvider::new();
        let chain = FallbackChain::new(vec![route("backup", backup.clone())]);
        for event in [
            StreamEvent::Usage {
                usage: TokenUsage::default(),
            },
            StreamEvent::TextDelta {
                text: "partial".into(),
            },
            StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call".into()),
                name: None,
                arguments_delta: String::new(),
            },
        ] {
            let mut started = chain
                .start(
                    &InterruptedStream(Some(event.clone())),
                    ChatRequest::new("primary", vec![]),
                    &CancellationToken::new(),
                    |request| future::ready(Ok(request)),
                )
                .await
                .unwrap();
            assert_eq!(started.model_id, "primary");
            assert!(started.fallback.is_none());
            assert_eq!(started.stream.next().await, Some(Ok(event)));
            assert!(matches!(
                started.stream.next().await,
                Some(Err(NoniusError::Network(_)))
            ));
        }
        assert!(backup.attempts.lock().unwrap().is_empty());
    }

    struct CancelBeforeFirstEvent;

    #[async_trait]
    impl LlmProvider for CancelBeforeFirstEvent {
        fn name(&self) -> &str {
            "cancelled"
        }

        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities::text_streaming()
        }

        async fn stream(
            &self,
            _: ChatRequest,
            cancel: CancellationToken,
        ) -> Result<ProviderStream> {
            Ok(Box::pin(stream::once(async move {
                cancel.cancel();
                future::pending().await
            })))
        }
    }

    #[tokio::test]
    async fn cancels_before_the_first_event_without_starting_a_backup() {
        let backup = RecordingProvider::new();
        let chain = FallbackChain::new(vec![route("backup", backup.clone())]);
        let cancel = CancellationToken::new();
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            chain.start(
                &CancelBeforeFirstEvent,
                ChatRequest::new("primary", vec![]),
                &cancel,
                |request| future::ready(Ok(request)),
            ),
        )
        .await
        .unwrap();
        assert!(matches!(result, Err(NoniusError::Cancelled)));
        assert!(backup.attempts.lock().unwrap().is_empty());
    }
}
