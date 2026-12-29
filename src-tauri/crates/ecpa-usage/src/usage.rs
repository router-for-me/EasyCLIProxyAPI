mod client_agent;
mod collector;
mod pricing;
mod resp;
mod rollups;
mod sources;
mod token;

#[cfg(target_os = "macos")]
use super::executable_dir;
use super::{
    apply_configured_proxy, core_base_dir, current_core_status, format_management_request_error,
    management_authorization, management_endpoint, management_http_client, CoreProcessState,
    GuiConfigFile, GuiConfigState,
};
use chrono::{DateTime, Local};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    future::Future,
    path::{Component, Path, PathBuf},
    sync::{mpsc, Arc, LazyLock, Mutex, Weak},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

pub use self::pricing::{
    canonical_model_tail, ensure_model_capabilities_catalog, find_model_capabilities,
    load_agent_usage_prices, load_model_capabilities_snapshot, normalized_model_tail,
    resolve_agent_usage_price, ModelCapabilities, ModelPrice,
};
use self::{
    collector::{Backfill, CollectorMonitor},
    pricing::*,
    resp::{pull_usage_queue, PullError, UsageSubscription},
    rollups::*,
    token::{normalize as normalize_keeper_tokens, ClampedTokenFields, TokenBreakdownValues, TokenQuality, TokenValues as KeeperTokenValues},
};
use crate::remote_cpa::USAGE_TARGET;

const USAGE_DIR_NAME: &str = "usage-records";
const USAGE_DATABASE_FILE: &str = "usage.db";
const USAGE_BACKUP_DIR_NAME: &str = "backups";
const LEGACY_USAGE_EVENTS_DIR: &str = "events";
const LEGACY_USAGE_INBOX_DIR: &str = "inbox";
const LEGACY_JSON_MIGRATION_KEY: &str = "legacy_json_v1";
const USAGE_DATABASE_MIGRATION_KEY: &str = "keeper_v3";
const USAGE_FAILURE_MIGRATION_KEY: &str = "failure_details_v4";
const USAGE_EVENT_KEY_MIGRATION_KEY: &str = "event_key_v5";
const USAGE_DATABASE_MAX_MB_KEY: &str = "max_database_size_mb";
pub const USAGE_RANKING_HORIZON_KEY: &str = "ranking_detail_horizon_ms";
const USAGE_UPDATED_EVENT: &str = "usage-records-updated";
const USAGE_SCHEMA_VERSION: u8 = 1;
const USAGE_DATABASE_SCHEMA_VERSION: i64 = 9;
const MAX_USAGE_FAILURE_BODY_CHARS: usize = 2_000;
const USAGE_QUEUE_BATCH_SIZE: usize = resp::SAFE_POP_COUNT;
const USAGE_INBOX_PROCESS_LIMIT: usize = 500;
const USAGE_SUBSCRIBE_RETRY_SECONDS: u64 = 30;
const USAGE_SUBSCRIBE_BATCH_MAX_MESSAGES: usize = 100;
const USAGE_SUBSCRIBE_BATCH_WINDOW_MS: u64 = 250;
const USAGE_QUEUE_KEY: &str = "usage";
const LEGACY_USAGE_QUEUE_KEY: &str = "queue";
const HTTP_USAGE_QUEUE_SOURCE: &str = "http_pull:usage_queue";
const SQLITE_BUSY_TIMEOUT_SECONDS: u64 = 5;
const BYTES_PER_MB: u64 = 1024 * 1024;
const USAGE_DATABASE_WAL_HEADROOM_MAX_BYTES: u64 = 16 * BYTES_PER_MB;
const USAGE_DATABASE_PRUNE_BAND_MAX_BYTES: u64 = 32 * BYTES_PER_MB;
const USAGE_DATABASE_PHYSICAL_RECLAIM_COOLDOWN: Duration = Duration::from_secs(15 * 60);
const USAGE_DATABASE_FORCE_RECLAIM_OVERAGE_NUM: u64 = 110;
const USAGE_DATABASE_FORCE_RECLAIM_OVERAGE_DEN: u64 = 100;
const SQLITE_AUTO_VACUUM_INCREMENTAL: i64 = 2;
const TPS_MIN_GENERATION_MS: i64 = 100;
const USAGE_DISPLAY_MODEL_SQL: &str = "COALESCE(NULLIF(TRIM(alias), ''), NULLIF(TRIM(model), ''), 'unknown')";
const USAGE_UPSTREAM_SQL: &str = "CASE WHEN TRIM(auth_index) != '' THEN 'auth:' || TRIM(auth_index) ELSE 'provider:' || TRIM(provider) END";

static USAGE_QUERY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
static USAGE_PHYSICAL_VACUUM_COOLDOWNS: LazyLock<Mutex<HashMap<PathBuf, (Instant, u64)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(test)]
static USAGE_FULL_VACUUM_COUNTS: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(test)]
static USAGE_INCREMENTAL_VACUUM_COUNTS: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(unix)]
type FileIdentity = Option<(u64, u64)>;
#[cfg(not(unix))]
type FileIdentity = Option<u64>;

fn db_file_identity(path: &Path) -> FileIdentity {
    let meta = fs::metadata(path).ok()?;
    #[cfg(unix)]
    { use std::os::unix::fs::MetadataExt; Some((meta.dev(), meta.ino())) }
    #[cfg(not(unix))]
    { Some(meta.len()) }
}

struct PooledConnection { connection: Connection, identity: FileIdentity }
static USAGE_DB_POOL: LazyLock<Mutex<HashMap<PathBuf, Vec<PooledConnection>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn evict_usage_database_pool(root: &Path) {
    if let Ok(mut pool) = USAGE_DB_POOL.lock() { pool.remove(root); }
}

pub fn with_usage_database_at<T>(root: &Path, f: impl FnOnce(&mut Connection) -> Result<T, String>) -> Result<T, String> {
    let db_path = root.join(USAGE_DATABASE_FILE);
    let current_id = db_file_identity(&db_path);
    let pooled = USAGE_DB_POOL.lock().ok().and_then(|mut pool| {
        let entries = pool.get_mut(root)?;
        while let Some(e) = entries.pop() {
            if e.identity.is_some() && e.identity == current_id { return Some(e); }
        }
        None
    });
    let mut connection = match pooled { Some(e) => e.connection, None => open_usage_database_at(root)? };
    let result = f(&mut connection);
    let post_id = db_file_identity(&db_path);
    if post_id.is_some() && connection.is_autocommit() {
        if let Ok(mut pool) = USAGE_DB_POOL.lock() {
            if pool.len() >= 8 && !pool.contains_key(root) { pool.clear(); }
            let entries = pool.entry(root.to_path_buf()).or_default();
            if entries.len() < 4 { entries.push(PooledConnection { connection, identity: post_id }); }
        }
    }
    result
}

pub(crate) fn with_usage_database<T>(f: impl FnOnce(&mut Connection) -> Result<T, String>) -> Result<T, String> {
    with_usage_database_at(&usage_root_dir()?, f)
}

fn emit_usage_updated(app: &crate::runtime::AppHandle, collected_at: String) {
    if app.host().is_ui_active() { let _ = app.emit_to("main", USAGE_UPDATED_EVENT, collected_at); }
}
fn usage_target() -> Option<crate::remote_cpa::Target> { USAGE_TARGET.try_with(Clone::clone).ok().flatten() }

async fn scoped_usage<T, F, Fut>(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, f: F) -> Result<T, String>
where F: FnOnce() -> Fut, Fut: Future<Output = Result<T, String>> {
    USAGE_TARGET.scope(remote.usage_target(Some(target_revision)).await?, f()).await
}

async fn run_usage_task<T: Send + 'static>(task: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let target = usage_target();
    let permit = USAGE_QUERY_SLOTS.acquire().await.map_err(|e| e.to_string())?;
    crate::runtime::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        USAGE_TARGET.sync_scope(target, || { if usage_target().is_some() { initialize_usage_storage()?; } task() })
    }).await.map_err(|e| format!("Usage records background task failed: {e}"))?
}

fn db_err(context: &str) -> impl FnOnce(rusqlite::Error) -> String + '_ { move |e| format!("{context}: {e}") }

fn query_vec<T, P: rusqlite::Params>(
    connection: &Connection, sql: &str, params: P, context: &str, map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, String> {
    let mut stmt = connection.prepare_cached(sql).map_err(db_err(context))?;
    let rows = stmt.query_map(params, map).map_err(db_err(context))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err(context))
}

fn get_metadata(connection: &Connection, key: &str, context: &str) -> Result<Option<String>, String> {
    connection.query_row("SELECT value FROM usage_metadata WHERE key = ?1", params![key], |r| r.get(0)).optional().map_err(db_err(context))
}

fn set_metadata(connection: &Connection, key: &str, value: &str, context: &str) -> Result<(), String> {
    connection.execute("INSERT INTO usage_metadata (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])
        .map(|_| ()).map_err(db_err(context))
}

#[derive(Default)]
pub struct UsageCollectorState {
    inner: Mutex<UsageCollectorInner>,
    shutdown: CancellationToken,
    shutdown_wait: Mutex<()>,
}
#[derive(Default)]
struct UsageCollectorInner {
    token: Option<CancellationToken>,
    shutting_down: bool,
    statuses: HashMap<Option<String>, UsageCollectorStatus>,
    slots: HashMap<Option<String>, Weak<tokio::sync::Mutex<()>>>,
    workers: Vec<mpsc::Receiver<()>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UsageDatabaseLayout { Empty, LegacyV2, CurrentV3 }
#[derive(Clone, Copy, Default)]
struct UsagePersistOutcome { inserted: usize, deleted: u64 }

#[derive(Debug, Eq, PartialEq)]
struct UsageMigrationSnapshot {
    records: i64, input_tokens: i64, output_tokens: i64, reasoning_tokens: i64, cache_read_tokens: i64,
    cache_creation_tokens: i64, total_tokens: i64, successes: i64, failures: i64,
    first_timestamp: Option<String>, last_timestamp: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageCollectorStatus { state: String, message: String, last_collected_at: Option<String>, total_records: u64 }
impl UsageCollectorStatus {
    fn waiting() -> Self { Self { state: "waiting-core".into(), message: "Waiting for kernel startup".into(), last_collected_at: None, total_records: 0 } }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct UsageTokenStats {
    #[serde(default)] input_tokens: u64, #[serde(default)] output_tokens: u64, #[serde(default)] reasoning_tokens: u64,
    #[serde(default)] cache_read_tokens: u64, #[serde(default)] cache_creation_tokens: u64, #[serde(default)] total_tokens: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct UsageRecord {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] row_id: Option<String>,
    timestamp: String,
    #[serde(default)] latency_ms: u64, #[serde(default)] ttft_ms: Option<u64>,
    #[serde(default)] source: String, #[serde(default)] source_display: String, #[serde(default)] auth_index: String,
    #[serde(default)] failed: bool, #[serde(default)] canceled: bool,
    #[serde(default)] failure_status: u16, #[serde(default)] failure_body: String,
    #[serde(default)] provider: String, #[serde(default, skip_serializing)] api_group_key: String,
    #[serde(default)] model: String, #[serde(default, alias = "responseModel")] response_model: String,
    #[serde(default, skip_deserializing)] cost: Option<UsageRecordCost>,
    #[serde(default)] alias: String,
    #[serde(default, skip_serializing)] client_ip: Option<String>,
    #[serde(default, skip_serializing)] x_forwarded_for: Option<String>,
    #[serde(default, rename(serialize = "client_agent"), alias = "client_agent", skip_serializing_if = "Option::is_none", serialize_with = "client_agent::serialize", deserialize_with = "client_agent::deserialize")]
    user_agent: Option<String>,
    #[serde(default)] reasoning_effort: String, #[serde(default)] service_tier: String, #[serde(default)] response_service_tier: String,
    #[serde(default)] executor_type: String, #[serde(default)] endpoint: String, #[serde(default)] auth_type: String,
    #[serde(default)] api_key_hash: String, #[serde(default)] api_key_display: String, #[serde(default)] api_key_remark: String,
    #[serde(default)] request_id: String,
    #[serde(default, alias = "sessionId")] session_id: String,
    #[serde(default, alias = "parentSessionId")] parent_session_id: String,
    #[serde(default = "default_usage_generate", skip_serializing)] generate: bool,
    #[serde(default, skip_serializing)] cached_tokens: u64,
    #[serde(default, skip_serializing)] collector_source: String,
    #[serde(default)] tokens: UsageTokenStats,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyUsageRecordsFile { schema_version: u8, records: Vec<UsageRecord> }

#[derive(Clone, Default, Deserialize)]
pub(crate) struct UsageQuery {
    #[serde(default)] quota_completion_window: bool,
    #[serde(default)] speed_mode: Option<String>, #[serde(default)] start: Option<String>, #[serde(default)] end: Option<String>,
    #[serde(default)] model: Option<String>, #[serde(default)] provider: Option<String>, #[serde(default)] source: Option<String>,
    #[serde(default)] upstream: Option<String>, #[serde(default)] api_key_hash: Option<String>,
    #[serde(default)] failed: Option<bool>, #[serde(default)] canceled: Option<bool>,
    #[serde(default)] page: Option<usize>, #[serde(default)] page_size: Option<usize>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageOverview {
    first_seen_ms: Option<i64>, last_seen_ms: Option<i64>,
    total_requests: u64, success_count: u64, failure_count: u64, canceled_count: u64, success_rate: f64,
    input_tokens: u64, output_tokens: u64, reasoning_tokens: u64, cache_read_tokens: u64, cache_creation_tokens: u64, total_tokens: u64,
    rpm: f64, tpm: f64, tps: f64, tps_sample_count: u64, average_latency_ms: f64, cache_hit_rate: f64,
    estimated_cost: f64, priced_requests: u64, timeline: Vec<UsageTimelinePoint>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageRepairResult { scanned: u64, repaired: u64, deleted: u64, backup_path: Option<String> }

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageStorageSettings { max_database_size_mb: u64, database_size_bytes: u64, total_records: u64, deleted_records: u64 }

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageTimelineModel { key: String, label: String, tokens: u64, requests: u64 }

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageTimelinePoint { hour: String, requests: u64, success: u64, failure: u64, canceled: u64, tokens: u64, models: Vec<UsageTimelineModel> }

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageAnalysis {
    models: Vec<UsageCategory>, providers: Vec<UsageCategory>, sources: Vec<UsageCategory>,
    api_keys: Vec<UsageCategory>, upstreams: Vec<UsageUpstream>,
}

#[derive(Serialize)]
struct UsageUpstream { #[serde(flatten)] category: UsageCategory, provider: String, #[serde(rename = "isDefault")] is_default: bool }

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageCategory { key: String, label: String, requests: u64, failures: u64, tokens: u64 }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageEventPage { items: Vec<UsageRecord>, total: usize, page: usize, page_size: usize, total_pages: usize }

struct UsageSqlFilter { clause: String, params: Vec<SqlValue> }

impl UsageCollectorState {
    fn key() -> Option<String> { usage_target().map(|t| t.usage_id()) }
    fn start(&self) -> Option<(CancellationToken, mpsc::Sender<()>)> {
        let mut inner = self.inner.lock().ok()?;
        if inner.shutting_down || inner.token.is_some() { return None; }
        let token = CancellationToken::new();
        inner.token = Some(token.clone());
        let (done, worker) = mpsc::channel();
        inner.workers.retain(|w| matches!(w.try_recv(), Err(mpsc::TryRecvError::Empty)));
        inner.workers.push(worker);
        Some((token, done))
    }
    fn slot(&self, key: Option<String>) -> Arc<tokio::sync::Mutex<()>> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.slots.retain(|_, slot| slot.strong_count() != 0);
        if let Some(slot) = inner.slots.get(&key).and_then(Weak::upgrade) { return slot; }
        let slot = Arc::new(tokio::sync::Mutex::new(()));
        inner.slots.insert(key, Arc::downgrade(&slot));
        slot
    }
    fn shutdown(&self) {
        let _wait = self.shutdown_wait.lock().unwrap_or_else(|e| e.into_inner());
        let workers = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.shutting_down = true;
            self.shutdown.cancel();
            if let Some(token) = inner.token.take() { token.cancel(); }
            std::mem::take(&mut inner.workers)
        };
        // Workers stop taking new work on cancellation. Keep the runtime alive
        // until outstanding destructive reads and final inbox writes finish.
        let deadline = Instant::now() + Duration::from_secs(5);
        for worker in workers {
            if matches!(worker.recv_timeout(deadline.saturating_duration_since(Instant::now())), Err(mpsc::RecvTimeoutError::Timeout)) {
                eprintln!("Usage shutdown deadline reached with outstanding work");
                break;
            }
        }
    }
    fn stop(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            if inner.shutting_down { return; }
            if let Some(t) = inner.token.take() { t.cancel(); }
        }
    }
    fn set_status(&self, status: UsageCollectorStatus) {
        if let Ok(mut inner) = self.inner.lock() { inner.statuses.insert(Self::key(), status); }
    }
    fn set_total_records(&self, total: u64) {
        if let Ok(mut inner) = self.inner.lock() { inner.statuses.entry(Self::key()).or_insert_with(UsageCollectorStatus::waiting).total_records = total; }
    }
    fn apply_record_changes(&self, inserted: usize, deleted: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            let s = inner.statuses.entry(Self::key()).or_insert_with(UsageCollectorStatus::waiting);
            s.total_records = s.total_records.saturating_add(inserted as u64).saturating_sub(deleted);
        }
    }
    fn status(&self) -> Result<UsageCollectorStatus, String> {
        self.inner.lock().map(|i| i.statuses.get(&Self::key()).cloned().unwrap_or_else(UsageCollectorStatus::waiting))
            .map_err(|_| "Usage collection status lock is poisoned".into())
    }
}

pub(crate) fn initialize_usage_storage() -> Result<(), String> {
    let root = usage_root_dir()?;
    static READY: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
    let mut ready = READY.lock().map_err(|_| "Usage initialization lock unavailable")?;
    if ready.contains(&root) && root.join(USAGE_DATABASE_FILE).is_file() { return Ok(()); }
    if usage_target().is_none() { migrate_legacy_usage_storage(&root)?; }
    initialize_usage_storage_at(&root)?;
    ready.insert(root);
    Ok(())
}

#[cfg(target_os = "macos")]
fn migrate_legacy_usage_storage(target: &Path) -> Result<(), String> {
    migrate_usage_storage_directory(&executable_dir()?.join(USAGE_DIR_NAME), target)
}
#[cfg(not(target_os = "macos"))]
fn migrate_legacy_usage_storage(_target: &Path) -> Result<(), String> { Ok(()) }

#[cfg(any(target_os = "macos", test))]
fn migrate_usage_storage_directory(source: &Path, target: &Path) -> Result<(), String> {
    if source == target || !source.is_dir() || target.exists() { return Ok(()); }
    let parent = target.parent().ok_or("Usage records target directory has no parent directory")?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed to create usage records migration target directory: {e}"))?;
    if fs::rename(source, target).is_ok() { return Ok(()); }
    if let Err(err) = copy_usage_storage_directory(source, target) {
        let _ = fs::remove_dir_all(target);
        return Err(format!("Failed to migrate legacy usage records: {err}"));
    }
    if let Err(err) = fs::remove_dir_all(source) {
        eprintln!("Legacy usage records were copied, but the original directory could not be cleaned up {}: {err}", source.display());
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn copy_usage_storage_directory(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|e| format!("Failed to create usage records directory: {e}"))?;
    for entry in fs::read_dir(source).map_err(|e| format!("Failed to read legacy usage records: {e}"))? {
        let entry = entry.map_err(|e| format!("Failed to read legacy usage record entry: {e}"))?;
        let ft = entry.file_type().map_err(|e| format!("Failed to read legacy usage record entry type: {e}"))?;
        let dest = target.join(entry.file_name());
        if ft.is_dir() { copy_usage_storage_directory(&entry.path(), &dest)?; }
        else if ft.is_file() { fs::copy(entry.path(), &dest).map_err(|e| format!("Failed to copy legacy usage records: {e}"))?; }
        else { return Err(format!("Legacy usage records contain an unsupported file type: {}", entry.path().display())); }
    }
    Ok(())
}

pub fn initialize_usage_storage_at(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| format!("Failed to create usage records directory: {e}"))?;
    evict_usage_database_pool(root);
    let mut conn = open_usage_database_at(root)?;
    if usage_database_page_count(&conn)? == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL").map_err(db_err("Failed to enable SQLite incremental auto_vacuum"))?;
    }
    conn.pragma_update(None, "journal_mode", "WAL").map_err(db_err("Failed to enable SQLite WAL"))?;
    migrate_usage_database(&mut conn, root)?;
    migrate_legacy_json_storage(&mut conn, root)?;
    cleanup_usage_inbox(&conn, Local::now())?;
    enforce_usage_database_limit(&mut conn).map(|_| ())
}

fn repair_usage_cache_records_at(root: &Path) -> Result<UsageRepairResult, String> {
    evict_usage_database_pool(root);
    let mut conn = open_usage_database_at(root)?;
    let claude_cond = "(lower(executor_type) = 'claudeexecutor' OR lower(provider) = 'claude' OR lower(provider) LIKE '%anthropic%')";
    let count: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM usage_events WHERE lower(trim(model)) = 'unknown' OR (input_tokens > 0 AND cache_read_tokens + cache_creation_tokens > input_tokens AND {claude_cond})"),
        [], |r| r.get(0),
    ).map_err(db_err("Failed to check historical usage records for invalid rows"))?;
    if count <= 0 { return Ok(UsageRepairResult::default()); }
    let backup = create_usage_backup(&conn, root, "usage-before-history-repair-v2", "Failed to back up Claude usage records")?;
    let tx = conn.transaction().map_err(db_err("Failed to begin Claude usage record migration transaction"))?;
    let migrated = tx.execute(
        &format!("UPDATE usage_events SET input_tokens = input_tokens + cache_read_tokens + cache_creation_tokens, \
         total_tokens = CASE WHEN total_tokens = 0 OR total_tokens = input_tokens + output_tokens THEN input_tokens + cache_read_tokens + cache_creation_tokens + output_tokens ELSE total_tokens END, \
         cached_tokens = MAX(cached_tokens, cache_read_tokens + cache_creation_tokens) \
         WHERE input_tokens > 0 AND cache_read_tokens + cache_creation_tokens > input_tokens AND lower(trim(model)) <> 'unknown' AND {claude_cond}"),
        [],
    ).map_err(db_err("Failed to migrate Claude usage records"))?;
    let deleted = tx.execute("DELETE FROM usage_events WHERE lower(trim(model)) = 'unknown'", []).map_err(db_err("Failed to delete historical unknown records"))?;
    tx.commit().map_err(db_err("Failed to commit Claude usage record migration"))?;
    Ok(UsageRepairResult { scanned: count.max(0) as u64, repaired: migrated as u64, deleted: deleted as u64, backup_path: Some(backup.to_string_lossy().into_owned()) })
}

fn migrate_usage_database(conn: &mut Connection, root: &Path) -> Result<(), String> {
    match detect_usage_database_layout(conn)? {
        UsageDatabaseLayout::Empty => initialize_usage_schema(conn),
        UsageDatabaseLayout::CurrentV3 => { initialize_usage_schema(conn)?; migrate_usage_event_key_uniqueness(conn) }
        UsageDatabaseLayout::LegacyV2 => {
            let backup = create_usage_backup(conn, root, "usage-before-keeper-v3", "Failed to back up legacy usage records database")?;
            if let Err(err) = migrate_legacy_v2_usage_schema(conn) {
                return Err(format!("Failed to migrate legacy usage records database; backup retained at {}: {err}", backup.display()));
            }
            initialize_usage_schema(conn)
        }
    }
}

fn detect_usage_database_layout(conn: &Connection) -> Result<UsageDatabaseLayout, String> {
    if !usage_table_exists(conn, "usage_events")? { return Ok(UsageDatabaseLayout::Empty); }
    let cols = usage_table_columns(conn, "usage_events")?;
    if !["event_key", "timestamp_ms", "local_hour", "api_key_hash", "api_key_display", "api_key_remark"].iter().all(|c| cols.contains(*c)) {
        return Err("Unrecognized usage records database schema; automatic migration refused".into());
    }
    const KEEPER: &[&str] = &["api_group_key", "model_alias", "client_ip", "x_forwarded_for", "user_agent", "generate", "cached_tokens", "collector_source"];
    let keeper_count = KEEPER.iter().filter(|c| cols.contains(**c)).count();
    if keeper_count == 0 && !usage_table_exists(conn, "usage_inbox")? { return Ok(UsageDatabaseLayout::LegacyV2); }
    if keeper_count == KEEPER.len() && usage_table_exists(conn, "usage_inbox")? && usage_table_exists(conn, "usage_aggregation_checkpoints")? {
        return Ok(UsageDatabaseLayout::CurrentV3);
    }
    Err("Incomplete usage records database migration detected; further modifications refused".into())
}

fn usage_table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", params![table], |r| r.get::<_, i64>(0))
        .map(|v| v != 0).map_err(|e| format!("Failed to inspect SQLite table {table}: {e}"))
}

fn usage_table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    Ok(query_vec(conn, "SELECT name FROM pragma_table_info(?1)", params![table], &format!("Failed to read SQLite table schema {table}"), |r| r.get(0))?.into_iter().collect())
}

fn migrate_usage_event_key_uniqueness(conn: &mut Connection) -> Result<(), String> {
    if get_metadata(conn, USAGE_EVENT_KEY_MIGRATION_KEY, "read usage event key migration state failed")?.is_some() { return Ok(()); }
    let tx = conn.transaction().map_err(db_err("begin usage event key migration failed"))?;
    ensure_usage_event_key_non_unique_in_transaction(&tx)?;
    set_metadata(&tx, USAGE_EVENT_KEY_MIGRATION_KEY, &Local::now().to_rfc3339(), "record usage event key migration state failed")?;
    tx.commit().map_err(db_err("commit usage event key migration failed"))
}

fn ensure_usage_event_key_non_unique_in_transaction(conn: &Connection) -> Result<(), String> {
    if !usage_table_exists(conn, "usage_events")? { return Ok(()); }
    let unique = usage_event_key_unique_indexes(conn)?;
    if unique.is_empty() { return create_usage_event_key_index(conn); }
    if unique.iter().all(|(_, auto)| !auto) {
        for (name, _) in unique {
            conn.execute(&format!("DROP INDEX IF EXISTS {}", quote_sqlite_identifier(&name)), [])
                .map_err(|e| format!("drop unique usage event key index {name} failed: {e}"))?;
        }
        return create_usage_event_key_index(conn);
    }
    rebuild_usage_events_without_event_key_unique(conn, &unique)
}

fn usage_event_key_unique_indexes(conn: &Connection) -> Result<Vec<(String, bool)>, String> {
    let mut matches = Vec::new();
    for name in query_vec(conn, "SELECT name FROM pragma_index_list(?1) WHERE \"unique\" != 0 ORDER BY seq", params!["usage_events"], "query usage event key indexes failed", |r| r.get::<_, String>(0))? {
        let cols = query_vec(conn, "SELECT name FROM pragma_index_info(?1) ORDER BY seqno", params![name.as_str()], "query usage event key index columns failed", |r| r.get::<_, String>(0))?;
        if cols.len() == 1 && cols[0] == "event_key" {
            let is_auto = name.starts_with("sqlite_autoindex_");
            matches.push((name, is_auto));
        }
    }
    Ok(matches)
}

fn rebuild_usage_events_without_event_key_unique(conn: &Connection, unique: &[(String, bool)]) -> Result<(), String> {
    let table_sql: String = conn.query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'usage_events'", [], |r| r.get(0)).map_err(db_err("read usage events table schema failed"))?;
    let temp = format!("usage_events_rebuild_{}", unique_file_stamp());
    let create_sql = replace_sql_fragment_case_insensitive(&table_sql, "create table usage_events", &format!("CREATE TABLE {temp}"))
        .or_else(|| replace_sql_fragment_case_insensitive(&table_sql, "create table if not exists usage_events", &format!("CREATE TABLE {temp}")))
        .ok_or("usage events table schema has an unsupported CREATE TABLE form")?;
    let create_sql = replace_sql_fragment_case_insensitive(&create_sql, "event_key text not null unique", "event_key TEXT NOT NULL")
        .ok_or("usage events table schema does not contain the expected unique event_key constraint")?;
    let skip: HashSet<&str> = unique.iter().map(|(n, _)| n.as_str()).collect();
    let idx_sqls: Vec<String> = query_vec(conn, "SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name = 'usage_events' AND sql IS NOT NULL ORDER BY name", [], "query usage event index schemas failed", |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .into_iter().filter(|(n, _)| !skip.contains(n.as_str())).map(|(_, s)| s).collect();
    let qt = quote_sqlite_identifier(&temp);
    conn.execute_batch(&create_sql).map_err(db_err("create rebuilt usage events table failed"))?;
    conn.execute(&format!("INSERT INTO {qt} SELECT * FROM usage_events"), []).map_err(db_err("copy usage events during event key migration failed"))?;
    conn.execute("DROP TABLE usage_events", []).map_err(db_err("drop old usage events table failed"))?;
    conn.execute(&format!("ALTER TABLE {qt} RENAME TO usage_events"), []).map_err(db_err("rename rebuilt usage events table failed"))?;
    for sql in idx_sqls { conn.execute_batch(&sql).map_err(db_err("restore usage event index failed"))?; }
    create_usage_event_key_index(conn)?;
    ensure_usage_rollup_triggers(conn)
}

fn create_usage_event_key_index(conn: &Connection) -> Result<(), String> {
    conn.execute("CREATE INDEX IF NOT EXISTS idx_usage_events_event_key ON usage_events(event_key)", []).map(|_| ()).map_err(db_err("create usage event key index failed"))
}
fn quote_sqlite_identifier(value: &str) -> String { format!("\"{}\"", value.replace('"', "\"\"")) }
fn replace_sql_fragment_case_insensitive(value: &str, needle: &str, replacement: &str) -> Option<String> {
    let start = value.to_ascii_lowercase().find(&needle.to_ascii_lowercase())?;
    Some(format!("{}{replacement}{}", &value[..start], &value[start + needle.len()..]))
}

fn create_usage_backup(conn: &Connection, root: &Path, prefix: &str, ctx: &str) -> Result<PathBuf, String> {
    let dir = root.join(USAGE_BACKUP_DIR_NAME);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create usage records backup directory: {e}"))?;
    let path = dir.join(format!("{prefix}-{}.db", unique_file_stamp()));
    conn.execute("VACUUM INTO ?1", params![path.to_string_lossy().as_ref()]).map_err(db_err(ctx))?;
    Ok(path)
}

fn migrate_legacy_v2_usage_schema(conn: &mut Connection) -> Result<(), String> {
    let before = load_usage_migration_snapshot(conn)?;
    let tx = conn.transaction().map_err(db_err("Failed to begin usage records database migration transaction"))?;
    tx.execute_batch(
        "ALTER TABLE usage_events ADD COLUMN api_group_key TEXT NOT NULL DEFAULT ''; \
         ALTER TABLE usage_events ADD COLUMN model_alias TEXT; \
         ALTER TABLE usage_events ADD COLUMN client_ip TEXT; \
         ALTER TABLE usage_events ADD COLUMN x_forwarded_for TEXT; \
         ALTER TABLE usage_events ADD COLUMN user_agent TEXT; \
         ALTER TABLE usage_events ADD COLUMN generate INTEGER NOT NULL DEFAULT 1; \
         ALTER TABLE usage_events ADD COLUMN cached_tokens INTEGER NOT NULL DEFAULT 0; \
         ALTER TABLE usage_events ADD COLUMN collector_source TEXT NOT NULL DEFAULT 'legacy_migration'; \
         UPDATE usage_events SET \
             api_group_key = CASE WHEN api_key_hash != '' THEN api_key_hash WHEN provider != '' THEN provider WHEN endpoint != '' THEN endpoint ELSE 'unknown' END, \
             model_alias = NULLIF(alias, ''), \
             generate = CASE WHEN failed = 0 AND executor_type = 'CodexWebsocketsExecutor' AND input_tokens = 0 AND output_tokens = 0 AND reasoning_tokens = 0 AND cache_read_tokens = 0 AND cache_creation_tokens = 0 AND total_tokens = 0 THEN 0 ELSE 1 END, \
             cached_tokens = cache_read_tokens + cache_creation_tokens, collector_source = 'legacy_migration';",
    ).map_err(db_err("Failed to convert legacy usage record fields"))?;
    let after = load_usage_migration_snapshot(&tx)?;
    if before != after { return Err(format!("Usage record migration verification mismatch: before {before:?}, after {after:?}")); }
    initialize_usage_schema(&tx)?;
    ensure_usage_event_key_non_unique_in_transaction(&tx)?;
    let now = Local::now().to_rfc3339();
    set_metadata(&tx, USAGE_EVENT_KEY_MIGRATION_KEY, &now, "record usage event key migration state failed")?;
    set_metadata(&tx, USAGE_DATABASE_MIGRATION_KEY, &now, "Failed to write usage record migration marker")?;
    tx.commit().map_err(db_err("Failed to commit usage records database migration"))
}

fn load_usage_migration_snapshot(conn: &Connection) -> Result<UsageMigrationSnapshot, String> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0), COALESCE(SUM(reasoning_tokens), 0), \
         COALESCE(SUM(cache_read_tokens), 0), COALESCE(SUM(cache_creation_tokens), 0), COALESCE(SUM(total_tokens), 0), \
         COALESCE(SUM(CASE WHEN failed = 0 THEN 1 ELSE 0 END), 0), COALESCE(SUM(CASE WHEN failed != 0 THEN 1 ELSE 0 END), 0), \
         MIN(timestamp), MAX(timestamp) FROM usage_events", [],
        |r| Ok(UsageMigrationSnapshot {
            records: r.get(0)?, input_tokens: r.get(1)?, output_tokens: r.get(2)?, reasoning_tokens: r.get(3)?,
            cache_read_tokens: r.get(4)?, cache_creation_tokens: r.get(5)?, total_tokens: r.get(6)?,
            successes: r.get(7)?, failures: r.get(8)?, first_timestamp: r.get(9)?, last_timestamp: r.get(10)?,
        }),
    ).map_err(db_err("Failed to read usage record migration verification snapshot"))
}

/// Shared single-source DDL for `usage_ranking_config` and `usage_ranking_day_state`.
pub fn ensure_ranking_tables(connection: &Connection) -> Result<(), String> {
    connection.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS usage_ranking_config (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            service_url TEXT NOT NULL DEFAULT 'https://ranking.router-for.ai',
            reporting_enabled INTEGER NOT NULL DEFAULT 0 CHECK (reporting_enabled IN (0, 1)),
            participation_state TEXT NOT NULL DEFAULT 'not_joined',
            credential_ciphertext BLOB, credential_nonce BLOB,
            bound_server_id TEXT NOT NULL DEFAULT '', client_id TEXT NOT NULL DEFAULT '',
            display_name TEXT NOT NULL DEFAULT '', avatar_id TEXT NOT NULL DEFAULT '', avatar_url TEXT NOT NULL DEFAULT '',
            pending_request_id TEXT NOT NULL DEFAULT '', pending_authorize_url TEXT NOT NULL DEFAULT '',
            pending_started_at_ms INTEGER, pending_expires_at_ms INTEGER, last_sync_at_ms INTEGER,
            last_error_code TEXT NOT NULL DEFAULT '', last_error_message TEXT NOT NULL DEFAULT '', last_error_at_ms INTEGER,
            sync_interval_seconds INTEGER NOT NULL DEFAULT 120,
            config_revision INTEGER NOT NULL DEFAULT 1, updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS usage_ranking_day_state (
            utc_day TEXT PRIMARY KEY,
            service_url TEXT NOT NULL DEFAULT '', server_id TEXT NOT NULL DEFAULT '',
            pending_revision INTEGER, pending_digest TEXT NOT NULL DEFAULT '', pending_payload_json TEXT NOT NULL DEFAULT '',
            pending_requests INTEGER NOT NULL DEFAULT 0, pending_tokens INTEGER NOT NULL DEFAULT 0, pending_models INTEGER NOT NULL DEFAULT 0,
            committed_revision INTEGER NOT NULL DEFAULT 0, committed_digest TEXT NOT NULL DEFAULT '',
            committed_requests INTEGER NOT NULL DEFAULT 0, committed_tokens INTEGER NOT NULL DEFAULT 0, committed_models INTEGER NOT NULL DEFAULT 0,
            committed_at_ms INTEGER, remote_conflict_revision INTEGER, last_attempt_at_ms INTEGER,
            last_status TEXT NOT NULL DEFAULT 'idle', last_error_code TEXT NOT NULL DEFAULT '', last_error_message TEXT NOT NULL DEFAULT '',
            next_retry_at_ms INTEGER, consecutive_failures INTEGER NOT NULL DEFAULT 0, updated_at_ms INTEGER NOT NULL
        ) WITHOUT ROWID;
        "#,
    ).map_err(db_err("Failed to initialize ranking tables"))?;
    if !usage_table_columns(connection, "usage_ranking_config")?.contains("sync_interval_seconds") {
        connection.execute("ALTER TABLE usage_ranking_config ADD COLUMN sync_interval_seconds INTEGER NOT NULL DEFAULT 120", [])
            .map_err(db_err("Failed to add usage_ranking_config.sync_interval_seconds column"))?;
    }
    Ok(())
}

fn initialize_usage_schema(connection: &Connection) -> Result<(), String> {
    connection.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS usage_metadata (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS usage_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT, event_key TEXT NOT NULL, timestamp TEXT NOT NULL,
            timestamp_ms INTEGER NOT NULL, local_hour TEXT NOT NULL, latency_ms INTEGER NOT NULL DEFAULT 0, ttft_ms INTEGER,
            source TEXT NOT NULL DEFAULT '', auth_index TEXT NOT NULL DEFAULT '',
            failed INTEGER NOT NULL DEFAULT 0, canceled INTEGER NOT NULL DEFAULT 0,
            failure_status INTEGER NOT NULL DEFAULT 0, failure_body TEXT NOT NULL DEFAULT '',
            provider TEXT NOT NULL DEFAULT '', model TEXT NOT NULL DEFAULT '', response_model TEXT NOT NULL DEFAULT '',
            alias TEXT NOT NULL DEFAULT '', reasoning_effort TEXT NOT NULL DEFAULT '',
            service_tier TEXT NOT NULL DEFAULT '', response_service_tier TEXT NOT NULL DEFAULT '',
            executor_type TEXT NOT NULL DEFAULT '', endpoint TEXT NOT NULL DEFAULT '', auth_type TEXT NOT NULL DEFAULT '',
            api_key_hash TEXT NOT NULL DEFAULT '', api_key_display TEXT NOT NULL DEFAULT '', api_key_remark TEXT NOT NULL DEFAULT '',
            request_id TEXT NOT NULL DEFAULT '', session_id TEXT NOT NULL DEFAULT '', parent_session_id TEXT NOT NULL DEFAULT '', api_group_key TEXT NOT NULL DEFAULT '',
            model_alias TEXT, client_ip TEXT, x_forwarded_for TEXT, user_agent TEXT,
            generate INTEGER NOT NULL DEFAULT 1, cached_tokens INTEGER NOT NULL DEFAULT 0, collector_source TEXT NOT NULL DEFAULT '',
            input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
            reasoning_tokens INTEGER NOT NULL DEFAULT 0, cache_read_tokens INTEGER NOT NULL DEFAULT 0,
            cache_creation_tokens INTEGER NOT NULL DEFAULT 0, total_tokens INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_usage_events_timestamp ON usage_events(timestamp_ms DESC, id DESC);
        CREATE INDEX IF NOT EXISTS idx_usage_events_event_key ON usage_events(event_key);
        CREATE INDEX IF NOT EXISTS idx_usage_events_local_hour ON usage_events(local_hour, timestamp_ms DESC);
        CREATE INDEX IF NOT EXISTS idx_usage_events_failed_timestamp ON usage_events(failed, timestamp_ms DESC);
        CREATE INDEX IF NOT EXISTS idx_usage_events_api_group_timestamp ON usage_events(api_group_key, timestamp_ms DESC);
        DROP INDEX IF EXISTS idx_usage_events_model_timestamp;
        DROP INDEX IF EXISTS idx_usage_events_provider_timestamp;
        DROP INDEX IF EXISTS idx_usage_events_source_timestamp;
        DROP INDEX IF EXISTS idx_usage_events_api_key_timestamp;
        CREATE TABLE IF NOT EXISTS usage_inbox (
            id INTEGER PRIMARY KEY AUTOINCREMENT, source TEXT NOT NULL, message_hash TEXT NOT NULL,
            raw_message TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', attempt_count INTEGER NOT NULL DEFAULT 0,
            last_error TEXT NOT NULL DEFAULT '', usage_event_key TEXT NOT NULL DEFAULT '',
            received_at TEXT NOT NULL, processed_at TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_usage_inbox_status_id ON usage_inbox(status, id);
        CREATE TABLE IF NOT EXISTS usage_aggregation_checkpoints (
            name TEXT PRIMARY KEY NOT NULL, last_usage_event_id INTEGER NOT NULL DEFAULT 0, updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS usage_source_snapshots (
            scope TEXT NOT NULL, kind TEXT NOT NULL, payload TEXT NOT NULL, PRIMARY KEY(scope, kind)
        );
        CREATE TABLE IF NOT EXISTS model_prices (
            model TEXT PRIMARY KEY NOT NULL, prompt_per_1m REAL NOT NULL DEFAULT 0, completion_per_1m REAL NOT NULL DEFAULT 0,
            cache_per_1m REAL NOT NULL DEFAULT 0, cache_read_per_1m REAL NOT NULL DEFAULT 0, cache_creation_per_1m REAL NOT NULL DEFAULT 0,
            prompt_configured INTEGER NOT NULL DEFAULT 0, completion_configured INTEGER NOT NULL DEFAULT 0,
            cache_read_configured INTEGER NOT NULL DEFAULT 0, cache_creation_configured INTEGER NOT NULL DEFAULT 0,
            source TEXT NOT NULL DEFAULT '', source_model_id TEXT NOT NULL DEFAULT '', updated_at_ms INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS model_capabilities (
            model TEXT PRIMARY KEY NOT NULL, context_window INTEGER, max_output_tokens INTEGER,
            input_modalities TEXT NOT NULL DEFAULT '', source TEXT NOT NULL DEFAULT '',
            source_model_id TEXT NOT NULL DEFAULT '', updated_at_ms INTEGER NOT NULL DEFAULT 0
        );
        "#,
    ).map_err(db_err("Failed to initialize SQLite usage records schema"))?;
    ensure_usage_columns(connection)?;
    ensure_ranking_tables(connection)?;
    connection.execute("CREATE INDEX IF NOT EXISTS idx_usage_events_canceled_timestamp ON usage_events(canceled, timestamp_ms DESC)", [])
        .map_err(db_err("Failed to create SQLite canceled-record index"))?;
    connection.execute("CREATE INDEX IF NOT EXISTS idx_usage_events_session_timestamp ON usage_events(session_id, timestamp_ms DESC)", [])
        .map_err(db_err("Failed to create SQLite session-record index"))?;
    connection.execute_batch(ROLLUP_TABLES_AND_INDEXES_SQL).map_err(db_err("Failed to initialize SQLite usage rollup schema"))?;
    ensure_usage_rollup_triggers(connection)?;
    connection.pragma_update(None, "user_version", USAGE_DATABASE_SCHEMA_VERSION).map_err(db_err("Failed to update SQLite usage records version"))
}

fn ensure_usage_columns(conn: &Connection) -> Result<(), String> {
    let mut cols = usage_table_columns(conn, "usage_events")?;
    for (col, def) in [("canceled", "INTEGER NOT NULL DEFAULT 0"), ("failure_status", "INTEGER NOT NULL DEFAULT 0"), ("failure_body", "TEXT NOT NULL DEFAULT ''"), ("response_model", "TEXT NOT NULL DEFAULT ''"), ("session_id", "TEXT NOT NULL DEFAULT ''"), ("parent_session_id", "TEXT NOT NULL DEFAULT ''")] {
        if !cols.contains(col) {
            conn.execute(&format!("ALTER TABLE usage_events ADD COLUMN {col} {def}"), []).map_err(|e| format!("Failed to add SQLite usage record field {col}: {e}"))?;
            cols.insert(col.into());
        }
    }
    backfill_usage_failure_details(conn)
}

fn backfill_usage_failure_details(conn: &Connection) -> Result<(), String> {
    if get_metadata(conn, USAGE_FAILURE_MIGRATION_KEY, "Failed to read usage record failure-details migration status")?.is_some() { return Ok(()); }
    if usage_table_exists(conn, "usage_inbox")? {
        let rows = query_vec(conn, "SELECT usage_event_key, raw_message FROM usage_inbox WHERE status = 'processed' AND usage_event_key != ''", [], "Failed to read usage record failure details", |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut upd = conn.prepare("UPDATE usage_events SET canceled = ?1, failure_status = ?2, failure_body = ?3 WHERE event_key = ?4").map_err(db_err("Failed to backfill usage record failure details"))?;
        for (key, raw) in rows {
            let Some(obj) = serde_json::from_str::<Value>(&raw).ok().and_then(|v| v.as_object().cloned()) else { continue; };
            if !obj.get("failed").and_then(Value::as_bool).unwrap_or(false) { continue; }
            let (status, body) = usage_failure_details(&obj);
            upd.execute(params![usage_failure_is_canceled(status, &body), i64::from(status), body, key]).map_err(db_err("Failed to backfill usage record failure details"))?;
        }
    }
    set_metadata(conn, USAGE_FAILURE_MIGRATION_KEY, &Local::now().to_rfc3339(), "Failed to record usage record failure-details migration status")
}

pub fn open_usage_database_at(root: &Path) -> Result<Connection, String> {
    fs::create_dir_all(root).map_err(|e| format!("Failed to create usage records directory: {e}"))?;
    let path = root.join(USAGE_DATABASE_FILE);
    let conn = Connection::open(&path).map_err(|e| format!("Failed to open SQLite usage records database {}: {e}", path.display()))?;
    conn.busy_timeout(Duration::from_secs(SQLITE_BUSY_TIMEOUT_SECONDS)).map_err(db_err("Failed to set SQLite busy timeout"))?;
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16384; PRAGMA mmap_size = 67108864;").map_err(db_err("Failed to configure SQLite pragmas"))?;
    Ok(conn)
}

fn load_usage_database_limit(conn: &Connection) -> Result<u64, String> {
    get_metadata(conn, USAGE_DATABASE_MAX_MB_KEY, "Failed to read usage records database size limit")?
        .map(|v| v.parse::<u64>().map_err(|e| format!("Invalid usage records database size limit: {e}"))).transpose().map(|v| v.unwrap_or(0))
}
fn save_usage_database_limit(conn: &Connection, mb: u64) -> Result<(), String> {
    mb.checked_mul(BYTES_PER_MB).ok_or("Usage records database size limit is too large")?;
    set_metadata(conn, USAGE_DATABASE_MAX_MB_KEY, &mb.to_string(), "Failed to save usage records database size limit")
}

#[derive(Clone, Copy, Debug)]
struct UsageDatabasePageStats { page_size: u64, page_count: u64, freelist_count: u64 }
impl UsageDatabasePageStats {
    fn allocated_bytes(self) -> Result<u64, String> { self.page_count.checked_mul(self.page_size).ok_or_else(|| "Usage records database size overflow".into()) }
    fn active_bytes(self) -> Result<u64, String> { self.page_count.saturating_sub(self.freelist_count).checked_mul(self.page_size).ok_or_else(|| "Usage records database size overflow".into()) }
}

fn pragma_u64(conn: &Connection, pragma: &str, ctx: &str) -> Result<u64, String> { conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0)).map_err(db_err(ctx)) }
fn usage_database_page_count(conn: &Connection) -> Result<u64, String> { pragma_u64(conn, "page_count", "Failed to read usage records database page count") }
fn usage_database_page_stats(conn: &Connection) -> Result<UsageDatabasePageStats, String> {
    Ok(UsageDatabasePageStats {
        page_size: pragma_u64(conn, "page_size", "Failed to read usage records database page size")?,
        page_count: usage_database_page_count(conn)?,
        freelist_count: pragma_u64(conn, "freelist_count", "Failed to read usage records database free page count")?,
    })
}
fn usage_database_auto_vacuum(conn: &Connection) -> Result<i64, String> { conn.query_row("PRAGMA auto_vacuum", [], |r| r.get(0)).map_err(db_err("Failed to read usage records database auto_vacuum mode")) }
fn usage_database_active_bytes(conn: &Connection) -> Result<u64, String> { usage_database_page_stats(conn)?.active_bytes() }

fn usage_database_file_bytes(db_path: &Path) -> Result<u64, String> {
    let mut wal = db_path.as_os_str().to_os_string();
    wal.push("-wal");
    let mut total = 0_u64;
    for path in [db_path.to_path_buf(), PathBuf::from(wal)] {
        match fs::metadata(&path) {
            Ok(m) => total = total.saturating_add(m.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Failed to read usage records database file size {}: {e}", path.display())),
        }
    }
    Ok(total)
}
fn usage_database_disk_bytes(root: &Path) -> Result<u64, String> { usage_database_file_bytes(&root.join(USAGE_DATABASE_FILE)) }
fn usage_database_connection_disk_bytes(conn: &Connection) -> Result<u64, String> {
    usage_database_file_bytes(Path::new(conn.path().ok_or("Unable to read usage records database file path")?))
}
fn truncate_usage_database_wal(conn: &Connection) { let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))); }

fn load_usage_storage_settings(conn: &Connection, root: &Path, deleted_records: u64) -> Result<UsageStorageSettings, String> {
    Ok(UsageStorageSettings {
        max_database_size_mb: load_usage_database_limit(conn)?,
        database_size_bytes: usage_database_disk_bytes(root)?,
        total_records: conn.query_row("SELECT COUNT(*) FROM usage_events", [], |r| r.get(0)).map_err(db_err("Failed to count usage records"))?,
        deleted_records,
    })
}

fn usage_auto_limit_watermarks(max_bytes: u64) -> (u64, u64) {
    let high = max_bytes.saturating_sub((max_bytes / 10).min(USAGE_DATABASE_WAL_HEADROOM_MAX_BYTES));
    (high.saturating_sub((max_bytes / 10).min(USAGE_DATABASE_PRUNE_BAND_MAX_BYTES)), high)
}

fn should_skip_full_vacuum_due_to_cooldown(db_key: Option<&PathBuf>, allocated: u64, max_bytes: u64) -> bool {
    let Some(k) = db_key else { return false };
    let Ok(cd) = USAGE_PHYSICAL_VACUUM_COOLDOWNS.lock() else { return false };
    let Some(&(last_at, last_alloc)) = cd.get(k) else { return false };
    last_at.elapsed() < USAGE_DATABASE_PHYSICAL_RECLAIM_COOLDOWN
        && allocated <= last_alloc.max(max_bytes).saturating_mul(USAGE_DATABASE_FORCE_RECLAIM_OVERAGE_NUM) / USAGE_DATABASE_FORCE_RECLAIM_OVERAGE_DEN
}

fn record_full_vacuum(db_key: Option<&PathBuf>, post_alloc: u64) {
    let Some(k) = db_key else { return };
    if let Ok(mut cd) = USAGE_PHYSICAL_VACUUM_COOLDOWNS.lock() { cd.insert(k.clone(), (Instant::now(), post_alloc)); }
    #[cfg(test)]
    if let Ok(mut c) = USAGE_FULL_VACUUM_COUNTS.lock() { *c.entry(k.clone()).or_insert(0) += 1; }
}

fn delete_oldest_usage_records_to_active_target(conn: &mut Connection, target_active: u64) -> Result<(usize, u64), String> {
    let tx = conn.transaction().map_err(db_err("Failed to begin usage records cleanup transaction"))?;
    let inbox_del = tx.execute("DELETE FROM usage_inbox WHERE status IN ('processed', 'decode_failed', 'discarded')", []).map_err(db_err("Failed to clean up temporary usage data"))?;
    let _ = clear_usage_rollups(&tx);
    let (mut active, mut deleted_records) = (usage_database_active_bytes(&tx)?, 0_u64);
    if active > target_active {
        let mut remaining: u64 = tx.query_row("SELECT COUNT(*) FROM usage_events", [], |r| r.get(0)).map_err(db_err("Failed to count usage records pending cleanup"))?;
        let (mut min_batch, mut iter) = (1_u64, 0_u32);
        while active > target_active && remaining > 0 {
            let excess = active.saturating_sub(target_active);
            let mut est = ((remaining as u128 * excess as u128).saturating_add(active.saturating_sub(1) as u128) / active.max(1) as u128) as u64;
            if iter > 0 { est = est.saturating_add(est / 10); }
            let batch = est.max(min_batch).min(remaining);
            let del = tx.execute("DELETE FROM usage_events WHERE id IN (SELECT id FROM usage_events ORDER BY timestamp_ms ASC, id ASC LIMIT ?1)", params![batch.min(i64::MAX as u64) as i64]).map_err(db_err("Failed to delete oldest usage records"))? as u64;
            if del == 0 { break; }
            deleted_records = deleted_records.saturating_add(del);
            remaining = remaining.saturating_sub(del);
            let next = usage_database_active_bytes(&tx)?;
            min_batch = if next >= active { batch.saturating_mul(2).max(64) } else { 1 };
            active = next; iter = iter.saturating_add(1);
        }
    }
    if deleted_records > 0 {
        let surv: Option<i64> = tx.query_row("SELECT MIN(timestamp_ms) FROM usage_events", [], |r| r.get(0)).map_err(db_err("Failed to read remaining usage record horizon"))?;
        let cand = surv.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        let existing = get_metadata(&tx, USAGE_RANKING_HORIZON_KEY, "Failed to read ranking detail horizon")?.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
        set_metadata(&tx, USAGE_RANKING_HORIZON_KEY, &existing.max(cand).to_string(), "Failed to update ranking detail horizon")?;
    }
    tx.commit().map_err(db_err("Failed to commit usage records cleanup transaction"))?;
    Ok((inbox_del, deleted_records))
}

fn reclaim_usage_database_space(conn: &Connection, max_bytes: u64, phys_target: u64, reclaimed: bool, respect_cd: bool) -> Result<(), String> {
    let mut stats = usage_database_page_stats(conn)?;
    let mut alloc = stats.allocated_bytes()?;
    if alloc <= max_bytes { return Ok(()); }
    let (db_key, av) = (conn.path().map(PathBuf::from), usage_database_auto_vacuum(conn)?);
    if av == SQLITE_AUTO_VACUUM_INCREMENTAL && stats.freelist_count > 0 {
        let pages = alloc.saturating_sub(phys_target).div_ceil(stats.page_size.max(1)).max(1);
        {
            let mut stmt = conn.prepare(&format!("PRAGMA incremental_vacuum({pages})")).map_err(db_err("Failed to prepare incremental usage records vacuum"))?;
            let mut rows = stmt.query([]).map_err(db_err("Failed to start incremental usage records vacuum"))?;
            while rows.next().map_err(db_err("Failed to incrementally reclaim usage records space"))?.is_some() {}
        }
        #[cfg(test)]
        if let Some(ref k) = db_key { if let Ok(mut c) = USAGE_INCREMENTAL_VACUUM_COUNTS.lock() { *c.entry(k.clone()).or_insert(0) += 1; } }
        truncate_usage_database_wal(conn);
        stats = usage_database_page_stats(conn)?;
        alloc = stats.allocated_bytes()?;
        if alloc <= max_bytes { return Ok(()); }
    }
    if (av == SQLITE_AUTO_VACUUM_INCREMENTAL && !reclaimed && stats.freelist_count == 0)
        || (respect_cd && should_skip_full_vacuum_due_to_cooldown(db_key.as_ref(), alloc, max_bytes))
    { return Ok(()); }
    if av != SQLITE_AUTO_VACUUM_INCREMENTAL {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL").map_err(db_err("Failed to switch usage records database to incremental auto_vacuum"))?;
    }
    conn.execute_batch("VACUUM;").map_err(db_err("Failed to reclaim usage records database space"))?;
    truncate_usage_database_wal(conn);
    record_full_vacuum(db_key.as_ref(), usage_database_page_stats(conn)?.allocated_bytes()?);
    Ok(())
}

fn enforce_usage_database_limit(conn: &mut Connection) -> Result<u64, String> { enforce_usage_database_limit_with_cooldown(conn, true) }

fn enforce_usage_database_limit_with_cooldown(conn: &mut Connection, respect_cd: bool) -> Result<u64, String> {
    let max_mb = load_usage_database_limit(conn)?;
    if max_mb == 0 { return Ok(0); }
    let max_bytes = max_mb.checked_mul(BYTES_PER_MB).ok_or("Usage records database size limit is too large")?;
    let (low, high) = usage_auto_limit_watermarks(max_bytes);
    let disk = usage_database_connection_disk_bytes(conn)?;
    if disk <= high { return Ok(0); }
    if disk > max_bytes { truncate_usage_database_wal(conn); }
    let stats = usage_database_page_stats(conn)?;
    if stats.allocated_bytes()? <= max_bytes && stats.active_bytes()? <= high { return Ok(0); }
    let (inbox_del, deleted) = delete_oldest_usage_records_to_active_target(conn, low)?;
    if usage_database_connection_disk_bytes(conn)? > max_bytes { truncate_usage_database_wal(conn); }
    reclaim_usage_database_space(conn, max_bytes, high, inbox_del > 0 || deleted > 0, respect_cd)?;
    Ok(deleted)
}

fn shrink_usage_database_to_mb(conn: &mut Connection, target_mb: u64) -> Result<u64, String> {
    if target_mb == 0 { return Err("Database compaction target must be greater than 0 MB".into()); }
    let target = target_mb.checked_mul(BYTES_PER_MB).ok_or("Database compaction target is too large")?;
    if usage_database_connection_disk_bytes(conn)? <= target { return Ok(0); }
    truncate_usage_database_wal(conn);
    let stats = usage_database_page_stats(conn)?;
    if stats.allocated_bytes()? <= target { return Ok(0); }
    let active_target = if usage_database_auto_vacuum(conn)? == SQLITE_AUTO_VACUUM_INCREMENTAL { target }
        else { target.saturating_sub((target / 128).max(stats.page_size.saturating_mul(4)).min(target / 4)) };
    let (inbox_del, deleted) = delete_oldest_usage_records_to_active_target(conn, active_target)?;
    truncate_usage_database_wal(conn);
    reclaim_usage_database_space(conn, target, target, inbox_del > 0 || deleted > 0, false)?;
    Ok(deleted)
}

fn migrate_legacy_json_storage(conn: &mut Connection, root: &Path) -> Result<(), String> {
    if get_metadata(conn, LEGACY_JSON_MIGRATION_KEY, "Failed to read legacy usage record migration status")?.is_some() { return Ok(()); }
    let tx = conn.transaction().map_err(db_err("Failed to begin legacy usage record migration transaction"))?;
    let mut migrated = 0_usize;
    for (dir, label) in [(LEGACY_USAGE_EVENTS_DIR, "legacy usage record"), (LEGACY_USAGE_INBOX_DIR, "legacy usage record inbox")] {
        for path in sorted_json_files(&root.join(dir))? {
            let content = fs::read_to_string(&path).map_err(|e| format!("Failed to read {label} {}: {e}", path.display()))?;
            let file: LegacyUsageRecordsFile = serde_json::from_str(&content).map_err(|e| format!("Failed to parse {label} {}: {e}", path.display()))?;
            if file.schema_version != USAGE_SCHEMA_VERSION { return Err(format!("Unsupported legacy usage record version {}: {}", file.schema_version, path.display())); }
            migrated = migrated.saturating_add(insert_usage_records_in_transaction(&tx, &file.records)?);
        }
    }
    set_metadata(&tx, LEGACY_JSON_MIGRATION_KEY, &migrated.to_string(), "Failed to record legacy usage record migration status")?;
    tx.commit().map_err(db_err("Failed to commit legacy usage record migration"))
}

fn sorted_json_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !dir.is_dir() { return Ok(Vec::new()); }
    let mut paths: Vec<_> = fs::read_dir(dir).map_err(|e| format!("Failed to read legacy usage records directory {}: {e}", dir.display()))?
        .filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().and_then(|v| v.to_str()) == Some("json")).collect();
    paths.sort();
    Ok(paths)
}

#[derive(Default)]
struct RedisUsageQueueSource { selected_key: Option<&'static str>, connection: Option<UsageSubscription> }
struct RawUsageQueueBatch { source: String, messages: Vec<String>, more: bool }

impl RawUsageQueueBatch {
    fn full(&self) -> bool { self.more }
}

fn combine_import_errors(primary: String, secondary: Option<String>) -> String {
    match secondary {
        Some(other) => format!("{primary}. Additional storage error: {other}"),
        None => primary,
    }
}

impl RedisUsageQueueSource {
    async fn read_batch(&mut self, config: &GuiConfigFile, token: &CancellationToken, first: bool) -> Result<RawUsageQueueBatch, String> {
        if first { pull_usage_queue_with_fallback(self, config, token).await }
        else { self.pull(config, token).await.map_err(PullError::message) }
    }

    async fn pull(&mut self, config: &GuiConfigFile, token: &CancellationToken) -> Result<RawUsageQueueBatch, PullError> {
        if let Some(key) = self.selected_key { return self.pull_key(config, token, key).await; }
        match self.pull_key(config, token, USAGE_QUEUE_KEY).await {
            Ok(b) => { self.selected_key = Some(USAGE_QUEUE_KEY); Ok(b) }
            Err(PullError::Unavailable(e)) if redis_pull_can_try_legacy_queue(&e) => match self.pull_key(config, token, LEGACY_USAGE_QUEUE_KEY).await {
                Ok(b) => { self.selected_key = Some(LEGACY_USAGE_QUEUE_KEY); Ok(b) }
                Err(le) => Err(le),
            },
            Err(e) => Err(e),
        }
    }
    async fn pull_key(&mut self, config: &GuiConfigFile, token: &CancellationToken, key: &'static str) -> Result<RawUsageQueueBatch, PullError> {
        let messages = pull_usage_queue(&mut self.connection, config.port, &config.management_secret_key, key, token).await?;
        Ok(RawUsageQueueBatch { source: format!("redis_pull:{key}"), more: messages.len() == USAGE_QUEUE_BATCH_SIZE, messages })
    }
}

fn redis_pull_can_try_legacy_queue(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("unsupported channel") || lower.contains("unsupported queue")
}

async fn wait_for_storage(app: &crate::runtime::AppHandle, token: &CancellationToken, mut init: impl FnMut() -> Result<(), String>) -> bool {
    let mut retry = 1;
    while !token.is_cancelled() {
        match init() {
            Ok(()) => return true,
            Err(error) => backoff_error(app, token, &mut retry, error).await,
        }
    }
    false
}

pub fn start_usage_collector(app: crate::runtime::AppHandle) {
    let Some((token, done)) = app.state::<UsageCollectorState>().start() else { return };
    crate::runtime::async_runtime::spawn_blocking(move || {
        crate::runtime::async_runtime::block_on(async move {
            let _completion = done;
            let remote = app.state::<crate::remote_cpa::RemoteCpaState>();
            let target = tokio::select! {
                _ = token.cancelled() => return,
                result = remote.usage_target(None) => match result {
                    Ok(t) => t,
                    Err(e) => return set_collector_error(&app, e),
                }
            };
            let slot = app.state::<UsageCollectorState>().slot(target.as_ref().map(|t| t.usage_id()));
            let _serial = tokio::select! {
                _ = token.cancelled() => return,
                guard = slot.lock() => guard,
            };
            if token.is_cancelled() { return; }
            USAGE_TARGET.scope(target.clone(), async move {
                if !wait_for_storage(&app, &token, initialize_usage_storage).await { return; }
                let state = app.state::<UsageCollectorState>();
                state.set_status(UsageCollectorStatus::waiting());
                state.set_total_records(total_usage_records().unwrap_or(0));
                if let Some(t) = target { collect_external(&app, &t, token).await; } else { usage_collector_loop(app, token).await; }
            }).await;
        });
    });
}

pub(crate) fn switch_collector(app: &crate::runtime::AppHandle) {
    app.state::<UsageCollectorState>().stop();
    start_usage_collector(app.clone());
    if let Some(hooks) = app.try_state::<crate::runtime::RegisteredRankingHooks>() { hooks.0.wake_sync(app); }
}
pub(crate) fn stop_usage_collector(app: &crate::runtime::AppHandle) { app.state::<UsageCollectorState>().shutdown(); }

struct Collector<'a> {
    app: &'a crate::runtime::AppHandle,
    token: &'a CancellationToken,
    root: &'a Path,
    monitor: CollectorMonitor<'a>,
    sub: Option<UsageSubscription>,
    fetched: usize,
    saved: usize,
}

impl<'a> Collector<'a> {
    fn new(app: &'a crate::runtime::AppHandle, token: &'a CancellationToken, root: &'a Path) -> Self {
        Self { app, token, root, monitor: CollectorMonitor::new(root), sub: None, fetched: 0, saved: 0 }
    }

    fn finish_import(&mut self) {
        if self.fetched > 0 {
            self.monitor.log(&format!("Queue import fetched {} queued records, saved {} to inbox", self.fetched, self.saved));
            self.fetched = 0;
            self.saved = 0;
        }
    }

    async fn close_subscription(&mut self) -> Vec<String> {
        let Some(sub) = self.sub.take() else { return Vec::new() };
        let (messages, confirmed) = sub.finish().await;
        if !confirmed { self.monitor.log("Live subscription ended without unsubscribe confirmation"); }
        messages
    }

    // Switching targets cancels reads, not writes to the old target's inbox.
    async fn enqueue(&mut self, src: &str, raw: Vec<String>) -> Result<usize, String> {
        match with_usage_database_at(self.root, |c| enqueue_usage_raw_messages(c, src, &raw)) {
            Ok(n) => Ok(n),
            Err(error) => self.retry_enqueue(src, raw, error).await,
        }
    }

    async fn retry_enqueue(&mut self, src: &str, raw: Vec<String>, mut error: String) -> Result<usize, String> {
        let shutdown = self.app.state::<UsageCollectorState>().shutdown.clone();
        let mut pending = vec![(src, raw)];
        let mut delay = 1;
        let mut final_attempt = 0;
        loop {
            set_collector_error(self.app, error.clone());
            let buffered = self.close_subscription().await;
            if !buffered.is_empty() { pending.push(("redis_subscribe:usage", buffered)); }
            let count: usize = pending.iter().map(|(_, rows)| rows.len()).sum();
            if shutdown.is_cancelled() {
                if final_attempt >= 3 {
                    self.monitor.log(&format!("Storage unavailable at shutdown, {count} messages unsaved"));
                    return Err(error);
                }
                final_attempt += 1;
                tokio::time::sleep(Duration::from_millis(500)).await;
            } else {
                self.monitor.log(&format!("Inbox write failed, retaining {count} messages for retry in {delay}s"));
                wait_or_cancel(&shutdown, delay).await;
                delay = (delay * 2).min(10);
            }
            while let Some((source, messages)) = pending.last() {
                match with_usage_database_at(self.root, |c| enqueue_usage_raw_messages(c, source, messages)) {
                    Ok(n) if pending.len() == 1 => return Ok(n),
                    Ok(_) => { pending.pop(); }
                    Err(next) => { error = next; break; }
                }
            }
        }
    }

    async fn flush(&mut self, cfg: &GuiConfigFile) -> Result<UsagePersistOutcome, String> {
        let result = with_usage_database_at(self.root, |c| process_usage_inbox(c, cfg));
        self.finish_flush(result).await
    }

    async fn finish_flush(&mut self, result: Result<UsagePersistOutcome, String>) -> Result<UsagePersistOutcome, String> {
        if let Err(error) = &result {
            set_collector_error(self.app, error.clone());
            let buffered = self.close_subscription().await;
            if !buffered.is_empty() {
                if let Err(write) = self.enqueue("redis_subscribe:usage", buffered).await {
                    let combined = combine_import_errors(error.clone(), Some(write));
                    set_collector_error(self.app, combined.clone());
                    return Err(combined);
                }
            }
        }
        result
    }

    async fn save(&mut self, src: &str, raw: Vec<String>, cfg: &GuiConfigFile) -> Result<UsagePersistOutcome, String> {
        // Reuse the connection, but keep the inbox commit independent of processing.
        // Only an admission failure may replay the raw messages.
        match with_usage_database_at(self.root, |c| {
            enqueue_usage_raw_messages(c, src, &raw)?;
            Ok(process_usage_inbox(c, cfg))
        }) {
            Ok(result) => self.finish_flush(result).await,
            Err(error) => {
                self.retry_enqueue(src, raw, error).await?;
                self.flush(cfg).await
            }
        }
    }

    async fn collect_external_batch(&mut self, target: &crate::remote_cpa::Target, config: &GuiConfigFile) -> Result<(UsagePersistOutcome, u64), String> {
        let batch = target.request(reqwest::Method::GET, "observability/usage/queue").map_err(|_| "Invalid usage endpoint")?
            .query(&[("count", USAGE_INBOX_PROCESS_LIMIT)]).send().await.map_err(|_| "Cannot reach selected CPA")?
            .error_for_status().map_err(|e| format!("Usage queue: HTTP {:?}", e.status()))?
            .json::<Vec<Value>>().await.map_err(|_| "Invalid usage queue response")?;
        let delay = if batch.len() >= USAGE_INBOX_PROCESS_LIMIT { 0 } else if batch.is_empty() { 3 } else { 1 };
        let raw = batch.into_iter().map(|value| value.to_string()).collect();
        Ok((self.save(HTTP_USAGE_QUEUE_SOURCE, raw, config).await?, delay))
    }

    // Keep the destructive pull alive across live reads, disconnects and cancellation.
    // Only next_message may be interrupted: its parser belongs to the socket.
    async fn next_pull(&mut self, config: &GuiConfigFile, snapshot: &mut Option<Arc<GuiConfigFile>>, rq: &mut RedisUsageQueueSource, first: bool, polling: bool) -> Result<RawUsageQueueBatch, String> {
        if self.sub.is_none() {
            return rq.read_batch(config, self.token, first).await;
        }
        // The socket must keep draining even while a live write waits for SQLite.
        // Always join the task before reusing the connection or leaving this worker.
        let mut source = std::mem::take(rq);
        let cfg = Arc::clone(snapshot.get_or_insert_with(|| Arc::new(config.clone())));
        let token = self.token.clone();
        let origin = crate::remote_cpa::AGENT_ORIGIN.try_with(Clone::clone).ok();
        let mut pull = tokio::spawn(async move {
            let read = source.read_batch(&cfg, &token, first);
            let result = match origin {
                Some(url) => crate::remote_cpa::AGENT_ORIGIN.scope(url, read).await,
                None => read.await,
            };
            (source, result)
        });
        let mut live_error = None;
        let batch = loop {
            let Some(active) = self.sub.as_mut() else { break pull.await };
            tokio::select! {
                result = &mut pull => break result,
                _ = self.token.cancelled() => {
                    let buffered = self.close_subscription().await;
                    if !buffered.is_empty() {
                        if let Err(e) = self.enqueue("redis_subscribe:usage", buffered).await { live_error = Some(e); }
                    }
                }
                message = active.next_message() => match message {
                    Ok(raw) => {
                        let mut messages = vec![raw];
                        messages.extend(active.buffered_messages());
                        match self.save("redis_subscribe:usage", messages, config).await {
                            Ok(outcome) => publish_collected_records(self.app, outcome, "Collected live usage during queue import"),
                            Err(e) => live_error = Some(e),
                        }
                    }
                    Err(_) => {
                        self.monitor.log("Live subscription disconnected during queue import");
                        self.sub = None;
                    }
                }
            }
        };
        let result = match batch {
            Ok((source, result)) => { *rq = source; result }
            Err(_) => Err("Usage queue pop could not be confirmed: reader stopped".into()),
        };
        let batch = match result {
            Ok(batch) => batch,
            Err(error) => return Err(combine_import_errors(error, live_error)),
        };
        if let Some(e) = live_error {
            let mut batch = batch;
            if let Err(stage) = self.stage_queue_batch(&mut batch, polling).await {
                return Err(combine_import_errors(e, Some(stage)));
            }
            return Err(e);
        }
        Ok(batch)
    }

    async fn stage_queue_batch(&mut self, batch: &mut RawUsageQueueBatch, polling: bool) -> Result<usize, String> {
        let count = batch.messages.len();
        if count == 0 { return Ok(0); }
        let admitted = self.enqueue(&batch.source, std::mem::take(&mut batch.messages)).await?;
        if !polling {
            self.fetched += count;
            self.saved += admitted;
        }
        Ok(admitted)
    }

    // Each completed pop is durable before the next command. Process the inbox
    // and notify the UI once per group, including when a later command fails.
    async fn import_queue(&mut self, config: &GuiConfigFile, rq: &mut RedisUsageQueueSource, polling: bool) -> Result<(bool, usize), String> {
        // Share one snapshot across all reader tasks in this group.
        let mut snapshot = None;
        let mut batch = self.next_pull(config, &mut snapshot, rq, true, polling).await?;
        let deadline = Instant::now() + Duration::from_millis(50);
        let (mut count, mut bytes, mut admitted) = (0, 0, 0);
        let mut error = None;
        loop {
            count += batch.messages.len();
            bytes += batch.messages.iter().map(String::len).sum::<usize>();
            admitted += self.stage_queue_batch(&mut batch, polling).await?;
            if !batch.full() || batch.source == HTTP_USAGE_QUEUE_SOURCE || count >= USAGE_INBOX_PROCESS_LIMIT || bytes >= 1024 * 1024
                || Instant::now() >= deadline || self.token.is_cancelled() { break; }
            match self.next_pull(config, &mut snapshot, rq, false, polling).await {
                Ok(next) => batch = next,
                Err(e) => { error = Some(e); break; }
            }
        }
        let outcome = if count == 0 { UsagePersistOutcome::default() } else {
            match self.flush(config).await {
                Ok(outcome) => outcome,
                Err(flush) => return Err(match error {
                    Some(pull) => combine_import_errors(pull, Some(flush)),
                    None => flush,
                }),
            }
        };
        if let Some(e) = error {
            self.app.state::<UsageCollectorState>().apply_record_changes(outcome.inserted, outcome.deleted);
            if outcome.inserted > 0 { emit_usage_updated(self.app, Local::now().to_rfc3339()); }
            self.monitor.log(&format!("Queue import interrupted after {count} records"));
            return Err(e);
        }
        let msg = if polling {
            let label = collector_source_label(&batch.source);
            if count == 0 { format!("Collecting usage records ({label})") }
            else { format!("{label} saved {admitted} records to inbox") }
        } else {
            format!("Queue import fetched {} queued records, saved {} to inbox", self.fetched, self.saved)
        };
        if !batch.full() && !polling { self.finish_import(); }
        publish_collected_records(self.app, outcome, &msg);
        Ok((batch.full(), count))
    }

    async fn backfill(&mut self, config: &GuiConfigFile, rq: &mut RedisUsageQueueSource) -> Result<bool, String> {
        self.import_queue(config, rq, false).await.map(|(more, _)| more)
    }
}

impl Drop for Collector<'_> {
    fn drop(&mut self) { self.finish_import(); }
}

async fn collect_external(app: &crate::runtime::AppHandle, target: &crate::remote_cpa::Target, token: CancellationToken) {
    let root = match usage_root_dir() { Ok(r) => r, Err(e) => return set_collector_error(app, e) };
    let mut collector = Collector::new(app, &token, &root);
    let config = GuiConfigFile::default();
    let (mut housekeeping, mut check_enabled, mut enabled) = (tokio::time::Instant::now(), tokio::time::Instant::now(), true);
    while !token.is_cancelled() {
        collector.monitor.tick();
        let res: Result<u64, String> = async {
            if tokio::time::Instant::now() >= housekeeping {
                let rec = with_usage_database_at(&root, |c| { let o = process_usage_inbox(c, &config)?; cleanup_usage_inbox(c, Local::now())?; Ok(o) })?;
                if rec.inserted > 0 || rec.deleted > 0 {
                    publish_collected_records(app, rec, "Recovered queued events");
                    return Ok(0);
                }
                housekeeping = tokio::time::Instant::now() + Duration::from_secs(3600);
            }
            if tokio::time::Instant::now() >= check_enabled {
                let check = async {
                    let resp = target.request(reqwest::Method::GET, "config/observability/usage/usage-statistics-enabled").map_err(|_| "Invalid usage endpoint")?
                        .send().await.map_err(|_| "Cannot reach selected CPA")?;
                    let enabled = if resp.status() == reqwest::StatusCode::NOT_FOUND {
                        if resp.json::<Value>().await.ok().is_some_and(|b| b["error"] == "not_found") { false }
                        else { return Err("Usage settings API unavailable on this CPA".into()); }
                    } else {
                        resp.error_for_status().map_err(|e| format!("Usage settings: HTTP {:?}", e.status()))?.json::<bool>().await.map_err(|_| "Invalid usage setting")?
                    };
                    Ok::<_, String>(enabled)
                };
                enabled = tokio::select! {
                    _ = token.cancelled() => return Ok(0),
                    result = check => result?,
                };
                collector.monitor.collecting(enabled);
                check_enabled = tokio::time::Instant::now() + Duration::from_secs(10);
            }
            if !enabled { set_collector_status(app, "disabled", "Usage statistics disabled on selected CPA", None); return Ok(3); }
            if token.is_cancelled() { return Ok(0); }
            let (outcome, delay) = collector.collect_external_batch(target, &config).await?;
            if !token.is_cancelled() { publish_collected_records(app, outcome, "Collecting from selected CPA"); }
            Ok(delay)
        }.await;
        let delay = res.unwrap_or_else(|e| { housekeeping = tokio::time::Instant::now(); if !token.is_cancelled() { set_collector_error(app, e); } 5 });
        wait_or_cancel(&token, delay).await;
    }
}

async fn backoff_error(app: &crate::runtime::AppHandle, token: &CancellationToken, retry: &mut u64, err: String) {
    set_collector_error(app, err);
    wait_or_cancel(token, *retry).await;
    *retry = (*retry * 2).min(10);
}

async fn usage_collector_loop(app: crate::runtime::AppHandle, token: CancellationToken) {
    let root = match usage_root_dir() { Ok(r) => r, Err(e) => return set_collector_error(&app, e) };
    collect_local(&app, &token, &root, |port, previous| {
        let ps = app.state::<CoreProcessState>();
        match current_core_status(Some(ps.inner()), Some(port)) {
            Ok(s) if s.ready => CoreAvailability::Ready,
            Ok(s) if s.running || s.starting => CoreAvailability::Recovering,
            // A missed port probe also suppresses discovery of untracked processes.
            Ok(_) if previous == CoreAvailability::Stopped || current_core_status(Some(ps.inner()), None).is_ok_and(|s| !s.running && !s.starting) => CoreAvailability::Stopped,
            _ => CoreAvailability::Recovering,
        }
    }).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CoreAvailability { Stopped, Recovering, Ready }

fn protect_collection(config: &GuiConfigFile, core: CoreAvailability, enabled: Option<bool>) -> bool {
    enabled.unwrap_or(config.usage_statistics_disabled != Some(true)) && core != CoreAvailability::Stopped
}

async fn collect_local(
    app: &crate::runtime::AppHandle, token: &CancellationToken, root: &Path, probe: impl Fn(u16, CoreAvailability) -> CoreAvailability,
) {
    let mut collector = Collector::new(app, token, root);
    let mut polling_failed = false;
    let mut backfill = Backfill::default();
    let (mut retry, mut sub_cfg, mut redis_q) = (1_u64, None::<(u16, String)>, RedisUsageQueueSource::default());
    let now = tokio::time::Instant::now();
    let (mut sub_retry_at, mut cleanup_at, mut recovery_at, mut core_at) = (now, now + Duration::from_secs(3600), now, now);
    let (mut activity_at, mut enabled) = (now, None);
    let (mut core, mut idle_polls) = (CoreAvailability::Stopped, 0_u32);

    while !token.is_cancelled() {
        collector.monitor.tick();
        let config = match app.state::<GuiConfigState>().snapshot() {
            Ok(c) => c,
            Err(e) => { backoff_error(app, token, &mut retry, e).await; continue; }
        };
        if !sub_cfg.as_ref().is_some_and(|(p, s)| *p == config.port && s == &config.management_secret_key) {
            if sub_cfg.is_some() { collector.finish_import(); collector.monitor.log("Usage connection configuration changed"); }
            let buffered = collector.close_subscription().await;
            if !buffered.is_empty() { collector.enqueue("redis_subscribe:usage", buffered).await.ok(); }
            redis_q = RedisUsageQueueSource::default();
            sub_retry_at = tokio::time::Instant::now();
            core_at = tokio::time::Instant::now();
            polling_failed = false;
            activity_at = core_at;
            sub_cfg = Some((config.port, config.management_secret_key.clone()));
        }
        if collector.sub.is_none() && tokio::time::Instant::now() >= core_at {
            let next = probe(config.port, core);
            if core != next {
                collector.monitor.log(match next {
                    CoreAvailability::Ready => "Core ready for usage collection",
                    CoreAvailability::Recovering => "Core probe failed, waiting to reconnect",
                    CoreAvailability::Stopped => "Core stopped",
                });
            }
            core = next;
            core_at = tokio::time::Instant::now() + Duration::from_secs(if core == CoreAvailability::Ready { 10 } else { 2 });
        }
        if cfg!(target_os = "macos") && core != CoreAvailability::Stopped && tokio::time::Instant::now() >= activity_at {
            enabled = ecpa_core::core_config::cached_core_config_meta().ok()
                .and_then(|meta| meta.settings.as_ref().ok().map(|s| s.usage_statistics_enabled));
            activity_at = tokio::time::Instant::now() + Duration::from_secs(2);
        }
        collector.monitor.collecting(protect_collection(&config, core, enabled));
        if tokio::time::Instant::now() >= cleanup_at {
            if let Err(e) = with_usage_database_at(root, |c| cleanup_usage_inbox(c, Local::now())) { eprintln!("Failed to clean up usage records inbox: {e}"); }
            cleanup_at = tokio::time::Instant::now() + Duration::from_secs(3600);
        }
        if tokio::time::Instant::now() >= recovery_at {
            match collector.flush(&config).await {
                Ok(o) if o.inserted > 0 || o.deleted > 0 => {
                    let at = Local::now().to_rfc3339();
                    app.state::<UsageCollectorState>().apply_record_changes(o.inserted, o.deleted);
                    set_collector_status(app, "collecting", &format!("Restored {} pending records", o.inserted), Some(at.clone()));
                    emit_usage_updated(app, at);
                    retry = 1;
                    if collector.sub.is_none() { continue; }
                }
                Ok(_) => recovery_at = tokio::time::Instant::now() + Duration::from_secs(2),
                Err(e) => {
                    core_at = tokio::time::Instant::now();
                    backoff_error(app, token, &mut retry, e).await;
                    continue;
                }
            }
        }
        if collector.sub.is_none() && core != CoreAvailability::Ready {
            redis_q = RedisUsageQueueSource::default();
            sub_retry_at = tokio::time::Instant::now();
            set_collector_status(app, "waiting-core", "Waiting for kernel to become ready", None);
            retry = 1; wait_or_cancel(token, 1).await; continue;
        }
        if collector.sub.is_none() && tokio::time::Instant::now() >= sub_retry_at {
            let connected = tokio::select! {
                _ = token.cancelled() => break,
                result = UsageSubscription::connect_authenticated(config.port, &config.management_secret_key) => result,
            };
            let connected = match connected {
                Ok(mut sub) => match sub.subscribe(token).await {
                    Ok(true) => Ok(sub),
                    Ok(false) => { collector.sub = Some(sub); break; }
                    Err(error) => Err(error),
                },
                Err(error) => Err(error),
            };
            match connected {
                Ok(next) => {
                    collector.sub = Some(next);
                    set_collector_status(app, "collecting", "Connected to CPA usage live subscription", None);
                    collector.monitor.log("Live subscription connected");
                    backfill = Backfill::connected();
                    if token.is_cancelled() { break; }
                }
                Err(e) => {
                    collector.monitor.log("Subscription connection failed, using queue polling");
                    sub_retry_at = tokio::time::Instant::now() + Duration::from_secs(USAGE_SUBSCRIBE_RETRY_SECONDS);
                    set_collector_status(app, "collecting", &format!("Collecting in HTTP compatibility mode; live subscription unavailable: {e}"), None);
                }
            }
        }
        if collector.sub.is_some() && backfill.due() {
            match collector.backfill(&config, &mut redis_q).await {
                Ok(full) => {
                    polling_failed = false;
                    backfill.succeeded(full);
                    retry = 1;
                    if full && collector.sub.is_some() { continue; }
                }
                Err(e) => {
                    collector.finish_import();
                    if e.contains("Usage queue pop could not be confirmed") {
                        collector.monitor.log("Usage queue pop could not be confirmed during import");
                    }
                    recovery_at = tokio::time::Instant::now();
                    if collector.sub.is_some() && !token.is_cancelled() {
                        let delay = backfill.failed();
                        collector.monitor.log(&format!("Queue import failed, retrying in {delay}s"));
                        set_collector_status(app, "collecting", &format!("Historical queue import failed, retrying in {delay}s: {e}"), None);
                    } else {
                        collector.monitor.log("Queue import interrupted");
                        set_collector_error(app, e);
                    }
                }
            }
            if collector.sub.is_none() {
                collector.finish_import();
                core_at = tokio::time::Instant::now();
                sub_retry_at = core_at + Duration::from_secs(USAGE_SUBSCRIBE_RETRY_SECONDS);
                continue;
            }
        }
        if let Some(active) = collector.sub.as_mut() {
            let batch = receive_subscription_batch(active, token, Duration::from_secs(2), Duration::from_millis(USAGE_SUBSCRIBE_BATCH_WINDOW_MS), USAGE_SUBSCRIBE_BATCH_MAX_MESSAGES).await;
            if !batch.messages.is_empty() {
                match collector.save("redis_subscribe:usage", batch.messages, &config).await {
                    Ok(o) => { publish_collected_records(app, o, &format!("Live subscription saved {} new records", o.inserted)); retry = 1; }
                    Err(e) => { recovery_at = tokio::time::Instant::now(); backoff_error(app, token, &mut retry, e).await; }
                }
            }
            if batch.cancelled || token.is_cancelled() { break; }
            if collector.sub.is_none() {
                collector.finish_import();
                core_at = tokio::time::Instant::now();
                continue;
            }
            if let Some(e) = batch.disconnect_error {
                collector.monitor.log("Live subscription disconnected, switching to queue polling");
                core_at = tokio::time::Instant::now();
                collector.sub = None; sub_retry_at = tokio::time::Instant::now() + Duration::from_secs(USAGE_SUBSCRIBE_RETRY_SECONDS);
                set_collector_status(app, "collecting", &format!("Live subscription disconnected; switched to HTTP compatibility mode: {e}"), None);
            } else {
                if !batch.received_any { set_collector_status(app, "collecting", "Collecting from CPA usage live subscription", None); retry = 1; }
                continue;
            }
        }
        if token.is_cancelled() { break; }
        let polled = collector.import_queue(&config, &mut redis_q, true).await;
        if polled.is_err() != polling_failed {
            polling_failed = polled.is_err();
            collector.monitor.log(if polling_failed { "Queue polling failed" } else { "Queue polling recovered" });
        }
        match polled {
            Ok((_, 0)) => {
                retry = 1;
                idle_polls = idle_polls.saturating_add(1);
                wait_or_cancel(token, idle_poll_seconds(idle_polls)).await;
            }
            Ok(_) => { idle_polls = 0; retry = 1; }
            Err(e) => {
                recovery_at = tokio::time::Instant::now();
                backoff_error(app, token, &mut retry, e).await;
            }
        }
    }
    let buffered = collector.close_subscription().await;
    if !buffered.is_empty() { let _ = collector.enqueue("redis_subscribe:usage", buffered).await; }
}

struct SubscriptionBatch { messages: Vec<String>, received_any: bool, disconnect_error: Option<String>, cancelled: bool }

async fn receive_subscription_batch(
    sub: &mut UsageSubscription, token: &CancellationToken, idle_timeout: Duration, window: Duration, max_messages: usize,
) -> SubscriptionBatch {
    let first = tokio::select! {
        _ = token.cancelled() => return SubscriptionBatch { messages: Vec::new(), received_any: false, disconnect_error: None, cancelled: true },
        r = tokio::time::timeout(idle_timeout, sub.next_message()) => r,
    };
    let mut messages = match first {
        Ok(Ok(p)) => { let mut b = Vec::with_capacity(max_messages.clamp(1, 16)); b.push(p); b }
        Ok(Err(e)) => return SubscriptionBatch { messages: Vec::new(), received_any: false, disconnect_error: Some(e), cancelled: false },
        Err(_) => return SubscriptionBatch { messages: Vec::new(), received_any: false, disconnect_error: None, cancelled: false },
    };
    let (limit, deadline, mut disc, mut canc) = (max_messages.max(1), tokio::time::Instant::now() + window, None, false);
    while messages.len() < limit {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        if rem.is_zero() { break; }
        let next = tokio::select! { _ = token.cancelled() => { canc = true; break; } r = tokio::time::timeout(rem, sub.next_message()) => r };
        match next { Ok(Ok(p)) => messages.push(p), Ok(Err(e)) => { disc = Some(e); break; } Err(_) => break }
    }
    SubscriptionBatch { messages, received_any: true, disconnect_error: disc, cancelled: canc }
}

fn publish_collected_records(app: &crate::runtime::AppHandle, o: UsagePersistOutcome, msg: &str) {
    let at = Local::now().to_rfc3339();
    if o.inserted > 0 || o.deleted > 0 { app.state::<UsageCollectorState>().apply_record_changes(o.inserted, o.deleted); }
    set_collector_status(app, "collecting", msg, (o.inserted > 0).then_some(at.clone()));
    if o.inserted > 0 { emit_usage_updated(app, at); }
}

pub(crate) fn persist_local_usage_event(app: &crate::runtime::AppHandle, src: &str, mut value: Value) -> Result<usize, String> {
    if let Some(o) = value.as_object_mut() {
        if string_field(o, "request_id").is_none() { o.insert("request_id".into(), Value::String(format!("{src}-{}", unique_file_stamp()))); }
    }
    initialize_usage_storage()?;
    let config = app.state::<GuiConfigState>().snapshot()?;
    let o = persist_queue_items_from_source(&usage_root_dir()?, src, vec![value], &config)?;
    publish_collected_records(app, o, "Saved desktop health check usage record");
    Ok(o.inserted)
}

fn idle_poll_seconds(empty: u32) -> u64 { match empty { 0 | 1 => 1, 2 => 2, _ => 3 } }
async fn wait_or_cancel(token: &CancellationToken, seconds: u64) {
    tokio::select! { _ = token.cancelled() => {}, _ = tokio::time::sleep(Duration::from_secs(seconds)) => {} }
}

async fn fetch_usage_queue(config: &GuiConfigFile) -> Result<Vec<Value>, String> {
    let resp = management_http_client()?.get(management_endpoint(config, "observability/usage/queue")?)
        .header("Authorization", management_authorization(config)?).query(&[("count", USAGE_INBOX_PROCESS_LIMIT)])
        .send().await.map_err(|e| format_management_request_error("Failed to read CPA usage records queue", &e))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format_management_request_error("Failed to read CPA usage records response", &e))?;
    if !status.is_success() { return Err(format!("CPA usage records queue returned HTTP {}: {}", status.as_u16(), text.trim())); }
    serde_json::from_str(&text).map_err(|e| format!("Failed to parse CPA usage records: {e}"))
}

async fn fetch_usage_queue_raw(config: &GuiConfigFile) -> Result<Vec<String>, String> {
    fetch_usage_queue(config).await?.into_iter().map(|i| serde_json::to_string(&i).map_err(|e| format!("Failed to serialize CPA usage records: {e}"))).collect()
}

async fn pull_usage_queue_with_fallback(rq: &mut RedisUsageQueueSource, config: &GuiConfigFile, token: &CancellationToken) -> Result<RawUsageQueueBatch, String> {
    match rq.pull(config, token).await {
        Ok(batch) => Ok(batch),
        Err(e @ PullError::Uncertain(_)) => Err(e.message()),
        Err(e) if token.is_cancelled() => Err(e.message()),
        Err(PullError::Unavailable(re)) => fetch_usage_queue_raw(config).await.map(|messages| RawUsageQueueBatch { source: HTTP_USAGE_QUEUE_SOURCE.into(), more: messages.len() >= USAGE_INBOX_PROCESS_LIMIT, messages })
            .map_err(|he| format!("Failed to read CPA usage records (Redis: {re}; HTTP: {he})")),
    }
}

fn collector_source_label(source: &str) -> &'static str { if source.starts_with("redis_pull:") { "Redis queue" } else { "HTTP compatibility mode" } }
fn set_collector_error(app: &crate::runtime::AppHandle, err: String) { set_collector_status(app, "error", &err, None); }
fn set_collector_status(app: &crate::runtime::AppHandle, state_name: &str, message: &str, last_collected_at: Option<String>) {
    let state = app.state::<UsageCollectorState>();
    let prev = state.status().ok();
    state.set_status(UsageCollectorStatus {
        state: state_name.into(), message: message.into(),
        last_collected_at: last_collected_at.or_else(|| prev.as_ref().and_then(|v| v.last_collected_at.clone())),
        total_records: prev.map(|v| v.total_records).unwrap_or(0),
    });
}

fn persist_queue_items_from_source(root: &Path, src: &str, items: Vec<Value>, cfg: &GuiConfigFile) -> Result<UsagePersistOutcome, String> {
    with_usage_database_at(root, |c| { enqueue_usage_queue_items(c, src, items)?; process_usage_inbox(c, cfg) })
}
fn enqueue_usage_queue_items(conn: &mut Connection, src: &str, items: Vec<Value>) -> Result<usize, String> {
    let msgs = items.into_iter().map(|i| serde_json::to_string(&i).map_err(|e| format!("Failed to serialize CPA usage records: {e}"))).collect::<Result<Vec<_>, _>>()?;
    enqueue_usage_raw_messages(conn, src, &msgs)
}
fn enqueue_usage_raw_messages(conn: &mut Connection, src: &str, msgs: &[String]) -> Result<usize, String> {
    let msgs: Vec<_> = msgs.iter().filter(|m| !is_ignorable_usage_message(m))
        .map(|raw| (raw, hash_text(raw))).collect();
    if msgs.is_empty() { return Ok(0); }
    let at = Local::now().to_rfc3339();
    let tx = conn.transaction().map_err(db_err("Failed to begin SQLite usage records inbox transaction"))?;
    let mut stmt = tx.prepare_cached("INSERT INTO usage_inbox (source, message_hash, raw_message, status, attempt_count, received_at, created_at, updated_at) VALUES (?1, ?2, ?3, 'pending', 0, ?4, ?4, ?4)").map_err(db_err("Failed to prepare SQLite usage records inbox write"))?;
    let mut ins = 0_usize;
    for (raw, hash) in msgs {
        let n = stmt.execute(params![src, hash, raw, at]).map_err(db_err("Failed to write SQLite usage records inbox"))?;
        if n != 1 { return Err("SQLite skipped a usage inbox write".into()); }
        ins += n;
    }
    drop(stmt);
    tx.commit().map_err(db_err("Failed to commit SQLite usage records inbox"))?;
    Ok(ins)
}

fn is_ignorable_usage_message(raw: &str) -> bool {
    let t = raw.trim();
    if t.is_empty() || t == "null" { return true; }
    if t.contains("\"request_id\"") { return false; }
    let Ok(Value::Object(o)) = serde_json::from_str::<Value>(t) else { return false };
    o.len() == 1 && (o.get("refresh").and_then(Value::as_bool) == Some(true) || o.get("support_refresh").and_then(Value::as_bool) == Some(true))
}

fn process_usage_inbox(conn: &mut Connection, cfg: &GuiConfigFile) -> Result<UsagePersistOutcome, String> {
    // Decode directly from SQLite's read buffer before taking the writer lock.
    // Inbox rows are immutable except for their processing state.
    let mut records = Vec::new();
    let mut ids = Vec::new();
    let mut failures = Vec::new();
    {
        // Merge two ordered index scans without sorting message bodies in a temporary table.
        let mut stmt = conn.prepare_cached(
            "SELECT id, source, raw_message FROM usage_inbox WHERE status = 'pending'
             UNION ALL
             SELECT id, source, raw_message FROM usage_inbox WHERE status = 'process_failed'
             ORDER BY id LIMIT ?1"
        ).map_err(db_err("Failed to prepare SQLite usage inbox read"))?;
        let read_error = "Failed to read SQLite usage records inbox";
        let mut rows = stmt.query([USAGE_INBOX_PROCESS_LIMIT as i64]).map_err(db_err(read_error))?;
        while let Some(row) = rows.next().map_err(db_err(read_error))? {
            let id: i64 = row.get(0).map_err(db_err(read_error))?;
            let raw = row.get_ref(2).map_err(db_err(read_error))?.as_str().map_err(|e| format!("{read_error}: {e}"))?;
            match serde_json::from_str(raw).map_err(|e| format!("Failed to parse inbox JSON: {e}"))
                .and_then(|value| normalize_usage_record(value, cfg)) {
                Ok(mut record) => {
                    record.collector_source = row.get(1).map_err(db_err(read_error))?;
                    ids.push(id);
                    records.push(record);
                }
                Err(error) => failures.push((id, bounded_usage_inbox_error(&error))),
            }
        }
    }
    if records.is_empty() && failures.is_empty() { return Ok(UsagePersistOutcome::default()); }

    // A concurrent drain may have committed during decoding. Claim by inbox ID,
    // never by request ID, and roll the claims back if any event insert fails.
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_err("Failed to begin SQLite inbox processing transaction"))?;
    let at = Local::now().to_rfc3339();
    for (id, error) in failures {
        tx.execute("UPDATE usage_inbox SET status = 'decode_failed', attempt_count = attempt_count + 1, last_error = ?1, processed_at = ?2, updated_at = ?2 WHERE id = ?3 AND status IN ('pending', 'process_failed')",
            params![error, at, id]).map_err(db_err("Error marking SQLite usage records inbox decode failure"))?;
    }
    if !records.is_empty() {
        let mut upd = tx.prepare_cached("UPDATE usage_inbox SET status = 'processed', attempt_count = attempt_count + 1, last_error = '', usage_event_key = ?1, processed_at = ?2, updated_at = ?2 WHERE id = ?3 AND status IN ('pending', 'process_failed')").map_err(db_err("Failed to mark SQLite usage records inbox as processed"))?;
        let mut claimed = 0;
        for (i, id) in ids.into_iter().enumerate() {
            if upd.execute(params![records[i].id, at, id]).map_err(db_err("Failed to mark SQLite usage records inbox as processed"))? == 1 {
                if claimed != i { records.swap(claimed, i); }
                claimed += 1;
            }
        }
        records.truncate(claimed);
    }
    let inserted = insert_usage_records_in_transaction(&tx, &records)?;
    if inserted != records.len() { return Err("SQLite skipped a usage event insert".into()); }
    tx.commit().map_err(db_err("Failed to commit SQLite inbox processing transaction"))?;
    if conn.query_row("SELECT last_usage_event_id FROM usage_aggregation_checkpoints WHERE name = ?1", params![ROLLUP_CHECKPOINT_NAME], |r| r.get::<_, i64>(0)).optional().ok().flatten().is_some_and(|id| id >= 0) {
        let _ = sync_usage_rollups(conn);
    }
    Ok(UsagePersistOutcome { inserted, deleted: enforce_usage_database_limit(conn)? })
}

fn bounded_usage_inbox_error(error: &str) -> String { error.chars().take(1_000).collect() }

fn cleanup_usage_inbox(conn: &Connection, now: DateTime<Local>) -> Result<(), String> {
    let proc_cut = now.date_naive().and_hms_opt(0, 0, 0).and_then(|v| v.and_local_timezone(Local).single()).unwrap_or(now).to_rfc3339();
    let fail_cut = (now - chrono::Duration::days(7)).to_rfc3339();
    conn.execute("DELETE FROM usage_inbox WHERE status = 'processed' AND processed_at < ?1", params![proc_cut]).map_err(db_err("Failed to clean up processed usage records inbox"))?;
    conn.execute("DELETE FROM usage_inbox WHERE status IN ('decode_failed', 'discarded') AND updated_at < ?1", params![fail_cut]).map_err(db_err("Failed to clean up failed usage records inbox"))?;
    Ok(())
}

#[cfg(test)]
fn insert_usage_records(conn: &mut Connection, records: &[UsageRecord]) -> Result<usize, String> {
    let tx = conn.transaction().map_err(db_err("Failed to begin SQLite usage records transaction"))?;
    let ins = insert_usage_records_in_transaction(&tx, records)?;
    tx.commit().map_err(db_err("Failed to commit SQLite usage records"))?;
    Ok(ins)
}

fn insert_usage_records_in_transaction(tx: &Transaction<'_>, records: &[UsageRecord]) -> Result<usize, String> {
    if records.is_empty() { return Ok(0); }
    let mut stmt = tx.prepare_cached(
        "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, latency_ms, ttft_ms, source, auth_index, failed, provider, model, alias, reasoning_effort, service_tier, response_service_tier, executor_type, endpoint, auth_type, api_key_hash, api_key_display, api_key_remark, request_id, api_group_key, model_alias, client_ip, x_forwarded_for, user_agent, generate, cached_tokens, collector_source, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, canceled, failure_status, failure_body, created_at, response_model, session_id, parent_session_id) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40,?41,?42,?43)",
    ).map_err(db_err("Failed to prepare SQLite usage records write"))?;
    let created_at = Local::now().to_rfc3339();
    let mut inserted = 0_usize;
    for r in records {
        let group = [r.api_group_key.as_str(), r.api_key_hash.as_str(), r.provider.as_str(), r.endpoint.as_str()].into_iter().find(|s| !s.trim().is_empty()).unwrap_or("unknown");
        let src = if r.collector_source.trim().is_empty() { "legacy_json" } else { r.collector_source.as_str() };
        let (timestamp_ms, local_hour) = record_time_fields(r);
        inserted = inserted.saturating_add(stmt.execute(params![
            r.id, r.timestamp, timestamp_ms, local_hour, to_sql_i64(r.latency_ms), r.ttft_ms.map(to_sql_i64),
            r.source, r.auth_index, r.failed, r.provider, r.model, r.alias, r.reasoning_effort, r.service_tier, r.response_service_tier,
            r.executor_type, r.endpoint, r.auth_type, r.api_key_hash, r.api_key_display, r.api_key_remark, r.request_id, group,
            (!r.alias.trim().is_empty()).then_some(r.alias.as_str()), r.client_ip, r.x_forwarded_for, r.user_agent, r.generate,
            to_sql_i64(r.cached_tokens), src, to_sql_i64(r.tokens.input_tokens), to_sql_i64(r.tokens.output_tokens),
            to_sql_i64(r.tokens.reasoning_tokens), to_sql_i64(r.tokens.cache_read_tokens), to_sql_i64(r.tokens.cache_creation_tokens),
            to_sql_i64(r.tokens.total_tokens), r.canceled, i64::from(r.failure_status), r.failure_body, created_at, r.response_model,
            r.session_id, r.parent_session_id,
        ]).map_err(db_err("Failed to write SQLite usage records"))?);
    }
    Ok(inserted)
}

fn normalize_usage_record(value: Value, config: &GuiConfigFile) -> Result<UsageRecord, String> {
    let o = value.as_object().ok_or("CPA usage record must be a JSON object")?;
    let timestamp = string_field(o, "timestamp").filter(|v| DateTime::parse_from_rfc3339(v).is_ok()).unwrap_or_else(|| Local::now().to_rfc3339());
    let request_id = string_field(o, "request_id").ok_or("CPA usage record must contain request_id")?;
    let api_key = string_field(o, "api_key").unwrap_or_default();
    let api_key_hash = hash_text(&api_key);
    let api_key_remark = config.api_keys.iter().find(|e| e.key == api_key).map(|e| e.remark.clone()).unwrap_or_default();
    let (provider, executor_type, auth_type, endpoint) = (string_field(o, "provider").unwrap_or_default(), string_field(o, "executor_type").unwrap_or_default(), string_field(o, "auth_type").unwrap_or_default(), string_field(o, "endpoint").unwrap_or_default());
    let tok = o.get("tokens").and_then(Value::as_object);
    let cache_read_present = tok.and_then(|t| t.get("cache_read_tokens")).is_some();
    let norm = normalize_keeper_tokens(
        &executor_type, &provider, &auth_type, parse_token_breakdown(o, tok, cache_read_present),
        KeeperTokenValues {
            input: token_u64(tok, "input_tokens"), output: token_u64(tok, "output_tokens"), reasoning: token_u64(tok, "reasoning_tokens"),
            cached: token_u64(tok, "cached_tokens").max(token_u64(tok, "cache_tokens")), cache_read: token_u64(tok, "cache_read_tokens"),
            cache_read_present, cache_creation: token_u64(tok, "cache_creation_tokens"), total: token_u64(tok, "total_tokens"),
            clamped: ClampedTokenFields {
                input: token_was_negative(tok, "input_tokens"), output: token_was_negative(tok, "output_tokens"), reasoning: token_was_negative(tok, "reasoning_tokens"),
                cached: token_was_negative(tok, "cached_tokens") || token_was_negative(tok, "cache_tokens"), cache_read: token_was_negative(tok, "cache_read_tokens"),
                cache_creation: token_was_negative(tok, "cache_creation_tokens"), total: token_was_negative(tok, "total_tokens"),
            },
        },
    );
    let tokens = UsageTokenStats {
        input_tokens: norm.input, output_tokens: norm.output, reasoning_tokens: norm.reasoning,
        cache_read_tokens: norm.cache_read, cache_creation_tokens: norm.cache_creation, total_tokens: norm.total,
    };
    let failed = o.get("failed").and_then(Value::as_bool).unwrap_or(false);
    let (failure_status, failure_body) = usage_failure_details(o);
    let canceled = failed && usage_failure_is_canceled(failure_status, &failure_body);
    let generate = o.get("generate").and_then(Value::as_bool).unwrap_or_else(|| {
        !(executor_type == "CodexWebsocketsExecutor" && !failed && [tokens.input_tokens, tokens.output_tokens, tokens.reasoning_tokens, tokens.cache_read_tokens, tokens.cache_creation_tokens, tokens.total_tokens].iter().all(|&v| v == 0))
    });
    let api_group_key = [api_key_hash.as_str(), provider.as_str(), endpoint.as_str()].into_iter().find(|s| !s.is_empty()).unwrap_or("unknown").into();
    Ok(UsageRecord {
        id: request_id.clone(), row_id: None, timestamp, latency_ms: u64_field(o, "latency_ms"), ttft_ms: optional_u64_field(o, "ttft_ms"),
        source: string_field(o, "source").unwrap_or_default(), source_display: String::new(), auth_index: string_field(o, "auth_index").unwrap_or_default(),
        failed, canceled, failure_status, failure_body, provider, api_group_key,
        model: first_string(o, &["resolved_model", "resolvedModel", "model"]).unwrap_or_else(|| "unknown".into()),
        response_model: first_string(o, &["response_model", "responseModel"]).unwrap_or_default(), cost: None,
        alias: first_string(o, &["alias", "requested_model", "requestedModel"]).unwrap_or_default(),
        client_ip: string_field(o, "client_ip"), x_forwarded_for: string_field(o, "x_forwarded_for"), user_agent: string_field(o, "user_agent"),
        reasoning_effort: string_field(o, "reasoning_effort").unwrap_or_default(), service_tier: string_field(o, "service_tier").unwrap_or_default(),
        response_service_tier: string_field(o, "response_service_tier").unwrap_or_default(), executor_type, endpoint, auth_type, api_key_hash,
        api_key_display: mask_api_key(&api_key), api_key_remark, request_id,
        session_id: first_string(o, &["session_id", "sessionId"]).unwrap_or_default(),
        parent_session_id: first_string(o, &["parent_session_id", "parentSessionId"]).unwrap_or_default(),
        generate, cached_tokens: norm.cached,
        collector_source: HTTP_USAGE_QUEUE_SOURCE.into(), tokens,
    })
}

fn usage_failure_body(value: &Value) -> String {
    let body = match value { Value::String(v) => v.trim().into(), Value::Null => String::new(), v => serde_json::to_string(v).unwrap_or_default() };
    if body.chars().count() <= MAX_USAGE_FAILURE_BODY_CHARS { body }
    else { let mut b: String = body.chars().take(MAX_USAGE_FAILURE_BODY_CHARS).collect(); b.push('…'); b }
}
fn usage_failure_details(o: &serde_json::Map<String, Value>) -> (u16, String) {
    let f = o.get("fail").and_then(Value::as_object);
    let status = f.and_then(|v| v.get("status_code").or_else(|| v.get("statusCode"))).and_then(Value::as_u64).unwrap_or_default().min(u16::MAX as u64) as u16;
    (status, f.and_then(|v| v.get("body")).map(usage_failure_body).unwrap_or_default())
}
fn usage_failure_is_canceled(status: u16, body: &str) -> bool {
    status == 499 || { let l = body.to_ascii_lowercase(); l.contains("context canceled") || l.contains("client closed request") }
}
fn default_usage_generate() -> bool { true }

fn build_usage_filter(query: &UsageQuery) -> UsageSqlFilter {
    let (mut clauses, mut params) = (Vec::<String>::new(), Vec::<SqlValue>::new());
    // The request that opens a quota cycle may already be in flight at its start.
    // Attribute it once by completion time, using adjacent half-open intervals.
    let by_completion = query.quota_completion_window && query.upstream.as_deref().is_some_and(|v| v.starts_with("auth:"));
    if let Some(s) = query.start.as_deref().and_then(parse_timestamp_millis) {
        clauses.push(if by_completion { "timestamp_ms + latency_ms >= ?" } else { "timestamp_ms >= ?" }.into());
        params.push(SqlValue::Integer(s));
    }
    if let Some(e) = query.end.as_deref().and_then(parse_timestamp_millis) {
        clauses.push(if by_completion { "timestamp_ms + latency_ms < ?" } else { "timestamp_ms <= ?" }.into());
        params.push(SqlValue::Integer(e));
    }
    for (col, val) in [(USAGE_DISPLAY_MODEL_SQL, query.model.as_deref()), ("provider", query.provider.as_deref()), ("source", query.source.as_deref()), ("api_key_hash", query.api_key_hash.as_deref())] {
        if let Some(v) = val.map(str::trim).filter(|v| !v.is_empty()) { clauses.push(format!("{col} = ? COLLATE NOCASE")); params.push(SqlValue::Text(v.into())); }
    }
    if let Some(up) = query.upstream.as_deref().filter(|v| !v.is_empty()) {
        if let Some(group) = up.strip_prefix("group:") {
            match serde_json::from_str::<Vec<String>>(group) {
                Ok(ks) if !ks.is_empty() && ks.iter().all(|k| k.starts_with("auth:")) => {
                    clauses.push(format!("({USAGE_UPSTREAM_SQL}) IN (SELECT value FROM json_each(?))"));
                    params.push(SqlValue::Text(group.into()));
                }
                _ => clauses.push("0 = 1".into()),
            }
        } else { clauses.push(format!("({USAGE_UPSTREAM_SQL}) = ?")); params.push(SqlValue::Text(up.into())); }
    }
    if let Some(c) = query.canceled { clauses.push("canceled = ?".into()); params.push(SqlValue::Integer(i64::from(c))); }
    if let Some(f) = query.failed { clauses.push(if f { "failed != 0 AND canceled = 0" } else { "failed = 0" }.into()); }
    UsageSqlFilter { clause: if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) }, params }
}

// =============================================================================
// RPC Commands (all signatures & JSON shapes preserved 100%)
// =============================================================================

async fn run_db_command<T: Send + 'static>(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32,
    f: impl FnOnce(&mut Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    scoped_usage(remote, target_revision, || async move { run_usage_task(move || with_usage_database(f)).await }).await
}

async fn run_sourced_query<T: Send + 'static>(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    f: impl FnOnce(&mut Connection, &GuiConfigFile, &HashMap<String, sources::Source>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    scoped_usage(remote, target_revision, || async move {
        let config = if usage_target().is_some() { GuiConfigFile::default() } else { gui_config_state.snapshot()? };
        let metadata = sources::fetch(&config).await;
        run_usage_task(move || with_usage_database(|c| { let reg = sources::resolve(c, metadata)?; f(c, &config, &reg) })).await
    }).await
}

async fn run_storage_mutation(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, app: crate::runtime::AppHandle,
    mutate: impl FnOnce(&mut Connection) -> Result<u64, String> + Send + 'static,
) -> Result<UsageStorageSettings, String> {
    scoped_usage(remote, target_revision, || async move {
        let settings = run_usage_task(move || {
            let root = usage_root_dir()?;
            evict_usage_database_pool(&root);
            let mut conn = open_usage_database_at(&root)?;
            let del = mutate(&mut conn)?;
            load_usage_storage_settings(&conn, &root, del)
        }).await?;
        app.state::<UsageCollectorState>().set_total_records(settings.total_records);
        if settings.deleted_records > 0 { emit_usage_updated(&app, Local::now().to_rfc3339()); }
        Ok(settings)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_collector_status(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, state: crate::runtime::State<'_, UsageCollectorState>,
) -> Result<UsageCollectorStatus, String> {
    scoped_usage(remote, target_revision, || async move { state.status() }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_overview(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery) -> Result<UsageOverview, String> {
    run_db_command(remote, target_revision, move |c| load_usage_overview(c, &query)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_pricing(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery) -> Result<UsagePricing, String> {
    run_db_command(remote, target_revision, move |c| load_usage_pricing(c, &query)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_model_price(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, mut price: ModelPrice) -> Result<(), String> {
    price.model = price.model.trim().into(); price.source = "manual".into(); price.source_model_id.clear(); price.updated_at_ms = Local::now().timestamp_millis();
    run_db_command(remote, target_revision, move |c| upsert_model_price(c, &price)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn delete_usage_model_price(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, model: String) -> Result<(), String> {
    run_db_command(remote, target_revision, move |c| {
        c.execute("DELETE FROM model_prices WHERE model = ?1 COLLATE NOCASE", params![model.trim()]).map_err(db_err("Failed to delete model pricing"))?;
        bump_model_price_cache();
        Ok(())
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn delete_usage_manual_prices(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, models: Vec<String>) -> Result<(), String> {
    run_db_command(remote, target_revision, move |c| delete_manual_prices(c, &models)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn preview_usage_model_prices(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery, source: String, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<ModelPriceSyncPreview, String> {
    scoped_usage(remote, target_revision, || async move {
        let (name, url) = match source.as_str() { "models-dev" => ("Models.dev", MODEL_PRICE_SYNC_URL), "litellm" => ("LiteLLM", LITELLM_PRICE_SYNC_URL), _ => return Err("Unsupported pricing source".into()) };
        let config = gui_config_state.snapshot()?;
        let builder = reqwest::Client::builder().user_agent("EasyCLIProxyAPI/0.2.97").connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(60));
        let client = apply_configured_proxy(builder, config.proxy_url.trim()).map_err(|e| format!("Failed to configure pricing synchronization proxy: {e}"))?
            .build().map_err(|e| format!("Failed to create pricing synchronization client: {e}"))?;
        let content = fetch_model_price_catalog(&client, name, url).await?;
        let now = Local::now().timestamp_millis();
        let remote_prices = if source == "models-dev" { parse_models_dev_prices(&content, now)? } else { parse_litellm_prices(&content, now)? };
        run_usage_task(move || with_usage_database(|c| Ok(build_model_price_preview(&collect_price_preview_models(c, &query)?, &remote_prices, name, url)))).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn apply_usage_model_prices(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, prices: Vec<ModelPrice>) -> Result<ModelPriceSyncResult, String> {
    let mut seen = HashSet::new();
    for p in &prices {
        validate_model_price(p)?;
        if !matches!(p.source.as_str(), "models.dev" | "litellm-sync") || p.source_model_id.trim().is_empty() { return Err("Invalid pricing synchronization source".into()); }
        if !seen.insert(p.model.to_ascii_lowercase()) { return Err(format!("Duplicate model pricing: {}", p.model)); }
    }
    run_db_command(remote, target_revision, move |c| {
        let tx = c.transaction().map_err(db_err("Failed to begin saving model pricing"))?;
        let now = Local::now().timestamp_millis();
        for mut p in prices.iter().cloned() { p.model = p.model.trim().into(); p.updated_at_ms = now; upsert_model_price(&tx, &p)?; }
        tx.commit().map_err(db_err("Failed to commit model pricing"))?;
        bump_model_price_cache();
        Ok(ModelPriceSyncResult { imported: prices.len() })
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_analysis(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<UsageAnalysis, String> {
    run_sourced_query(remote, target_revision, gui_config_state, move |c, cfg, reg| {
        let mut a = load_usage_analysis_with_notes(c, &query, cfg, &HashMap::new())?;
        sources::apply_analysis(&mut a, reg);
        Ok(a)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_events(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<UsageEventPage, String> {
    run_sourced_query(remote, target_revision, gui_config_state, move |c, cfg, reg| {
        let mut ev = load_usage_events_with_notes(c, &query, cfg, &HashMap::new())?;
        sources::apply_events(&mut ev, reg, cfg);
        Ok(ev)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_events_export(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, path: String, contents: String) -> Result<(), String> {
    scoped_usage(remote, target_revision, || async move {
        crate::runtime::async_runtime::spawn_blocking(move || write_usage_events_export(&path, &contents)).await.map_err(|e| format!("Failed to save usage export: {e}"))?
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn repair_usage_cache_records(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32) -> Result<UsageRepairResult, String> {
    scoped_usage(remote, target_revision, || async move { run_usage_task(|| repair_usage_cache_records_at(&usage_root_dir()?)).await }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_storage_settings(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32) -> Result<UsageStorageSettings, String> {
    scoped_usage(remote, target_revision, || async move {
        run_usage_task(|| { let root = usage_root_dir()?; with_usage_database_at(&root, |c| load_usage_storage_settings(c, &root, 0)) }).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_storage_settings(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, app: crate::runtime::AppHandle, max_database_size_mb: u64,
) -> Result<UsageStorageSettings, String> {
    run_storage_mutation(remote, target_revision, app, move |c| { save_usage_database_limit(c, max_database_size_mb)?; enforce_usage_database_limit_with_cooldown(c, false) }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn shrink_usage_database(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, app: crate::runtime::AppHandle, target_database_size_mb: u64,
) -> Result<UsageStorageSettings, String> {
    run_storage_mutation(remote, target_revision, app, move |c| shrink_usage_database_to_mb(c, target_database_size_mb)).await
}

// =============================================================================
// Analysis / Events / Export / Helpers
// =============================================================================

#[cfg(test)]
fn load_usage_analysis(conn: &Connection, query: &UsageQuery, cfg: &GuiConfigFile) -> Result<UsageAnalysis, String> {
    load_usage_analysis_with_notes(conn, query, cfg, &HashMap::new())
}

fn usage_upstream_label(cfg: &GuiConfigFile, provider: &str, source: &str, _auth_index: &str) -> String {
    let t = source.trim();
    if !t.is_empty() && !cfg.api_keys.iter().any(|e| e.key == t) { return usage_source_display(cfg, provider, source); }
    if provider.trim().is_empty() { "Unknown source".into() } else { provider.trim().into() }
}

fn sorted_usage_categories(cats: HashMap<String, UsageCategory>) -> Vec<UsageCategory> {
    let mut list: Vec<_> = cats.into_values().collect();
    list.sort_by(|l, r| r.tokens.cmp(&l.tokens).then_with(|| r.requests.cmp(&l.requests)).then_with(|| l.key.cmp(&r.key)));
    list
}

#[cfg(test)]
fn load_source_categories(conn: &Connection, query: &UsageQuery, cfg: &GuiConfigFile) -> Result<Vec<UsageCategory>, String> {
    let mut cats = load_simple_categories(conn, query, "source", "Unknown source")?;
    for c in &mut cats { c.label = usage_source_display(cfg, "", &c.key); }
    Ok(cats)
}

#[cfg(test)]
fn load_simple_categories(conn: &Connection, query: &UsageQuery, col: &str, fallback: &str) -> Result<Vec<UsageCategory>, String> {
    let f = build_usage_filter(query);
    let sql = format!("SELECT COALESCE(NULLIF(TRIM({col}), ''), ?), COUNT(*), COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0), COALESCE(SUM(total_tokens), 0) FROM usage_events{} GROUP BY 1 ORDER BY 4 DESC, 2 DESC", f.clause);
    let mut vals = Vec::with_capacity(f.params.len() + 1);
    vals.push(SqlValue::Text(fallback.into())); vals.extend(f.params);
    query_vec(conn, &sql, params_from_iter(vals.iter()), "Failed to read SQLite usage analytics", |r| {
        let key: String = r.get(0)?;
        Ok(UsageCategory { label: key.clone(), key, requests: from_sql_i64(r.get(1)?), failures: from_sql_i64(r.get(2)?), tokens: from_sql_i64(r.get(3)?) })
    })
}

#[cfg(test)]
fn load_api_key_categories(conn: &Connection, query: &UsageQuery) -> Result<Vec<UsageCategory>, String> {
    let f = build_usage_filter(query);
    let sql = format!("SELECT COALESCE(NULLIF(TRIM(api_key_hash), ''), 'Unrecorded key'), MAX(TRIM(api_key_remark)), MAX(TRIM(api_key_display)), COUNT(*), COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0), COALESCE(SUM(total_tokens), 0) FROM usage_events{} GROUP BY 1 ORDER BY 6 DESC, 4 DESC", f.clause);
    query_vec(conn, &sql, params_from_iter(f.params.iter()), "Failed to read SQLite API Key usage analytics", |r| {
        Ok(UsageCategory { key: r.get(0)?, label: api_key_category_label(r.get(1)?, r.get(2)?), requests: from_sql_i64(r.get(3)?), failures: from_sql_i64(r.get(4)?), tokens: from_sql_i64(r.get(5)?) })
    })
}

fn write_usage_events_export(path: &str, contents: &str) -> Result<(), String> {
    let p = validated_usage_export_path(path)?;
    write_usage_export_atomically(&p, contents.as_bytes())
        .map_err(|e| format!("Failed to write usage export {}: {e}", p.display()))
}

fn usage_export_target(path: &Path) -> std::io::Result<PathBuf> {
    let mut target = path.to_path_buf();
    for _ in 0..=40 {
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let link = fs::read_link(&target)?;
                target = if link.is_absolute() { link } else { target.parent().unwrap_or(Path::new(".")).join(link) };
            }
            Ok(_) => return Ok(target),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(target),
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::other("Too many symbolic links in usage export path"))
}

fn write_usage_export_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);

    let target = usage_export_target(path)?;
    let permissions = match fs::metadata(&target) {
        Ok(metadata) => {
            // Retain the direct writer's permission check without truncating it.
            fs::OpenOptions::new().write(true).open(&target)?;
            Some(metadata.permissions())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let directory = target.parent().unwrap_or(Path::new("."));
    let temporary = directory.join(format!(
        ".usage-export-{}-{}-{}.tmp", std::process::id(), unique_file_stamp(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    let result = (|| {
        if let Some(permissions) = permissions { file.set_permissions(permissions)?; }
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        ecpa_runtime::replace_file_atomically(&temporary, &target)
    })();
    if result.is_err() { let _ = fs::remove_file(&temporary); }
    result
}

fn validated_usage_export_path(path: &str) -> Result<PathBuf, String> {
    let t = path.trim();
    if t.is_empty() || t.contains('\0') { return Err("Usage export path is invalid".into()); }
    let p = PathBuf::from(t);
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) { return Err("Usage export path must be an absolute file path".into()); }
    if p.file_name().is_none_or(|n| n.is_empty()) { return Err("Usage export path must include a file name".into()); }
    if p.is_dir() { return Err("Usage export path is a directory".into()); }
    let parent = p.parent().filter(|d| !d.as_os_str().is_empty()).ok_or("Usage export path has no directory")?;
    if !parent.is_dir() { return Err(format!("Usage export directory does not exist: {}", parent.display())); }
    Ok(p)
}

fn load_usage_events_with_notes(conn: &Connection, query: &UsageQuery, config: &GuiConfigFile, _notes: &HashMap<String, String>) -> Result<UsageEventPage, String> {
    let f = build_usage_filter(query);
    let total = count_usage_events_for_query(conn, query, &f)?;
    let page_size = query.page_size.unwrap_or(50).clamp(1, 5_000);
    let total_pages = total.div_ceil(page_size).max(1);
    let page = query.page.unwrap_or(1).clamp(1, total_pages);
    let offset = (page - 1).saturating_mul(page_size);
    let sql = format!(
        "SELECT event_key, timestamp, latency_ms, ttft_ms, source, auth_index, failed, provider, model, alias, reasoning_effort, service_tier, response_service_tier, executor_type, endpoint, auth_type, api_key_hash, api_key_display, api_key_remark, request_id, api_group_key, client_ip, x_forwarded_for, user_agent, generate, cached_tokens, collector_source, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, canceled, failure_status, failure_body, id, response_model, session_id, parent_session_id FROM usage_events{} ORDER BY timestamp_ms DESC, id DESC LIMIT ? OFFSET ?",
        f.clause
    );
    let mut vals = f.params;
    vals.extend([SqlValue::Integer(page_size as i64), SqlValue::Integer(offset.min(i64::MAX as usize) as i64)]);
    let mut items = query_vec(conn, &sql, params_from_iter(vals.iter()), "Failed to read SQLite usage events", usage_record_from_row)?;
    let (prices, current_keys) = (load_model_price_index(conn)?, usage_api_key_labels(config));
    let configured: HashSet<&str> = config.api_keys.iter().map(|e| e.key.as_str()).collect();
    let mut hashes = HashMap::<String, String>::new();
    for item in &mut items {
        if let Some((r, d)) = current_keys.get(&item.api_key_hash) { item.api_key_remark = r.clone(); item.api_key_display = d.clone(); }
        let ts = item.source.trim();
        let is_client = configured.contains(ts) || (!ts.is_empty() && !item.api_key_hash.is_empty() && hashes.entry(ts.into()).or_insert_with(|| hash_text(ts)).as_str() == item.api_key_hash);
        item.source_display = if item.auth_index.trim().is_empty() && !ts.is_empty() && !is_client {
            usage_source_display(config, &item.provider, &item.source)
        } else {
            usage_upstream_label(config, &item.provider, if is_client { "" } else { &item.source }, &item.auth_index)
        };
        item.cost = usage_record_cost_indexed(item, &prices);
    }
    Ok(UsageEventPage { items, total, page, page_size, total_pages })
}

fn usage_record_from_row(r: &Row<'_>) -> rusqlite::Result<UsageRecord> {
    Ok(UsageRecord {
        id: r.get(0)?, row_id: Some(r.get::<_, i64>(36)?.to_string()), timestamp: r.get(1)?,
        latency_ms: from_sql_i64(r.get(2)?), ttft_ms: r.get::<_, Option<i64>>(3)?.map(from_sql_i64),
        source: r.get(4)?, source_display: String::new(), auth_index: r.get(5)?,
        failed: r.get::<_, i64>(6)? != 0, canceled: r.get::<_, i64>(33)? != 0,
        failure_status: r.get::<_, i64>(34)?.clamp(0, u16::MAX as i64) as u16, failure_body: r.get(35)?,
        provider: r.get(7)?, api_group_key: r.get(20)?, model: r.get(8)?, response_model: r.get(37)?,
        cost: None, alias: r.get(9)?, client_ip: r.get(21)?, x_forwarded_for: r.get(22)?, user_agent: r.get(23)?,
        reasoning_effort: r.get(10)?, service_tier: r.get(11)?, response_service_tier: r.get(12)?,
        executor_type: r.get(13)?, endpoint: r.get(14)?, auth_type: r.get(15)?,
        api_key_hash: r.get(16)?, api_key_display: r.get(17)?, api_key_remark: r.get(18)?, request_id: r.get(19)?,
        session_id: r.get(38)?, parent_session_id: r.get(39)?,
        generate: r.get::<_, i64>(24)? != 0, cached_tokens: from_sql_i64(r.get(25)?), collector_source: r.get(26)?,
        tokens: UsageTokenStats {
            input_tokens: from_sql_i64(r.get(27)?), output_tokens: from_sql_i64(r.get(28)?), reasoning_tokens: from_sql_i64(r.get(29)?),
            cache_read_tokens: from_sql_i64(r.get(30)?), cache_creation_tokens: from_sql_i64(r.get(31)?), total_tokens: from_sql_i64(r.get(32)?),
        },
    })
}

fn total_usage_records() -> Result<u64, String> {
    with_usage_database(|c| c.query_row("SELECT COUNT(*) FROM usage_events", [], |r| r.get::<_, i64>(0)).map(from_sql_i64).map_err(db_err("Failed to count total SQLite usage records")))
}
fn query_window_minutes(query: &UsageQuery, first: Option<i64>, last: Option<i64>) -> f64 {
    let start = query.start.as_deref().and_then(parse_timestamp_millis).or(first).unwrap_or(0);
    let end = query.end.as_deref().and_then(parse_timestamp_millis).or(last).unwrap_or(start);
    ((end.saturating_sub(start)) as f64 / 60_000.0).max(1.0)
}
pub(crate) fn usage_root_dir() -> Result<PathBuf, String> { Ok(database_root(core_base_dir()?.join(USAGE_DIR_NAME), usage_target().as_ref())) }
pub fn database_root(root: PathBuf, target: Option<&crate::remote_cpa::Target>) -> PathBuf { match target { Some(t) => root.join("instances").join(t.usage_id()), None => root } }
pub fn usage_database_path() -> Result<PathBuf, String> { Ok(usage_root_dir()?.join(USAGE_DATABASE_FILE)) }

fn record_time_fields(r: &UsageRecord) -> (i64, String) {
    let parsed = DateTime::parse_from_rfc3339(&r.timestamp).ok();
    let millis = parsed.map_or(0, |t| t.timestamp_millis());
    let local = parsed.map(|t| t.with_timezone(&Local)).unwrap_or_else(Local::now);
    (millis, local.format("%Y-%m-%d-%H").to_string())
}
fn parse_timestamp_millis(v: &str) -> Option<i64> { DateTime::parse_from_rfc3339(v).ok().map(|t| t.timestamp_millis()) }
fn to_sql_i64(v: u64) -> i64 { v.min(i64::MAX as u64) as i64 }
fn from_sql_i64(v: i64) -> u64 { v.max(0) as u64 }
fn unique_file_stamp() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) }

fn string_field(o: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    o.get(key).and_then(|v| match v { Value::String(s) => Some(s.trim().into()), Value::Number(n) => Some(n.to_string()), _ => None }).filter(|s: &String| !s.is_empty())
}
fn first_string(o: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> { keys.iter().find_map(|k| string_field(o, k)) }
fn u64_field(o: &serde_json::Map<String, Value>, key: &str) -> u64 { optional_u64_field(o, key).unwrap_or(0) }
fn optional_u64_field(o: &serde_json::Map<String, Value>, key: &str) -> Option<u64> {
    o.get(key).and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)).or_else(|| v.as_str().and_then(|s| s.parse().ok())))
}

fn parse_token_breakdown(o: &serde_json::Map<String, Value>, tok: Option<&serde_json::Map<String, Value>>, cr_present: bool) -> Option<TokenBreakdownValues> {
    let bd = o.get("token_breakdown")?.as_object()?;
    if bd.get("schema_version").and_then(Value::as_u64) != Some(2) { return None; }
    let quality = TokenQuality::parse(bd.get("quality").and_then(Value::as_str));
    if quality == TokenQuality::Unknown { return None; }
    let (input, output) = (bd.get("input")?.as_object()?, bd.get("output")?.as_object()?);
    let f = |m: &serde_json::Map<String, Value>, k: &str| m.get(k)?.as_u64();
    let p = TokenBreakdownValues {
        input_total: f(input, "total_tokens")?, uncached: f(input, "uncached_tokens")?, cache_read: f(input, "cache_read_tokens")?, cache_write: f(input, "cache_write_tokens")?,
        output_total: f(output, "total_tokens")?, non_reasoning: f(output, "non_reasoning_tokens")?, reasoning: f(output, "reasoning_tokens")?,
        total: f(bd, "total_tokens")?, unclassified: f(bd, "unclassified_tokens")?, quality,
    };
    let (ri, ro, rr, rcr, rcw, rt) = (token_u64(tok, "input_tokens"), token_u64(tok, "output_tokens"), token_u64(tok, "reasoning_tokens"), token_u64(tok, "cache_read_tokens"), token_u64(tok, "cache_creation_tokens"), token_u64(tok, "total_tokens"));
    ((rt == 0 || rt == p.total) && (ri == p.input_total || ri == p.uncached) && (ro == p.output_total || ro == p.non_reasoning)
        && rr == p.reasoning && (!(cr_present || rcr != 0) || rcr == p.cache_read) && rcw == p.cache_write).then_some(p)
}

fn token_u64(o: Option<&serde_json::Map<String, Value>>, key: &str) -> u64 { o.map(|m| u64_field(m, key)).unwrap_or(0) }
fn token_was_negative(o: Option<&serde_json::Map<String, Value>>, key: &str) -> bool {
    o.and_then(|m| m.get(key)).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).is_some_and(|v| v < 0)
}
fn hash_text(v: &str) -> String { if v.is_empty() { String::new() } else { format!("{:x}", Sha256::digest(v.as_bytes())) } }

fn mask_api_key(v: &str) -> String {
    let v = v.trim();
    if v.is_empty() { return String::new(); }
    let n = v.chars().count();
    if n <= 8 { format!("{}••••", v.chars().take(2).collect::<String>()) }
    else { format!("{}••••{}", v.chars().take(4).collect::<String>(), v.chars().skip(n - 4).collect::<String>()) }
}
fn usage_api_key_labels(cfg: &GuiConfigFile) -> HashMap<String, (String, String)> {
    cfg.api_keys.iter().map(|e| (hash_text(&e.key), (e.remark.trim().into(), mask_api_key(&e.key)))).collect()
}
fn api_key_category_label(remark: String, display: String) -> String {
    if !remark.is_empty() { remark } else if !display.is_empty() { mask_api_key(&display) } else { "Unrecorded key".into() }
}
fn usage_source_display(cfg: &GuiConfigFile, provider: &str, source: &str) -> String {
    let s = source.trim();
    if s.is_empty() { return "Unknown source".into(); }
    if let Some(r) = cfg.api_access_remark_for_source(provider, s) { return r.into(); }
    let secret = !s.contains('@') && !s.chars().any(char::is_whitespace) && (s.starts_with("sk-") || s.starts_with("AIza") || s.starts_with("key-") || s.chars().count() >= 48);
    if secret { mask_api_key(s) } else { s.into() }
}

#[cfg(test)]
mod tests;
