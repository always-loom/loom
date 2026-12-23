//! Streaming adapter for the Anthropic Messages API.

use crate::{
    cache::CumulativeUsage,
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

const DEFAULT_ENDPOINT: &str = "https://api.anthropic.com/v1/messages";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_MAX_TOKENS: u32 = 4096;

pub struct AnthropicProvider {
    client: Client,
    api_key: String,
    endpoint: String,
    retry_policy: RetryPolicy,
    prompt_cache: bool,
}

impl AnthropicProvider {
    pub fn new(api_key: impl Into<String>) -> Result<Self> {
        let api_key = api_key.into();
        if api_key.trim().is_empty() {
            return Err(NoniusError::Config(
                "Anthropic API key must not be empty".into(),
            ));
        }
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(map_reqwest_error)?;
        Ok(Self {
            client,
            api_key,
            endpoint: DEFAULT_ENDPOINT.into(),
            retry_policy: RetryPolicy::default(),
            prompt_cache: false,
        })
    }

    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    pub fn with_retry_policy(mut self, retry_policy: RetryPolicy) -> Self {
        self.retry_policy = retry_policy;
        self
    }

    pub fn with_prompt_cache(mut self, enabled: bool) -> Self {
        self.prompt_cache = enabled;
        self
    }
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    fn name(&self) -> &str {
        "anthropic"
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
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ProviderStream> {
        let body = request_body(&request, self.prompt_cache)?;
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
                let response = client
                    .post(endpoint)
                    .header("x-api-key", api_key)
                    .header("anthropic-version", ANTHROPIC_VERSION)
                    .json(&body)
                    .send()
                    .await
                    .map_err(map_reqwest_error)?;
                require_success(response, &cancel).await
            }
        })
        .await?;

        let mut usage = CumulativeUsage::default();
        Ok(provider_stream(
            response.bytes_stream(),
            cancel,
            move |event| parse_event(event, &mut usage),
        ))
    }
}

fn request_body(request: &ChatRequest, prompt_cache: bool) -> Result<Value> {
    let mut system = Vec::new();
    let mut messages = Vec::new();

    for message in &request.messages {
        if message.role == Role::System {
            for block in &message.content {
                match block {
                    ContentBlock::Text { text } => system.push(text.as_str()),
                    _ => {
                        return Err(NoniusError::Provider(
                            "Anthropic system messages support text only".into(),
                        ));
                    }
                }
            }
            continue;
        }

        if message.role == Role::Tool
            && (message.content.is_empty()
                || !message
                    .content
                    .iter()
                    .all(|block| matches!(block, ContentBlock::ToolResult { .. })))
        {
            return Err(NoniusError::Provider(
                "Anthropic tool messages must contain a tool result".into(),
            ));
        }
        let role = if message.role == Role::Assistant {
            "assistant"
        } else {
            "user"
        };
        let content = message
            .content
            .iter()
            .map(content_block)
            .collect::<Result<Vec<_>>>()?;
        messages.push(json!({ "role": role, "content": content }));
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(request.model));
    body.insert(
        "max_tokens".into(),
        json!(request.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS)),
    );
    body.insert("messages".into(), json!(messages));
    body.insert("stream".into(), json!(true));
    if prompt_cache {
        body.insert("cache_control".into(), json!({ "type": "ephemeral" }));
    }
    if !system.is_empty() {
        body.insert("system".into(), json!(system.join("\n\n")));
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
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.input_schema,
                }))
                .collect::<Vec<_>>()),
        );
    }
    Ok(Value::Object(body))
}

fn content_block(block: &ContentBlock) -> Result<Value> {
    match block {
        ContentBlock::Text { text } => Ok(json!({ "type": "text", "text": text })),
        ContentBlock::Image { mime, data } => Ok(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": mime,
                "data": STANDARD.encode(data),
            }
        })),
        ContentBlock::Document {
            mime,
            filename,
            data,
        } => Ok(json!({
            "type": "document",
            "source": {
                "type": "base64",
                "media_type": mime,
                "data": STANDARD.encode(data),
            },
            "title": filename,
        })),
        ContentBlock::ToolUse { id, name, input } => Ok(json!({
            "type": "tool_use",
            "id": id,
            "name": name,
            "input": input,
        })),
        ContentBlock::ToolResult {
            tool_call_id,
            content,
            is_error,
        } => Ok(json!({
            "type": "tool_result",
            "tool_use_id": tool_call_id,
            "content": content,
            "is_error": is_error,
        })),
    }
}

fn parse_event(event: SseEvent, usage_tracker: &mut CumulativeUsage) -> Result<Vec<StreamEvent>> {
    if event.data.is_empty() {
        return Ok(Vec::new());
    }
    let payload: Value = serde_json::from_str(&event.data)
        .map_err(|error| NoniusError::Provider(format!("invalid Anthropic event: {error}")))?;
    let event_type = payload
        .get("type")
        .and_then(Value::as_str)
        .or(event.event.as_deref())
        .unwrap_or_default();

    match event_type {
        "error" => {
            let message = payload
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("provider returned an error");
            Err(NoniusError::Provider(message.to_owned()))
        }
        "message_start" => {
            let usage = payload
                .pointer("/message/usage")
                .map(|usage| usage_tracker.update(parse_usage(usage)))
                .unwrap_or_default();
            if usage == TokenUsage::default() {
                Ok(Vec::new())
            } else {
                Ok(vec![StreamEvent::Usage { usage }])
            }
        }
        "content_block_start" => {
            let block = payload.get("content_block").unwrap_or(&Value::Null);
            if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                return Ok(Vec::new());
            }
            let index = read_required_u32(&payload, "index")?;
            let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
            let arguments_delta = if input.as_object().is_some_and(Map::is_empty) {
                String::new()
            } else {
                input.to_string()
            };
            Ok(vec![StreamEvent::ToolCallDelta {
                index,
                id: Some(required_string(block, "id")?),
                name: Some(required_string(block, "name")?),
                arguments_delta,
            }])
        }
        "content_block_delta" => {
            let index = read_required_u32(&payload, "index")?;
            let delta = payload.get("delta").unwrap_or(&Value::Null);
            match delta.get("type").and_then(Value::as_str) {
                Some("text_delta") => Ok(vec![StreamEvent::TextDelta {
                    text: required_string(delta, "text")?,
                }]),
                Some("input_json_delta") => Ok(vec![StreamEvent::ToolCallDelta {
                    index,
                    id: None,
                    name: None,
                    arguments_delta: required_string(delta, "partial_json")?,
                }]),
                _ => Ok(Vec::new()),
            }
        }
        "message_delta" => {
            let mut events = Vec::new();
            let usage = payload
                .get("usage")
                .map(|usage| usage_tracker.update(parse_usage(usage)))
                .unwrap_or_default();
            if usage != TokenUsage::default() {
                events.push(StreamEvent::Usage { usage });
            }
            if let Some(reason) = payload
                .pointer("/delta/stop_reason")
                .and_then(Value::as_str)
            {
                events.push(StreamEvent::Finished {
                    reason: Some(reason.to_owned()),
                });
            }
            Ok(events)
        }
        _ => Ok(Vec::new()),
    }
}

fn parse_usage(value: &Value) -> TokenUsage {
    TokenUsage {
        input_tokens: read_u32(value, "input_tokens"),
        output_tokens: read_u32(value, "output_tokens"),
        cache_read_tokens: read_u32(value, "cache_read_input_tokens"),
        cache_write_tokens: read_u32(value, "cache_creation_input_tokens"),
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
        .ok_or_else(|| NoniusError::Provider(format!("invalid Anthropic event field '{key}'")))?;
    u32::try_from(number)
        .map_err(|_| NoniusError::Provider(format!("Anthropic event field '{key}' is too large")))
}

fn required_string(value: &Value, key: &str) -> Result<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| NoniusError::Provider(format!("invalid Anthropic event field '{key}'")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_event(event: SseEvent) -> Result<Vec<StreamEvent>> {
        super::parse_event(event, &mut CumulativeUsage::default())
    }

    fn event(event: Option<&str>, data: &str) -> SseEvent {
        SseEvent {
            event: event.map(str::to_owned),
            data: data.to_owned(),
        }
    }

    #[test]
    fn builds_messages_tools_and_image_payload() {
        let request = ChatRequest {
            model: "claude-test".into(),
            messages: vec![
                nonius_protocol::Message::new(Role::System, "system prompt"),
                nonius_protocol::Message::with_content(
                    Role::User,
                    vec![
                        ContentBlock::Text {
                            text: "describe".into(),
                        },
                        ContentBlock::Image {
                            mime: "image/png".into(),
                            data: vec![1, 2, 3],
                        },
                        ContentBlock::Document {
                            mime: "application/pdf".into(),
                            filename: "report.pdf".into(),
                            data: vec![4, 5],
                        },
                    ],
                ),
            ],
            max_tokens: Some(200),
            temperature: Some(0.1),
            tools: vec![nonius_protocol::ToolDefinition {
                name: "lookup".into(),
                description: "lookup".into(),
                input_schema: json!({"type": "object"}),
            }],
        };
        let body = request_body(&request, false).unwrap();
        assert_eq!(body["system"], "system prompt");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"][1]["source"]["data"], "AQID");
        assert_eq!(
            body["messages"][0]["content"][2]["source"]["media_type"],
            "application/pdf"
        );
        assert_eq!(body["messages"][0]["content"][2]["title"], "report.pdf");
        assert_eq!(body["messages"][0]["content"][2]["source"]["data"], "BAU=");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(body["stream"], true);
        assert!(body.get("cache_control").is_none());
    }

    #[test]
    fn enables_provider_managed_cache_without_rewriting_prompt_content() {
        let request = ChatRequest::new(
            "claude-test",
            vec![
                nonius_protocol::Message::new(Role::System, "Stable instructions."),
                nonius_protocol::Message::new(Role::User, "Current question."),
            ],
        );
        let mut cached = request_body(&request, true).unwrap();
        assert_eq!(
            cached.as_object_mut().unwrap().remove("cache_control"),
            Some(json!({"type": "ephemeral"}))
        );
        assert_eq!(cached, request_body(&request, false).unwrap());
    }

    #[test]
    fn cumulative_usage_counts_cached_and_uncached_tokens_once_per_stream() {
        let mut tracker = CumulativeUsage::default();
        let frames = [
            r#"{"type":"message_start","message":{"usage":{"input_tokens":40,"cache_read_input_tokens":900,"cache_creation_input_tokens":200,"output_tokens":1}}}"#,
            r#"{"type":"message_delta","usage":{"output_tokens":5}}"#,
            r#"{"type":"message_delta","usage":{"input_tokens":40,"cache_read_input_tokens":900,"cache_creation_input_tokens":200,"output_tokens":5}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}"#,
        ];
        let mut total = TokenUsage::default();
        let mut updates = 0;
        for frame in frames {
            for update in super::parse_event(event(None, frame), &mut tracker).unwrap() {
                if let StreamEvent::Usage { usage } = update {
                    total.merge(&usage);
                    updates += 1;
                }
            }
        }
        assert_eq!(updates, 3);
        assert_eq!(
            total,
            TokenUsage {
                input_tokens: 40,
                cache_read_tokens: 900,
                cache_write_tokens: 200,
                output_tokens: 9,
            }
        );
    }

    #[test]
    fn parses_text_tool_call_usage_finish_and_provider_error() {
        assert_eq!(
            parse_event(event(
                Some("content_block_delta"),
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}"#,
            ))
            .unwrap(),
            [StreamEvent::TextDelta { text: "hi".into() }]
        );
        assert_eq!(
            parse_event(event(
                Some("content_block_start"),
                r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"c1","name":"lookup","input":{}}}"#,
            ))
            .unwrap(),
            [StreamEvent::ToolCallDelta {
                index: 2,
                id: Some("c1".into()),
                name: Some("lookup".into()),
                arguments_delta: String::new(),
            }]
        );
        let usage_and_finish = parse_event(event(
            Some("message_delta"),
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
        ))
        .unwrap();
        assert_eq!(
            usage_and_finish,
            [
                StreamEvent::Usage {
                    usage: TokenUsage {
                        output_tokens: 5,
                        ..TokenUsage::default()
                    }
                },
                StreamEvent::Finished {
                    reason: Some("end_turn".into())
                }
            ]
        );
        assert!(matches!(
            parse_event(event(
                Some("error"),
                r#"{"type":"error","error":{"message":"bad request"}}"#,
            )),
            Err(NoniusError::Provider(message)) if message == "bad request"
        ));
    }

    #[test]
    fn rejects_non_text_system_messages() {
        let request = ChatRequest {
            model: "claude-test".into(),
            messages: vec![nonius_protocol::Message::with_content(
                Role::System,
                vec![ContentBlock::Image {
                    mime: "image/png".into(),
                    data: Vec::new(),
                }],
            )],
            ..ChatRequest::new("unused", Vec::new())
        };
        assert!(matches!(
            request_body(&request, false),
            Err(NoniusError::Provider(_))
        ));
    }
}
