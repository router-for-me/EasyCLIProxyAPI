pub(super) mod responses;

use super::agent::{Identity, Protocol};
use super::request_pool::{acquire_request, AdmissionError, PoolSettings};
#[cfg(test)]
use super::request_pool::RoutingStrategy;
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use http_body_util::{BodyExt, Full, Limited, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::collections::BTreeSet;
use std::convert::Infallible;
use tokio_util::sync::CancellationToken;

const PROVIDER: &str = "ecpa-antigravity-acp";
pub(super) const MAX_BODY: usize = 1024 * 1024;
const MAX_REQUEST_BODY: usize = 16 * 1024 * 1024;
#[cfg(test)]
static COMPACTION_DETECTIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub(super) const IMAGE_UNSUPPORTED: &str = "The connected ACP CLI does not advertise image input; remove the image or use an image-capable CLI";
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

type Body = http_body_util::combinators::UnsyncBoxBody<Bytes, Infallible>;
pub(super) type SpawnClient = fn(&Path, &Path, &str) -> Result<rpc::Client, String>;

pub(super) fn has_images(prompt: &[PromptBlock]) -> bool {
    prompt.iter().any(|b| matches!(b, PromptBlock::Image { .. }))
}

pub(super) fn is_valid_tool_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PromptProfile {
    #[default]
    Append,
    FirstTurnContext,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    enabled: bool,
    port: u16,
    #[serde(flatten)]
    pool: PoolSettings,
}

pub(super) struct Runtime {
    stop: CancellationToken,
    url: String,
    key: String,
    config: PathBuf,
}

impl Drop for Runtime {
    fn drop(&mut self) { self.stop.cancel(); }
}

struct CancelOnDrop(Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) { self.0.store(true, Ordering::Release); }
}

fn settings_path(profile: &Path) -> PathBuf { profile.join("bridge.json") }

fn read_settings(profile: &Path) -> Result<Settings, String> {
    match std::fs::read(settings_path(profile)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("Invalid ACP bridge settings: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(e) => Err(format!("Failed to read ACP bridge settings: {e}")),
    }
}

pub(super) fn read_status(profile: &Path) -> Result<(bool, PoolSettings), String> {
    let settings = read_settings(profile)?;
    let pool = if settings.pool.validate().is_ok() { settings.pool } else { PoolSettings::default() };
    Ok((settings.enabled, pool))
}

#[cfg(test)]
pub(super) fn upstream_enabled(profile: &Path) -> Result<bool, String> { Ok(read_settings(profile)?.enabled) }

pub(super) fn save_pool_settings(profile: &Path, pool: &PoolSettings) -> Result<(), String> {
    pool.validate()?;
    let mut settings = read_settings(profile)?;
    settings.pool = pool.clone();
    save_settings(profile, &settings)
}

fn save_settings(profile: &Path, settings: &Settings) -> Result<(), String> {
    prepare_profile(profile)?;
    save_private_file(&settings_path(profile), &serde_json::to_vec(settings).map_err(|e| e.to_string())?)
}

fn save_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    write_atomic_private(path, &PathBuf::from(tmp), content, false, true, Some("Failed to save ACP configuration"))
}

fn bridge_key(profile: &Path) -> Result<String, String> {
    let path = profile.join("bridge-key.txt");
    match std::fs::read_to_string(&path) {
        Ok(k) if k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(k),
        Ok(_) => Err("Invalid ACP internal bridge key".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let key = random_hex::<32>()?;
            ecpa_core::write_codex_private_file(&path, key.as_bytes())?;
            Ok(key)
        }
        Err(e) => Err(format!("Failed to read ACP internal bridge key: {e}")),
    }
}

fn provider_entry(url: &str, key: &str, models: &[AcpModel], v8: bool) -> Result<serde_norway::Value, String> {
    let mut provider = json!({
        "name": PROVIDER, "base-url": url, "disabled": models.is_empty(),
        "models": models.iter().map(|m| json!({"name":format!("acp/{}", m.id)})).collect::<Vec<_>>()
    });
    provider[if v8 { "keys" } else { "api-key-entries" }] = json!([{"api-key":key,"proxy-url":"direct"}]);
    serde_norway::to_value(provider).map_err(|e| e.to_string())
}

fn is_acp_provider(value: &serde_norway::Value) -> bool {
    value.get("name").and_then(serde_norway::Value::as_str) == Some(PROVIDER)
}

fn merge_provider_entry(
    existing: &serde_norway::Value,
    mut entry: serde_norway::Value,
    v8: bool,
) -> serde_norway::Value {
    let (Some(old), Some(new)) = (existing.as_mapping(), entry.as_mapping_mut()) else {
        return entry;
    };
    let (key_field, other_key_field) = if v8 {
        ("keys", "api-key-entries")
    } else {
        ("api-key-entries", "keys")
    };
    let mut merged = old.clone();
    merged.remove(serde_norway::Value::String(other_key_field.into()));
    merged.remove(serde_norway::Value::String("proxy-url".into()));
    if let Some(old_key) = old
        .get(key_field)
        .or_else(|| old.get(other_key_field))
        .and_then(serde_norway::Value::as_sequence)
        .and_then(|keys| keys.first())
        .and_then(serde_norway::Value::as_mapping)
    {
        if let Some(new_key) = new
            .get_mut(key_field)
            .and_then(serde_norway::Value::as_sequence_mut)
            .and_then(|keys| keys.first_mut())
            .and_then(serde_norway::Value::as_mapping_mut)
        {
            let mut merged_key = old_key.clone();
            for (k, v) in new_key.iter() {
                merged_key.insert(k.clone(), v.clone());
            }
            *new_key = merged_key;
        }
    }
    for (k, v) in new.iter() {
        merged.insert(k.clone(), v.clone());
    }
    serde_norway::Value::Mapping(merged)
}

fn patch_provider(doc: &mut serde_norway::Value, entry: Option<serde_norway::Value>) -> Result<bool, String> {
    if entry.is_none() {
        let mut changed = false;
        for path in [&["openai-compatibility"][..], &["api-keys", "openai-compatibility"][..]] {
            changed |= patch_provider_at(doc, path, None, false)?;
        }
        return Ok(changed);
    }
    let v8 = ecpa_core::core_config_uses_v8(doc);
    let path: &[&str] = if v8 { &["api-keys", "openai-compatibility"] } else { &["openai-compatibility"] };
    patch_provider_at(doc, path, entry, v8)
}

fn patch_provider_at(
    doc: &mut serde_norway::Value,
    path: &[&str],
    entry: Option<serde_norway::Value>,
    v8: bool,
) -> Result<bool, String> {
    let current = path.iter().try_fold(&*doc, |node, k| node.get(*k));
    let mut providers = match current {
        None | Some(serde_norway::Value::Null) => Vec::new(),
        Some(serde_norway::Value::Sequence(p)) => p.clone(),
        _ => return Err("OpenAI-compatible provider configuration must be a list".into()),
    };
    if let Some(entry) = entry {
        if let Some(idx) = providers.iter().position(is_acp_provider) {
            providers[idx] = merge_provider_entry(&providers[idx], entry, v8);
            let mut seen = false;
            providers.retain(|p| {
                if !is_acp_provider(p) {
                    return true;
                }
                if !seen {
                    seen = true;
                    return true;
                }
                false
            });
        } else {
            providers.push(entry);
        }
    } else {
        let prev_len = providers.len();
        providers.retain(|p| !is_acp_provider(p));
        if providers.len() == prev_len {
            return Ok(false);
        }
    }
    ecpa_core::set_core_yaml_path_value(doc, path, serde_norway::Value::Sequence(providers))
}

fn disable_provider_in_doc(doc: &mut serde_norway::Value) -> Result<bool, String> {
    let mut changed = false;
    for path in [&["openai-compatibility"][..], &["api-keys", "openai-compatibility"][..]] {
        let current = path.iter().try_fold(&*doc, |node, k| node.get(*k));
        let mut providers = match current {
            None | Some(serde_norway::Value::Null) => continue,
            Some(serde_norway::Value::Sequence(p)) => p.clone(),
            _ => return Err("OpenAI-compatible provider configuration must be a list".into()),
        };
        if !providers.iter().any(is_acp_provider) {
            continue;
        }
        for provider in &mut providers {
            if !is_acp_provider(provider) {
                continue;
            }
            if let Some(map) = provider.as_mapping_mut() {
                map.insert(serde_norway::Value::String("disabled".into()), serde_norway::Value::Bool(true));
                map.insert(serde_norway::Value::String("models".into()), serde_norway::Value::Sequence(Vec::new()));
            }
        }
        changed |= ecpa_core::set_core_yaml_path_value(doc, path, serde_norway::Value::Sequence(providers))?;
    }
    Ok(changed)
}

fn disable_provider() -> Result<(), String> {
    disable_provider_at(&ecpa_core::core_install_dir()?.join(ecpa_core::CORE_CONFIG_FILE))
}

fn disable_provider_at(config: &Path) -> Result<(), String> {
    let _guard = ecpa_core::lock_core_config_file()?;
    let content = match std::fs::read_to_string(config) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Failed to read ACP provider configuration: {e}")),
    };
    if let Some(updated) = ecpa_core::patch_core_yaml_document(&content, disable_provider_in_doc)? {
        save_private_file(config, updated.as_bytes())?;
    }
    Ok(())
}

fn register_at(config: &Path, url: Option<&str>, key: &str, models: &[AcpModel]) -> Result<(), String> {
    let _guard = ecpa_core::lock_core_config_file()?;
    let content = match std::fs::read_to_string(config) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && url.is_none() => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err("Start the CPA kernel once to generate its configuration before enabling ACP API access".into());
        }
        Err(e) => return Err(format!("Failed to read ACP provider configuration: {e}")),
    };
    if let Some(updated) = ecpa_core::patch_core_yaml_document(&content, |doc| {
        let entry = url.map(|u| provider_entry(u, key, models, ecpa_core::core_config_uses_v8(doc))).transpose()?;
        patch_provider(doc, entry)
    })? {
        save_private_file(config, updated.as_bytes())?;
    }
    Ok(())
}

fn apply_pool_config(state: &AcpState, pool: &PoolSettings) {
    if state.request_pool.set_settings(pool.clone()) { state.bump_models_generation(); }
    state.agents.set_max_live(pool.max_live_sessions);
}

fn set_pool_root(state: &AcpState, root: Option<PathBuf>) -> Result<(), String> {
    state.request_pool.set_root(root)?;
    state.bump_models_generation();
    Ok(())
}

pub(crate) async fn set_acp_upstream_enabled(app: ecpa_core::runtime::AppHandle, enabled: bool) -> Result<AcpStatus, String> {
    let profile = profile(&ecpa_core::core_base_dir()?);
    let config = ecpa_core::core_install_dir()?.join(ecpa_core::CORE_CONFIG_FILE);
    set_enabled(&app, &profile, &config, enabled, false).await?;
    get_acp_status(app.clone(), app.state::<AcpState>())
}

async fn set_enabled(
    app: &ecpa_core::runtime::AppHandle, profile: &Path, config: &Path, enabled: bool, restoring: bool,
) -> Result<AcpStatus, String> {
    let state = app.state::<AcpState>();
    let _transition = state.bridge_transition.lock().await;
    let _guard = begin(app, "upstream")?;
    let settings = read_settings(profile)?;
    if restoring && !settings.enabled {
        drop(_guard);
        return state.snapshot();
    }
    if !enabled {
        {
            let mut runtime = state.bridge.lock().map_err(|_| "ACP bridge state unavailable")?;
            let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
            if settings.enabled || !settings_path(profile).is_file() {
                let mut updated = settings.clone();
                updated.enabled = false;
                save_settings(profile, &updated)?;
            }
            status.upstream_enabled = false;
            status.upstream_url = None;
            runtime.take();
            set_pool_root(state.inner(), None)?;
            state.request_pool.cancel();
            state.agents.clear();
        }
        register_at(config, None, "", &[]).map_err(|e| format!("ACP API access is off, but provider cleanup failed: {e}"))?;
    } else {
        apply_pool_config(state.inner(), &settings.pool);
        state.request_pool.mark_running();
        set_pool_root(state.inner(), settings.pool.account_pool.then(|| profile.to_path_buf()))?;
        let (_, authenticated, _) = state.bridge_gate()?;
        let models = state.aggregated_models();
        let ready = !models.is_empty() && if settings.pool.account_pool { state.has_ready_pool_account() } else { authenticated };
        if !ready {
            set_pool_root(state.inner(), None)?;
            return Err("Connect ACP and load available models first".into());
        }
        let existing = state.bridge.lock().map_err(|_| "ACP bridge state unavailable")?.as_ref().map(|r| (r.url.clone(), r.key.clone()));
        if let Some((url, key)) = existing {
            register_at(config, Some(&url), &key, &models)?;
        } else {
            prepare_profile(profile)?;
            let listener = match tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, settings.port)).await {
                Ok(l) => l,
                Err(_) if settings.port != 0 => tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?,
                Err(e) => return Err(format!("Failed to start ACP bridge: {e}")),
            };
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let (url, key, stop) = (format!("http://127.0.0.1:{port}/v1"), bridge_key(profile)?, CancellationToken::new());
            let runtime = Runtime { stop: stop.clone(), url: url.clone(), key: key.clone(), config: config.into() };
            register_at(config, Some(&url), &key, &models)?;
            let mut updated = settings.clone();
            updated.enabled = true;
            updated.port = port;
            if let Err(error) = save_settings(profile, &updated) {
                let rollback = if restoring {
                    disable_provider_at(config).err()
                } else {
                    register_at(config, None, "", &[]).err()
                };
                return Err(format!("{error}{}", rollback.map(|e| format!("; rollback failed: {e}")).unwrap_or_default()));
            }
            *state.bridge.lock().map_err(|_| "ACP bridge state unavailable")? = Some(runtime);
            {
                let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
                status.upstream_enabled = true;
                status.upstream_url = Some(url);
            }
            ecpa_core::runtime::async_runtime::spawn(serve(app.clone(), listener, key, stop, settings.pool.prompt_profile, rpc::Client::spawn));
        }
    }
    drop(_guard);
    let _ = app.emit(ecpa_core::CONFIG_FILES_CHANGED_EVENT, ());
    state.snapshot()
}

fn is_external_dispatch(app: &ecpa_core::runtime::AppHandle) -> bool {
    app.try_state::<ecpa_core::remote_cpa::RemoteCpaState>().is_some_and(|r| r.uses_external_dispatch())
}

pub async fn restore(app: ecpa_core::runtime::AppHandle) {
    if is_external_dispatch(&app) { return; }
    let result: Result<(), String> = async {
        let profile = profile(&ecpa_core::core_base_dir()?);
        let settings = read_settings(&profile)?;
        apply_pool_config(app.state::<AcpState>().inner(), &settings.pool);
        restore_if_enabled(&profile, || async {
            if is_external_dispatch(&app) { return Ok(()); }
            if let Err(error) = super::acp_connect(app.clone(), false).await {
                if is_external_dispatch(&app) { return Ok(()); }
                if settings.pool.account_pool {
                    let _ = super::verify_all_acp_accounts(app.clone()).await;
                    if is_external_dispatch(&app) { return Ok(()); }
                    if !app.state::<AcpState>().has_ready_pool_account() {
                        disable_provider()?;
                        return Err(error);
                    }
                } else {
                    disable_provider()?;
                    return Err(error);
                }
            }
            if is_external_dispatch(&app) { return Ok(()); }
            let config = ecpa_core::core_install_dir()?.join(ecpa_core::CORE_CONFIG_FILE);
            set_enabled(&app, &profile, &config, true, true).await?;
            if settings.pool.account_pool { spawn_secondary_warmup(app.clone(), profile.clone()); }
            Ok(())
        }).await
    }.await;
    if let Err(error) = result {
        if !is_external_dispatch(&app) { record_error(app.state::<AcpState>().inner(), &error); }
    }
}

fn spawn_secondary_warmup(app: ecpa_core::runtime::AppHandle, root: PathBuf) {
    ecpa_core::runtime::async_runtime::spawn(async move {
        if is_external_dispatch(&app) { return; }
        let Ok(home) = app.path().home_dir() else { return };
        let Some(executable) = app.state::<AcpState>().cached_cli(&app, &home, true) else { return };
        let Ok(registry) = accounts::read_cached(&root) else { return };
        let Ok(global_proxy) = app.state::<ecpa_core::GuiConfigState>().snapshot().map(|c| c.proxy_url) else { return };
        let targets: Vec<_> = registry.accounts.iter().filter(|a| a.enabled && a.saved && a.id != registry.active).cloned().collect();
        if !targets.is_empty()
            && super::verify_accounts_batch(&app, &root, &executable, &global_proxy, targets, Arc::new(AtomicBool::new(false))).await.is_ok()
            && !is_external_dispatch(&app)
        {
            let _ = sync_models(app.state::<AcpState>().inner());
        }
    });
}

async fn restore_if_enabled<F: std::future::Future<Output = Result<(), String>>>(
    profile: &Path, restore: impl FnOnce() -> F,
) -> Result<(), String> {
    if read_settings(profile)?.enabled { restore().await?; }
    Ok(())
}

pub(super) fn sync_models(state: &AcpState) -> Result<(), String> {
    let models = state.aggregated_models();
    let runtime = state.bridge.lock().map_err(|_| "ACP bridge state unavailable")?;
    if let Some(rt) = runtime.as_ref() { register_at(&rt.config, Some(&rt.url), &rt.key, &models)?; }
    Ok(())
}

async fn serve(
    app: ecpa_core::runtime::AppHandle, listener: tokio::net::TcpListener, key: String,
    stop: CancellationToken, policy: PromptProfile, spawn: SpawnClient,
) {
    {
        let state = app.state::<AcpState>();
        state.request_pool.mark_running();
        if policy != PromptProfile::Append {
            let mut s = state.request_pool.settings();
            s.prompt_profile = policy;
            state.request_pool.set_settings(s);
        }
    }
    let key = Arc::new(key);
    loop {
        let accepted = tokio::select! { _ = stop.cancelled() => break, r = listener.accept() => r };
        let (socket, _) = match accepted {
            Ok(c) => c,
            Err(error) => {
                eprintln!("ACP bridge accept failed; retrying: {error}");
                tokio::select! { _ = stop.cancelled() => break, _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
                continue;
            }
        };
        let (app, key, stop) = (app.clone(), key.clone(), stop.clone());
        ecpa_core::runtime::async_runtime::spawn(async move {
            let svc = hyper::service::service_fn(move |req| handle(app.clone(), req, key.clone(), spawn));
            tokio::select! {
                _ = stop.cancelled() => {},
                _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(socket), svc) => {},
            }
        });
    }
}

fn response(status: StatusCode, value: Value) -> Response<Body> {
    Response::builder().status(status).header("content-type", "application/json")
        .body(Full::new(Bytes::from(value.to_string())).boxed_unsync()).unwrap()
}

fn error(status: StatusCode, message: impl AsRef<str>) -> Response<Body> {
    response(status, json!({"error":{"message":message.as_ref(),"type":"invalid_request_error"}}))
}

#[derive(Clone)]
pub(super) struct Completion {
    pub policy: PromptProfile,
    pub model: String,
    pub alias: String,
    pub prompt: Vec<PromptBlock>,
    pub system: String,
    pub instructions_bytes: usize,
    pub stream: bool,
    pub ignored_parameters: Vec<&'static str>,
    pub tools: Vec<Value>,
    pub messages: Vec<Value>,
    pub results: Vec<Value>,
}

fn is_claude_text_only_compaction(messages: &[Value]) -> bool {
    fn text(m: &Value) -> Option<String> {
        match m.get("content")? {
            Value::String(v) => Some(v.clone()),
            Value::Array(parts) => parts.iter().try_fold(String::new(), |mut out, p| {
                if p["type"] == "text" { out.push_str(p["text"].as_str()?); }
                Some(out)
            }),
            _ => None,
        }
    }
    let mut recent = messages.iter().rev();
    let Some(last_text) = recent.next().filter(|m| m["role"] == "user").and_then(text) else { return false };
    let is_inst = |v: &str| {
        v.contains("CRITICAL: Respond with TEXT ONLY")
            && v.contains("Do NOT call any tools")
            && v.contains("Your task is to create a detailed summary of the conversation so far")
            && v.contains("Please provide your summary based on the conversation so far")
    };
    is_inst(&last_text)
        || (last_text.trim_start().starts_with("<system-reminder>")
            && recent.next().filter(|m| m["role"] == "user").and_then(text).is_some_and(|v| is_inst(&v)))
}

pub(super) struct Output {
    pub text: String,
    pub calls: Vec<Value>,
}

impl Output {
    pub fn finish(&self) -> &'static str { if self.calls.is_empty() { "stop" } else { "tool_calls" } }

    pub fn message(&self) -> Value {
        let content = if self.text.is_empty() && !self.calls.is_empty() { Value::Null } else { json!(self.text) };
        let mut msg = json!({"role":"assistant","content":content});
        if !self.calls.is_empty() { msg["tool_calls"] = json!(self.calls); }
        msg
    }
}

struct CompletionStream {
    sender: tokio::sync::mpsc::Sender<Result<String, RunError>>,
    cancel: Arc<AtomicBool>,
    id: String,
    model: String,
    created: u64,
    started: bool,
    native: bool,
    previous: Option<String>,
    sequence: u64,
    text_started: bool,
}

impl CompletionStream {
    fn send(&self, frame: Result<String, RunError>) -> Result<(), String> {
        self.send_with_stall_limit(frame, Duration::from_secs(30))
    }

    fn send_with_stall_limit(&self, mut frame: Result<String, RunError>, limit: Duration) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) {
            return Err("ACP API client disconnected or request cancelled".into());
        }
        match self.sender.try_send(frame) {
            Ok(()) => return Ok(()),
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                self.cancel.store(true, Ordering::Release);
                return Err("ACP API client disconnected".into());
            }
            Err(tokio::sync::mpsc::error::TrySendError::Full(pending)) => frame = pending,
        }
        let deadline = Instant::now() + limit;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            return handle.block_on(async {
                loop {
                    if self.cancel.load(Ordering::Acquire) {
                        return Err("ACP API client disconnected or request cancelled".into());
                    }
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        self.cancel.store(true, Ordering::Release);
                        return Err("ACP client stopped reading the response stream".into());
                    }
                    match tokio::time::timeout(rem.min(Duration::from_millis(25)), self.sender.reserve()).await {
                        Ok(Ok(permit)) => { permit.send(frame); return Ok(()); }
                        Ok(Err(_)) => { self.cancel.store(true, Ordering::Release); return Err("ACP API client disconnected".into()); }
                        Err(_) => continue,
                    }
                }
            });
        }
        loop {
            if self.cancel.load(Ordering::Acquire) {
                return Err("ACP API client disconnected or request cancelled".into());
            }
            match self.sender.try_send(frame) {
                Ok(()) => return Ok(()),
                Err(tokio::sync::mpsc::error::TrySendError::Full(p)) if Instant::now() < deadline => {
                    frame = p;
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                    self.cancel.store(true, Ordering::Release);
                    return Err("ACP client stopped reading the response stream".into());
                }
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                    self.cancel.store(true, Ordering::Release);
                    return Err("ACP API client disconnected".into());
                }
            }
        }
    }

    fn chunk(&self, delta: Value, finish: Option<&str>) -> Result<(), String> {
        let v = json!({"id":self.id,"object":"chat.completion.chunk","created":self.created,"model":self.model,"choices":[{"index":0,"delta":delta,"finish_reason":finish,"logprobs":null}]});
        self.send(Ok(format!("data: {v}\n\n")))
    }

    fn event(&mut self, kind: &str, mut data: Value) -> Result<(), String> {
        self.sequence += 1;
        data["type"] = json!(kind);
        data["sequence_number"] = json!(self.sequence);
        self.send(Ok(format!("event: {kind}\ndata: {data}\n\n")))
    }

    fn response_start(&mut self) -> Result<(), String> {
        if !self.started {
            let v = responses::envelope(&self.id, &self.model, self.created, self.previous.as_deref(), None);
            self.event("response.created", json!({"response":v}))?;
            self.event("response.in_progress", json!({"response":v}))?;
            self.started = true;
        }
        Ok(())
    }

    fn text(&mut self, part: &str) -> Result<(), String> {
        if part.is_empty() { return Ok(()); }
        if !self.native { return self.delta(json!({"content":part})); }
        self.response_start()?;
        let item = responses::text_item(&self.id, None);
        if !self.text_started {
            self.event("response.output_item.added", json!({"output_index":0,"item":item}))?;
            self.event("response.content_part.added", json!({"item_id":item["id"],"output_index":0,"content_index":0,"part":responses::text_part("")}))?;
            self.text_started = true;
        }
        self.event("response.output_text.delta", json!({"item_id":item["id"],"output_index":0,"content_index":0,"delta":part,"logprobs":[]}))
    }

    fn delta(&mut self, delta: Value) -> Result<(), String> {
        if !self.started {
            self.chunk(json!({"role":"assistant","content":""}), None)?;
            self.started = true;
        }
        self.chunk(delta, None)
    }

    fn finish(&mut self, output: &Output) -> Result<(), String> {
        if self.native {
            self.response_start()?;
            let res = responses::envelope(&self.id, &self.model, self.created, self.previous.as_deref(), Some(output));
            for (index, item) in res["output"].as_array().unwrap().iter().enumerate() {
                if item["type"] == "message" {
                    self.event("response.output_text.done", json!({"item_id":item["id"],"output_index":index,"content_index":0,"text":output.text,"logprobs":[]}))?;
                    self.event("response.content_part.done", json!({"item_id":item["id"],"output_index":index,"content_index":0,"part":item["content"][0]}))?;
                } else {
                    let mut added = item.clone();
                    added["status"] = json!("in_progress");
                    added["arguments"] = json!("");
                    self.event("response.output_item.added", json!({"output_index":index,"item":added}))?;
                    self.event("response.function_call_arguments.delta", json!({"item_id":item["id"],"output_index":index,"delta":item["arguments"]}))?;
                    self.event("response.function_call_arguments.done", json!({"item_id":item["id"],"output_index":index,"arguments":item["arguments"],"name":item["name"]}))?;
                }
                self.event("response.output_item.done", json!({"output_index":index,"item":item}))?;
            }
            return self.event("response.completed", json!({"response":res}));
        }
        if !self.started { self.delta(json!({"content":""}))?; }
        self.chunk(json!({}), Some(output.finish()))?;
        self.send(Ok("data: [DONE]\n\n".into()))
    }
}

#[derive(Debug)]
pub(super) enum RunError {
    InvalidRequest(String),
    Upstream(String),
    PermissionDeniedByBridge(String),
    Rejected(rpc::Rejection),
}

impl From<String> for RunError { fn from(e: String) -> Self { Self::Upstream(e) } }
impl From<rpc::RpcFailure> for RunError {
    fn from(e: rpc::RpcFailure) -> Self {
        match e { rpc::RpcFailure::Local(m) => Self::Upstream(m), rpc::RpcFailure::Remote { kind, .. } => Self::Rejected(kind) }
    }
}

impl RunError {
    fn parts(self) -> (StatusCode, &'static str, String) {
        use rpc::Rejection::*;
        match self {
            Self::InvalidRequest(m) => (StatusCode::BAD_REQUEST, "invalid_request_error", m),
            Self::Upstream(m) => (if m.contains("timed out") { StatusCode::GATEWAY_TIMEOUT } else { StatusCode::BAD_GATEWAY }, "upstream_error", m),
            Self::PermissionDeniedByBridge(m) => (StatusCode::BAD_GATEWAY, "upstream_error", m),
            Self::Rejected(kind) => {
                let (st, code, msg) = match kind {
                    InvalidRequest => (StatusCode::BAD_REQUEST, "invalid_request_error", "ACP rejected the prompt parameters"),
                    Authentication => (StatusCode::UNAUTHORIZED, "authentication_error", "The upstream ACP account needs authentication"),
                    Permission => (StatusCode::FORBIDDEN, "permission_denied", "The upstream ACP service denied permission"),
                    AccountRestricted => (StatusCode::FORBIDDEN, "account_restricted", "Antigravity access is restricted for this account. Check the official CLI notice for the appeal process."),
                    Quota => (StatusCode::TOO_MANY_REQUESTS, "rate_limit_error", "The upstream ACP service reported a resource or rate limit"),
                    Overloaded => (StatusCode::SERVICE_UNAVAILABLE, "overloaded_error", "The upstream ACP service is unavailable"),
                    Timeout => (StatusCode::GATEWAY_TIMEOUT, "upstream_timeout", "The upstream ACP service reported a deadline exceeded"),
                    Unknown => (StatusCode::BAD_GATEWAY, "upstream_error", "The upstream ACP agent returned an error"),
                };
                (st, code, msg.into())
            }
        }
    }

    fn into_response(self) -> Response<Body> {
        let (st, code, msg) = self.parts();
        response(st, json!({"error":{"message":msg,"type":code,"code":code}}))
    }
}

fn compatibility_parameters(value: &Value) -> Result<Vec<&'static str>, String> {
    let mut ignored = Vec::new();
    for key in ["max_tokens", "max_completion_tokens"] {
        if let Some(limit) = value.get(key).filter(|v| !v.is_null()) {
            if !limit.as_u64().is_some_and(|n| n > 0) { return Err(format!("{key} must be a positive integer")); }
            ignored.push(key);
        }
    }
    for (key, max) in [("temperature", 2.0), ("top_p", 1.0)] {
        if let Some(opt) = value.get(key).filter(|v| !v.is_null()) {
            if !opt.as_f64().is_some_and(|n| n.is_finite() && (0.0..=max).contains(&n)) {
                return Err(format!("{key} must be a number between 0 and {max}"));
            }
            ignored.push(key);
        }
    }
    Ok(ignored)
}

fn compatibility_headers(mut resp: Response<Body>, ignored: &[&str]) -> Response<Body> {
    if !ignored.is_empty() {
        resp.headers_mut().insert("x-ecpa-ignored-parameters", ignored.join(", ").parse().expect("valid header"));
    }
    resp
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum PromptBlock {
    Text { text: String },
    Image { #[serde(rename = "mimeType")] mime_type: String, data: String },
}

impl PromptBlock {
    fn as_text(&self) -> Option<&str> { match self { Self::Text { text } => Some(text), Self::Image { .. } => None } }
    fn body_len(&self) -> usize { match self { Self::Text { text } => text.len(), Self::Image { data, .. } => data.len() } }
}

fn prompt_size_ok(prompt: &[PromptBlock], extra: usize) -> bool {
    prompt.iter().fold(extra, |acc, b| acc.saturating_add(b.body_len())) <= MAX_REQUEST_BODY
}

fn push_text(blocks: &mut Vec<PromptBlock>, text: &str) {
    if let Some(PromptBlock::Text { text: existing }) = blocks.last_mut() { existing.push_str(text); }
    else { blocks.push(PromptBlock::Text { text: text.into() }); }
}

fn image_block(part: &Value) -> Result<(PromptBlock, bool), String> {
    let img = part["image_url"].as_object().ok_or("image_url must be an object")?;
    if img.keys().any(|k| k != "url" && k != "detail") { return Err("image_url supports only 'url' and 'detail'".into()); }
    let detail_ignored = match img.get("detail").filter(|v| !v.is_null()) {
        None => false,
        Some(v) if v == "auto" => false,
        Some(v) if v == "low" || v == "high" => true,
        _ => return Err("image_url.detail must be 'auto', 'low' or 'high'".into()),
    };
    let url = img.get("url").and_then(Value::as_str).ok_or("image_url.url must be a string")?;
    let (mime, data) = url.strip_prefix("data:").and_then(|u| u.split_once(";base64,"))
        .ok_or("image_url.url must be an inline base64 image data URL; ACP does not fetch URLs or read files")?;
    if !matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp") {
        return Err("image_url must be PNG, JPEG, GIF or WebP".into());
    }
    let bytes = STANDARD.decode(data).map_err(|_| "image_url contains invalid base64")?;
    let matches_mime = match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    };
    if !matches_mime { return Err("image_url data does not match the declared image format".into()); }
    Ok((PromptBlock::Image { mime_type: mime.into(), data: data.into() }, detail_ignored))
}

fn message_content(message: &Value, role: &str, ignored: &mut Vec<&'static str>) -> Result<Vec<PromptBlock>, String> {
    let msg = message.as_object().ok_or_else(|| format!("Invalid {role} message"))?;
    if let Some(k) = msg.keys().find(|k| !matches!(k.as_str(), "role" | "content" | "name" | "tool_calls" | "tool_call_id" | "reasoning_content")) {
        return Err(format!("ACP does not support {role} message field '{k}'"));
    }
    if msg.get("name").is_some_and(|n| !n.is_null() && !n.is_string()) { return Err("Message name must be a string".into()); }
    let has_tools = role == "assistant" && msg.get("tool_calls").is_some();
    let reasoning_only = role == "assistant" && msg.get("reasoning_content").and_then(Value::as_str).is_some_and(|t| !t.trim().is_empty());
    let mut blocks = Vec::new();
    match msg.get("content").unwrap_or(&Value::Null) {
        Value::String(text) => push_text(&mut blocks, text),
        Value::Array(parts) => {
            for (i, part) in parts.iter().enumerate() {
                match part["type"].as_str() {
                    Some("text") => push_text(&mut blocks, part["text"].as_str().ok_or_else(|| format!("{role} content part {i}: text must be a string"))?),
                    Some("image_url") if role == "user" => {
                        let (img, detail_ignored) = image_block(part).map_err(|e| format!("{role} content part {i}: {e}"))?;
                        blocks.push(img);
                        if detail_ignored && !ignored.contains(&"image_url.detail") { ignored.push("image_url.detail"); }
                    }
                    Some("image_url") => return Err(format!("{role} content part {i}: send image_url in a user message; ACP only accepts text in {role} messages")),
                    Some(kind) => return Err(format!("{role} content part {i}: ACP does not support '{kind}'; use text or an inline image in a user message")),
                    None => return Err(format!("{role} content part {i}: expected an object with a string 'type'")),
                }
            }
        }
        Value::Null if has_tools || reasoning_only => {}
        Value::Null => return Err(format!("{role} message content is missing or null; provide {}", if role == "user" { "text or an inline image" } else { "text" })),
        _ => return Err(format!("{role} message content must be a string or an array of content parts")),
    }
    if blocks.iter().all(|b| b.as_text().is_some_and(|t| t.trim().is_empty())) {
        if !has_tools && !reasoning_only && role != "tool" { return Err(format!("A non-empty {role} message is required")); }
        if reasoning_only && !has_tools { blocks.clear(); }
    }
    Ok(blocks)
}

pub(super) fn tool_text(message: &Value) -> Result<String, String> {
    Ok(message_content(message, "tool", &mut Vec::new())?.first().and_then(PromptBlock::as_text).unwrap_or_default().into())
}

fn plan_prompt(messages: &[Value], ignored: &mut Vec<&'static str>, policy: PromptProfile) -> Result<(Vec<PromptBlock>, String), String> {
    let (mut turns, mut system, mut pending) = (Vec::new(), Vec::new(), BTreeSet::new());
    for (i, message) in messages.iter().enumerate() {
        let role = message["role"].as_str().unwrap_or("");
        match role {
            "system" | "developer" | "user" | "assistant" | "tool" => {}
            "" => return Err(format!("Invalid role in messages[{i}]")),
            r => return Err(format!("ACP does not support role '{r}' in messages[{i}]")),
        }
        let mut blocks = message_content(message, role, ignored).map_err(|e| format!("messages[{i}]: {e}"))?;
        if role == "tool" {
            let id = message["tool_call_id"].as_str().ok_or("role 'tool' requires tool_call_id")?;
            if !pending.remove(id) { return Err("role 'tool' references an unknown or duplicate tool_call_id".into()); }
            let text = blocks.first().and_then(PromptBlock::as_text).unwrap_or_default();
            blocks = vec![PromptBlock::Text { text: json!({"tool_call_id":id,"output":text}).to_string() }];
        } else if !pending.is_empty() {
            return Err("Missing results for preceding tool calls".into());
        }
        if let Some(calls) = message.get("tool_calls") {
            if role != "assistant" { return Err("tool_calls requires assistant role".into()); }
            let calls = calls.as_array().filter(|c| !c.is_empty()).ok_or("tool_calls must be a nonempty array")?;
            for call in calls {
                let id = call["id"].as_str().filter(|id| !id.is_empty()).ok_or("Tool call id required")?;
                let args: Value = serde_json::from_str(call["function"]["arguments"].as_str().ok_or("Tool arguments must be a JSON string")?)
                    .map_err(|_| "Invalid tool argument JSON")?;
                if call["type"] != "function" || call["function"]["name"].as_str().is_none() || !args.is_object() || !pending.insert(id.to_string()) {
                    return Err("Invalid assistant tool call".into());
                }
            }
            push_text(&mut blocks, &format!("\nTool calls: {}", json!(calls)));
        }
        match role {
            "system" | "developer" => system.push(blocks[0].as_text().unwrap().to_string()),
            "user" => turns.push(("User", blocks)),
            "tool" => turns.push(("Tool result", blocks)),
            "assistant" if !blocks.is_empty() => turns.push(("Assistant", blocks)),
            _ => {}
        }
    }
    let last = messages.last().ok_or("A non-empty user message is required")?;
    if !pending.is_empty() { return Err("Missing results for assistant tool calls".into()); }
    if last["role"] != "user" && last["role"] != "tool" {
        return Err("the last message must be from the user or a tool result".into());
    }
    let prompt = if turns.len() == 1 {
        turns.pop().unwrap().1
    } else {
        let mut out = Vec::new();
        for (i, (label, blocks)) in turns.into_iter().enumerate() {
            let sep = match (i, policy) { (0, _) => "", (_, PromptProfile::FirstTurnContext) => "\n", (_, PromptProfile::Append) => "\n\n" };
            push_text(&mut out, &format!("{sep}{label}: "));
            for b in blocks {
                if let Some(t) = b.as_text() { push_text(&mut out, t); } else { out.push(b); }
            }
        }
        out
    };
    let system = system.join("\n\n");
    if !prompt_size_ok(&prompt, system.len()) { return Err("ACP prompt and system instructions exceed 16 MiB".into()); }
    Ok((prompt, system))
}

#[cfg(test)]
pub(super) fn parse_completion(value: &Value, models: &[AcpModel]) -> Result<Completion, String> {
    parse_with_profile(value, models, PromptProfile::Append)
}

fn parse_with_profile(value: &Value, models: &[AcpModel], policy: PromptProfile) -> Result<Completion, String> {
    parse_with_profile_mode(value, models, policy, true)
}

fn parse_with_profile_mode(value: &Value, models: &[AcpModel], policy: PromptProfile, allow_compaction: bool) -> Result<Completion, String> {
    let object = value.as_object().ok_or("Request body must be an object")?;
    for key in object.keys() {
        if key == "service_tier" {
            return Err("ACP text access does not support parameter 'service_tier': the model list does not advertise a service tier mapping".into());
        }
        if !matches!(
            key.as_str(),
            "model" | "messages" | "stream" | "stream_options" | "reasoning_effort" | "reasoning" | "thinking"
                | "tools" | "tool_choice" | "parallel_tool_calls" | "n" | "store" | "user" | "metadata"
                | "response_format" | "prompt_cache_key" | "safety_identifier" | "max_tokens"
                | "max_completion_tokens" | "temperature" | "top_p"
        ) {
            return Err(format!("ACP text access does not support parameter '{key}'"));
        }
    }
    let mut ignored_parameters = compatibility_parameters(value)?;
    let mut tools = match value.get("tools") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(t)) => t.as_slice(),
        _ => return Err("tools must be an array".into()),
    };
    let choice = value.get("tool_choice").filter(|c| !c.is_null());
    if choice.is_some_and(|c| c == "none") { tools = &[]; }
    let mut names = BTreeSet::new();
    for tool in tools {
        let f = &tool["function"];
        let name = f["name"].as_str().ok_or("Tool function name required")?;
        if tool["type"] != "function" || !is_valid_tool_name(name) || !names.insert(name) {
            return Err("Invalid or duplicate function tool".into());
        }
        if f.get("parameters").is_some_and(|v| !v.is_object()) { return Err("Tool parameters must be a schema object".into()); }
        if f["strict"] == true { return Err("ACP does not enforce strict tool schemas".into()); }
    }
    if choice.is_some_and(|c| c != "none" && c != "auto") {
        return Err("tool_choice requires a supported client tool; ACP currently accepts only 'none' or 'auto' with no tools".into());
    }
    if value.get("parallel_tool_calls").is_some_and(|v| !v.is_null() && !v.is_boolean()) { return Err("parallel_tool_calls must be a boolean".into()); }
    if value.get("n").is_some_and(|v| !v.is_null() && v.as_u64() != Some(1)) { return Err("ACP supports n: 1 only".into()); }
    if value.get("store").is_some_and(|v| !v.is_null() && v != false) { return Err("ACP does not store API completions; use store: false".into()); }
    if value.get("response_format").is_some_and(|v| !v.is_null() && v != &json!({"type":"text"})) { return Err("ACP does not expose structured output controls".into()); }
    for key in ["user", "prompt_cache_key", "safety_identifier"] {
        if value.get(key).is_some_and(|v| !v.is_null() && !v.is_string()) { return Err(format!("{key} must be a string")); }
    }
    if value.get("metadata").is_some_and(|v| !v.is_null() && !v.is_object()) { return Err("metadata must be an object".into()); }
    let requested = value["model"].as_str().ok_or("model is required")?;
    let bare = requested.strip_prefix("acp/").unwrap_or(requested);
    let model = models.iter().find(|m| m.id == bare).ok_or("Unknown ACP model; refresh available models")?;
    let mut effort = value.get("reasoning_effort").map(|v| v.as_str().ok_or("reasoning_effort must be a string")).transpose()?;
    for key in ["reasoning", "thinking"] {
        if let Some(v) = value.get(key) {
            let opts = v.as_object().ok_or_else(|| format!("{key} must be an object containing only a string effort"))?;
            if opts.len() != 1 || !opts.contains_key("effort") {
                return Err(format!("ACP supports only {key}.effort; other {key} controls are not supported"));
            }
            let nested = opts["effort"].as_str().ok_or_else(|| format!("{key}.effort must be a string"))?;
            if effort.is_some_and(|e| e != nested) { return Err("Conflicting ACP reasoning efforts".into()); }
            effort = Some(nested);
        }
    }
    let selected = match effort {
        Some(e) if model.reasoning_levels.is_empty() => {
            return Err(format!("ACP model '{}' does not advertise reasoning levels; cannot request effort '{e}'", model.id));
        }
        Some(e) => model.reasoning_variants.get(e).ok_or_else(|| {
            format!("Unsupported reasoning effort '{e}' for ACP model '{}'; supported levels: {}", model.id, model.reasoning_levels.join(", "))
        })?,
        None => &model.id,
    };
    let messages = value["messages"].as_array().ok_or("messages must be an array")?;
    let (prompt, mut system) = plan_prompt(messages, &mut ignored_parameters, policy)?;
    if allow_compaction && choice.is_none_or(|c| c == "auto" || c == "none") && is_claude_text_only_compaction(messages) {
        #[cfg(test)]
        COMPACTION_DETECTIONS.fetch_add(1, Ordering::Relaxed);
        tools = &[];
        system.push_str("\n\nFor this context-compaction request, provide the requested text summary. Do not call tools.");
        if !prompt_size_ok(&prompt, system.len()) { return Err("ACP prompt and system instructions exceed 16 MiB".into()); }
    }
    let trailing_tools = messages.iter().rev().take_while(|m| m["role"] == "tool").count();
    let results = messages[messages.len() - trailing_tools..].to_vec();
    let stream = match value.get("stream") {
        None => false,
        Some(Value::Bool(s)) => *s,
        _ => return Err("stream must be a boolean".into()),
    };
    if let Some(opts) = value.get("stream_options") {
        if !opts.is_null() && !opts.as_object().is_some_and(|o| o.keys().all(|k| k == "include_usage") && o.get("include_usage").is_none_or(Value::is_boolean)) {
            return Err("Unsupported stream_options".into());
        }
    }
    Ok(Completion {
        policy, model: selected.into(), alias: format!("acp/{}", model.id), prompt, system,
        instructions_bytes: 0, stream, ignored_parameters, tools: tools.to_vec(), messages: messages.clone(), results,
    })
}

const ACP_TEMPLATE: &str = include_str!("../../../../plugins/acp-responses/codex-acp-instructions.md");
const ACP_TEMPLATE_TITLE: &str = "# ECPA ACP instructions\n\n";

fn context_text(system: &str) -> &str {
    for prefix in ["\u{feff}", ACP_TEMPLATE_TITLE] {
        if system.len() == prefix.len() + ACP_TEMPLATE.len() && system.strip_prefix(prefix) == Some(ACP_TEMPLATE) {
            return ACP_TEMPLATE;
        }
    }
    system
}

impl Completion {
    fn check_prompt_size(&self) -> Result<(), String> {
        prompt_size_ok(&self.prompt, self.system.len())
            .then_some(())
            .ok_or_else(|| "ACP prompt and system instructions exceed 16 MiB".into())
    }

    fn frame_opening(&mut self) -> Result<(), String> {
        if self.policy == PromptProfile::Append || self.system.is_empty() { return Ok(()); }
        let ctx = format!("Client context:\n{}", context_text(&self.system));
        if !prompt_size_ok(&self.prompt, ctx.len()) { return Err("ACP framed prompt exceeds 16 MiB".into()); }
        self.prompt.insert(0, PromptBlock::Text { text: ctx });
        self.system.clear();
        Ok(())
    }
}

fn complete<F: FnMut(&str)>(
    client: &mut rpc::Client, profile: &Path, request: &Completion, cancel: &Arc<AtomicBool>, mut chunk: F,
) -> Result<String, RunError> {
    let session = client.session_with_system(profile, &request.system, cancel)?;
    client.model(&session, &request.model, cancel)?;
    let (mut text, mut oversized) = (String::new(), false);
    let result = client.agent_prompt(json!({"sessionId":session["sessionId"],"prompt":request.prompt}), cancel, false, |u| {
        if u["sessionUpdate"] == "agent_message_chunk" && u["content"]["type"] == "text" {
            if let Some(part) = u["content"]["text"].as_str() {
                if text.len().saturating_add(part.len()) > MAX_BODY {
                    oversized = true;
                    cancel.store(true, Ordering::Release);
                    return;
                }
                text.push_str(part);
                chunk(part);
            }
        }
    });
    if oversized { return Err("ACP response exceeds 1 MiB".to_owned().into()); }
    let result = result?;
    if result["stopReason"] != "end_turn" {
        if client.cancelled_permission() {
            return Err(RunError::PermissionDeniedByBridge(format!(
                "ACP turn stopped ({}) after the bridge rejected a disallowed tool permission request",
                result["stopReason"]
            )));
        }
        return Err(format!("ACP turn did not complete: {}", result["stopReason"]).into());
    }
    if text.trim().is_empty() {
        if client.cancelled_permission() {
            return Err(RunError::PermissionDeniedByBridge(
                "ACP session/prompt returned end_turn without assistant text after the bridge rejected a disallowed tool permission request".into(),
            ));
        }
        return Err("ACP session/prompt returned end_turn without assistant text".to_owned().into());
    }
    Ok(text)
}

fn is_non_retryable_upstream(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    ["client disconnected", "request cancelled", "stopped reading", "exceeds 1 mib"].iter().any(|m| lower.contains(m))
}

fn record_attempt_failure(state: &AcpState, account_id: &str, model: &str, error: &RunError, pool_active: bool) -> bool {
    use rpc::Rejection::*;
    match error {
        RunError::Rejected(kind @ (Permission | AccountRestricted)) => {
            let (_, _, msg) = RunError::Rejected(*kind).parts();
            state.record_account_auth_required(account_id, msg);
            state.agents.abandon_account(account_id);
            if pool_active { state.request_pool.record_failure(account_id, Some(model), *kind); }
            false
        }
        _ if !pool_active => false,
        RunError::Rejected(kind @ Authentication) => {
            let (_, _, msg) = RunError::Rejected(*kind).parts();
            state.record_account_auth_required(account_id, msg);
            state.request_pool.record_failure(account_id, Some(model), *kind);
            true
        }
        RunError::Rejected(kind @ (Quota | Overloaded | Timeout | Unknown)) => {
            state.request_pool.record_failure(account_id, Some(model), *kind);
            !matches!(kind, Unknown)
        }
        RunError::Upstream(m) if !is_non_retryable_upstream(m) => {
            state.request_pool.record_spawn_failure(account_id);
            false
        }
        _ => false,
    }
}

struct ParsedBridgeRequest {
    completion: Completion,
    previous: Option<String>,
    continuation: Option<String>,
    pinned: Option<request_pool::AccountRoute>,
    caller: Option<String>,
    preserve_transcript: bool,
}

async fn parse_bridge_request(
    state: &AcpState, request: Request<Incoming>, catalog: &[AcpModel], policy: PromptProfile, native: bool,
) -> Result<ParsedBridgeRequest, Response<Body>> {
    let caller = native.then(|| {
        request.headers().get("x-ecpa-acp-caller-scope")
            .and_then(|v| v.to_str().ok())
            .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned)
    }).flatten();
    let bytes = match tokio::time::timeout(Duration::from_secs(10), Limited::new(request.into_body(), MAX_REQUEST_BODY).collect()).await {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(e)) if e.is::<http_body_util::LengthLimitError>() => return Err(error(StatusCode::PAYLOAD_TOO_LARGE, "ACP request exceeds the 16 MiB limit")),
        Ok(Err(_)) => return Err(error(StatusCode::BAD_REQUEST, "ACP request body could not be read")),
        Err(_) => return Err(error(StatusCode::REQUEST_TIMEOUT, "ACP request body timed out")),
    };
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| error(StatusCode::BAD_REQUEST, "Invalid JSON request"))?;
    let previous = if native {
        responses::previous(&value).map(|p| p.map(str::to_owned)).map_err(|e| error(StatusCode::BAD_REQUEST, e))?
    } else { None };
    let context = previous.as_deref().map(|id| state.agents.context(id, caller.as_deref())).transpose().map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
    // Single-pass parse reused for both history matching and execution.
    let mut completion = if native {
        responses::parse_with_profile(&value, catalog, context.as_ref(), policy)
    } else {
        parse_with_profile(&value, catalog, policy)
    }.map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
    let history_match = if native && previous.is_none() {
        match caller.as_deref() {
            Some(c) => state.agents.history_match(&completion, c).map_err(|e| error(StatusCode::SERVICE_UNAVAILABLE, e))?,
            None => None,
        }
    } else { None };
    let chat_identity = if !native {
        completion.results.first().and_then(|t| t["tool_call_id"].as_str())
            .map(|id| state.agents.chat_identity(id)).transpose().map_err(|e| error(StatusCode::BAD_REQUEST, e))?
    } else { None };
    if native && previous.is_none() && history_match.is_none() && !completion.results.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "A live ACP function output requires previous_response_id"));
    }
    if let Some((_, _, count)) = &history_match {
        if completion.results.is_empty() {
            let suffix: Vec<_> = completion.messages.iter().filter(|m| m["role"] != "system" && m["role"] != "developer").skip(*count).cloned().collect();
            let (prompt, _) = plan_prompt(&suffix, &mut completion.ignored_parameters, policy).map_err(|e| error(StatusCode::BAD_REQUEST, e))?;
            completion.prompt = prompt;
        }
    }
    let pinned = context.map(|c| c.identity.account).or(chat_identity).or_else(|| history_match.as_ref().map(|(_, a, _)| a.clone()));
    let continuation = previous.clone().or_else(|| history_match.map(|(id, _, _)| id));
    Ok(ParsedBridgeRequest { completion, previous: previous.clone(), continuation, pinned, caller, preserve_transcript: native && previous.is_none() })
}

fn admission_error_response(err: AdmissionError, last_error: Option<RunError>) -> Response<Body> {
    if !matches!(err, AdmissionError::Stale) {
        if let Some(prev) = last_error { return prev.into_response(); }
    }
    match err {
        AdmissionError::Busy => error(StatusCode::TOO_MANY_REQUESTS, "An ACP operation is already running or the account pool is busy"),
        AdmissionError::NoHealthyAccount(m) => error(if m.contains("cooling down") { StatusCode::TOO_MANY_REQUESTS } else { StatusCode::SERVICE_UNAVAILABLE }, m),
        AdmissionError::Disconnected | AdmissionError::Cancelled => error(StatusCode::SERVICE_UNAVAILABLE, "ACP API access is not connected"),
        AdmissionError::Stale => error(StatusCode::BAD_REQUEST, "The ACP continuation account is no longer available"),
    }
}

fn build_sse_response(
    first: String, receiver: tokio::sync::mpsc::Receiver<Result<String, RunError>>, cancel: CancelOnDrop, ignored: &[&str],
) -> Response<Body> {
    let frames = futures_util::stream::unfold((Some(first), receiver, cancel), |(mut first, mut rx, cancel)| async move {
        let next = match first.take() { Some(f) => Some(Ok(f)), None => rx.recv().await };
        next.map(|data| {
            let text = match data {
                Ok(f) => f,
                Err(err) => {
                    rx.close();
                    let (st, code, msg) = err.parts();
                    format!("event: error\ndata: {}\n\n", json!({"error":{"message":msg,"type":code,"code":st.as_u16()}}))
                }
            };
            (Ok::<_, Infallible>(Frame::data(Bytes::from(text))), (None, rx, cancel))
        })
    });
    let reply = Response::builder().header("content-type", "text/event-stream").header("cache-control", "no-cache")
        .body(StreamBody::new(frames).boxed_unsync()).unwrap();
    compatibility_headers(reply, ignored)
}

fn build_json_response(
    native: bool, id: &str, model: &str, created: u64, previous: Option<&str>, output: &Output, ignored: &[&str],
) -> Response<Body> {
    let body = if native {
        responses::envelope(id, model, created, previous, Some(output))
    } else {
        json!({"id":id,"object":"chat.completion","created":created,"model":model,"choices":[{"index":0,"message":output.message(),"finish_reason":output.finish(),"logprobs":null}]})
    };
    compatibility_headers(response(StatusCode::OK, body), ignored)
}

/// Whether a failed resume can safely fall back to a fresh ACP session: the request carries its full
/// history, so nothing is lost by starting over on the guard account. Chat completions always replay the
/// full transcript; native Responses requests without `previous_response_id` do too. Incremental native
/// turns (with `previous_response_id`) carry only the delta, so they keep the hard error.
fn replayable_after_resume_failure(native: bool, previous: &Option<String>) -> bool {
    !native || previous.is_none()
}

async fn handle(app: ecpa_core::runtime::AppHandle, request: Request<Incoming>, key: Arc<String>, spawn: SpawnClient) -> Result<Response<Body>, Infallible> {
    Ok(handle_inner(app, request, &key, spawn).await)
}

async fn handle_inner(app: ecpa_core::runtime::AppHandle, request: Request<Incoming>, key: &str, spawn: SpawnClient) -> Response<Body> {
    if request.headers().get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) != Some(key) {
        return error(StatusCode::UNAUTHORIZED, "Invalid ACP bridge key");
    }
    let state = app.state::<AcpState>();
    let (upstream_enabled, authenticated, executable_opt) = match state.bridge_gate() {
        Ok(g) => g,
        Err(e) => return error(StatusCode::SERVICE_UNAVAILABLE, e),
    };
    let catalog = state.aggregated_models();
    let native = request.uri().path() == "/v1/responses";
    match (request.method().as_str(), request.uri().path()) {
        ("GET", "/v1/models") => return response(StatusCode::OK, json!({"object":"list","data":catalog.iter().map(|m| json!({"id":format!("acp/{}", m.id),"object":"model","created":0,"owned_by":PROVIDER})).collect::<Vec<_>>()})),
        ("POST", "/v1/chat/completions" | "/v1/responses") => {}
        _ => return error(StatusCode::NOT_FOUND, "ACP supports /v1/models, /v1/chat/completions and /v1/responses only"),
    }
    let pool_active = state.request_pool.is_active();
    if !upstream_enabled || (!pool_active && !authenticated) || (pool_active && catalog.is_empty() && !authenticated) {
        return error(StatusCode::SERVICE_UNAVAILABLE, "ACP API access is not connected");
    }
    let pool_settings = state.request_pool.settings();
    let parsed = match parse_bridge_request(state.inner(), request, &catalog, pool_settings.prompt_profile, native).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let Some(executable) = executable_opt.map(PathBuf::from) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Official Antigravity CLI not found");
    };
    let global_proxy = match app.state::<ecpa_core::GuiConfigState>().snapshot() {
        Ok(c) => c.proxy_url,
        Err(e) => return error(StatusCode::SERVICE_UNAVAILABLE, e),
    };
    let stream = parsed.completion.stream;
    let ignored_parameters = parsed.completion.ignored_parameters.clone();
    if !ignored_parameters.is_empty() {
        eprintln!("ACP compatibility: CLI defaults used; parameters not applied: {}", ignored_parameters.join(", "));
    }
    let (model_alias, model_id) = (parsed.completion.alias.clone(), parsed.completion.model.clone());
    let created = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let id = if native {
        match tool_transport::secret() {
            Ok(s) => format!("resp_acp_{s}"),
            Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "ACP continuation IDs unavailable"),
        }
    } else {
        format!("chatcmpl-acp-{created}-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed))
    };
    let can_failover = parsed.pinned.is_none() && pool_active && pool_settings.max_failover_attempts > 0;
    let max_attempts = if can_failover { 1 + pool_settings.max_failover_attempts } else { 1 };
    let (mut completion_slot, mut tried_accounts, mut last_error) = (Some(parsed.completion), BTreeSet::new(), None);

    for attempt in 0..max_attempts {
        let guard = match acquire_request(&app, parsed.pinned.as_ref(), Some(&model_id), &tried_accounts).await {
            Ok(g) => g,
            Err(err) => return admission_error_response(err, last_error),
        };
        let account_id = guard.account.id.clone();
        tried_accounts.insert(account_id.clone());
        let profile = guard.account.profile.clone();
        let proxy = accounts::resolve_proxy(guard.proxy_url.as_deref(), &global_proxy);
        let cancel = CancelOnDrop(guard.cancel.clone());
        let mut request = if attempt + 1 < max_attempts { completion_slot.as_ref().unwrap().clone() } else { completion_slot.take().unwrap() };
        let needs_session = native || !request.tools.is_empty() || parsed.continuation.is_some() || !request.results.is_empty();
        let agent_identity = needs_session.then(|| Identity {
            account: guard.account.clone(), model: request.model.clone(), system: request.system.clone(),
            instructions_bytes: request.instructions_bytes, tools: request.tools.clone(), caller: parsed.caller.clone(),
            protocol: if native { Protocol::Responses } else { Protocol::Chat },
        });
        let resumed = match agent_identity.as_ref() {
            Some(id) => match state.agents.resume(&request, id, parsed.continuation.as_deref()) {
                Ok(s) => s,
                Err(msg) if replayable_after_resume_failure(native, &parsed.previous) => {
                    eprintln!("ACP continuation unusable ({msg}); starting a fresh session from the replayed history");
                    if let Some(cont) = parsed.continuation.as_deref() {
                        state.agents.abandon(cont);
                    }
                    None
                }
                Err(msg) => return error(StatusCode::BAD_REQUEST, msg),
            },
            None => None,
        };
        let (sender, mut receiver) = tokio::sync::mpsc::channel(64);
        let mut events = CompletionStream {
            sender, cancel: guard.cancel.clone(), id: id.clone(), model: model_alias.clone(), created,
            started: false, native, previous: parsed.previous.clone(), sequence: 0, text_started: false,
        };
        let (worker_app, worker_exe, worker_acc, worker_model, preserve_transcript) =
            (app.clone(), executable.clone(), account_id.clone(), model_id.clone(), parsed.preserve_transcript);
        let worker = ecpa_core::runtime::async_runtime::spawn_blocking(move || {
            let _guard = guard;
            let result: Result<Output, RunError> = (|| {
                let mut send_text = |part: &str| {
                    if stream && events.text(part).is_err() { _guard.cancel.store(true, Ordering::Release); }
                };
                let state = worker_app.state::<AcpState>();
                let session = match resumed {
                    Some(s) => s,
                    None => {
                        let (system, hits) = super::prompt::sanitize_system_prompt(&request.system);
                        request.system = system;
                        if hits > 0 { eprintln!("ACP prompt rules matched {hits} location(s) in system instructions"); }
                        request.check_prompt_size().map_err(RunError::InvalidRequest)?;
                        request.frame_opening().map_err(RunError::InvalidRequest)?;
                        let mut client = spawn(&worker_exe, &profile, &proxy)?;
                        client.initialize(&_guard.cancel)?;
                        if !client.supports_prompt_images() && has_images(&request.prompt) {
                            return Err(RunError::InvalidRequest(IMAGE_UNSUPPORTED.into()));
                        }
                        if !native && request.tools.is_empty() {
                            return Ok(Output { text: complete(&mut client, &profile, &request, &_guard.cancel, send_text)?, calls: Vec::new() });
                        }
                        state.agents.start(&request, agent_identity.unwrap(), client)?
                    }
                };
                let output = state.agents.collect(&session, &request, &_guard.cancel, preserve_transcript, &mut send_text)?;
                if stream && !native && !output.calls.is_empty() {
                    let calls: Vec<_> = output.calls.iter().enumerate().map(|(i, c)| { let mut c = c.clone(); c["index"] = json!(i); c }).collect();
                    events.delta(json!({"tool_calls":calls}))?;
                }
                if _guard.cancel.load(Ordering::Acquire) {
                    return Err("ACP API client disconnected or request cancelled".to_owned().into());
                }
                state.agents.publish(&session, native.then_some(events.id.as_str()), &output, &_guard.cancel)?;
                Ok(output)
            })();
            if !stream { return Some(result); }
            match result {
                Ok(output) => {
                    worker_app.state::<AcpState>().request_pool.record_success(&worker_acc, Some(&worker_model));
                    if events.finish(&output).is_err() {
                        let st = worker_app.state::<AcpState>();
                        if native { st.agents.abandon(&events.id); }
                        for id in output.calls.iter().filter_map(|c| c["id"].as_str()) { st.agents.abandon(id); }
                    }
                }
                Err(error) if events.started => {
                    record_attempt_failure(worker_app.state::<AcpState>().inner(), &worker_acc, &worker_model, &error, pool_active);
                    if native {
                        let (st, code, msg) = error.parts();
                        let _ = events.event("error", json!({"code":code,"message":msg,"param":null,"status":st.as_u16()}));
                    } else {
                        let _ = events.send(Err(error));
                    }
                }
                Err(error) => { let _ = events.send(Err(error)); }
            }
            None
        });

        let attempt_error = if stream {
            match receiver.recv().await {
                Some(Ok(first)) => return build_sse_response(first, receiver, cancel, &ignored_parameters),
                Some(Err(err)) => { drop(cancel); let _ = worker.await; err }
                None => { drop(cancel); let _ = worker.await; RunError::Upstream("ACP worker exited unexpectedly".into()) }
            }
        } else {
            let res = worker.await;
            drop(cancel);
            match res {
                Ok(Some(Ok(output))) => {
                    state.request_pool.record_success(&account_id, Some(&model_id));
                    return build_json_response(native, &id, &model_alias, created, parsed.previous.as_deref(), &output, &ignored_parameters);
                }
                Ok(Some(Err(err))) => err,
                _ => RunError::Upstream("ACP worker exited unexpectedly".into()),
            }
        };
        if can_failover && record_attempt_failure(state.inner(), &account_id, &model_id, &attempt_error, pool_active) && attempt + 1 < max_attempts {
            last_error = Some(attempt_error);
            continue;
        }
        return attempt_error.into_response();
    }

    last_error.map(RunError::into_response).unwrap_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "ACP request failed"))
}

#[cfg(test)]
mod tests;
