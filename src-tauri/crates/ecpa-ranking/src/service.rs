use crate::{
    crypto::{
        decrypt_ranking_secret, encrypt_ranking_secret, generate_credential,
        load_or_create_ranking_key, redact_text,
    },
    protocol::{
        is_valid_board, is_valid_period, parse_github_avatar_url, parse_positive_i64,
        AvatarCatalog, AvatarImage, LeaderboardEntry, LeaderboardResponse, OverallDetails,
        RankingError, RankingHttpClient, ReportItem, BOARD_OVERALL, PERIOD_TODAY, SCHEMA_VERSION,
    },
    snapshot::{build_daily_report, summarize_ranking_models},
    storage::{
        ensure_ranking_tables, get_ranking_config, get_ranking_day_state, list_ranking_day_states,
        normalize_sync_interval_secs, parse_ranking_utc_day, read_ranking_daily_snapshot,
        record_ranking_sync_outcome, reset_ranking_state, save_ranking_config,
        upsert_ranking_config, upsert_ranking_day_state, RankingConfig, RankingDayState,
        DEFAULT_RANKING_SERVICE_URL, DEFAULT_RANKING_SYNC_INTERVAL_SECS,
        MAX_RANKING_SYNC_INTERVAL_SECS, MIN_RANKING_SYNC_INTERVAL_SECS,
        RANKING_CONFIG_CONFLICT_ERR, RANKING_DAY_CONFLICT, RANKING_DAY_ERROR, RANKING_DAY_EXPIRED,
        RANKING_DAY_IDLE, RANKING_DAY_PENDING, RANKING_DAY_REGRESSION_HOLD, RANKING_DAY_RETRYING,
        RANKING_DAY_SYNCED, RANKING_STATE_ACTIVE, RANKING_STATE_AUTH_INVALID,
        RANKING_STATE_DISABLED, RANKING_STATE_NOT_JOINED, RANKING_STATE_PAUSED,
        RANKING_STATE_PENDING_OAUTH, RANKING_STATE_SERVER_ID_MISMATCH,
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
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
    time::Duration as StdDuration,
};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const DEFAULT_SYNC_INTERVAL: StdDuration =
    StdDuration::from_secs(DEFAULT_RANKING_SYNC_INTERVAL_SECS as u64);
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

#[derive(Clone, Debug, Serialize)]
pub struct RankingStatusUpdatedEvent {
    pub synced_days: Vec<String>,
    pub failed_days: Vec<String>,
    pub leaderboard_dirty: bool,
}

pub(crate) fn emit_ranking_status_updated(
    app: &ecpa_core::runtime::AppHandle,
    event: RankingStatusUpdatedEvent,
) {
    if app.host().is_ui_active() {
        let _ = app.emit_to("main", RANKING_STATUS_UPDATED_EVENT, event);
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct PendingOAuthStatusDto {
    pub authorize_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    pub is_expired: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct DaySyncStatusDto {
    pub utc_day: String,
    pub status: String,
    pub committed_revision: i64,
    pub committed_requests: i64,
    pub committed_tokens: i64,
    pub committed_models: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub committed_at_ms: Option<i64>,
    pub has_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_conflict_revision: Option<i64>,
    pub local_requests: i64,
    pub local_tokens: i64,
    pub local_models: i64,
    pub local_source: String,
    pub pending_inbox_count: i64,
    pub has_ingest_gap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_attempt_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_retry_at_ms: Option<i64>,
    pub consecutive_failures: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_error_code: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_error_message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingStatusDto {
    pub service_url: String,
    pub is_default_service: bool,
    pub participation_state: String,
    pub reporting_enabled: bool,
    pub has_credential: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub avatar_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub avatar_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bound_server_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cpa_server_id: String,
    pub cpa_server_id_checked: bool,
    pub server_id_matched: bool,
    pub usage_ingest_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_oauth: Option<PendingOAuthStatusDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_sync_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_error_code: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_error_message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error_at_ms: Option<i64>,
    pub today: DaySyncStatusDto,
    pub yesterday: DaySyncStatusDto,
    pub sync_interval_seconds: i64,
    pub config_revision: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingLeaderboardEntryDto {
    pub rank: i64,
    pub client_id: String,
    pub display_name: String,
    pub avatar_id: String,
    pub avatar_url: Option<String>,
    pub reporting_clients: Vec<String>,
    pub metric: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<OverallDetails>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingLeaderboardResponseDto {
    pub board: String,
    pub period: String,
    pub start: String,
    pub end: Option<String>,
    pub generated_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub my_client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub my_entry: Option<RankingLeaderboardEntryDto>,
    pub entries: Vec<RankingLeaderboardEntryDto>,
    pub total_entries: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingAvatarDto {
    pub data_url: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingPreviewSnapshotDto {
    pub utc_day: String,
    pub schema_version: i32,
    pub reporting_client: String,
    pub source: String,
    pub is_detail_retained: bool,
    pub pending_inbox_count: i64,
    pub has_ingest_gap: bool,
    pub total_requests: i64,
    pub total_tokens: i64,
    pub model_count: i64,
    #[serde(skip_serializing_if = "is_zero_usize")]
    pub dropped_models: usize,
    pub items: Vec<ReportItem>,
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingCompleteOutcomeDto {
    pub outcome: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub created: bool,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub retry_after_seconds: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error_code: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    pub status: RankingStatusDto,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Serialize)]
pub struct RankingSyncResultDto {
    pub synced_days: Vec<String>,
    pub skipped_days: Vec<String>,
    pub failed_days: Vec<String>,
    pub status: RankingStatusDto,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SyncOptions {
    pub(crate) manual: bool,
    pub(crate) force_conflict_override: bool,
    pub(crate) target_day: Option<String>,
}

#[derive(Clone)]
struct CachedLeaderboard {
    data: LeaderboardResponse,
    fetched_at: DateTime<Utc>,
    last_forced_at: Option<DateTime<Utc>>,
    seq: u64,
}

#[derive(Clone)]
struct CachedCatalog {
    catalog: AvatarCatalog,
    fetched_at: DateTime<Utc>,
}

#[derive(Clone)]
struct CachedDaySummary {
    source: String,
    pending_inbox_count: i64,
    has_ingest_gap: bool,
    requests: i64,
    tokens: i64,
    models: i64,
    fetched_at: DateTime<Utc>,
}

#[derive(Default)]
struct RankingCache {
    leaderboards: HashMap<String, CachedLeaderboard>,
    leaderboard_floor: u64,
    catalogs: HashMap<String, CachedCatalog>,
    avatar_images: HashMap<String, AvatarImage>,
    day_summaries: HashMap<String, CachedDaySummary>,
}

#[derive(Default)]
struct CachedServerId {
    server_id: String,
    checked_at: Option<DateTime<Utc>>,
}

#[derive(Clone)]
pub(crate) struct RankingRuntimeContext {
    pub(crate) db_root: PathBuf,
    pub(crate) key_path: PathBuf,
    pub(crate) service_url: String,
    pub(crate) proxy_url: Option<String>,
    pub(crate) ingest_active: bool,
    pub(crate) target: Option<ecpa_core::remote_cpa::Target>,
    pub(crate) local_config: Option<ecpa_core::GuiConfigFile>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DaySyncControl {
    Continue,
    HaltRound,
    HaltSeat,
}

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
            client: RankingHttpClient::default(),
            op_mu: AsyncMutex::new(()),
            unsaved_conflict_holds: Mutex::new(HashMap::new()),
            cache: RwLock::new(RankingCache::default()),
            in_flight: Mutex::new(HashMap::new()),
            retry_after_until: Mutex::new(HashMap::new()),
            leaderboard_seq: AtomicU64::new(0),
            server_ids: Mutex::new(HashMap::new()),
            initialized_roots: Mutex::new(HashSet::new()),
            wake: Arc::new(Notify::new()),
            now_override: None,
            server_id_override: None,
        }
    }
}

pub struct RankingState {
    pub(crate) engine: Arc<RankingEngine>,
    shutdown: Mutex<Option<CancellationToken>>,
}

impl Default for RankingState {
    fn default() -> Self {
        Self {
            engine: Arc::new(RankingEngine::default()),
            shutdown: Mutex::new(None),
        }
    }
}

impl RankingState {
    pub(crate) fn wake(&self) {
        self.engine.wake.notify_one();
    }

    pub(crate) fn stop(&self) {
        if let Some(token) = self
            .shutdown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            token.cancel();
        }
    }
}

/// Validates CPA's `server.server-id` format: a 36-character nonzero hyphenated UUID.
pub(crate) fn normalize_server_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() != 36 {
        return None;
    }
    let parsed = Uuid::parse_str(trimmed).ok()?;
    if parsed.is_nil() {
        return None;
    }
    Some(parsed.hyphenated().to_string())
}

pub(crate) fn configured_ranking_service_url() -> Result<String, RankingError> {
    let raw = std::env::var(RANKING_SERVICE_URL_ENV).unwrap_or_default();
    validate_and_normalize_service_url(&raw)
}

pub(crate) async fn resolve_runtime_context(
    remote: &ecpa_core::remote_cpa::RemoteCpaState,
    gui_config: &ecpa_core::GuiConfigState,
    target_revision: Option<u32>,
) -> Result<RankingRuntimeContext, RankingError> {
    let target = remote
        .usage_target(target_revision)
        .await
        .map_err(|err| RankingError::new("cpa_target_changed", err))?;
    let base_dir = ecpa_core::core_base_dir()
        .map_err(|err| RankingError::new("ranking_internal_error", err))?;
    let db_root = ecpa_usage::database_root(base_dir.join("usage-records"), target.as_ref());
    let key_path = base_dir.join("ranking.key");
    let service_url = configured_ranking_service_url()?;
    let local_cfg = gui_config.snapshot().ok();
    let proxy_url = local_cfg
        .as_ref()
        .map(ecpa_core::network_proxy::resolve)
        .filter(|s| !s.trim().is_empty());
    let ingest_active = if target.is_some() {
        true
    } else {
        local_cfg
            .as_ref()
            .map(|c| c.usage_statistics_enabled)
            .unwrap_or(true)
    };
    Ok(RankingRuntimeContext {
        db_root,
        key_path,
        service_url,
        proxy_url,
        ingest_active,
        target,
        local_config: local_cfg,
    })
}

async fn fetch_live_cpa_server_id(
    ctx: &RankingRuntimeContext,
) -> Result<String, String> {
    let builder = if let Some(target) = ctx.target.as_ref() {
        target
            .request(reqwest::Method::GET, "server/server-id")
            .map_err(|err| format!("Failed to prepare remote server-id request: {err:?}"))?
    } else {
        let Some(cfg) = ctx.local_config.as_ref() else {
            return Err("Local CPA configuration unavailable".to_string());
        };
        let endpoint = ecpa_core::management_api::management_endpoint(cfg, "server/server-id")?;
        let auth = ecpa_core::management_api::management_authorization(cfg)?;
        ecpa_core::management_api::management_http_client()?
            .get(endpoint)
            .header(reqwest::header::AUTHORIZATION, auth)
    };

    let resp = builder
        .timeout(StdDuration::from_secs(6))
        .send()
        .await
        .map_err(|err| format!("CPA management request failed: {}", err.without_url()))?;
    let status = resp.status();
    if matches!(
        status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
    ) {
        // Gateway is reachable, but older than CPA v8.1.0 (no server-id capability).
        return Ok(String::new());
    }
    if !status.is_success() {
        return Err(format!("CPA returned HTTP {}", status.as_u16()));
    }
    let header_id = resp
        .headers()
        .get(SERVER_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(normalize_server_id);
    let body = resp.text().await.unwrap_or_default();
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
        let raw = json
            .get("server-id")
            .or_else(|| json.get("server_id"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if let Some(norm) = normalize_server_id(raw) {
            return Ok(norm);
        }
        if raw.trim().is_empty() {
            if let Some(hdr) = header_id {
                return Ok(hdr);
            }
        }
        return Ok(String::new());
    }
    Ok(header_id.unwrap_or_default())
}

impl RankingEngine {
    #[cfg(test)]
    pub(crate) fn with_test_hooks(
        github_avatar_origin: Option<String>,
        now_override: Option<Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>>,
        server_id_override: Option<Arc<dyn Fn() -> Result<String, String> + Send + Sync>>,
    ) -> Self {
        let mut engine = Self::default();
        if let Some(origin) = github_avatar_origin {
            engine.client.github_avatar_origin = origin;
        }
        engine.now_override = now_override;
        engine.server_id_override = server_id_override;
        engine
    }

    fn now(&self) -> DateTime<Utc> {
        if let Some(ref f) = self.now_override {
            f()
        } else {
            Utc::now()
        }
    }

    fn acquire_in_flight_lock(&self, key: &str) -> Arc<AsyncMutex<()>> {
        let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(key).and_then(Weak::upgrade) {
            return existing;
        }
        if map.len() > 128 {
            map.retain(|_, weak| weak.strong_count() > 0);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        map.insert(key.to_string(), Arc::downgrade(&lock));
        lock
    }

    pub(crate) fn remaining_retry_after(&self, db_root: &Path) -> Option<StdDuration> {
        let now = self.now();
        let mut map = self
            .retry_after_until
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let until = *map.get(db_root)?;
        let remaining_ms = (until - now).num_milliseconds();
        if remaining_ms > 0 {
            Some(StdDuration::from_millis(remaining_ms as u64))
        } else {
            map.remove(db_root);
            None
        }
    }

    fn record_retry_after(&self, db_root: &Path, retry_after_secs: i64) {
        if retry_after_secs <= 0 {
            return;
        }
        let capped = retry_after_secs.min(MAX_SYNC_BACKOFF_SECS);
        let until = self.now() + Duration::seconds(capped);
        let mut map = self
            .retry_after_until
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match map.get_mut(db_root) {
            Some(existing) if *existing < until => *existing = until,
            Some(_) => {}
            None => {
                map.insert(db_root.to_path_buf(), until);
            }
        }
    }

    fn clear_retry_after(&self, db_root: &Path) {
        self.retry_after_until
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(db_root);
    }

    fn open_db(&self, root: &Path) -> Result<rusqlite::Connection, RankingError> {
        let needs_init = {
            let set = self
                .initialized_roots
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            !set.contains(root)
        };
        if needs_init {
            ecpa_usage::initialize_usage_storage_at(root)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?;
            self.initialized_roots
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(root.to_path_buf());
        }
        let conn = ecpa_usage::open_usage_database_at(root)
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        ensure_ranking_tables(&conn)
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        Ok(conn)
    }

    fn has_different_binding(cfg: &RankingConfig, service_url: &str) -> bool {
        cfg.service_url != service_url
            && (cfg.has_credential || !cfg.client_id.is_empty() || !cfg.pending_request_id.is_empty())
    }

    fn read_config(
        &self,
        conn: &rusqlite::Connection,
        service_url: &str,
    ) -> Result<RankingConfig, RankingError> {
        let mut cfg = get_ranking_config(conn)
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        if Self::has_different_binding(&cfg, service_url) {
            let revision = cfg.config_revision;
            cfg = RankingConfig::default_opt_out();
            cfg.config_revision = revision;
            cfg.participation_state = RANKING_STATE_SERVICE_URL_MISMATCH.to_string();
        }
        cfg.service_url = service_url.to_string();
        Ok(cfg)
    }

    fn read_writable_config(
        &self,
        conn: &rusqlite::Connection,
        service_url: &str,
    ) -> Result<RankingConfig, RankingError> {
        let cfg = self.read_config(conn, service_url)?;
        if cfg.participation_state == RANKING_STATE_SERVICE_URL_MISMATCH {
            return Err(RankingError::new(
                "service_url_mismatch",
                "local ranking binding belongs to a different service URL",
            ));
        }
        Ok(cfg)
    }

    async fn live_server_id(
        &self,
        ctx: &RankingRuntimeContext,
        force_refresh: bool,
    ) -> (String, bool) {
        let now = self.now();
        if !force_refresh {
            let map = self.server_ids.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = map.get(&ctx.db_root) {
                if let Some(checked_at) = entry.checked_at {
                    if (now - checked_at).num_milliseconds() < DEFAULT_SERVER_ID_CACHE_TTL_MS {
                        return (entry.server_id.clone(), true);
                    }
                }
            }
        }
        let fetched = if let Some(ref f) = self.server_id_override {
            f()
        } else {
            fetch_live_cpa_server_id(ctx).await
        };
        match fetched {
            Ok(raw) => {
                let normalized = normalize_server_id(&raw).unwrap_or_default();
                let mut map = self.server_ids.lock().unwrap_or_else(|e| e.into_inner());
                map.insert(
                    ctx.db_root.clone(),
                    CachedServerId {
                        server_id: normalized.clone(),
                        checked_at: Some(now),
                    },
                );
                (normalized, true)
            }
            Err(_) => (String::new(), false),
        }
    }

    async fn require_live_server_id(
        &self,
        ctx: &RankingRuntimeContext,
    ) -> Result<String, RankingError> {
        let (live_id, checked) = self.live_server_id(ctx, true).await;
        if !checked || live_id.is_empty() {
            return Err(RankingError::new(
                "cpa_server_id_unavailable",
                "CPA server_id is unavailable; CPA v8.1.0+ with a valid server.server-id is required",
            ));
        }
        Ok(live_id)
    }

    #[cfg(test)]
    pub(crate) async fn get_status(
        &self,
        ctx: &RankingRuntimeContext,
    ) -> Result<RankingStatusDto, RankingError> {
        self.get_status_with_refresh(ctx, false).await
    }

    pub(crate) async fn get_status_with_refresh(
        &self,
        ctx: &RankingRuntimeContext,
        force_refresh: bool,
    ) -> Result<RankingStatusDto, RankingError> {
        let cfg = {
            let conn = self.open_db(&ctx.db_root)?;
            self.read_config(&conn, &ctx.service_url)?
        };
        let (cpa_server_id, checked) = self.live_server_id(ctx, false).await;
        let conn = self.open_db(&ctx.db_root)?;
        self.build_status_with_options(&conn, ctx, &cfg, &cpa_server_id, checked, force_refresh)
    }

    pub(crate) fn preview_day(
        &self,
        ctx: &RankingRuntimeContext,
        day_selector: Option<&str>,
    ) -> Result<RankingPreviewSnapshotDto, RankingError> {
        let utc_day = self.resolve_utc_day_selector(day_selector.unwrap_or("today"))?;
        let conn = self.open_db(&ctx.db_root)?;
        let snap = read_ranking_daily_snapshot(&conn, &utc_day)
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        let built = build_daily_report(&snap.models, 1)
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        Ok(RankingPreviewSnapshotDto {
            utc_day,
            schema_version: SCHEMA_VERSION,
            reporting_client: built.payload.reporting_client,
            source: snap.source,
            is_detail_retained: snap.is_detail_retained,
            pending_inbox_count: snap.pending_inbox_count,
            has_ingest_gap: snap.has_ingest_gap,
            total_requests: built.total_requests,
            total_tokens: built.total_tokens,
            model_count: built.model_count,
            dropped_models: built.dropped_models,
            items: built.payload.items,
        })
    }

    pub(crate) async fn get_leaderboard(
        &self,
        ctx: &RankingRuntimeContext,
        board: Option<&str>,
        period: Option<&str>,
        force_refresh: bool,
    ) -> Result<RankingLeaderboardResponseDto, RankingError> {
        let board = board
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| BOARD_OVERALL.to_string());
        let period = period
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| PERIOD_TODAY.to_string());
        if !is_valid_board(&board) || !is_valid_period(&period) {
            return Err(RankingError::invalid_parameter(
                "invalid leaderboard board or period",
            ));
        }

        let cfg = {
            let conn = self.open_db(&ctx.db_root)?;
            self.read_config(&conn, &ctx.service_url)?
        };
        let cache_key = format!("{}|{}|{}", cfg.service_url, board, period);

        let check_cached = |now: DateTime<Utc>| -> Option<LeaderboardResponse> {
            let day_start = utc_day_start(now);
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            let cached = guard.leaderboards.get(&cache_key)?;
            if cached.fetched_at < day_start {
                return None;
            }
            if force_refresh {
                let within_cooldown = cached.last_forced_at.is_some_and(|forced_at| {
                    (now - forced_at).num_milliseconds() < DEFAULT_LEADERBOARD_FORCE_COOLDOWN_MS
                });
                if within_cooldown {
                    return Some(cached.data.clone());
                }
            } else if (now - cached.fetched_at).num_milliseconds() < DEFAULT_LEADERBOARD_TTL_MS {
                return Some(cached.data.clone());
            }
            None
        };

        if let Some(hit) = check_cached(self.now()) {
            return Ok(project_leaderboard_dto(&hit, &cfg.client_id));
        }

        // Coalesce concurrent fetches for the same board/period key.
        let flight_lock = self.acquire_in_flight_lock(&format!("lb|{cache_key}"));
        let _flight_guard = flight_lock.lock().await;

        let now = self.now();
        if let Some(hit) = check_cached(now) {
            return Ok(project_leaderboard_dto(&hit, &cfg.client_id));
        }

        let (cached_opt, seq) = {
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            let seq = self.leaderboard_seq.fetch_add(1, Ordering::AcqRel) + 1;
            (guard.leaderboards.get(&cache_key).cloned(), seq)
        };

        let if_none_match = cached_opt
            .as_ref()
            .map(|c| c.data.etag.as_str())
            .unwrap_or("");
        let resp = self
            .client
            .get_leaderboard(
                &cfg.service_url,
                &board,
                &period,
                if_none_match,
                ctx.proxy_url.as_deref(),
            )
            .await?;

        let done_at = self.now();
        if resp.not_modified {
            let Some(cached) = cached_opt else {
                return Err(RankingError::protocol(
                    "not modified without a cached leaderboard",
                ));
            };
            let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
            if let Some(current) = guard.leaderboards.get_mut(&cache_key) {
                if current.seq == cached.seq {
                    if done_at > current.fetched_at {
                        current.fetched_at = done_at;
                    }
                    if force_refresh {
                        current.last_forced_at = Some(done_at);
                    }
                }
                return Ok(project_leaderboard_dto(&current.data, &cfg.client_id));
            }
            return Ok(project_leaderboard_dto(&cached.data, &cfg.client_id));
        }

        let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
        if let Some(current) = guard.leaderboards.get(&cache_key) {
            if current.seq > seq {
                return Ok(project_leaderboard_dto(&current.data, &cfg.client_id));
            }
        }
        if seq > guard.leaderboard_floor {
            guard.leaderboards.insert(
                cache_key,
                CachedLeaderboard {
                    data: resp.clone(),
                    fetched_at: done_at,
                    last_forced_at: if force_refresh { Some(done_at) } else { None },
                    seq,
                },
            );
        }
        Ok(project_leaderboard_dto(&resp, &cfg.client_id))
    }

    pub(crate) async fn get_avatar_data_url(
        &self,
        ctx: &RankingRuntimeContext,
        avatar_id: Option<&str>,
        github_avatar_url: Option<&str>,
    ) -> Result<RankingAvatarDto, RankingError> {
        let img = if let Some(gh_url) = github_avatar_url.map(str::trim).filter(|s| !s.is_empty()) {
            let avatar_ref = parse_github_avatar_url(gh_url)
                .ok_or_else(|| RankingError::invalid_parameter("invalid GitHub avatar URL"))?;
            self.get_github_avatar_cached(ctx, &avatar_ref).await?
        } else if let Some(id_raw) = avatar_id.map(str::trim).filter(|s| !s.is_empty()) {
            self.get_catalog_avatar_cached(ctx, id_raw).await?
        } else {
            return Err(RankingError::invalid_parameter(
                "either avatarId or githubAvatarUrl is required",
            ));
        };
        let encoded = BASE64.encode(&img.data);
        Ok(RankingAvatarDto {
            data_url: format!("data:{};base64,{encoded}", img.content_type),
        })
    }

    async fn get_avatar_catalog_cached(
        &self,
        ctx: &RankingRuntimeContext,
        force_refresh: bool,
    ) -> Result<AvatarCatalog, RankingError> {
        if !force_refresh {
            let now = self.now();
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.catalogs.get(&ctx.service_url) {
                if (now - cached.fetched_at).num_milliseconds() < DEFAULT_AVATAR_CATALOG_TTL_MS {
                    return Ok(cached.catalog.clone());
                }
            }
        }
        let flight_lock = self.acquire_in_flight_lock(&format!("catalog|{}", ctx.service_url));
        let _flight_guard = flight_lock.lock().await;
        if !force_refresh {
            let now = self.now();
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.catalogs.get(&ctx.service_url) {
                if (now - cached.fetched_at).num_milliseconds() < DEFAULT_AVATAR_CATALOG_TTL_MS {
                    return Ok(cached.catalog.clone());
                }
            }
        }
        let catalog = self
            .client
            .get_avatar_catalog(&ctx.service_url, ctx.proxy_url.as_deref())
            .await?;
        let fetched_at = self.now();
        let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
        guard.catalogs.insert(
            ctx.service_url.clone(),
            CachedCatalog {
                catalog: catalog.clone(),
                fetched_at,
            },
        );
        Ok(catalog)
    }

    async fn get_catalog_avatar_cached(
        &self,
        ctx: &RankingRuntimeContext,
        avatar_id_raw: &str,
    ) -> Result<AvatarImage, RankingError> {
        let avatar_id = parse_positive_i64(avatar_id_raw)
            .ok_or_else(|| RankingError::invalid_parameter("invalid avatar id"))?;
        let catalog = self.get_avatar_catalog_cached(ctx, false).await?;
        let rel_path = catalog
            .avatars
            .iter()
            .find(|item| item.avatar_id == avatar_id)
            .map(|item| item.path.clone())
            .ok_or_else(|| RankingError::new("not_found", "avatar not found"))?;
        let key = format!("{}|{}|{}", ctx.service_url, avatar_id, rel_path);
        {
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(img) = guard.avatar_images.get(&key) {
                return Ok(img.clone());
            }
        }
        let flight_lock = self.acquire_in_flight_lock(&format!("avatar|{key}"));
        let _flight_guard = flight_lock.lock().await;
        {
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(img) = guard.avatar_images.get(&key) {
                return Ok(img.clone());
            }
        }
        let img = self
            .client
            .get_avatar_image(&ctx.service_url, &rel_path, ctx.proxy_url.as_deref())
            .await?;
        let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
        if guard.avatar_images.len() > 256 {
            guard.avatar_images.clear();
        }
        guard.avatar_images.insert(key, img.clone());
        Ok(img)
    }

    async fn get_github_avatar_cached(
        &self,
        ctx: &RankingRuntimeContext,
        avatar_ref: &crate::protocol::GitHubAvatarRef,
    ) -> Result<AvatarImage, RankingError> {
        let key = format!("github|{}", avatar_ref.canonical_url());
        let is_immutable = !avatar_ref.version.is_empty();
        if is_immutable {
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(img) = guard.avatar_images.get(&key) {
                return Ok(img.clone());
            }
        }
        let flight_lock = self.acquire_in_flight_lock(&format!("avatar|{key}"));
        let _flight_guard = flight_lock.lock().await;
        if is_immutable {
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(img) = guard.avatar_images.get(&key) {
                return Ok(img.clone());
            }
        }
        let img = self
            .client
            .get_github_avatar(avatar_ref, ctx.proxy_url.as_deref())
            .await?;
        if is_immutable {
            let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
            if guard.avatar_images.len() > 256 {
                guard.avatar_images.clear();
            }
            guard.avatar_images.insert(key, img.clone());
        }
        Ok(img)
    }

    pub(crate) async fn update_settings(
        &self,
        ctx: &RankingRuntimeContext,
        reporting_enabled: Option<bool>,
        sync_interval_seconds: Option<i64>,
        config_revision: Option<i64>,
    ) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let cfg = {
            let conn = self.open_db(&ctx.db_root)?;
            let mut cfg = self.read_writable_config(&conn, &ctx.service_url)?;
            if let Some(expected) = config_revision {
                if expected != cfg.config_revision {
                    return Err(RankingError::new(
                        RANKING_CONFIG_CONFLICT_ERR,
                        "ranking settings changed; reload and retry",
                    ));
                }
            }

            let mut should_wake = false;
            let mut interval_changed = false;
            if let Some(interval_secs) = sync_interval_seconds {
                if !(MIN_RANKING_SYNC_INTERVAL_SECS..=MAX_RANKING_SYNC_INTERVAL_SECS)
                    .contains(&interval_secs)
                {
                    return Err(RankingError::invalid_parameter(format!(
                        "sync interval must be between {MIN_RANKING_SYNC_INTERVAL_SECS} and {MAX_RANKING_SYNC_INTERVAL_SECS} seconds"
                    )));
                }
                if cfg.sync_interval_seconds != interval_secs {
                    cfg.sync_interval_seconds = interval_secs;
                    interval_changed = true;
                }
            }
            if let Some(want) = reporting_enabled {
                if want {
                    if !cfg.has_credential || cfg.client_id.is_empty() {
                        return Err(RankingError::new(
                            "not_joined",
                            "ranking participation is not active",
                        ));
                    }
                    if matches!(
                        cfg.participation_state.as_str(),
                        RANKING_STATE_WITHDRAWN
                            | RANKING_STATE_DISABLED
                            | RANKING_STATE_AUTH_INVALID
                            | RANKING_STATE_SERVER_ID_MISMATCH
                    ) {
                        return Err(RankingError::new(
                            "not_joined",
                            format!(
                                "ranking participation cannot be resumed from state {}",
                                cfg.participation_state
                            ),
                        ));
                    }
                    if !ctx.ingest_active {
                        return Err(RankingError::new(
                            "usage_ingest_disabled",
                            "usage ingestion is disabled; enable usage collection before reporting to ranking",
                        ));
                    }
                    cfg.reporting_enabled = true;
                    cfg.participation_state = RANKING_STATE_ACTIVE.to_string();
                    cfg.last_error_code.clear();
                    cfg.last_error_message.clear();
                    cfg.last_error_at_ms = None;
                    should_wake = true;
                } else {
                    cfg.reporting_enabled = false;
                    if cfg.participation_state == RANKING_STATE_ACTIVE {
                        cfg.participation_state = RANKING_STATE_PAUSED.to_string();
                    }
                }
            }
            if interval_changed
                && cfg.reporting_enabled
                && cfg.participation_state == RANKING_STATE_ACTIVE
            {
                should_wake = true;
            }

            let now_ms = self.now().timestamp_millis();
            cfg.updated_at_ms = now_ms;
            let expected_rev = cfg.config_revision;
            let new_rev = save_ranking_config(&conn, cfg.clone(), expected_rev, now_ms).map_err(
                |err| {
                    if err == RANKING_CONFIG_CONFLICT_ERR {
                        RankingError::new(
                            RANKING_CONFIG_CONFLICT_ERR,
                            "ranking settings changed; reload and retry",
                        )
                    } else {
                        RankingError::new("ranking_internal_error", err)
                    }
                },
            )?;
            cfg.config_revision = new_rev;
            if should_wake {
                self.wake.notify_one();
            }
            cfg
        };
        let (cpa_server_id, checked) = self.live_server_id(ctx, false).await;
        let conn = self.open_db(&ctx.db_root)?;
        self.build_status(&conn, ctx, &cfg, &cpa_server_id, checked)
    }

    pub(crate) async fn start_registration(
        &self,
        ctx: &RankingRuntimeContext,
    ) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let mut cfg = {
            let conn = self.open_db(&ctx.db_root)?;
            self.read_writable_config(&conn, &ctx.service_url)?
        };
        let cpa_server_id = self.require_live_server_id(ctx).await?;
        if !cfg.bound_server_id.is_empty()
            && !cfg.bound_server_id.eq_ignore_ascii_case(&cpa_server_id)
        {
            return Err(RankingError::new(
                "server_id_mismatch",
                "CPA server_id changed since registration",
            ));
        }

        let secret = {
            let conn = self.open_db(&ctx.db_root)?;
            let key = load_or_create_ranking_key(&ctx.key_path)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?;

            if cfg.has_credential {
                decrypt_ranking_secret(&key, &cfg.credential_ciphertext, &cfg.credential_nonce)
                    .map_err(|err| RankingError::new("ranking_internal_error", err))?
            } else {
                let generated = generate_credential()
                    .map_err(|err| RankingError::new("ranking_internal_error", err))?;
                let (ct, nonce) = encrypt_ranking_secret(&key, &generated)
                    .map_err(|err| RankingError::new("ranking_internal_error", err))?;
                // Persist credential BEFORE calling upstream so a dropped response never orphans a secret.
                let now_ms = self.now().timestamp_millis();
                cfg.credential_ciphertext = ct;
                cfg.credential_nonce = nonce;
                cfg.has_credential = true;
                cfg.bound_server_id = cpa_server_id.clone();
                cfg.updated_at_ms = now_ms;
                let new_rev = upsert_ranking_config(&conn, cfg.clone(), now_ms)
                    .map_err(|err| RankingError::new("ranking_internal_error", err))?;
                cfg.config_revision = new_rev;
                generated
            }
        };

        let start_result = match self
            .client
            .start_registration(
                &cfg.service_url,
                &secret,
                &cpa_server_id,
                ctx.proxy_url.as_deref(),
            )
            .await
        {
            Ok(res) => res,
            Err(err) => {
                if let Ok(conn) = self.open_db(&ctx.db_root) {
                    self.record_config_error_locked(&conn, &mut cfg, &err);
                }
                return Err(err);
            }
        };

        let conn = self.open_db(&ctx.db_root)?;
        let now_ms = self.now().timestamp_millis();
        let expires_ms = now_ms + REGISTRATION_REQUEST_TTL_MS;
        cfg.bound_server_id = cpa_server_id.clone();
        cfg.pending_request_id = start_result.request_id;
        cfg.pending_authorize_url = start_result.authorize_url;
        cfg.pending_started_at_ms = Some(now_ms);
        cfg.pending_expires_at_ms = Some(expires_ms);
        if cfg.participation_state == RANKING_STATE_NOT_JOINED {
            cfg.participation_state = RANKING_STATE_PENDING_OAUTH.to_string();
        }
        cfg.last_error_code.clear();
        cfg.last_error_message.clear();
        cfg.last_error_at_ms = None;
        cfg.updated_at_ms = now_ms;

        let new_rev = upsert_ranking_config(&conn, cfg.clone(), now_ms)
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        cfg.config_revision = new_rev;
        self.build_status(&conn, ctx, &cfg, &cpa_server_id, true)
    }

    pub(crate) async fn complete_registration(
        &self,
        ctx: &RankingRuntimeContext,
    ) -> Result<RankingCompleteOutcomeDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let (mut cfg, secret) = {
            let conn = self.open_db(&ctx.db_root)?;
            let cfg = self.read_writable_config(&conn, &ctx.service_url)?;
            if cfg.pending_request_id.trim().is_empty() || !cfg.has_credential {
                return Err(RankingError::new(
                    "no_pending_registration",
                    "no pending ranking registration",
                ));
            }
            let key = load_or_create_ranking_key(&ctx.key_path)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?;
            let secret =
                decrypt_ranking_secret(&key, &cfg.credential_ciphertext, &cfg.credential_nonce)
                    .map_err(|err| RankingError::new("ranking_internal_error", err))?;
            (cfg, secret)
        };

        let result = self
            .client
            .complete_registration(
                &cfg.service_url,
                &secret,
                &cfg.pending_request_id,
                ctx.proxy_url.as_deref(),
            )
            .await;
        let (cpa_server_id, checked) = self.live_server_id(ctx, false).await;
        let conn = self.open_db(&ctx.db_root)?;

        let result = match result {
            Ok(res) => res,
            Err(err) if err.is_upstream => {
                let now_ms = self.now().timestamp_millis();
                let mut is_error_only = false;
                let mut retry_after_seconds = 0i64;
                let outcome = match (err.status_code, err.code.as_str()) {
                    (Some(403), "github_authorization_denied") => {
                        clear_pending_registration(&mut cfg);
                        if cfg.client_id.is_empty() {
                            cfg.participation_state = RANKING_STATE_NOT_JOINED.to_string();
                        }
                        "denied"
                    }
                    (Some(410), "registration_request_expired") => {
                        clear_pending_registration(&mut cfg);
                        if cfg.client_id.is_empty() {
                            cfg.participation_state = RANKING_STATE_NOT_JOINED.to_string();
                        }
                        "expired"
                    }
                    (Some(403), "client_disabled") => {
                        clear_pending_registration(&mut cfg);
                        cfg.participation_state = RANKING_STATE_DISABLED.to_string();
                        cfg.reporting_enabled = false;
                        "disabled"
                    }
                    (Some(403), "client_withdrawn") => {
                        clear_pending_registration(&mut cfg);
                        cfg.participation_state = RANKING_STATE_WITHDRAWN.to_string();
                        cfg.reporting_enabled = false;
                        "withdrawn"
                    }
                    (Some(503), "registration_closed") => {
                        clear_pending_registration(&mut cfg);
                        if cfg.client_id.is_empty() {
                            cfg.participation_state = RANKING_STATE_NOT_JOINED.to_string();
                        }
                        "closed"
                    }
                    (Some(409), "github_account_seat_limit") => {
                        clear_pending_registration(&mut cfg);
                        if cfg.client_id.is_empty() {
                            cfg.participation_state = RANKING_STATE_NOT_JOINED.to_string();
                        }
                        "seat_limit"
                    }
                    (Some(401), "invalid_credential") => {
                        clear_pending_registration(&mut cfg);
                        cfg.participation_state = RANKING_STATE_AUTH_INVALID.to_string();
                        cfg.reporting_enabled = false;
                        "error"
                    }
                    _ => {
                        is_error_only = true;
                        retry_after_seconds = err.retry_after_seconds;
                        "error"
                    }
                };
                cfg.last_error_code = err.code.clone();
                cfg.last_error_message = err.message.clone();
                cfg.last_error_at_ms = Some(now_ms);
                cfg.updated_at_ms = now_ms;
                if is_error_only {
                    record_ranking_sync_outcome(&conn, &cfg, now_ms)
                        .map_err(|e| RankingError::new("ranking_internal_error", e))?;
                } else {
                    let new_rev = upsert_ranking_config(&conn, cfg.clone(), now_ms)
                        .map_err(|e| RankingError::new("ranking_internal_error", e))?;
                    cfg.config_revision = new_rev;
                }
                let status = self.build_status(&conn, ctx, &cfg, &cpa_server_id, checked)?;
                return Ok(RankingCompleteOutcomeDto {
                    outcome: outcome.to_string(),
                    created: false,
                    retry_after_seconds,
                    error_code: err.code,
                    error_message: err.message,
                    status,
                });
            }
            Err(err) => return Err(err),
        };

        if result.pending {
            let status = self.build_status(&conn, ctx, &cfg, &cpa_server_id, checked)?;
            return Ok(RankingCompleteOutcomeDto {
                outcome: "pending".to_string(),
                created: false,
                retry_after_seconds: result.retry_after_seconds,
                error_code: String::new(),
                error_message: String::new(),
                status,
            });
        }

        if !secret.is_empty()
            && (result.display_name.contains(&secret)
                || result.client_id.contains(&secret)
                || result.avatar_id.contains(&secret)
                || result
                    .avatar_url
                    .as_deref()
                    .is_some_and(|u| u.contains(&secret)))
        {
            return Err(RankingError::protocol(
                "registration profile contained sensitive credential material",
            ));
        }

        let now_ms = self.now().timestamp_millis();
        let keep_active = !cfg.client_id.is_empty()
            && cfg.participation_state == RANKING_STATE_ACTIVE
            && cfg.reporting_enabled
            && ctx.ingest_active;
        cfg.client_id = result.client_id;
        cfg.display_name = result.display_name;
        cfg.avatar_id = result.avatar_id;
        cfg.avatar_url = result.avatar_url.unwrap_or_default();
        clear_pending_registration(&mut cfg);
        if keep_active {
            cfg.participation_state = RANKING_STATE_ACTIVE.to_string();
            cfg.reporting_enabled = true;
        } else {
            cfg.participation_state = RANKING_STATE_PAUSED.to_string();
            cfg.reporting_enabled = false;
        }
        cfg.last_error_code.clear();
        cfg.last_error_message.clear();
        cfg.last_error_at_ms = None;
        cfg.updated_at_ms = now_ms;

        let new_rev = upsert_ranking_config(&conn, cfg.clone(), now_ms)
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        cfg.config_revision = new_rev;
        self.invalidate_leaderboard_cache();
        if cfg.reporting_enabled {
            self.wake.notify_one();
        }
        let status = self.build_status(&conn, ctx, &cfg, &cpa_server_id, checked)?;
        Ok(RankingCompleteOutcomeDto {
            outcome: "completed".to_string(),
            created: result.created,
            retry_after_seconds: 0,
            error_code: String::new(),
            error_message: String::new(),
            status,
        })
    }

    pub(crate) async fn cancel_pending_registration(
        &self,
        ctx: &RankingRuntimeContext,
    ) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let cfg = {
            let conn = self.open_db(&ctx.db_root)?;
            let mut cfg = self.read_writable_config(&conn, &ctx.service_url)?;
            clear_pending_registration(&mut cfg);
            if cfg.participation_state == RANKING_STATE_PENDING_OAUTH {
                cfg.participation_state = RANKING_STATE_NOT_JOINED.to_string();
            }
            let now_ms = self.now().timestamp_millis();
            cfg.updated_at_ms = now_ms;
            let new_rev = upsert_ranking_config(&conn, cfg.clone(), now_ms)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?;
            cfg.config_revision = new_rev;
            cfg
        };
        let (cpa_server_id, checked) = self.live_server_id(ctx, false).await;
        let conn = self.open_db(&ctx.db_root)?;
        self.build_status(&conn, ctx, &cfg, &cpa_server_id, checked)
    }

    pub(crate) async fn withdraw(
        &self,
        ctx: &RankingRuntimeContext,
    ) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let (mut cfg, secret) = {
            let conn = self.open_db(&ctx.db_root)?;
            let cfg = self.read_writable_config(&conn, &ctx.service_url)?;
            if !cfg.has_credential || cfg.client_id.is_empty() {
                return Err(RankingError::new(
                    "not_joined",
                    "ranking participation is not active",
                ));
            }
            let key = load_or_create_ranking_key(&ctx.key_path)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?;
            let secret =
                decrypt_ranking_secret(&key, &cfg.credential_ciphertext, &cfg.credential_nonce)
                    .map_err(|err| RankingError::new("ranking_internal_error", err))?;
            (cfg, secret)
        };

        if let Err(err) = self
            .client
            .withdraw(&cfg.service_url, &secret, ctx.proxy_url.as_deref())
            .await
        {
            if !(err.is_upstream && err.status_code == Some(403) && err.code == "client_withdrawn")
            {
                if err.is_upstream && err.status_code == Some(401) {
                    let now_ms = self.now().timestamp_millis();
                    cfg.participation_state = RANKING_STATE_AUTH_INVALID.to_string();
                    cfg.reporting_enabled = false;
                    cfg.last_error_code = err.code.clone();
                    cfg.last_error_message = err.message.clone();
                    cfg.last_error_at_ms = Some(now_ms);
                    cfg.updated_at_ms = now_ms;
                    if let Ok(conn) = self.open_db(&ctx.db_root) {
                        let _ = upsert_ranking_config(&conn, cfg.clone(), now_ms);
                    }
                }
                return Err(err);
            }
        }

        {
            let conn = self.open_db(&ctx.db_root)?;
            let now_ms = self.now().timestamp_millis();
            cfg.participation_state = RANKING_STATE_WITHDRAWN.to_string();
            cfg.reporting_enabled = false;
            clear_pending_registration(&mut cfg);
            cfg.last_error_code.clear();
            cfg.last_error_message.clear();
            cfg.last_error_at_ms = None;
            cfg.updated_at_ms = now_ms;
            let new_rev = upsert_ranking_config(&conn, cfg.clone(), now_ms)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?;
            cfg.config_revision = new_rev;
        }
        self.clear_retry_after(&ctx.db_root);
        self.invalidate_leaderboard_cache();
        let (cpa_server_id, checked) = self.live_server_id(ctx, false).await;
        let conn = self.open_db(&ctx.db_root)?;
        self.build_status(&conn, ctx, &cfg, &cpa_server_id, checked)
    }

    pub(crate) async fn reset_local(
        &self,
        ctx: &RankingRuntimeContext,
    ) -> Result<RankingStatusDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let reset_cfg = {
            let mut conn = self.open_db(&ctx.db_root)?;
            let cfg = get_ranking_config(&conn)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?;
            if cfg.reporting_enabled
                && cfg.participation_state == RANKING_STATE_ACTIVE
                && !Self::has_different_binding(&cfg, &ctx.service_url)
            {
                return Err(RankingError::new(
                    "ranking_reset_while_active",
                    "pause or withdraw from ranking before resetting local binding",
                ));
            }
            let now_ms = self.now().timestamp_millis();
            reset_ranking_state(&mut conn, &ctx.service_url, now_ms)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?
        };
        self.unsaved_conflict_holds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.clear_retry_after(&ctx.db_root);
        self.invalidate_all_caches();
        let (cpa_server_id, checked) = self.live_server_id(ctx, false).await;
        let conn = self.open_db(&ctx.db_root)?;
        self.build_status(&conn, ctx, &reset_cfg, &cpa_server_id, checked)
    }

    pub(crate) async fn sync_now(
        &self,
        ctx: &RankingRuntimeContext,
        opts: SyncOptions,
    ) -> Result<RankingSyncResultDto, RankingError> {
        let _guard = self.op_mu.lock().await;
        let mut cfg = {
            let conn = self.open_db(&ctx.db_root)?;
            let cfg = match self.read_writable_config(&conn, &ctx.service_url) {
                Ok(cfg) => cfg,
                Err(err) if err.code == "service_url_mismatch" && !opts.manual => {
                    let raw_cfg = self.read_config(&conn, &ctx.service_url)?;
                    let status = self.build_status(&conn, ctx, &raw_cfg, "", false)?;
                    return Ok(RankingSyncResultDto {
                        synced_days: Vec::new(),
                        skipped_days: Vec::new(),
                        failed_days: Vec::new(),
                        status,
                    });
                }
                Err(err) => return Err(err),
            };

            if !cfg.has_credential || cfg.client_id.is_empty() || cfg.bound_server_id.is_empty() {
                if opts.manual {
                    return Err(RankingError::new(
                        "not_joined",
                        "ranking participation is not active",
                    ));
                }
                let status = self.build_status(&conn, ctx, &cfg, "", false)?;
                return Ok(RankingSyncResultDto {
                    synced_days: Vec::new(),
                    skipped_days: Vec::new(),
                    failed_days: Vec::new(),
                    status,
                });
            }
            if opts.manual {
                if !matches!(
                    cfg.participation_state.as_str(),
                    RANKING_STATE_ACTIVE | RANKING_STATE_PAUSED | RANKING_STATE_DISABLED
                ) {
                    return Err(RankingError::new(
                        "not_joined",
                        "ranking participation is not active",
                    ));
                }
            } else if !cfg.reporting_enabled || cfg.participation_state != RANKING_STATE_ACTIVE {
                let status = self.build_status(&conn, ctx, &cfg, "", false)?;
                return Ok(RankingSyncResultDto {
                    synced_days: Vec::new(),
                    skipped_days: Vec::new(),
                    failed_days: Vec::new(),
                    status,
                });
            }
            if !ctx.ingest_active {
                if opts.manual {
                    return Err(RankingError::new(
                        "usage_ingest_disabled",
                        "usage ingestion is disabled; enable usage collection before reporting to ranking",
                    ));
                }
                let status = self.build_status(&conn, ctx, &cfg, "", false)?;
                return Ok(RankingSyncResultDto {
                    synced_days: Vec::new(),
                    skipped_days: Vec::new(),
                    failed_days: Vec::new(),
                    status,
                });
            }
            if !opts.manual && self.remaining_retry_after(&ctx.db_root).is_some() {
                let status = self.build_status(&conn, ctx, &cfg, "", false)?;
                return Ok(RankingSyncResultDto {
                    synced_days: Vec::new(),
                    skipped_days: Vec::new(),
                    failed_days: Vec::new(),
                    status,
                });
            }
            cfg
        };

        // Always verify live CPA server_id before every upload pass.
        let (live_id, checked) = self.live_server_id(ctx, true).await;
        if checked && !live_id.is_empty() && !live_id.eq_ignore_ascii_case(&cfg.bound_server_id) {
            let now_ms = self.now().timestamp_millis();
            cfg.participation_state = RANKING_STATE_SERVER_ID_MISMATCH.to_string();
            cfg.reporting_enabled = false;
            cfg.last_error_code = "server_id_mismatch".to_string();
            cfg.last_error_message =
                "CPA server_id changed since registration; reporting paused to protect seat integrity"
                    .to_string();
            cfg.last_error_at_ms = Some(now_ms);
            cfg.updated_at_ms = now_ms;
            if let Ok(conn) = self.open_db(&ctx.db_root) {
                if let Ok(new_rev) = upsert_ranking_config(&conn, cfg.clone(), now_ms) {
                    cfg.config_revision = new_rev;
                }
            }
            return Err(RankingError::new(
                "server_id_mismatch",
                "CPA server_id changed since registration",
            ));
        }
        if !checked || live_id.is_empty() {
            if opts.manual {
                return Err(RankingError::new(
                    "cpa_server_id_unavailable",
                    "CPA server_id is unavailable; CPA v8.1.0+ with a valid server.server-id is required",
                ));
            }
            let conn = self.open_db(&ctx.db_root)?;
            let status = self.build_status(&conn, ctx, &cfg, &live_id, checked)?;
            return Ok(RankingSyncResultDto {
                synced_days: Vec::new(),
                skipped_days: Vec::new(),
                failed_days: Vec::new(),
                status,
            });
        }

        if opts.force_conflict_override
            && opts
                .target_day
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(RankingError::invalid_parameter(
                "force_conflict_override requires an explicit target_day",
            ));
        }

        let key = load_or_create_ranking_key(&ctx.key_path)
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        let secret =
            decrypt_ranking_secret(&key, &cfg.credential_ciphertext, &cfg.credential_nonce)
                .map_err(|err| RankingError::new("ranking_internal_error", err))?;

        let days = self.target_sync_days(opts.target_day.as_deref())?;
        let mut synced_days = Vec::new();
        let mut skipped_days = Vec::new();
        let mut failed_days = Vec::new();
        let mut seat_halted = false;
        let mut manual_err: Option<RankingError> = None;

        for utc_day in &days {
            let (outcome, control, sync_err) = self
                .sync_one_day_locked(ctx, &mut cfg, &secret, utc_day, &opts)
                .await;
            match outcome {
                "synced" => synced_days.push(utc_day.clone()),
                "skipped" => skipped_days.push(utc_day.clone()),
                _ => failed_days.push(utc_day.clone()),
            }
            if sync_err.is_some() && opts.manual && days.len() == 1 {
                manual_err = sync_err;
            }
            match control {
                DaySyncControl::Continue => {}
                DaySyncControl::HaltRound => break,
                DaySyncControl::HaltSeat => {
                    seat_halted = true;
                    break;
                }
            }
        }

        if seat_halted || !synced_days.is_empty() {
            self.invalidate_leaderboard_cache();
        } else {
            self.invalidate_day_summary_cache();
        }

        if let Some(err) = manual_err {
            return Err(err);
        }
        let conn = self.open_db(&ctx.db_root)?;
        let status = self.build_status(&conn, ctx, &cfg, &live_id, checked)?;
        Ok(RankingSyncResultDto {
            synced_days,
            skipped_days,
            failed_days,
            status,
        })
    }

    async fn sync_one_day_locked(
        &self,
        ctx: &RankingRuntimeContext,
        cfg: &mut RankingConfig,
        secret: &str,
        utc_day: &str,
        opts: &SyncOptions,
    ) -> (&'static str, DaySyncControl, Option<RankingError>) {
        let now = self.now();
        let now_ms = now.timestamp_millis();
        let hold_key = format!(
            "{}|{}|{}|{}",
            ctx.db_root.display(),
            cfg.service_url,
            cfg.bound_server_id,
            utc_day
        );

        enum DayPrep {
            Send(RankingDayState),
            Skip,
            Fail(RankingError),
        }

        let prep = (|| -> DayPrep {
            let conn = match self.open_db(&ctx.db_root) {
                Ok(c) => c,
                Err(err) => return DayPrep::Fail(err),
            };

            let unsaved = self
                .unsaved_conflict_holds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&hold_key)
                .cloned();
            if let Some(hold) = unsaved {
                if let Err(err) = upsert_ranking_day_state(&conn, &hold, now) {
                    return DayPrep::Fail(RankingError::new("ranking_internal_error", err));
                }
                self.unsaved_conflict_holds
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&hold_key);
            }

            let mut day_state = match get_ranking_day_state(&conn, utc_day) {
                Ok(Some(state))
                    if state.service_url == cfg.service_url
                        && state.server_id == cfg.bound_server_id =>
                {
                    state
                }
                Ok(_) => RankingDayState::idle(utc_day, &cfg.service_url, &cfg.bound_server_id),
                Err(err) => return DayPrep::Fail(RankingError::new("ranking_internal_error", err)),
            };

            if day_state.last_status == RANKING_DAY_EXPIRED && !opts.force_conflict_override {
                return DayPrep::Skip;
            }
            if !opts.manual {
                if let Some(retry_at) = day_state.next_retry_at_ms {
                    if now_ms < retry_at {
                        return DayPrep::Skip;
                    }
                }
                if let Some(last_attempt) = day_state.last_attempt_at_ms {
                    if now_ms - last_attempt < MANUAL_SYNC_MIN_COOLDOWN_MS {
                        return DayPrep::Skip;
                    }
                }
            }

            // Step 1: Resend any persisted unconfirmed payload with its exact stored revision.
            if day_state.pending_revision.is_some() && !day_state.pending_payload_json.is_empty() {
                return DayPrep::Send(day_state);
            }

            // Step 2: Protected hold states require explicit operator override.
            if (day_state.last_status == RANKING_DAY_CONFLICT
                || day_state.last_status == RANKING_DAY_REGRESSION_HOLD)
                && !opts.force_conflict_override
            {
                return DayPrep::Skip;
            }

            let snap = match read_ranking_daily_snapshot(&conn, utc_day) {
                Ok(s) => s,
                Err(err) => return DayPrep::Fail(RankingError::new("ranking_internal_error", err)),
            };
            if !opts.manual && snap.pending_inbox_count > 0 {
                return DayPrep::Skip;
            }
            if !snap.is_detail_retained {
                return DayPrep::Skip;
            }

            let mut next_rev = day_state.committed_revision + 1;
            if opts.force_conflict_override {
                if let Some(remote_rev) = day_state.remote_conflict_revision {
                    if remote_rev >= next_rev {
                        next_rev = remote_rev + 1;
                    }
                }
            }

            let built = match build_daily_report(&snap.models, next_rev) {
                Ok(b) => b,
                Err(err) => return DayPrep::Fail(RankingError::new("ranking_internal_error", err)),
            };

            if day_state.committed_revision == 0
                && built.total_requests == 0
                && !opts.force_conflict_override
            {
                return DayPrep::Skip;
            }
            if day_state.committed_revision > 0
                && built.content_digest == day_state.committed_digest
                && day_state.last_status == RANKING_DAY_SYNCED
                && cfg.participation_state != RANKING_STATE_DISABLED
                && !opts.force_conflict_override
            {
                return DayPrep::Skip;
            }

            if !opts.force_conflict_override
                && day_state.committed_revision > 0
                && (built.source_total_requests < day_state.committed_requests
                    || built.source_total_tokens < day_state.committed_tokens
                    || (built.source_total_requests == 0 && day_state.committed_requests > 0))
            {
                day_state.last_status = RANKING_DAY_REGRESSION_HOLD.to_string();
                day_state.last_error_code = "local_regression_detected".to_string();
                day_state.last_error_message =
                    "Local daily totals are lower than the last acknowledged snapshot; automatic upload paused"
                        .to_string();
                day_state.last_attempt_at_ms = Some(now_ms);
                day_state.next_retry_at_ms = None;
                day_state.updated_at_ms = now_ms;
                let _ = upsert_ranking_day_state(&conn, &day_state, now);
                return DayPrep::Skip;
            }

            // Persist {pending_revision, pending_digest, pending_payload_json} BEFORE sending.
            day_state.pending_revision = Some(next_rev);
            day_state.pending_digest = built.content_digest;
            day_state.pending_payload_json = built.payload_json;
            day_state.pending_requests = built.source_total_requests;
            day_state.pending_tokens = built.source_total_tokens;
            day_state.pending_models = built.model_count;
            day_state.remote_conflict_revision = None;
            day_state.last_status = RANKING_DAY_PENDING.to_string();
            day_state.last_attempt_at_ms = Some(now_ms);
            day_state.next_retry_at_ms = None;
            day_state.updated_at_ms = now_ms;
            if let Err(err) = upsert_ranking_day_state(&conn, &day_state, now) {
                return DayPrep::Fail(RankingError::new("ranking_internal_error", err));
            }
            DayPrep::Send(day_state)
        })();

        match prep {
            DayPrep::Skip => ("skipped", DaySyncControl::Continue, None),
            DayPrep::Fail(err) => ("failed", DaySyncControl::Continue, Some(err)),
            DayPrep::Send(mut day_state) => {
                self.send_persisted_day_locked(ctx, cfg, secret, &mut day_state, now, &hold_key)
                    .await
            }
        }
    }

    async fn send_persisted_day_locked(
        &self,
        ctx: &RankingRuntimeContext,
        cfg: &mut RankingConfig,
        secret: &str,
        day_state: &mut RankingDayState,
        now: DateTime<Utc>,
        hold_key: &str,
    ) -> (&'static str, DaySyncControl, Option<RankingError>) {
        let now_ms = now.timestamp_millis();
        let expected_rev = day_state.pending_revision.unwrap_or(1);

        let put_result = self
            .client
            .put_daily_report(
                &cfg.service_url,
                secret,
                &day_state.utc_day,
                expected_rev,
                day_state.pending_payload_json.as_bytes(),
                ctx.proxy_url.as_deref(),
            )
            .await;

        let conn = match self.open_db(&ctx.db_root) {
            Ok(c) => c,
            Err(err) => return ("failed", DaySyncControl::Continue, Some(err)),
        };

        match put_result {
            Ok(acked_rev) => {
                day_state.committed_revision = acked_rev;
                day_state.committed_digest = std::mem::take(&mut day_state.pending_digest);
                day_state.committed_requests = day_state.pending_requests;
                day_state.committed_tokens = day_state.pending_tokens;
                day_state.committed_models = day_state.pending_models;
                day_state.committed_at_ms = Some(now_ms);
                day_state.pending_revision = None;
                day_state.pending_payload_json.clear();
                day_state.pending_requests = 0;
                day_state.pending_tokens = 0;
                day_state.pending_models = 0;
                day_state.remote_conflict_revision = None;
                day_state.last_status = RANKING_DAY_SYNCED.to_string();
                day_state.last_error_code.clear();
                day_state.last_error_message.clear();
                day_state.last_attempt_at_ms = Some(now_ms);
                day_state.next_retry_at_ms = None;
                day_state.consecutive_failures = 0;
                day_state.updated_at_ms = now_ms;
                if let Err(err) = upsert_ranking_day_state(&conn, day_state, now) {
                    return (
                        "failed",
                        DaySyncControl::Continue,
                        Some(RankingError::new("ranking_internal_error", err)),
                    );
                }
                self.clear_retry_after(&ctx.db_root);
                cfg.last_sync_at_ms = Some(now_ms);
                cfg.last_error_code.clear();
                cfg.last_error_message.clear();
                cfg.last_error_at_ms = None;
                cfg.updated_at_ms = now_ms;
                if cfg.participation_state == RANKING_STATE_DISABLED {
                    cfg.participation_state = if cfg.reporting_enabled {
                        RANKING_STATE_ACTIVE.to_string()
                    } else {
                        RANKING_STATE_PAUSED.to_string()
                    };
                    if let Ok(new_rev) = upsert_ranking_config(&conn, cfg.clone(), now_ms) {
                        cfg.config_revision = new_rev;
                    }
                } else {
                    let _ = record_ranking_sync_outcome(&conn, cfg, now_ms);
                }
                ("synced", DaySyncControl::Continue, None)
            }
            Err(err) if err.is_upstream => match (err.status_code, err.code.as_str()) {
                (Some(409), "revision_conflict") => {
                    day_state.pending_revision = None;
                    day_state.pending_digest.clear();
                    day_state.pending_payload_json.clear();
                    day_state.remote_conflict_revision = err.conflict_revision;
                    day_state.last_status = RANKING_DAY_CONFLICT.to_string();
                    day_state.last_error_code = err.code.clone();
                    day_state.last_error_message = err.message.clone();
                    day_state.last_attempt_at_ms = Some(now_ms);
                    day_state.next_retry_at_ms = None;
                    day_state.consecutive_failures += 1;
                    day_state.updated_at_ms = now_ms;
                    if let Err(save_err) = upsert_ranking_day_state(&conn, day_state, now) {
                        self.unsaved_conflict_holds
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(hold_key.to_string(), day_state.clone());
                        self.record_config_error_locked(&conn, cfg, &err);
                        return (
                            "failed",
                            DaySyncControl::Continue,
                            Some(RankingError::new("ranking_internal_error", save_err)),
                        );
                    }
                    self.record_config_error_locked(&conn, cfg, &err);
                    ("failed", DaySyncControl::Continue, Some(err))
                }
                (Some(410), "expired_day") => {
                    day_state.pending_revision = None;
                    day_state.pending_digest.clear();
                    day_state.pending_payload_json.clear();
                    day_state.last_status = RANKING_DAY_EXPIRED.to_string();
                    day_state.last_error_code = err.code.clone();
                    day_state.last_error_message = err.message.clone();
                    day_state.last_attempt_at_ms = Some(now_ms);
                    day_state.next_retry_at_ms = None;
                    day_state.consecutive_failures = 0;
                    day_state.updated_at_ms = now_ms;
                    let _ = upsert_ranking_day_state(&conn, day_state, now);
                    ("skipped", DaySyncControl::Continue, None)
                }
                (Some(422), "future_day") => {
                    let retry_at = (now + Duration::seconds(FUTURE_DAY_RETRY_DELAY_SECS))
                        .timestamp_millis();
                    day_state.last_status = RANKING_DAY_RETRYING.to_string();
                    day_state.last_error_code = err.code.clone();
                    day_state.last_error_message = err.message.clone();
                    day_state.last_attempt_at_ms = Some(now_ms);
                    day_state.next_retry_at_ms = Some(retry_at);
                    day_state.consecutive_failures += 1;
                    day_state.updated_at_ms = now_ms;
                    let _ = upsert_ranking_day_state(&conn, day_state, now);
                    ("failed", DaySyncControl::Continue, Some(err))
                }
                (Some(403), "client_withdrawn") => {
                    cfg.participation_state = RANKING_STATE_WITHDRAWN.to_string();
                    cfg.reporting_enabled = false;
                    self.clear_retry_after(&ctx.db_root);
                    self.halt_seat_on_error_locked(&conn, cfg, day_state, &err, now);
                    ("failed", DaySyncControl::HaltSeat, Some(err))
                }
                (Some(403), "client_disabled") => {
                    cfg.participation_state = RANKING_STATE_DISABLED.to_string();
                    cfg.reporting_enabled = false;
                    self.clear_retry_after(&ctx.db_root);
                    self.halt_seat_on_error_locked(&conn, cfg, day_state, &err, now);
                    ("failed", DaySyncControl::HaltSeat, Some(err))
                }
                (Some(401), _) => {
                    cfg.participation_state = RANKING_STATE_AUTH_INVALID.to_string();
                    cfg.reporting_enabled = false;
                    self.clear_retry_after(&ctx.db_root);
                    self.halt_seat_on_error_locked(&conn, cfg, day_state, &err, now);
                    ("failed", DaySyncControl::HaltSeat, Some(err))
                }
                (Some(400 | 413 | 415 | 422), _) => {
                    day_state.pending_revision = None;
                    day_state.pending_digest.clear();
                    day_state.pending_payload_json.clear();
                    day_state.consecutive_failures += 1;
                    let backoff =
                        compute_backoff_secs(day_state.consecutive_failures, err.retry_after_seconds);
                    day_state.last_status = RANKING_DAY_ERROR.to_string();
                    day_state.last_error_code = err.code.clone();
                    day_state.last_error_message = err.message.clone();
                    day_state.last_attempt_at_ms = Some(now_ms);
                    day_state.next_retry_at_ms =
                        Some((now + Duration::seconds(backoff)).timestamp_millis());
                    day_state.updated_at_ms = now_ms;
                    let _ = upsert_ranking_day_state(&conn, day_state, now);
                    self.record_config_error_locked(&conn, cfg, &err);
                    ("failed", DaySyncControl::Continue, Some(err))
                }
                _ => {
                    day_state.consecutive_failures += 1;
                    let backoff =
                        compute_backoff_secs(day_state.consecutive_failures, err.retry_after_seconds);
                    day_state.last_status = RANKING_DAY_RETRYING.to_string();
                    day_state.last_error_code = err.code.clone();
                    day_state.last_error_message = err.message.clone();
                    day_state.last_attempt_at_ms = Some(now_ms);
                    day_state.next_retry_at_ms =
                        Some((now + Duration::seconds(backoff)).timestamp_millis());
                    day_state.updated_at_ms = now_ms;
                    let _ = upsert_ranking_day_state(&conn, day_state, now);
                    self.record_config_error_locked(&conn, cfg, &err);
                    let control =
                        if matches!(err.status_code, Some(429 | 503)) && err.retry_after_seconds > 0
                        {
                            self.record_retry_after(&ctx.db_root, err.retry_after_seconds);
                            DaySyncControl::HaltRound
                        } else {
                            DaySyncControl::Continue
                        };
                    ("failed", control, Some(err))
                }
            },
            Err(err) => {
                day_state.consecutive_failures += 1;
                let backoff = compute_backoff_secs(day_state.consecutive_failures, 0);
                day_state.last_status = RANKING_DAY_RETRYING.to_string();
                day_state.last_error_code = "network_error".to_string();
                day_state.last_error_message = redact_text(&err.message, &[secret]);
                day_state.last_attempt_at_ms = Some(now_ms);
                day_state.next_retry_at_ms =
                    Some((now + Duration::seconds(backoff)).timestamp_millis());
                day_state.updated_at_ms = now_ms;
                let _ = upsert_ranking_day_state(&conn, day_state, now);
                self.record_config_error_locked(&conn, cfg, &err);
                ("failed", DaySyncControl::Continue, Some(err))
            }
        }
    }

    fn halt_seat_on_error_locked(
        &self,
        conn: &rusqlite::Connection,
        cfg: &mut RankingConfig,
        day_state: &mut RankingDayState,
        err: &RankingError,
        now: DateTime<Utc>,
    ) {
        let now_ms = now.timestamp_millis();
        day_state.pending_revision = None;
        day_state.pending_digest.clear();
        day_state.pending_payload_json.clear();
        day_state.last_status = RANKING_DAY_ERROR.to_string();
        day_state.last_error_code = err.code.clone();
        day_state.last_error_message = err.message.clone();
        day_state.last_attempt_at_ms = Some(now_ms);
        day_state.next_retry_at_ms = None;
        day_state.updated_at_ms = now_ms;
        let _ = upsert_ranking_day_state(conn, day_state, now);

        cfg.last_error_code = err.code.clone();
        cfg.last_error_message = err.message.clone();
        cfg.last_error_at_ms = Some(now_ms);
        cfg.updated_at_ms = now_ms;
        if let Ok(new_rev) = upsert_ranking_config(conn, cfg.clone(), now_ms) {
            cfg.config_revision = new_rev;
        }
    }

    fn record_config_error_locked(
        &self,
        conn: &rusqlite::Connection,
        cfg: &mut RankingConfig,
        err: &RankingError,
    ) {
        let now_ms = self.now().timestamp_millis();
        cfg.last_error_code = if err.code.is_empty() {
            "ranking_error".to_string()
        } else {
            err.code.clone()
        };
        cfg.last_error_message = redact_text(&err.message, &[]);
        cfg.last_error_at_ms = Some(now_ms);
        cfg.updated_at_ms = now_ms;
        let _ = record_ranking_sync_outcome(conn, cfg, now_ms);
    }

    fn build_status(
        &self,
        conn: &rusqlite::Connection,
        ctx: &RankingRuntimeContext,
        cfg: &RankingConfig,
        cpa_server_id: &str,
        checked: bool,
    ) -> Result<RankingStatusDto, RankingError> {
        self.build_status_with_options(conn, ctx, cfg, cpa_server_id, checked, false)
    }

    fn build_status_with_options(
        &self,
        conn: &rusqlite::Connection,
        ctx: &RankingRuntimeContext,
        cfg: &RankingConfig,
        cpa_server_id: &str,
        checked: bool,
        bypass_summary_cache: bool,
    ) -> Result<RankingStatusDto, RankingError> {
        let now = self.now();
        let today_str = now.format("%Y-%m-%d").to_string();
        let yesterday_str = (now - Duration::days(1)).format("%Y-%m-%d").to_string();

        let day_states = list_ranking_day_states(conn, &[&yesterday_str, &today_str])
            .map_err(|err| RankingError::new("ranking_internal_error", err))?;
        let today = self.build_day_status(
            conn,
            ctx,
            cfg,
            &today_str,
            day_states.get(&today_str),
            bypass_summary_cache,
        );
        let yesterday = self.build_day_status(
            conn,
            ctx,
            cfg,
            &yesterday_str,
            day_states.get(&yesterday_str),
            bypass_summary_cache,
        );

        let pending_oauth = if !cfg.pending_request_id.trim().is_empty()
            && !cfg.pending_authorize_url.trim().is_empty()
        {
            let is_expired = cfg
                .pending_expires_at_ms
                .is_some_and(|exp| now.timestamp_millis() >= exp);
            Some(PendingOAuthStatusDto {
                authorize_url: cfg.pending_authorize_url.clone(),
                started_at_ms: cfg.pending_started_at_ms,
                expires_at_ms: cfg.pending_expires_at_ms,
                is_expired,
            })
        } else {
            None
        };

        let server_id_matched = if !cfg.bound_server_id.is_empty() && !cpa_server_id.is_empty() {
            cfg.bound_server_id.eq_ignore_ascii_case(cpa_server_id)
        } else {
            cfg.bound_server_id.is_empty() && !cpa_server_id.is_empty()
        };

        Ok(RankingStatusDto {
            service_url: cfg.service_url.clone(),
            is_default_service: cfg
                .service_url
                .eq_ignore_ascii_case(DEFAULT_RANKING_SERVICE_URL),
            participation_state: cfg.participation_state.clone(),
            reporting_enabled: cfg.reporting_enabled,
            has_credential: cfg.has_credential,
            client_id: cfg.client_id.clone(),
            display_name: cfg.display_name.clone(),
            avatar_id: cfg.avatar_id.clone(),
            avatar_url: cfg.avatar_url.clone(),
            bound_server_id: cfg.bound_server_id.clone(),
            cpa_server_id: cpa_server_id.to_string(),
            cpa_server_id_checked: checked,
            server_id_matched,
            usage_ingest_active: ctx.ingest_active,
            pending_oauth,
            last_sync_at_ms: cfg.last_sync_at_ms,
            last_error_code: cfg.last_error_code.clone(),
            last_error_message: cfg.last_error_message.clone(),
            last_error_at_ms: cfg.last_error_at_ms,
            today,
            yesterday,
            sync_interval_seconds: normalize_sync_interval_secs(cfg.sync_interval_seconds),
            config_revision: cfg.config_revision,
        })
    }

    fn build_day_status(
        &self,
        conn: &rusqlite::Connection,
        ctx: &RankingRuntimeContext,
        cfg: &RankingConfig,
        utc_day: &str,
        persisted: Option<&RankingDayState>,
        bypass_summary_cache: bool,
    ) -> DaySyncStatusDto {
        let mut out = DaySyncStatusDto {
            utc_day: utc_day.to_string(),
            status: RANKING_DAY_IDLE.to_string(),
            committed_revision: 0,
            committed_requests: 0,
            committed_tokens: 0,
            committed_models: 0,
            committed_at_ms: None,
            has_pending: false,
            pending_revision: None,
            remote_conflict_revision: None,
            local_requests: 0,
            local_tokens: 0,
            local_models: 0,
            local_source: String::new(),
            pending_inbox_count: 0,
            has_ingest_gap: false,
            last_attempt_at_ms: None,
            next_retry_at_ms: None,
            consecutive_failures: 0,
            last_error_code: String::new(),
            last_error_message: String::new(),
        };

        if let Some(p) = persisted {
            if p.utc_day == utc_day
                && p.service_url == cfg.service_url
                && p.server_id == cfg.bound_server_id
            {
                out.status = p.last_status.clone();
                out.committed_revision = p.committed_revision;
                out.committed_requests = p.committed_requests;
                out.committed_tokens = p.committed_tokens;
                out.committed_models = p.committed_models;
                out.committed_at_ms = p.committed_at_ms;
                out.has_pending = p.pending_revision.is_some() && !p.pending_payload_json.is_empty();
                out.pending_revision = p.pending_revision;
                out.remote_conflict_revision = p.remote_conflict_revision;
                out.last_attempt_at_ms = p.last_attempt_at_ms;
                out.next_retry_at_ms = p.next_retry_at_ms;
                out.consecutive_failures = p.consecutive_failures;
                out.last_error_code = p.last_error_code.clone();
                out.last_error_message = p.last_error_message.clone();
            }
        }

        if cfg.participation_state == RANKING_STATE_NOT_JOINED
            || cfg.participation_state == RANKING_STATE_SERVICE_URL_MISMATCH
        {
            return out;
        }

        let now = self.now();
        let summary_key = format!("{}|{}", ctx.db_root.display(), utc_day);
        if !bypass_summary_cache {
            let guard = self.cache.read().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.day_summaries.get(&summary_key) {
                if (now - cached.fetched_at).num_milliseconds() < DEFAULT_DAY_SUMMARY_TTL_MS {
                    out.local_source = cached.source.clone();
                    out.pending_inbox_count = cached.pending_inbox_count;
                    out.has_ingest_gap = cached.has_ingest_gap;
                    out.local_requests = cached.requests;
                    out.local_tokens = cached.tokens;
                    out.local_models = cached.models;
                    return out;
                }
            }
        }

        if let Ok(snap) = read_ranking_daily_snapshot(conn, utc_day) {
            let (requests, tokens, models) = summarize_ranking_models(&snap.models);
            out.local_source = snap.source.clone();
            out.pending_inbox_count = snap.pending_inbox_count;
            out.has_ingest_gap = snap.has_ingest_gap;
            out.local_requests = requests;
            out.local_tokens = tokens;
            out.local_models = models;
            let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
            guard.day_summaries.insert(
                summary_key,
                CachedDaySummary {
                    source: snap.source,
                    pending_inbox_count: snap.pending_inbox_count,
                    has_ingest_gap: snap.has_ingest_gap,
                    requests,
                    tokens,
                    models,
                    fetched_at: now,
                },
            );
        }
        out
    }

    fn resolve_utc_day_selector(&self, selector: &str) -> Result<String, RankingError> {
        let now = self.now();
        let today = now.format("%Y-%m-%d").to_string();
        let yesterday = (now - Duration::days(1)).format("%Y-%m-%d").to_string();
        let trimmed = selector.trim().to_ascii_lowercase();
        match trimmed.as_str() {
            "" | "today" => Ok(today),
            "yesterday" => Ok(yesterday),
            other => {
                parse_ranking_utc_day(other)
                    .map_err(|_| RankingError::invalid_parameter("invalid UTC day selector"))?;
                if other != today && other != yesterday {
                    return Err(RankingError::invalid_parameter(
                        "only UTC today or yesterday is allowed",
                    ));
                }
                Ok(other.to_string())
            }
        }
    }

    fn target_sync_days(&self, target: Option<&str>) -> Result<Vec<String>, RankingError> {
        if let Some(raw) = target.map(str::trim).filter(|s| !s.is_empty()) {
            let day = self.resolve_utc_day_selector(raw)?;
            return Ok(vec![day]);
        }
        let now = self.now();
        Ok(vec![
            (now - Duration::days(1)).format("%Y-%m-%d").to_string(),
            now.format("%Y-%m-%d").to_string(),
        ])
    }

    pub(crate) fn sync_interval_for(&self, ctx: &RankingRuntimeContext) -> StdDuration {
        let Ok(conn) = self.open_db(&ctx.db_root) else {
            return DEFAULT_SYNC_INTERVAL;
        };
        let Ok(cfg) = self.read_config(&conn, &ctx.service_url) else {
            return DEFAULT_SYNC_INTERVAL;
        };
        StdDuration::from_secs(normalize_sync_interval_secs(cfg.sync_interval_seconds) as u64)
    }

    fn invalidate_day_summary_cache(&self) {
        let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
        guard.day_summaries.clear();
    }

    fn invalidate_leaderboard_cache(&self) {
        let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
        guard.leaderboards.clear();
        guard.leaderboard_floor = self.leaderboard_seq.load(Ordering::Acquire);
        guard.day_summaries.clear();
    }

    fn invalidate_all_caches(&self) {
        let mut guard = self.cache.write().unwrap_or_else(|e| e.into_inner());
        guard.leaderboards.clear();
        guard.leaderboard_floor = self.leaderboard_seq.load(Ordering::Acquire);
        guard.catalogs.clear();
        guard.avatar_images.clear();
        guard.day_summaries.clear();
    }
}

fn project_entry(entry: &LeaderboardEntry) -> RankingLeaderboardEntryDto {
    RankingLeaderboardEntryDto {
        rank: entry.rank,
        client_id: entry.client_id.clone(),
        display_name: entry.display_name.clone(),
        avatar_id: entry.avatar_id.clone(),
        avatar_url: entry.avatar_url.clone(),
        reporting_clients: entry.reporting_clients.clone(),
        metric: entry.metric.clone(),
        details: entry.details.clone(),
    }
}

fn project_leaderboard_dto(
    lb: &LeaderboardResponse,
    my_client_id: &str,
) -> RankingLeaderboardResponseDto {
    let mut my_entry = None;
    let mut entries = Vec::with_capacity(lb.entries.len());
    for entry in &lb.entries {
        let dto = project_entry(entry);
        if my_entry.is_none() && !my_client_id.is_empty() && entry.client_id == my_client_id {
            my_entry = Some(dto.clone());
        }
        entries.push(dto);
    }
    let total_entries = entries.len();
    RankingLeaderboardResponseDto {
        board: lb.board.clone(),
        period: lb.period.clone(),
        start: lb.start.clone(),
        end: lb.end.clone(),
        generated_at: lb.generated_at.clone(),
        my_client_id: my_client_id.to_string(),
        my_entry,
        entries,
        total_entries,
    }
}

fn clear_pending_registration(cfg: &mut RankingConfig) {
    cfg.pending_request_id.clear();
    cfg.pending_authorize_url.clear();
    cfg.pending_started_at_ms = None;
    cfg.pending_expires_at_ms = None;
}

fn utc_day_start(dt: DateTime<Utc>) -> DateTime<Utc> {
    let naive = dt.date_naive().and_hms_opt(0, 0, 0).unwrap();
    Utc.from_utc_datetime(&naive)
}

fn compute_backoff_secs(failures: i64, retry_after_seconds: i64) -> i64 {
    let shift = (failures.max(1) - 1).min(6) as u32;
    let mut delay = (BASE_SYNC_BACKOFF_SECS << shift).min(MAX_SYNC_BACKOFF_SECS);
    if retry_after_seconds > delay {
        delay = retry_after_seconds.min(MAX_SYNC_BACKOFF_SECS);
    }
    let mut byte = [0u8; 1];
    let _ = crate::crypto::fill_random_bytes(&mut byte);
    let jitter_window = (delay / 7).max(0);
    if jitter_window > 0 {
        delay += (i64::from(byte[0]) % jitter_window).max(0);
    }
    delay
}

fn compute_sync_loop_jitter(base: StdDuration) -> StdDuration {
    let max_jitter = (base.as_secs() / 10).min(MAX_SYNC_LOOP_JITTER_SECS);
    if max_jitter == 0 {
        return StdDuration::ZERO;
    }
    let mut byte = [0u8; 1];
    let _ = crate::crypto::fill_random_bytes(&mut byte);
    StdDuration::from_secs(u64::from(byte[0]) % (max_jitter + 1))
}

/// Starts the independent background UTC daily reporting loop for the active CPA instance.
pub fn start_ranking_sync(app: ecpa_core::runtime::AppHandle) {
    let Some(state) = app.try_state::<RankingState>() else {
        return;
    };
    let token = CancellationToken::new();
    {
        let mut slot = state.shutdown.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(prev) = slot.replace(token.clone()) {
            prev.cancel();
        }
    }
    let engine = Arc::clone(&state.engine);
    let wake = Arc::clone(&engine.wake);

    ecpa_core::runtime::async_runtime::spawn(async move {
        tokio::select! {
            _ = token.cancelled() => return,
            _ = wake.notified() => {}
            _ = tokio::time::sleep(DEFAULT_STARTUP_SYNC_DELAY) => {}
        }

        loop {
            if token.is_cancelled() {
                break;
            }
            let mut next_delay = DEFAULT_SYNC_INTERVAL;
            if let (Some(remote), Some(gui)) = (
                app.try_state::<ecpa_core::remote_cpa::RemoteCpaState>(),
                app.try_state::<ecpa_core::GuiConfigState>(),
            ) {
                if let Ok(ctx) = resolve_runtime_context(remote.inner(), gui.inner(), None).await {
                    match engine.sync_now(&ctx, SyncOptions::default()).await {
                        Ok(result) => {
                            let held = matches!(
                                result.status.today.status.as_str(),
                                RANKING_DAY_REGRESSION_HOLD | RANKING_DAY_CONFLICT
                            ) || matches!(
                                result.status.yesterday.status.as_str(),
                                RANKING_DAY_REGRESSION_HOLD | RANKING_DAY_CONFLICT
                            );
                            if !result.synced_days.is_empty()
                                || !result.failed_days.is_empty()
                                || held
                            {
                                let leaderboard_dirty = !result.synced_days.is_empty();
                                emit_ranking_status_updated(
                                    &app,
                                    RankingStatusUpdatedEvent {
                                        synced_days: result.synced_days,
                                        failed_days: result.failed_days,
                                        leaderboard_dirty,
                                    },
                                );
                            }
                        }
                        Err(err) if err.code == "server_id_mismatch" => {
                            emit_ranking_status_updated(
                                &app,
                                RankingStatusUpdatedEvent {
                                    synced_days: Vec::new(),
                                    failed_days: Vec::new(),
                                    leaderboard_dirty: false,
                                },
                            );
                        }
                        Err(_) => {}
                    }
                    next_delay = engine.sync_interval_for(&ctx);
                    if let Some(wait) = engine.remaining_retry_after(&ctx.db_root) {
                        if wait > next_delay {
                            next_delay = wait;
                        }
                    }
                    next_delay = next_delay.saturating_add(compute_sync_loop_jitter(next_delay));
                }
            }
            tokio::select! {
                _ = token.cancelled() => break,
                _ = wake.notified() => {}
                _ = tokio::time::sleep(next_delay) => {}
            }
        }
    });
}

pub fn stop_ranking_sync(app: &ecpa_core::runtime::AppHandle) {
    if let Some(state) = app.try_state::<RankingState>() {
        state.stop();
    }
}

pub fn wake_ranking_sync(app: &ecpa_core::runtime::AppHandle) {
    if let Some(state) = app.try_state::<RankingState>() {
        state.wake();
    }
}
