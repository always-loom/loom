//! Telegram Bot API and Discord REST adapters.
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::json;
use std::{
    error::Error,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub struct Transport {
    client: Client,
    bot: Bot,
    channel: i64,
    sender: i64,
    started: u64,
}

enum Bot {
    Telegram {
        endpoint: String,
        offset: Option<i64>,
    },
    Discord {
        endpoint: String,
        token: String,
        after: Option<u64>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("could not read the bot response")]
    InvalidResponse,
    #[error("could not reach the bot service")]
    Network,
    #[error("the bot service returned HTTP {0}")]
    Status(StatusCode),
    #[error("the bot service rate-limited the request")]
    RateLimit(Duration),
}

impl ApiError {
    pub fn retry_delay(&self) -> Option<Duration> {
        match self {
            Self::RateLimit(delay) => Some(*delay),
            Self::Network => Some(Duration::from_secs(5)),
            Self::Status(code) if code.is_server_error() => Some(Duration::from_secs(5)),
            _ => None,
        }
    }
}

impl Transport {
    pub fn from_env(mode: &str) -> Result<Self, Box<dyn Error>> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(35))
            .user_agent(concat!(
                "Loom (https://github.com/pandhu-rendra/loom, ",
                env!("CARGO_PKG_VERSION"),
                ")"
            ))
            .build()?;
        let channel: i64 = std::env::var("LOOM_GATEWAY_CHANNEL")?.parse()?;
        let sender: i64 = std::env::var("LOOM_GATEWAY_USER")?.parse()?;
        let bot = match mode {
            "telegram" if sender > 0 && channel != 0 => {
                let token = std::env::var("LOOM_TELEGRAM_BOT_TOKEN")?;
                if !valid_telegram_token(&token) {
                    return Err("invalid LOOM_TELEGRAM_BOT_TOKEN format".into());
                }
                Bot::Telegram {
                    endpoint: format!("https://api.telegram.org/bot{token}"),
                    offset: None,
                }
            }
            "discord" if sender > 0 && channel > 0 => {
                let token = std::env::var("LOOM_DISCORD_BOT_TOKEN")?;
                if token.is_empty()
                    || !token
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
                {
                    return Err("invalid LOOM_DISCORD_BOT_TOKEN format".into());
                }
                Bot::Discord {
                    endpoint: format!("https://discord.com/api/v10/channels/{channel}/messages"),
                    token,
                    after: None,
                }
            }
            _ => return Err("invalid gateway mode, channel ID, or user ID".into()),
        };
        Ok(Self {
            client,
            bot,
            channel,
            sender,
            started: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        })
    }

    pub async fn poll(&mut self) -> Result<Vec<String>, ApiError> {
        match &mut self.bot {
            Bot::Telegram { endpoint, offset } => {
                let mut body = json!({"timeout":25,"allowed_updates":["message"],"limit":10});
                if let Some(offset) = offset {
                    body["offset"] = json!(offset);
                }
                let updates: Telegram<Vec<TelegramUpdate>> = fetch(
                    self.client
                        .post(format!("{endpoint}/getUpdates"))
                        .json(&body),
                )
                .await?;
                if !updates.ok {
                    return Err(ApiError::InvalidResponse);
                }
                let mut prompts = Vec::new();
                for update in updates.result {
                    *offset = Some(
                        update
                            .update_id
                            .saturating_add(1)
                            .max(offset.unwrap_or_default()),
                    );
                    prompts.extend(update.message.and_then(|message| {
                        message.authorized_prompt(self.channel, self.sender, self.started)
                    }));
                }
                Ok(prompts)
            }
            Bot::Discord {
                endpoint,
                token,
                after,
            } => {
                let initialized = after.is_some();
                let mut request = self
                    .client
                    .get(endpoint.as_str())
                    .header("Authorization", format!("Bot {token}"));
                if let Some(cursor) = after {
                    request = request.query(&[("limit", 10), ("after", *cursor)]);
                } else {
                    request = request.query(&[("limit", 1)]);
                }
                let messages: Vec<DiscordMessage> = fetch(request).await?;
                let mut messages = messages
                    .into_iter()
                    .filter_map(|msg| msg.id.parse::<u64>().ok().map(|id| (id, msg)))
                    .collect::<Vec<_>>();
                messages.sort_unstable_by_key(|(id, _)| *id);
                if let Some((id, _)) = messages.last() {
                    *after = Some((*id).max(after.unwrap_or_default()));
                } else if !initialized {
                    *after = Some(0);
                }
                if !initialized {
                    return Ok(Vec::new());
                }
                let mut prompts = Vec::new();
                for (_, msg) in messages {
                    prompts.extend(msg.authorized_prompt(self.sender));
                }
                Ok(prompts)
            }
        }
    }

    pub async fn reply(&self, text: &str) -> Result<(), ApiError> {
        for chunk in chunks(text) {
            let request = match &self.bot {
                Bot::Telegram { endpoint, .. } => self.client.post(format!("{endpoint}/sendMessage")).json(&json!({
                    "chat_id":self.channel, "text":chunk, "link_preview_options":{"is_disabled":true}
                })),
                Bot::Discord { endpoint, token, .. } => self.client.post(endpoint)
                    .header("Authorization", format!("Bot {token}")).json(&json!({
                        "content":chunk, "allowed_mentions":{"parse":[]}, "flags":4
                    })),
            };
            match fetch::<serde_json::Value>(request.try_clone().ok_or(ApiError::InvalidResponse)?)
                .await
            {
                Err(ApiError::RateLimit(delay)) => {
                    tokio::time::sleep(delay).await;
                    fetch::<serde_json::Value>(request).await?;
                }
                result => {
                    result?;
                }
            }
        }
        Ok(())
    }

    pub async fn wait_next_poll(&self) {
        if matches!(&self.bot, Bot::Discord { .. }) {
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }
}

async fn fetch<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, ApiError> {
    let response = request.send().await.map_err(|_| ApiError::Network)?;
    let status = response.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        let header_retry = response
            .headers()
            .get("retry-after")
            .and_then(|header| header.to_str().ok())
            .and_then(|value| value.parse::<f64>().ok());
        let retry = match header_retry {
            Some(delay) => delay,
            None => response
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|body| {
                    body["retry_after"]
                        .as_f64()
                        .or_else(|| body["parameters"]["retry_after"].as_f64())
                })
                .unwrap_or(10.0),
        };
        let retry = if retry.is_finite() { retry } else { 10.0 };
        return Err(ApiError::RateLimit(Duration::from_secs_f64(
            retry.clamp(1.0, 3600.0),
        )));
    }
    if !status.is_success() {
        return Err(ApiError::Status(status));
    }
    response.json().await.map_err(|_| ApiError::InvalidResponse)
}

fn valid_telegram_token(token: &str) -> bool {
    token.split_once(':').is_some_and(|(id, secret)| {
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && !secret.is_empty()
            && secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

fn prompt(value: String) -> Option<String> {
    if value.split_whitespace().next() == Some("/answer") {
        return Some(value);
    }
    let task = value.strip_prefix("!loom ")?.trim();
    (!task.is_empty() && task.len() <= 8192).then(|| task.to_owned())
}

fn chunks(text: &str) -> impl Iterator<Item = &str> {
    // Count UTF-16 code units so emoji count toward the Discord character limit correctly.
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut units = 0;
        let end = rest
            .char_indices()
            .find_map(|(index, ch)| {
                units += ch.len_utf16();
                (units > 1900).then_some(index)
            })
            .unwrap_or(rest.len());
        let (chunk, remainder) = rest.split_at(end);
        rest = remainder;
        Some(chunk)
    })
}

#[derive(Deserialize)]
struct Telegram<T> {
    ok: bool,
    result: T,
}

#[derive(Deserialize)]
struct TelegramUpdate {
    update_id: i64,
    message: Option<TelegramMessage>,
}

#[derive(Deserialize)]
struct TelegramMessage {
    date: u64,
    chat: TelegramChat,
    from: Option<TelegramUser>,
    text: Option<String>,
}

impl TelegramMessage {
    fn authorized_prompt(self, channel: i64, sender: i64, started: u64) -> Option<String> {
        if self.date >= started
            && self.chat.id == channel
            && self
                .from
                .is_some_and(|user| !user.is_bot && user.id == sender)
        {
            self.text.and_then(prompt)
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
struct TelegramChat {
    id: i64,
}

#[derive(Deserialize)]
struct TelegramUser {
    id: i64,
    is_bot: bool,
}

#[derive(Deserialize)]
struct DiscordMessage {
    id: String,
    author: DiscordUser,
    content: String,
}

impl DiscordMessage {
    fn authorized_prompt(self, sender: i64) -> Option<String> {
        if !self.author.bot && self.author.id.parse::<i64>() == Ok(sender) {
            prompt(self.content)
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
struct DiscordUser {
    id: String,
    #[serde(default)]
    bot: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_commands_and_token_url_components() {
        assert_eq!(prompt("!loom hello".into()).as_deref(), Some("hello"));
        assert!(prompt("!loomish hello".into()).is_none());
        assert_eq!(
            prompt("/answer question 1".into()).as_deref(),
            Some("/answer question 1")
        );
        assert!(prompt("!loom    ".into()).is_none());
        assert!(valid_telegram_token("12:example-1"));
        assert!(!valid_telegram_token("12:example/other"));
    }

    #[test]
    fn filters_telegram_backlog_and_unlisted_or_bot_authors() {
        let message = |chat: i64, author: i64, date: u64, bot: bool| {
            serde_json::from_value::<TelegramMessage>(json!({
                "chat":{"id":chat},"from":{"id":author,"is_bot":bot},
                "date":date,"text":"!loom hello"
            }))
            .unwrap()
        };
        assert_eq!(
            message(-10, 20, 30, false)
                .authorized_prompt(-10, 20, 30)
                .as_deref(),
            Some("hello")
        );
        assert!(message(-11, 20, 30, false)
            .authorized_prompt(-10, 20, 30)
            .is_none());
        assert!(message(-10, 21, 30, false)
            .authorized_prompt(-10, 20, 30)
            .is_none());
        assert!(message(-10, 20, 29, false)
            .authorized_prompt(-10, 20, 30)
            .is_none());
        assert!(message(-10, 20, 30, true)
            .authorized_prompt(-10, 20, 30)
            .is_none());
    }

    #[test]
    fn filters_discord_bot_and_unlisted_authors() {
        let message = |author: &str, bot: bool| {
            serde_json::from_value::<DiscordMessage>(json!({
                "id":"1","author":{"id":author,"bot":bot},"content":"!loom hello"
            }))
            .unwrap()
        };
        assert_eq!(
            message("20", false).authorized_prompt(20).as_deref(),
            Some("hello")
        );
        assert!(message("21", false).authorized_prompt(20).is_none());
        assert!(message("20", true).authorized_prompt(20).is_none());
    }

    #[test]
    fn chunks_unicode_under_platform_limits() {
        let text = "🧵".repeat(972);
        let chunks = chunks(&text).collect::<Vec<_>>();
        assert_eq!(chunks.len(), 2);
        assert!(chunks
            .iter()
            .all(|chunk| chunk.encode_utf16().count() <= 1900));
        assert_eq!(chunks.concat(), text);
    }
}
