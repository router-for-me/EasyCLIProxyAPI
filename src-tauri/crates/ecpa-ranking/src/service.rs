use crate::{
    crypto::{decrypt_ranking_secret, encrypt_ranking_secret, generate_credential, load_or_create_ranking_key, redact_text},
    protocol::{
        is_valid_board, is_valid_period, parse_github_avatar_url, parse_positive_i64, AvatarCatalog,
        AvatarImage, LeaderboardResponse, OverallDetails, RankingError,
        RankingHttpClient, ReportItem, BOARD_OVERALL, PERIOD_TODAY, SCHEMA_VERSION,
    },
    snapshot::{build_daily_report, summarize_ranking_models},
    storage::{
        ensure_ranking_tables, get_ranking_config, get_ranking_day_state, list_ranking_day_states,
        normalize_sync_interval_secs, parse_ranking_utc_day, read_ranking_daily_snapshot,
        record_ranking_sync_outcome, reset_ranking_state, save_ranking_config, upsert_ranking_config,
        upsert_ranking_day_state, RankingConfig, RankingDailySnapshot, RankingDayState,
        DEFAULT_RANKING_SERVICE_URL, DEFAULT_RANKING_SYNC_INTERVAL_SECS, MAX_RANKING_SYNC_INTERVAL_SECS,
        MIN_RANKING_SYNC_INTERVAL_SECS, RANKING_CONFIG_CONFLICT_ERR, RANKING_DAY_CONFLICT,
        RANKING_DAY_ERROR, RANKING_DAY_EXPIRED, RANKING_DAY_IDLE, RANKING_DAY_PENDING,
        RANKING_DAY_REGRESSION_HOLD, RANKING_DAY_RETRYING, RANKING_DAY_SYNCED, RANKING_STATE_ACTIVE,
        RANKING_STATE_AUTH_INVALID, RANKING_STATE_DISABLED, RANKING_STATE_NOT_JOINED,
        RANKING_STATE_PAUSED, RANKING_STATE_PENDING_OAUTH, RANKING_STATE_SERVER_ID_MISMATCH,
        RANKING_STATE_SERVICE_URL_MISMATCH, RANKING_STATE_WITHDRAWN,
    },
    url::validate_and_normalize_service_url,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{DateTime, Duration, TimeZone, Utc};
use reqwest::StatusCode;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak},
    time::Duration as StdDuration,
};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const DEFAULT_SYNC_INTERVAL: StdDuration = StdDuration::from_secs(DEFAULT_RANKING_SYNC_INTERVAL_SECS as u64);
const DEFAULT_STARTUP_SYNC_DELAY: StdDuration = StdDuration::from_secs(15);
const DEFAULT_LEADERBOARD_TTL_MS: i64 = 30_000;
const DEFAULT_LEADERBOARD_FORCE_COOLDOWN_MS: i64 = 3_000;
const DEFAULT_AVATAR_CATALOG_TTL_MS: i64 = 15 * 60 * 1000;
const DEFAULT_SERVER_ID_CACHE_TTL_MS: i64 = 120_000;
const DEFAULT_DAY_SUMMARY_TTL_MS: i64 = 15_000;
const REGISTRATION_REQUEST_TTL_MS: i64 = 10 * 60 * 1000;
const MAX_SYNC_BACKOFF_SECS: i64 = 30 * 60;
const BASE_SYNC_BACKOFF_SECS: i64 = 30;
const FUTURE_DAY_RETRY_DELAY_SECS: i64 = 30;
const MAX_SYNC_LOOP_JITTER_SECS: u64 = 15;
const MANUAL_SYNC_MIN_COOLDOWN_MS: i64 = 5_000;
const SERVER_ID_HEADER: &str = "X-CPA-SERVER-ID";
const RANKING_SERVICE_URL_ENV: &str = "ECPA_RANKING_SERVICE_URL";
const RANKING_STATUS_UPDATED_EVENT: &str = "ranking-status-updated";

fn internal_err(err: impl Into<String>) -> RankingError { RankingError::new("ranking_internal_error", err) }
fn lock_mu<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
fn read_rw<T>(rw: &RwLock<T>) -> RwLockReadGuard<'_, T> { rw.read().unwrap_or_else(|e| e.into_inner()) }
fn write_rw<T>(rw: &RwLock<T>) -> RwLockWriteGuard<'_, T> { rw.write().unwrap_or_else(|e| e.into_inner()) }
fn is_zero_usize(v: &usize) -> bool { *v == 0 }
fn is_zero_i64(v: &i64) -> bool { *v == 0 }

#[derive(Clone, Debug, Default, Serialize)]
pub struct RankingStatusUpdatedEvent {
    pub synced_days: Vec<String>,
    pub failed_days: Vec<String>,
    pub leaderboard_dirty: bool,
}

impl RankingStatusUpdatedEvent {
    pub(crate) fn dirty(leaderboard_dirty: bool) -> Self { Self { leaderboard_dirty, ..Self::default() } }
}

pub(crate) fn emit_ranking_status_updated(app: &ecpa_core::runtime::AppHandle, event: RankingStatusUpdatedEvent) {
    if app.host().is_ui_active() { let _ = app.emit_to("main", RANKING_STATUS_UPDATED_EVENT, event); }
}

#[derive(Clone, Debug, Serialize)]
pub struct PendingOAuthStatusDto {
    pub authorize_url: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub started_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")] pub expires_at_ms: Option<i64>,
    pub is_expired: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DaySyncStatusDto {
    pub utc_day: String, pub status: String, pub committed_revision: i64, pub committed_requests: i64,
    pub committed_tokens: i64, pub committed_models: i64,
    #[serde(skip_serializing_if = "Option::is_none")] pub committed_at_ms: Option<i64>,
    pub has_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub pending_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")] pub remote_conflict_revision: Option<i64>,
    pub local_requests: i64, pub local_tokens: i64, pub local_models: i64, pub local_source: String,
    pub pending_inbox_count: i64, pub has_ingest_gap: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub last_attempt_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")] pub next_retry_at_ms: Option<i64>,
    pub consecutive_failures: i64,
    #[serde(skip_serializing_if = "String::is_empty")] pub last_error_code: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub last_error_message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingStatusDto {
    pub service_url: String, pub is_default_service: bool, pub participation_state: String,
    pub reporting_enabled: bool, pub has_credential: bool,
    #[serde(skip_serializing_if = "String::is_empty")] pub client_id: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub display_name: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub avatar_id: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub avatar_url: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub bound_server_id: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub cpa_server_id: String,
    pub cpa_server_id_checked: bool, pub server_id_matched: bool, pub usage_ingest_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub pending_oauth: Option<PendingOAuthStatusDto>,
    #[serde(skip_serializing_if = "Option::is_none")] pub last_sync_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")] pub last_error_code: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub last_error_message: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub last_error_at_ms: Option<i64>,
    pub today: DaySyncStatusDto, pub yesterday: DaySyncStatusDto,
    pub sync_interval_seconds: i64, pub config_revision: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingLeaderboardEntryDto {
    pub rank: i64, pub client_id: String, pub display_name: String, pub avatar_id: String,
    pub avatar_url: Option<String>, pub reporting_clients: Vec<String>, pub metric: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub details: Option<OverallDetails>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingLeaderboardResponseDto {
    pub board: String, pub period: String, pub start: String, pub end: Option<String>, pub generated_at: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub my_client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub my_entry: Option<RankingLeaderboardEntryDto>,
    pub entries: Vec<RankingLeaderboardEntryDto>, pub total_entries: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingAvatarDto { pub data_url: String }

#[derive(Clone, Debug, Serialize)]
pub struct RankingPreviewSnapshotDto {
    pub utc_day: String, pub schema_version: i32, pub reporting_client: String, pub source: String,
    pub is_detail_retained: bool, pub pending_inbox_count: i64, pub has_ingest_gap: bool,
    pub total_requests: i64, pub total_tokens: i64, pub model_count: i64,
    #[serde(skip_serializing_if = "is_zero_usize")] pub dropped_models: usize,
    pub items: Vec<ReportItem>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingCompleteOutcomeDto {
    pub outcome: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub created: bool,
    #[serde(skip_serializing_if = "is_zero_i64")] pub retry_after_seconds: i64,
    #[serde(skip_serializing_if = "String::is_empty")] pub error_code: String,
    #[serde(skip_serializing_if = "String::is_empty")] pub error_message: String,
    pub status: RankingStatusDto,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingSyncResultDto {
    pub synced_days: Vec<String>, pub skipped_days: Vec<String>, pub failed_days: Vec<String>,
    pub status: RankingStatusDto,
}

impl RankingSyncResultDto {
    fn empty(status: RankingStatusDto) -> Self { Self { synced_days: vec![], skipped_days: vec![], failed_days: vec![], status } }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SyncOptions {
    pub(crate) manual: bool, pub(crate) force_conflict_override: bool, pub(crate) target_day: Option<String>,
}

#[derive(Clone)] struct CachedLeaderboard { data: LeaderboardResponse, fetched_at: DateTime<Utc>, last_forced_at: Option<DateTime<Utc>>, seq: u64 }
#[derive(Clone)] struct CachedCatalog { catalog: AvatarCatalog, fetched_at: DateTime<Utc> }
#[derive(Clone)] struct CachedDaySummary { source: String, pending_inbox_count: i64, has_ingest_gap: bool, requests: i64, tokens: i64, models: i64, fetched_at: DateTime<Utc> }
#[derive(Default)] struct RankingCache { leaderboards: HashMap<String, CachedLeaderboard>, leaderboard_floor: u64, catalogs: HashMap<String, CachedCatalog>, avatar_images: HashMap<String, AvatarImage>, day_summaries: HashMap<String, CachedDaySummary> }
#[derive(Default)] struct CachedServerId { server_id: String, checked_at: Option<DateTime<Utc>> }

#[derive(Clone)]
pub(crate) struct RankingRuntimeContext {
    pub(crate) db_root: PathBuf, pub(crate) key_path: PathBuf, pub(crate) service_url: String,
    pub(crate) proxy_url: Option<String>, pub(crate) ingest_active: bool,
    pub(crate) target: Option<ecpa_core::remote_cpa::Target>, pub(crate) local_config: Option<ecpa_core::GuiConfigFile>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DaySyncControl { Continue, HaltRound, HaltSeat }

pub(crate) struct RankingEngine {
    pub(crate) client: RankingHttpClient,
    op_mu: AsyncMutex<()>,
    unsaved_conflict_holds: Mutex<HashMap<String, RankingDayState>>,
    cache: RwLock<RankingCache>,
    in_flight: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    retry_after_until: Mutex<HashMap<PathBuf, DateTime<Utc>>>,
    leaderboard_seq: AtomicU64,
    server_ids: Mutex<HashMap<PathBuf, CachedServerId>>,
    initialized_roots: Mutex<HashSet<PathBuf>>,
    wake: Arc<Notify>,
    now_override: Option<Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>>,
    server_id_override: Option<Arc<dyn Fn() -> Result<String, String> + Send + Sync>>,
}

impl Default for RankingEngine {
    fn default() -> Self {
        Self {
            client: RankingHttpClient::default(), op_mu: AsyncMutex::new(()),
            unsaved_conflict_holds: Mutex::new(HashMap::new()), cache: RwLock::new(RankingCache::default()),
            in_flight: Mutex::new(HashMap::new()), retry_after_until: Mutex::new(HashMap::new()),
            leaderboard_seq: AtomicU64::new(0), server_ids: Mutex::new(HashMap::new()),
            initialized_roots: Mutex::new(HashSet::new()), wake: Arc::new(Notify::new()),
            now_override: None, server_id_override: None,
        }
    }
}

pub struct RankingState {
    pub(crate) engine: Arc<RankingEngine>,
    shutdown: Mutex<Option<CancellationToken>>,
}

impl Default for RankingState {
    fn default() -> Self { Self { engine: Arc::new(RankingEngine::default()), shutdown: Mutex::new(None) } }
}

impl RankingState {
    pub(crate) fn wake(&self) { self.engine.wake.notify_one(); }
    pub(crate) fn stop(&self) { if let Some(t) = lock_mu(&self.shutdown).take() { t.cancel(); } }
}

pub(crate) fn normalize_server_id(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.len() != 36 { return None; }
    let parsed = Uuid::parse_str(t).ok()?;
    (!parsed.is_nil()).then(|| parsed.hyphenated().to_string())
}

pub(crate) fn configured_ranking_service_url() -> Result<String, RankingError> {
    validate_and_normalize_service_url(&std::env::var(RANKING_SERVICE_URL_ENV).unwrap_or_default())
}

pub(crate) async fn resolve_runtime_context(
    remote: &ecpa_core::remote_cpa::RemoteCpaState, gui_config: &ecpa_core::GuiConfigState, target_revision: Option<u32>,
) -> Result<RankingRuntimeContext, RankingError> {
    let target = remote.usage_target(target_revision).await.map_err(|e| RankingError::new("cpa_target_changed", e))?;
    let base_dir = ecpa_core::core_base_dir().map_err(internal_err)?;
    let db_root = ecpa_usage::database_root(base_dir.join("usage-records"), target.as_ref());
    let key_path = base_dir.join("ranking.key");
    let service_url = configured_ranking_service_url()?;
    let local_cfg = gui_config.snapshot().ok();
    let proxy_url = local_cfg.as_ref().map(ecpa_core::network_proxy::resolve).filter(|s| !s.trim().is_empty());
    let ingest_active = target.is_some() || local_cfg.as_ref().map(|c| c.usage_statistics_enabled).unwrap_or(true);
    Ok(RankingRuntimeContext { db_root, key_path, service_url, proxy_url, ingest_active, target, local_config: local_cfg })
}

async fn fetch_live_cpa_server_id(ctx: &RankingRuntimeContext) -> Result<String, String> {
    let builder = if let Some(target) = ctx.target.as_ref() {
        target.request(reqwest::Method::GET, "server/server-id").map_err(|e| format!("Failed to prepare remote server-id request: {e:?}"))?
    } else {
        let cfg = ctx.local_config.as_ref().ok_or_else(|| "Local CPA configuration unavailable".to_string())?;
        ecpa_core::management_api::management_http_client()?
            .get(ecpa_core::management_api::management_endpoint(cfg, "server/server-id")?)
            .header(reqwest::header::AUTHORIZATION, ecpa_core::management_api::management_authorization(cfg)?)
    };
    let resp = builder.timeout(StdDuration::from_secs(6)).send().await.map_err(|e| format!("CPA management request failed: {}", e.without_url()))?;
    let status = resp.status();
    if matches!(status, StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED) { return Ok(String::new()); }
    if !status.is_success() { return Err(format!("CPA returned HTTP {}", status.as_u16())); }
    let header_id = resp.headers().get(SERVER_ID_HEADER).and_then(|v| v.to_str().ok()).and_then(normalize_server_id);
    let body = resp.text().await.unwrap_or_default();
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
        let raw = json.get("server-id").or_else(|| json.get("server_id")).and_then(|v| v.as_str()).unwrap_or("");
        if let Some(norm) = normalize_server_id(raw) { return Ok(norm); }
        return Ok(if raw.trim().is_empty() { header_id.unwrap_or_default() } else { String::new() });
    }
    Ok(header_id.unwrap_or_default())
}

fn clear_pending_registration(cfg: &mut RankingConfig) {
    cfg.pending_request_id.clear(); cfg.pending_authorize_url.clear();
    cfg.pending_started_at_ms = None; cfg.pending_expires_at_ms = None;
}
fn clear_config_error(cfg: &mut RankingConfig) {
    cfg.last_error_code.clear(); cfg.last_error_message.clear(); cfg.last_error_at_ms = None;
}
fn set_config_error(cfg: &mut RankingConfig, code: String, message: String, now_ms: i64) {
    cfg.last_error_code = code; cfg.last_error_message = message; cfg.last_error_at_ms = Some(now_ms); cfg.updated_at_ms = now_ms;
}
fn clear_day_pending(day: &mut RankingDayState) {
    day.pending_revision = None; day.pending_digest.clear(); day.pending_payload_json.clear();
}

impl RankingEngine {
    #[cfg(test)]
    pub(crate) fn with_test_hooks(
        github_avatar_origin: Option<String>,
        now_override: Option<Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>>,
        server_id_override: Option<Arc<dyn Fn() -> Result<String, String> + Send + Sync>>,
    ) -> Self {
        let mut engine = Self::default();
        if let Some(origin) = github_avatar_origin { engine.client.github_avatar_origin = origin; }
        engine.now_override = now_override;
        engine.server_id_override = server_id_override;
        engine
    }

    fn now(&self) -> DateTime<Utc> { self.now_override.as_ref().map_or_else(Utc::now, |f| f()) }

    fn acquire_in_flight_lock(&self, key: &str) -> Arc<AsyncMutex<()>> {
        let mut map = lock_mu(&self.in_flight);
        if let Some(existing) = map.get(key).and_then(Weak::upgrade) { return existing; }
        if map.len() > 128 { map.retain(|_, w| w.strong_count() > 0); }
        let lock = Arc::new(AsyncMutex::new(()));
        map.insert(key.to_string(), Arc::downgrade(&lock));
        lock
    }

    pub(crate) fn remaining_retry_after(&self, db_root: &Path) -> Option<StdDuration> {
        let now = self.now();
        let mut map = lock_mu(&self.retry_after_until);
        let until = *map.get(db_root)?;
        let ms = (until - now).num_milliseconds();
        if ms > 0 { Some(StdDuration::from_millis(ms as u64)) } else { map.remove(db_root); None }
    }

    fn record_retry_after(&self, db_root: &Path, secs: i64) {
        if secs <= 0 { return; }
        let until = self.now() + Duration::seconds(secs.min(MAX_SYNC_BACKOFF_SECS));
        let mut map = lock_mu(&self.retry_after_until);
        match map.get_mut(db_root) {
            Some(ex) if *ex < until => *ex = until,
            Some(_) => {}
            None => { map.insert(db_root.to_path_buf(), until); }
        }
    }

    fn clear_retry_after(&self, db_root: &Path) { lock_mu(&self.retry_after_until).remove(db_root); }

    fn ensure_root_initialized(&self, root: &Path) -> Result<(), RankingError> {
        if !lock_mu(&self.initialized_roots).contains(root) {
            ecpa_usage::initialize_usage_storage_at(root).map_err(internal_err)?;
            ecpa_usage::with_usage_database_at(root, |conn| ensure_ranking_tables(conn)).map_err(internal_err)?;
            lock_mu(&self.initialized_roots).insert(root.to_path_buf());
        }
        Ok(())
    }

    fn with_db<T>(&self, root: &Path, f: impl FnOnce(&mut rusqlite::Connection) -> Result<T, RankingError>) -> Result<T, RankingError> {
        self.ensure_root_initialized(root)?;
        let mut inner_err = None;
        let res = ecpa_usage::with_usage_database_at(root, |conn| match f(conn) {
            Ok(v) => Ok(Some(v)),
            Err(e) => { inner_err = Some(e); Ok(None) }
        }).map_err(internal_err)?;
        res.ok_or_else(|| inner_err.unwrap_or_else(|| internal_err("ranking database error")))
    }

    async fn read_snapshot_async(&self, root: &Path, utc_day: &str) -> Result<RankingDailySnapshot, RankingError> {
        self.ensure_root_initialized(root)?;
        let (r, d) = (root.to_path_buf(), utc_day.to_string());
        tokio::task::spawn_blocking(move || ecpa_usage::with_usage_database_at(&r, |c| read_ranking_daily_snapshot(c, &d)))
            .await.map_err(|e| internal_err(format!("Ranking snapshot task failed: {e}")))?.map_err(internal_err)
    }

    fn has_different_binding(cfg: &RankingConfig, service_url: &str) -> bool {
        cfg.service_url != service_url && (cfg.has_credential || !cfg.client_id.is_empty() || !cfg.pending_request_id.is_empty())
    }

    fn read_config(&self, conn: &rusqlite::Connection, service_url: &str) -> Result<RankingConfig, RankingError> {
        let mut cfg = get_ranking_config(conn).map_err(internal_err)?;
        if Self::has_different_binding(&cfg, service_url) {
            let rev = cfg.config_revision;
            cfg = RankingConfig::default_opt_out();
            cfg.config_revision = rev;
            cfg.participation_state = RANKING_STATE_SERVICE_URL_MISMATCH.to_string();
        }
        cfg.service_url = service_url.to_string();
        Ok(cfg)
    }

    fn read_writable_config(&self, conn: &rusqlite::Connection, service_url: &str) -> Result<RankingConfig, RankingError> {
        let cfg = self.read_config(conn, service_url)?;
        if cfg.participation_state == RANKING_STATE_SERVICE_URL_MISMATCH {
            return Err(RankingError::new("service_url_mismatch", "local ranking binding belongs to a different service URL"));
        }
        Ok(cfg)
    }

    fn decrypt_secret(key_path: &Path, cfg: &RankingConfig) -> Result<String, RankingError> {
        let key = load_or_create_ranking_key(key_path).map_err(internal_err)?;
        decrypt_ranking_secret(&key, &cfg.credential_ciphertext, &cfg.credential_nonce).map_err(internal_err)
    }

    async fn live_server_id(&self, ctx: &RankingRuntimeContext, force_refresh: bool) -> (String, bool) {
        let now = self.now();
        if !force_refresh {
            if let Some(entry) = lock_mu(&self.server_ids).get(&ctx.db_root) {
                if entry.checked_at.is_some_and(|at| (now - at).num_milliseconds() < DEFAULT_SERVER_ID_CACHE_TTL_MS) {
                    return (entry.server_id.clone(), true);
                }
            }
        }
        let fetched = match &self.server_id_override { Some(f) => f(), None => fetch_live_cpa_server_id(ctx).await };
        match fetched {
            Ok(raw) => {
                let norm = normalize_server_id(&raw).unwrap_or_default();
                lock_mu(&self.server_ids).insert(ctx.db_root.clone(), CachedServerId { server_id: norm.clone(), checked_at: Some(now) });
                (norm, true)
            }
            Err(_) => (String::new(), false),
        }
    }

    async fn require_live_server_id(&self, ctx: &RankingRuntimeContext) -> Result<String, RankingError> {
        let (live_id, checked) = self.live_server_id(ctx, true).await;
        if !checked || live_id.is_empty() {
            return Err(RankingError::new("cpa_server_id_unavailable", "CPA server_id is unavailable; CPA v8.1.0+ with a valid server.server-id is required"));
        }
        Ok(live_id)
    }

    async fn status_for(&self, ctx: &RankingRuntimeContext, cfg: &RankingConfig, force_refresh: bool) -> Result<RankingStatusDto, RankingError> {
        let (cpa_server_id, checked) = self.live_server_id(ctx, false).await;
        self.build_status_async(ctx, cfg, &cpa_server_id, checked, force_refresh).await
    }

    #[cfg(test)]
    pub(crate) async fn get_status(&self, ctx: &RankingRuntimeContext) -> Result<RankingStatusDto, RankingError> {
        self.get_status_with_refresh(ctx, false).await
    }

    pub(crate) async fn get_status_with_refresh(&self, ctx: &RankingRuntimeContext, force_refresh: bool) -> Result<RankingStatusDto, RankingError> {
        let cfg = self.with_db(&ctx.db_root, |c| self.read_config(c, &ctx.service_url))?;
        self.status_for(ctx, &cfg, force_refresh).await
    }

    pub(crate) fn preview_day(&self, ctx: &RankingRuntimeContext, day_selector: Option<&str>) -> Result<RankingPreviewSnapshotDto, RankingError> {
        let utc_day = self.resolve_utc_day_selector(day_selector.unwrap_or("today"))?;
        let snap = self.with_db(&ctx.db_root, |c| read_ranking_daily_snapshot(c, &utc_day).map_err(internal_err))?;
        let built = build_daily_report(&snap.models, 1).map_err(internal_err)?;
        Ok(RankingPreviewSnapshotDto {
            utc_day, schema_version: SCHEMA_VERSION, reporting_client: built.payload.reporting_client,
            source: snap.source, is_detail_retained: snap.is_detail_retained, pending_inbox_count: snap.pending_inbox_count,
            has_ingest_gap: snap.has_ingest_gap, total_requests: built.total_requests, total_tokens: built.total_tokens,
            model_count: built.model_count, dropped_models: built.dropped_models, items: built.payload.items,
        })
    }

    pub(crate) async fn get_leaderboard(
        &self, ctx: &RankingRuntimeContext, board: Option<&str>, period: Option<&str>, force_refresh: bool,
    ) -> Result<RankingLeaderboardResponseDto, RankingError> {
        let board = board.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).unwrap_or_else(|| BOARD_OVERALL.into());
        let period = period.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).unwrap_or_else(|| PERIOD_TODAY.into());
        if !is_valid_board(&board) || !is_valid_period(&period) {
            return Err(RankingError::invalid_parameter("invalid leaderboard board or period"));
        }
        let cfg = self.with_db(&ctx.db_root, |c| self.read_config(c, &ctx.service_url))?;
        let cache_key = format!("{}|{}|{}", cfg.service_url, board, period);

        let check_cached = |now: DateTime<Utc>| -> Option<LeaderboardResponse> {
            let guard = read_rw(&self.cache);
            let cached = guard.leaderboards.get(&cache_key)?;
            if cached.fetched_at < utc_day_start(now) { return None; }
            let fresh = if force_refresh {
                cached.last_forced_at.is_some_and(|at| (now - at).num_milliseconds() < DEFAULT_LEADERBOARD_FORCE_COOLDOWN_MS)
            } else {
                (now - cached.fetched_at).num_milliseconds() < DEFAULT_LEADERBOARD_TTL_MS
            };
            fresh.then(|| cached.data.clone())
        };

        if let Some(hit) = check_cached(self.now()) { return Ok(project_leaderboard_dto(&hit, &cfg.client_id)); }
        let flight = self.acquire_in_flight_lock(&format!("lb|{cache_key}"));
        let _flight_guard = flight.lock().await;
        if let Some(hit) = check_cached(self.now()) { return Ok(project_leaderboard_dto(&hit, &cfg.client_id)); }

        let (cached_opt, seq) = {
            let guard = read_rw(&self.cache);
            (guard.leaderboards.get(&cache_key).cloned(), self.leaderboard_seq.fetch_add(1, Ordering::AcqRel) + 1)
        };
        let etag = cached_opt.as_ref().map_or("", |c| c.data.etag.as_str());
        let resp = self.client.get_leaderboard(&cfg.service_url, &board, &period, etag, ctx.proxy_url.as_deref()).await?;
        let done_at = self.now();
        if resp.not_modified {
            let cached = cached_opt.ok_or_else(|| RankingError::protocol("not modified without a cached leaderboard"))?;
            let mut guard = write_rw(&self.cache);
            if let Some(cur) = guard.leaderboards.get_mut(&cache_key) {
                if cur.seq == cached.seq {
                    if done_at > cur.fetched_at { cur.fetched_at = done_at; }
                    if force_refresh { cur.last_forced_at = Some(done_at); }
                }
                return Ok(project_leaderboard_dto(&cur.data, &cfg.client_id));
            }
            return Ok(project_leaderboard_dto(&cached.data, &cfg.client_id));
        }
        let mut guard = write_rw(&self.cache);
        if guard.leaderboards.get(&cache_key).is_some_and(|c| c.seq > seq) {
            return Ok(project_leaderboard_dto(&guard.leaderboards[&cache_key].data, &cfg.client_id));
        }
        if seq > guard.leaderboard_floor {
            guard.leaderboards.insert(cache_key, CachedLeaderboard {
                data: resp.clone(), fetched_at: done_at, last_forced_at: force_refresh.then_some(done_at), seq,
            });
        }
        Ok(project_leaderboard_dto(&resp, &cfg.client_id))
    }

    pub(crate) async fn get_avatar_data_url(
        &self, ctx: &RankingRuntimeContext, avatar_id: Option<&str>, github_avatar_url: Option<&str>,
    ) -> Result<RankingAvatarDto, RankingError> {
        let img = if let Some(gh) = github_avatar_url.map(str::trim).filter(|s| !s.is_empty()) {
            let avatar_ref = parse_github_avatar_url(gh).ok_or_else(|| RankingError::invalid_parameter("invalid GitHub avatar URL"))?;
            self.fetch_cached_avatar(format!("github|{}", avatar_ref.canonical_url()), !avatar_ref.version.is_empty(), || {
                self.client.get_github_avatar(&avatar_ref, ctx.proxy_url.as_deref())
            }).await?
        } else if let Some(id_raw) = avatar_id.map(str::trim).filter(|s| !s.is_empty()) {
            let id = parse_positive_i64(id_raw).ok_or_else(|| RankingError::invalid_parameter("invalid avatar id"))?;
            let catalog = self.get_avatar_catalog_cached(ctx).await?;
            let rel_path = catalog.avatars.iter().find(|i| i.avatar_id == id).map(|i| i.path.clone())
                .ok_or_else(|| RankingError::new("not_found", "avatar not found"))?;
            self.fetch_cached_avatar(format!("{}|{}|{}", ctx.service_url, id, rel_path), true, || {
                self.client.get_avatar_image(&ctx.service_url, &rel_path, ctx.proxy_url.as_deref())
            }).await?
        } else {
            return Err(RankingError::invalid_parameter("either avatarId or githubAvatarUrl is required"));
        };
        Ok(RankingAvatarDto { data_url: format!("data:{};base64,{}", img.content_type, BASE64.encode(&img.data)) })
    }

    async fn get_avatar_catalog_cached(&self, ctx: &RankingRuntimeContext) -> Result<AvatarCatalog, RankingError> {
        let lookup = || {
            let now = self.now();
            read_rw(&self.cache).catalogs.get(&ctx.service_url)
                .filter(|c| (now - c.fetched_at).num_milliseconds() < DEFAULT_AVATAR_CATALOG_TTL_MS)
                .map(|c| c.catalog.clone())
        };
        if let Some(hit) = lookup() { return Ok(hit); }
        let flight = self.acquire_in_flight_lock(&format!("catalog|{}", ctx.service_url));
        let _guard = flight.lock().await;
        if let Some(hit) = lookup() { return Ok(hit); }
        let catalog = self.client.get_avatar_catalog(&ctx.service_url, ctx.proxy_url.as_deref()).await?;
        write_rw(&self.cache).catalogs.insert(ctx.service_url.clone(), CachedCatalog { catalog: catalog.clone(), fetched_at: self.now() });
        Ok(catalog)
    }

    async fn fetch_cached_avatar<F, Fut>(&self, key: String, cacheable: bool, fetch: F) -> Result<AvatarImage, RankingError>
    where F: FnOnce() -> Fut, Fut: std::future::Future<Output = Result<AvatarImage, RankingError>> {
        let lookup = || cacheable.then(|| read_rw(&self.cache).avatar_images.get(&key).cloned())?;
        if let Some(img) = lookup() { return Ok(img); }
        let flight = self.acquire_in_flight_lock(&format!("avatar|{key}"));
        let _guard = flight.lock().await;
        if let Some(img) = lookup() { return Ok(img); }
        let img = fetch().await?;
        if cacheable {
            let mut guard = write_rw(&self.cache);
            if guard.avatar_images.len() > 256 { guard.avatar_images.clear(); }
            guard.avatar_images.insert(key, img.clone());
        }
        Ok(img)
    }

    pub(crate) async fn update_settings(
        &self, ctx: &RankingRuntimeContext, reporting_enabled: Option<bool>,
        sync_interval_seconds: Option<i64>, config_revision: Option<i64>,
    ) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let cfg = self.with_db(&ctx.db_root, |conn| {
            let mut cfg = self.read_writable_config(conn, &ctx.service_url)?;
            if config_revision.is_some_and(|exp| exp != cfg.config_revision) {
                return Err(RankingError::new(RANKING_CONFIG_CONFLICT_ERR, "ranking settings changed; reload and retry"));
            }
            let (mut should_wake, mut interval_changed) = (false, false);
            if let Some(secs) = sync_interval_seconds {
                if !(MIN_RANKING_SYNC_INTERVAL_SECS..=MAX_RANKING_SYNC_INTERVAL_SECS).contains(&secs) {
                    return Err(RankingError::invalid_parameter(format!("sync interval must be between {MIN_RANKING_SYNC_INTERVAL_SECS} and {MAX_RANKING_SYNC_INTERVAL_SECS} seconds")));
                }
                if cfg.sync_interval_seconds != secs { cfg.sync_interval_seconds = secs; interval_changed = true; }
            }
            if let Some(want) = reporting_enabled {
                if want {
                    if !cfg.has_credential || cfg.client_id.is_empty() {
                        return Err(RankingError::new("not_joined", "ranking participation is not active"));
                    }
                    if matches!(cfg.participation_state.as_str(), RANKING_STATE_WITHDRAWN | RANKING_STATE_DISABLED | RANKING_STATE_AUTH_INVALID | RANKING_STATE_SERVER_ID_MISMATCH) {
                        return Err(RankingError::new("not_joined", format!("ranking participation cannot be resumed from state {}", cfg.participation_state)));
                    }
                    if !ctx.ingest_active {
                        return Err(RankingError::new("usage_ingest_disabled", "usage ingestion is disabled; enable usage collection before reporting to ranking"));
                    }
                    cfg.reporting_enabled = true;
                    cfg.participation_state = RANKING_STATE_ACTIVE.into();
                    clear_config_error(&mut cfg);
                    should_wake = true;
                } else {
                    cfg.reporting_enabled = false;
                    if cfg.participation_state == RANKING_STATE_ACTIVE { cfg.participation_state = RANKING_STATE_PAUSED.into(); }
                }
            }
            if interval_changed && cfg.reporting_enabled && cfg.participation_state == RANKING_STATE_ACTIVE { should_wake = true; }
            let now_ms = self.now().timestamp_millis();
            cfg.updated_at_ms = now_ms;
            let expected_rev = cfg.config_revision;
            cfg.config_revision = save_ranking_config(conn, cfg.clone(), expected_rev, now_ms).map_err(|err| {
                if err == RANKING_CONFIG_CONFLICT_ERR { RankingError::new(RANKING_CONFIG_CONFLICT_ERR, "ranking settings changed; reload and retry") }
                else { internal_err(err) }
            })?;
            if should_wake { self.wake.notify_one(); }
            Ok(cfg)
        })?;
        self.status_for(ctx, &cfg, false).await
    }

    pub(crate) async fn start_registration(&self, ctx: &RankingRuntimeContext) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let mut cfg = self.with_db(&ctx.db_root, |c| self.read_writable_config(c, &ctx.service_url))?;
        let cpa_server_id = self.require_live_server_id(ctx).await?;
        if !cfg.bound_server_id.is_empty() && !cfg.bound_server_id.eq_ignore_ascii_case(&cpa_server_id) {
            return Err(RankingError::new("server_id_mismatch", "CPA server_id changed since registration"));
        }
        let secret = self.with_db(&ctx.db_root, |conn| {
            let key = load_or_create_ranking_key(&ctx.key_path).map_err(internal_err)?;
            if cfg.has_credential {
                decrypt_ranking_secret(&key, &cfg.credential_ciphertext, &cfg.credential_nonce).map_err(internal_err)
            } else {
                let generated = generate_credential().map_err(internal_err)?;
                let (ct, nonce) = encrypt_ranking_secret(&key, &generated).map_err(internal_err)?;
                let now_ms = self.now().timestamp_millis();
                cfg.credential_ciphertext = ct; cfg.credential_nonce = nonce; cfg.has_credential = true;
                cfg.bound_server_id = cpa_server_id.clone(); cfg.updated_at_ms = now_ms;
                cfg.config_revision = upsert_ranking_config(conn, cfg.clone(), now_ms).map_err(internal_err)?;
                Ok(generated)
            }
        })?;
        let start = match self.client.start_registration(&cfg.service_url, &secret, &cpa_server_id, ctx.proxy_url.as_deref()).await {
            Ok(res) => res,
            Err(err) => { let _ = self.with_db(&ctx.db_root, |c| { self.record_config_error_locked(c, &mut cfg, &err); Ok(()) }); return Err(err); }
        };
        self.with_db(&ctx.db_root, |conn| {
            let now_ms = self.now().timestamp_millis();
            cfg.bound_server_id = cpa_server_id.clone();
            cfg.pending_request_id = start.request_id;
            cfg.pending_authorize_url = start.authorize_url;
            cfg.pending_started_at_ms = Some(now_ms);
            cfg.pending_expires_at_ms = Some(now_ms + REGISTRATION_REQUEST_TTL_MS);
            if cfg.participation_state == RANKING_STATE_NOT_JOINED { cfg.participation_state = RANKING_STATE_PENDING_OAUTH.into(); }
            clear_config_error(&mut cfg);
            cfg.updated_at_ms = now_ms;
            cfg.config_revision = upsert_ranking_config(conn, cfg.clone(), now_ms).map_err(internal_err)?;
            Ok(())
        })?;
        self.build_status_async(ctx, &cfg, &cpa_server_id, true, false).await
    }

    pub(crate) async fn complete_registration(&self, ctx: &RankingRuntimeContext) -> Result<RankingCompleteOutcomeDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let (mut cfg, secret) = self.with_db(&ctx.db_root, |conn| {
            let cfg = self.read_writable_config(conn, &ctx.service_url)?;
            if cfg.pending_request_id.trim().is_empty() || !cfg.has_credential {
                return Err(RankingError::new("no_pending_registration", "no pending ranking registration"));
            }
            let secret = Self::decrypt_secret(&ctx.key_path, &cfg)?;
            Ok((cfg, secret))
        })?;
        let result = self.client.complete_registration(&cfg.service_url, &secret, &cfg.pending_request_id, ctx.proxy_url.as_deref()).await;
        let (cpa_server_id, checked) = self.live_server_id(ctx, false).await;

        let result = match result {
            Ok(res) => res,
            Err(err) if err.is_upstream => {
                let now_ms = self.now().timestamp_millis();
                let (outcome, forced_state, clear_pending, retry_after) = match (err.status_code, err.code.as_str()) {
                    (Some(403), "github_authorization_denied") => ("denied", None, true, 0),
                    (Some(410), "registration_request_expired") => ("expired", None, true, 0),
                    (Some(503), "registration_closed") => ("closed", None, true, 0),
                    (Some(409), "github_account_seat_limit") => ("seat_limit", None, true, 0),
                    (Some(403), "client_disabled") => ("disabled", Some(RANKING_STATE_DISABLED), true, 0),
                    (Some(403), "client_withdrawn") => ("withdrawn", Some(RANKING_STATE_WITHDRAWN), true, 0),
                    (Some(401), "invalid_credential") => ("error", Some(RANKING_STATE_AUTH_INVALID), true, 0),
                    _ => ("error", None, false, err.retry_after_seconds),
                };
                if clear_pending {
                    clear_pending_registration(&mut cfg);
                    if let Some(st) = forced_state { cfg.participation_state = st.into(); cfg.reporting_enabled = false; }
                    else if cfg.client_id.is_empty() { cfg.participation_state = RANKING_STATE_NOT_JOINED.into(); }
                }
                set_config_error(&mut cfg, err.code.clone(), err.message.clone(), now_ms);
                self.with_db(&ctx.db_root, |conn| {
                    if clear_pending { cfg.config_revision = upsert_ranking_config(conn, cfg.clone(), now_ms).map_err(internal_err)?; }
                    else { record_ranking_sync_outcome(conn, &cfg, now_ms).map_err(internal_err)?; }
                    Ok(())
                })?;
                let status = self.build_status_async(ctx, &cfg, &cpa_server_id, checked, false).await?;
                return Ok(RankingCompleteOutcomeDto { outcome: outcome.into(), created: false, retry_after_seconds: retry_after, error_code: err.code, error_message: err.message, status });
            }
            Err(err) => return Err(err),
        };

        if result.pending {
            let status = self.build_status_async(ctx, &cfg, &cpa_server_id, checked, false).await?;
            return Ok(RankingCompleteOutcomeDto { outcome: "pending".into(), created: false, retry_after_seconds: result.retry_after_seconds, error_code: String::new(), error_message: String::new(), status });
        }
        if !secret.is_empty() && (result.display_name.contains(&secret) || result.client_id.contains(&secret)
            || result.avatar_id.contains(&secret) || result.avatar_url.as_deref().is_some_and(|u| u.contains(&secret)))
        {
            return Err(RankingError::protocol("registration profile contained sensitive credential material"));
        }

        let now_ms = self.now().timestamp_millis();
        let keep_active = !cfg.client_id.is_empty() && cfg.participation_state == RANKING_STATE_ACTIVE && cfg.reporting_enabled && ctx.ingest_active;
        cfg.client_id = result.client_id; cfg.display_name = result.display_name;
        cfg.avatar_id = result.avatar_id; cfg.avatar_url = result.avatar_url.unwrap_or_default();
        clear_pending_registration(&mut cfg);
        cfg.participation_state = if keep_active { RANKING_STATE_ACTIVE } else { RANKING_STATE_PAUSED }.into();
        cfg.reporting_enabled = keep_active;
        clear_config_error(&mut cfg);
        cfg.updated_at_ms = now_ms;
        self.with_db(&ctx.db_root, |c| { cfg.config_revision = upsert_ranking_config(c, cfg.clone(), now_ms).map_err(internal_err)?; Ok(()) })?;
        self.invalidate_leaderboard_cache();
        if cfg.reporting_enabled { self.wake.notify_one(); }
        let status = self.build_status_async(ctx, &cfg, &cpa_server_id, checked, false).await?;
        Ok(RankingCompleteOutcomeDto { outcome: "completed".into(), created: result.created, retry_after_seconds: 0, error_code: String::new(), error_message: String::new(), status })
    }

    pub(crate) async fn cancel_pending_registration(&self, ctx: &RankingRuntimeContext) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let cfg = self.with_db(&ctx.db_root, |conn| {
            let mut cfg = self.read_writable_config(conn, &ctx.service_url)?;
            clear_pending_registration(&mut cfg);
            if cfg.participation_state == RANKING_STATE_PENDING_OAUTH { cfg.participation_state = RANKING_STATE_NOT_JOINED.into(); }
            let now_ms = self.now().timestamp_millis();
            cfg.updated_at_ms = now_ms;
            cfg.config_revision = upsert_ranking_config(conn, cfg.clone(), now_ms).map_err(internal_err)?;
            Ok(cfg)
        })?;
        self.status_for(ctx, &cfg, false).await
    }

    pub(crate) async fn withdraw(&self, ctx: &RankingRuntimeContext) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let (mut cfg, secret) = self.with_db(&ctx.db_root, |conn| {
            let cfg = self.read_writable_config(conn, &ctx.service_url)?;
            if !cfg.has_credential || cfg.client_id.is_empty() {
                return Err(RankingError::new("not_joined", "ranking participation is not active"));
            }
            let secret = Self::decrypt_secret(&ctx.key_path, &cfg)?;
            Ok((cfg, secret))
        })?;
        if let Err(err) = self.client.withdraw(&cfg.service_url, &secret, ctx.proxy_url.as_deref()).await {
            if !(err.is_upstream && err.status_code == Some(403) && err.code == "client_withdrawn") {
                if err.is_upstream && err.status_code == Some(401) {
                    let now_ms = self.now().timestamp_millis();
                    cfg.participation_state = RANKING_STATE_AUTH_INVALID.into();
                    cfg.reporting_enabled = false;
                    set_config_error(&mut cfg, err.code.clone(), err.message.clone(), now_ms);
                    let _ = self.with_db(&ctx.db_root, |c| { let _ = upsert_ranking_config(c, cfg.clone(), now_ms); Ok(()) });
                }
                return Err(err);
            }
        }
        self.with_db(&ctx.db_root, |conn| {
            let now_ms = self.now().timestamp_millis();
            cfg.participation_state = RANKING_STATE_WITHDRAWN.into();
            cfg.reporting_enabled = false;
            clear_pending_registration(&mut cfg);
            clear_config_error(&mut cfg);
            cfg.updated_at_ms = now_ms;
            cfg.config_revision = upsert_ranking_config(conn, cfg.clone(), now_ms).map_err(internal_err)?;
            Ok(())
        })?;
        self.clear_retry_after(&ctx.db_root);
        self.invalidate_leaderboard_cache();
        self.status_for(ctx, &cfg, false).await
    }

    pub(crate) async fn reset_local(&self, ctx: &RankingRuntimeContext) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let reset_cfg = self.with_db(&ctx.db_root, |conn| {
            let cfg = get_ranking_config(conn).map_err(internal_err)?;
            if cfg.reporting_enabled && cfg.participation_state == RANKING_STATE_ACTIVE && !Self::has_different_binding(&cfg, &ctx.service_url) {
                return Err(RankingError::new("ranking_reset_while_active", "pause or withdraw from ranking before resetting local binding"));
            }
            reset_ranking_state(conn, &ctx.service_url, self.now().timestamp_millis()).map_err(internal_err)
        })?;
        lock_mu(&self.unsaved_conflict_holds).clear();
        self.clear_retry_after(&ctx.db_root);
        self.invalidate_all_caches();
        self.status_for(ctx, &reset_cfg, false).await
    }

    pub(crate) async fn sync_now(&self, ctx: &RankingRuntimeContext, opts: SyncOptions) -> Result<RankingSyncResultDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        enum Precheck { Proceed(RankingConfig), Skip(RankingConfig) }
        let mut cfg = match self.with_db(&ctx.db_root, |conn| {
            let cfg = match self.read_writable_config(conn, &ctx.service_url) {
                Ok(cfg) => cfg,
                Err(err) if err.code == "service_url_mismatch" && !opts.manual => return Ok(Precheck::Skip(self.read_config(conn, &ctx.service_url)?)),
                Err(err) => return Err(err),
            };
            if !cfg.has_credential || cfg.client_id.is_empty() || cfg.bound_server_id.is_empty() {
                return if opts.manual { Err(RankingError::new("not_joined", "ranking participation is not active")) } else { Ok(Precheck::Skip(cfg)) };
            }
            if opts.manual {
                if !matches!(cfg.participation_state.as_str(), RANKING_STATE_ACTIVE | RANKING_STATE_PAUSED | RANKING_STATE_DISABLED) {
                    return Err(RankingError::new("not_joined", "ranking participation is not active"));
                }
            } else if !cfg.reporting_enabled || cfg.participation_state != RANKING_STATE_ACTIVE {
                return Ok(Precheck::Skip(cfg));
            }
            if !ctx.ingest_active {
                return if opts.manual {
                    Err(RankingError::new("usage_ingest_disabled", "usage ingestion is disabled; enable usage collection before reporting to ranking"))
                } else { Ok(Precheck::Skip(cfg)) };
            }
            if !opts.manual && self.remaining_retry_after(&ctx.db_root).is_some() { return Ok(Precheck::Skip(cfg)); }
            Ok(Precheck::Proceed(cfg))
        })? {
            Precheck::Proceed(cfg) => cfg,
            Precheck::Skip(cfg) => return Ok(RankingSyncResultDto::empty(self.build_status_async(ctx, &cfg, "", false, false).await?)),
        };

        let (live_id, checked) = self.live_server_id(ctx, true).await;
        if checked && !live_id.is_empty() && !live_id.eq_ignore_ascii_case(&cfg.bound_server_id) {
            let now_ms = self.now().timestamp_millis();
            cfg.participation_state = RANKING_STATE_SERVER_ID_MISMATCH.into();
            cfg.reporting_enabled = false;
            set_config_error(&mut cfg, "server_id_mismatch".into(), "CPA server_id changed since registration; reporting paused to protect seat integrity".into(), now_ms);
            let _ = self.with_db(&ctx.db_root, |c| { if let Ok(rev) = upsert_ranking_config(c, cfg.clone(), now_ms) { cfg.config_revision = rev; } Ok(()) });
            return Err(RankingError::new("server_id_mismatch", "CPA server_id changed since registration"));
        }
        if !checked || live_id.is_empty() {
            if opts.manual {
                return Err(RankingError::new("cpa_server_id_unavailable", "CPA server_id is unavailable; CPA v8.1.0+ with a valid server.server-id is required"));
            }
            return Ok(RankingSyncResultDto::empty(self.build_status_async(ctx, &cfg, &live_id, checked, false).await?));
        }
        if opts.force_conflict_override && opts.target_day.as_deref().map(str::trim).unwrap_or("").is_empty() {
            return Err(RankingError::invalid_parameter("force_conflict_override requires an explicit target_day"));
        }

        let secret = Self::decrypt_secret(&ctx.key_path, &cfg)?;
        let days = self.target_sync_days(opts.target_day.as_deref())?;
        let (mut synced_days, mut skipped_days, mut failed_days) = (Vec::new(), Vec::new(), Vec::new());
        let (mut seat_halted, mut manual_err) = (false, None);
        for utc_day in &days {
            let (outcome, control, sync_err) = self.sync_one_day_locked(ctx, &mut cfg, &secret, utc_day, &opts).await;
            match outcome { "synced" => synced_days.push(utc_day.clone()), "skipped" => skipped_days.push(utc_day.clone()), _ => failed_days.push(utc_day.clone()) }
            if sync_err.is_some() && opts.manual && days.len() == 1 { manual_err = sync_err; }
            match control {
                DaySyncControl::Continue => {}
                DaySyncControl::HaltRound => break,
                DaySyncControl::HaltSeat => { seat_halted = true; break; }
            }
        }
        if seat_halted || !synced_days.is_empty() { self.invalidate_leaderboard_cache(); } else { self.invalidate_day_summary_cache(); }
        if let Some(err) = manual_err { return Err(err); }
        let status = self.build_status_async(ctx, &cfg, &live_id, checked, false).await?;
        Ok(RankingSyncResultDto { synced_days, skipped_days, failed_days, status })
    }

    async fn sync_one_day_locked(
        &self, ctx: &RankingRuntimeContext, cfg: &mut RankingConfig, secret: &str, utc_day: &str, opts: &SyncOptions,
    ) -> (&'static str, DaySyncControl, Option<RankingError>) {
        let now = self.now();
        let now_ms = now.timestamp_millis();
        let hold_key = format!("{}|{}|{}|{}", ctx.db_root.display(), cfg.service_url, cfg.bound_server_id, utc_day);
        enum DayPrep { Send(RankingDayState), NeedSnapshot(RankingDayState), Skip }

        let initial = self.with_db(&ctx.db_root, |conn| {
            let unsaved = lock_mu(&self.unsaved_conflict_holds).get(&hold_key).cloned();
            if let Some(hold) = unsaved {
                upsert_ranking_day_state(conn, &hold, now).map_err(internal_err)?;
                lock_mu(&self.unsaved_conflict_holds).remove(&hold_key);
            }
            let day = match get_ranking_day_state(conn, utc_day).map_err(internal_err)? {
                Some(s) if s.service_url == cfg.service_url && s.server_id == cfg.bound_server_id => s,
                _ => RankingDayState::idle(utc_day, &cfg.service_url, &cfg.bound_server_id),
            };
            if day.last_status == RANKING_DAY_EXPIRED && !opts.force_conflict_override { return Ok(DayPrep::Skip); }
            if !opts.manual && (day.next_retry_at_ms.is_some_and(|at| now_ms < at)
                || day.last_attempt_at_ms.is_some_and(|at| now_ms - at < MANUAL_SYNC_MIN_COOLDOWN_MS))
            { return Ok(DayPrep::Skip); }
            if day.pending_revision.is_some() && !day.pending_payload_json.is_empty() { return Ok(DayPrep::Send(day)); }
            if matches!(day.last_status.as_str(), RANKING_DAY_CONFLICT | RANKING_DAY_REGRESSION_HOLD) && !opts.force_conflict_override {
                return Ok(DayPrep::Skip);
            }
            Ok(DayPrep::NeedSnapshot(day))
        });

        let mut day = match initial {
            Ok(DayPrep::Skip) => return ("skipped", DaySyncControl::Continue, None),
            Ok(DayPrep::Send(s)) => s,
            Ok(DayPrep::NeedSnapshot(mut day)) => {
                let snap = match self.read_snapshot_async(&ctx.db_root, utc_day).await {
                    Ok(s) => s,
                    Err(e) => return ("failed", DaySyncControl::Continue, Some(e)),
                };
                if (!opts.manual && snap.pending_inbox_count > 0) || !snap.is_detail_retained {
                    return ("skipped", DaySyncControl::Continue, None);
                }
                let mut next_rev = day.committed_revision + 1;
                if opts.force_conflict_override {
                    if let Some(rr) = day.remote_conflict_revision { next_rev = next_rev.max(rr + 1); }
                }
                let built = match build_daily_report(&snap.models, next_rev).map_err(internal_err) {
                    Ok(b) => b,
                    Err(e) => return ("failed", DaySyncControl::Continue, Some(e)),
                };
                if (day.committed_revision == 0 && built.total_requests == 0 && !opts.force_conflict_override)
                    || (day.committed_revision > 0 && built.content_digest == day.committed_digest
                        && day.last_status == RANKING_DAY_SYNCED && cfg.participation_state != RANKING_STATE_DISABLED
                        && !opts.force_conflict_override)
                { return ("skipped", DaySyncControl::Continue, None); }
                if !opts.force_conflict_override && day.committed_revision > 0
                    && (built.source_total_requests < day.committed_requests || built.source_total_tokens < day.committed_tokens
                        || (built.source_total_requests == 0 && day.committed_requests > 0))
                {
                    day.last_status = RANKING_DAY_REGRESSION_HOLD.into();
                    day.last_error_code = "local_regression_detected".into();
                    day.last_error_message = "Local daily totals are lower than the last acknowledged snapshot; automatic upload paused".into();
                    day.last_attempt_at_ms = Some(now_ms); day.next_retry_at_ms = None; day.updated_at_ms = now_ms;
                    let _ = self.with_db(&ctx.db_root, |c| { let _ = upsert_ranking_day_state(c, &day, now); Ok(()) });
                    return ("skipped", DaySyncControl::Continue, None);
                }
                day.pending_revision = Some(next_rev); day.pending_digest = built.content_digest;
                day.pending_payload_json = built.payload_json; day.pending_requests = built.source_total_requests;
                day.pending_tokens = built.source_total_tokens; day.pending_models = built.model_count;
                day.remote_conflict_revision = None; day.last_status = RANKING_DAY_PENDING.into();
                day.last_attempt_at_ms = Some(now_ms); day.next_retry_at_ms = None; day.updated_at_ms = now_ms;
                if let Err(e) = self.with_db(&ctx.db_root, |c| upsert_ranking_day_state(c, &day, now).map_err(internal_err)) {
                    return ("failed", DaySyncControl::Continue, Some(e));
                }
                day
            }
            Err(e) => return ("failed", DaySyncControl::Continue, Some(e)),
        };
        self.send_persisted_day_locked(ctx, cfg, secret, &mut day, now, &hold_key).await
    }

    async fn send_persisted_day_locked(
        &self, ctx: &RankingRuntimeContext, cfg: &mut RankingConfig, secret: &str,
        day: &mut RankingDayState, now: DateTime<Utc>, hold_key: &str,
    ) -> (&'static str, DaySyncControl, Option<RankingError>) {
        let now_ms = now.timestamp_millis();
        let expected_rev = day.pending_revision.unwrap_or(1);
        let put_result = self.client.put_daily_report(
            &cfg.service_url, secret, &day.utc_day, expected_rev, day.pending_payload_json.as_bytes(), ctx.proxy_url.as_deref(),
        ).await;

        let res = self.with_db(&ctx.db_root, |conn| match put_result {
            Ok(acked_rev) => {
                day.committed_revision = acked_rev;
                day.committed_digest = std::mem::take(&mut day.pending_digest);
                day.committed_requests = day.pending_requests; day.committed_tokens = day.pending_tokens; day.committed_models = day.pending_models;
                day.committed_at_ms = Some(now_ms);
                day.pending_revision = None; day.pending_payload_json.clear();
                day.pending_requests = 0; day.pending_tokens = 0; day.pending_models = 0;
                day.remote_conflict_revision = None; day.last_status = RANKING_DAY_SYNCED.into();
                day.last_error_code.clear(); day.last_error_message.clear();
                day.last_attempt_at_ms = Some(now_ms); day.next_retry_at_ms = None; day.consecutive_failures = 0; day.updated_at_ms = now_ms;
                if let Err(err) = upsert_ranking_day_state(conn, day, now) {
                    return Ok(("failed", DaySyncControl::Continue, Some(internal_err(err))));
                }
                self.clear_retry_after(&ctx.db_root);
                cfg.last_sync_at_ms = Some(now_ms);
                clear_config_error(cfg);
                cfg.updated_at_ms = now_ms;
                if cfg.participation_state == RANKING_STATE_DISABLED {
                    cfg.participation_state = if cfg.reporting_enabled { RANKING_STATE_ACTIVE } else { RANKING_STATE_PAUSED }.into();
                    if let Ok(rev) = upsert_ranking_config(conn, cfg.clone(), now_ms) { cfg.config_revision = rev; }
                } else { let _ = record_ranking_sync_outcome(conn, cfg, now_ms); }
                Ok(("synced", DaySyncControl::Continue, None))
            }
            Err(err) if err.is_upstream => {
                let stamp = |d: &mut RankingDayState, status: &str, retry: Option<i64>| {
                    d.last_status = status.into(); d.last_error_code = err.code.clone(); d.last_error_message = err.message.clone();
                    d.last_attempt_at_ms = Some(now_ms); d.next_retry_at_ms = retry; d.updated_at_ms = now_ms;
                };
                match (err.status_code, err.code.as_str()) {
                    (Some(409), "revision_conflict") => {
                        clear_day_pending(day);
                        day.remote_conflict_revision = err.conflict_revision;
                        day.consecutive_failures += 1;
                        stamp(day, RANKING_DAY_CONFLICT, None);
                        let save_res = upsert_ranking_day_state(conn, day, now);
                        self.record_config_error_locked(conn, cfg, &err);
                        if let Err(se) = save_res {
                            lock_mu(&self.unsaved_conflict_holds).insert(hold_key.to_string(), day.clone());
                            return Ok(("failed", DaySyncControl::Continue, Some(internal_err(se))));
                        }
                        Ok(("failed", DaySyncControl::Continue, Some(err)))
                    }
                    (Some(410), "expired_day") => {
                        clear_day_pending(day); day.consecutive_failures = 0; stamp(day, RANKING_DAY_EXPIRED, None);
                        let _ = upsert_ranking_day_state(conn, day, now);
                        Ok(("skipped", DaySyncControl::Continue, None))
                    }
                    (Some(422), "future_day") => {
                        day.consecutive_failures += 1;
                        stamp(day, RANKING_DAY_RETRYING, Some((now + Duration::seconds(FUTURE_DAY_RETRY_DELAY_SECS)).timestamp_millis()));
                        let _ = upsert_ranking_day_state(conn, day, now);
                        Ok(("failed", DaySyncControl::Continue, Some(err)))
                    }
                    (Some(403), "client_withdrawn") | (Some(403), "client_disabled") | (Some(401), _) => {
                        cfg.participation_state = match (err.status_code, err.code.as_str()) {
                            (Some(403), "client_withdrawn") => RANKING_STATE_WITHDRAWN,
                            (Some(403), "client_disabled") => RANKING_STATE_DISABLED,
                            _ => RANKING_STATE_AUTH_INVALID,
                        }.into();
                        cfg.reporting_enabled = false;
                        self.clear_retry_after(&ctx.db_root);
                        clear_day_pending(day); stamp(day, RANKING_DAY_ERROR, None);
                        let _ = upsert_ranking_day_state(conn, day, now);
                        set_config_error(cfg, err.code.clone(), err.message.clone(), now_ms);
                        if let Ok(rev) = upsert_ranking_config(conn, cfg.clone(), now_ms) { cfg.config_revision = rev; }
                        Ok(("failed", DaySyncControl::HaltSeat, Some(err)))
                    }
                    (Some(400 | 413 | 415 | 422), _) => {
                        clear_day_pending(day); day.consecutive_failures += 1;
                        let backoff = compute_backoff_secs(day.consecutive_failures, err.retry_after_seconds);
                        stamp(day, RANKING_DAY_ERROR, Some((now + Duration::seconds(backoff)).timestamp_millis()));
                        let _ = upsert_ranking_day_state(conn, day, now);
                        self.record_config_error_locked(conn, cfg, &err);
                        Ok(("failed", DaySyncControl::Continue, Some(err)))
                    }
                    _ => {
                        day.consecutive_failures += 1;
                        let backoff = compute_backoff_secs(day.consecutive_failures, err.retry_after_seconds);
                        stamp(day, RANKING_DAY_RETRYING, Some((now + Duration::seconds(backoff)).timestamp_millis()));
                        let _ = upsert_ranking_day_state(conn, day, now);
                        self.record_config_error_locked(conn, cfg, &err);
                        let ctrl = if matches!(err.status_code, Some(429 | 503)) && err.retry_after_seconds > 0 {
                            self.record_retry_after(&ctx.db_root, err.retry_after_seconds);
                            DaySyncControl::HaltRound
                        } else { DaySyncControl::Continue };
                        Ok(("failed", ctrl, Some(err)))
                    }
                }
            }
            Err(err) => {
                day.consecutive_failures += 1;
                let backoff = compute_backoff_secs(day.consecutive_failures, 0);
                day.last_status = RANKING_DAY_RETRYING.into(); day.last_error_code = "network_error".into();
                day.last_error_message = redact_text(&err.message, &[secret]);
                day.last_attempt_at_ms = Some(now_ms); day.next_retry_at_ms = Some((now + Duration::seconds(backoff)).timestamp_millis()); day.updated_at_ms = now_ms;
                let _ = upsert_ranking_day_state(conn, day, now);
                self.record_config_error_locked(conn, cfg, &err);
                Ok(("failed", DaySyncControl::Continue, Some(err)))
            }
        });
        res.unwrap_or_else(|e| ("failed", DaySyncControl::Continue, Some(e)))
    }

    fn record_config_error_locked(&self, conn: &rusqlite::Connection, cfg: &mut RankingConfig, err: &RankingError) {
        let now_ms = self.now().timestamp_millis();
        let code = if err.code.is_empty() { "ranking_error".into() } else { err.code.clone() };
        set_config_error(cfg, code, redact_text(&err.message, &[]), now_ms);
        let _ = record_ranking_sync_outcome(conn, cfg, now_ms);
    }

    async fn build_status_async(
        &self, ctx: &RankingRuntimeContext, cfg: &RankingConfig, cpa_server_id: &str, checked: bool, bypass_summary_cache: bool,
    ) -> Result<RankingStatusDto, RankingError> {
        let now = self.now();
        let today_str = now.format("%Y-%m-%d").to_string();
        let yesterday_str = (now - Duration::days(1)).format("%Y-%m-%d").to_string();
        let day_states = self.with_db(&ctx.db_root, |c| list_ranking_day_states(c, &[&yesterday_str, &today_str]).map_err(internal_err))?;
        let today = self.build_day_status_async(ctx, cfg, &today_str, day_states.get(&today_str), bypass_summary_cache).await;
        let yesterday = self.build_day_status_async(ctx, cfg, &yesterday_str, day_states.get(&yesterday_str), bypass_summary_cache).await;
        let pending_oauth = (!cfg.pending_request_id.trim().is_empty() && !cfg.pending_authorize_url.trim().is_empty()).then(|| PendingOAuthStatusDto {
            authorize_url: cfg.pending_authorize_url.clone(), started_at_ms: cfg.pending_started_at_ms,
            expires_at_ms: cfg.pending_expires_at_ms, is_expired: cfg.pending_expires_at_ms.is_some_and(|exp| now.timestamp_millis() >= exp),
        });
        let server_id_matched = if !cfg.bound_server_id.is_empty() && !cpa_server_id.is_empty() {
            cfg.bound_server_id.eq_ignore_ascii_case(cpa_server_id)
        } else { cfg.bound_server_id.is_empty() && !cpa_server_id.is_empty() };

        Ok(RankingStatusDto {
            service_url: cfg.service_url.clone(), is_default_service: cfg.service_url.eq_ignore_ascii_case(DEFAULT_RANKING_SERVICE_URL),
            participation_state: cfg.participation_state.clone(), reporting_enabled: cfg.reporting_enabled, has_credential: cfg.has_credential,
            client_id: cfg.client_id.clone(), display_name: cfg.display_name.clone(), avatar_id: cfg.avatar_id.clone(), avatar_url: cfg.avatar_url.clone(),
            bound_server_id: cfg.bound_server_id.clone(), cpa_server_id: cpa_server_id.to_string(), cpa_server_id_checked: checked,
            server_id_matched, usage_ingest_active: ctx.ingest_active, pending_oauth, last_sync_at_ms: cfg.last_sync_at_ms,
            last_error_code: cfg.last_error_code.clone(), last_error_message: cfg.last_error_message.clone(), last_error_at_ms: cfg.last_error_at_ms,
            today, yesterday, sync_interval_seconds: normalize_sync_interval_secs(cfg.sync_interval_seconds), config_revision: cfg.config_revision,
        })
    }

    async fn build_day_status_async(
        &self, ctx: &RankingRuntimeContext, cfg: &RankingConfig, utc_day: &str,
        persisted: Option<&RankingDayState>, bypass_summary_cache: bool,
    ) -> DaySyncStatusDto {
        let mut out = DaySyncStatusDto { utc_day: utc_day.into(), status: RANKING_DAY_IDLE.into(), ..Default::default() };
        if let Some(p) = persisted.filter(|p| p.utc_day == utc_day && p.service_url == cfg.service_url && p.server_id == cfg.bound_server_id) {
            out.status = p.last_status.clone(); out.committed_revision = p.committed_revision;
            out.committed_requests = p.committed_requests; out.committed_tokens = p.committed_tokens;
            out.committed_models = p.committed_models; out.committed_at_ms = p.committed_at_ms;
            out.has_pending = p.pending_revision.is_some() && !p.pending_payload_json.is_empty();
            out.pending_revision = p.pending_revision; out.remote_conflict_revision = p.remote_conflict_revision;
            out.last_attempt_at_ms = p.last_attempt_at_ms; out.next_retry_at_ms = p.next_retry_at_ms;
            out.consecutive_failures = p.consecutive_failures; out.last_error_code = p.last_error_code.clone();
            out.last_error_message = p.last_error_message.clone();
        }
        if matches!(cfg.participation_state.as_str(), RANKING_STATE_NOT_JOINED | RANKING_STATE_SERVICE_URL_MISMATCH) { return out; }
        let now = self.now();
        let summary_key = format!("{}|{}", ctx.db_root.display(), utc_day);
        if !bypass_summary_cache {
            if let Some(c) = read_rw(&self.cache).day_summaries.get(&summary_key)
                .filter(|c| (now - c.fetched_at).num_milliseconds() < DEFAULT_DAY_SUMMARY_TTL_MS)
            {
                out.local_source = c.source.clone(); out.pending_inbox_count = c.pending_inbox_count;
                out.has_ingest_gap = c.has_ingest_gap; out.local_requests = c.requests;
                out.local_tokens = c.tokens; out.local_models = c.models;
                return out;
            }
        }
        if let Ok(snap) = self.read_snapshot_async(&ctx.db_root, utc_day).await {
            let (requests, tokens, models) = summarize_ranking_models(&snap.models);
            out.local_source = snap.source.clone(); out.pending_inbox_count = snap.pending_inbox_count;
            out.has_ingest_gap = snap.has_ingest_gap; out.local_requests = requests;
            out.local_tokens = tokens; out.local_models = models;
            write_rw(&self.cache).day_summaries.insert(summary_key, CachedDaySummary {
                source: snap.source, pending_inbox_count: snap.pending_inbox_count,
                has_ingest_gap: snap.has_ingest_gap, requests, tokens, models, fetched_at: now,
            });
        }
        out
    }

    fn resolve_utc_day_selector(&self, selector: &str) -> Result<String, RankingError> {
        let now = self.now();
        let (today, yesterday) = (now.format("%Y-%m-%d").to_string(), (now - Duration::days(1)).format("%Y-%m-%d").to_string());
        match selector.trim().to_ascii_lowercase().as_str() {
            "" | "today" => Ok(today),
            "yesterday" => Ok(yesterday),
            other => {
                parse_ranking_utc_day(other).map_err(|_| RankingError::invalid_parameter("invalid UTC day selector"))?;
                if other != today && other != yesterday { return Err(RankingError::invalid_parameter("only UTC today or yesterday is allowed")); }
                Ok(other.to_string())
            }
        }
    }

    fn target_sync_days(&self, target: Option<&str>) -> Result<Vec<String>, RankingError> {
        if let Some(raw) = target.map(str::trim).filter(|s| !s.is_empty()) { return Ok(vec![self.resolve_utc_day_selector(raw)?]); }
        let now = self.now();
        Ok(vec![(now - Duration::days(1)).format("%Y-%m-%d").to_string(), now.format("%Y-%m-%d").to_string()])
    }

    pub(crate) fn sync_interval_for(&self, ctx: &RankingRuntimeContext) -> StdDuration {
        self.with_db(&ctx.db_root, |c| self.read_config(c, &ctx.service_url))
            .map(|cfg| StdDuration::from_secs(normalize_sync_interval_secs(cfg.sync_interval_seconds) as u64))
            .unwrap_or(DEFAULT_SYNC_INTERVAL)
    }

    fn invalidate_day_summary_cache(&self) { write_rw(&self.cache).day_summaries.clear(); }
    fn invalidate_leaderboard_cache(&self) {
        let mut g = write_rw(&self.cache);
        g.leaderboards.clear();
        g.leaderboard_floor = self.leaderboard_seq.load(Ordering::Acquire);
        g.day_summaries.clear();
    }
    fn invalidate_all_caches(&self) {
        let mut g = write_rw(&self.cache);
        g.leaderboards.clear();
        g.leaderboard_floor = self.leaderboard_seq.load(Ordering::Acquire);
        g.catalogs.clear();
        g.avatar_images.clear();
        g.day_summaries.clear();
    }
}

fn project_leaderboard_dto(lb: &LeaderboardResponse, my_client_id: &str) -> RankingLeaderboardResponseDto {
    let (mut my_entry, mut entries) = (None, Vec::with_capacity(lb.entries.len()));
    for e in &lb.entries {
        let dto = RankingLeaderboardEntryDto {
            rank: e.rank, client_id: e.client_id.clone(), display_name: e.display_name.clone(),
            avatar_id: e.avatar_id.clone(), avatar_url: e.avatar_url.clone(),
            reporting_clients: e.reporting_clients.clone(), metric: e.metric.clone(), details: e.details.clone(),
        };
        if my_entry.is_none() && !my_client_id.is_empty() && e.client_id == my_client_id { my_entry = Some(dto.clone()); }
        entries.push(dto);
    }
    let total_entries = entries.len();
    RankingLeaderboardResponseDto {
        board: lb.board.clone(), period: lb.period.clone(), start: lb.start.clone(), end: lb.end.clone(),
        generated_at: lb.generated_at.clone(), my_client_id: my_client_id.to_string(), my_entry, entries, total_entries,
    }
}

fn utc_day_start(dt: DateTime<Utc>) -> DateTime<Utc> {
    Utc.from_utc_datetime(&dt.date_naive().and_hms_opt(0, 0, 0).unwrap())
}

fn compute_backoff_secs(failures: i64, retry_after_seconds: i64) -> i64 {
    let mut delay = (BASE_SYNC_BACKOFF_SECS << (failures.max(1) - 1).min(6) as u32)
        .min(MAX_SYNC_BACKOFF_SECS).max(retry_after_seconds.min(MAX_SYNC_BACKOFF_SECS));
    let mut byte = [0u8; 1];
    let _ = crate::crypto::fill_random_bytes(&mut byte);
    let jitter = (delay / 7).max(0);
    if jitter > 0 { delay += (i64::from(byte[0]) % jitter).max(0); }
    delay
}

fn compute_sync_loop_jitter(base: StdDuration) -> StdDuration {
    let max_j = (base.as_secs() / 10).min(MAX_SYNC_LOOP_JITTER_SECS);
    if max_j == 0 { return StdDuration::ZERO; }
    let mut byte = [0u8; 1];
    let _ = crate::crypto::fill_random_bytes(&mut byte);
    StdDuration::from_secs(u64::from(byte[0]) % (max_j + 1))
}

pub fn start_ranking_sync(app: ecpa_core::runtime::AppHandle) {
    let Some(state) = app.try_state::<RankingState>() else { return };
    let token = CancellationToken::new();
    if let Some(prev) = lock_mu(&state.shutdown).replace(token.clone()) { prev.cancel(); }
    let (engine, wake) = (Arc::clone(&state.engine), Arc::clone(&state.engine.wake));
    ecpa_core::runtime::async_runtime::spawn(async move {
        tokio::select! { _ = token.cancelled() => return, _ = wake.notified() => {}, _ = tokio::time::sleep(DEFAULT_STARTUP_SYNC_DELAY) => {} }
        while !token.is_cancelled() {
            let mut next_delay = DEFAULT_SYNC_INTERVAL;
            if let (Some(remote), Some(gui)) = (app.try_state::<ecpa_core::remote_cpa::RemoteCpaState>(), app.try_state::<ecpa_core::GuiConfigState>()) {
                if let Ok(ctx) = resolve_runtime_context(remote.inner(), gui.inner(), None).await {
                    match engine.sync_now(&ctx, SyncOptions::default()).await {
                        Ok(res) => {
                            let held = [res.status.today.status.as_str(), res.status.yesterday.status.as_str()].into_iter()
                                .any(|s| matches!(s, RANKING_DAY_REGRESSION_HOLD | RANKING_DAY_CONFLICT));
                            if !res.synced_days.is_empty() || !res.failed_days.is_empty() || held {
                                let dirty = !res.synced_days.is_empty();
                                emit_ranking_status_updated(&app, RankingStatusUpdatedEvent { synced_days: res.synced_days, failed_days: res.failed_days, leaderboard_dirty: dirty });
                            }
                        }
                        Err(err) if err.code == "server_id_mismatch" => emit_ranking_status_updated(&app, RankingStatusUpdatedEvent::dirty(false)),
                        Err(_) => {}
                    }
                    next_delay = engine.sync_interval_for(&ctx);
                    if let Some(wait) = engine.remaining_retry_after(&ctx.db_root) { next_delay = next_delay.max(wait); }
                    next_delay = next_delay.saturating_add(compute_sync_loop_jitter(next_delay));
                }
            }
            tokio::select! { _ = token.cancelled() => break, _ = wake.notified() => {}, _ = tokio::time::sleep(next_delay) => {} }
        }
    });
}

pub fn stop_ranking_sync(app: &ecpa_core::runtime::AppHandle) { if let Some(s) = app.try_state::<RankingState>() { s.stop(); } }
pub fn wake_ranking_sync(app: &ecpa_core::runtime::AppHandle) { if let Some(s) = app.try_state::<RankingState>() { s.wake(); } }
