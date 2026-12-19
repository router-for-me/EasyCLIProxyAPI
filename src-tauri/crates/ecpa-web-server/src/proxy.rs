use axum::{
    body::Body,
    http::{header, HeaderName, HeaderValue, Request, Response, StatusCode},
    response::IntoResponse,
};
use ecpa_core::AppHandle as CoreAppHandle;
use ecpa_reverse_proxy::{connection_header_tokens, has_connection_token, is_hop_by_hop_name};
use futures_util::StreamExt as _;
use hyper::body::Body as _;
use std::{
    sync::{atomic::{AtomicBool, Ordering}, Arc, LazyLock},
    time::Duration,
};

const MAX_PROXY_REQUEST_BODY: usize = 64 * 1024 * 1024;
const PLUGIN_BOOTSTRAP_SCRIPT: &str = concat!(
    r#"<script>(function(){try{var a;try{a=JSON.parse(localStorage.getItem('cli-proxy-auth'));}catch(e){}"#,
    r#"if(!a||typeof a!=='object'||Array.isArray(a))a={};if(!a.state||typeof a.state!=='object'||Array.isArray(a.state))a.state={};"#,
    r#"a.state.apiBase=location.origin;a.state.managementKey='webui-session';localStorage.setItem('cli-proxy-auth',JSON.stringify(a));}catch(e){}"#,
    r#"try{if(typeof window.fetch==='function'){var f=window.fetch.bind(window);window.fetch=function(input,init){"#,
    r#"try{var u=typeof input==='string'?input:(input instanceof URL?input.href:(input&&typeof input.url==='string'?input.url:''));"#,
    r#"if(u&&new URL(u,location.href).origin===location.origin){var reqOmit=typeof Request==='function'&&input instanceof Request&&input.credentials==='omit';"#,
    r#"var initOmit=init&&init.credentials==='omit';if(initOmit||(reqOmit&&(!init||init.credentials===undefined))){"#,
    r#"return f(input,init?Object.assign({},init,{credentials:'same-origin'}):{credentials:'same-origin'});}}}catch(e){}return f(input,init);};}}catch(e){}})();</script>"#,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreProxyMode {
    PluginResource,
    ManagementApi,
    CoreApi,
}

static CORE_PROXY_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .no_proxy()
        .no_gzip()
        .tcp_nodelay(true)
        .pool_max_idle_per_host(32)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .danger_accept_invalid_certs(true)
        .build()
        .map_err(|e| format!("Failed to initialize local core proxy client: {e}"))
});

pub fn is_hop_by_hop_header(name: &str) -> bool {
    is_hop_by_hop_name(name)
}

pub async fn proxy_to_local_core(core_app: &CoreAppHandle, req: Request<Body>, mode: CoreProxyMode) -> Response<Body> {
    if let Err(reason) = validate_proxy_path_for_mode(req.uri().path(), mode) {
        return (StatusCode::BAD_REQUEST, reason).into_response();
    }
    let (origin, auth_header, _tls) = match ecpa_core::local_core_proxy_target(core_app) {
        Ok(target) => target,
        Err(e) => return (StatusCode::BAD_GATEWAY, format!("Local CPA core is unavailable: {e}")).into_response(),
    };
    let client = match CORE_PROXY_CLIENT.as_ref() {
        Ok(c) => c,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.clone()).into_response(),
    };
    let (parts, body) = req.into_parts();
    if parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<usize>().ok())
        .is_some_and(|len| len > MAX_PROXY_REQUEST_BODY)
    {
        return (StatusCode::PAYLOAD_TOO_LARGE, "Request body exceeds maximum allowed size").into_response();
    }

    let path_and_query = parts.uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let target_url = format!("{}{}", origin.trim_end_matches('/'), path_and_query);
    let Ok(reqwest_method) = reqwest::Method::from_bytes(parts.method.as_str().as_bytes()) else {
        return (StatusCode::METHOD_NOT_ALLOWED, "Unsupported method").into_response();
    };
    let mut upstream_req = client.request(reqwest_method, &target_url);

    let strip_auth = !matches!(mode, CoreProxyMode::CoreApi);
    let conn_tokens = connection_header_tokens(
        parts.headers.get_all(header::CONNECTION).iter().filter_map(|v| v.to_str().ok()),
    );
    for (name, value) in &parts.headers {
        let lower = name.as_str();
        if is_hop_by_hop_name(lower)
            || has_connection_token(&conn_tokens, lower)
            || matches!(lower, "host" | "cookie" | "x-ecpa-client" | "x-management-key" | "accept-encoding" | "content-length")
            || (strip_auth && lower == "authorization")
        {
            continue;
        }
        if let (Ok(hn), Ok(hv)) = (
            reqwest::header::HeaderName::from_bytes(lower.as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            upstream_req = upstream_req.header(hn, hv);
        }
    }
    if matches!(mode, CoreProxyMode::ManagementApi) {
        if let Some(auth) = auth_header {
            upstream_req = upstream_req.header(reqwest::header::AUTHORIZATION, auth);
        }
    }

    let body_limit_exceeded = Arc::new(AtomicBool::new(false));
    if body.size_hint().exact() != Some(0) {
        let exceeded = Arc::clone(&body_limit_exceeded);
        let mut seen = 0usize;
        let stream = body.into_data_stream().map(move |chunk| match chunk {
            Ok(bytes) => {
                seen = seen.saturating_add(bytes.len());
                if seen > MAX_PROXY_REQUEST_BODY {
                    exceeded.store(true, Ordering::Relaxed);
                    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "request body exceeds 64 MiB limit"))
                } else {
                    Ok(bytes)
                }
            }
            Err(e) => Err(std::io::Error::other(e.to_string())),
        });
        upstream_req = upstream_req.body(reqwest::Body::wrap_stream(stream));
    }

    let upstream_resp = match upstream_req.send().await {
        Ok(resp) => resp,
        Err(e) if body_limit_exceeded.load(Ordering::Relaxed) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, format!("Request body too large or unreadable: {e}")).into_response();
        }
        Err(e) => {
            return (StatusCode::BAD_GATEWAY, format!("Failed to reach local CPA core at {target_url}: {e}")).into_response();
        }
    };

    let status = StatusCode::from_u16(upstream_resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let upstream_headers = upstream_resp.headers().clone();
    let ct = upstream_headers.get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let is_html = ct.is_some_and(|s| s.len() >= 9 && s.to_ascii_lowercase().contains("text/html"));
    let is_sse = ct.is_some_and(|s| s.len() >= 17 && s.to_ascii_lowercase().contains("text/event-stream"));
    let inject_plugin_html = matches!(mode, CoreProxyMode::PluginResource);

    let mut resp_builder = Response::builder().status(status);
    let resp_tokens = connection_header_tokens(
        upstream_headers.get_all(reqwest::header::CONNECTION).iter().filter_map(|v| v.to_str().ok()),
    );
    for (name, value) in &upstream_headers {
        let lower = name.as_str();
        if is_hop_by_hop_name(lower)
            || has_connection_token(&resp_tokens, lower)
            || matches!(lower, "content-length" | "content-encoding" | "x-frame-options" | "set-cookie")
            || (inject_plugin_html && (lower == "content-security-policy" || (is_html && lower == "cache-control")))
        {
            continue;
        }
        if lower == "location" {
            if let Some(hv) = value
                .to_str()
                .ok()
                .and_then(|raw| rewrite_location_header(raw, &origin))
                .and_then(|s| HeaderValue::from_str(&s).ok())
            {
                resp_builder = resp_builder.header(header::LOCATION, hv);
                continue;
            }
        }
        if let (Ok(hn), Ok(hv)) = (HeaderName::from_bytes(lower.as_bytes()), HeaderValue::from_bytes(value.as_bytes())) {
            resp_builder = resp_builder.header(hn, hv);
        }
    }

    if inject_plugin_html && is_html {
        let html = match upstream_resp.text().await {
            Ok(text) => inject_bootstrap_into_html(&text),
            Err(e) => return (StatusCode::BAD_GATEWAY, format!("Failed to read plugin page HTML: {e}")).into_response(),
        };
        return resp_builder
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(html))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    if is_sse {
        if !upstream_headers.contains_key(reqwest::header::CACHE_CONTROL) {
            resp_builder = resp_builder.header(header::CACHE_CONTROL, "no-cache, no-transform");
        }
        if !upstream_headers.contains_key("x-accel-buffering") {
            resp_builder = resp_builder.header(HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
        }
    } else if !inject_plugin_html && !upstream_headers.contains_key(reqwest::header::CACHE_CONTROL) {
        resp_builder = resp_builder.header(header::CACHE_CONTROL, "no-store");
    }

    resp_builder
        .body(Body::from_stream(upstream_resp.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn rewrite_location_header(location: &str, core_origin: &str) -> Option<String> {
    let rest = location.strip_prefix(core_origin.trim_end_matches('/'))?;
    if rest.is_empty() {
        Some("/".to_string())
    } else if rest.starts_with("//") || rest.starts_with("/\\") {
        None
    } else if rest.starts_with(['/', '?', '#']) {
        Some(rest.to_string())
    } else {
        None
    }
}

pub fn validate_proxy_path_for_mode(path: &str, mode: CoreProxyMode) -> Result<(), &'static str> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Err("Invalid proxy request path");
    }
    if path.bytes().any(|b| b == b'\\' || b < 0x20 || b == 0x7f) {
        return Err("Proxy request path contains disallowed characters");
    }
    let mut segments = Vec::new();
    for raw_seg in path.split('/') {
        if raw_seg.is_empty() {
            continue;
        }
        let decoded = percent_decode_path(raw_seg);
        if decoded.bytes().any(|b| b == b'/' || b == b'\\' || b < 0x20 || b == 0x7f)
            || matches!(decoded.as_str(), "." | "..")
        {
            return Err("Proxy request path contains disallowed traversal or separator segment");
        }
        segments.push(decoded.to_ascii_lowercase());
    }
    let normalized = format!("/{}", segments.join("/"));
    let allowed_prefixes: &[&str] = match mode {
        CoreProxyMode::ManagementApi => &["/v0/management", "/v8/management"],
        CoreProxyMode::PluginResource => &["/v0/resource/plugins"],
        CoreProxyMode::CoreApi => &["/v1", "/v1beta", "/openai/v1", "/backend-api/codex", "/healthz"],
    };
    if allowed_prefixes
        .iter()
        .any(|p| normalized.strip_prefix(p).is_some_and(|r| r.is_empty() || r.starts_with('/')))
    {
        Ok(())
    } else {
        Err("Proxy request path escapes allowed route prefix")
    }
}

fn percent_decode_path(raw: &str) -> String {
    let (bytes, mut decoded, mut i) = (raw.as_bytes(), Vec::with_capacity(raw.len()), 0);
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = ((bytes[i + 1] as char).to_digit(16), (bytes[i + 2] as char).to_digit(16)) {
                decoded.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

pub fn is_blocked_management_proxy_path(path: &str) -> bool {
    let decoded = percent_decode_path(path).replace('\\', "/");
    let mut segments: Vec<String> = Vec::new();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => { segments.pop(); }
            s => segments.push(s.to_ascii_lowercase()),
        }
    }
    let lower = format!("/{}", segments.join("/"));
    ["/v0/management/api-call", "/v8/management/requests/api-call", "/v8/management/api-call"]
        .iter()
        .any(|b| lower.strip_prefix(b).is_some_and(|r| r.is_empty() || r.starts_with('/')))
}

pub fn inject_bootstrap_into_html(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(rel) = lower[from..].find("<head") {
        let after = from + rel + "<head".len();
        if bytes.get(after).is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            if let Some(close) = lower[after..].find('>') {
                let at = after + close + 1;
                let mut out = String::with_capacity(html.len() + PLUGIN_BOOTSTRAP_SCRIPT.len());
                out.push_str(&html[..at]);
                out.push_str(PLUGIN_BOOTSTRAP_SCRIPT);
                out.push_str(&html[at..]);
                return out;
            }
            break;
        }
        from = after;
    }
    format!("{PLUGIN_BOOTSTRAP_SCRIPT}{html}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injects_plugin_bootstrap_right_after_head_tag() {
        let output = inject_bootstrap_into_html(
            "<!doctype html><html><HEAD lang=\"en\"><title>Plugin</title></HEAD><body></body></html>",
        );
        for s in ["<HEAD lang=\"en\"><script>", "cli-proxy-auth", "apiBase=location.origin", "credentials:'same-origin'"] {
            assert!(output.contains(s));
        }
        assert!(!output.contains("Bearer"));
    }

    #[test]
    fn injects_plugin_bootstrap_ignores_header_tag_when_no_head_present() {
        let output = inject_bootstrap_into_html("<html><body><header>Title</header><main>Body</main></body></html>");
        assert!(output.starts_with("<script>") && !output.contains("<header><script>"));
    }

    #[test]
    fn rewrites_local_core_location_redirects_only_for_exact_origin() {
        for (input, expected) in [
            ("http://127.0.0.1:8317/v0/resource/plugins/demo/", Some("/v0/resource/plugins/demo/")),
            ("http://127.0.0.1:8317", Some("/")),
            ("http://127.0.0.1:8317?foo=1", Some("?foo=1")),
            ("http://127.0.0.1:83170/other", None),
            ("https://example.com/other", None),
            ("http://127.0.0.1:8317//evil.example/path", None),
            ("http://127.0.0.1:8317/\\evil.example/path", None),
        ] {
            assert_eq!(rewrite_location_header(input, "http://127.0.0.1:8317").as_deref(), expected);
        }
    }

    #[test]
    fn rejects_cross_route_traversal_and_encoded_separators_in_proxy_paths() {
        for (mode, path) in [
            (CoreProxyMode::ManagementApi, "/v8/management/../../v0/resource/plugins/demo/index.html"),
            (CoreProxyMode::ManagementApi, "/v8/management/%2e%2e/%2e%2e/v1/models"),
            (CoreProxyMode::ManagementApi, "/v8/management/..%2f..%2fv1/models"),
            (CoreProxyMode::ManagementApi, "/v0/management/./config"),
            (CoreProxyMode::ManagementApi, "/v0/management\\..\\v1/models"),
            (CoreProxyMode::CoreApi, "/v1/../v8/management/requests/api-call"),
            (CoreProxyMode::CoreApi, "/v1/%2e%2e/v8/management/requests/api-call"),
            (CoreProxyMode::PluginResource, "/v0/resource/plugins/demo/../../../v8/management/requests/api-call"),
            (CoreProxyMode::CoreApi, "/v8/management/config"),
        ] {
            assert!(
                validate_proxy_path_for_mode(path, mode).is_err(),
                "expected {mode:?} to reject {path}"
            );
        }
        for (mode, path) in [
            (CoreProxyMode::ManagementApi, "/v0/management/config"),
            (CoreProxyMode::ManagementApi, "/v8/management/requests"),
            (CoreProxyMode::PluginResource, "/v0/resource/plugins/com%2Eexample%2Eplugin/index.html"),
            (CoreProxyMode::CoreApi, "/v1/chat/completions"),
            (CoreProxyMode::CoreApi, "/healthz"),
        ] {
            assert!(
                validate_proxy_path_for_mode(path, mode).is_ok(),
                "expected {mode:?} to allow {path}"
            );
        }
    }

    #[test]
    fn blocks_api_call_proxy_paths_including_encoded_and_normalized_variants() {
        for blocked in [
            "/v0/management/api-call", "/v0/management/api-call/", "/v0/management//api-call",
            "/v0/management/./api-call", "/v0/management/foo/../api-call", "/v0/management/api%2dcall",
            "/v0/management/%61pi-call/extra", "/v8/management/requests/API-CALL",
            "/v8/management/requests/foo/%2e%2e/api-call", "/v8/management/api-call/sub",
        ] {
            assert!(is_blocked_management_proxy_path(blocked), "expected blocked: {blocked}");
        }
        for allowed in [
            "/v0/management/config", "/v8/management/config",
            "/v8/management/requests/api-call-stats", "/v0/management/usage",
        ] {
            assert!(!is_blocked_management_proxy_path(allowed), "expected allowed: {allowed}");
        }
    }
}
