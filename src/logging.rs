#[cfg(feature = "ssr")]
use axum::{
    extract::Request,
    http::{HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::Response,
};
#[cfg(feature = "ssr")]
use leptos::logging::log;
#[cfg(feature = "ssr")]
use std::time::Instant;
#[cfg(feature = "ssr")]
use chrono::Local;

#[cfg(feature = "ssr")]
/// Logging middleware that logs request information according to privacy policy
/// Logs: method, path, status code, response time, timestamp
/// Does NOT log: API keys, request bodies, user data, personal information
pub async fn logging_middleware(request: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = request.method().clone();
    let uri = request.uri().clone();
    let path = uri.path();
    let query = uri.query();

    let headers = request.headers();
    let sanitized_headers = sanitize_headers(headers);

    let response = next.run(request).await;
    let status = response.status();
    let duration = start.elapsed();

    let log_enabled = std::env::var("ENABLE_LOGGING")
        .unwrap_or_else(|_| "true".to_string())
        .parse::<bool>()
        .unwrap_or(true);

    let log_level = std::env::var("LOG_LEVEL")
        .unwrap_or_else(|_| "errors".to_string())
        .to_lowercase();

    let should_log = if !log_enabled {
        false
    } else if status >= StatusCode::BAD_REQUEST {
        true
    } else if log_level == "full" {
        true
    } else {
        false
    };

    if should_log {
        let timestamp = Local::now().format("%H:%M:%S");
        
        let duration_str = if duration.as_millis() > 1000 {
            format!("{:.2}s", duration.as_secs_f64())
        } else {
            format!("{}ms", duration.as_millis())
        };

        let status_icon = match status.as_u16() {
            200..=299 => "[OK]",
            300..=399 => "[REDIRECT]",
            400..=499 => "[CLIENT_ERR]",
            500..=599 => "[SERVER_ERR]",
            _ => "[?]",
        };

        let mut log_parts = vec![
            format!("[{}]", timestamp),
            format!("{}", method),
            path.to_string(),
        ];

        if let Some(query) = query {
            log_parts.push(format!("?{}", redact_query(query)));
        }

        log_parts.push(format!("{} {}", status_icon, status.as_u16()));

        log_parts.push(format!("({})", duration_str));

        if status >= StatusCode::BAD_REQUEST {
            log!("{} [ERROR]", log_parts.join(" "));
            if !sanitized_headers.is_empty() && sanitized_headers != "none" {
                let header_preview = if let Some((idx, _)) = sanitized_headers.char_indices().nth(100) {
                    format!("{}...", &sanitized_headers[..idx])
                } else {
                    sanitized_headers
                };
                log!("  -> Headers: {}", header_preview);
            }
        } else {
            log!("{}", log_parts.join(" "));
        }
    }

    response
}

#[cfg(feature = "ssr")]
const MAX_LOGGED_QUERY_CHARS: usize = 120;

#[cfg(feature = "ssr")]
fn is_sensitive_query_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ["token", "key", "secret", "password", "auth", "url", "magnet", "metadata"]
        .iter()
        .any(|needle| lower.contains(needle))
}

#[cfg(feature = "ssr")]
fn redact_query(query: &str) -> String {
    let redacted: Vec<String> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let key = pair.split('=').next().unwrap_or_default();
            if is_sensitive_query_key(key) {
                format!("{key}=[REDACTED]")
            } else {
                pair.to_string()
            }
        })
        .collect();
    let joined = redacted.join("&");
    match joined.char_indices().nth(MAX_LOGGED_QUERY_CHARS) {
        Some((idx, _)) => format!("{}...", &joined[..idx]),
        None => joined,
    }
}

#[cfg(feature = "ssr")]
/// Sanitize headers to remove sensitive information
/// Removes: authorization, api-key, cookie, and any header containing "key" or "token"
fn sanitize_headers(headers: &HeaderMap<HeaderValue>) -> String {
    let mut sanitized = Vec::new();

    for (name, _value) in headers.iter() {
        let name_lower = name.as_str().to_lowercase();
        
        if name_lower.contains("authorization")
            || name_lower.contains("api-key")
            || name_lower.contains("apikey")
            || name_lower.contains("cookie")
            || name_lower.contains("token")
            || name_lower.contains("x-api-key")
            || name_lower.contains("key")
        {
            sanitized.push(format!("{}: [REDACTED]", name));
        } else {
            sanitized.push(format!("{}: [present]", name));
        }
    }

    if sanitized.is_empty() {
        "none".to_string()
    } else {
        sanitized.join(", ")
    }
}


#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::redact_query;

    #[test]
    fn redacts_tokens_and_keeps_ids() {
        let out = redact_query("token=abcd-1234&presigned_token=xyz&user_token=k&torrent_id=5");
        assert!(!out.contains("abcd"));
        assert!(!out.contains("xyz"));
        assert!(out.contains("torrent_id=5"));
        assert!(out.contains("token=[REDACTED]"));
    }

    #[test]
    fn redacts_stream_urls_and_cuts_on_char_boundary() {
        let out = redact_query("url=https%3A%2F%2Fcdn&metadata=%7B%7D");
        assert!(!out.contains("cdn"));
        let long = format!("q={}", "\u{e9}".repeat(200));
        let _ = redact_query(&long);
    }
}
