#[cfg(target_os = "windows")]
use super::windows_explorer_executable;
use super::{
    auth_dir_path_for_core, configure_background_command, core_install_dir, core_logs_dir_path,
    core_origin, current_core_tls_settings, is_hashed_management_secret_key, open_oauth_url_inner,
    path_to_string, truncate_for_error, GuiConfigFile, GuiConfigState,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    error::Error,
    fs,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        LazyLock, Mutex,
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

static REQUESTS: LazyLock<Mutex<HashMap<String, CancellationToken>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

// Reserve before sending so cancellation also works before the HTTP request starts.
#[ecpa_macros::ecpa_command]
pub(crate) fn prepare_management_request() -> Result<String, String> {
    let mut requests = REQUESTS
        .lock()
        .map_err(|_| "Request registry unavailable")?;
    if requests.len() >= 256 {
        return Err("Too many pending management requests".into());
    }
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed).to_string();
    requests.insert(id.clone(), CancellationToken::new());
    Ok(id)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn cancel_management_request(request_id: String) -> Result<(), String> {
    if let Some(token) = REQUESTS
        .lock()
        .map_err(|_| "Request registry unavailable")?
        .remove(&request_id)
    {
        token.cancel();
    }
    Ok(())
}

struct RequestCleanup(String);
impl Drop for RequestCleanup {
    fn drop(&mut self) {
        if let Ok(mut requests) = REQUESTS.lock() {
            requests.remove(&self.0);
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OAuthStartResult {
    url: String,
    state: Option<String>,
    user_code: Option<String>,
    flow: Option<String>,
    expires_in: Option<u64>,
    opened: bool,
    open_error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OAuthStatusResult {
    status: String,
    error: Option<String>,
}

#[derive(Deserialize)]
struct OAuthStartApiResponse {
    url: Option<String>,
    state: Option<String>,
    user_code: Option<String>,
    flow: Option<String>,
    expires_in: Option<u64>,
    error: Option<String>,
    #[serde(rename = "error_message")]
    error_message: Option<String>,
}

#[derive(Deserialize)]
struct OAuthStatusApiResponse {
    status: Option<String>,
    error: Option<String>,
    #[serde(rename = "error_message")]
    error_message: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManagementRequest {
    target_revision: Option<u32>,
    request_id: Option<String>,
    method: String,
    path: String,
    query: Option<HashMap<String, String>>,
    #[serde(default, deserialize_with = "deserialize_management_body")]
    body: Option<serde_json::Value>,
    #[serde(rename = "timeoutMs")]
    timeout_ms: Option<u64>,
}

fn deserialize_management_body<'de, D>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // An explicit v8 null is a JSON value, not an omitted request body.
    serde_json::Value::deserialize(deserializer).map(Some)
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
    let cancellation = if let Some(id) = &request_id {
        let token = REQUESTS
            .lock()
            .map_err(|_| "Request registry unavailable")?
            .get(id)
            .cloned()
            .ok_or("Management API request cancelled")?;
        Some((token, RequestCleanup(id.clone())))
    } else {
        None
    };
    if let Some((token, _cleanup)) = cancellation {
        tokio::select! {
            biased;
            _ = token.cancelled() => Err("Management API request cancelled".into()),
            result = operation => result,
        }
    } else {
        operation.await
    }
}

async fn management_request_inner(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    request: ManagementRequest,
) -> Result<serde_json::Value, String> {
    let method = match request.method.trim().to_ascii_uppercase().as_str() {
        "GET" => reqwest::Method::GET,
        "POST" => reqwest::Method::POST,
        "PUT" => reqwest::Method::PUT,
        "PATCH" => reqwest::Method::PATCH,
        "DELETE" => reqwest::Method::DELETE,
        _ => return Err("Unsupported management API request method".to_string()),
    };
    let path = request.path.trim();
    if path.is_empty() || path.contains("://") || path.contains("..") {
        return Err("Invalid management API path".to_string());
    }

    let mut builder = target_request(&remote, request.target_revision, &gui_config_state, method, path).await?;
    if let Some(timeout_ms) = request.timeout_ms {
        let max_timeout = if path == "/credentials/refresh" { 300_000 } else { 120_000 };
        builder = builder.timeout(Duration::from_millis(timeout_ms.clamp(1_000, max_timeout)));
    }
    if let Some(query) = request.query {
        builder = builder.query(&query);
    }
    if let Some(body) = request.body {
        builder = management_request_body(builder, path, body)?;
    }

    let response = builder
        .send()
        .await
        .map_err(|err| format_management_request_error("Management API request failed", &err))?;
    read_management_value(response).await
}

pub(crate) async fn target_request(remote: &crate::remote_cpa::RemoteCpaState, revision: Option<u32>, gui: &GuiConfigState, method: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder, String> {
    if revision.is_some() || remote.is_remote().await || remote.remote_launch {
        return remote.workspace_request(method, path, revision.ok_or("CPA target changed")?).await;
    }
    let config = gui.snapshot()?;
    Ok(management_http_client()?.request(method, management_endpoint(&config, path)?)
        .header("Authorization", management_authorization(&config)?))
}

fn management_request_body(
    builder: reqwest::RequestBuilder,
    path: &str,
    body: serde_json::Value,
) -> Result<reqwest::RequestBuilder, String> {
    if path.trim_start_matches('/') == "config.yaml" {
        let yaml = body.as_str().ok_or("YAML configuration must be text")?;
        Ok(builder
            .header("Content-Type", "application/yaml")
            .body(yaml.to_owned()))
    } else {
        Ok(builder.json(&body))
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn import_vertex_credential(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    name: String,
    data: Vec<u8>,
    location: Option<String>,
) -> Result<serde_json::Value, String> {
    let name = name.trim();
    if name.is_empty() || !name.to_ascii_lowercase().ends_with(".json") {
        return Err("Credential filename must end with .json".to_string());
    }
    let part = reqwest::multipart::Part::bytes(data)
        .file_name(name.to_owned())
        .mime_str("application/json")
        .map_err(|error| error.to_string())?;
    let mut form = reqwest::multipart::Form::new().part("file", part);
    if let Some(location) = location.filter(|value| !value.trim().is_empty()) {
        form = form.text("location", location.trim().to_owned());
    }
    let response = target_request(&remote, target_revision, &gui_config_state, reqwest::Method::POST, "oauth/import").await?
        .query(&[("provider", "vertex")])
        .multipart(form)
        .send()
        .await
        .map_err(|error| format_management_request_error("Failed to import Vertex credential", &error))?;
    read_management_value(response).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn upload_auth_file(
    target_revision: Option<u32>,
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    name: String,
    data: Vec<u8>,
) -> Result<serde_json::Value, String> {
    let name = name.trim().to_string();
    if name.is_empty() || !name.to_ascii_lowercase().ends_with(".json") {
        return Err("Credential filename must end with .json".to_string());
    }

    let builder = if target_revision.is_some() || remote.is_remote().await || remote.remote_launch {
        remote.workspace_request(reqwest::Method::POST, "credentials", target_revision.ok_or("CPA target changed")?).await?
    } else {
        let config = gui_config_state.snapshot()?;
        management_http_client()?.post(management_endpoint(&config, "credentials")?)
            .header("Authorization", management_authorization(&config)?)
    };
    let mut query = HashMap::new();
    query.insert("name".to_string(), name);
    let response = builder
        .query(&query)
        .header("Content-Type", "application/json")
        .body(data)
        .send()
        .await
        .map_err(|err| format_management_request_error("Failed to upload credential file", &err))?;
    read_management_value(response).await
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_auth_files_directory(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<(), String> {
    let config = gui_config_state.snapshot()?;
    let install_dir = core_install_dir()?;
    let auth_dir = auth_dir_path_for_core(&config.auth_dir, &install_dir)?;
    fs::create_dir_all(&auth_dir)
        .map_err(|error| format!("Failed to create credentials directory {}: {error}", path_to_string(&auth_dir)))?;
    app.host().open_path(&auth_dir)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_core_logs_directory(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<(), String> {
    let config = gui_config_state.snapshot()?;
    let install_dir = core_install_dir()?;
    let logs_dir = core_logs_dir_path(&config.auth_dir, &install_dir)?;
    fs::create_dir_all(&logs_dir)
        .map_err(|error| format!("Failed to create log directory {}: {error}", path_to_string(&logs_dir)))?;

    app.host().open_path(&logs_dir)
}

pub fn open_directory_in_file_manager(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut command = Command::new(windows_explorer_executable());
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = Command::new("xdg-open");

    command.arg(path);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_background_command(&mut command);
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Failed to open directory {}: {error}", path_to_string(path)))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn start_oauth_login(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>,
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    provider: String,
    browser: Option<String>,
    plugin_provider: Option<bool>,
) -> Result<OAuthStartResult, String> {
    if target_revision.is_none() && !remote.is_remote().await { super::network_proxy::prepare_oauth(&app).await; }
    let plugin_request = plugin_provider.unwrap_or(false);
    let provider_key = normalize_oauth_request_provider(&provider, plugin_request)?;
    let browser_preference = browser
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("default");
    let mut request = target_request(&remote, target_revision, &gui_config_state, reqwest::Method::GET, "oauth/auth-url").await?;
    request = request.query(&[("provider", provider_key.as_str())]);
    if management_oauth_uses_webui_callback(&provider_key) {
        request = request.query(&[("is_webui", "true")]);
    }
    if plugin_request {
        request = request.query(&[("browser", browser_preference)]);
        if browser_preference == "none" {
            request = request.query(&[("auto_open", "false")]);
        }
    }
    let response = request
        .send()
        .await
        .map_err(|err| format_management_request_error("Failed to request OAuth login URL", &err))?;
    let payload = read_management_json::<OAuthStartApiResponse>(response).await?;
    let mut result = normalize_oauth_start_response(payload)?;
    // A plugin that owns the login page already opened the selected browser; the
    // returned resource URL must not be opened a second time.
    let plugin_owns_flow = plugin_request
        && result.url.contains("/v0/resource/plugins/");
    if plugin_owns_flow {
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

fn normalize_oauth_start_response(payload: OAuthStartApiResponse) -> Result<OAuthStartResult, String> {
    if let Some(error) = payload
        .error
        .or(payload.error_message)
        .filter(|value| !value.trim().is_empty())
    {
        return Err(error);
    }
    let url = payload
        .url
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Kernel did not return an OAuth login URL".to_string())?;
    let state = payload
        .state
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    Ok(OAuthStartResult {
        url,
        state,
        user_code: payload
            .user_code
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        flow: payload
            .flow
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty()),
        expires_in: payload.expires_in.filter(|value| *value > 0),
        opened: false,
        open_error: None,
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_oauth_status(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    state: String,
) -> Result<OAuthStatusResult, String> {
    let state = state.trim().to_string();
    if state.is_empty() {
        return Err("OAuth state cannot be empty".to_string());
    }
    let response = target_request(&remote, target_revision, &gui_config_state, reqwest::Method::GET, "oauth/status").await?
        .query(&[("state", state)])
        .send()
        .await
        .map_err(|err| format_management_request_error("Failed to query OAuth status", &err))?;
    let payload = read_management_json::<OAuthStatusApiResponse>(response).await?;
    let status = payload
        .status
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "wait".to_string());
    Ok(OAuthStatusResult {
        status,
        error: payload
            .error
            .or(payload.error_message)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn submit_oauth_callback(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    provider: String,
    redirect_url: String,
    plugin_provider: Option<bool>,
) -> Result<(), String> {
    let redirect_url = redirect_url.trim().to_string();
    if redirect_url.is_empty() {
        return Err("Callback URL cannot be empty".to_string());
    }
    let provider_key = normalize_oauth_request_provider(&provider, plugin_provider.unwrap_or(false))?;
    let body = serde_json::json!({
        "provider": provider_key,
        "redirect_url": redirect_url,
    });
    let response = target_request(&remote, target_revision, &gui_config_state, reqwest::Method::POST, "oauth/callback").await?
        .json(&body)
        .send()
        .await
        .map_err(|err| format_management_request_error("Failed to submit OAuth callback", &err))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| format_management_request_error("Failed to read OAuth callback response", &err))?;
    if !status.is_success() {
        return Err(format_management_error(status.as_u16(), &text));
    }
    Ok(())
}

pub(crate) fn management_http_client() -> Result<reqwest::Client, String> {
    if crate::remote_cpa::AGENT_ORIGIN.try_with(|_| ()).is_ok() {
        return reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(30)).build().map_err(|error| error.to_string());
    }
    static CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
        reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .danger_accept_invalid_certs(true)
            .build()
            .map_err(|err| format_management_request_error("Failed to create management API client", &err))
    });
    CLIENT.as_ref().cloned().map_err(Clone::clone)
}

pub(crate) fn format_management_request_error(
    action: &str,
    error: &(dyn Error + 'static),
) -> String {
    let mut messages = Vec::new();
    let mut current = Some(error);

    while let Some(error) = current {
        let message = error.to_string();
        if !message.is_empty()
            && messages
                .last()
                .map(|previous| previous != &message)
                .unwrap_or(true)
        {
            messages.push(message);
        }
        current = error.source();
    }

    if messages.is_empty() {
        action.to_string()
    } else {
        format!("{action}: {}", messages.join(": "))
    }
}

pub fn management_plaintext_key(config: &GuiConfigFile) -> Result<&str, String> {
    let secret_key = config.management_secret_key.trim();
    if secret_key.is_empty() || is_hashed_management_secret_key(secret_key) {
        return Err("Management interface unavailable: no plaintext management key is available".to_string());
    }
    Ok(secret_key)
}

pub(crate) fn management_authorization(config: &GuiConfigFile) -> Result<String, String> {
    Ok(format!("Bearer {}", management_plaintext_key(config)?))
}

pub(crate) fn management_endpoint(config: &GuiConfigFile, path: &str) -> Result<String, String> {
    if config.port == 0 {
        return Err("Invalid kernel port".to_string());
    }
    let path = path.trim_start_matches('/');
    if let Ok(origin) = crate::remote_cpa::AGENT_ORIGIN.try_with(Clone::clone) { return Ok(format!("{origin}/v8/management/{path}")); }
    let origin = core_origin(
        &config.host,
        config.port,
        current_core_tls_settings()?.enabled,
    );
    Ok(format!("{origin}/v8/management/{path}"))
}

pub(crate) fn normalize_oauth_request_provider(provider: &str, plugin_provider: bool) -> Result<String, String> {
    if !plugin_provider {
        return normalize_management_oauth_provider(provider);
    }
    // Plugin provider IDs are literal backend identifiers. A plugin named grok
    // or cognition must not be redirected to the built-in xai or devin flow.
    let key = provider.trim().to_ascii_lowercase();
    if key.is_empty()
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err("Invalid OAuth provider".to_string());
    }
    Ok(key)
}

fn normalize_management_oauth_provider(provider: &str) -> Result<String, String> {
    let key = provider.trim().to_ascii_lowercase().replace('_', "-");
    let key = match key.as_str() {
        "claude" | "anthropic" => "claude".to_string(),
        "anti-gravity" => "antigravity".to_string(),
        "cognition" => "devin".to_string(),
        "muse" => "meta".to_string(),
        "github-copilot" => "copilot".to_string(),
        "grok" | "x-ai" | "x.ai" => "xai".to_string(),
        other => other.to_string(),
    };
    if key.is_empty()
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err("Invalid OAuth provider".to_string());
    }
    Ok(key)
}

fn management_oauth_uses_webui_callback(provider_key: &str) -> bool {
    matches!(provider_key, "codex" | "claude" | "antigravity" | "xai" | "devin")
}

async fn read_management_json<T>(response: reqwest::Response) -> Result<T, String>
where
    T: for<'de> Deserialize<'de>,
{
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| format_management_request_error("Failed to read management API response", &err))?;
    if !status.is_success() {
        return Err(format_management_error(status.as_u16(), &text));
    }
    if text.trim().is_empty() {
        return Err("Management API returned an empty response".to_string());
    }
    serde_json::from_str::<T>(&text).map_err(|err| {
        format!(
            "Failed to parse management API response: {err}; body={}",
            truncate_for_error(&text)
        )
    })
}

pub(crate) async fn read_management_value(
    response: reqwest::Response,
) -> Result<serde_json::Value, String> {
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| format_management_request_error("Failed to read management API response", &err))?;
    if !status.is_success() {
        return Err(format_management_error(status.as_u16(), &text));
    }
    if text.trim().is_empty() {
        return Ok(serde_json::Value::Null);
    }
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(value) => Ok(value),
        Err(_) => Ok(serde_json::Value::String(text)),
    }
}

pub(crate) async fn read_management_text(response: reqwest::Response) -> Result<String, String> {
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| format_management_request_error("Failed to read management API response", &err))?;
    if !status.is_success() {
        return Err(format_management_error(status.as_u16(), &text));
    }
    Ok(text)
}

fn format_management_error(status: u16, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let field = |key| {
            value.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        };
        let error = field("error");
        let message = field("message");
        let detail = match (error, message) {
            (Some(error), Some(message)) if error != message => Some(format!("{error}: {message}")),
            (Some(text), _) | (_, Some(text)) => Some(text.to_string()),
            _ => None,
        };
        if let Some(detail) = detail {
            return format!(
                "Management API error ({status}): {}",
                truncate_for_error(&detail)
            );
        }
    }
    let body = body.trim();
    if body.is_empty() {
        format!("Management API error ({status})")
    } else {
        format!("Management API error ({status}): {}", truncate_for_error(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[tokio::test]
    async fn cancellation_drops_stalled_requests_and_preserves_other_requests() {
        let id = prepare_management_request().unwrap();
        let other = prepare_management_request().unwrap();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (dropped, done) = tokio::sync::oneshot::channel();
        struct DropNotice(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for DropNotice {
            fn drop(&mut self) {
                let _ = self.0.take().unwrap().send(());
            }
        }
        let task_id = id.clone();
        let task = tokio::spawn(async move {
            cancellable_management_request(Some(task_id), async move {
                let _notice = DropNotice(Some(dropped));
                let _ = started.send(());
                std::future::pending().await
            })
            .await
        });
        ready.await.unwrap();
        cancel_management_request(id.clone()).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.unwrap_err(), "Management API request cancelled");
        done.await.unwrap();
        assert!(!REQUESTS.lock().unwrap().contains_key(&id));
        assert!(REQUESTS.lock().unwrap().contains_key(&other));
        // Normal errors also release reservations.
        assert!(cancellable_management_request(Some(other.clone()), async {
            Err("offline".into())
        })
        .await
        .is_err());
        assert!(!REQUESTS.lock().unwrap().contains_key(&other));
    }

    #[tokio::test]
    async fn cancellation_before_dispatch_never_polls_the_http_operation() {
        let id = prepare_management_request().unwrap();
        cancel_management_request(id.clone()).unwrap();
        cancel_management_request(id.clone()).unwrap();
        let result = cancellable_management_request(Some(id), async {
            panic!("cancelled HTTP request must not be sent");
        })
        .await;
        assert_eq!(result.unwrap_err(), "Management API request cancelled");
    }

    #[test]
    fn v8_yaml_body_is_raw_text_and_config_values_remain_json() {
        let client = reqwest::Client::new();
        let yaml = "config-version: 8\naccess: {api-keys: [test-client]}\n";
        let request = management_request_body(
            client.put("http://127.0.0.1/v8/management/config.yaml"),
            "/config.yaml",
            serde_json::json!(yaml),
        )
        .unwrap()
        .build()
        .unwrap();
        assert_eq!(request.headers()["Content-Type"], "application/yaml");
        assert_eq!(request.body().unwrap().as_bytes().unwrap(), yaml.as_bytes());

        for value in [
            serde_json::Value::Null,
            serde_json::json!(false),
            serde_json::json!(0),
            serde_json::json!([]),
            serde_json::json!({}),
            serde_json::json!("direct"),
        ] {
            let request = management_request_body(
                client.put("http://127.0.0.1/v8/management/config/requests/proxy-url"),
                "/config/requests/proxy-url",
                value.clone(),
            )
            .unwrap()
            .build()
            .unwrap();
            assert_eq!(request.headers()["Content-Type"], "application/json");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(request.body().unwrap().as_bytes().unwrap()).unwrap(),
                value,
            );
        }
        assert!(management_request_body(
            client.put("http://127.0.0.1/v8/management/config.yaml"),
            "/config.yaml",
            serde_json::json!({}),
        )
        .is_err());
    }

    #[test]
    fn v8_requests_distinguish_explicit_null_from_an_absent_body() {
        let absent: ManagementRequest = serde_json::from_value(serde_json::json!({
            "method": "GET", "path": "/config",
        }))
        .unwrap();
        let explicit: ManagementRequest = serde_json::from_value(serde_json::json!({
            "method": "PUT", "path": "/config/requests/payload", "body": null,
        }))
        .unwrap();
        assert!(absent.body.is_none());
        assert_eq!(explicit.body, Some(serde_json::Value::Null));
    }

    #[test]
    fn plugin_oauth_preserves_literal_provider_ids_without_builtin_aliases() {
        for provider in [
            "grok",
            "cognition",
            "anti-gravity",
            "anthropic",
            "custom-sso",
        ] {
            assert_eq!(
                normalize_oauth_request_provider(provider, true).unwrap(),
                provider
            );
        }
        assert_eq!(
            normalize_oauth_request_provider(" Custom-SSO ", true).unwrap(),
            "custom-sso"
        );
        for provider in ["", "custom_sso", "custom/sso", "custom.sso", "custom sso"] {
            assert!(normalize_oauth_request_provider(provider, true).is_err());
        }
    }

    #[test]
    fn builtin_oauth_retains_aliases_when_plugin_provider_is_not_requested() {
        for (provider, expected) in [
            ("grok", "xai"),
            ("cognition", "devin"),
            ("anti-gravity", "antigravity"),
            ("anthropic", "claude"),
            ("custom_sso", "custom-sso"),
        ] {
            assert_eq!(
                normalize_oauth_request_provider(provider, false).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn management_errors_include_v8_validation_details() {
        assert_eq!(
            format_management_error(400, r#"{"error":"invalid_config","message":"field name not found in type config.CodexKey"}"#),
            "Management API error (400): invalid_config: field name not found in type config.CodexKey"
        );
        for body in [
            r#"{"error":"not_found"}"#,
            r#"{"error":"not_found","message":"not_found"}"#,
        ] {
            assert_eq!(
                format_management_error(404, body),
                "Management API error (404): not_found"
            );
        }
        assert_eq!(
            format_management_error(400, r#"{"error":" ","message":"validation failed"}"#),
            "Management API error (400): validation failed"
        );
        assert_eq!(
            format_management_error(502, "gateway unavailable"),
            "Management API error (502): gateway unavailable"
        );
        assert_eq!(format_management_error(500, ""), "Management API error (500)");
    }

    #[test]
    fn devin_oauth_uses_the_management_callback_flow() {
        for provider in ["Devin", " cognition "] {
            let key = normalize_management_oauth_provider(provider).unwrap();
            assert_eq!(key, "devin");
            assert!(management_oauth_uses_webui_callback(&key));
        }
    }

    #[test]
    fn meta_oauth_uses_the_device_flow() {
        for provider in ["Meta", " muse "] {
            let key = normalize_management_oauth_provider(provider).unwrap();
            assert_eq!(key, "meta");
            assert!(!management_oauth_uses_webui_callback(&key));
        }
    }

    #[test]
    fn copilot_oauth_uses_the_device_flow() {
        for provider in ["Copilot", " github-copilot ", "github_copilot"] {
            let key = normalize_management_oauth_provider(provider).unwrap();
            assert_eq!(key, "copilot");
            assert!(!management_oauth_uses_webui_callback(&key));
        }
    }

    #[test]
    fn oauth_start_preserves_device_authorization_fields_for_the_frontend() {
        let payload = serde_json::from_value::<OAuthStartApiResponse>(serde_json::json!({
            "status": "ok",
            "url": " https://auth.meta.com/device ",
            "state": " meta-device-state ",
            "user_code": " ABCD-EFGH ",
            "flow": "device",
            "expires_in": 900,
        }))
        .unwrap();
        let result = normalize_oauth_start_response(payload).unwrap();
        let value = serde_json::to_value(result).unwrap();

        assert_eq!(value["url"], "https://auth.meta.com/device");
        assert_eq!(value["state"], "meta-device-state");
        assert_eq!(value["userCode"], "ABCD-EFGH");
        assert_eq!(value["flow"], "device");
        assert_eq!(value["expiresIn"], 900);
        assert_eq!(value["opened"], false);
        assert!(value["openError"].is_null());
    }

    #[test]
    fn oauth_start_keeps_device_metadata_optional_for_existing_providers() {
        for extra in [serde_json::json!({}), serde_json::json!({
            "user_code": " ", "flow": " ", "expires_in": 0,
        })] {
            let mut payload = serde_json::json!({
                "url": "https://example.com/oauth",
                "state": "oauth-state",
            });
            payload
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let result = normalize_oauth_start_response(
                serde_json::from_value::<OAuthStartApiResponse>(payload).unwrap(),
            )
            .unwrap();

            assert!(result.user_code.is_none());
            assert!(result.flow.is_none());
            assert!(result.expires_in.is_none());
        }
    }

    #[test]
    fn core_logs_follow_the_default_auth_directory() {
        let base_dir = PathBuf::from("test-base");
        let install_dir = base_dir.join("cpa-core");

        assert_eq!(
            core_logs_dir_path("../oauth", &install_dir).unwrap(),
            base_dir.join("oauth").join("logs")
        );
    }

    #[test]
    fn core_logs_follow_a_custom_auth_directory() {
        let install_dir = PathBuf::from("test-base").join("cpa-core");
        let auth_dir = PathBuf::from("custom-auth");

        assert_eq!(
            core_logs_dir_path(auth_dir.to_str().unwrap(), &install_dir).unwrap(),
            install_dir.join(auth_dir).join("logs")
        );
    }
}
