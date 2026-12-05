use axum::{
    body::{to_bytes, Body},
    http::{header, HeaderName, HeaderValue, Request, Response, StatusCode},
    response::IntoResponse,
};
use ecpa_core::AppHandle as CoreAppHandle;
use std::{sync::LazyLock, time::Duration};

const MAX_PROXY_REQUEST_BODY: usize = 64 * 1024 * 1024;
const PLUGIN_BOOTSTRAP_SCRIPT: &str = concat!(
    r#"<script>(function(){"#,
    r#"try{"#,
    r#"var a;"#,
    r#"try{a=JSON.parse(localStorage.getItem('cli-proxy-auth'));}catch(e){}"#,
    r#"if(!a||typeof a!=='object'||Array.isArray(a))a={};"#,
    r#"if(!a.state||typeof a.state!=='object'||Array.isArray(a.state))a.state={};"#,
    r#"a.state.apiBase=location.origin;"#,
    r#"a.state.managementKey='webui-session';"#,
    r#"localStorage.setItem('cli-proxy-auth',JSON.stringify(a));"#,
    r#"}catch(e){}"#,
    r#"try{"#,
    r#"if(typeof window.fetch==='function'){"#,
    r#"var f=window.fetch.bind(window);"#,
    r#"window.fetch=function(input,init){"#,
    r#"try{"#,
    r#"var u=typeof input==='string'?input:(input instanceof URL?input.href:(input&&typeof input.url==='string'?input.url:''));"#,
    r#"if(u&&new URL(u,location.href).origin===location.origin){"#,
    r#"var reqOmit=typeof Request==='function'&&input instanceof Request&&input.credentials==='omit';"#,
    r#"var initOmit=init&&init.credentials==='omit';"#,
    r#"if(initOmit||(reqOmit&&(!init||init.credentials===undefined))){"#,
    r#"return f(input,init?Object.assign({},init,{credentials:'same-origin'}):{credentials:'same-origin'});"#,
    r#"}"#,
    r#"}"#,
    r#"}catch(e){}"#,
    r#"return f(input,init);"#,
    r#"};"#,
    r#"}"#,
    r#"}catch(e){}"#,
    r#"})();</script>"#,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreProxyMode {
    /// Plugin UI/static resources under `/v0/resource/plugins/*`.
    PluginResource,
    /// CPA management APIs under `/v0/management/*` and `/v8/management/*`.
    ManagementApi,
    /// CPA inference/model APIs under `/v1/*`, `/v1beta/*`, `/openai/v1/*`,
    /// `/backend-api/codex/*`, and `/healthz`.
    CoreApi,
}

static CORE_PROXY_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .no_proxy()
        .no_gzip()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .danger_accept_invalid_certs(true)
        .build()
        .map_err(|error| format!("Failed to initialize local core proxy client: {error}"))
});

pub fn is_hop_by_hop_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

pub async fn proxy_to_local_core(
    core_app: &CoreAppHandle,
    req: Request<Body>,
    mode: CoreProxyMode,
) -> Response<Body> {
    let (origin, auth_header, _tls) = match ecpa_core::local_core_proxy_target(core_app) {
        Ok(target) => target,
        Err(error) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("Local CPA core is unavailable: {error}"),
            )
                .into_response();
        }
    };
    let client = match CORE_PROXY_CLIENT.as_ref() {
        Ok(client) => client,
        Err(error) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, error.clone()).into_response();
        }
    };

    let method = req.method().clone();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");
    let target_url = format!("{}{}", origin.trim_end_matches('/'), path_and_query);

    let (parts, body) = req.into_parts();
    let body_bytes = match to_bytes(body, MAX_PROXY_REQUEST_BODY).await {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("Request body too large or unreadable: {error}"),
            )
                .into_response();
        }
    };

    let reqwest_method = match reqwest::Method::from_bytes(method.as_str().as_bytes()) {
        Ok(m) => m,
        Err(_) => return (StatusCode::METHOD_NOT_ALLOWED, "Unsupported method").into_response(),
    };
    let mut upstream_req = client.request(reqwest_method, &target_url);

    let strip_authorization = !matches!(mode, CoreProxyMode::CoreApi);
    let connection_tokens = connection_header_tokens(&parts.headers);
    for (name, value) in &parts.headers {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_by_hop_header(&lower)
            || connection_tokens.iter().any(|token| token == &lower)
            || matches!(
                lower.as_str(),
                "host"
                    | "cookie"
                    | "x-ecpa-client"
                    | "x-management-key"
                    | "accept-encoding"
                    | "content-length"
            )
            || (strip_authorization && lower == "authorization")
        {
            continue;
        }
        if let Ok(header_name) = reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes())
        {
            if let Ok(header_val) = reqwest::header::HeaderValue::from_bytes(value.as_bytes()) {
                upstream_req = upstream_req.header(header_name, header_val);
            }
        }
    }

    if matches!(mode, CoreProxyMode::ManagementApi) {
        if let Some(auth) = auth_header {
            upstream_req = upstream_req.header(reqwest::header::AUTHORIZATION, auth);
        }
    }

    if !body_bytes.is_empty() {
        upstream_req = upstream_req.body(body_bytes);
    }

    let upstream_resp = match upstream_req.send().await {
        Ok(resp) => resp,
        Err(error) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("Failed to reach local CPA core at {target_url}: {error}"),
            )
                .into_response();
        }
    };

    let status = StatusCode::from_u16(upstream_resp.status().as_u16())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let upstream_headers = upstream_resp.headers().clone();
    let content_type = upstream_headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.to_ascii_lowercase());
    let is_html = content_type
        .as_deref()
        .is_some_and(|ct| ct.contains("text/html"));
    let is_event_stream = content_type
        .as_deref()
        .is_some_and(|ct| ct.contains("text/event-stream"));
    let inject_plugin_html_bootstrap = matches!(mode, CoreProxyMode::PluginResource);

    let mut resp_builder = Response::builder().status(status);
    let resp_connection_tokens = upstream_connection_header_tokens(&upstream_headers);
    for (name, value) in &upstream_headers {
        let lower = name.as_str().to_ascii_lowercase();
        if is_hop_by_hop_header(&lower)
            || resp_connection_tokens.iter().any(|token| token == &lower)
            || matches!(
                lower.as_str(),
                "content-length" | "content-encoding" | "x-frame-options" | "set-cookie"
            )
        {
            continue;
        }
        // Allow same-origin iframe embedding for plugin pages.
        if lower == "content-security-policy" && inject_plugin_html_bootstrap {
            continue;
        }
        if lower == "cache-control" && inject_plugin_html_bootstrap && is_html {
            continue;
        }
        if lower == "location" {
            if let Ok(raw_location) = value.to_str() {
                if let Some(rewritten) = rewrite_location_header(raw_location, &origin) {
                    if let Ok(h_val) = HeaderValue::from_str(&rewritten) {
                        resp_builder = resp_builder.header(header::LOCATION, h_val);
                        continue;
                    }
                }
            }
        }
        if let (Ok(h_name), Ok(h_val)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            resp_builder = resp_builder.header(h_name, h_val);
        }
    }

    if inject_plugin_html_bootstrap && is_html {
        let html = match upstream_resp.text().await {
            Ok(text) => inject_bootstrap_into_html(&text),
            Err(error) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    format!("Failed to read plugin page HTML: {error}"),
                )
                    .into_response();
            }
        };
        resp_builder = resp_builder.header(header::CACHE_CONTROL, "no-store");
        return resp_builder
            .body(Body::from(html))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    if is_event_stream {
        if !upstream_headers.contains_key(reqwest::header::CACHE_CONTROL) {
            resp_builder = resp_builder.header(header::CACHE_CONTROL, "no-cache, no-transform");
        }
        if !upstream_headers.contains_key("x-accel-buffering") {
            resp_builder = resp_builder.header(
                HeaderName::from_static("x-accel-buffering"),
                HeaderValue::from_static("no"),
            );
        }
    } else if !inject_plugin_html_bootstrap
        && !upstream_headers.contains_key(reqwest::header::CACHE_CONTROL)
    {
        resp_builder = resp_builder.header(header::CACHE_CONTROL, "no-store");
    }

    resp_builder
        .body(Body::from_stream(upstream_resp.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn connection_header_tokens(headers: &axum::http::HeaderMap) -> Vec<String> {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|raw| raw.split(','))
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty())
        .collect()
}

fn upstream_connection_header_tokens(headers: &reqwest::header::HeaderMap) -> Vec<String> {
    headers
        .get_all(reqwest::header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|raw| raw.split(','))
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty())
        .collect()
}

fn rewrite_location_header(location: &str, core_origin: &str) -> Option<String> {
    let origin = core_origin.trim_end_matches('/');
    let rest = location.strip_prefix(origin)?;
    if rest.is_empty() {
        Some("/".to_string())
    } else if rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#') {
        Some(rest.to_string())
    } else {
        None
    }
}

fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hi = (bytes[index + 1] as char).to_digit(16);
            let lo = (bytes[index + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                decoded.push(((hi << 4) | lo) as u8);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn normalize_management_proxy_path(path: &str) -> String {
    let decoded = percent_decode_path(path).replace('\\', "/");
    let mut segments: Vec<String> = Vec::new();
    for segment in decoded.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            segments.pop();
            continue;
        }
        segments.push(segment.to_ascii_lowercase());
    }
    format!("/{}", segments.join("/"))
}

/// Blocks generic upstream proxy endpoints (`/v0/management/api-call`,
/// `/v8/management/requests/api-call`, and any subpaths) from browser traffic
/// to prevent SSRF via the WebUI proxy.
pub fn is_blocked_management_proxy_path(path: &str) -> bool {
    let lower = normalize_management_proxy_path(path);
    for blocked in [
        "/v0/management/api-call",
        "/v8/management/requests/api-call",
        "/v8/management/api-call",
    ] {
        if lower == blocked || lower.starts_with(&format!("{blocked}/")) {
            return true;
        }
    }
    false
}

fn find_head_tag_end(html: &str) -> Option<usize> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("<head") {
        let start = search_from + rel;
        let after = start + "<head".len();
        if bytes
            .get(after)
            .is_some_and(|b| matches!(b, b'>' | b' ' | b'\t' | b'\r' | b'\n'))
        {
            if let Some(close_rel) = lower[after..].find('>') {
                return Some(after + close_rel + 1);
            }
            return None;
        }
        search_from = after;
    }
    None
}

pub fn inject_bootstrap_into_html(html: &str) -> String {
    if let Some(insert_at) = find_head_tag_end(html) {
        let mut out = String::with_capacity(html.len() + PLUGIN_BOOTSTRAP_SCRIPT.len());
        out.push_str(&html[..insert_at]);
        out.push_str(PLUGIN_BOOTSTRAP_SCRIPT);
        out.push_str(&html[insert_at..]);
        return out;
    }
    format!("{PLUGIN_BOOTSTRAP_SCRIPT}{html}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn injects_plugin_bootstrap_right_after_head_tag() {
        let input = "<!doctype html><html><HEAD lang=\"en\"><title>Plugin</title></HEAD><body></body></html>";
        let output = inject_bootstrap_into_html(input);
        assert!(output.contains("<HEAD lang=\"en\"><script>"));
        assert!(output.contains("cli-proxy-auth"));
        assert!(output.contains("apiBase=location.origin"));
        assert!(output.contains("credentials:'same-origin'"));
        assert!(!output.contains("Bearer"));
    }

    #[test]
    fn injects_plugin_bootstrap_ignores_header_tag_when_no_head_present() {
        let input = "<html><body><header>Title</header><main>Body</main></body></html>";
        let output = inject_bootstrap_into_html(input);
        assert!(output.starts_with("<script>"));
        assert!(!output.contains("<header><script>"));
    }

    #[test]
    fn rewrites_local_core_location_redirects_only_for_exact_origin() {
        assert_eq!(
            rewrite_location_header(
                "http://127.0.0.1:8317/v0/resource/plugins/demo/",
                "http://127.0.0.1:8317"
            )
            .as_deref(),
            Some("/v0/resource/plugins/demo/")
        );
        assert_eq!(
            rewrite_location_header("http://127.0.0.1:8317", "http://127.0.0.1:8317").as_deref(),
            Some("/")
        );
        assert_eq!(
            rewrite_location_header("http://127.0.0.1:8317?foo=1", "http://127.0.0.1:8317")
                .as_deref(),
            Some("?foo=1")
        );
        assert_eq!(
            rewrite_location_header("http://127.0.0.1:83170/other", "http://127.0.0.1:8317"),
            None
        );
        assert_eq!(
            rewrite_location_header("https://example.com/other", "http://127.0.0.1:8317"),
            None
        );
    }

    #[test]
    fn blocks_api_call_proxy_paths_including_encoded_and_normalized_variants() {
        for blocked in [
            "/v0/management/api-call",
            "/v0/management/api-call/",
            "/v0/management//api-call",
            "/v0/management/./api-call",
            "/v0/management/foo/../api-call",
            "/v0/management/api%2dcall",
            "/v0/management/%61pi-call/extra",
            "/v8/management/requests/API-CALL",
            "/v8/management/requests/foo/%2e%2e/api-call",
            "/v8/management/api-call/sub",
        ] {
            assert!(
                is_blocked_management_proxy_path(blocked),
                "expected blocked: {blocked}"
            );
        }
        for allowed in [
            "/v0/management/config",
            "/v8/management/config",
            "/v8/management/requests/api-call-stats",
            "/v0/management/usage",
        ] {
            assert!(
                !is_blocked_management_proxy_path(allowed),
                "expected allowed: {allowed}"
            );
        }
    }
}
