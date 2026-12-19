//! Validate bearer tokens and rate-limit auth failures before WebSocket sessions.
use axum::http::{header::AUTHORIZATION, HeaderMap};
use std::{
    collections::{HashMap, VecDeque},
    net::IpAddr,
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const MAX_AUTH_FAILURES: usize = 10;
const AUTH_FAILURE_WINDOW: Duration = Duration::from_secs(60);
const MAX_TRACKED_IPS: usize = 1024;

#[derive(Default)]
pub struct RateLimiter {
    failures: Mutex<HashMap<IpAddr, VecDeque<Instant>>>,
}

impl RateLimiter {
    pub fn is_limited(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entries) = map.get_mut(&ip) else {
            return false;
        };
        prune(entries, now);
        let limited = entries.len() >= MAX_AUTH_FAILURES;
        if entries.is_empty() {
            map.remove(&ip);
        }
        limited
    }

    pub fn record_failure(&self, ip: IpAddr) {
        let now = Instant::now();
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_TRACKED_IPS && !map.contains_key(&ip) {
            map.retain(|_, entries| {
                prune(entries, now);
                !entries.is_empty()
            });
        }
        let entries = map.entry(ip).or_default();
        prune(entries, now);
        entries.push_back(now);
    }

    pub fn clear(&self, ip: IpAddr) {
        let mut map = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&ip);
    }
}

fn prune(entries: &mut VecDeque<Instant>, now: Instant) {
    while let Some(&front) = entries.front() {
        if now.duration_since(front) >= AUTH_FAILURE_WINDOW {
            entries.pop_front();
        } else {
            break;
        }
    }
}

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
    use std::net::Ipv4Addr;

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

    #[test]
    fn rate_limits_repeated_failures_per_ip() {
        let limiter = RateLimiter::default();
        let ip = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
        let other = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2));
        for _ in 0..MAX_AUTH_FAILURES {
            assert!(!limiter.is_limited(ip));
            limiter.record_failure(ip);
        }
        assert!(limiter.is_limited(ip));
        assert!(!limiter.is_limited(other));
        limiter.clear(ip);
        assert!(!limiter.is_limited(ip));
    }
}
