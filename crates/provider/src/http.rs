//! Map HTTP responses and transport errors to protocol errors.

use futures_util::StreamExt;
use nonius_protocol::{NoniusError, Result};
use reqwest::{header::RETRY_AFTER, Response, StatusCode};
use tokio_util::sync::CancellationToken;

const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;

pub(super) async fn require_success(
    response: Response,
    cancel: &CancellationToken,
) -> Result<Response> {
    if response.status().is_success() {
        return Ok(response);
    }

    let status = response.status();
    let retry_after = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    let mut body = Vec::new();
    let mut response_stream = response.bytes_stream();
    while body.len() < MAX_ERROR_BODY_BYTES {
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err(NoniusError::Cancelled),
            next = response_stream.next() => next,
        };
        match next {
            Some(Ok(chunk)) => {
                let remaining = MAX_ERROR_BODY_BYTES - body.len();
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            Some(Err(error)) => {
                if body.is_empty() {
                    body.extend_from_slice(
                        format!("failed to read error response body: {error}").as_bytes(),
                    );
                }
                break;
            }
            None => break,
        }
    }

    Err(map_http_status(status, retry_after.as_deref(), &body))
}

fn map_http_status(status: StatusCode, retry_after: Option<&str>, body: &[u8]) -> NoniusError {
    let message = if body.is_empty() {
        status
            .canonical_reason()
            .unwrap_or("provider request failed")
            .to_owned()
    } else {
        String::from_utf8_lossy(body).trim().to_owned()
    };
    NoniusError::Http {
        status: status.as_u16(),
        message,
        retry_after_secs: retry_after
            .and_then(crate::retry::parse_retry_after)
            .map(|duration| duration.as_secs()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_provider_status_and_retry_after_to_protocol_http_error() {
        assert_eq!(
            map_http_status(
                StatusCode::TOO_MANY_REQUESTS,
                Some("3"),
                br#"{"error":"rate limited"}"#
            ),
            NoniusError::Http {
                status: 429,
                message: r#"{"error":"rate limited"}"#.into(),
                retry_after_secs: Some(3),
            }
        );
        assert_eq!(
            map_http_status(StatusCode::UNAUTHORIZED, None, b""),
            NoniusError::Http {
                status: 401,
                message: "Unauthorized".into(),
                retry_after_secs: None,
            }
        );
    }
}
