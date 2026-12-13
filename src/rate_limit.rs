use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::header::{HeaderName, HeaderValue, RETRY_AFTER};
use axum::http::{Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

const REQUEST_LIMIT: u16 = 300;
const WINDOW: Duration = Duration::from_secs(60);
const MAX_TRACKED_CLIENTS: usize = 4096;

#[derive(Clone)]
pub struct RateLimitState {
    limiter: Arc<Mutex<RateLimiter>>,
    trust_proxy: bool,
}

struct RateLimiter {
    clients: HashMap<IpAddr, RequestWindow>,
    last_cleanup: Instant,
}

struct RequestWindow {
    started_at: Instant,
    count: u16,
}

impl RateLimitState {
    pub fn new(trust_proxy: bool) -> Self {
        Self {
            limiter: Arc::new(Mutex::new(RateLimiter {
                clients: HashMap::new(),
                last_cleanup: Instant::now(),
            })),
            trust_proxy,
        }
    }

    fn allows(&self, address: IpAddr, now: Instant) -> bool {
        let mut limiter = self
            .limiter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if now.duration_since(limiter.last_cleanup) >= WINDOW {
            limiter
                .clients
                .retain(|_, window| now.duration_since(window.started_at) < WINDOW);
            limiter.last_cleanup = now;
        }

        if !limiter.clients.contains_key(&address) {
            if limiter.clients.len() >= MAX_TRACKED_CLIENTS {
                return false;
            }
            limiter.clients.insert(
                address,
                RequestWindow {
                    started_at: now,
                    count: 0,
                },
            );
        }

        let window = limiter
            .clients
            .get_mut(&address)
            .expect("client was inserted");
        if now.duration_since(window.started_at) >= WINDOW {
            window.started_at = now;
            window.count = 0;
        }
        if window.count >= REQUEST_LIMIT {
            return false;
        }

        window.count += 1;
        true
    }

    fn client_ip(&self, request: &Request<Body>) -> IpAddr {
        if self.trust_proxy {
            let forwarded_for = HeaderName::from_static("x-forwarded-for");
            if let Some(address) = request
                .headers()
                .get(forwarded_for)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(',').next_back())
                .and_then(|value| value.trim().parse().ok())
            {
                return address;
            }
        }

        request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|connect_info| connect_info.0.ip())
            .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
    }
}

pub async fn enforce(
    State(state): State<RateLimitState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let address = state.client_ip(&request);
    if !state.allows(address, Instant::now()) {
        let mut response = (StatusCode::TOO_MANY_REQUESTS, "Too many requests").into_response();
        response
            .headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static("60"));
        return response;
    }

    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_a_client_until_its_window_expires() {
        let state = RateLimitState::new(false);
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let now = Instant::now();

        for _ in 0..REQUEST_LIMIT {
            assert!(state.allows(address, now));
        }
        assert!(!state.allows(address, now));
        assert!(state.allows(address, now + WINDOW));
    }

    #[test]
    fn tracks_clients_independently() {
        let state = RateLimitState::new(false);
        let now = Instant::now();

        for _ in 0..REQUEST_LIMIT {
            assert!(state.allows(IpAddr::V4(Ipv4Addr::LOCALHOST), now));
        }
        assert!(state.allows(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), now));
    }

    #[test]
    fn trusts_the_proxy_added_address_not_an_untrusted_forwarded_prefix() {
        let state = RateLimitState::new(true);
        let request = Request::builder()
            .header("x-forwarded-for", "198.51.100.10, 203.0.113.20")
            .body(Body::empty())
            .unwrap();

        assert_eq!(
            state.client_ip(&request),
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 20))
        );
    }

    #[test]
    fn ignores_forwarded_addresses_when_no_proxy_is_trusted() {
        let state = RateLimitState::new(false);
        let mut request = Request::builder()
            .header("x-forwarded-for", "198.51.100.10")
            .body(Body::empty())
            .unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((Ipv4Addr::LOCALHOST, 3000))));

        assert_eq!(state.client_ip(&request), IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
}
