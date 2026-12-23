//! Discover models from a provider endpoint.
//!
//! This module normalizes the chat base URL for each protocol, builds the
//! model-list URL, and parses its response. Only one page is requested
//! (`limit`/`pageSize` 1000); pagination is not followed because provider
//! catalogs currently fit on one page.

use crate::http::require_success;
use crate::map_reqwest_error;
use nonius_protocol::{NoniusError, Result};
use reqwest::Url;
use serde_json::Value;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Total timeout for a model-list request.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(20);
/// Pagination page limit to prevent a broken endpoint from looping forever.
const MAX_DISCOVERY_PAGES: usize = 10;

/// Model metadata discovered from a provider endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoveredModel {
    pub id: String,
    pub context_window: Option<u32>,
    pub max_output: Option<u32>,
    pub supports_images: Option<bool>,
    pub supports_pdf: Option<bool>,
    pub supports_tools: Option<bool>,
}

/// Supported model-list protocols.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    OpenAi,
    Anthropic,
    Gemini,
    Ollama,
}

impl Flavor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Ollama => "ollama",
        }
    }
}

/// Default chat base URL for each protocol.
pub fn default_chat_root(flavor: Flavor) -> &'static str {
    match flavor {
        Flavor::OpenAi => "https://api.openai.com/v1",
        Flavor::Anthropic => "https://api.anthropic.com",
        Flavor::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
        Flavor::Ollama => "http://localhost:11434/v1",
    }
}

/// Allowlisted environment variable prefixes for provider credentials.
const ALLOWED_KEY_ENV_PREFIXES: &[&str] = &[
    "OPENAI_",
    "ANTHROPIC_",
    "GEMINI_",
    "GOOGLE_",
    "NONIUS_",
    "OLLAMA_",
    "MISTRAL_",
    "GROQ_",
    "DEEPSEEK_",
    "OPENROUTER_",
    "XAI_",
    "COHERE_",
    "TOGETHER_",
    "FIREWORKS_",
    "AZURE_OPENAI_",
];

/// Validate that a provider credential environment variable name uses an
/// allowlisted provider prefix and ends with `_KEY` or `_TOKEN`.
pub fn validate_key_env(name: &str) -> Result<()> {
    let trimmed = name.trim();
    let valid_chars = !trimmed.is_empty()
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
    let allowed_prefix = ALLOWED_KEY_ENV_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix));
    let allowed_suffix = trimmed.ends_with("_KEY") || trimmed.ends_with("_TOKEN");
    if !valid_chars || !allowed_prefix || !allowed_suffix {
        return Err(NoniusError::Config(format!(
            "invalid credential environment variable '{name}': must use an allowlisted provider prefix and end with _KEY or _TOKEN"
        )));
    }
    Ok(())
}

/// Normalize a user endpoint to the chat base URL stored as `base_url`.
/// `None` means the default endpoint is used.
pub fn chat_root(flavor: Flavor, endpoint: Option<&str>) -> Result<Option<String>> {
    chat_root_inner(flavor, endpoint, false)
}

fn chat_root_inner(
    flavor: Flavor,
    endpoint: Option<&str>,
    allow_loopback: bool,
) -> Result<Option<String>> {
    let Some(endpoint) = endpoint.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let url = validate_endpoint_with_loopback(endpoint, allow_loopback)?;
    let trimmed = endpoint.trim_end_matches('/');
    let root = match flavor {
        Flavor::OpenAi | Flavor::Gemini => openai_root(trimmed, &url),
        Flavor::Anthropic => {
            let without_messages = strip_suffix(trimmed, "/v1/messages");
            strip_suffix(without_messages, "/v1").to_owned()
        }
        Flavor::Ollama => {
            let base = strip_suffix(trimmed, "/chat/completions");
            if base.ends_with("/v1") {
                base.to_owned()
            } else {
                format!("{base}/v1")
            }
        }
    };
    Ok(Some(root))
}

/// Model-list URL for the chat base URL, or the default when `None`.
pub fn models_url(flavor: Flavor, chat_root: Option<&str>) -> Result<String> {
    models_url_inner(flavor, chat_root, false)
}

fn models_url_inner(
    flavor: Flavor,
    chat_root: Option<&str>,
    allow_loopback: bool,
) -> Result<String> {
    let root = chat_root.map(|root| root.trim_end_matches('/'));
    if let Some(root) = root {
        validate_endpoint_with_loopback(root, allow_loopback)?;
    }
    Ok(match flavor {
        Flavor::OpenAi => format!("{}/models", root.unwrap_or(default_chat_root(flavor))),
        Flavor::Anthropic => format!(
            "{}/v1/models?limit=1000",
            root.unwrap_or(default_chat_root(flavor))
        ),
        Flavor::Gemini => match root {
            Some(root) => format!("{root}/models"),
            None => "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000".into(),
        },
        Flavor::Ollama => {
            let root = root.unwrap_or("http://localhost:11434");
            format!("{}/api/tags", strip_suffix(root, "/v1"))
        }
    })
}

/// Authentication header for a model-list request; empty when no key is set.
pub fn auth_headers(
    flavor: Flavor,
    chat_root: Option<&str>,
    key: Option<&str>,
) -> Vec<(&'static str, String)> {
    let Some(key) = key.filter(|key| !key.is_empty()) else {
        return Vec::new();
    };
    match flavor {
        Flavor::Anthropic => vec![
            ("x-api-key", key.to_owned()),
            ("anthropic-version", "2023-06-01".to_owned()),
        ],
        Flavor::Gemini if chat_root.is_none() => vec![("x-goog-api-key", key.to_owned())],
        Flavor::OpenAi | Flavor::Gemini | Flavor::Ollama => {
            vec![("authorization", format!("Bearer {key}"))]
        }
    }
}

/// Parse the model-list body and filter out non-chat models.
pub fn parse_models(flavor: Flavor, body: &str) -> Result<Vec<String>> {
    let (models, _) = parse_model_page(flavor, body)?;
    Ok(models.into_iter().map(|model| model.id).collect())
}

/// Parse one model-list page with metadata and the next-page cursor.
pub fn parse_model_page(
    flavor: Flavor,
    body: &str,
) -> Result<(Vec<DiscoveredModel>, Option<String>)> {
    let value: Value = serde_json::from_str(body).map_err(|_| {
        NoniusError::Provider(
            "the model list response is not valid JSON; the endpoint may not support model listing"
                .into(),
        )
    })?;
    let (items, next_cursor): (Vec<DiscoveredModel>, Option<String>) = match flavor {
        Flavor::OpenAi | Flavor::Anthropic => {
            let parsed = array(&value, "data")?
                .iter()
                .filter_map(|item| {
                    let id = item.get("id").and_then(Value::as_str)?;
                    if flavor == Flavor::OpenAi && !is_chat_model(id) {
                        return None;
                    }
                    Some(parse_openai_item(id, item))
                })
                .collect();
            let cursor = if flavor == Flavor::Anthropic
                && value.get("has_more").and_then(Value::as_bool) == Some(true)
            {
                value
                    .get("last_id")
                    .and_then(Value::as_str)
                    .filter(|cursor| !cursor.is_empty())
                    .map(str::to_owned)
            } else {
                None
            };
            (parsed, cursor)
        }
        Flavor::Gemini => {
            let parsed = array(&value, "models")?
                .iter()
                .filter(|item| {
                    item.get("supportedGenerationMethods")
                        .and_then(Value::as_array)
                        .is_some_and(|methods| {
                            methods
                                .iter()
                                .any(|method| method.as_str() == Some("generateContent"))
                        })
                })
                .filter_map(|item| {
                    let name = item.get("name").and_then(Value::as_str)?;
                    let id = name.strip_prefix("models/").unwrap_or(name).to_owned();
                    Some(DiscoveredModel {
                        id,
                        context_window: item
                            .get("inputTokenLimit")
                            .and_then(Value::as_u64)
                            .and_then(|value| u32::try_from(value).ok())
                            .filter(|value| *value > 0),
                        max_output: item
                            .get("outputTokenLimit")
                            .and_then(Value::as_u64)
                            .and_then(|value| u32::try_from(value).ok())
                            .filter(|value| *value > 0),
                        ..Default::default()
                    })
                })
                .collect();
            let cursor = value
                .get("nextPageToken")
                .and_then(Value::as_str)
                .filter(|cursor| !cursor.is_empty())
                .map(str::to_owned);
            (parsed, cursor)
        }
        Flavor::Ollama => {
            let parsed = array(&value, "models")?
                .iter()
                .filter_map(|item| {
                    item.get("name")
                        .or_else(|| item.get("model"))
                        .and_then(Value::as_str)
                        .map(|id| DiscoveredModel {
                            id: id.to_owned(),
                            ..Default::default()
                        })
                })
                .collect();
            (parsed, None)
        }
    };
    let mut unique: Vec<DiscoveredModel> = Vec::with_capacity(items.len());
    for item in items {
        if !item.id.is_empty() && !unique.iter().any(|existing| existing.id == item.id) {
            unique.push(item);
        }
    }
    Ok((unique, next_cursor))
}

/// Request the model list from a provider endpoint.
pub async fn discover_models(
    flavor: Flavor,
    endpoint: Option<&str>,
    key: Option<&str>,
) -> Result<Vec<String>> {
    Ok(discover_model_details(flavor, endpoint, key)
        .await?
        .into_iter()
        .map(|model| model.id)
        .collect())
}

/// Request the model list with metadata and follow pagination when available.
pub async fn discover_model_details(
    flavor: Flavor,
    endpoint: Option<&str>,
    key: Option<&str>,
) -> Result<Vec<DiscoveredModel>> {
    discover_model_details_inner(flavor, endpoint, key, false).await
}

async fn discover_model_details_inner(
    flavor: Flavor,
    endpoint: Option<&str>,
    key: Option<&str>,
    allow_loopback: bool,
) -> Result<Vec<DiscoveredModel>> {
    let root = chat_root_inner(flavor, endpoint, allow_loopback)?;
    let base_url = models_url_inner(flavor, root.as_deref(), allow_loopback)?;
    let client = reqwest::Client::builder()
        .timeout(DISCOVERY_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(map_reqwest_error)?;
    let headers = auth_headers(flavor, root.as_deref(), key);

    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_DISCOVERY_PAGES {
        let url = paginated_url(flavor, &base_url, cursor.as_deref())?;
        let mut request = client.get(&url);
        for (name, value) in &headers {
            request = request.header(*name, value);
        }
        let response = request.send().await.map_err(map_reqwest_error)?;
        let response = require_success(response, &CancellationToken::new()).await?;
        let body = response.text().await.map_err(map_reqwest_error)?;
        let (page, next) = parse_model_page(flavor, &body)?;
        for model in page {
            if !all
                .iter()
                .any(|existing: &DiscoveredModel| existing.id == model.id)
            {
                all.push(model);
            }
        }
        if next.is_none() || next == cursor {
            break;
        }
        cursor = next;
    }
    Ok(all)
}

fn paginated_url(flavor: Flavor, base_url: &str, cursor: Option<&str>) -> Result<String> {
    let Some(cursor) = cursor else {
        return Ok(base_url.to_owned());
    };
    let mut url = Url::parse(base_url)
        .map_err(|error| NoniusError::Config(format!("invalid discovery URL: {error}")))?;
    match flavor {
        Flavor::Anthropic => {
            url.query_pairs_mut().append_pair("after_id", cursor);
        }
        Flavor::Gemini => {
            url.query_pairs_mut().append_pair("pageToken", cursor);
        }
        Flavor::OpenAi | Flavor::Ollama => {}
    }
    Ok(url.into())
}

fn parse_openai_item(id: &str, item: &Value) -> DiscoveredModel {
    let context_window = item
        .get("context_length")
        .or_else(|| item.get("context_window"))
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0);
    let max_output = item
        .get("top_provider")
        .and_then(|provider| provider.get("max_completion_tokens"))
        .or_else(|| item.get("max_completion_tokens"))
        .or_else(|| item.get("max_output_tokens"))
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0);
    let modalities = item
        .get("architecture")
        .and_then(|arch| arch.get("input_modalities"))
        .and_then(Value::as_array);
    let capabilities = item.get("capabilities");
    let supports_images = modalities
        .map(|list| list.iter().any(|entry| entry.as_str() == Some("image")))
        .or_else(|| {
            capabilities
                .and_then(|caps| caps.get("vision"))
                .and_then(Value::as_bool)
        });
    let supports_pdf = modalities
        .map(|list| {
            list.iter()
                .any(|entry| entry.as_str() == Some("file") || entry.as_str() == Some("pdf"))
        })
        .or_else(|| {
            capabilities
                .and_then(|caps| caps.get("pdf"))
                .and_then(Value::as_bool)
        });
    let supports_tools = item
        .get("supported_parameters")
        .and_then(Value::as_array)
        .filter(|params| !params.is_empty())
        .map(|params| params.iter().any(|entry| entry.as_str() == Some("tools")))
        .or_else(|| {
            capabilities
                .and_then(|caps| caps.get("tools"))
                .and_then(Value::as_bool)
        });
    DiscoveredModel {
        id: id.to_owned(),
        context_window,
        max_output,
        supports_images,
        supports_pdf,
        supports_tools,
    }
}

#[cfg(test)]
fn validate_endpoint(endpoint: &str) -> Result<Url> {
    validate_endpoint_with_loopback(endpoint, false)
}

fn validate_endpoint_with_loopback(endpoint: &str, _allow_loopback: bool) -> Result<Url> {
    let invalid = || {
        NoniusError::Config(format!(
            "invalid endpoint '{endpoint}': expected an http(s) URL such as https://api.example.com/v1"
        ))
    };
    let url = Url::parse(endpoint).map_err(|_| invalid())?;
    // `Url` normalizes `https:///v1` to host `v1`; reject an empty authority.
    let authority_present = endpoint
        .split_once("://")
        .is_some_and(|(_, rest)| !rest.is_empty() && !rest.starts_with('/'));
    if !authority_present
        || !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(str::is_empty)
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    let host = url.host_str().unwrap_or_default();
    let trimmed_host = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host)
        .trim_end_matches('.');
    let reject_ip = |ip: IpAddr| -> Result<()> {
        if is_blocked_ip(ip) {
            return Err(NoniusError::Config(format!(
                "blocked endpoint address '{ip}': link-local, unspecified, multicast, and broadcast addresses are not allowed"
            )));
        }
        Ok(())
    };
    if let Ok(ip) = trimmed_host.parse::<IpAddr>() {
        reject_ip(ip)?;
    } else if let Some(port) = url.port_or_known_default() {
        if let Ok(addrs) = (trimmed_host, port).to_socket_addrs() {
            for addr in addrs {
                reject_ip(addr.ip())?;
            }
        }
    }
    Ok(url)
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_documentation()
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(mapped));
            }
            v6.is_unspecified() || v6.is_multicast() || v6.is_unicast_link_local()
        }
    }
}

fn openai_root(trimmed: &str, url: &Url) -> String {
    let base = strip_suffix(trimmed, "/chat/completions");
    let path_empty = url.path().trim_matches('/').is_empty();
    if url.host_str() == Some("api.openai.com") && path_empty {
        format!("{base}/v1")
    } else {
        base.to_owned()
    }
}

fn strip_suffix<'a>(value: &'a str, suffix: &str) -> &'a str {
    value
        .strip_suffix(suffix)
        .unwrap_or(value)
        .trim_end_matches('/')
}

fn array<'a>(value: &'a Value, field: &str) -> Result<&'a Vec<Value>> {
    value.get(field).and_then(Value::as_array).ok_or_else(|| {
        NoniusError::Provider(format!(
            "the model list response has no '{field}' array; the endpoint may not support model listing"
        ))
    })
}

fn is_chat_model(id: &str) -> bool {
    const NON_CHAT: [&str; 9] = [
        "embedding",
        "tts",
        "whisper",
        "transcribe",
        "dall-e",
        "moderation",
        "image",
        "audio",
        "realtime",
    ];
    let id = id.to_ascii_lowercase();
    !NON_CHAT.iter().any(|marker| id.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn chat_root_normalizes_openai_and_anthropic_roots() {
        assert_eq!(
            chat_root(Flavor::OpenAi, Some("https://api.openai.com/")).unwrap(),
            Some("https://api.openai.com/v1".into())
        );
        assert_eq!(
            chat_root(
                Flavor::OpenAi,
                Some("https://openrouter.ai/api/v1/chat/completions")
            )
            .unwrap(),
            Some("https://openrouter.ai/api/v1".into())
        );
        assert_eq!(
            chat_root(
                Flavor::Anthropic,
                Some("https://proxy.example/v1/messages/")
            )
            .unwrap(),
            Some("https://proxy.example".into())
        );
        assert_eq!(chat_root(Flavor::Anthropic, None).unwrap(), None);
    }

    #[test]
    fn chat_root_adds_v1_for_ollama_and_gemini_custom_endpoints() {
        assert_eq!(
            chat_root(Flavor::Ollama, Some("http://ollama.example:11434")).unwrap(),
            Some("http://ollama.example:11434/v1".into())
        );
        assert_eq!(chat_root(Flavor::Ollama, None).unwrap(), None);
        assert_eq!(
            chat_root(Flavor::Gemini, Some("https://gateway.example/v1")).unwrap(),
            Some("https://gateway.example/v1".into())
        );
        assert_eq!(chat_root(Flavor::Gemini, None).unwrap(), None);
    }

    #[test]
    fn models_url_uses_each_protocol_without_double_slashes() {
        assert_eq!(
            models_url(Flavor::OpenAi, None).unwrap(),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            models_url(Flavor::Anthropic, Some("https://api.anthropic.com/")).unwrap(),
            "https://api.anthropic.com/v1/models?limit=1000"
        );
        assert_eq!(
            models_url(Flavor::Gemini, None).unwrap(),
            "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000"
        );
        assert_eq!(
            models_url(Flavor::Ollama, Some("http://ollama.example:11434/v1")).unwrap(),
            "http://ollama.example:11434/api/tags"
        );
        assert_eq!(
            models_url(Flavor::Ollama, None).unwrap(),
            "http://localhost:11434/api/tags"
        );
        assert_eq!(
            models_url(Flavor::OpenAi, Some("http://openai.example:8080/v1/")).unwrap(),
            "http://openai.example:8080/v1/models"
        );
    }

    #[test]
    fn validate_endpoint_blocks_ssrf_addresses() {
        for blocked in [
            "http://169.254.169.254/latest/meta-data",
            "http://0.0.0.0:8080/v1",
            "http://[::]/v1",
            "http://[fe80::1]/v1",
            "http://[::ffff:169.254.169.254]/v1",
        ] {
            assert!(
                validate_endpoint(blocked).is_err(),
                "expected blocked endpoint: {blocked}"
            );
        }
        for allowed in [
            "http://localhost:11434",
            "http://127.0.0.1:11434",
            "http://10.0.0.2:11434",
            "http://192.168.1.10:8080",
            "http://172.16.0.1/v1",
            "http://[::1]:8080/v1",
            "http://[fc00::1]/v1",
            "http://[fd00::1]/v1",
            "http://[::ffff:127.0.0.1]:8080/v1",
        ] {
            assert!(
                validate_endpoint(allowed).is_ok(),
                "expected allowed endpoint: {allowed}"
            );
        }
    }

    #[test]
    fn validate_key_env_allows_only_provider_keys() {
        assert!(validate_key_env("OPENAI_API_KEY").is_ok());
        assert!(validate_key_env("ANTHROPIC_TOKEN").is_ok());
        assert!(validate_key_env("AZURE_OPENAI_API_KEY").is_ok());
        assert!(validate_key_env("AWS_SECRET_ACCESS_KEY").is_err());
        assert!(validate_key_env("PATH").is_err());
        assert!(validate_key_env("OPENAI_BASE_URL").is_err());
    }

    #[test]
    fn rejects_endpoints_without_http_scheme_or_host() {
        assert!(chat_root(Flavor::OpenAi, Some("api.example.com/v1")).is_err());
        assert!(chat_root(Flavor::OpenAi, Some("ftp://example.com")).is_err());
        assert!(chat_root(Flavor::OpenAi, Some("https:///v1")).is_err());
        assert!(chat_root(Flavor::OpenAi, Some("https://example.com/v1?x=1")).is_err());
    }

    #[test]
    fn auth_headers_follow_each_protocol() {
        assert_eq!(
            auth_headers(Flavor::OpenAi, None, Some("k")),
            [("authorization", "Bearer k".to_owned())]
        );
        assert_eq!(
            auth_headers(Flavor::Ollama, None, Some("k")),
            [("authorization", "Bearer k".to_owned())]
        );
        assert_eq!(
            auth_headers(Flavor::Anthropic, None, Some("k")),
            [
                ("x-api-key", "k".to_owned()),
                ("anthropic-version", "2023-06-01".to_owned())
            ]
        );
        assert_eq!(
            auth_headers(Flavor::Gemini, None, Some("k")),
            [("x-goog-api-key", "k".to_owned())]
        );
        assert_eq!(
            auth_headers(Flavor::Gemini, Some("https://gw.example/v1"), Some("k")),
            [("authorization", "Bearer k".to_owned())]
        );
        assert!(auth_headers(Flavor::OpenAi, None, None).is_empty());
    }

    #[test]
    fn parse_openai_filters_non_chat_models() {
        let body = r#"{"data":[{"id":"gpt-4o"},{"id":"text-embedding-3-small"},{"id":"whisper-1"},{"id":"dall-e-3"},{"id":"gpt-4o-mini"},{"id":"gpt-4o"}]}"#;
        assert_eq!(
            parse_models(Flavor::OpenAi, body).unwrap(),
            ["gpt-4o", "gpt-4o-mini"]
        );
    }

    #[test]
    fn parse_anthropic_reads_data_ids() {
        let body = r#"{"data":[{"id":"claude-sonnet-4-5","type":"model"}],"has_more":false}"#;
        assert_eq!(
            parse_models(Flavor::Anthropic, body).unwrap(),
            ["claude-sonnet-4-5"]
        );
    }

    #[test]
    fn parse_gemini_keeps_generate_content_and_strips_prefix() {
        let body = r#"{"models":[{"name":"models/gemini-2.5-pro","supportedGenerationMethods":["generateContent"]},{"name":"models/text-embedding-004","supportedGenerationMethods":["embedContent"]}]}"#;
        assert_eq!(
            parse_models(Flavor::Gemini, body).unwrap(),
            ["gemini-2.5-pro"]
        );
    }

    #[test]
    fn parse_ollama_reads_model_names() {
        let body = r#"{"models":[{"name":"llama3.2:latest","model":"llama3.2:latest"}]}"#;
        assert_eq!(
            parse_models(Flavor::Ollama, body).unwrap(),
            ["llama3.2:latest"]
        );
    }

    #[test]
    fn rejects_malformed_json() {
        assert!(parse_models(Flavor::OpenAi, "<html>blocked</html>").is_err());
        assert!(parse_models(Flavor::OpenAi, r#"{"error":"nope"}"#).is_err());
    }

    #[tokio::test]
    async fn discovers_models_over_http_with_bearer_key() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            let body = r#"{"data":[{"id":"tiny-model"}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });

        let endpoint = format!("http://127.0.0.1:{port}/v1");
        let models =
            discover_model_details_inner(Flavor::OpenAi, Some(&endpoint), Some("test-key"), true)
                .await
                .unwrap()
                .into_iter()
                .map(|model| model.id)
                .collect::<Vec<_>>();
        let request = server.join().unwrap();

        assert_eq!(models, ["tiny-model"]);
        assert!(request.starts_with("GET /v1/models HTTP/1.1"), "{request}");
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer test-key"),
            "{request}"
        );
    }

    #[test]
    fn parses_openrouter_and_gemini_metadata_and_pagination_cursors() {
        let openrouter = r#"{"data":[{"id":"anthropic/claude-sonnet-4","context_length":200000,"top_provider":{"max_completion_tokens":16384},"architecture":{"input_modalities":["text","image","file"]},"supported_parameters":["tools","temperature"]}]}"#;
        let (models, cursor) = parse_model_page(Flavor::OpenAi, openrouter).unwrap();
        assert!(cursor.is_none());
        assert_eq!(
            models,
            vec![DiscoveredModel {
                id: "anthropic/claude-sonnet-4".into(),
                context_window: Some(200_000),
                max_output: Some(16_384),
                supports_images: Some(true),
                supports_pdf: Some(true),
                supports_tools: Some(true),
            }]
        );

        let gemini = r#"{"models":[{"name":"models/gemini-2.5-pro","inputTokenLimit":1048576,"outputTokenLimit":65536,"supportedGenerationMethods":["generateContent"]}],"nextPageToken":"tok2"}"#;
        let (models, cursor) = parse_model_page(Flavor::Gemini, gemini).unwrap();
        assert_eq!(cursor.as_deref(), Some("tok2"));
        assert_eq!(models[0].context_window, Some(1_048_576));
        assert_eq!(models[0].max_output, Some(65_536));

        let anthropic = r#"{"data":[{"id":"claude-1"}],"has_more":true,"last_id":"claude-1"}"#;
        let (_, cursor) = parse_model_page(Flavor::Anthropic, anthropic).unwrap();
        assert_eq!(cursor.as_deref(), Some("claude-1"));
        assert_eq!(
            paginated_url(
                Flavor::Anthropic,
                "https://api.anthropic.com/v1/models?limit=1000",
                Some("claude-1")
            )
            .unwrap(),
            "https://api.anthropic.com/v1/models?limit=1000&after_id=claude-1"
        );
    }

    #[tokio::test]
    async fn follows_multi_page_pagination_over_http() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut paths = Vec::new();
            for page in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut buffer).unwrap();
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                }
                let req_text = String::from_utf8_lossy(&request);
                paths.push(req_text.lines().next().unwrap_or_default().to_owned());
                let body = if page == 0 {
                    r#"{"data":[{"id":"claude-1"}],"has_more":true,"last_id":"claude-1"}"#
                } else {
                    r#"{"data":[{"id":"claude-2"}],"has_more":false}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            paths
        });

        let endpoint = format!("http://127.0.0.1:{port}");
        let models =
            discover_model_details_inner(Flavor::Anthropic, Some(&endpoint), Some("ant-key"), true)
                .await
                .unwrap()
                .into_iter()
                .map(|model| model.id)
                .collect::<Vec<_>>();
        let paths = server.join().unwrap();

        assert_eq!(models, ["claude-1", "claude-2"]);
        assert!(
            paths[0].starts_with("GET /v1/models?limit=1000 HTTP/1.1"),
            "{paths:?}"
        );
        assert!(
            paths[1].starts_with("GET /v1/models?limit=1000&after_id=claude-1 HTTP/1.1"),
            "{paths:?}"
        );
    }
}
