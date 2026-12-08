use super::{
    core_origin, current_core_tls_settings, format_management_request_error, lock_core_config_file,
    management_api::{is_safe_path_segment, local_management_request, target_request, trim_non_empty},
    nested_yaml_value, read_core_config_document, read_management_value, GuiConfigFile, GuiConfigState,
};
use futures_util::StreamExt;
use reqwest::Method;

pub mod local_install;

#[derive(serde::Serialize)]
pub(crate) struct PluginLatestRelease { repository: String, version: Option<String>, error: Option<String> }

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_plugin_latest_releases(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>, repositories: Vec<String>,
) -> Result<Vec<PluginLatestRelease>, String> {
    let config = gui_config_state.snapshot()?;
    let token = resolve_github_token(&config).await;
    let client = super::shared_http_client(&config.proxy_url, false, false)
        .map_err(|e| format!("Failed to create GitHub client: {e}"))?;
    let (client, token) = (&client, token.as_deref());
    Ok(futures_util::stream::iter(repositories).map(|repository| async move {
        let res = fetch_plugin_release(client, &repository, token).await;
        PluginLatestRelease { repository, version: res.as_ref().ok().cloned(), error: res.err() }
    }).buffered(2).collect().await)
}

pub async fn read_plugin_github_settings(response: reqwest::Response) -> Result<serde_json::Value, String> {
    if response.status() == reqwest::StatusCode::NOT_FOUND { Ok(serde_json::Value::Null) } else { read_management_value(response).await }
}

pub fn configured_github_token_from_yaml(document: &serde_norway::Value, environment: Option<String>) -> Option<String> {
    let value = document.as_mapping().and_then(|root| {
        nested_yaml_value(root, &["server", "github-token"])
            .or_else(|| nested_yaml_value(root, &["github-token"]))
            .and_then(serde_norway::Value::as_str)
    });
    plugin_github_token(&serde_json::json!({"github-token": value}), environment)
}

pub fn configured_github_token() -> Option<String> {
    let doc = lock_core_config_file().ok().and_then(|_| read_core_config_document().ok().map(|(_, d)| d));
    configured_github_token_from_yaml(doc.as_ref().unwrap_or(&serde_norway::Value::Null), std::env::var("GITHUB_TOKEN").ok())
}

pub async fn resolve_github_token(config: &GuiConfigFile) -> Option<String> {
    if let Ok(req) = local_management_request(config, Method::GET, "config/server") {
        if let Ok(response) = req.send().await {
            if let Ok(settings) = read_plugin_github_settings(response).await {
                if let Some(token) = plugin_github_token(&settings, None) {
                    return Some(token);
                }
            }
        }
    }
    configured_github_token()
}

pub fn is_github_api_url(url: &str) -> bool {
    reqwest::Url::parse(url).ok().is_some_and(|parsed| {
        parsed.scheme() == "https"
            && parsed.host_str().is_some_and(|host| host.eq_ignore_ascii_case("api.github.com"))
            && parsed.port().is_none()
    })
}

pub fn apply_github_api_auth(req: reqwest::RequestBuilder, url: &str, token: Option<&str>) -> reqwest::RequestBuilder {
    match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(token) if is_github_api_url(url) => req.bearer_auth(token),
        _ => req,
    }
}

async fn fetch_plugin_release(client: &reqwest::Client, repository: &str, token: Option<&str>) -> Result<String, String> {
    let res = plugin_release_request(client, repository, token)?.timeout(std::time::Duration::from_secs(20))
        .send().await.map_err(|_| "Failed to fetch latest GitHub release".to_string())?;
    read_plugin_release(res).await
}

pub fn plugin_github_token(settings: &serde_json::Value, environment: Option<String>) -> Option<String> {
    trim_non_empty(settings.get("github-token").and_then(serde_json::Value::as_str).map(str::to_owned))
        .or_else(|| trim_non_empty(environment))
}

fn plugin_release_request(client: &reqwest::Client, repository: &str, token: Option<&str>) -> Result<reqwest::RequestBuilder, String> {
    let url = plugin_release_url(repository)?;
    let req = client.get(&url)
        .header("User-Agent", "EasyCLIProxyAPI").header("Accept", "application/vnd.github+json").header("Cache-Control", "no-cache");
    Ok(apply_github_api_auth(req, &url, token))
}

fn plugin_release_url(repository: &str) -> Result<String, String> {
    let mut parts = repository.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(o), Some(r), None) if is_safe_path_segment(o) && is_safe_path_segment(r) => {
            Ok(format!("https://api.github.com/repos/{repository}/releases/latest"))
        }
        _ => Err("Invalid GitHub repository".into()),
    }
}

async fn read_plugin_release(response: reqwest::Response) -> Result<String, String> {
    let status = response.status();
    if status.as_u16() == 429 || (status.as_u16() == 403
        && (response.headers().get("x-ratelimit-remaining").is_some_and(|v| v == "0") || response.headers().contains_key("retry-after")))
    {
        return Err(format!("GitHub API rate limited ({status})"));
    }
    if !status.is_success() { return Err(format!("Failed to fetch latest GitHub release ({status})")); }
    let value: serde_json::Value = response.json().await.map_err(|_| "Invalid GitHub release response")?;
    value["tag_name"].as_str().map(str::trim).map(|t| t.strip_prefix(['v', 'V']).unwrap_or(t))
        .filter(|t| t.bytes().next().is_some_and(|b| b.is_ascii_digit()) && t.len() <= 128
            && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+')))
        .map(str::to_owned).ok_or_else(|| "Invalid GitHub release tag".into())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_plugin_support(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<bool, String> {
    let res = target_request(&remote, target_revision, &gui_config_state, Method::GET, "plugins").await?
        .send().await.map_err(|e| e.to_string())?;
    read_plugin_support(res).await
}

pub async fn resolve_plugin_entry_url(config: &GuiConfigFile, plugin_id: &str, menu_index: usize) -> Result<String, String> {
    let plugins = read_management_value(request_plugins(config).await?).await?;
    let path = active_plugin_menu_path(&plugins, plugin_id, menu_index)?;
    resolve_plugin_resource_url(&core_origin(&config.host, config.port, current_core_tls_settings()?.enabled), path)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn resolve_plugin_entry_path(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>, plugin_id: String, menu_index: usize,
) -> Result<String, String> {
    let full = resolve_plugin_entry_url(&gui_config_state.snapshot()?, &plugin_id, menu_index).await?;
    let parsed = reqwest::Url::parse(&full).map_err(|_| "Invalid plugin resource URL")?;
    let mut path = parsed.path().to_string();
    if let Some(q) = parsed.query() { path.push('?'); path.push_str(q); }
    if let Some(f) = parsed.fragment() { path.push('#'); path.push_str(f); }
    Ok(path)
}

async fn request_plugins(config: &GuiConfigFile) -> Result<reqwest::Response, String> {
    local_management_request(config, Method::GET, "plugins")?.send().await
        .map_err(|e| format_management_request_error("Failed to query plugins", &e))
}

async fn read_plugin_support(response: reqwest::Response) -> Result<bool, String> {
    if let Some(supported) = response.headers().get("X-CPA-SUPPORT-PLUGIN").and_then(|v| v.to_str().ok()).and_then(parse_plugin_support_header) {
        return Ok(supported);
    }
    if matches!(response.status().as_u16(), 404 | 501) { return Ok(false); }
    if read_management_value(response).await?.get("plugins").is_some_and(serde_json::Value::is_array) { return Ok(true); }
    Err("Kernel returned an invalid plugin capability response".into())
}

fn parse_plugin_support_header(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn active_plugin_menu_path<'a>(payload: &'a serde_json::Value, plugin_id: &str, menu_index: usize) -> Result<&'a str, String> {
    let plugin = payload["plugins"].as_array()
        .and_then(|list| list.iter().find(|p| p["id"].as_str() == Some(plugin_id) && p["effective_enabled"].as_bool() == Some(true)))
        .ok_or("Plugin is unavailable or disabled")?;
    plugin["menus"].as_array().and_then(|m| m.get(menu_index)).and_then(|m| m["path"].as_str())
        .map(str::trim).filter(|p| !p.is_empty()).ok_or_else(|| "Plugin page is unavailable".into())
}

fn resolve_plugin_resource_url(origin: &str, path: &str) -> Result<String, String> {
    if !path.starts_with('/') || path.starts_with("//") || path.contains('\\') || path.chars().any(char::is_control) {
        return Err("Invalid plugin resource path".into());
    }
    let base = reqwest::Url::parse(origin).map_err(|_| "Invalid kernel origin")?;
    let url = base.join(path).map_err(|_| "Invalid plugin resource path")?;
    if url.origin() != base.origin() { return Err("Plugin resources must use the kernel origin".into()); }
    Ok(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_response(status: u16, header: Option<(&str, &str)>, body: &'static str) -> reqwest::Response {
        let mut b = hyper::Response::builder().status(status);
        if let Some((k, v)) = header { b = b.header(k, v); }
        reqwest::Response::from(b.body(body).unwrap())
    }

    #[test]
    fn plugin_release_auth_uses_configured_token_before_environment() {
        let token = plugin_github_token(&serde_json::json!({"github-token": " configured-fixture "}), Some("environment-fixture".into()));
        assert_eq!(token.as_deref(), Some("configured-fixture"));
        let empty = serde_json::json!({"github-token": " "});
        assert_eq!(plugin_github_token(&empty, Some(" environment-fixture ".into())).as_deref(), Some("environment-fixture"));
        assert_eq!(plugin_github_token(&empty, None), None);
        let client = reqwest::Client::new();
        let req = plugin_release_request(&client, "example/plugin", token.as_deref()).unwrap().build().unwrap();
        assert_eq!((req.url().host_str(), req.headers()["authorization"].to_str().unwrap(), req.headers()["cache-control"].to_str().unwrap()),
            (Some("api.github.com"), "Bearer configured-fixture", "no-cache"));
        assert!(!plugin_release_request(&client, "example/plugin", None).unwrap().build().unwrap().headers().contains_key("authorization"));
    }

    #[test]
    fn plugin_release_requests_are_restricted_to_github_repositories() {
        assert_eq!(plugin_release_url("example/plugin").unwrap(), "https://api.github.com/repos/example/plugin/releases/latest");
        for repo in ["", "../plugin", "example/..", "example/plugin/extra", "https://example.test/plugin", "example/plugin?token=secret", "example/plugin#fragment", "example/%2e%2e"] {
            assert!(plugin_release_url(repo).is_err(), "{repo}");
        }
    }

    #[tokio::test]
    async fn plugin_release_settings_fall_back_to_environment_without_server_section() {
        let settings = read_plugin_github_settings(mock_response(404, None, r#"{"error":"not_found"}"#)).await.unwrap();
        assert_eq!(plugin_github_token(&settings, Some("environment-fixture".into())).as_deref(), Some("environment-fixture"));
        assert!(read_plugin_github_settings(mock_response(401, None, r#"{"error":"unauthorized"}"#)).await.is_err());
    }

    #[tokio::test]
    async fn plugin_release_refresh_reads_fresh_versions_and_surfaces_failures() {
        for (body, expected) in [(r#"{"tag_name":"v1.2.3"}"#, "1.2.3"), (r#"{"tag_name":"V2.0.0-rc.1"}"#, "2.0.0-rc.1")] {
            assert_eq!(read_plugin_release(mock_response(200, None, body)).await.unwrap(), expected);
        }
        for (status, body) in [
            (429, "sensitive body"), (401, "sensitive body"), (200, r#"{"tag_name":""}"#),
            (200, r#"{"tag_name":"latest"}"#), (200, r#"{"tag_name":"vv1.0.0"}"#), (200, r#"{"tag_name":"1_0"}"#), (200, "invalid"),
        ] {
            let err = read_plugin_release(mock_response(status, None, body)).await.unwrap_err();
            assert!(!err.contains("sensitive body"));
            if status == 429 { assert!(err.contains("GitHub API rate limited")); }
        }
    }

    #[test]
    fn plugin_support_respects_build_capability_headers() {
        for (v, expected) in [
            ("1", Some(true)), ("TRUE", Some(true)), (" yes ", Some(true)), ("on", Some(true)),
            ("0", Some(false)), ("FALSE", Some(false)), (" no ", Some(false)), ("off", Some(false)),
            ("unknown", None), ("", None),
        ] {
            assert_eq!(parse_plugin_support_header(v), expected);
        }
    }

    #[tokio::test]
    async fn plugin_support_uses_headers_before_list_fallback() {
        for (status, header, body, expected) in [
            (200, Some(("X-CPA-SUPPORT-PLUGIN", "false")), r#"{"plugins":[]}"#, Ok(false)),
            (200, None, r#"{"plugins":[]}"#, Ok(true)),
            (404, None, "", Ok(false)), (501, None, "", Ok(false)),
            (401, None, r#"{"error":"unauthorized"}"#, Err(())), (200, None, "<html>error</html>", Err(())),
        ] {
            assert_eq!(read_plugin_support(mock_response(status, header, body)).await.map_err(|_| ()), expected);
        }
    }

    #[test]
    fn plugin_pages_require_a_current_enabled_menu_declaration() {
        let payload = serde_json::json!({"plugins": [
            {"id": "enabled", "effective_enabled": true, "menus": [{"path": "/v0/resource/plugins/enabled/status"}, {"path": "/v9/resource/plugins/enabled/settings"}]},
            {"id": "disabled", "effective_enabled": false, "menus": [{"path": "/v0/resource/plugins/disabled/status"}]}
        ]});
        assert_eq!(active_plugin_menu_path(&payload, "enabled", 1).unwrap(), "/v9/resource/plugins/enabled/settings");
        for (id, idx) in [("enabled", 2), ("disabled", 0), ("deleted", 0)] {
            assert!(active_plugin_menu_path(&payload, id, idx).is_err());
        }
    }

    #[test]
    fn plugin_resource_urls_preserve_declared_paths_and_local_tls_origin() {
        for (origin, path, expected) in [
            ("http://127.0.0.1:8317", "/v0/resource/plugins/demo/page", "http://127.0.0.1:8317/v0/resource/plugins/demo/page"),
            ("https://[::1]:8443", "/v9/resource/plugins/demo/page?mode=full#section", "https://[::1]:8443/v9/resource/plugins/demo/page?mode=full#section"),
        ] {
            assert_eq!(resolve_plugin_resource_url(origin, path).unwrap(), expected);
        }
        for path in ["https://example.com/page", "//example.com/page", "/\\example.com/page", "javascript:alert(1)", "/page\n"] {
            assert!(resolve_plugin_resource_url("http://127.0.0.1:8317", path).is_err());
        }
    }

    #[test]
    fn github_api_auth_is_only_attached_to_https_api_github_com() {
        let client = reqwest::Client::new();
        let api_url = "https://api.github.com/repos/router-for-me/CLIProxyAPI/releases?per_page=100";
        let api_req = apply_github_api_auth(client.get(api_url), api_url, Some(" ghp_test ")).build().unwrap();
        assert_eq!(api_req.headers()["authorization"].to_str().unwrap(), "Bearer ghp_test");

        for untrusted in [
            "http://api.github.com/repos/router-for-me/CLIProxyAPI/releases",
            "https://api.github.com:8443/repos/router-for-me/CLIProxyAPI/releases",
            "https://mirror.example.com/https://api.github.com/repos/router-for-me/CLIProxyAPI/releases",
            "https://api.gitcode.com/api/v5/repos/lzt404/CLIProxyAPI/releases",
            "https://raw.githubusercontent.com/router-for-me/EasyCLIProxyAPI/main/file.json",
        ] {
            let req = apply_github_api_auth(client.get(untrusted), untrusted, Some("ghp_test")).build().unwrap();
            assert!(!req.headers().contains_key("authorization"), "token must not be sent to {untrusted}");
        }
    }
}
