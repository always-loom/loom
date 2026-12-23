//! Optional tracing with stderr output and redaction.
use crate::redact::RedactedEvent;
use nonius_security::secrets::SecretScanner;
use std::sync::Arc;
use tracing_subscriber::{fmt::MakeWriter, EnvFilter};

struct RedactedStderr(Arc<SecretScanner>);

impl<'a> MakeWriter<'a> for RedactedStderr {
    type Writer = RedactedEvent<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactedEvent {
            scanner: &self.0,
            bytes: Vec::new(),
        }
    }
}

pub fn init(scanner: Arc<SecretScanner>) {
    if let Ok(filter) = std::env::var("NONIUS_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(EnvFilter::builder().with_regex(false).parse_lossy(filter))
            .with_ansi(false)
            .with_writer(RedactedStderr(scanner))
            .try_init();
    }
}
