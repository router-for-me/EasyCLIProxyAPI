mod accounts;
mod agent;
mod bridge;
#[cfg(test)]
mod lifecycle_tests;
pub mod manual_auth;
mod prompt;
mod request_pool;
mod rpc;
mod tool_transport;
pub use bridge::restore;
pub use tool_transport::run_helper as run_mcp_helper;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const REASONING_LEVELS: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max", "auto"];
const CLI_CACHE_TTL: Duration = Duration::from_secs(5);
const MISSING_CLI_CONNECT: &str = "Install official Antigravity CLI before connecting";

#[derive(Clone, Hash, PartialEq, Eq)]
pub(crate) struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl FileStamp {
    pub(crate) fn from_metadata(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            dev: meta.dev(),
            #[cfg(unix)]
            ino: meta.ino(),
            #[cfg(unix)]
            ctime: meta.ctime(),
            #[cfg(unix)]
            ctime_nsec: meta.ctime_nsec(),
        }
    }
}

pub(crate) fn set_private_mode(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

pub(crate) fn random_hex<const N: usize>() -> Result<String, String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    let mut out = String::with_capacity(N * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

pub(crate) enum LineRead {
    Eof,
    Line,
    PartialEof,
    Oversized,
}

pub(crate) fn read_bounded_line<R: std::io::BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    limit: usize,
) -> std::io::Result<LineRead> {
    use std::io::BufRead;
    buf.clear();
    let n = std::io::Read::take(reader, limit as u64 + 1).read_until(b'\n', buf)?;
    Ok(if n == 0 {
        LineRead::Eof
    } else if buf.len() > limit {
        LineRead::Oversized
    } else if buf.last() != Some(&b'\n') {
        LineRead::PartialEof
    } else {
        LineRead::Line
    })
}

pub(crate) fn write_atomic_private(
    destination: &Path,
    temporary: &Path,
    content: &[u8],
    sync_create_new: bool,
    remember: bool,
    replace_error_prefix: Option<&str>,
) -> Result<(), String> {
    let result = (|| {
        if sync_create_new {
            use std::io::Write;
            let mut opts = std::fs::OpenOptions::new();
            opts.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(temporary).map_err(|e| e.to_string())?;
            file.write_all(content).and_then(|_| file.sync_all()).map_err(|e| e.to_string())?;
        } else {
            ecpa_core::write_codex_private_file(temporary, content)?;
        }
        ecpa_core::replace_file_atomically(temporary, destination).map_err(|e| match replace_error_prefix {
            Some(prefix) => format!("{prefix}: {e}"),
            None => e.to_string(),
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    } else if remember {
        ecpa_core::remember_software_write(destination, content);
    }
    result
}

struct AcpLifecycleHooks;

impl ecpa_core::runtime::LocalBridgeHooks for AcpLifecycleHooks {
    fn prepare_for_local(&self, app: &ecpa_core::runtime::AppHandle) {
        if let Some(s) = app.try_state::<AcpState>() { s.prepare_for_local(); }
    }
    fn restore(&self, app: ecpa_core::runtime::AppHandle) {
        ecpa_core::runtime::async_runtime::spawn(restore(app));
    }
    fn suspend_for_remote(&self, app: &ecpa_core::runtime::AppHandle) {
        if let Some(s) = app.try_state::<AcpState>() { s.suspend_for_remote(); }
    }
    fn shutdown(&self, app: &ecpa_core::runtime::AppHandle) {
        if let Some(s) = app.try_state::<AcpState>() { s.shutdown(); }
    }
}

pub(crate) fn find_antigravity_cli(app: &ecpa_core::runtime::AppHandle, home: &Path) -> Option<PathBuf> {
    app.try_state::<ecpa_core::runtime::RegisteredAgentHooks>()
        .and_then(|hooks| hooks.0.find_antigravity_cli(home))
}

pub fn register_lifecycle_hooks(app: &ecpa_core::runtime::AppHandle) {
    app.manage(ecpa_core::runtime::RegisteredLocalBridgeHooks(Arc::new(AcpLifecycleHooks)));
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn set_acp_upstream_enabled(app: ecpa_core::runtime::AppHandle, enabled: bool) -> Result<AcpStatus, String> {
    bridge::set_acp_upstream_enabled(app, enabled).await
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AccountAuthState {
    #[default]
    Unknown,
    Ready,
    AuthRequired,
    Error,
}

#[derive(Clone, Default)]
pub(crate) struct AccountRuntime {
    pub auth_state: AccountAuthState,
    pub models: Vec<AcpModel>,
    pub last_verified_at: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountRuntimeSnapshot {
    pub auth_state: AccountAuthState,
    pub model_count: usize,
    pub last_verified_at: Option<u64>,
    pub last_error: Option<String>,
    pub active_requests: usize,
    pub live_sessions: usize,
    pub operating: bool,
    pub cooldowns: Vec<request_pool::CooldownSnapshot>,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpStatus {
    executable: Option<String>,
    profile: String,
    authenticated: bool,
    busy: bool,
    operation: String,
    models: Vec<AcpModel>,
    selected_model: String,
    error: Option<String>,
    latest_probe: Option<ProbeResult>,
    upstream_enabled: bool,
    upstream_url: Option<String>,
    accounts: Vec<accounts::Account>,
    active_account: String,
    pool_settings: request_pool::PoolSettings,
    active_requests: usize,
    live_sessions: usize,
    account_runtime: BTreeMap<String, AccountRuntimeSnapshot>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct AcpModel {
    id: String,
    name: String,
    #[serde(default, rename = "reasoningLevels")]
    reasoning_levels: Vec<String>,
    #[serde(skip)]
    reasoning_variants: BTreeMap<String, String>,
}

struct ModelsCacheEntry {
    gen: u64,
    pool_enabled: bool,
    authenticated: bool,
    accounts_ptr: usize,
    accounts_len: usize,
    accounts_enabled_mask: u64,
    models_ptr: usize,
    models_len: usize,
    models_sig: u64,
    active_account: String,
    result: Arc<Vec<AcpModel>>,
}

#[derive(Default)]
pub struct AcpState {
    status: Mutex<AcpStatus>,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
    bridge: Mutex<Option<bridge::Runtime>>,
    bridge_transition: tokio::sync::Mutex<()>,
    agents: agent::Sessions,
    request_pool: request_pool::Pool,
    manual_auth: manual_auth::ManualAuth,
    operating_accounts: Mutex<BTreeSet<String>>,
    account_runtime: Mutex<HashMap<String, AccountRuntime>>,
    models_generation: AtomicU64,
    aggregated_models_cache: Mutex<Option<ModelsCacheEntry>>,
    cli_cache: Mutex<Option<(Instant, PathBuf, Option<PathBuf>)>>,
}

fn accounts_enabled_mask(accounts: &[accounts::Account]) -> u64 {
    accounts.iter().enumerate().fold(0_u64, |mask, (i, a)| {
        mask | (u64::from(a.enabled) << (i & 63))
    })
}

fn models_sig(models: &[AcpModel]) -> u64 {
    let mut sig = models.len() as u64;
    for m in models {
        sig = sig.rotate_left(7) ^ (m.id.len() as u64) ^ ((m.reasoning_levels.len() as u64) << 16);
        for &b in m.id.as_bytes() {
            sig = sig.wrapping_mul(0x100000001b3) ^ u64::from(b);
        }
    }
    sig
}

impl AcpState {
    fn bump_models_generation(&self) {
        self.models_generation.fetch_add(1, Ordering::AcqRel);
    }

    fn cached_cli(&self, app: &ecpa_core::runtime::AppHandle, home: &Path, force: bool) -> Option<PathBuf> {
        if !force {
            if let Ok(cache) = self.cli_cache.lock() {
                if let Some((at, cached_home, path)) = cache.as_ref() {
                    if cached_home == home && at.elapsed() < CLI_CACHE_TTL && path.as_ref().is_none_or(|p| p.exists()) {
                        return path.clone();
                    }
                }
            }
        }
        let found = find_antigravity_cli(app, home);
        if let Ok(mut cache) = self.cli_cache.lock() {
            *cache = Some((Instant::now(), home.to_path_buf(), found.clone()));
        }
        found
    }

    pub(crate) fn cancel_interactive(&self) {
        if let Ok(guard) = self.cancel.lock() {
            if let Some(cancel) = guard.as_ref() {
                cancel.store(true, Ordering::Release);
            }
        }
    }

    pub(crate) fn cancel(&self) {
        self.request_pool.cancel();
        self.cancel_interactive();
    }

    pub fn shutdown(&self) {
        self.cancel();
        self.agents.clear();
        if let Ok(mut runtime) = self.bridge.lock() {
            runtime.take();
        }
    }

    pub fn suspend_for_remote(&self) {
        self.shutdown();
        let _ = self.request_pool.set_root(None);
        if let Ok(mut status) = self.status.lock() {
            status.upstream_url = None;
            status.error = None;
        }
        self.bump_models_generation();
    }

    pub fn prepare_for_local(&self) {
        self.request_pool.mark_running();
        if let Ok(mut status) = self.status.lock() {
            status.error = None;
        }
    }

    pub(crate) fn bridge_gate(&self) -> Result<(bool, bool, Option<String>), String> {
        let status = self.status.lock().map_err(|_| "ACP state unavailable")?;
        Ok((status.upstream_enabled, status.authenticated, status.executable.clone()))
    }

    fn snapshot(&self) -> Result<AcpStatus, String> {
        let mut status = self.status.lock().map_err(|_| "ACP state unavailable")?.clone();
        self.populate_telemetry(&mut status);
        Ok(status)
    }

    fn populate_telemetry(&self, status: &mut AcpStatus) {
        status.pool_settings = self.request_pool.settings();
        status.active_requests = self.request_pool.active_count();
        status.live_sessions = self.agents.total_live();
        let active_by = self.request_pool.active_counts_by_account();
        let live_by = self.agents.live_counts_by_account();
        let cooldowns_by = self.request_pool.cooldowns_by_account();
        let operating = self.operating_accounts.lock().ok();
        let runtime_map = self.account_runtime.lock().ok();

        let mut ids: BTreeSet<String> = status.accounts.iter().map(|a| a.id.clone()).collect();
        if !status.active_account.is_empty() { ids.insert(status.active_account.clone()); }
        if let Some(rt) = &runtime_map { ids.extend(rt.keys().cloned()); }
        ids.extend(active_by.keys().cloned());
        ids.extend(live_by.keys().cloned());
        ids.extend(cooldowns_by.keys().cloned());

        status.account_runtime = ids
            .into_iter()
            .map(|id| {
                let rt = runtime_map.as_ref().and_then(|m| m.get(&id));
                let active_auth = id == status.active_account && status.authenticated;
                let auth_state = match rt.map(|r| r.auth_state) {
                    Some(AccountAuthState::Unknown) | None if active_auth => AccountAuthState::Ready,
                    Some(s) => s,
                    None => AccountAuthState::Unknown,
                };
                let model_count = rt.map(|r| r.models.len()).filter(|&n| n > 0).unwrap_or(if active_auth { status.models.len() } else { 0 });
                let snap = AccountRuntimeSnapshot {
                    auth_state,
                    model_count,
                    last_verified_at: rt.and_then(|r| r.last_verified_at),
                    last_error: rt.and_then(|r| r.last_error.clone()),
                    active_requests: active_by.get(&id).copied().unwrap_or(0),
                    live_sessions: live_by.get(&id).copied().unwrap_or(0),
                    operating: operating.as_ref().is_some_and(|set| set.contains(&id)),
                    cooldowns: cooldowns_by.get(&id).cloned().unwrap_or_default(),
                };
                (id, snap)
            })
            .collect();
    }

    pub(crate) fn aggregated_models(&self) -> Arc<Vec<AcpModel>> {
        let pool_enabled = self.request_pool.is_enabled();
        let gen = self.models_generation.load(Ordering::Acquire);
        let Ok(status) = self.status.lock() else { return Arc::new(Vec::new()) };
        let accounts_ptr = status.accounts.as_ptr() as usize;
        let accounts_len = status.accounts.len();
        let mask = accounts_enabled_mask(&status.accounts);
        let models_ptr = status.models.as_ptr() as usize;
        let models_len = status.models.len();
        let msig = models_sig(&status.models);
        if let Ok(cache) = self.aggregated_models_cache.lock() {
            if let Some(c) = cache.as_ref() {
                if c.gen == gen
                    && c.pool_enabled == pool_enabled
                    && c.authenticated == status.authenticated
                    && c.accounts_ptr == accounts_ptr
                    && c.accounts_len == accounts_len
                    && c.accounts_enabled_mask == mask
                    && c.models_ptr == models_ptr
                    && c.models_len == models_len
                    && c.models_sig == msig
                    && c.active_account == status.active_account
                {
                    return Arc::clone(&c.result);
                }
            }
        }
        let result = Arc::new(self.compute_aggregated_models_locked(&status, pool_enabled));
        if let Ok(mut cache) = self.aggregated_models_cache.lock() {
            *cache = Some(ModelsCacheEntry {
                gen,
                pool_enabled,
                authenticated: status.authenticated,
                accounts_ptr,
                accounts_len,
                accounts_enabled_mask: mask,
                models_ptr,
                models_len,
                models_sig: msig,
                active_account: status.active_account.clone(),
                result: Arc::clone(&result),
            });
        }
        result
    }

    fn compute_aggregated_models_locked(&self, status: &AcpStatus, pool_enabled: bool) -> Vec<AcpModel> {
        if !pool_enabled {
            return status.models.clone();
        }
        let runtime_guard = self.account_runtime.lock().ok();
        let mut merged: Vec<AcpModel> = Vec::new();
        let mut index_by_id: BTreeMap<String, usize> = BTreeMap::new();
        let mut push_models = |models: &[AcpModel]| {
            for model in models {
                if let Some(&idx) = index_by_id.get(&model.id) {
                    let existing = &mut merged[idx];
                    for (level, variant) in &model.reasoning_variants {
                        existing.reasoning_variants.entry(level.clone()).or_insert_with(|| variant.clone());
                    }
                    existing.reasoning_levels = REASONING_LEVELS
                        .iter()
                        .filter(|l| existing.reasoning_variants.contains_key(**l))
                        .map(|l| (*l).to_string())
                        .collect();
                } else {
                    index_by_id.insert(model.id.clone(), merged.len());
                    merged.push(model.clone());
                }
            }
        };
        let active_enabled = status.accounts.is_empty()
            || status.accounts.iter().any(|a| a.enabled && a.id == status.active_account);
        if status.authenticated && active_enabled {
            push_models(&status.models);
        }
        if let Some(runtime_map) = runtime_guard.as_deref() {
            for account in status.accounts.iter().filter(|a| a.enabled) {
                if let Some(rt) = runtime_map.get(&account.id) {
                    if rt.auth_state == AccountAuthState::Ready && !rt.models.is_empty() {
                        push_models(&rt.models);
                    }
                }
            }
        }
        if merged.is_empty() && status.authenticated {
            return status.models.clone();
        }
        merged
    }

    #[cfg(test)]
    pub(crate) fn aggregated_models_uncached(&self) -> Vec<AcpModel> {
        let Ok(status) = self.status.lock().map(|g| g.clone()) else { return Vec::new() };
        self.compute_aggregated_models_locked(&status, self.request_pool.is_enabled())
    }

    pub(crate) fn has_ready_pool_account(&self) -> bool {
        let Ok(status) = self.status.lock() else { return false };
        let active_enabled = status.accounts.is_empty()
            || status.accounts.iter().any(|a| a.enabled && a.id == status.active_account);
        if status.authenticated && active_enabled {
            return true;
        }
        let Ok(runtime_map) = self.account_runtime.lock() else { return false };
        status.accounts.iter().any(|a| {
            a.enabled && runtime_map.get(&a.id).is_some_and(|rt| rt.auth_state == AccountAuthState::Ready && !rt.models.is_empty())
        })
    }

    pub(crate) fn record_account_verified(&self, account_id: &str, models: Vec<AcpModel>) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        if let Ok(mut runtime) = self.account_runtime.lock() {
            runtime.insert(account_id.to_string(), AccountRuntime {
                auth_state: AccountAuthState::Ready,
                models,
                last_verified_at: Some(now),
                last_error: None,
            });
        }
        self.bump_models_generation();
        self.request_pool.reset_cooldown(Some(account_id));
    }

    fn set_account_issue(&self, account_id: &str, auth_state: AccountAuthState, error: String) {
        if let Ok(mut runtime) = self.account_runtime.lock() {
            let entry = runtime.entry(account_id.to_string()).or_default();
            entry.auth_state = auth_state;
            entry.last_error = Some(error);
        }
        self.bump_models_generation();
    }

    pub(crate) fn record_account_auth_required(&self, account_id: &str, error: String) {
        self.set_account_issue(account_id, AccountAuthState::AuthRequired, error);
    }

    pub(crate) fn record_account_error(&self, account_id: &str, error: String) {
        self.set_account_issue(account_id, AccountAuthState::Error, error);
    }

    pub(crate) fn clear_account_runtime(&self, account_id: &str) {
        if let Ok(mut runtime) = self.account_runtime.lock() {
            runtime.remove(account_id);
        }
        self.bump_models_generation();
        self.request_pool.remove_account(account_id);
    }

    pub(crate) fn reset_account_health(&self, account_id: Option<&str>) {
        if let Ok(mut runtime) = self.account_runtime.lock() {
            let reset = |e: &mut AccountRuntime| {
                if matches!(e.auth_state, AccountAuthState::AuthRequired | AccountAuthState::Error) {
                    e.auth_state = AccountAuthState::Unknown;
                }
                e.last_error = None;
            };
            match account_id {
                Some(t) => if let Some(e) = runtime.get_mut(t) { reset(e); },
                None => runtime.values_mut().for_each(reset),
            }
        }
        self.bump_models_generation();
        self.request_pool.reset_cooldown(account_id);
    }
}

fn acquire_account_lock(state: &AcpState, account_id: &str) -> Result<(), String> {
    let mut operating = state.operating_accounts.lock().map_err(|_| "ACP state unavailable")?;
    if state.request_pool.active_for(account_id) > 0 {
        return Err("This ACP account has active API requests; wait for them to finish".into());
    }
    if !operating.insert(account_id.to_string()) {
        return Err("An ACP operation is already running".into());
    }
    if state.request_pool.active_for(account_id) > 0 {
        operating.remove(account_id);
        return Err("This ACP account has active API requests; wait for them to finish".into());
    }
    Ok(())
}

fn release_account_lock(state: &AcpState, account_id: &str) {
    if let Ok(mut operating) = state.operating_accounts.lock() {
        operating.remove(account_id);
    }
    state.request_pool.wake_waiters();
}

enum AccountLockOwner<'a> {
    App(ecpa_core::runtime::AppHandle),
    State(&'a AcpState),
}

struct AccountExclusiveGuard<'a> {
    owner: AccountLockOwner<'a>,
    account_id: String,
}

impl Drop for AccountExclusiveGuard<'_> {
    fn drop(&mut self) {
        match &self.owner {
            AccountLockOwner::App(app) => release_account_lock(app.state::<AcpState>().inner(), &self.account_id),
            AccountLockOwner::State(state) => release_account_lock(state, &self.account_id),
        }
    }
}

fn lock_account_exclusive(app: &ecpa_core::runtime::AppHandle, account_id: &str) -> Result<AccountExclusiveGuard<'static>, String> {
    acquire_account_lock(app.state::<AcpState>().inner(), account_id)?;
    Ok(AccountExclusiveGuard { owner: AccountLockOwner::App(app.clone()), account_id: account_id.into() })
}

fn lock_account_state<'a>(state: &'a AcpState, account_id: &str) -> Result<AccountExclusiveGuard<'a>, String> {
    acquire_account_lock(state, account_id)?;
    Ok(AccountExclusiveGuard { owner: AccountLockOwner::State(state), account_id: account_id.into() })
}

fn profile(base: &Path) -> PathBuf { base.join("acp/antigravity") }

fn prepare_profile(profile: &Path) -> Result<(), String> {
    accounts::safe_path(profile)?;
    for name in ["workspace", ".gemini", "selected-model.json"] {
        accounts::safe_path(&profile.join(name))?;
    }
    std::fs::create_dir_all(profile.join("workspace")).map_err(|e| e.to_string())?;
    set_private_mode(profile, 0o700)
}

fn selected_path(profile: &Path) -> PathBuf { profile.join("selected-model.json") }

fn read_selected(profile: &Path) -> Result<String, String> {
    accounts::safe_path(&selected_path(profile))?;
    match std::fs::read(selected_path(profile)) {
        Ok(bytes) => serde_json::from_slice::<String>(&bytes).map_err(|_| "Invalid ACP model settings".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("Failed to read ACP model settings: {e}")),
    }
}

fn model_variant(id: &str) -> (&str, Option<&str>) {
    match id.rsplit_once('-') {
        Some((base, level)) if !base.is_empty() && REASONING_LEVELS.contains(&level) => (base, Some(level)),
        _ => (id, None),
    }
}

fn model_list(session: &Value) -> Vec<AcpModel> {
    let mut models: Vec<_> = session["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["modelId"].as_str()?;
            Some(AcpModel {
                id: id.into(),
                name: m["name"].as_str().unwrap_or(id).into(),
                reasoning_levels: Vec::new(),
                reasoning_variants: BTreeMap::new(),
            })
        })
        .collect();
    let mut groups: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for m in &models {
        if let (base, Some(level)) = model_variant(&m.id) {
            groups.entry(base.into()).or_default().insert(level.into(), m.id.clone());
        }
    }
    for m in &models {
        if let Some(variants) = groups.get_mut(m.id.as_str()) {
            variants.insert("none".into(), m.id.clone());
        }
    }
    for m in &mut models {
        if let Some(variants) = groups.get(model_variant(&m.id).0) {
            m.reasoning_levels = REASONING_LEVELS.iter().filter(|l| variants.contains_key(**l)).map(|l| (*l).into()).collect();
            m.reasoning_variants = variants.clone();
        }
    }
    models
}

fn mark_session(state: &AcpState, session: &Value, profile: &Path) -> Result<(), String> {
    let models = model_list(session);
    if models.is_empty() {
        return Err("Official ACP server did not return available models".into());
    }
    let saved = read_selected(profile)?;
    let selected = if models.iter().any(|m| m.id == saved) {
        saved
    } else {
        session["models"]["currentModelId"]
            .as_str()
            .filter(|id| models.iter().any(|m| m.id == *id))
            .unwrap_or(&models[0].id)
            .into()
    };
    let active_id = {
        let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
        status.authenticated = true;
        status.models = models.clone();
        status.selected_model = selected;
        status.profile = profile.to_string_lossy().into_owned();
        status.active_account.clone()
    };
    state.bump_models_generation();
    if !active_id.is_empty() {
        state.record_account_verified(&active_id, models);
    }
    Ok(())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_acp_status(
    app: ecpa_core::runtime::AppHandle,
    state: ecpa_core::runtime::State<'_, AcpState>,
) -> Result<AcpStatus, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let root = profile(&ecpa_core::core_base_dir()?);
    let (upstream_enabled, pool_settings) = bridge::read_status(&root)?;
    let accounts = accounts::read_cached(&root)?;
    let profile_dir = accounts::directory_for(&root, &accounts, &accounts.active)?;
    let selected_fallback = read_selected(&profile_dir)?;
    if state.request_pool.set_settings(pool_settings.clone()) {
        state.bump_models_generation();
    }
    state.agents.set_max_live(pool_settings.max_live_sessions);
    let executable = state.cached_cli(&app, &home, false).map(|p| p.to_string_lossy().into_owned());
    let mut snapshot = {
        let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
        status.executable = executable;
        status.upstream_enabled = upstream_enabled;
        status.active_account = accounts.active.clone();
        status.accounts = accounts.accounts.clone();
        status.profile = profile_dir.to_string_lossy().into_owned();
        if !status.authenticated && !status.busy {
            status.selected_model = selected_fallback;
        }
        status.clone()
    };
    state.populate_telemetry(&mut snapshot);
    Ok(snapshot)
}

struct OperationGuard {
    app: ecpa_core::runtime::AppHandle,
    cancel: Arc<AtomicBool>,
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        let state = self.app.state::<AcpState>();
        if let Ok(mut status) = state.status.lock() {
            if let Ok(mut active) = state.cancel.lock() {
                *active = None;
            }
            status.busy = false;
            status.operation.clear();
        };
    }
}

fn begin(app: &ecpa_core::runtime::AppHandle, operation: &str) -> Result<OperationGuard, String> {
    let state = app.state::<AcpState>();
    let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
    if status.busy {
        return Err("An ACP operation is already running".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *state.cancel.lock().map_err(|_| "ACP state unavailable")? = Some(cancel.clone());
    status.busy = true;
    status.operation = operation.into();
    status.error = None;
    if operation != "request" {
        status.latest_probe = None;
    }
    Ok(OperationGuard { app: app.clone(), cancel })
}

fn resolve_target_account(root: &Path, account_id: Option<String>) -> Result<(accounts::Account, PathBuf, bool), String> {
    let registry = accounts::read_cached(root)?;
    let target_id = account_id.unwrap_or_else(|| registry.active.clone());
    let account = registry.accounts.iter().find(|a| a.id == target_id).cloned().ok_or("Unknown ACP account")?;
    let target_profile = accounts::directory_for(root, &registry, &target_id)?;
    Ok((account, target_profile, target_id == registry.active))
}

fn resolve_cli_and_proxy(
    app: &ecpa_core::runtime::AppHandle,
    account_proxy: Option<&str>,
    missing_cli_msg: &str,
) -> Result<(PathBuf, String), String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let executable = app.state::<AcpState>().cached_cli(app, &home, true).ok_or_else(|| missing_cli_msg.to_string())?;
    let global_proxy = app.state::<ecpa_core::GuiConfigState>().snapshot()?.proxy_url;
    Ok((executable, accounts::resolve_proxy(account_proxy, &global_proxy)))
}

fn fail_missing_cli(state: &AcpState, message: &str) -> Result<AcpStatus, String> {
    let result = combine_account_errors(Err(message.into()), sync_account_models(state));
    if let Err(error) = &result {
        record_error(state, error);
    }
    result
}

async fn run_account_cli_op(
    app: ecpa_core::runtime::AppHandle,
    guard: Option<OperationGuard>,
    exclusive: Option<AccountExclusiveGuard<'static>>,
    executable: PathBuf,
    target_profile: PathBuf,
    proxy: String,
    sync_on_error: bool,
    op: impl FnOnce(&AcpState, &Arc<AtomicBool>, &mut rpc::Client) -> Result<(), String> + Send + 'static,
) -> Result<AcpStatus, String> {
    let fallback_cancel = Arc::new(AtomicBool::new(false));
    ecpa_core::runtime::async_runtime::spawn_blocking(move || {
        let _exclusive = exclusive;
        let state = app.state::<AcpState>();
        let cancel = guard.as_ref().map_or(&fallback_cancel, |g| &g.cancel);
        let mut result = (|| {
            prepare_profile(&target_profile)?;
            let mut client = rpc::Client::spawn(&executable, &target_profile, &proxy)?;
            op(state.inner(), cancel, &mut client)
        })();
        if result.is_err() {
            if sync_on_error {
                result = combine_account_errors(result, sync_account_models(state.inner()));
            }
            if let Err(error) = &result {
                record_error(state.inner(), error);
            }
        }
        drop(guard);
        result?;
        get_acp_status(app.clone(), app.state::<AcpState>())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn acp_connect(app: ecpa_core::runtime::AppHandle, login: bool) -> Result<AcpStatus, String> {
    let guard = begin(&app, if login { "login" } else { "refresh" })?;
    if login && accounts::is_isolated_home(&accounts::active(&profile(&ecpa_core::core_base_dir()?))?) {
        return Err("Use the account's isolated sign-in to authorize it again".into());
    }
    connect(app, login, false, None, guard).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn switch_acp_account(app: ecpa_core::runtime::AppHandle, account_id: String) -> Result<AcpStatus, String> {
    let guard = begin(&app, "refresh")?;
    let root = profile(&ecpa_core::core_base_dir()?);
    select_account_local(app.state::<AcpState>().inner(), &root, &account_id)?;
    connect(app, false, false, None, guard).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn add_acp_account(
    app: ecpa_core::runtime::AppHandle,
    label: String,
    replace: Option<String>,
    channel_id: Option<String>,
) -> Result<AcpStatus, String> {
    let emit_app = app.clone();
    add_acp_account_with_callback(app, label, replace, move |link| {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct AcpAuthLinkEvent<'a> { channel_id: Option<&'a str>, attempt: &'a str, url: &'a str }
        emit_app
            .emit("acp-auth-link", AcpAuthLinkEvent { channel_id: channel_id.as_deref(), attempt: &link.attempt, url: &link.url })
            .map_err(|_| String::from(manual_auth::FAILED))
    })
    .await
}

pub async fn add_acp_account_with_callback(
    app: ecpa_core::runtime::AppHandle,
    label: String,
    replace: Option<String>,
    on_link: impl Fn(manual_auth::ManualLink) -> Result<(), String> + Send + Sync + 'static,
) -> Result<AcpStatus, String> {
    let guard = begin(&app, "login")?;
    let root = profile(&ecpa_core::core_base_dir()?);
    let replacement = replace.as_deref().map(|id| -> Result<_, String> {
        let registry = accounts::read_cached(&root)?;
        let target = registry.accounts.iter().find(|a| a.id == id && a.isolated).cloned()
            .ok_or("Only an isolated ACP account can sign in again")?;
        Ok((target, registry.active == id))
    }).transpose()?;
    let (executable, proxy) = resolve_cli_and_proxy(
        &app,
        replacement.as_ref().and_then(|(a, _)| a.proxy_url.as_deref()),
        "Install official Antigravity CLI before adding an account",
    )?;
    let exclusive = replacement.as_ref().map(|(t, _)| lock_account_exclusive(&app, &t.id)).transpose()?;
    let mut pending = accounts::PendingAccount::new_isolated(
        &root,
        replacement.as_ref().map_or(label.as_str(), |(a, _)| a.label.as_str()),
        replacement.is_some(),
    )?;
    let directory = pending.directory()?;
    ecpa_core::runtime::async_runtime::spawn_blocking(move || {
        let _exclusive = exclusive;
        let state = app.state::<AcpState>();
        let result = (|| {
            let login = manual_auth::TerminalLogin::resolve(&executable, &directory, &proxy, &guard.cancel)?;
            let command = login.command(&executable, &directory, &proxy)?;
            let identity = state.manual_auth.run(command, &pending.id, &guard.cancel, on_link)?;
            accounts::require_isolated_token(&directory)?;
            let mut client = rpc::Client::spawn(&executable, &directory, &proxy)?;
            let replace_id = replacement.as_ref().map(|(a, _)| a.id.as_str());
            let activate = replacement.as_ref().is_none_or(|(_, was_active)| *was_active);
            finish_manual_add_ex(state.inner(), &root, &directory, &guard.cancel, &mut client, &mut pending, identity, replace_id, activate)
        })()
        .map_err(|error| {
            let error = match pending.rollback() {
                Ok(()) => error,
                Err(cleanup) => format!("{error}; pending login data could not be isolated: {cleanup}"),
            };
            record_error(state.inner(), &error);
            error
        });
        drop(guard);
        result?;
        get_acp_status(app.clone(), app.state::<AcpState>())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[ecpa_macros::ecpa_command]
pub(crate) fn submit_acp_account_authorization(
    state: ecpa_core::runtime::State<'_, AcpState>,
    attempt: String,
    response: String,
) -> Result<(), String> {
    state.manual_auth.submit(&attempt, &response)
}

#[cfg(test)]
fn finish_manual_add(
    state: &AcpState, root: &Path, profile: &Path, cancel: &Arc<AtomicBool>,
    client: &mut rpc::Client, pending: &mut accounts::PendingAccount,
    terminal_identity: Option<String>, replace: Option<&str>,
) -> Result<(), String> {
    finish_manual_add_ex(state, root, profile, cancel, client, pending, terminal_identity, replace, true)
}

#[allow(clippy::too_many_arguments)]
fn finish_manual_add_ex(
    state: &AcpState, root: &Path, profile: &Path, cancel: &Arc<AtomicBool>,
    client: &mut rpc::Client, pending: &mut accounts::PendingAccount,
    terminal_identity: Option<String>, replace: Option<&str>, activate: bool,
) -> Result<(), String> {
    client.initialize(cancel)?;
    let session = client.session(profile, cancel);
    if cancel.load(Ordering::Acquire) {
        return Err("ACP request cancelled".into());
    }
    let session_identity = client.account_email(profile);
    if terminal_identity.as_deref().zip(session_identity.as_deref()).is_some_and(|(a, b)| !b.eq_ignore_ascii_case(a)) {
        return Err(accounts::IDENTITY_UNKNOWN.into());
    }
    let identity = session_identity.or(terminal_identity);
    let session = match session {
        Ok(s) if !model_list(&s).is_empty() => s,
        _ if replace.is_none() && identity.is_some() => {
            pending.commit_replacing(identity, None, false)?;
            return Err("Account saved; connection not verified: Antigravity did not provide usable models".into());
        }
        _ => return Err("Antigravity did not verify the isolated ACP connection".into()),
    };
    let models = model_list(&session);
    pending.commit_replacing(identity, replace, activate)?;
    let committed_id = pending.id.clone();
    if let Some(old_id) = replace {
        state.agents.abandon_account(old_id);
        state.clear_account_runtime(old_id);
    }
    state.record_account_verified(&committed_id, models);
    let discovered = if activate {
        (|| {
            match replace {
                Some(old_id) => reset_account_for(state, old_id)?,
                None => reset_active_status_only(state)?,
            }
            refresh_account_identity(state, root)?;
            mark_session(state, &session, profile)
        })()
    } else {
        refresh_account_identity(state, root)
    };
    if discovered.is_err() && activate {
        let _ = reset_active_status_only(state);
    }
    let result = combine_account_errors(discovered, sync_account_models(state));
    match replace {
        Some(id) => combine_account_errors(result, accounts::archive_replaced(root, id)),
        None => result,
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn relogin_acp_account(app: ecpa_core::runtime::AppHandle, account_id: Option<String>) -> Result<AcpStatus, String> {
    let guard = begin(&app, "login")?;
    let root = profile(&ecpa_core::core_base_dir()?);
    let (target, target_profile, is_active) = resolve_target_account(&root, account_id)?;
    if target.isolated || accounts::is_isolated_home(&target_profile) {
        return Err("Use the account's isolated sign-in to authorize it again".into());
    }
    let exclusive = lock_account_exclusive(&app, &target.id)?;
    clear_account_for(&app, &target.id)?;
    if is_active {
        let res = connect(app, true, true, None, guard).await;
        drop(exclusive);
        return res;
    }
    let Ok((executable, proxy)) = resolve_cli_and_proxy(&app, target.proxy_url.as_deref(), MISSING_CLI_CONNECT) else {
        let res = fail_missing_cli(app.state::<AcpState>().inner(), MISSING_CLI_CONNECT);
        drop(exclusive);
        return res;
    };
    let (target_id, profile_for_op) = (target.id, target_profile.clone());
    run_account_cli_op(app, Some(guard), Some(exclusive), executable, target_profile, proxy, false, move |state, cancel, client| {
        relogin_profile_for(state, &root, &target_id, &profile_for_op, cancel, client)
    })
    .await
}

fn relogin_profile_for(
    state: &AcpState, root: &Path, account_id: &str, target_profile: &Path,
    cancel: &Arc<AtomicBool>, client: &mut rpc::Client,
) -> Result<(), String> {
    let mut maintenance = sync_account_models(state);
    let action = (|| {
        client.initialize(cancel)?;
        client.logout(cancel)?;
        accounts::set_email(root, account_id, None)?;
        client.call("authenticate", json!({"methodId":"oauth-personal"}), cancel, |_| {})?;
        accounts::mark_saved_by_id(root, account_id)?;
        if let Some(email) = client.account_email(target_profile) {
            accounts::set_email(root, account_id, Some(email))?;
        }
        let session = client.session(target_profile, cancel)?;
        let models = model_list(&session);
        if models.is_empty() {
            return Err("Official ACP server did not return available models".into());
        }
        state.record_account_verified(account_id, models);
        if let Some(email) = client.account_email(target_profile) {
            accounts::set_email(root, account_id, Some(email))?;
        }
        refresh_account_identity(state, root)?;
        maintenance = combine_account_errors(std::mem::replace(&mut maintenance, Ok(())), sync_account_models(state));
        Ok(())
    })();
    let mut result = combine_account_errors(action, maintenance);
    if result.is_err() {
        result = combine_account_errors(result, reset_account_for(state, account_id));
        result = combine_account_errors(result, sync_account_models(state));
    }
    if let Err(error) = &result {
        record_error(state, error);
    }
    result
}

#[ecpa_macros::ecpa_command]
pub(crate) fn rename_acp_account(app: ecpa_core::runtime::AppHandle, account_id: String, label: String) -> Result<AcpStatus, String> {
    let guard = begin(&app, "rename")?;
    accounts::rename(&profile(&ecpa_core::core_base_dir()?), &account_id, &label)?;
    drop(guard);
    get_acp_status(app.clone(), app.state::<AcpState>())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn update_acp_account_settings(
    app: ecpa_core::runtime::AppHandle,
    account_id: String,
    patch: accounts::AccountSettingsPatch,
) -> Result<AcpStatus, String> {
    let root = profile(&ecpa_core::core_base_dir()?);
    accounts::update_settings(&root, &account_id, &patch)?;
    let state = app.state::<AcpState>();
    let _ = refresh_account_identity(state.inner(), &root);
    state.request_pool.wake_waiters();
    sync_account_models(state.inner())?;
    get_acp_status(app.clone(), state)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn update_acp_pool_settings(
    app: ecpa_core::runtime::AppHandle,
    settings: request_pool::PoolSettings,
) -> Result<AcpStatus, String> {
    settings.validate()?;
    let root = profile(&ecpa_core::core_base_dir()?);
    bridge::save_pool_settings(&root, &settings)?;
    let state = app.state::<AcpState>();
    if state.request_pool.set_settings(settings.clone()) {
        state.bump_models_generation();
    }
    state.agents.set_max_live(settings.max_live_sessions);
    if state.bridge.lock().map_err(|_| "ACP bridge state unavailable")?.is_some() {
        state.request_pool.set_root(settings.account_pool.then_some(root))?;
        state.bump_models_generation();
        sync_account_models(state.inner())?;
    }
    get_acp_status(app.clone(), state)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn reset_acp_account_cooldown(app: ecpa_core::runtime::AppHandle, account_id: Option<String>) -> Result<AcpStatus, String> {
    let state = app.state::<AcpState>();
    state.reset_account_health(account_id.as_deref());
    get_acp_status(app.clone(), state)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn remove_acp_account(app: ecpa_core::runtime::AppHandle, account_id: String) -> Result<AcpStatus, String> {
    let guard = begin(&app, "remove")?;
    let root = profile(&ecpa_core::core_base_dir()?);
    remove_account_local(app.state::<AcpState>().inner(), &root, &account_id)?;
    drop(guard);
    get_acp_status(app.clone(), app.state::<AcpState>())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn logout_acp_account(app: ecpa_core::runtime::AppHandle, account_id: Option<String>) -> Result<AcpStatus, String> {
    const MISSING_CLI: &str = "Install official Antigravity CLI to sign out. You can still remove the local account record.";
    let guard = begin(&app, "logout")?;
    let root = profile(&ecpa_core::core_base_dir()?);
    let (target, target_profile, _) = resolve_target_account(&root, account_id)?;
    let exclusive = lock_account_exclusive(&app, &target.id)?;
    clear_account_for(&app, &target.id)?;
    let Ok((executable, proxy)) = resolve_cli_and_proxy(&app, target.proxy_url.as_deref(), MISSING_CLI) else {
        let res = fail_missing_cli(app.state::<AcpState>().inner(), MISSING_CLI);
        drop(exclusive);
        return res;
    };
    let (target_id, profile_for_op) = (target.id, target_profile.clone());
    run_account_cli_op(app, Some(guard), Some(exclusive), executable, target_profile, proxy, true, move |state, cancel, client| {
        logout_session_for(state, &root, &target_id, &profile_for_op, cancel, client)
    })
    .await
}

fn verify_account_with_client(
    state: &AcpState, root: &Path, account_id: &str, account_profile: &Path,
    cancel: &Arc<AtomicBool>, client: &mut rpc::Client,
) -> Result<Vec<AcpModel>, String> {
    if let Err(error) = client.initialize(cancel) {
        state.record_account_error(account_id, error.clone());
        return Err(error);
    }
    let is_active = state.status.lock().map(|s| s.active_account == account_id).unwrap_or(false);
    match client.session(account_profile, cancel) {
        Ok(session) => {
            let models = model_list(&session);
            if models.is_empty() {
                let msg = "Official ACP server did not return available models".to_string();
                state.record_account_error(account_id, msg.clone());
                return Err(msg);
            }
            state.record_account_verified(account_id, models.clone());
            let _ = accounts::mark_saved_by_id(root, account_id);
            if let Some(email) = client.account_email(account_profile) {
                let _ = accounts::set_email(root, account_id, Some(email));
            }
            if is_active {
                let _ = mark_session(state, &session, account_profile);
            }
            Ok(models)
        }
        Err(error) => {
            let lower = error.to_ascii_lowercase();
            if ["unauthenticated", "authentication", "permission", "sign in", "oauth"].iter().any(|m| lower.contains(m)) {
                state.record_account_auth_required(account_id, error.clone());
            } else {
                state.record_account_error(account_id, error.clone());
            }
            if is_active {
                let _ = reset_account_for(state, account_id);
            }
            Err(error)
        }
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn verify_acp_account(app: ecpa_core::runtime::AppHandle, account_id: String) -> Result<AcpStatus, String> {
    let root = profile(&ecpa_core::core_base_dir()?);
    let (account, target_profile, _) = resolve_target_account(&root, Some(account_id.clone()))?;
    let (executable, proxy) = resolve_cli_and_proxy(&app, account.proxy_url.as_deref(), MISSING_CLI_CONNECT)?;
    let profile_for_op = target_profile.clone();
    run_account_cli_op(app, None, None, executable, target_profile, proxy, false, move |state, cancel, client| {
        let models = verify_account_with_client(state, &root, &account_id, &profile_for_op, cancel, client);
        combine_account_errors(models.map(|_| ()), sync_account_models(state))
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn verify_all_acp_accounts(app: ecpa_core::runtime::AppHandle) -> Result<AcpStatus, String> {
    let guard = begin(&app, "verify_all")?;
    let root = profile(&ecpa_core::core_base_dir()?);
    let (executable, global_proxy) = resolve_cli_and_proxy(&app, None, MISSING_CLI_CONNECT)?;
    let registry = accounts::read_cached(&root)?;
    let targets: Vec<_> = registry.accounts.iter().filter(|a| a.enabled && (a.saved || a.id == registry.active)).cloned().collect();
    verify_accounts_batch(&app, &root, &executable, &global_proxy, targets, guard.cancel.clone()).await?;
    let _ = sync_account_models(app.state::<AcpState>().inner());
    drop(guard);
    get_acp_status(app.clone(), app.state::<AcpState>())
}

pub(crate) async fn verify_accounts_batch(
    app: &ecpa_core::runtime::AppHandle, root: &Path, executable: &Path,
    global_proxy: &str, targets: Vec<accounts::Account>, cancel: Arc<AtomicBool>,
) -> Result<(), String> {
    let semaphore = Arc::new(tokio::sync::Semaphore::new(4));
    let mut join_set = tokio::task::JoinSet::new();
    for account in targets {
        let permit = semaphore.clone().acquire_owned().await.map_err(|_| "ACP verification queue closed".to_string())?;
        if cancel.load(Ordering::Acquire) {
            return Err("ACP request cancelled".into());
        }
        let (app, root, executable, cancel) = (app.clone(), root.to_path_buf(), executable.to_path_buf(), cancel.clone());
        let proxy = accounts::resolve_proxy(account.proxy_url.as_deref(), global_proxy);
        join_set.spawn_blocking(move || {
            let _permit = permit;
            let state = app.state::<AcpState>();
            let Ok(target_profile) = accounts::directory(&root, &account.id) else { return };
            if prepare_profile(&target_profile).is_err() { return; }
            match rpc::Client::spawn(&executable, &target_profile, &proxy) {
                Ok(mut client) => { let _ = verify_account_with_client(state.inner(), &root, &account.id, &target_profile, &cancel, &mut client); }
                Err(error) => state.record_account_error(&account.id, error),
            }
        });
    }
    while join_set.join_next().await.is_some() {}
    if cancel.load(Ordering::Acquire) {
        return Err("ACP request cancelled".into());
    }
    Ok(())
}

fn clear_active_fields(status: &mut AcpStatus) {
    status.authenticated = false;
    status.models.clear();
    status.selected_model.clear();
    status.latest_probe = None;
}

fn reset_active_status_only(state: &AcpState) -> Result<(), String> {
    {
        let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
        clear_active_fields(&mut status);
    }
    state.bump_models_generation();
    Ok(())
}

fn reset_account_for(state: &AcpState, account_id: &str) -> Result<(), String> {
    state.agents.abandon_account(account_id);
    {
        let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
        if status.active_account == account_id || status.active_account.is_empty() {
            clear_active_fields(&mut status);
        }
    }
    state.bump_models_generation();
    Ok(())
}

fn reset_account(state: &AcpState) -> Result<(), String> {
    state.agents.clear();
    reset_active_status_only(state)
}

fn refresh_account_identity(state: &AcpState, root: &Path) -> Result<(), String> {
    let registry = accounts::read_cached(root)?;
    let directory = accounts::directory_for(root, &registry, &registry.active)?;
    {
        let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
        status.active_account = registry.active.clone();
        status.accounts = registry.accounts.clone();
        status.profile = directory.to_string_lossy().into_owned();
    }
    state.bump_models_generation();
    Ok(())
}

fn clear_account(app: &ecpa_core::runtime::AppHandle) -> Result<(), String> {
    let state = app.state::<AcpState>();
    reset_account(state.inner())?;
    refresh_account_identity(state.inner(), &profile(&ecpa_core::core_base_dir()?))
}

fn clear_account_for(app: &ecpa_core::runtime::AppHandle, account_id: &str) -> Result<(), String> {
    let state = app.state::<AcpState>();
    reset_account_for(state.inner(), account_id)?;
    state.clear_account_runtime(account_id);
    refresh_account_identity(state.inner(), &profile(&ecpa_core::core_base_dir()?))
}

fn sync_account_models(state: &AcpState) -> Result<(), String> {
    bridge::sync_models(state).map_err(|e| format!("ACP API provider configuration sync failed: {e}"))
}

fn combine_account_errors<T>(result: Result<T, String>, maintenance: Result<(), String>) -> Result<T, String> {
    match (result, maintenance) {
        (res, Ok(())) => res,
        (Ok(_), Err(err)) => Err(err),
        (Err(err), Err(m)) if err.contains(&m) => Err(err),
        (Err(err), Err(m)) => Err(format!("{err}; {m}")),
    }
}

fn select_account_local(state: &AcpState, root: &Path, id: &str) -> Result<(), String> {
    if !accounts::read_cached(root)?.accounts.iter().any(|a| a.id == id) {
        return Err("Unknown ACP account".into());
    }
    if state.request_pool.is_active() { reset_active_status_only(state)?; } else { reset_account(state)?; }
    let result = accounts::select(root, id).and_then(|_| refresh_account_identity(state, root));
    if result.is_err() {
        let result = combine_account_errors(result, sync_account_models(state));
        if let Err(error) = &result { record_error(state, error); }
        return result;
    }
    Ok(())
}

fn remove_account_local(state: &AcpState, root: &Path, id: &str) -> Result<(), String> {
    let _exclusive = lock_account_state(state, id)?;
    let current = accounts::read_cached(root)?.active == id;
    reset_account_for(state, id)?;
    state.clear_account_runtime(id);
    let mut result = combine_account_errors(accounts::remove(root, id).map(|_| ()), refresh_account_identity(state, root));
    if current || state.request_pool.is_active() {
        result = combine_account_errors(result, sync_account_models(state));
    }
    if let Err(error) = &result { record_error(state, error); }
    result
}

fn record_error(state: &AcpState, error: &str) {
    if let Ok(mut status) = state.status.lock() {
        status.error = Some(error.into());
    }
}

async fn connect(
    app: ecpa_core::runtime::AppHandle,
    login: bool,
    relogin: bool,
    mut pending: Option<accounts::PendingAccount>,
    guard: OperationGuard,
) -> Result<AcpStatus, String> {
    let root = profile(&ecpa_core::core_base_dir()?);
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let Some(executable) = app.state::<AcpState>().cached_cli(&app, &home, true) else {
        if pending.is_some() {
            return Err("Install official Antigravity CLI before adding an account".into());
        }
        clear_account(&app)?;
        return fail_missing_cli(app.state::<AcpState>().inner(), MISSING_CLI_CONNECT);
    };
    let (directory, account_proxy) = match pending.as_ref() {
        Some(pending) => (pending.directory()?, None),
        None => {
            let (account, dir, _) = resolve_target_account(&root, None)?;
            (dir, account.proxy_url)
        }
    };
    let global_proxy = app.state::<ecpa_core::GuiConfigState>().snapshot()?.proxy_url;
    let proxy = accounts::resolve_proxy(account_proxy.as_deref(), &global_proxy);
    ecpa_core::runtime::async_runtime::spawn_blocking(move || {
        let state = app.state::<AcpState>();
        let mut result: Result<(), String> = (|| {
            prepare_profile(&directory)?;
            let mut client = rpc::Client::spawn(&executable, &directory, &proxy)?;
            connect_profile(state.inner(), &root, &directory, login, relogin, &guard.cancel, &mut client, pending.as_mut())
        })();
        if result.is_err() {
            if let Some(p) = pending.as_mut() {
                if let Err(cleanup) = p.rollback() {
                    result = Err(format!("{}; pending login data could not be isolated: {cleanup}", result.unwrap_err()));
                }
            }
            if pending.as_ref().is_none_or(|p| accounts::read_cached(&root).is_ok_and(|r| r.active == p.id)) {
                let active_id = accounts::read_cached(&root).map(|r| r.active.clone()).unwrap_or_default();
                let reset = if !active_id.is_empty() { reset_account_for(state.inner(), &active_id) } else { reset_active_status_only(state.inner()) };
                result = combine_account_errors(result, reset);
                result = combine_account_errors(result, sync_account_models(state.inner()));
            }
            record_error(state.inner(), result.as_ref().unwrap_err());
        }
        drop(guard);
        result?;
        get_acp_status(app.clone(), app.state::<AcpState>())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
fn logout_session(state: &AcpState, root: &Path, cancel: &Arc<AtomicBool>, client: &mut rpc::Client) -> Result<(), String> {
    let registry = accounts::read_cached(root)?;
    let target_profile = accounts::directory_for(root, &registry, &registry.active)?;
    logout_session_for(state, root, &registry.active, &target_profile, cancel, client)
}

fn logout_session_for(
    state: &AcpState, root: &Path, account_id: &str, target_profile: &Path,
    cancel: &Arc<AtomicBool>, client: &mut rpc::Client,
) -> Result<(), String> {
    reset_account_for(state, account_id)?;
    state.clear_account_runtime(account_id);
    let maintenance = sync_account_models(state);
    let action = (|| {
        client.initialize(cancel)?;
        client.logout(cancel)?;
        if accounts::is_isolated_home(target_profile) {
            accounts::invalidate_cache(root);
            Ok(())
        } else {
            accounts::set_email(root, account_id, None)
        }
    })();
    let result = combine_account_errors(action, maintenance);
    if let Err(error) = &result { record_error(state, error); }
    result
}

#[cfg(test)]
fn connect_session(
    state: &AcpState, root: &Path, login: bool, relogin: bool,
    cancel: &Arc<AtomicBool>, client: &mut rpc::Client,
) -> Result<(), String> {
    connect_profile(state, root, &accounts::active(root)?, login, relogin, cancel, client, None)
}

#[allow(clippy::too_many_arguments)]
fn connect_profile(
    state: &AcpState, root: &Path, profile: &Path, login: bool, relogin: bool,
    cancel: &Arc<AtomicBool>, client: &mut rpc::Client, mut pending: Option<&mut accounts::PendingAccount>,
) -> Result<(), String> {
    let mut touches_current = pending.is_none();
    let mut maintenance = Ok(());
    let action = (|| {
        if touches_current {
            reset_account(state)?;
            maintenance = combine_account_errors(std::mem::replace(&mut maintenance, Ok(())), sync_account_models(state));
        }
        client.initialize(cancel)?;
        if relogin {
            client.logout(cancel)?;
            accounts::set_active_email(root, None)?;
        }
        let mut discovery = None;
        if login {
            client.call("authenticate", json!({"methodId":"oauth-personal"}), cancel, |_| {})?;
            if let Some(pending) = pending.as_mut() {
                let mut email = client.account_email(profile);
                if email.is_none() && accounts::read_cached(root).is_ok_and(|r| r.accounts.iter().any(|a| a.saved)) {
                    let res = client.session(profile, cancel);
                    email = client.account_email(profile);
                    if email.is_none() && cancel.load(Ordering::Acquire) {
                        return res.and(Err("ACP request cancelled".into()));
                    }
                    discovery = Some(res);
                }
                pending.commit(email)?;
                touches_current = true;
                reset_account(state)?;
                maintenance = combine_account_errors(std::mem::replace(&mut maintenance, Ok(())), sync_account_models(state));
            } else {
                accounts::mark_saved(root)?;
                if let Some(email) = client.account_email(profile) {
                    accounts::set_active_email(root, Some(email))?;
                }
            }
        }
        let session = discovery
            .unwrap_or_else(|| client.session(profile, cancel))
            .map_err(|e| if pending.is_some() { format!("Account saved; connection not verified: {e}") } else { e })?;
        refresh_account_identity(state, root)?;
        mark_session(state, &session, profile)?;
        accounts::mark_saved(root)?;
        if let Some(email) = client.account_email(profile) {
            accounts::set_active_email(root, Some(email))?;
        }
        maintenance = combine_account_errors(std::mem::replace(&mut maintenance, Ok(())), sync_account_models(state));
        Ok(())
    })();
    let mut result = combine_account_errors(action, maintenance);
    if result.is_err() && touches_current {
        result = combine_account_errors(result, reset_account(state));
        result = combine_account_errors(result, sync_account_models(state));
    }
    if let Err(error) = &result { record_error(state, error); }
    result
}

#[ecpa_macros::ecpa_command]
pub(crate) fn cancel_acp_operation(state: ecpa_core::runtime::State<'_, AcpState>) {
    state.cancel_interactive();
}

#[ecpa_macros::ecpa_command]
pub(crate) fn select_acp_model(state: ecpa_core::runtime::State<'_, AcpState>, model: String) -> Result<AcpStatus, String> {
    let available = state.aggregated_models();
    {
        let mut status = state.status.lock().map_err(|_| "ACP state unavailable")?;
        if status.busy { return Err("Wait for the current ACP operation to finish".into()); }
        if !status.models.iter().any(|m| m.id == model) && !available.iter().any(|m| m.id == model) {
            return Err("Refresh available ACP models first".into());
        }
        let profile = accounts::active(&profile(&ecpa_core::core_base_dir()?))?;
        prepare_profile(&profile)?;
        ecpa_core::write_codex_private_file(&selected_path(&profile), &serde_json::to_vec(&model).map_err(|e| e.to_string())?)?;
        status.selected_model = model;
        status.latest_probe = None;
    }
    state.snapshot()
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProbeResult {
    text: String,
    model: String,
    duration_ms: u64,
    first_text_ms: Option<u64>,
    stop_reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<String>,
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn test_acp_connection(
    app: ecpa_core::runtime::AppHandle,
    account_id: Option<String>,
    model: Option<String>,
) -> Result<ProbeResult, String> {
    let guard = begin(&app, "test")?;
    let root = profile(&ecpa_core::core_base_dir()?);
    let (target, target_profile, _) = resolve_target_account(&root, account_id)?;
    let (executable, proxy) = resolve_cli_and_proxy(&app, target.proxy_url.as_deref(), "Official Antigravity CLI not found")?;
    let model = model.filter(|m| !m.trim().is_empty()).unwrap_or_else(|| {
        app.state::<AcpState>().status.lock().map(|s| s.selected_model.clone()).unwrap_or_default()
    });
    let target_id = target.id;
    ecpa_core::runtime::async_runtime::spawn_blocking(move || {
        let started = Instant::now();
        let result: Result<ProbeResult, String> = (|| {
            prepare_profile(&target_profile)?;
            let mut client = rpc::Client::spawn(&executable, &target_profile, &proxy)?;
            client.initialize(&guard.cancel)?;
            let session = client.session(&target_profile, &guard.cancel)?;
            let discovered = model_list(&session);
            let chosen_model = if !model.is_empty() && discovered.iter().any(|m| m.id == model) {
                model
            } else {
                discovered.first().map(|m| m.id.clone()).unwrap_or(model)
            };
            client.model(&session, &chosen_model, &guard.cancel)?;
            let (mut text, mut first_text_ms) = (String::new(), None);
            let result = client.call(
                "session/prompt",
                json!({"sessionId":session["sessionId"],"prompt":[{"type":"text","text":"Reply with only ACP_OK. Do not use any tools."}]}),
                &guard.cancel,
                |u| {
                    if u["sessionUpdate"] == "agent_message_chunk" && u["content"]["type"] == "text" {
                        if let Some(part) = u["content"]["text"].as_str() {
                            first_text_ms.get_or_insert(started.elapsed().as_millis() as u64);
                            text.push_str(part);
                        }
                    }
                },
            )?;
            let stop_reason = result["stopReason"].as_str().unwrap_or("unknown").to_string();
            if stop_reason != "end_turn" || text.trim() != "ACP_OK" {
                return Err("ACP test did not return the expected complete response".into());
            }
            if !discovered.is_empty() {
                app.state::<AcpState>().record_account_verified(&target_id, discovered);
            }
            Ok(ProbeResult {
                text,
                model: chosen_model,
                duration_ms: started.elapsed().as_millis() as u64,
                first_text_ms,
                stop_reason,
                account_id: Some(target_id),
            })
        })();
        if let Ok(mut status) = app.state::<AcpState>().status.lock() {
            match &result {
                Ok(probe) => status.latest_probe = Some(probe.clone()),
                Err(error) => status.error = Some(error.clone()),
            }
        }
        drop(guard);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_only_models_with_protocol_ids() {
        let models = model_list(&json!({"models":{"availableModels":[{"modelId":"one","name":"One"},{"name":"broken"},{"modelId":"two"}]}}));
        assert_eq!(models.len(), 2);
        assert_eq!(models[1].name, "two");
    }

    #[test]
    fn profile_is_separate_from_managed_client_settings() {
        assert_eq!(profile(Path::new("data")), Path::new("data").join("acp/antigravity"));
        let command = rpc::command(Path::new("agy"), Path::new("profile"), "").unwrap();
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(args.contains(&"acp".to_string()));
        assert!(!args.iter().any(|a| a.contains("dangerously") || a.contains("CPA (")));
    }

    #[test]
    fn stale_models_are_not_silently_selected() {
        let dir = ecpa_core::unique_test_temp_path("acp-model-selection");
        prepare_profile(&dir).unwrap();
        std::fs::write(selected_path(&dir), br#""removed-model""#).unwrap();
        let state = AcpState::default();
        mark_session(&state, &json!({"models":{"availableModels":[{"modelId":"available","name":"Available"}],"currentModelId":"available"}}), &dir).unwrap();
        assert_eq!(state.snapshot().unwrap().selected_model, "available");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore]
    fn official_acp_native_probe() {
        let profile = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_PROFILE").expect("Set ECPA_ACP_PROBE_PROFILE"));
        let executable = PathBuf::from(std::env::var_os("ECPA_ACP_PROBE_CLI").expect("Set ECPA_ACP_PROBE_CLI"));
        let cancel = Arc::new(AtomicBool::new(false));
        let mut client = rpc::Client::spawn(&executable, &profile, "").unwrap();
        client.initialize(&cancel).unwrap();
        let session = client.session(&profile, &cancel).unwrap();
        let models = model_list(&session);
        assert!(!models.is_empty());
        let model = models.iter().find(|m| Some(m.id.as_str()) != session["models"]["currentModelId"].as_str()).unwrap_or(&models[0]);
        client.model(&session, &model.id, &cancel).unwrap();
        let mut text = String::new();
        let result = client.call(
            "session/prompt",
            json!({"sessionId":session["sessionId"],"prompt":[{"type":"text","text":"Reply with only ACP_OK. Do not use tools."}]}),
            &cancel,
            |u| if u["sessionUpdate"] == "agent_message_chunk" { text.push_str(u["content"]["text"].as_str().unwrap_or("")); },
        ).unwrap();
        assert_eq!(result["stopReason"], "end_turn");
        assert_eq!(text.trim(), "ACP_OK");
        println!("Official ACP native model selection and inference passed: {}", model.id);
    }
}
