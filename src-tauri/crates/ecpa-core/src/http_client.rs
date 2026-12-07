use std::{
    collections::HashMap,
    sync::{LazyLock, RwLock},
    time::Duration,
};

use crate::{apply_configured_proxy, format_management_request_error, truncate_for_error};

const MAX_POOLED_CLIENTS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ClientPoolKey {
    proxy_url: String,
    accept_invalid_certs: bool,
    follow_redirects: bool,
}

static SHARED_HTTP_CLIENTS: LazyLock<RwLock<HashMap<ClientPoolKey, reqwest::Client>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// Returns a cached, connection-pooled `reqwest::Client` keyed by proxy URL,
/// TLS verification mode, and redirect policy. Callers should attach per-request
/// timeouts via `RequestBuilder::timeout(...)`.
pub fn shared_http_client(
    proxy_url: &str,
    accept_invalid_certs: bool,
    follow_redirects: bool,
) -> Result<reqwest::Client, String> {
    let key = ClientPoolKey {
        proxy_url: proxy_url.trim().to_string(),
        accept_invalid_certs,
        follow_redirects,
    };
    if let Ok(cache) = SHARED_HTTP_CLIENTS.read() {
        if let Some(client) = cache.get(&key) {
            return Ok(client.clone());
        }
    }

    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .pool_idle_timeout(Duration::from_secs(90))
        .danger_accept_invalid_certs(accept_invalid_certs);
    if !follow_redirects {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    let client = apply_configured_proxy(builder, &key.proxy_url)
        .map_err(|error| format!("Failed to create HTTP client: {error}"))?
        .build()
        .map_err(|error| format!("Failed to create HTTP client: {error}"))?;

    if let Ok(mut cache) = SHARED_HTTP_CLIENTS.write() {
        if cache.len() >= MAX_POOLED_CLIENTS {
            cache.clear();
        }
        cache.insert(key, client.clone());
    }
    Ok(client)
}

/// Formats a `reqwest::Error` with full error-source chain and explicit timeout suffix.
pub fn format_reqwest_error(prefix: &str, error: &reqwest::Error) -> String {
    let detail = format_management_request_error(prefix, error);
    if error.is_timeout() && !detail.to_ascii_lowercase().contains("timed out") {
        format!("{detail} (timed out)")
    } else {
        detail
    }
}

/// Formats a non-success HTTP status error with an optional truncated body snippet.
pub fn format_http_status_error(prefix: &str, status: u16, body: &str) -> String {
    let snippet = truncate_for_error(body);
    if snippet.is_empty() {
        format!("{prefix}: HTTP {status}")
    } else {
        format!("{prefix}: HTTP {status} ({snippet})")
    }
}
