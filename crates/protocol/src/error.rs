//! Shared errors used throughout the workspace.
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NoniusError {
    #[error("cancelled")]
    Cancelled,
    #[error("HTTP {status}: {message}")]
    Http {
        status: u16,
        message: String,
        /// Retry-After header value, in seconds, if present.
        retry_after_secs: Option<u64>,
    },
    #[error("network: {0}")]
    Network(String),
    #[error("provider: {0}")]
    Provider(String),
    #[error("tool {name}: {message}")]
    Tool { name: String, message: String },
    #[error("configuration: {0}")]
    Config(String),
    #[error("internal: {0}")]
    Internal(String),
}

pub type Result<T> = std::result::Result<T, NoniusError>;
