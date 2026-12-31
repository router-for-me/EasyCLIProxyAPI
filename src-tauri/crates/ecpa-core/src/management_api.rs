#[cfg(target_os = "windows")]
use super::windows_explorer_executable;
use super::{
    auth_dir_path_for_core, configure_background_command, core_install_dir, core_logs_dir_path,
    core_origin, current_core_tls_settings, is_hashed_management_secret_key, open_oauth_url_inner,
    path_to_string, truncate_for_error, GuiConfigFile, GuiConfigState,
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    error::Error,
    fs,
    path::Path,
    process::{Command, Stdio},
    sync::{atomic::{AtomicU64, Ordering}, LazyLock, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

static REQUESTS: LazyLock<Mutex<HashMap<String, CancellationToken>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

pub(crate) fn trim_non_empty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

pub(crate) fn is_safe_path_segment(segment: &str) -> bool {
    !segment.is_empty() && !matches!(segment, "." | "..")
        && segment.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) async fn read_bounded_bytes(mut response: reqwest::Response, limit: usize, limit_err: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > limit { return Err(limit_err.into()); }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) fn local_management_request(config: &GuiConfigFile, method: Method, path: &str) -> Result<reqwest::RequestBuilder, String> {
    Ok(management_http_client()?
        .request(method, management_endpoint(config, path)?)
        .header("Authorization", management_authorization(config)?))
}

async fn send_management(builder: reqwest::RequestBuilder, action: &str) -> Result<reqwest::Response, String> {
    builder.send().await.map_err(|err| format_management_request_error(action, &err))
}

async fn send_management_value(builder: reqwest::RequestBuilder, action: &str) -> Result<serde_json::Value, String> {
    read_management_value(send_management(builder, action).await?).await
}

fn validate_json_filename(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || !name.to_ascii_lowercase().ends_with(".json") {
        return Err("Credential filename must end with .json".to_string());
    }
    Ok(name)
}

// Reserve before sending so cancellation also works before the HTTP request starts.
#[ecpa_macros::ecpa_command]
pub(crate) fn prepare_management_request() -> Result<String, String> {
    let mut requests = REQUESTS.lock().map_err(|_| "Request registry unavailable")?;
    if requests.len() >= 256 { return Err("Too many pending management requests".into()); }
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed).to_string();
    requests.insert(id.clone(), CancellationToken::new());
    Ok(id)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn cancel_management_request(request_id: String) -> Result<(), String> {
    if let Some(token) = REQUESTS.lock().map_err(|_| "Request registry unavailable")?.remove(&request_id) {
        token.cancel();
    }
    Ok(())
}

struct RequestCleanup(String);
impl Drop for RequestCleanup {
    fn drop(&mut self) { if let Ok(mut requests) = REQUESTS.lock() { requests.remove(&self.0); } }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OAuthStartResult {
    url: String, state: Option<String>, user_code: Option<String>, flow: Option<String>,
    expires_in: Option<u64>, opened: bool, open_error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OAuthStatusResult { status: String, error: Option<String> }

#[derive(Deserialize)]
struct OAuthStartApiResponse {
    url: Option<String>, state: Option<String>, user_code: Option<String>, flow: Option<String>,
    expires_in: Option<u64>, error: Option<String>, #[serde(rename = "error_message")] error_message: Option<String>,
}

#[derive(Deserialize)]
struct OAuthStatusApiResponse {
    status: Option<String>, error: Option<String>, #[serde(rename = "error_message")] error_message: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManagementRequest {
    target_revision: Option<u32>, request_id: Option<String>, method: String, path: String,
    query: Option<HashMap<String, String>>,
    #[serde(default, deserialize_with = "deserialize_management_body")]
    body: Option<serde_json::Value>,
    #[serde(rename = "timeoutMs")]
    timeout_ms: Option<u64>,
}

fn deserialize_management_body<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<serde_json::Value>, D::Error> {
    // An explicit v8 null is a JSON value, not an omitted request body.
    serde_json::Value::deserialize(d).map(Some)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn management_request(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    request: ManagementRequest,
) -> Result<serde_json::Value, String> {
    let id = request.request_id.clone();
    cancellable_management_request(id, management_request_inner(gui_config_state, remote, request)).await
}

async fn cancellable_management_request(
    request_id: Option<String>,
    operation: impl std::future::Future<Output = Result<serde_json::Value, String>>,
) -> Result<serde_json::Value, String> {
    let Some(id) = request_id else { return operation.await; };
    let token = REQUESTS.lock().map_err(|_| "Request registry unavailable")?
        .get(&id).cloned().ok_or("Management API request cancelled")?;
    let _cleanup = RequestCleanup(id);
    tokio::select! {
        biased;
        _ = token.cancelled() => Err("Management API request cancelled".into()),
        result = operation => result,
    }
}

async fn management_request_inner(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    request: ManagementRequest,
) -> Result<serde_json::Value, String> {
    let method = match request.method.trim().to_ascii_uppercase().as_str() {
        "GET" => Method::GET, "POST" => Method::POST, "PUT" => Method::PUT,
        "PATCH" => Method::PATCH, "DELETE" => Method::DELETE,
        _ => return Err("Unsupported management API request method".to_string()),
    };
    let path = request.path.trim();
    if path.is_empty() || path.contains("://") || path.contains("..") { return Err("Invalid management API path".to_string()); }
    let mut builder = target_request(&remote, request.target_revision, &gui_config_state, method, path).await?;
    if let Some(ms) = request.timeout_ms {
        let max_ms = if path == "/credentials/refresh" { 300_000 } else { 120_000 };
        builder = builder.timeout(Duration::from_millis(ms.clamp(1_000, max_ms)));
    }
    if let Some(query) = request.query { builder = builder.query(&query); }
    if let Some(body) = request.body { builder = management_request_body(builder, path, body)?; }
    send_management_value(builder, "Management API request failed").await
}

pub(crate) async fn target_request(
    remote: &crate::remote_cpa::RemoteCpaState, revision: Option<u32>, gui: &GuiConfigState, method: Method, path: &str,
) -> Result<reqwest::RequestBuilder, String> {
    if revision.is_some() || remote.is_remote().await || remote.remote_launch {
        return remote.workspace_request(method, path, revision.ok_or("CPA target changed")?).await;
    }
    local_management_request(&gui.snapshot()?, method, path)
}

fn management_request_body(builder: reqwest::RequestBuilder, path: &str, body: serde_json::Value) -> Result<reqwest::RequestBuilder, String> {
    if path.trim_start_matches('/') == "config.yaml" {
        let yaml = body.as_str().ok_or("YAML configuration must be text")?;
        Ok(builder.header("Content-Type", "application/yaml").body(yaml.to_owned()))
    } else { Ok(builder.json(&body)) }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn import_vertex_credential(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: Option<u32>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>, name: String, data: Vec<u8>, location: Option<String>,
) -> Result<serde_json::Value, String> {
    let name = validate_json_filename(&name)?;
    let part = reqwest::multipart::Part::bytes(data).file_name(name.to_owned())
        .mime_str("application/json").map_err(|e| e.to_string())?;
    let mut form = reqwest::multipart::Form::new().part("file", part);
    if let Some(location) = trim_non_empty(location) { form = form.text("location", location); }
    let builder = target_request(&remote, target_revision, &gui_config_state, Method::POST, "oauth/import")
        .await?.query(&[("provider", "vertex")]).multipart(form);
    send_management_value(builder, "Failed to import Vertex credential").await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn upload_auth_file(
    target_revision: Option<u32>, remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>, name: String, data: Vec<u8>,
) -> Result<serde_json::Value, String> {
    let name = validate_json_filename(&name)?.to_owned();
    let builder = target_request(&remote, target_revision, &gui_config_state, Method::POST, "credentials")
        .await?.query(&[("name", name)]).header("Content-Type", "application/json").body(data);
    send_management_value(builder, "Failed to upload credential file").await
}

fn open_core_managed_directory(
    app: &crate::runtime::AppHandle, gui_config_state: &GuiConfigState, label: &str,
    resolve: impl FnOnce(&str, &Path) -> Result<std::path::PathBuf, String>,
) -> Result<(), String> {
    let dir = resolve(&gui_config_state.snapshot()?.auth_dir, &core_install_dir()?)?;
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {label} {}: {e}", path_to_string(&dir)))?;
    app.host().open_path(&dir)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_auth_files_directory(app: crate::runtime::AppHandle, gui_config_state: crate::runtime::State<'_, GuiConfigState>) -> Result<(), String> {
    open_core_managed_directory(&app, gui_config_state.inner(), "credentials directory", auth_dir_path_for_core)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_core_config_directory(app: crate::runtime::AppHandle) -> Result<(), String> {
    app.host().open_path(&core_install_dir()?)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_core_logs_directory(app: crate::runtime::AppHandle, gui_config_state: crate::runtime::State<'_, GuiConfigState>) -> Result<(), String> {
    open_core_managed_directory(&app, gui_config_state.inner(), "log directory", core_logs_dir_path)
}

pub fn open_directory_in_file_manager(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")] let mut command = Command::new(windows_explorer_executable());
    #[cfg(target_os = "macos")] let mut command = Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))] let mut command = Command::new("xdg-open");
    command.arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    configure_background_command(&mut command);
    command.spawn().map(|_| ()).map_err(|e| format!("Failed to open directory {}: {e}", path_to_string(path)))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn start_oauth_login(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: Option<u32>,
    app: crate::runtime::AppHandle, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    provider: String, browser: Option<String>, plugin_provider: Option<bool>,
) -> Result<OAuthStartResult, String> {
    if target_revision.is_none() && !remote.is_remote().await { super::network_proxy::prepare_oauth(&app).await; }
    let plugin_request = plugin_provider.unwrap_or(false);
    let provider_key = normalize_oauth_request_provider(&provider, plugin_request)?;
    let browser_pref = browser.as_deref().map(str::trim).filter(|v| !v.is_empty()).unwrap_or("default");
    let mut query = vec![("provider", provider_key.as_str())];
    if management_oauth_uses_webui_callback(&provider_key) { query.push(("is_webui", "true")); }
    if plugin_request {
        query.push(("browser", browser_pref));
        if browser_pref == "none" { query.push(("auto_open", "false")); }
    }
    let builder = target_request(&remote, target_revision, &gui_config_state, Method::GET, "oauth/auth-url").await?.query(&query);
    // A remote kernel listens on its own host. Plugin callbacks also choose their own ports.
    let local_codex = !plugin_request && provider_key == "codex" && target_revision.is_none()
        && crate::remote_cpa::AGENT_ORIGIN.try_with(|_| ()).is_err();
    let response = send_management(builder, "Failed to request OAuth login URL").await?;
    let payload = read_management_json::<OAuthStartApiResponse>(response).await
        .map_err(|error| oauth_start_error(error, local_codex.then_some(1455)))?;
    let mut result = normalize_oauth_start_response(payload)?;
    if plugin_request && result.url.contains("/v0/resource/plugins/") {
        result.opened = true;
    } else {
        match open_oauth_url_inner(&app, &result.url, browser.as_deref()) {
            Ok(crate::runtime::OpenUrlOutcome::Opened) => result.opened = true,
            Ok(crate::runtime::OpenUrlOutcome::ClientOpenRequired) => result.opened = false,
            Err(error) => result.open_error = Some(error),
        }
    }
    Ok(result)
}

fn oauth_start_error(error: String, local_codex_port: Option<u16>) -> String {
    let Some(port) = local_codex_port else { return error; };
    // The kernel omits the bind error. Check only after this specific failure, so a
    // successful login never competes with a preflight check for the same port.
    if error == "Management API error (500): failed to start callback server"
        && std::net::TcpListener::bind(("127.0.0.1", port)).is_err_and(|err| err.kind() == std::io::ErrorKind::AddrInUse)
    {
        return format!("{error}. Codex OAuth callback port {port} is already in use. Free the port and try again.");
    }
    error
}

fn normalize_oauth_start_response(payload: OAuthStartApiResponse) -> Result<OAuthStartResult, String> {
    if let Some(error) = payload.error.or(payload.error_message).filter(|v| !v.trim().is_empty()) { return Err(error); }
    let url = trim_non_empty(payload.url).ok_or_else(|| "Kernel did not return an OAuth login URL".to_string())?;
    Ok(OAuthStartResult {
        url, state: trim_non_empty(payload.state), user_code: trim_non_empty(payload.user_code),
        flow: trim_non_empty(payload.flow).map(|v| v.to_ascii_lowercase()),
        expires_in: payload.expires_in.filter(|v| *v > 0), opened: false, open_error: None,
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_oauth_status(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: Option<u32>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>, state: String,
) -> Result<OAuthStatusResult, String> {
    let state = trim_non_empty(Some(state)).ok_or("OAuth state cannot be empty")?;
    let builder = target_request(&remote, target_revision, &gui_config_state, Method::GET, "oauth/status").await?.query(&[("state", state)]);
    let payload = read_management_json::<OAuthStatusApiResponse>(send_management(builder, "Failed to query OAuth status").await?).await?;
    Ok(OAuthStatusResult {
        status: trim_non_empty(payload.status).map(|v| v.to_ascii_lowercase()).unwrap_or_else(|| "wait".to_string()),
        error: trim_non_empty(payload.error.or(payload.error_message)),
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn submit_oauth_callback(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: Option<u32>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>, provider: String, redirect_url: String, plugin_provider: Option<bool>,
) -> Result<(), String> {
    let redirect_url = trim_non_empty(Some(redirect_url)).ok_or("Callback URL cannot be empty")?;
    let provider_key = normalize_oauth_request_provider(&provider, plugin_provider.unwrap_or(false))?;
    let builder = target_request(&remote, target_revision, &gui_config_state, Method::POST, "oauth/callback")
        .await?.json(&serde_json::json!({ "provider": provider_key, "redirect_url": redirect_url }));
    read_management_text_with_label(send_management(builder, "Failed to submit OAuth callback").await?, "Failed to read OAuth callback response").await?;
    Ok(())
}

fn build_management_client(remote: bool) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(30));
    builder = if remote { builder.redirect(reqwest::redirect::Policy::none()) } else { builder.danger_accept_invalid_certs(true) };
    builder.build().map_err(|err| if remote { err.to_string() } else { format_management_request_error("Failed to create management API client", &err) })
}

pub fn management_http_client() -> Result<reqwest::Client, String> {
    static REMOTE_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| build_management_client(true));
    static LOCAL_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| build_management_client(false));
    if crate::remote_cpa::AGENT_ORIGIN.try_with(|_| ()).is_ok() { REMOTE_CLIENT.clone() } else { LOCAL_CLIENT.clone() }
}

pub fn format_management_request_error(action: &str, error: &(dyn Error + 'static)) -> String {
    let (mut messages, mut current) = (Vec::new(), Some(error));
    while let Some(err) = current {
        let msg = err.to_string();
        if !msg.is_empty() && messages.last().is_none_or(|prev| prev != &msg) { messages.push(msg); }
        current = err.source();
    }
    if messages.is_empty() { action.to_string() } else { format!("{action}: {}", messages.join(": ")) }
}

pub fn management_plaintext_key(config: &GuiConfigFile) -> Result<&str, String> {
    let key = config.management_secret_key.trim();
    if key.is_empty() || is_hashed_management_secret_key(key) {
        return Err("Management interface unavailable: no plaintext management key is available".to_string());
    }
    Ok(key)
}

pub fn management_authorization(config: &GuiConfigFile) -> Result<String, String> {
    Ok(format!("Bearer {}", management_plaintext_key(config)?))
}

pub fn management_endpoint(config: &GuiConfigFile, path: &str) -> Result<String, String> {
    if config.port == 0 { return Err("Invalid kernel port".to_string()); }
    let origin = match crate::remote_cpa::AGENT_ORIGIN.try_with(Clone::clone) {
        Ok(origin) => origin,
        Err(_) => core_origin(&config.host, config.port, current_core_tls_settings()?.enabled),
    };
    Ok(format!("{origin}/v8/management/{}", path.trim_start_matches('/')))
}

#[cfg(test)]
pub(crate) fn normalize_management_oauth_provider(provider: &str) -> Result<String, String> {
    normalize_oauth_request_provider(provider, false)
}

pub(crate) fn normalize_oauth_request_provider(provider: &str, plugin_provider: bool) -> Result<String, String> {
    let key = if plugin_provider {
        provider.trim().to_ascii_lowercase()
    } else {
        let normalized = provider.trim().to_ascii_lowercase().replace('_', "-");
        match normalized.as_str() {
            "claude" | "anthropic" => "claude".into(),
            "anti-gravity" => "antigravity".into(),
            "cognition" => "devin".into(),
            "muse" => "meta".into(),
            "github-copilot" => "copilot".into(),
            "grok" | "x-ai" | "x.ai" => "xai".into(),
            _ => normalized,
        }
    };
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err("Invalid OAuth provider".to_string());
    }
    Ok(key)
}

fn management_oauth_uses_webui_callback(provider_key: &str) -> bool {
    matches!(provider_key, "codex" | "claude" | "antigravity" | "xai" | "devin")
}

async fn read_management_text_with_label(response: reqwest::Response, label: &str) -> Result<String, String> {
    let status = response.status();
    let text = response.text().await.map_err(|err| format_management_request_error(label, &err))?;
    if !status.is_success() { return Err(format_management_error(status.as_u16(), &text)); }
    Ok(text)
}

async fn read_management_json<T: for<'de> Deserialize<'de>>(response: reqwest::Response) -> Result<T, String> {
    let text = read_management_text(response).await?;
    if text.trim().is_empty() { return Err("Management API returned an empty response".to_string()); }
    serde_json::from_str(&text).map_err(|err| format!("Failed to parse management API response: {err}; body={}", truncate_for_error(&text)))
}

pub(crate) async fn read_management_value(response: reqwest::Response) -> Result<serde_json::Value, String> {
    let text = read_management_text(response).await?;
    if text.trim().is_empty() { Ok(serde_json::Value::Null) }
    else { Ok(serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text))) }
}

pub(crate) async fn read_management_text(response: reqwest::Response) -> Result<String, String> {
    read_management_text_with_label(response, "Failed to read management API response").await
}

fn format_management_error(status: u16, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let field = |k| value.get(k).and_then(serde_json::Value::as_str).map(str::trim).filter(|t| !t.is_empty());
        let detail = match (field("error"), field("message")) {
            (Some(e), Some(m)) if e != m => Some(format!("{e}: {m}")),
            (Some(t), _) | (_, Some(t)) => Some(t.to_string()),
            _ => None,
        };
        if let Some(detail) = detail {
            return format!("Management API error ({status}): {}", truncate_for_error(&detail));
        }
    }
    let body = body.trim();
    if body.is_empty() { format!("Management API error ({status})") }
    else { format!("Management API error ({status}): {}", truncate_for_error(body)) }
}

#[cfg(test)]
mod tests;
