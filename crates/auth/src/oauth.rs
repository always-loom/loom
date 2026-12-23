//! OAuth 2.0 Device Authorization Grant for providers that accept bearer tokens.
use nonius_protocol::{NoniusError, Result};
use reqwest::{header::ACCEPT, Client, Url};
use serde::Deserialize;
use std::time::Duration;
use tokio::time::{sleep, timeout};

const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

pub struct DeviceConfig {
    pub device_url: String,
    pub token_url: String,
    pub client_id: String,
    pub scope: Option<String>,
}

#[derive(Deserialize)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    token_type: Option<String>,
    expires_in: Option<u64>,
    error: Option<String>,
}

pub async fn login(
    provider: &str,
    config: DeviceConfig,
    display_code: impl FnOnce(&Url, &str),
) -> Result<()> {
    let device_url = secure_url(&config.device_url)?;
    let token_url = secure_url(&config.token_url)?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| network())?;
    let mut form = vec![("client_id", config.client_id.as_str())];
    if let Some(scope) = config.scope.as_deref() {
        form.push(("scope", scope));
    }
    let code = client
        .post(device_url)
        .header(ACCEPT, "application/json")
        .form(&form)
        .send()
        .await
        .map_err(|_| network())?
        .error_for_status()
        .map_err(|_| network())?
        .json::<DeviceCode>()
        .await
        .map_err(|_| network())?;
    let verification = secure_url(&code.verification_uri)?;
    if code.user_code.is_empty() || code.user_code.contains(char::is_control) {
        return Err(NoniusError::Config(
            "invalid OAuth verification code".into(),
        ));
    }
    display_code(&verification, &code.user_code);
    let token = timeout(
        Duration::from_secs(code.expires_in.min(1800)),
        poll(&client, token_url, &code, &config.client_id),
    )
    .await
    .map_err(|_| NoniusError::Config("the OAuth code has expired".into()))??;
    let provider = provider.to_owned();
    tokio::task::spawn_blocking(move || crate::keyring::store(&provider, token.0, token.1))
        .await
        .map_err(|_| NoniusError::Internal("keyring task stopped".into()))?
}

async fn poll(
    client: &Client,
    token_url: Url,
    code: &DeviceCode,
    client_id: &str,
) -> Result<(String, Option<u64>)> {
    let mut interval = code.interval.unwrap_or(5).clamp(1, 1800);
    loop {
        sleep(Duration::from_secs(interval)).await;
        let response = client
            .post(token_url.clone())
            .header(ACCEPT, "application/json")
            .form(&[
                ("grant_type", GRANT),
                ("device_code", &code.device_code),
                ("client_id", client_id),
            ])
            .send()
            .await;
        let response = match response {
            Err(error) if error.is_timeout() => {
                interval = interval.saturating_mul(2).min(1800);
                continue;
            }
            other => other.map_err(|_| network())?,
        };
        let status = response.status();
        let token = response
            .json::<TokenResponse>()
            .await
            .map_err(|_| network())?;
        match token.error.as_deref() {
            Some("authorization_pending") => continue,
            Some("slow_down") => interval = interval.saturating_add(5).min(1800),
            Some("access_denied") => {
                return Err(NoniusError::Config("OAuth authorization was denied".into()))
            }
            Some("expired_token") => {
                return Err(NoniusError::Config("the OAuth code has expired".into()))
            }
            None if status.is_success()
                && token
                    .token_type
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("bearer")) =>
            {
                return token
                    .access_token
                    .map(|value| (value, token.expires_in))
                    .ok_or_else(network);
            }
            _ => return Err(network()),
        }
    }
}

fn secure_url(value: &str) -> Result<Url> {
    Url::parse(value)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        })
        .ok_or_else(|| {
            NoniusError::Config(
                "OAuth requires an HTTPS URL without credentials or a fragment".into(),
            )
        })
}

fn network() -> NoniusError {
    NoniusError::Network("OAuth request failed or returned an invalid response".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_endpoint_scheme_and_credentials() {
        assert!(secure_url("https://example.test/device").is_ok());
        assert!(secure_url("http://example.test/device").is_err());
        assert!(secure_url("https://user:pass@example.test/device").is_err());
    }
}
