//! SSE adapter for the OpenAI API and compatible endpoints.

use crate::{
    cache::partition_usage,
    http::require_success,
    map_reqwest_error,
    retry::{retry, RetryPolicy},
    sse::{provider_stream, SseEvent},
    LlmProvider, ProviderCapabilities, ProviderStream,
};
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine};
use nonius_protocol::{
    ChatRequest, ContentBlock, NoniusError, Result, Role, StreamEvent, TokenUsage,
};
use reqwest::Client;
use serde_json::{json, Map, Value};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const DEFAULT_ENDPOINT: &str = "https://api.openai.com/v1/chat/completions";

pub struct OpenAiProvider {
    client: Client,
    api_key: Option<String>,
    endpoint: String,
    retry_policy: RetryPolicy,
    include_stream_usage: bool,
}

pub type OpenAiCompatibleProvider = OpenAiProvider;

impl OpenAiProvider {
    pub fn new(api_key: Option<String>) -> Result<Self> {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(map_reqwest_error)?;
        Ok(Self {
            client,
            api_key,
            endpoint: DEFAULT_ENDPOINT.into(),
            retry_policy: RetryPolicy::default(),
            include_stream_usage: false,
        })
    }

    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = normalize_endpoint(endpoint.into());
        self
    }

    pub fn with_retry_policy(mut self, retry_policy: RetryPolicy) -> Self {
        self.retry_policy = retry_policy;
        self
    }

    pub fn with_stream_usage(mut self, include: bool) -> Self {
        self.include_stream_usage = include;
        self
    }
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
    fn name(&self) -> &str {
        "openai-compatible"
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: true,
            tools: true,
            images: true,
            pdf: false,
        }
    }

    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ProviderStream> {
        let body = request_body(&request, self.include_stream_usage)?;
        let client = self.client.clone();
        let endpoint = self.endpoint.clone();
        let api_key = self.api_key.clone();
        let request_cancel = cancel.clone();
        let retry_cancel = cancel.clone();
        let policy = self.retry_policy.clone();

        let response = retry(&policy, &retry_cancel, move |_| {
            let client = client.clone();
            let endpoint = endpoint.clone();
            let api_key = api_key.clone();
            let body = body.clone();
            let cancel = request_cancel.clone();
            async move {
                let mut builder = client.post(endpoint).json(&body);
                if let Some(api_key) = api_key {
                    if !api_key.is_empty() {
                        builder = builder.bearer_auth(api_key);
                    }
                }
                let response = builder.send().await.map_err(map_reqwest_error)?;
                require_success(response, &cancel).await
            }
        })
        .await?;

        let mut parser = OpenAiStreamParser::default();
        Ok(provider_stream(
            response.bytes_stream(),
            cancel,
            move |event| parser.parse(event),
        ))
    }
}

fn normalize_endpoint(endpoint: String) -> String {
    let endpoint = endpoint.trim_end_matches('/');
    if endpoint.ends_with("/chat/completions") {
        endpoint.to_owned()
    } else {
        format!("{endpoint}/chat/completions")
    }
}

fn request_body(request: &ChatRequest, include_usage: bool) -> Result<Value> {
    let messages = openai_messages(request)?;
    let mut body = Map::new();
    body.insert("model".into(), json!(request.model));
    body.insert("messages".into(), json!(messages));
    body.insert("stream".into(), json!(true));
    if let Some(max_tokens) = request.max_tokens {
        body.insert("max_tokens".into(), json!(max_tokens));
    }
    if let Some(temperature) = request.temperature {
        body.insert("temperature".into(), json!(temperature));
    }
    if !request.tools.is_empty() {
        body.insert(
            "tools".into(),
            json!(request
                .tools
                .iter()
                .map(|tool| json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.input_schema,
                    }
                }))
                .collect::<Vec<_>>()),
        );
    }
    if include_usage {
        body.insert("stream_options".into(), json!({ "include_usage": true }));
    }
    Ok(Value::Object(body))
}

fn openai_messages(request: &ChatRequest) -> Result<Vec<Value>> {
    let mut messages = Vec::new();
    for message in &request.messages {
        let role = match message.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        };

        if message.role == Role::Tool {
            if message.content.is_empty() {
                return Err(NoniusError::Provider(
                    "OpenAI tool message must not be empty".into(),
                ));
            }
            for block in &message.content {
                match block {
                    ContentBlock::ToolResult {
                        tool_call_id,
                        content,
                        ..
                    } => messages.push(json!({
                        "role": "tool",
                        "tool_call_id": tool_call_id,
                        "content": content,
                    })),
                    _ => {
                        return Err(NoniusError::Provider(
                            "OpenAI tool messages must contain a tool result".into(),
                        ));
                    }
                }
            }
            continue;
        }

        let mut text = Vec::new();
        let mut multimodal = Vec::new();
        let mut tool_calls = Vec::new();
        for block in &message.content {
            match block {
                ContentBlock::Text { text: part } => {
                    text.push(part.as_str());
                    multimodal.push(json!({ "type": "text", "text": part }));
                }
                ContentBlock::Image { mime, data } => multimodal.push(json!({
                    "type": "image_url",
                    "image_url": {
                        "url": format!("data:{mime};base64,{}", STANDARD.encode(data)),
                    }
                })),
                ContentBlock::Document { .. } => {
                    return Err(NoniusError::Provider(
                        "OpenAI-compatible providers do not accept inline documents; send extracted text instead".into(),
                    ));
                }
                ContentBlock::ToolUse { id, name, input } => {
                    if message.role != Role::Assistant {
                        return Err(NoniusError::Provider(
                            "OpenAI tool calls are only valid in assistant messages".into(),
                        ));
                    }
                    tool_calls.push(json!({
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": input.to_string(),
                        }
                    }));
                }
                ContentBlock::ToolResult { .. } => {
                    return Err(NoniusError::Provider(
                        "OpenAI tool results must use the tool role".into(),
                    ));
                }
            }
        }

        let has_image = message
            .content
            .iter()
            .any(|block| matches!(block, ContentBlock::Image { .. }));
        let content = if has_image {
            Value::Array(multimodal)
        } else if text.is_empty() {
            Value::Null
        } else {
            Value::String(text.join("\n"))
        };
        let mut entry = Map::new();
        entry.insert("role".into(), json!(role));
        entry.insert("content".into(), content);
        if !tool_calls.is_empty() {
            entry.insert("tool_calls".into(), json!(tool_calls));
        }
        messages.push(Value::Object(entry));
    }
    Ok(messages)
}

#[derive(Default)]
struct OpenAiStreamParser {
    finish_reason: Option<String>,
    ended: bool,
}

impl OpenAiStreamParser {
    fn parse(&mut self, event: SseEvent) -> Result<Vec<StreamEvent>> {
        if self.ended {
            return Ok(Vec::new());
        }
        if event.data == "[DONE]" {
            self.ended = true;
            return Ok(vec![StreamEvent::Finished {
                reason: self.finish_reason.take(),
            }]);
        }
        let mut events = Vec::new();
        for event in parse_event(event)? {
            match event {
                StreamEvent::Finished { reason } => {
                    self.finish_reason = reason.or_else(|| self.finish_reason.take());
                }
                event => events.push(event),
            }
        }
        Ok(events)
    }
}

pub(super) fn parse_event(event: SseEvent) -> Result<Vec<StreamEvent>> {
    if event.data == "[DONE]" {
        return Ok(vec![StreamEvent::Finished { reason: None }]);
    }
    if event.data.is_empty() {
        return Ok(Vec::new());
    }

    let payload: Value = serde_json::from_str(&event.data)
        .map_err(|error| NoniusError::Provider(format!("invalid OpenAI event: {error}")))?;
    if let Some(error) = payload.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| error.as_str())
            .unwrap_or("provider returned an error");
        return Err(NoniusError::Provider(message.to_owned()));
    }

    let mut events = Vec::new();
    if let Some(usage) = payload.get("usage") {
        let details = usage.get("prompt_tokens_details").unwrap_or(&Value::Null);
        let usage = partition_usage(
            read_u32(usage, "prompt_tokens"),
            read_u32(usage, "completion_tokens"),
            read_u32(details, "cached_tokens"),
            read_u32(details, "cache_write_tokens"),
        );
        if usage != TokenUsage::default() {
            events.push(StreamEvent::Usage { usage });
        }
    }

    if let Some(choices) = payload.get("choices").and_then(Value::as_array) {
        for choice in choices {
            let delta = choice.get("delta").unwrap_or(&Value::Null);
            if let Some(content) = delta.get("content") {
                if let Some(text) = content_text(content)? {
                    events.push(StreamEvent::TextDelta { text });
                }
            }
            if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for tool_call in tool_calls {
                    let function = tool_call.get("function").unwrap_or(&Value::Null);
                    events.push(StreamEvent::ToolCallDelta {
                        index: read_required_u32(tool_call, "index")?,
                        id: tool_call
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        name: function
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        arguments_delta: function
                            .get("arguments")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    });
                }
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                events.push(StreamEvent::Finished {
                    reason: Some(reason.to_owned()),
                });
            }
        }
    }
    Ok(events)
}

fn content_text(content: &Value) -> Result<Option<String>> {
    match content {
        Value::Null => Ok(None),
        Value::String(text) if !text.is_empty() => Ok(Some(text.clone())),
        Value::String(_) => Ok(None),
        Value::Array(parts) => {
            let text = parts
                .iter()
                .filter(|part| {
                    part.get("type")
                        .and_then(Value::as_str)
                        .is_none_or(|kind| kind == "text" || kind == "output_text")
                })
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<String>();
            Ok((!text.is_empty()).then_some(text))
        }
        _ => Err(NoniusError::Provider(
            "OpenAI content delta must be text or text parts".into(),
        )),
    }
}

fn read_u32(value: &Value, key: &str) -> u32 {
    value
        .get(key)
        .and_then(Value::as_u64)
        .map(|number| u32::try_from(number).unwrap_or(u32::MAX))
        .unwrap_or_default()
}

fn read_required_u32(value: &Value, key: &str) -> Result<u32> {
    let number = value
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| NoniusError::Provider(format!("invalid OpenAI event field '{key}'")))?;
    u32::try_from(number)
        .map_err(|_| NoniusError::Provider(format!("OpenAI event field '{key}' is too large")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::SseEvent;
    use nonius_protocol::{Message, ToolDefinition};

    fn event(data: &str) -> SseEvent {
        SseEvent {
            event: None,
            data: data.to_owned(),
        }
    }

    #[test]
    fn builds_openai_compatible_request_with_tools_and_image() {
        let request = ChatRequest {
            model: "local-model".into(),
            messages: vec![
                Message::new(Role::System, "system"),
                Message::with_content(
                    Role::User,
                    vec![
                        ContentBlock::Text {
                            text: "what is this".into(),
                        },
                        ContentBlock::Image {
                            mime: "image/png".into(),
                            data: vec![1, 2, 3],
                        },
                    ],
                ),
                Message::with_content(
                    Role::Assistant,
                    vec![ContentBlock::ToolUse {
                        id: "call-1".into(),
                        name: "lookup".into(),
                        input: json!({"key": "x"}),
                    }],
                ),
            ],
            max_tokens: Some(128),
            temperature: None,
            tools: vec![ToolDefinition {
                name: "lookup".into(),
                description: "look up".into(),
                input_schema: json!({"type": "object"}),
            }],
        };
        let body = request_body(&request, true).unwrap();
        assert_eq!(
            body["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AQID"
        );
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["arguments"],
            r#"{"key":"x"}"#
        );
        assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
        assert_eq!(body["stream_options"]["include_usage"], true);
    }

    #[test]
    fn rejects_inline_documents_instead_of_dropping_them() {
        let request = ChatRequest {
            model: "local-model".into(),
            messages: vec![Message::with_content(
                Role::User,
                vec![ContentBlock::Document {
                    mime: "application/pdf".into(),
                    filename: "report.pdf".into(),
                    data: vec![1, 2, 3],
                }],
            )],
            max_tokens: None,
            temperature: None,
            tools: Vec::new(),
        };
        let error = request_body(&request, true).unwrap_err();
        assert!(error.to_string().contains("do not accept inline documents"));
    }

    #[test]
    fn adds_completion_suffix_to_compatible_base_url_only_once() {
        assert_eq!(
            normalize_endpoint("http://localhost:11434/v1/".into()),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            normalize_endpoint("https://host/v1/chat/completions/".into()),
            "https://host/v1/chat/completions"
        );
    }

    #[test]
    fn parses_text_tool_usage_finish_done_and_errors() {
        assert_eq!(
            parse_event(event(
                r#"{"choices":[{"delta":{"content":"hi"},"finish_reason":null}]}"#
            ))
            .unwrap(),
            [StreamEvent::TextDelta { text: "hi".into() }]
        );
        assert_eq!(
            parse_event(event(
                r#"{"choices":[{"delta":{"content":[{"type":"text","text":"df "},{"type":"text","text":"-h"}]},"finish_reason":null}]}"#
            ))
            .unwrap(),
            [StreamEvent::TextDelta { text: "df -h".into() }]
        );
        assert_eq!(
            parse_event(event(
                r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"c1","function":{"name":"lookup","arguments":"{\"x\":"}}]},"finish_reason":null}]}"#
            ))
            .unwrap(),
            [StreamEvent::ToolCallDelta {
                index: 1,
                id: Some("c1".into()),
                name: Some("lookup".into()),
                arguments_delta: "{\"x\":".into(),
            }]
        );
        assert_eq!(
            parse_event(event(
                r#"{"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":3,"prompt_tokens_details":{"cached_tokens":4}}}"#
            ))
            .unwrap(),
            [StreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 8,
                    output_tokens: 3,
                    cache_read_tokens: 4,
                    cache_write_tokens: 0,
                }
            }]
        );
        assert_eq!(
            parse_event(event("[DONE]")).unwrap(),
            [StreamEvent::Finished { reason: None }]
        );
        assert!(matches!(
            parse_event(event(r#"{"error":{"message":"bad request"}}"#)),
            Err(NoniusError::Provider(message)) if message == "bad request"
        ));
    }

    #[test]
    fn usage_separates_cache_writes_from_reads_and_uncached_prompt_tokens() {
        let usage = parse_event(event(
            r#"{"choices":[],"usage":{"prompt_tokens":1500,"completion_tokens":25,"prompt_tokens_details":{"cached_tokens":1000,"cache_write_tokens":300}}}"#,
        )).unwrap();
        assert_eq!(
            usage,
            [StreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 200,
                    output_tokens: 25,
                    cache_read_tokens: 1000,
                    cache_write_tokens: 300,
                },
            }]
        );
    }

    #[test]
    fn keeps_usage_after_finish_reason_and_avoids_duplicate_finished_events() {
        let mut parser = OpenAiStreamParser::default();
        assert_eq!(
            parser
                .parse(event(
                    r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#
                ))
                .unwrap(),
            []
        );
        assert_eq!(
            parser
                .parse(event(
                    r#"{"choices":[],"usage":{"prompt_tokens":4,"completion_tokens":2}}"#
                ))
                .unwrap(),
            [StreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 4,
                    output_tokens: 2,
                    ..TokenUsage::default()
                }
            }]
        );
        assert_eq!(
            parser.parse(event("[DONE]")).unwrap(),
            [StreamEvent::Finished {
                reason: Some("stop".into())
            }]
        );
        assert!(parser.parse(event("[DONE]")).unwrap().is_empty());
    }

    #[test]
    fn refuses_tool_results_without_tool_role() {
        let request = ChatRequest {
            messages: vec![Message::with_content(
                Role::Assistant,
                vec![ContentBlock::ToolResult {
                    tool_call_id: "call-1".into(),
                    content: "done".into(),
                    is_error: false,
                }],
            )],
            ..ChatRequest::new("model", Vec::new())
        };
        assert!(matches!(
            request_body(&request, false),
            Err(NoniusError::Provider(_))
        ));
    }
}
