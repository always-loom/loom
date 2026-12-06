//! Credentials: API keys, OS keyrings, and provider OAuth.
pub mod api_keys;
pub mod keyring;
#[cfg(feature = "device-oauth")]
pub mod oauth;
