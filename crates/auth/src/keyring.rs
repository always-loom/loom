//! Provider credentials in the operating system keyring.
use nonius_protocol::{NoniusError, Result};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const SERVICE: &str = "nonius.provider";

#[derive(Serialize, Deserialize)]
struct Credential {
    secret: String,
    expires_at: Option<u64>,
}

fn entry(provider: &str) -> Result<::keyring::Entry> {
    if provider.trim().is_empty() {
        return Err(NoniusError::Config("the provider name is empty".into()));
    }
    ::keyring::Entry::new(SERVICE, provider).map_err(|_| unavailable())
}

fn unavailable() -> NoniusError {
    NoniusError::Config("the OS credential store is unavailable or locked".into())
}

pub fn load(provider: &str) -> Result<Option<String>> {
    let stored = match entry(provider)?.get_password() {
        Ok(value) => value,
        Err(::keyring::Error::NoEntry) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let credential: Credential = serde_json::from_str(&stored)
        .map_err(|_| NoniusError::Config("invalid credential format in the keyring".into()))?;
    Ok(usable(credential, epoch_seconds()))
}

fn usable(credential: Credential, now: u64) -> Option<String> {
    credential
        .expires_at
        .is_none_or(|expiry| expiry > now)
        .then_some(credential.secret)
}

pub fn store(provider: &str, secret: String, expires_in: Option<u64>) -> Result<()> {
    if secret.trim().is_empty() || secret.contains(char::is_control) {
        return Err(NoniusError::Config(
            "the credential value is empty or invalid".into(),
        ));
    }
    let stored = serde_json::to_string(&Credential {
        secret,
        expires_at: expires_in.map(|ttl| epoch_seconds().saturating_add(ttl)),
    })
    .map_err(|_| NoniusError::Internal("failed to encode credentials".into()))?;
    entry(provider)?
        .set_password(&stored)
        .map_err(|_| unavailable())
}

pub fn remove(provider: &str) -> Result<()> {
    match entry(provider)?.delete_credential() {
        Ok(()) | Err(::keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(unavailable()),
    }
}

fn epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_expired_token() {
        assert!(usable(
            Credential {
                secret: "example".into(),
                expires_at: Some(100)
            },
            100
        )
        .is_none());
    }
}
