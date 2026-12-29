//! Verified CPA target selection and revision-scoped remote requests.
use reqwest::{header, Client, Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, Ordering}, LazyLock},
    time::Duration,
};
use tokio::sync::Mutex;

#[path = "config_document.rs"]
pub mod config_document;

const PROFILE_FILE: &str = "remote-cpa.json";
const VERSION_PATH: &str = "config/config-version";
const KEYS_PATH: &str = "config/access/api-keys";
const RESPONSE_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RemoteError {
    InvalidEndpoint, InvalidKey, KeyRequired, ProfileInvalid, ProfileWrite,
    Busy, NotActive, StopFailed, StartFailed, RollbackFailed, ManagedTarget,
    EndpointChanged, NotAuthorized, Unreachable, Transport, Redirect, Unsupported,
    ServerRejected, InvalidResponse, Conflict, InvalidKeys, KeyMatchesManagement, SaveUnconfirmed,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
enum Profile {
    Local,
    Remote { endpoint: String, key: String },
}

// Only the native state owns the persisted management key and the config ETag.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstanceBook {
    #[serde(default)]
    start_builtin: bool,
    active: Option<String>,
    instances: BTreeMap<String, String>,
}

impl InstanceBook {
    fn select(&mut self, profile: &Profile) {
        self.start_builtin = false;
        self.active = match profile {
            Profile::Local => None,
            Profile::Remote { endpoint, key } => {
                self.instances.insert(endpoint.clone(), key.clone());
                Some(endpoint.clone())
            }
        };
    }

    fn profile(&self) -> Result<Profile, RemoteError> {
        match &self.active {
            None => Ok(Profile::Local),
            Some(endpoint) => Ok(Profile::Remote {
                endpoint: endpoint.clone(),
                key: self.instances.get(endpoint).ok_or(RemoteError::ProfileInvalid)?.clone(),
            }),
        }
    }
}

struct Selection {
    book: InstanceBook,
    profile: Result<Profile, RemoteError>,
    revision: u32,
    keys_etag: Option<(u32, header::HeaderValue)>,
    next_snapshot: u32,
    config_verification_revision: Option<u32>,
    config_listener_restart_pid: Option<u32>,
}

impl Selection {
    fn remote_key(&self) -> Option<&str> {
        match &self.profile {
            Ok(Profile::Remote { key, .. }) => Some(key.as_str()),
            _ => None,
        }
    }
    fn is_local(&self) -> bool { matches!(self.profile, Ok(Profile::Local)) }
    fn bump_revision(&mut self) { self.revision = self.revision.wrapping_add(1); self.keys_etag = None; }
    fn contains_key(&self, keys: &[String]) -> bool { self.remote_key().is_some_and(|k| keys.iter().any(|c| c == k)) }
}

pub struct RemoteCpaState {
    path: Option<PathBuf>,
    pub(crate) remote_launch: bool,
    pub(crate) external_dispatch: AtomicBool,
    selection: Mutex<Selection>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConnectionView {
    remote_active: bool,
    remote_selected: bool,
    endpoint: Option<String>,
    saved_endpoints: Vec<String>,
    needs_repair: bool,
    revision: u32,
}

impl RemoteCpaState {
    pub(crate) fn load() -> Self {
        Self::from_path(crate::gui_config_path().ok().map(|p| p.with_file_name(PROFILE_FILE)))
    }

    fn from_path(path: Option<PathBuf>) -> Self {
        let book = path.as_deref().ok_or(RemoteError::ProfileInvalid).and_then(read_profile);
        let profile = book.as_ref().map_err(|e| *e).and_then(InstanceBook::profile);
        let remote_launch = !matches!(profile, Ok(Profile::Local));
        Self {
            path,
            remote_launch,
            external_dispatch: AtomicBool::new(remote_launch),
            selection: Mutex::new(Selection {
                book: book.unwrap_or_default(), profile, revision: 0, keys_etag: None,
                next_snapshot: 0, config_verification_revision: None, config_listener_restart_pid: None,
            }),
        }
    }

    pub fn uses_external_dispatch(&self) -> bool {
        self.remote_launch || self.external_dispatch.load(Ordering::Acquire)
    }

    fn write_book(&self, book: &InstanceBook) -> Result<(), RemoteError> {
        write_profile(self.path.as_deref().ok_or(RemoteError::ProfileWrite)?, book)
    }

    pub(crate) fn take_builtin_start(&mut self) -> Result<bool, RemoteError> {
        let selection = self.selection.get_mut();
        if !selection.is_local() || !selection.book.start_builtin { return Ok(false); }
        let mut book = selection.book.clone();
        book.start_builtin = false;
        write_profile(self.path.as_deref().ok_or(RemoteError::ProfileWrite)?, &book)?;
        selection.book = book;
        Ok(true)
    }

    fn persist(&self, selection: &mut Selection, profile: Profile) -> Result<ConnectionView, RemoteError> {
        let mut book = selection.book.clone();
        book.select(&profile);
        book.start_builtin = self.remote_launch && matches!(profile, Profile::Local);
        self.write_book(&book)?;
        selection.book = book;
        self.external_dispatch.store(!matches!(profile, Profile::Local), Ordering::Release);
        selection.profile = Ok(profile);
        selection.bump_revision();
        Ok(self.view(selection))
    }

    fn view(&self, selection: &Selection) -> ConnectionView {
        let remote = !selection.is_local();
        ConnectionView {
            remote_active: remote, remote_selected: remote,
            endpoint: match &selection.profile { Ok(Profile::Remote { endpoint, .. }) => Some(endpoint.clone()), _ => None },
            saved_endpoints: selection.book.instances.keys().cloned().collect(),
            needs_repair: selection.profile.is_err(),
            revision: selection.revision,
        }
    }

    pub async fn usage_target(&self, revision: Option<u32>) -> Result<Option<Target>, String> {
        let selection = self.selection.lock().await;
        if revision.is_some_and(|r| r != selection.revision) { return Err("CPA target changed".into()); }
        match &selection.profile {
            Ok(Profile::Local) => Ok(None),
            Ok(Profile::Remote { endpoint, key }) => Target::new(endpoint, key).map(Some).map_err(|_| "Invalid CPA instance".into()),
            Err(_) => Err("Invalid CPA instance".into()),
        }
    }

    pub async fn is_remote(&self) -> bool { self.external_dispatch.load(Ordering::Acquire) }

    pub(crate) async fn workspace_request(&self, method: Method, path: &str, revision: u32) -> Result<reqwest::RequestBuilder, String> {
        let route = path.trim_start_matches('/');
        if !route.split('/').all(crate::management_api::is_safe_path_segment) {
            return Err("Unsupported remote management route".into());
        }
        let selected = self.selection.lock().await;
        current_target(true, &selected, revision).map_err(|_| "Remote connection changed")?
            .request(method, route).map_err(|_| "Invalid remote request".into())
    }

    pub async fn management_operation<T>(&self, revision: Option<u32>, work: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
        let scope = {
            let selection = self.selection.lock().await;
            match &selection.profile {
                Ok(Profile::Local) if revision.is_none() => None,
                Ok(Profile::Remote { endpoint, key }) if revision == Some(selection.revision) => {
                    let target = Target::new(endpoint, key).map_err(|_| "Invalid CPA endpoint")?;
                    let config = crate::GuiConfigFile { port: target.endpoint.port_or_known_default().ok_or("Invalid CPA port")?, management_secret_key: key.clone(), ..Default::default() };
                    Some((config, endpoint.trim_end_matches('/').to_owned()))
                }
                _ => return Err("CPA target changed; reopen the operation".into()),
            }
        };
        match scope {
            None => work.await,
            Some((config, origin)) => AGENT_CONFIG.scope(config, AGENT_ORIGIN.scope(origin, work)).await,
        }
    }

    pub async fn agent_operation<T>(&self, revision: Option<u32>, requested_key: Option<String>, operation: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
        let (target, management_key) = {
            let selection = self.selection.lock().await;
            if selection.is_local() && revision.is_none() && !self.remote_launch { drop(selection); return operation.await; }
            let target = current_target(true, &selection, revision.ok_or("CPA target changed")?).map_err(|_| "CPA target changed")?;
            (target, selection.remote_key().ok_or("CPA target changed")?.to_owned())
        };
        let (mut keys, _) = load_keys(&target).await.map_err(|_| "Unable to read remote client keys")?;
        if keys.iter().any(|c| c == &management_key) { return Err("Management key cannot be a client key".into()); }
        if let Some(key) = requested_key.filter(|v| !v.is_empty()) {
            let pos = keys.iter().position(|v| v == &key).ok_or("Select a current remote client key")?;
            keys.swap(0, pos);
        }
        if keys.is_empty() { return Err("Configure a remote client key first".into()); }
        let config = crate::GuiConfigFile {
            api_keys: keys.into_iter().map(|key| crate::GuiApiKeyEntry { key, remark: String::new() }).collect(),
            port: target.endpoint.port_or_known_default().ok_or("Invalid remote port")?,
            management_secret_key: management_key,
            ..Default::default()
        };
        let origin = target.endpoint.as_str().trim_end_matches('/').to_owned();
        USAGE_TARGET.scope(Some(target), AGENT_CONFIG.scope(config, AGENT_ORIGIN.scope(origin, operation))).await
    }
}

fn read_profile(path: &Path) -> Result<InstanceBook, RemoteError> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(InstanceBook::default()),
        Err(_) => return Err(RemoteError::ProfileInvalid),
    };
    let book = serde_json::from_slice::<InstanceBook>(&bytes).or_else(|_| {
        let profile: Profile = serde_json::from_slice(&bytes).map_err(|_| RemoteError::ProfileInvalid)?;
        let mut book = InstanceBook::default();
        book.select(&profile);
        Ok(book)
    })?;
    let mut normalized = InstanceBook { start_builtin: book.start_builtin, ..Default::default() };
    for (endpoint, key) in &book.instances {
        let target = Target::new(endpoint, key).map_err(|_| RemoteError::ProfileInvalid)?;
        if normalized.instances.insert(target.endpoint.to_string(), key.trim().to_owned()).is_some() {
            return Err(RemoteError::ProfileInvalid);
        }
    }
    normalized.active = book.active.as_deref().map(parse_endpoint).transpose()?.map(|u| u.to_string());
    normalized.profile()?;
    Ok(normalized)
}

fn write_profile(path: &Path, profile: &InstanceBook) -> Result<(), RemoteError> {
    let bytes = serde_json::to_vec(profile).map_err(|_| RemoteError::ProfileWrite)?;
    let nonce = getrandom::u64().map_err(|_| RemoteError::ProfileWrite)?;
    let temporary = path.with_file_name(format!(".{PROFILE_FILE}.{nonce:016x}.tmp"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
    let mut file = options.open(&temporary).map_err(|_| RemoteError::ProfileWrite)?;
    let written = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| crate::core_config::replace_file_atomically(&temporary, path));
    if result.is_err() { let _ = fs::remove_file(&temporary); }
    result.map_err(|_| RemoteError::ProfileWrite)
}

fn parse_endpoint(raw: &str) -> Result<Url, RemoteError> {
    let raw = raw.trim();
    let (scheme, rest) = raw.split_once("://").ok_or(RemoteError::InvalidEndpoint)?;
    let authority = rest.split('/').next().unwrap_or_default();
    if raw.len() > 2048 || !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        || authority.is_empty() || raw.contains(['\\', '?', '#', '@', '%'])
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(RemoteError::InvalidEndpoint);
    }
    // Permit ordinary reverse-proxy subpaths, never full API routes or path traversals.
    if let Some((_, raw_path)) = rest.split_once('/') {
        let path = raw_path.strip_suffix('/').unwrap_or(raw_path);
        let bad = |s: &str| s.is_empty() || matches!(s, "." | "..") || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
        if raw_path.starts_with('/') || (!path.is_empty() && (path.ends_with("v8/management") || path.ends_with("v0/management") || path.split('/').any(bad))) {
            return Err(RemoteError::InvalidEndpoint);
        }
    }
    let mut url = Url::parse(raw).map_err(|_| RemoteError::InvalidEndpoint)?;
    let host = url.host_str().ok_or(RemoteError::InvalidEndpoint)?;
    let v4 = host.parse::<Ipv4Addr>().ok();
    let v6 = host.trim_matches(['[', ']']).parse::<Ipv6Addr>().ok();
    if url.port() == Some(0)
        || v4.is_some_and(|ip| ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast())
        || v6.is_some_and(|ip| ip.is_unspecified() || ip.is_multicast())
    {
        return Err(RemoteError::InvalidEndpoint);
    }
    url.set_path(&format!("{}/", url.path().trim_end_matches('/')));
    Ok(url)
}

#[derive(Clone)]
pub struct Target {
    endpoint: Url,
    auth: header::HeaderValue,
}

impl Target {
    pub fn usage_id(&self) -> String { crate::sha256_bytes(self.endpoint.as_str().as_bytes()) }

    pub fn new(endpoint: &str, key: &str) -> Result<Self, RemoteError> {
        let endpoint = parse_endpoint(endpoint)?;
        let key = key.trim();
        if key.is_empty() { return Err(RemoteError::KeyRequired); }
        if key.len() > 1024 || crate::is_hashed_management_secret_key(key) || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(RemoteError::InvalidKey);
        }
        let mut auth = header::HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| RemoteError::InvalidKey)?;
        auth.set_sensitive(true);
        Ok(Self { endpoint, auth })
    }

    async fn send(&self, method: Method, route: &'static str, replacement: Option<(&[String], header::HeaderValue)>) -> Result<reqwest::Response, RemoteError> {
        let mut req = self.request(method, route)?;
        if let Some((keys, etag)) = replacement { req = req.header(header::IF_MATCH, etag).json(keys); }
        req.send().await.map_err(|e| if e.is_timeout() || (e.is_connect() && self.endpoint.scheme() == "http") { RemoteError::Unreachable } else { RemoteError::Transport })
    }

    pub fn request(&self, method: Method, route: &str) -> Result<reqwest::RequestBuilder, RemoteError> {
        static CLIENT: LazyLock<Result<Client, reqwest::Error>> = LazyLock::new(|| {
            Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .resolve_to_addrs("localhost", &[SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), SocketAddr::from((Ipv6Addr::LOCALHOST, 0))])
                .connect_timeout(Duration::from_secs(4))
                .timeout(Duration::from_secs(10))
                .build()
        });
        let url = self.endpoint.join(&format!("v8/management/{route}")).map_err(|_| RemoteError::InvalidEndpoint)?;
        Ok(CLIENT.as_ref().map_err(|_| RemoteError::Transport)?.request(method, url).header(header::AUTHORIZATION, self.auth.clone()))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct TargetRemarks {
    client_keys: BTreeMap<String, String>,
    providers: Vec<crate::GuiApiAccessRemark>,
}

impl TargetRemarks {
    fn path(state: &RemoteCpaState, target: &Target) -> Result<PathBuf, String> {
        Ok(state.path.as_ref().ok_or("Missing target profile path")?.with_file_name(format!("remote-remarks-{}.json", target.usage_id())))
    }
    fn load(path: &Path) -> Result<Self, String> { crate::app_settings::read_json_file_or_default(path, "target remarks file") }
    fn save(&self, path: &Path) -> Result<(), String> { crate::app_settings::write_json_file(path, self, false) }
    fn apply_to_view(&self, view: &mut crate::CoreConfigView) {
        for entry in &mut view.api_keys {
            entry.remark = self.client_keys.get(&crate::sha256_bytes(entry.api_key.as_bytes())).cloned().unwrap_or_default();
        }
    }
}

fn switch_usage_collector(app: &crate::runtime::AppHandle) {
    if let Some(hooks) = app.try_state::<crate::runtime::RegisteredUsageHooks>() { hooks.0.switch_collector(app); }
}

fn parse_yaml_doc(content: &str) -> Result<serde_norway::Value, String> {
    crate::parse_settings_document(content).map_err(|_| "Invalid CPA YAML".to_string())
}

fn remote_settings_view(document: &serde_norway::Value, active_key: Option<&str>) -> Result<crate::CoreConfigView, String> {
    let settings = crate::core_config::remote_settings_from_value(document)?;
    let mut gui = crate::GuiConfigFile::default();
    crate::apply_core_settings_to_gui_config(&mut gui, &settings);
    gui.proxy_url = settings.proxy_url.clone();
    gui.proxy_override = !gui.proxy_url.is_empty();
    gui.api_keys = settings.api_keys.iter().map(|key| crate::GuiApiKeyEntry { key: key.clone(), remark: String::new() }).collect();
    let mut view = crate::CoreConfigView::from(&gui);
    view.management_secret_configured = settings.management_secret_configured;
    (view.management_secret_is_legacy_default, view.management_secret_readable, view.management_secret_masked) =
        match active_key.map(str::trim).filter(|k| !k.is_empty() && settings.management_secret_configured) {
            Some(key) => (crate::is_legacy_default_secret(key), !crate::is_hashed_management_secret_key(key), crate::mask_management_secret_key(key)),
            None => (false, false, None),
        };
    Ok(view)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn remote_core_settings(
    app: crate::runtime::AppHandle,
    state: crate::runtime::State<'_, RemoteCpaState>,
    revision: u32,
    operation: String,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let result = remote_settings_operation(&state, revision, &operation, args).await;
    if operation == "set_core_management_secret_key" { switch_usage_collector(&app); }
    result
}

type FieldEdit = (String, Option<serde_json::Value>);

fn setting_fields(operation: &str) -> Option<&'static [(&'static str, &'static str)]> {
    Some(match operation {
        "set_core_routing_strategy" => &[("routingStrategy", "routing/strategy")],
        "save_core_logging_settings" => &[
            ("commercialMode", "server/commercial-mode"), ("debug", "observability/logs/debug"),
            ("loggingToFile", "observability/logs/logging-to-file"), ("logsMaxTotalSizeMb", "observability/logs/logs-max-total-size-mb"),
            ("errorLogsMaxFiles", "observability/logs/error-logs-max-files"), ("usageStatisticsEnabled", "observability/usage/usage-statistics-enabled"),
            ("redisUsageQueueRetentionSeconds", "observability/usage/redis-usage-queue-retention-seconds"),
        ],
        "save_retry_settings" => &[
            ("disableCooling", "routing/cooldown/disable-cooling"), ("requestRetry", "routing/retry/request-retry"),
            ("maxRetryCredentials", "routing/retry/max-retry-credentials"), ("maxRetryInterval", "routing/retry/max-retry-interval"),
            ("streamingBootstrapRetries", "requests/streaming/bootstrap-retries"),
        ],
        "save_session_routing_settings" => &[("routingSessionAffinity", "routing/session-affinity"), ("routingSessionAffinityTtl", "routing/session-affinity-ttl")],
        "save_network_endpoint_settings" => &[("host", "server/host"), ("port", "server/port"), ("proxyUrl", "requests/proxy-url")],
        "save_core_tls_settings" => &[("enabled", "server/tls/enable"), ("cert", "server/tls/cert"), ("key", "server/tls/key")],
        "save_core_sensitive_words_settings" => &[
            ("antigravitySensitiveWords", "oauth/providers/antigravity/sensitive-words"),
            ("devinSensitiveWords", "oauth/providers/devin/sensitive-words"),
            ("antigravitySensitiveWordsReplace", "oauth/providers/antigravity/sensitive-words-replace"),
            ("devinSensitiveWordsReplace", "oauth/providers/devin/sensitive-words-replace"),
            ("antigravitySensitivePatternsReplace", "oauth/providers/antigravity/sensitive-patterns-replace"),
            ("devinSensitivePatternsReplace", "oauth/providers/devin/sensitive-patterns-replace"),
        ],
        _ => return None,
    })
}

async fn config_resource(target: &Target, route: &str) -> Result<reqwest::Response, String> {
    target.request(Method::GET, route).map_err(|_| "Invalid configuration route")?
        .send().await.map_err(|_| "Cannot reach selected CPA".into())
}

async fn settings_snapshot(target: &Target) -> Result<(String, header::HeaderValue), String> {
    let mut response = config_resource(target, "config").await?;
    if matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED) {
        response = config_resource(target, "config.yaml").await?;
    }
    if !response.status().is_success() { return Err(format!("Cannot read settings: HTTP {}", response.status())); }
    let etag = config_etag(&response).map_err(|_| "Missing configuration version")?;
    Ok((crate::read_management_text(response).await?, etag))
}

fn config_changes(path: &str, before: Option<&serde_json::Value>, after: Option<&serde_json::Value>, edits: &mut Vec<FieldEdit>) {
    if before == after { return; }
    if let (Some(serde_json::Value::Object(old)), Some(serde_json::Value::Object(new))) = (before, after) {
        for key in old.keys().chain(new.keys().filter(|k| !old.contains_key(*k))) {
            let esc = key.replace('~', "~0").replace('/', "~1");
            let child = if path.is_empty() { esc } else { format!("{path}/{esc}") };
            config_changes(&child, old.get(key), new.get(key), edits);
        }
    } else {
        edits.push((path.to_owned(), after.cloned()));
    }
}

fn assign_field(root: &mut serde_json::Value, path: &str, value: Option<&serde_json::Value>) -> Result<(), String> {
    let mut parent = root;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let key = part.replace("~1", "/").replace("~0", "~");
        let map = parent.as_object_mut().ok_or("Invalid configuration path")?;
        if parts.peek().is_none() {
            if let Some(v) = value { map.insert(key, v.clone()); } else { map.remove(&key); }
            break;
        }
        parent = map.entry(key).or_insert_with(|| serde_json::json!({}));
    }
    Ok(())
}

fn field_request(target: &Target, path: &str, value: Option<&serde_json::Value>, err: &str) -> Result<reqwest::RequestBuilder, String> {
    let req = target.request(if value.is_some() { Method::PUT } else { Method::DELETE }, &format!("config/{path}")).map_err(|_| err.to_string())?;
    Ok(if let Some(v) = value { req.json(v) } else { req })
}

async fn write_setting_changes(target: &Target, etag: &header::HeaderValue, edits: &[FieldEdit]) -> Result<(), String> {
    let safe = |p: &str| p.split('/').all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')));
    let request = match edits {
        [(path, value)] if safe(path) => Some(field_request(target, path, value.as_ref(), "Invalid setting route")?),
        _ if edits.len() != 1 && edits.iter().all(|(_, v)| v.as_ref().is_some_and(|v| !v.is_object())) => {
            let mut patch = serde_json::json!({});
            for (path, value) in edits { assign_field(&mut patch, path, value.as_ref())?; }
            Some(target.request(Method::PATCH, "config").map_err(|_| "Invalid configuration route")?.json(&patch))
        }
        _ => None,
    };
    if request.is_none() && edits.len() > 1 && edits.iter().all(|(p, _)| safe(p)) {
        let (mut version, mut saved) = (etag.clone(), Vec::new());
        for (i, (path, value)) in edits.iter().enumerate() {
            let pending: Vec<&str> = edits[i + 1..].iter().map(|(p, _)| p.as_str()).collect();
            let res = field_request(target, path, value.as_ref(), "Invalid field route")?
                .header(header::IF_MATCH, &version).send().await
                .map_err(|_| format!("Saved: {saved:?}; unconfirmed: {path}; not attempted: {pending:?}. Reconnect and refresh"))?;
            if !res.status().is_success() {
                if saved.is_empty() && matches!(res.status(), StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED) { break; }
                return Err(format!("Saved: {saved:?}; rejected: {path} (HTTP {}); not attempted: {pending:?}. Refresh before retrying", res.status()));
            }
            saved.push(path.as_str());
            if i + 1 == edits.len() { return Ok(()); }
            version = config_etag(&res).map_err(|_| format!("Saved: {saved:?}; did not attempt {pending:?} without the new version"))?;
        }
    }
    if let Some(request) = request {
        let res = request.header(header::IF_MATCH, etag).send().await
            .map_err(|_| "Connection interrupted; save outcome unknown. Check the instance address and refresh")?;
        if res.status().is_success() {
            if let [(path, Some(value))] = edits {
                let rb = config_resource(target, &format!("config/{path}")).await.map_err(|_| "Update accepted but field readback unavailable")?;
                if !rb.status().is_success() || rb.json::<serde_json::Value>().await.ok().as_ref() != Some(value) {
                    return Err("Update accepted but field readback could not be confirmed".into());
                }
            }
            return Ok(());
        }
        if !matches!(res.status(), StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED) {
            return Err(format!("CPA rejected update: HTTP {}. Refresh settings before retrying", res.status()));
        }
    }
    let res = config_resource(target, "config.yaml").await?;
    if !res.status().is_success() || config_etag(&res).as_ref() != Ok(etag) {
        return Err("Cannot confirm original configuration; refresh before saving".into());
    }
    let mut raw: serde_json::Value = serde_norway::from_str(&crate::read_management_text(res).await?).map_err(|_| "Invalid CPA YAML")?;
    for (path, value) in edits { assign_field(&mut raw, path, value.as_ref())?; }
    let res = target.request(Method::PUT, "config.yaml").map_err(|_| "Invalid endpoint")?
        .header(header::IF_MATCH, etag).header(header::CONTENT_TYPE, "application/yaml")
        .body(serde_norway::to_string(&raw).map_err(|_| "Invalid CPA document")?).send().await
        .map_err(|_| "Configuration save unconfirmed; check the instance address before retrying")?;
    if res.status().is_success() { Ok(()) } else { Err(format!("CPA rejected conditional document update: HTTP {}", res.status())) }
}

async fn handle_credential_change(
    state: &RemoteCpaState,
    mut selection: tokio::sync::MutexGuard<'_, Selection>,
    target: &Target,
    remarks: &TargetRemarks,
    clear: bool,
    args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let key = if clear { "" } else { args["secretKey"].as_str().ok_or("Missing new management key")?.trim() };
    let (keys, etag) = load_keys(target).await.map_err(|_| "Cannot verify current management access")?;
    if keys.iter().any(|c| c == key) { return Err("A client key cannot be the management key".into()); }
    let cleared_view = if clear {
        let (content, version) = settings_snapshot(target).await?;
        if version != etag { return Err("Configuration changed; refresh before disabling management".into()); }
        let mut view = remote_settings_view(&parse_yaml_doc(&content).map_err(|_| "Invalid CPA settings")?, None)?;
        (view.management_secret_configured, view.management_secret_is_legacy_default, view.management_secret_readable, view.management_secret_masked) = (false, false, false, None);
        Some(serde_json::to_value(view).map_err(|e| e.to_string())?)
    } else { None };
    let replacement = (!clear).then(|| Target::new(target.endpoint.as_str(), key).map_err(|_| "Invalid new management key")).transpose()?;
    let res = target.request(Method::PUT, "config/management/secret-key").map_err(|_| "Invalid endpoint")?
        .header(header::IF_MATCH, etag).json(key).send().await
        .map_err(|_| "Connection interrupted during credential change; verify the new key before retrying")?;
    if !res.status().is_success() { return Err(format!("CPA rejected management credential change: HTTP {}", res.status())); }
    let Some(replacement) = replacement else { return cleared_view.ok_or_else(|| "Could not confirm management disable request".into()); };
    let mut verified = false;
    for _ in 0..5 {
        if check_target(&replacement).await.is_ok() { verified = true; break; }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    if !verified { return Err("CPA accepted the new key but reconnection is unconfirmed. Verify access using the new key".into()); }
    let profile = Profile::Remote { endpoint: replacement.endpoint.to_string(), key: key.to_owned() };
    let mut book = selection.book.clone();
    book.select(&profile);
    state.write_book(&book).map_err(|_| "New key verified, but could not save it on this computer")?;
    selection.book = book;
    selection.profile = Ok(profile);
    selection.keys_etag = None;
    drop(selection);
    let (content, _) = settings_snapshot(&replacement).await.map_err(|_| "New key verified and saved; refresh settings")?;
    let mut view = remote_settings_view(&parse_yaml_doc(&content).map_err(|_| "Invalid CPA settings")?, Some(key))?;
    remarks.apply_to_view(&mut view);
    serde_json::to_value(view).map_err(|e| e.to_string())
}

async fn try_fetch_field_settings(target: &Target, operation: &str) -> Result<Option<serde_json::Value>, String> {
    let paths: &[&str] = if operation == "get_core_tls_settings" { &["server/tls"] } else {
        &["oauth/providers/antigravity/sensitive-words", "oauth/providers/antigravity/sensitive-words-replace",
          "oauth/providers/devin/sensitive-words", "oauth/providers/devin/sensitive-words-replace",
          "oauth/providers/antigravity/sensitive-patterns-replace", "oauth/providers/devin/sensitive-patterns-replace"]
    };
    let responses = futures_util::future::try_join_all(
        paths.iter().map(|&path| async move { Ok::<_, String>((path, config_resource(target, &format!("config/{path}")).await?)) }),
    ).await?;
    let (mut doc, mut version) = (serde_json::json!({"config-version": 8}), None);
    for (path, response) in responses {
        if response.status() == StatusCode::NOT_FOUND {
            if response.json::<serde_json::Value>().await.ok().is_some_and(|b| b["error"] == "not_found") { continue; }
            return Ok(None);
        }
        if response.status() == StatusCode::METHOD_NOT_ALLOWED { return Ok(None); }
        if !response.status().is_success() { return Err(format!("Cannot read setting: HTTP {}", response.status())); }
        let tag = config_etag(&response).map_err(|_| "Missing configuration version")?;
        if version.as_ref().is_some_and(|prev| prev != &tag) { return Err("Settings changed while reading; refresh".into()); }
        version = Some(tag);
        assign_field(&mut doc, path, Some(&response.json().await.map_err(|_| "Invalid settings response")?))?;
    }
    let document = serde_norway::to_value(doc).map_err(|_| "Invalid settings response")?;
    if operation == "get_core_tls_settings" { serde_json::to_value(crate::core_tls_settings_from_value(&document)?) }
    else { serde_json::to_value(crate::core_sensitive_words_settings_from_value(&document)?) }
    .map(Some).map_err(|e| e.to_string())
}

async fn handle_client_key_edit(
    target: &Target, etag: &header::HeaderValue, active_remote_key: Option<&str>,
    operation: &str, args: &serde_json::Value, remarks: &mut TargetRemarks, remarks_path: &Path,
) -> Result<(), String> {
    let remark = args["remark"].as_str().unwrap_or("").trim();
    if remark.chars().count() > 80 { return Err("Client key remark is too long".into()); }
    let key = args["apiKey"].as_str().ok_or("Missing client key")?.trim();
    let (mut keys, key_etag) = load_keys(target).await.map_err(|_| "Cannot read client keys")?;
    if &key_etag != etag { return Err("Client keys changed; reload before saving".into()); }
    if operation == "add_core_api_key" { keys.push(key.to_owned()); } else {
        let old = if operation == "update_core_api_key" { args["originalApiKey"].as_str().ok_or("Missing original key")? } else { key };
        let index = keys.iter().position(|item| item == old).ok_or("Client key changed")?;
        if operation == "delete_core_api_key" { keys.remove(index); } else { keys[index] = key.to_owned(); }
    }
    let keys = normalize_keys(keys).map_err(|_| "Invalid client keys")?;
    if active_remote_key.is_some_and(|k| keys.iter().any(|c| c == k)) { return Err("Management credential cannot be a client key".into()); }
    save_keys(target, key_etag, &keys).await.map_err(|_| "Client key save failed; reload the configuration")?;
    if load_keys(target).await.map_err(|_| "Client keys saved; readback unavailable")?.0 != keys { return Err("Client keys changed during verification".into()); }
    remarks.client_keys.retain(|hash, _| keys.iter().any(|v| crate::sha256_bytes(v.as_bytes()) == *hash));
    if operation != "delete_core_api_key" { remarks.client_keys.insert(crate::sha256_bytes(key.as_bytes()), remark.to_owned()); }
    remarks.save(remarks_path).map_err(|_| "Remote client keys saved, but the desktop remark could not be saved".into())
}

async fn remote_settings_operation(state: &RemoteCpaState, revision: u32, operation: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
    use crate::*;
    let selection = state.selection.lock().await;
    let target = current_target(true, &selection, revision).map_err(|_| "CPA target changed")?;
    let active_remote_key = selection.remote_key().map(str::to_owned);
    if operation == "get_core_management_secret_key" {
        let secret = active_remote_key.as_deref().map(str::trim).filter(|k| !k.is_empty() && !is_hashed_management_secret_key(k));
        return Ok(serde_json::json!(secret));
    }
    let remarks_path = TargetRemarks::path(state, &target)?;
    let mut remarks = TargetRemarks::load(&remarks_path)?;
    if matches!(operation, "resolve_api_access_remarks" | "save_api_access_remark") {
        let mut config = GuiConfigFile { api_access_remarks: remarks.providers, ..Default::default() };
        if operation == "resolve_api_access_remarks" {
            let queries: Vec<ApiAccessRemarkQuery> = serde_json::from_value(args["queries"].clone()).map_err(|_| "Invalid remark query")?;
            return Ok(serde_json::json!(queries.iter().map(|q| resolve_api_access_remark(&config, q)).collect::<Result<Vec<_>, _>>()?));
        }
        app_settings::apply_api_access_remark_update(&mut config, serde_json::from_value(args["update"].clone()).map_err(|_| "Invalid remark update")?)?;
        remarks.providers = config.api_access_remarks;
        remarks.save(&remarks_path)?;
        return Ok(serde_json::Value::Null);
    }
    if matches!(operation, "set_core_management_secret_key" | "clear_core_management_secret_key") {
        return handle_credential_change(state, selection, &target, &remarks, operation == "clear_core_management_secret_key", &args).await;
    }
    if matches!(operation, "get_core_tls_settings" | "get_core_sensitive_words_settings") {
        drop(selection);
        if let Some(value) = try_fetch_field_settings(&target, operation).await? { return Ok(value); }
    } else if matches!(operation, "get_core_config_settings" | "get_extended_core_config") {
        drop(selection);
    }
    let (content, etag) = settings_snapshot(&target).await?;
    let mut document = parse_yaml_doc(&content)?;
    let settings = crate::core_config::remote_settings_from_value(&document)?;
    if active_remote_key.as_deref().is_some_and(|k| settings.api_keys.iter().any(|c| c == k)) {
        return Err("Management credential cannot be a client key".into());
    }
    let mut gui = GuiConfigFile::default();
    apply_core_settings_to_gui_config(&mut gui, &settings);
    gui.proxy_url = settings.proxy_url.clone();
    let render_view = |doc: &serde_norway::Value, with_remarks: Option<&TargetRemarks>| -> Result<serde_json::Value, String> {
        match operation {
            "get_core_tls_settings" | "save_core_tls_settings" => serde_json::to_value(core_tls_settings_from_value(doc)?),
            "get_core_sensitive_words_settings" | "save_core_sensitive_words_settings" => serde_json::to_value(core_sensitive_words_settings_from_value(doc)?),
            _ => {
                let mut view = remote_settings_view(doc, active_remote_key.as_deref())?;
                if let Some(remarks) = with_remarks { remarks.apply_to_view(&mut view); }
                serde_json::to_value(view)
            }
        }.map_err(|e| e.to_string())
    };
    let live = render_view(&document, None)?;
    let mut input = args["settings"].clone();
    if let Some(values) = input.as_object_mut() {
        for (key, value) in values {
            if let Some(orig) = args["expected"].get(key) {
                if value == orig { *value = live[key].clone(); }
                else if orig != &live[key] && value != &live[key] { return Err(format!("Setting {key} changed; refresh before saving")); }
            }
        }
    }
    let invalid = |_| "Invalid CPA settings".to_string();
    let mut extended_result = None;
    let updated = match operation {
        "get_core_config_settings" | "get_core_tls_settings" | "get_core_sensitive_words_settings" => None,
        "get_extended_core_config" => return extended_config_view(&document),
        "save_extended_core_config" => {
            let changes: Vec<ExtendedConfigChange> = serde_json::from_value(args["changes"].clone()).map_err(invalid)?;
            let (updated, result) = prepare_extended_patch(&content, &changes)?;
            extended_result = Some(serde_json::to_value(result).map_err(invalid)?);
            (updated != content).then_some(updated)
        }
        "save_core_tls_settings" => patch_core_tls_settings_yaml(&content, &serde_json::from_value(input.clone()).map_err(invalid)?)?,
        "save_core_sensitive_words_settings" => patch_core_sensitive_words_yaml(&content, &serde_json::from_value(input.clone()).map_err(invalid)?)?,
        "save_core_logging_settings" => {
            let v: CoreLoggingSettingsInput = serde_json::from_value(input.clone()).map_err(invalid)?;
            let next = CoreConfigSettings {
                debug: v.debug, commercial_mode: v.commercial_mode, logging_to_file: v.logging_to_file,
                logs_max_total_size_mb: v.logs_max_total_size_mb, error_logs_max_files: v.error_logs_max_files,
                usage_statistics_enabled: v.usage_statistics_enabled,
                redis_usage_queue_retention_seconds: v.redis_usage_queue_retention_seconds, ..settings
            };
            patch_core_yaml_document(&content, |doc| apply_core_logging_settings(doc, &next))?
        }
        "save_network_endpoint_settings" => {
            let v: GuiNetworkEndpointSettings = serde_json::from_value(input.clone()).map_err(invalid)?;
            gui.host = v.host; gui.port = v.port; gui.allow_lan = !is_loopback_host(&gui.host);
            if let Some(proxy) = v.proxy_url { gui.proxy_url = proxy; }
            patch_core_network_endpoint_yaml(&content, &gui)?
        }
        "save_retry_settings" => {
            let v: GuiRetrySettings = serde_json::from_value(input.clone()).map_err(invalid)?;
            (gui.disable_cooling, gui.request_retry, gui.max_retry_credentials, gui.max_retry_interval, gui.streaming_bootstrap_retries) =
                (v.disable_cooling, v.request_retry, v.max_retry_credentials, v.max_retry_interval, v.streaming_bootstrap_retries);
            patch_core_retry_yaml(&content, &gui)?
        }
        "save_session_routing_settings" => {
            let v: GuiSessionRoutingSettings = serde_json::from_value(input.clone()).map_err(invalid)?;
            gui.routing_session_affinity = v.routing_session_affinity;
            gui.routing_session_affinity_ttl = normalize_session_affinity_ttl(v.routing_session_affinity_ttl)?;
            patch_core_session_routing_yaml(&content, &gui)?
        }
        "set_core_routing_strategy" => {
            let s = args["strategy"].as_str().ok_or("Missing strategy")?;
            patch_core_yaml_document(&content, |doc| set_core_yaml_nested_value(doc, "routing", "strategy", serde_norway::Value::String(s.into())))?
        }
        "add_core_api_key" | "update_core_api_key" | "delete_core_api_key" => {
            handle_client_key_edit(&target, &etag, active_remote_key.as_deref(), operation, &args, &mut remarks, &remarks_path).await?;
            document = parse_yaml_doc(&settings_snapshot(&target).await?.0)?;
            None
        }
        _ => return Err("This operation requires access to the CPA host".into()),
    };
    if let Some(updated) = updated {
        let before = serde_json::to_value(&document).map_err(|e| e.to_string())?;
        let after = serde_json::to_value(parse_yaml_doc(&updated)?).map_err(|e| e.to_string())?;
        let mut edits = Vec::new();
        if let Some(fields) = setting_fields(operation) {
            for &(name, path) in fields {
                let desired = if name == "routingStrategy" { &args["strategy"] } else { &input[name] };
                if desired.is_null() || desired == &live[name] { continue; }
                if args["expected"].get(name).is_some_and(|orig| orig != &live[name]) { return Err(format!("Setting {name} changed; refresh before saving")); }
                edits.push((path.to_string(), after.pointer(&format!("/{path}")).cloned()));
            }
        } else { config_changes("", Some(&before), Some(&after), &mut edits); }
        if !edits.is_empty() {
            write_setting_changes(&target, &etag, &edits).await?;
            let (readback, _) = settings_snapshot(&target).await.map_err(|_| "Configuration accepted; could not reach the selected CPA for verification")?;
            document = parse_yaml_doc(&readback)?;
            let verified = serde_json::to_value(&document).map_err(|e| e.to_string())?;
            for (path, value) in &edits {
                if verified.pointer(&format!("/{path}")) != value.as_ref() {
                    return Err(format!("CPA accepted update but could not confirm {path}; refresh settings"));
                }
            }
        }
    }
    if let Some(result) = extended_result { return Ok(result); }
    render_view(&document, Some(&remarks))
}

tokio::task_local! { pub static AGENT_ORIGIN: String; }
tokio::task_local! { pub static AGENT_CONFIG: crate::GuiConfigFile; }
tokio::task_local! { pub static USAGE_TARGET: Option<Target>; }

fn check_status(status: StatusCode) -> Result<(), RemoteError> {
    match status {
        StatusCode::OK => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(RemoteError::NotAuthorized),
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Err(RemoteError::Unsupported),
        StatusCode::PRECONDITION_FAILED => Err(RemoteError::Conflict),
        s if s.is_redirection() => Err(RemoteError::Redirect),
        _ => Err(RemoteError::ServerRejected),
    }
}

async fn read_json<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T, RemoteError> {
    let bytes = crate::management_api::read_bounded_bytes(response, RESPONSE_LIMIT, "limit").await.map_err(|_| RemoteError::InvalidResponse)?;
    serde_json::from_slice(&bytes).map_err(|_| RemoteError::InvalidResponse)
}

fn config_etag(response: &reqwest::Response) -> Result<header::HeaderValue, RemoteError> {
    let value = response.headers().get(header::ETAG).ok_or(RemoteError::Unsupported)?;
    let text = value.to_str().map_err(|_| RemoteError::Unsupported)?;
    if text.len() != 66 || !text.starts_with('"') || !text.ends_with('"') || !text.as_bytes()[1..65].iter().all(|b| b.is_ascii_hexdigit()) {
        return Err(RemoteError::Unsupported);
    }
    Ok(value.clone())
}

async fn check_target(target: &Target) -> Result<header::HeaderValue, RemoteError> {
    let response = target.send(Method::GET, VERSION_PATH, None).await?;
    check_status(response.status())?;
    let etag = config_etag(&response)?;
    if read_json::<u8>(response).await? != 8 { return Err(RemoteError::Unsupported); }
    Ok(etag)
}

async fn load_keys(target: &Target) -> Result<(Vec<String>, header::HeaderValue), RemoteError> {
    let version_etag = check_target(target).await?;
    let response = target.send(Method::GET, KEYS_PATH, None).await?;
    if response.status() == StatusCode::NOT_FOUND {
        #[derive(Deserialize)] struct Missing { error: String }
        return if read_json::<Missing>(response).await?.error == "not_found" { Ok((vec![], version_etag)) } else { Err(RemoteError::Unsupported) };
    }
    check_status(response.status())?;
    let etag = config_etag(&response)?;
    Ok((read_json::<Option<Vec<String>>>(response).await?.unwrap_or_default(), etag))
}

async fn save_keys(target: &Target, etag: header::HeaderValue, keys: &[String]) -> Result<(), RemoteError> {
    let response = target.send(Method::PUT, KEYS_PATH, Some((keys, etag))).await.map_err(|_| RemoteError::SaveUnconfirmed)?;
    check_status(response.status())?;
    #[derive(Deserialize)] struct Saved { status: String, #[serde(rename = "config-version")] version: u8 }
    let saved = read_json::<Saved>(response).await.map_err(|_| RemoteError::SaveUnconfirmed)?;
    (saved.status == "ok" && saved.version == 8).then_some(()).ok_or(RemoteError::SaveUnconfirmed)
}

async fn probe_target(target: &Target) -> Result<(), RemoteError> {
    let (keys, _) = load_keys(target).await?;
    if keys.iter().any(|k| target.auth.as_bytes().strip_prefix(b"Bearer ") == Some(k.as_bytes())) {
        return Err(RemoteError::KeyMatchesManagement);
    }
    Ok(())
}

fn candidate(selection: &Selection, endpoint: String, key: String) -> Result<(Target, String), RemoteError> {
    let endpoint = parse_endpoint(&endpoint)?.to_string();
    let key = if key.is_empty() { selection.book.instances.get(&endpoint).cloned().ok_or(RemoteError::KeyRequired)? } else { key.trim().to_owned() };
    Ok((Target::new(&endpoint, &key)?, key))
}

fn check_revision(selection: &Selection, revision: u32) -> Result<(), RemoteError> {
    (selection.revision == revision).then_some(()).ok_or(RemoteError::EndpointChanged)
}

fn current_target(active: bool, selection: &Selection, revision: u32) -> Result<Target, RemoteError> {
    check_revision(selection, revision)?;
    if !active { return Err(RemoteError::NotActive); }
    match &selection.profile {
        Ok(Profile::Remote { endpoint, key }) => Target::new(endpoint, key),
        Ok(Profile::Local) => Err(RemoteError::NotActive),
        Err(error) => Err(*error),
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_cpa_connection(state: crate::runtime::State<'_, RemoteCpaState>) -> Result<ConnectionView, RemoteError> {
    Ok(state.view(&*state.selection.lock().await))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn test_remote_cpa(
    state: crate::runtime::State<'_, RemoteCpaState>, revision: u32, endpoint: String, key: String,
) -> Result<(), RemoteError> {
    let target = {
        let selection = state.selection.try_lock().map_err(|_| RemoteError::Busy)?;
        check_revision(&selection, revision)?;
        candidate(&selection, endpoint, key)?.0
    };
    probe_target(&target).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn select_cpa_connection(
    app: crate::runtime::AppHandle,
    state: crate::runtime::State<'_, RemoteCpaState>,
    process: crate::runtime::State<'_, crate::CoreProcessState>,
    revision: u32, remote: bool, endpoint: String, key: String,
) -> Result<ConnectionView, RemoteError> {
    let mut selection = state.selection.lock().await;
    check_revision(&selection, revision)?;
    if !remote && selection.is_local() { return Ok(state.view(&selection)); }
    let profile = if remote {
        let (target, key) = candidate(&selection, endpoint, key)?;
        probe_target(&target).await?;
        if selection.is_local() && process.managed_pid().is_some() {
            let host = target.endpoint.host_str().unwrap_or("").trim_matches(['[', ']']);
            let loopback = host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
            if loopback && app.state::<crate::GuiConfigState>().snapshot().ok().is_some_and(|c| Some(c.port) == target.endpoint.port_or_known_default()) {
                return Err(RemoteError::ManagedTarget);
            }
        }
        Profile::Remote { endpoint: target.endpoint.to_string(), key }
    } else { Profile::Local };
    let view = {
        let mut was_running = false;
        let _operation = if remote && selection.is_local() {
            let guard = crate::lock_core_operation(process.inner()).map_err(|_| RemoteError::Busy)?;
            was_running = process.managed_pid().is_some();
            crate::stop_core_processes(process.inner(), false).map_err(|_| RemoteError::StopFailed)?;
            Some(guard)
        } else { None };
        if !remote && !state.remote_launch {
            let _guard = crate::CORE_OPERATION_LOCK.try_lock().map_err(|_| RemoteError::Busy)?;
            process.remote_selected.store(false, Ordering::Release);
            let status = crate::start_core_process_with_state(process.inner(), app.state::<crate::GuiConfigState>().inner()).map_err(|err| {
                process.remote_selected.store(true, Ordering::Release);
                eprintln!("Could not start built-in CPA on switch: {err}");
                RemoteError::StartFailed
            })?;
            let result = state.persist(&mut selection, profile);
            if result.is_err() {
                let stopped = crate::stop_core_processes(process.inner(), false);
                process.remote_selected.store(true, Ordering::Release);
                stopped.map_err(|_| RemoteError::StopFailed)?;
            } else {
                switch_usage_collector(&app);
                crate::emit_core_status(&app, &status);
                if let Some(hooks) = app.try_state::<crate::runtime::RegisteredLocalBridgeHooks>() {
                    hooks.0.prepare_for_local(&app);
                    hooks.0.restore(app.clone());
                }
            }
            return result;
        }
        let view = state.persist(&mut selection, profile).map_err(|error| {
            if _operation.is_some() && was_running {
                match crate::start_core_process_with_state(process.inner(), app.state::<crate::GuiConfigState>().inner()) {
                    Ok(status) => crate::emit_core_status(&app, &status),
                    Err(_) => return RemoteError::RollbackFailed,
                }
            }
            error
        })?;
        process.remote_selected.store(remote, Ordering::Release);
        view
    };
    if !remote && state.remote_launch {
        if let Some(hooks) = app.try_state::<crate::runtime::RegisteredUsageHooks>() { hooks.0.stop_collector(&app); }
        if let Some(guard) = app.try_state::<crate::AppInstanceGuardState>() { guard.release(); }
        drop(selection);
        app.request_restart();
        // Give the event loop a moment to exit before returning a view to this dying process.
        tokio::time::sleep(Duration::from_secs(3)).await;
    } else {
        if remote {
            if let Some(hooks) = app.try_state::<crate::runtime::RegisteredLocalBridgeHooks>() { hooks.0.suspend_for_remote(&app); }
        }
        switch_usage_collector(&app);
    }
    Ok(view)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn forget_cpa_instance(
    state: crate::runtime::State<'_, RemoteCpaState>, revision: u32, endpoint: String,
) -> Result<ConnectionView, RemoteError> {
    let mut selection = state.selection.lock().await;
    check_revision(&selection, revision)?;
    let endpoint = parse_endpoint(&endpoint)?.to_string();
    let mut book = selection.book.clone();
    if book.active.as_ref() == Some(&endpoint) || book.instances.remove(&endpoint).is_none() {
        return Err(RemoteError::EndpointChanged);
    }
    state.write_book(&book)?;
    selection.book = book;
    selection.bump_revision();
    Ok(state.view(&selection))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeysView {
    keys: Vec<String>,
    snapshot: u32,
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_remote_cpa_keys(
    state: crate::runtime::State<'_, RemoteCpaState>, revision: u32,
) -> Result<KeysView, RemoteError> {
    let mut selection = state.selection.try_lock().map_err(|_| RemoteError::Busy)?;
    let target = current_target(true, &selection, revision)?;
    selection.keys_etag = None;
    let (keys, etag) = load_keys(&target).await?;
    if selection.contains_key(&keys) { return Err(RemoteError::KeyMatchesManagement); }
    selection.next_snapshot = selection.next_snapshot.wrapping_add(1);
    let snapshot = selection.next_snapshot;
    selection.keys_etag = Some((snapshot, etag));
    Ok(KeysView { keys, snapshot })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_remote_cpa_keys(
    state: crate::runtime::State<'_, RemoteCpaState>, revision: u32, snapshot: u32, keys: Vec<String>,
) -> Result<(), RemoteError> {
    let mut selection = state.selection.try_lock().map_err(|_| RemoteError::Busy)?;
    let target = current_target(true, &selection, revision)?;
    let keys = normalize_keys(keys)?;
    if selection.contains_key(&keys) { return Err(RemoteError::KeyMatchesManagement); }
    let (_, etag) = selection.keys_etag.take().filter(|(id, _)| *id == snapshot).ok_or(RemoteError::Conflict)?;
    save_keys(&target, etag, &keys).await
}

fn normalize_keys(keys: Vec<String>) -> Result<Vec<String>, RemoteError> {
    if keys.is_empty() || keys.len() > 512 { return Err(RemoteError::InvalidKeys); }
    let mut unique = HashSet::with_capacity(keys.len());
    keys.into_iter().map(|key| {
        let key = key.trim().to_string();
        if key.is_empty() || key.len() > 1024 || !key.bytes().all(|b| b.is_ascii_graphic()) || !unique.insert(key.clone()) {
            Err(RemoteError::InvalidKeys)
        } else { Ok(key) }
    }).collect()
}

#[cfg(test)]
#[path = "remote_cpa_tests.rs"]
mod tests;
