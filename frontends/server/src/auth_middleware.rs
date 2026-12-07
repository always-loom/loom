//! Validate bearer tokens before opening WebSocket sessions.
use axum::http::{header::AUTHORIZATION, HeaderMap};
use subtle::ConstantTimeEq;

pub fn accepts(headers: &HeaderMap, token: &str) -> bool {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let Some(value) = values.next().and_then(|value| value.to_str().ok()) else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let Some((scheme, candidate)) = value.split_once(' ') else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer")
        && bool::from(candidate.as_bytes().ct_eq(token.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn requires_matching_bearer_token() {
        let mut headers = HeaderMap::new();
        assert!(!accepts(&headers, "sample-token"));
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer sample-token"),
        );
        assert!(accepts(&headers, "sample-token"));
        assert!(!accepts(&headers, "other-token"));
        headers.append(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer sample-token"),
        );
        assert!(!accepts(&headers, "sample-token"));
    }
}
