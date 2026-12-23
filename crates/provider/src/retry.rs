//! Retry with exponential backoff, respecting Retry-After and cancellation.
use nonius_protocol::error::{NoniusError, Result};
use std::{future::Future, time::Duration};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Total attempts, including the first one.
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    /// Upper bound for the server's Retry-After value.
    pub max_retry_after: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(30),
            max_retry_after: Duration::from_secs(60),
        }
    }
}

impl RetryPolicy {
    /// Delay before the next attempt. `attempt` starts at 1 (the attempt that just failed).
    /// No jitter by design, keeping behavior deterministic without a random dependency.
    pub fn delay_for(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        let shift = attempt.saturating_sub(1).min(16);
        let backoff = self
            .base_delay
            .saturating_mul(1u32 << shift)
            .min(self.max_delay);
        match retry_after {
            Some(ra) => ra.max(backoff).min(self.max_retry_after),
            None => backoff,
        }
    }
}

/// Determine which errors are retryable.
pub fn is_retryable(err: &NoniusError) -> bool {
    match err {
        NoniusError::Network(_) => true,
        NoniusError::Http { status, .. } => {
            matches!(*status, 408 | 409 | 425 | 429 | 500 | 502 | 503 | 504 | 529)
        }
        _ => false,
    }
}

fn retry_after_of(err: &NoniusError) -> Option<Duration> {
    match err {
        NoniusError::Http {
            retry_after_secs: Some(s),
            ..
        } => Some(Duration::from_secs(*s)),
        _ => None,
    }
}

/// Parse a `Retry-After` header expressed in seconds. HTTP date format is not supported yet.
pub fn parse_retry_after(value: &str) -> Option<Duration> {
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// Run `op` (which receives the attempt number, starting at 1) with retries.
pub async fn retry<T, F, Fut>(
    policy: &RetryPolicy,
    cancel: &CancellationToken,
    mut op: F,
) -> Result<T>
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut attempt = 1;
    loop {
        if cancel.is_cancelled() {
            return Err(NoniusError::Cancelled);
        }
        let result = tokio::select! {
            r = op(attempt) => r,
            _ = cancel.cancelled() => return Err(NoniusError::Cancelled),
        };
        match result {
            Ok(v) => return Ok(v),
            Err(e) if attempt < policy.max_attempts && is_retryable(&e) => {
                let delay = policy.delay_for(attempt, retry_after_of(&e));
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = cancel.cancelled() => return Err(NoniusError::Cancelled),
                }
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    };

    fn fast() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 4,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(4),
            max_retry_after: Duration::from_millis(10),
        }
    }

    fn http(status: u16) -> NoniusError {
        NoniusError::Http {
            status,
            message: "x".into(),
            retry_after_secs: None,
        }
    }

    #[test]
    fn delay_grows_and_is_capped() {
        let p = RetryPolicy::default();
        assert_eq!(p.delay_for(1, None), Duration::from_millis(500));
        assert_eq!(p.delay_for(2, None), Duration::from_secs(1));
        assert_eq!(p.delay_for(3, None), Duration::from_secs(2));
        assert_eq!(p.delay_for(30, None), Duration::from_secs(30));
    }

    #[test]
    fn retry_after_wins_but_is_capped() {
        let p = RetryPolicy::default();
        assert_eq!(
            p.delay_for(1, Some(Duration::from_secs(7))),
            Duration::from_secs(7)
        );
        assert_eq!(
            p.delay_for(1, Some(Duration::from_secs(999))),
            Duration::from_secs(60)
        );
        assert_eq!(parse_retry_after(" 12 "), Some(Duration::from_secs(12)));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026"), None);
    }

    #[test]
    fn classify_errors() {
        assert!(is_retryable(&http(429)));
        assert!(is_retryable(&http(503)));
        assert!(is_retryable(&NoniusError::Network("putus".into())));
        assert!(!is_retryable(&http(400)));
        assert!(!is_retryable(&http(401)));
        assert!(!is_retryable(&NoniusError::Cancelled));
    }

    #[tokio::test]
    async fn succeeds_after_transient_failures() {
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        let out = retry(&fast(), &CancellationToken::new(), move |_| {
            let c = c.clone();
            async move {
                if c.fetch_add(1, Ordering::SeqCst) < 2 {
                    Err(http(503))
                } else {
                    Ok("ok")
                }
            }
        })
        .await;
        assert_eq!(out, Ok("ok"));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn non_retryable_stops_immediately() {
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        let out: Result<()> = retry(&fast(), &CancellationToken::new(), move |_| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Err(http(401))
            }
        })
        .await;
        assert_eq!(out, Err(http(401)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn gives_up_after_max_attempts() {
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        let out: Result<()> = retry(&fast(), &CancellationToken::new(), move |_| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                Err(http(500))
            }
        })
        .await;
        assert_eq!(out, Err(http(500)));
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn cancellation_aborts_during_backoff() {
        let cancel = CancellationToken::new();
        let policy = RetryPolicy {
            base_delay: Duration::from_secs(30),
            max_delay: Duration::from_secs(30),
            ..fast()
        };
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            c2.cancel();
        });
        let out: Result<()> = retry(&policy, &cancel, |_| async { Err(http(503)) }).await;
        assert_eq!(out, Err(NoniusError::Cancelled));
    }
}
