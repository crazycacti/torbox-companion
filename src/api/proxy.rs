use axum::{
    body::Body,
    extract::{ConnectInfo, Path, Query, Request},
    http::{HeaderMap, HeaderName, Method, StatusCode},
    middleware::{self, Next},
    response::Response,
    Extension, Router,
};
use crate::api::endpoints::{MAIN_API_BASE, RELAY_API_BASE, SEARCH_API_BASE};
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const RATE_LIMIT_WINDOW_SECS: u64 = 60;
const RATE_LIMIT_MAX_TRACKED_CLIENTS: usize = 10_000;
const RATE_LIMIT_OVERFLOW_KEY: &str = "overflow";
const DEFAULT_RATE_LIMIT_PER_MINUTE: usize = 300;
const DEFAULT_MAX_BODY_MB: usize = 100;
const MAX_UPSTREAM_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_UPSTREAM_REDIRECTS: usize = 3;
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(60);
const UPSTREAM_UPLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const USER_AGENT: &str = "TorboxCompanion/1.0";

const FORWARDED_REQUEST_HEADERS: [&str; 5] = [
    "authorization",
    "content-type",
    "accept",
    "if-none-match",
    "if-modified-since",
];

const FORWARDED_RESPONSE_HEADERS: [&str; 9] = [
    "content-type",
    "content-disposition",
    "cache-control",
    "etag",
    "last-modified",
    "location",
    "retry-after",
    "ratelimit",
    "ratelimit-policy",
];

const FORWARDED_RESPONSE_HEADER_PREFIXES: [&str; 2] = ["x-ratelimit-", "ratelimit-"];

pub(crate) static UPSTREAM_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(UPSTREAM_CONNECT_TIMEOUT)
        .timeout(UPSTREAM_TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let previous_host = attempt.previous().last().and_then(|prev| prev.host_str());
            if follows_same_host_redirect(previous_host, attempt.url().host_str(), attempt.previous().len()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .expect("Failed to build upstream HTTP client")
});

fn follows_same_host_redirect(previous_host: Option<&str>, next_host: Option<&str>, hops_so_far: usize) -> bool {
    previous_host.is_some() && previous_host == next_host && hops_so_far <= MAX_UPSTREAM_REDIRECTS
}

fn max_proxy_body_bytes() -> usize {
    std::env::var("TORBOX_PROXY_MAX_BODY_MB")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_BODY_MB)
        .saturating_mul(1024 * 1024)
        .max(1024 * 1024)
}

fn rate_limit_max_requests() -> usize {
    static LIMIT: Lazy<usize> = Lazy::new(|| {
        std::env::var("TORBOX_PROXY_RATE_LIMIT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_RATE_LIMIT_PER_MINUTE)
    });
    *LIMIT
}

#[derive(Clone, Debug)]
pub struct ClientIdentity {
    rate_limit_key: String,
    pub user_ip: Option<String>,
}

struct RateLimitEntry {
    window_start: Instant,
    count: usize,
}

static RATE_LIMITER: Lazy<Mutex<HashMap<String, RateLimitEntry>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn is_trusted_proxy_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unique_local()
                || v6.to_ipv4_mapped().is_some_and(|v4| {
                    v4.is_loopback() || v4.is_private() || v4.is_link_local()
                })
        }
    }
}

fn trust_forwarded_headers(peer: Option<SocketAddr>) -> bool {
    static TRUST_PROXY_ENV: Lazy<bool> = Lazy::new(|| {
        std::env::var("TORBOX_TRUST_PROXY")
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
            .unwrap_or(false)
    });
    *TRUST_PROXY_ENV || peer.map(|addr| is_trusted_proxy_peer(addr.ip())).unwrap_or(false)
}

fn parse_ip_header(value: &str) -> Option<IpAddr> {
    value.trim().parse::<IpAddr>().ok()
}

fn rate_limit_key_for_ip(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let segments = v6.segments();
                format!(
                    "{:x}:{:x}:{:x}:{:x}::/64",
                    segments[0], segments[1], segments[2], segments[3]
                )
            }
        },
    }
}

fn identity_for_ip(ip: IpAddr) -> ClientIdentity {
    ClientIdentity { rate_limit_key: rate_limit_key_for_ip(ip), user_ip: Some(ip.to_string()) }
}

fn extract_forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    let from_forwarded_for = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .and_then(parse_ip_header);
    from_forwarded_for.or_else(|| {
        ["x-real-ip", "x-client-ip"].iter().find_map(|name| {
            headers
                .get(*name)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_ip_header)
        })
    })
}

fn auth_rate_limit_key(headers: &HeaderMap) -> Option<String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let raw = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    trimmed.hash(&mut hasher);
    Some(format!("auth:{:x}", hasher.finish()))
}

pub fn resolve_client_identity(headers: &HeaderMap, peer: Option<SocketAddr>) -> ClientIdentity {
    let forwarded = extract_forwarded_ip(headers);
    let fallback_key = || auth_rate_limit_key(headers).unwrap_or_else(|| "unidentified".to_string());

    if trust_forwarded_headers(peer) {
        return match forwarded {
            Some(ip) => identity_for_ip(ip),
            None => ClientIdentity { rate_limit_key: fallback_key(), user_ip: None },
        };
    }

    match peer {
        Some(addr) if forwarded.is_some() => ClientIdentity {
            rate_limit_key: rate_limit_key_for_ip(addr.ip()),
            user_ip: None,
        },
        Some(addr) => identity_for_ip(addr.ip()),
        None => ClientIdentity { rate_limit_key: fallback_key(), user_ip: None },
    }
}

fn check_rate_limit_for_key(key: &str) -> Result<(), StatusCode> {
    let mut map = RATE_LIMITER
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let now = Instant::now();
    map.retain(|_, entry| now.duration_since(entry.window_start).as_secs() < RATE_LIMIT_WINDOW_SECS);
    let key = if map.contains_key(key) || map.len() < RATE_LIMIT_MAX_TRACKED_CLIENTS {
        key
    } else {
        RATE_LIMIT_OVERFLOW_KEY
    };
    let entry = map.entry(key.to_string()).or_insert(RateLimitEntry {
        window_start: now,
        count: 0,
    });
    if entry.count >= rate_limit_max_requests() {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    entry.count += 1;
    Ok(())
}

fn rate_limit_group(path: &str) -> &'static str {
    if path.starts_with("/api/automation/") {
        "automation"
    } else if path.ends_with("/download")
        && ["/api/torrents/", "/api/webdl/", "/api/usenet/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
    {
        "downloads"
    } else {
        "proxy"
    }
}

pub async fn rate_limit_middleware(mut request: Request, next: Next) -> Result<Response, StatusCode> {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| *addr);
    let identity = resolve_client_identity(request.headers(), peer);
    let bucket = format!("{}|{}", rate_limit_group(request.uri().path()), identity.rate_limit_key);
    check_rate_limit_for_key(&bucket)?;
    request.extensions_mut().insert(identity);
    Ok(next.run(request).await)
}

fn normalize_proxy_path(path: String) -> String {
    if path.starts_with('/') {
        path
    } else {
        format!("/{}", path)
    }
}

fn is_safe_proxy_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    !(path.contains("..")
        || path.chars().any(|c| c.is_control())
        || path.contains('\\')
        || path.contains('?')
        || path.contains('#')
        || path.contains('@')
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c"))
}

fn is_allowed_main_api_path(path: &str) -> bool {
    if !is_safe_proxy_path(path) {
        return false;
    }
    path.is_empty() || path == "/" || path.starts_with("/v1/api/")
}

#[derive(Clone, Copy)]
enum Upstream {
    Main,
    Search,
    Relay,
}

impl Upstream {
    fn base(self) -> &'static str {
        match self {
            Upstream::Main => MAIN_API_BASE,
            Upstream::Search => SEARCH_API_BASE,
            Upstream::Relay => RELAY_API_BASE,
        }
    }

    fn forwards_auth(self) -> bool {
        !matches!(self, Upstream::Relay)
    }

    fn adds_user_ip(self) -> bool {
        matches!(self, Upstream::Main)
    }

    fn allows_path(self, path: &str) -> bool {
        match self {
            Upstream::Main => is_allowed_main_api_path(path),
            Upstream::Search | Upstream::Relay => is_safe_proxy_path(path),
        }
    }
}

fn is_forwarded_response_header(name: &str) -> bool {
    FORWARDED_RESPONSE_HEADERS.contains(&name)
        || FORWARDED_RESPONSE_HEADER_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
}

async fn read_capped_response(mut response: reqwest::Response) -> Result<Vec<u8>, StatusCode> {
    if response
        .content_length()
        .is_some_and(|len| len as usize > MAX_UPSTREAM_RESPONSE_BYTES)
    {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| StatusCode::BAD_GATEWAY)? {
        if body.len() + chunk.len() > MAX_UPSTREAM_RESPONSE_BYTES {
            return Err(StatusCode::BAD_GATEWAY);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn forward(
    upstream: Upstream,
    method: Method,
    path: String,
    mut query: Vec<(String, String)>,
    headers: HeaderMap,
    body: Option<Body>,
    identity: Option<ClientIdentity>,
) -> Result<Response, StatusCode> {
    let target_path = normalize_proxy_path(path);
    if !upstream.allows_path(&target_path) {
        return Err(StatusCode::FORBIDDEN);
    }
    let target_url = format!("{}{}", upstream.base(), target_path);

    if upstream.adds_user_ip() && !query.iter().any(|(k, _)| k == "user_ip") {
        if let Some(user_ip) = identity.and_then(|i| i.user_ip) {
            query.push(("user_ip".to_string(), user_ip));
        }
    }

    let mut request = UPSTREAM_CLIENT.request(method, &target_url);
    if !query.is_empty() {
        request = request.query(&query);
    }
    for name in FORWARDED_REQUEST_HEADERS {
        if name == "authorization" && !upstream.forwards_auth() {
            continue;
        }
        if let Some(value) = headers.get(name) {
            request = request.header(name, value);
        }
    }
    if let Some(body) = body {
        let bytes = axum::body::to_bytes(body, max_proxy_body_bytes())
            .await
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        if !bytes.is_empty() {
            request = request.timeout(UPSTREAM_UPLOAD_TIMEOUT).body(bytes);
        }
    }

    let response = request.send().await.map_err(|e| {
        if e.is_timeout() {
            StatusCode::GATEWAY_TIMEOUT
        } else {
            StatusCode::BAD_GATEWAY
        }
    })?;

    let mut builder = Response::builder().status(response.status());
    for (name, value) in response.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if is_forwarded_response_header(&lower) {
            if let Ok(header_name) = HeaderName::from_bytes(lower.as_bytes()) {
                builder = builder.header(header_name, value.clone());
            }
        }
    }
    let body = read_capped_response(response).await?;
    builder
        .body(Body::from(body))
        .map_err(|_| StatusCode::BAD_GATEWAY)
}

async fn proxy_main(
    method: Method,
    path: Option<Path<String>>,
    Query(query): Query<Vec<(String, String)>>,
    Extension(identity): Extension<ClientIdentity>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, StatusCode> {
    let path = path.map(|Path(p)| p).unwrap_or_default();
    let body = (method != Method::GET && method != Method::DELETE).then_some(body);
    forward(Upstream::Main, method, path, query, headers, body, Some(identity)).await
}

async fn proxy_search(
    method: Method,
    Path(path): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, StatusCode> {
    let body = (method == Method::POST).then_some(body);
    forward(Upstream::Search, method, path, query, headers, body, None).await
}

async fn proxy_relay(
    method: Method,
    Path(path): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, StatusCode> {
    let body = (method == Method::POST).then_some(body);
    forward(Upstream::Relay, method, path, query, headers, body, None).await
}

pub fn create_api_proxy_routes() -> Router<()> {
    use axum::routing::{get, MethodRouter};

    fn main_routes() -> MethodRouter<()> {
        get(proxy_main).post(proxy_main).put(proxy_main).delete(proxy_main)
    }

    Router::new()
        .route("/api", main_routes())
        .route("/api/", main_routes())
        .route("/api/search/{*path}", get(proxy_search).post(proxy_search))
        .route("/api/relay/{*path}", get(proxy_relay).post(proxy_relay))
        .route("/api/{*path}", main_routes())
        .layer(middleware::from_fn(rate_limit_middleware))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_api_paths_stay_under_v1_api() {
        assert!(is_allowed_main_api_path("/v1/api/torrents/mylist"));
        assert!(is_allowed_main_api_path("/"));
        assert!(!is_allowed_main_api_path("/v1/apix/torrents"));
        assert!(!is_allowed_main_api_path("/v1/api/../admin"));
        assert!(!is_allowed_main_api_path("/v1/api/%2e%2e/admin"));
        assert!(!is_allowed_main_api_path("/v1/api/x%2F..%2Fy"));
        assert!(!is_allowed_main_api_path("/v1/api/x\\..\\y"));
        assert!(!is_allowed_main_api_path("/v1/api/x?token=1"));
        assert!(!is_allowed_main_api_path("/other"));
    }

    #[test]
    fn search_paths_reject_traversal_and_query_injection() {
        assert!(Upstream::Search.allows_path("/torrents/search/the matrix"));
        assert!(!Upstream::Search.allows_path("/torrents/../x"));
        assert!(!Upstream::Search.allows_path("/torrents/search/a#b"));
        assert!(!Upstream::Relay.allows_path("/@evil.example/x"));
    }

    #[test]
    fn response_headers_drop_cookies_and_cors() {
        assert!(is_forwarded_response_header("content-type"));
        assert!(is_forwarded_response_header("retry-after"));
        assert!(is_forwarded_response_header("x-ratelimit-remaining"));
        assert!(!is_forwarded_response_header("set-cookie"));
        assert!(!is_forwarded_response_header("access-control-allow-origin"));
        assert!(!is_forwarded_response_header("server"));
    }

    #[test]
    fn redirects_to_another_host_go_back_to_the_browser() {
        assert!(follows_same_host_redirect(Some("api.torbox.app"), Some("api.torbox.app"), 1));
        assert!(!follows_same_host_redirect(Some("api.torbox.app"), Some("cdn.example"), 1));
        assert!(!follows_same_host_redirect(None, Some("api.torbox.app"), 1));
        assert!(!follows_same_host_redirect(Some("api.torbox.app"), Some("api.torbox.app"), MAX_UPSTREAM_REDIRECTS + 1));
    }

    #[test]
    fn spoofed_forwarded_for_from_untrusted_peer_changes_neither_bucket_nor_user_ip() {
        let peer: SocketAddr = "8.8.8.8:5000".parse().unwrap();
        let mut spoofed = HeaderMap::new();
        spoofed.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
        spoofed.insert("authorization", "Bearer k".parse().unwrap());
        let mut other_spoof = HeaderMap::new();
        other_spoof.insert("x-forwarded-for", "5.6.7.8".parse().unwrap());
        other_spoof.insert("authorization", "Bearer k".parse().unwrap());
        let a = resolve_client_identity(&spoofed, Some(peer));
        let b = resolve_client_identity(&other_spoof, Some(peer));
        assert_eq!(a.user_ip, None);
        assert_eq!(a.rate_limit_key, b.rate_limit_key);
    }

    #[test]
    fn rotating_authorization_from_untrusted_peer_shares_one_bucket() {
        let peer: SocketAddr = "8.8.8.8:5000".parse().unwrap();
        let mut first = HeaderMap::new();
        first.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
        first.insert("authorization", "Bearer one".parse().unwrap());
        let mut second = HeaderMap::new();
        second.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
        second.insert("authorization", "Bearer two".parse().unwrap());
        assert_eq!(
            resolve_client_identity(&first, Some(peer)).rate_limit_key,
            resolve_client_identity(&second, Some(peer)).rate_limit_key
        );
    }

    #[test]
    fn ipv6_clients_in_one_prefix_share_a_bucket() {
        let a: SocketAddr = "[2001:db8:1:2::1]:5000".parse().unwrap();
        let b: SocketAddr = "[2001:db8:1:2:ffff::9]:5000".parse().unwrap();
        let other: SocketAddr = "[2001:db8:1:3::1]:5000".parse().unwrap();
        let headers = HeaderMap::new();
        let key_a = resolve_client_identity(&headers, Some(a)).rate_limit_key;
        assert_eq!(key_a, resolve_client_identity(&headers, Some(b)).rate_limit_key);
        assert_ne!(key_a, resolve_client_identity(&headers, Some(other)).rate_limit_key);
        assert_eq!(
            resolve_client_identity(&headers, Some(a)).user_ip.as_deref(),
            Some("2001:db8:1:2::1")
        );
    }

    #[test]
    fn control_characters_cannot_hide_traversal() {
        assert!(!is_allowed_main_api_path("/v1/api/.\t./x"));
        assert!(!is_allowed_main_api_path("/v1/api/.\n./x"));
    }

    #[test]
    fn spoofed_forwarded_header_from_public_peer_is_ignored() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
        let peer: SocketAddr = "8.8.8.8:5000".parse().unwrap();
        let identity = resolve_client_identity(&headers, Some(peer));
        assert_eq!(identity.user_ip, None);
        assert_ne!(identity.rate_limit_key, "1.2.3.4");
    }

    #[test]
    fn forwarded_header_must_be_an_ip() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "not-an-ip, 10.0.0.1".parse().unwrap());
        let peer: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let identity = resolve_client_identity(&headers, Some(peer));
        assert_eq!(identity.user_ip, None);
    }

    #[test]
    fn rate_limit_groups_are_separate() {
        assert_eq!(rate_limit_group("/api/automation/rules"), "automation");
        assert_eq!(rate_limit_group("/api/torrents/download"), "downloads");
        assert_eq!(rate_limit_group("/api/v1/api/torrents/mylist"), "proxy");
        assert_eq!(rate_limit_group("/api/v1/api/torrents/download"), "proxy");
    }

    #[test]
    fn rate_limiter_caps_tracked_clients() {
        let unique = format!("test-cap-{:?}", Instant::now());
        for i in 0..(RATE_LIMIT_MAX_TRACKED_CLIENTS + 5) {
            let _ = check_rate_limit_for_key(&format!("{unique}-{i}"));
        }
        let map = RATE_LIMITER.lock().unwrap();
        assert!(map.len() <= RATE_LIMIT_MAX_TRACKED_CLIENTS + 1);
    }
}
