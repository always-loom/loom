//! Kredensial provider dalam penyimpanan sistem operasi.
use loom_protocol::{LoomError, Result};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const SERVICE: &str = "loom.provider";

#[derive(Serialize, Deserialize)]
struct Credential {
    secret: String,
    expires_at: Option<u64>,
}

fn entry(provider: &str) -> Result<::keyring::Entry> {
    if provider.trim().is_empty() {
        return Err(LoomError::Config("nama provider kosong".into()));
    }
    ::keyring::Entry::new(SERVICE, provider).map_err(|_| unavailable())
}

fn unavailable() -> LoomError {
    LoomError::Config("penyimpanan kredensial OS tidak tersedia atau terkunci".into())
}

pub fn load(provider: &str) -> Result<Option<String>> {
    let stored = match entry(provider)?.get_password() {
        Ok(value) => value,
        Err(::keyring::Error::NoEntry) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let credential: Credential = serde_json::from_str(&stored)
        .map_err(|_| LoomError::Config("format kredensial dalam keyring tidak valid".into()))?;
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
        return Err(LoomError::Config(
            "nilai kredensial kosong atau tidak valid".into(),
        ));
    }
    let stored = serde_json::to_string(&Credential {
        secret,
        expires_at: expires_in.map(|ttl| epoch_seconds().saturating_add(ttl)),
    })
    .map_err(|_| LoomError::Internal("gagal menyandikan kredensial".into()))?;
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
