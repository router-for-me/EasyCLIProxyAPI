mod client_agent;
mod pricing;
mod resp;
mod rollups;
mod sources;
mod token;

#[cfg(target_os = "macos")]
use super::executable_dir;
#[cfg(test)]
use super::VersionDownloadSource;
use super::{
    apply_configured_proxy, core_base_dir, current_core_status, format_management_request_error,
    management_authorization, management_endpoint, management_http_client, CoreProcessState,
    GuiConfigFile, GuiConfigState,
};
use chrono::{DateTime, Local};
use rusqlite::{
    params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension, Row,
    Transaction,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    future::Future,
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

pub use self::pricing::{
    canonical_model_tail, ensure_model_capabilities_catalog, find_model_capabilities,
    load_agent_usage_prices, load_model_capabilities_snapshot, normalized_model_tail,
    resolve_agent_usage_price, ModelCapabilities, ModelPrice,
};
use self::{
    pricing::*,
    resp::{pull_usage_queue, UsageSubscription},
    rollups::*,
    token::{
        normalize as normalize_keeper_tokens, ClampedTokenFields, TokenBreakdownValues,
        TokenQuality, TokenValues as KeeperTokenValues,
    },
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
const USAGE_DATABASE_SCHEMA_VERSION: i64 = 8;
const MAX_USAGE_FAILURE_BODY_CHARS: usize = 2_000;
const USAGE_QUEUE_BATCH_SIZE: usize = 10_000;
const USAGE_INBOX_PROCESS_LIMIT: usize = 500;
const USAGE_INBOX_MAX_ATTEMPTS: i64 = 5;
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
const USAGE_DISPLAY_MODEL_SQL: &str =
    "COALESCE(NULLIF(TRIM(alias), ''), NULLIF(TRIM(model), ''), 'unknown')";
const USAGE_UPSTREAM_SQL: &str =
    "CASE WHEN TRIM(auth_index) != '' THEN 'auth:' || TRIM(auth_index) ELSE 'provider:' || TRIM(provider) END";

static COLLECTOR_SLOT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static USAGE_QUERY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
static USAGE_PHYSICAL_VACUUM_COOLDOWNS: LazyLock<Mutex<HashMap<PathBuf, (Instant, u64)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(test)]
static USAGE_FULL_VACUUM_COUNTS: LazyLock<Mutex<HashMap<PathBuf, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(test)]
static USAGE_INCREMENTAL_VACUUM_COUNTS: LazyLock<Mutex<HashMap<PathBuf, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(unix)]
type FileIdentity = Option<(u64, u64)>;
#[cfg(not(unix))]
type FileIdentity = Option<u64>;

fn db_file_identity(path: &Path) -> FileIdentity {
    let meta = fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        Some(meta.len())
    }
}

struct PooledConnection {
    connection: Connection,
    identity: FileIdentity,
}

static USAGE_DB_POOL: LazyLock<Mutex<HashMap<PathBuf, Vec<PooledConnection>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn evict_usage_database_pool(root: &Path) {
    if let Ok(mut pool) = USAGE_DB_POOL.lock() {
        pool.remove(root);
    }
}

pub fn with_usage_database_at<T>(
    root: &Path,
    f: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<T, String> {
    let db_path = root.join(USAGE_DATABASE_FILE);
    let current_id = db_file_identity(&db_path);
    let mut pooled = USAGE_DB_POOL.lock().ok().and_then(|mut pool| {
        let entries = pool.get_mut(root)?;
        while let Some(entry) = entries.pop() {
            if entry.identity.is_some() && entry.identity == current_id {
                return Some(entry);
            }
        }
        None
    });
    let mut connection = match pooled.take() {
        Some(entry) => entry.connection,
        None => open_usage_database_at(root)?,
    };
    let result = f(&mut connection);
    let post_id = db_file_identity(&db_path);
    if post_id.is_some() && connection.is_autocommit() {
        if let Ok(mut pool) = USAGE_DB_POOL.lock() {
            if pool.len() >= 8 && !pool.contains_key(root) {
                pool.clear();
            }
            let entries = pool.entry(root.to_path_buf()).or_default();
            if entries.len() < 4 {
                entries.push(PooledConnection { connection, identity: post_id });
            }
        }
    }
    result
}

pub(crate) fn with_usage_database<T>(
    f: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<T, String> {
    with_usage_database_at(&usage_root_dir()?, f)
}

fn emit_usage_updated(app: &crate::runtime::AppHandle, collected_at: String) {
    if app.host().is_ui_active() {
        let _ = app.emit_to("main", USAGE_UPDATED_EVENT, collected_at);
    }
}

fn usage_target() -> Option<crate::remote_cpa::Target> {
    USAGE_TARGET.try_with(Clone::clone).ok().flatten()
}

async fn scoped_usage<T, F, Fut>(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    f: F,
) -> Result<T, String>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, f()).await
}

async fn run_usage_task<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let target = usage_target();
    let permit = USAGE_QUERY_SLOTS.acquire().await.map_err(|e| e.to_string())?;
    crate::runtime::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        USAGE_TARGET.sync_scope(target, || {
            if usage_target().is_some() {
                initialize_usage_storage()?;
            }
            task()
        })
    })
    .await
    .map_err(|e| format!("Usage records background task failed: {e}"))?
}

fn db_err(context: &str) -> impl FnOnce(rusqlite::Error) -> String + '_ {
    move |error| format!("{context}: {error}")
}

fn query_vec<T, P: rusqlite::Params>(
    connection: &Connection,
    sql: &str,
    params: P,
    context: &str,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, String> {
    let mut stmt = connection.prepare_cached(sql).map_err(db_err(context))?;
    let rows = stmt.query_map(params, map).map_err(db_err(context))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err(context))
}

fn get_metadata(connection: &Connection, key: &str, context: &str) -> Result<Option<String>, String> {
    connection
        .query_row("SELECT value FROM usage_metadata WHERE key = ?1", params![key], |r| r.get(0))
        .optional()
        .map_err(db_err(context))
}

fn set_metadata(connection: &Connection, key: &str, value: &str, context: &str) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO usage_metadata (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map(|_| ())
        .map_err(db_err(context))
}

pub struct UsageCollectorState {
    inner: Mutex<UsageCollectorInner>,
}

struct UsageCollectorInner {
    token: Option<CancellationToken>,
    statuses: HashMap<Option<String>, UsageCollectorStatus>,
}

impl Default for UsageCollectorState {
    fn default() -> Self {
        Self {
            inner: Mutex::new(UsageCollectorInner { token: None, statuses: HashMap::new() }),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UsageDatabaseLayout {
    Empty,
    LegacyV2,
    CurrentV3,
}

#[derive(Debug)]
struct UsageInboxRow {
    id: i64,
    source: String,
    raw_message: String,
    attempt_count: i64,
}

#[derive(Clone, Copy, Default)]
struct UsagePersistOutcome {
    inserted: usize,
    deleted: u64,
}

impl UsagePersistOutcome {
    fn add(&mut self, other: Self) {
        self.inserted = self.inserted.saturating_add(other.inserted);
        self.deleted = self.deleted.saturating_add(other.deleted);
    }
}

#[derive(Debug, Eq, PartialEq)]
struct UsageMigrationSnapshot {
    records: i64,
    input_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    total_tokens: i64,
    successes: i64,
    failures: i64,
    first_timestamp: Option<String>,
    last_timestamp: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageCollectorStatus {
    state: String,
    message: String,
    last_collected_at: Option<String>,
    total_records: u64,
}

impl UsageCollectorStatus {
    fn waiting() -> Self {
        Self {
            state: "waiting-core".to_string(),
            message: "Waiting for kernel startup".to_string(),
            last_collected_at: None,
            total_records: 0,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct UsageTokenStats {
    #[serde(default)] input_tokens: u64,
    #[serde(default)] output_tokens: u64,
    #[serde(default)] reasoning_tokens: u64,
    #[serde(default)] cache_read_tokens: u64,
    #[serde(default)] cache_creation_tokens: u64,
    #[serde(default)] total_tokens: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct UsageRecord {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] row_id: Option<String>,
    timestamp: String,
    #[serde(default)] latency_ms: u64,
    #[serde(default)] ttft_ms: Option<u64>,
    #[serde(default)] source: String,
    #[serde(default)] source_display: String,
    #[serde(default)] auth_index: String,
    #[serde(default)] failed: bool,
    #[serde(default)] canceled: bool,
    #[serde(default)] failure_status: u16,
    #[serde(default)] failure_body: String,
    #[serde(default)] provider: String,
    #[serde(default, skip_serializing)] api_group_key: String,
    #[serde(default)] model: String,
    #[serde(default, alias = "responseModel")] response_model: String,
    #[serde(default, skip_deserializing)] cost: Option<UsageRecordCost>,
    #[serde(default)] alias: String,
    #[serde(default, skip_serializing)] client_ip: Option<String>,
    #[serde(default, skip_serializing)] x_forwarded_for: Option<String>,
    #[serde(
        default,
        rename(serialize = "client_agent"),
        alias = "client_agent",
        skip_serializing_if = "Option::is_none",
        serialize_with = "client_agent::serialize",
        deserialize_with = "client_agent::deserialize"
    )]
    user_agent: Option<String>,
    #[serde(default)] reasoning_effort: String,
    #[serde(default)] service_tier: String,
    #[serde(default)] response_service_tier: String,
    #[serde(default)] executor_type: String,
    #[serde(default)] endpoint: String,
    #[serde(default)] auth_type: String,
    #[serde(default)] api_key_hash: String,
    #[serde(default)] api_key_display: String,
    #[serde(default)] api_key_remark: String,
    #[serde(default)] request_id: String,
    #[serde(default = "default_usage_generate", skip_serializing)] generate: bool,
    #[serde(default, skip_serializing)] cached_tokens: u64,
    #[serde(default, skip_serializing)] collector_source: String,
    #[serde(default)] tokens: UsageTokenStats,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyUsageRecordsFile {
    schema_version: u8,
    records: Vec<UsageRecord>,
}

#[derive(Clone, Default, Deserialize)]
pub(crate) struct UsageQuery {
    #[serde(default)] speed_mode: Option<String>,
    #[serde(default)] start: Option<String>,
    #[serde(default)] end: Option<String>,
    #[serde(default)] model: Option<String>,
    #[serde(default)] provider: Option<String>,
    #[serde(default)] source: Option<String>,
    #[serde(default)] upstream: Option<String>,
    #[serde(default)] api_key_hash: Option<String>,
    #[serde(default)] failed: Option<bool>,
    #[serde(default)] canceled: Option<bool>,
    #[serde(default)] page: Option<usize>,
    #[serde(default)] page_size: Option<usize>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageOverview {
    total_requests: u64,
    success_count: u64,
    failure_count: u64,
    canceled_count: u64,
    success_rate: f64,
    input_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    cache_read_tokens: u64,
    cache_creation_tokens: u64,
    total_tokens: u64,
    rpm: f64,
    tpm: f64,
    tps: f64,
    tps_sample_count: u64,
    average_latency_ms: f64,
    cache_hit_rate: f64,
    estimated_cost: f64,
    priced_requests: u64,
    timeline: Vec<UsageTimelinePoint>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageRepairResult {
    scanned: u64,
    repaired: u64,
    deleted: u64,
    backup_path: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageStorageSettings {
    max_database_size_mb: u64,
    database_size_bytes: u64,
    total_records: u64,
    deleted_records: u64,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageTimelineModel {
    key: String,
    label: String,
    tokens: u64,
    requests: u64,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageTimelinePoint {
    hour: String,
    requests: u64,
    success: u64,
    failure: u64,
    canceled: u64,
    tokens: u64,
    models: Vec<UsageTimelineModel>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageAnalysis {
    models: Vec<UsageCategory>,
    providers: Vec<UsageCategory>,
    sources: Vec<UsageCategory>,
    api_keys: Vec<UsageCategory>,
    upstreams: Vec<UsageUpstream>,
}

#[derive(Serialize)]
struct UsageUpstream {
    #[serde(flatten)] category: UsageCategory,
    provider: String,
    #[serde(rename = "isDefault")] is_default: bool,
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageCategory {
    key: String,
    label: String,
    requests: u64,
    failures: u64,
    tokens: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageEventPage {
    items: Vec<UsageRecord>,
    total: usize,
    page: usize,
    page_size: usize,
    total_pages: usize,
}

struct UsageSqlFilter {
    clause: String,
    params: Vec<SqlValue>,
}

impl UsageCollectorState {
    fn key() -> Option<String> {
        usage_target().map(|t| t.usage_id())
    }

    fn start(&self) -> Option<CancellationToken> {
        let mut inner = self.inner.lock().ok()?;
        if inner.token.is_some() {
            return None;
        }
        let token = CancellationToken::new();
        inner.token = Some(token.clone());
        Some(token)
    }

    fn stop(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(token) = inner.token.take() {
                token.cancel();
            }
        }
    }

    fn set_status(&self, status: UsageCollectorStatus) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.statuses.insert(Self::key(), status);
        }
    }

    fn set_total_records(&self, total_records: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.statuses.entry(Self::key()).or_insert_with(UsageCollectorStatus::waiting).total_records =
                total_records;
        }
    }

    fn apply_record_changes(&self, inserted: usize, deleted: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            let s = inner.statuses.entry(Self::key()).or_insert_with(UsageCollectorStatus::waiting);
            s.total_records = s.total_records.saturating_add(inserted as u64).saturating_sub(deleted);
        }
    }

    fn status(&self) -> Result<UsageCollectorStatus, String> {
        self.inner
            .lock()
            .map(|inner| inner.statuses.get(&Self::key()).cloned().unwrap_or_else(UsageCollectorStatus::waiting))
            .map_err(|_| "Usage collection status lock is poisoned".to_string())
    }
}

pub(crate) fn initialize_usage_storage() -> Result<(), String> {
    let root = usage_root_dir()?;
    static READY: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
    let mut ready = READY.lock().map_err(|_| "Usage initialization lock unavailable")?;
    if ready.contains(&root) && root.join(USAGE_DATABASE_FILE).is_file() {
        return Ok(());
    }
    if usage_target().is_none() {
        migrate_legacy_usage_storage(&root)?;
    }
    initialize_usage_storage_at(&root)?;
    ready.insert(root);
    Ok(())
}

#[cfg(target_os = "macos")]
fn migrate_legacy_usage_storage(target: &Path) -> Result<(), String> {
    migrate_usage_storage_directory(&executable_dir()?.join(USAGE_DIR_NAME), target)
}

#[cfg(not(target_os = "macos"))]
fn migrate_legacy_usage_storage(_target: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn migrate_usage_storage_directory(source: &Path, target: &Path) -> Result<(), String> {
    if source == target || !source.is_dir() || target.exists() {
        return Ok(());
    }
    let parent = target.parent().ok_or_else(|| "Usage records target directory has no parent directory".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed to create usage records migration target directory: {e}"))?;
    if fs::rename(source, target).is_ok() {
        return Ok(());
    }
    if let Err(error) = copy_usage_storage_directory(source, target) {
        let _ = fs::remove_dir_all(target);
        return Err(format!("Failed to migrate legacy usage records: {error}"));
    }
    if let Err(error) = fs::remove_dir_all(source) {
        eprintln!("Legacy usage records were copied, but the original directory could not be cleaned up {}: {error}", source.display());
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
        if ft.is_dir() {
            copy_usage_storage_directory(&entry.path(), &dest)?;
        } else if ft.is_file() {
            fs::copy(entry.path(), &dest).map_err(|e| format!("Failed to copy legacy usage records: {e}"))?;
        } else {
            return Err(format!("Legacy usage records contain an unsupported file type: {}", entry.path().display()));
        }
    }
    Ok(())
}

pub fn initialize_usage_storage_at(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| format!("Failed to create usage records directory: {e}"))?;
    evict_usage_database_pool(root);
    let mut connection = open_usage_database_at(root)?;
    if usage_database_page_count(&connection)? == 0 {
        connection.pragma_update(None, "auto_vacuum", "INCREMENTAL").map_err(db_err("Failed to enable SQLite incremental auto_vacuum"))?;
    }
    connection.pragma_update(None, "journal_mode", "WAL").map_err(db_err("Failed to enable SQLite WAL"))?;
    migrate_usage_database(&mut connection, root)?;
    migrate_legacy_json_storage(&mut connection, root)?;
    cleanup_usage_inbox(&connection, Local::now())?;
    enforce_usage_database_limit(&mut connection).map(|_| ())
}

fn repair_usage_cache_records_at(root: &Path) -> Result<UsageRepairResult, String> {
    evict_usage_database_pool(root);
    let mut connection = open_usage_database_at(root)?;
    let candidate_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_events WHERE lower(trim(model)) = 'unknown' \
             OR (input_tokens > 0 AND cache_read_tokens + cache_creation_tokens > input_tokens \
                 AND (lower(executor_type) = 'claudeexecutor' OR lower(provider) = 'claude' OR lower(provider) LIKE '%anthropic%'))",
            [],
            |r| r.get(0),
        )
        .map_err(db_err("Failed to check historical usage records for invalid rows"))?;
    if candidate_count <= 0 {
        return Ok(UsageRepairResult::default());
    }
    let backup_dir = root.join(USAGE_BACKUP_DIR_NAME);
    fs::create_dir_all(&backup_dir).map_err(|e| format!("Failed to create Claude usage record migration backup directory: {e}"))?;
    let backup_str = backup_dir.join(format!("usage-before-history-repair-v2-{}.db", unique_file_stamp())).to_string_lossy().into_owned();
    connection.execute("VACUUM INTO ?1", params![backup_str]).map_err(db_err("Failed to back up Claude usage records"))?;

    let tx = connection.transaction().map_err(db_err("Failed to begin Claude usage record migration transaction"))?;
    let migrated = tx
        .execute(
            "UPDATE usage_events SET input_tokens = input_tokens + cache_read_tokens + cache_creation_tokens, \
             total_tokens = CASE WHEN total_tokens = 0 OR total_tokens = input_tokens + output_tokens \
                 THEN input_tokens + cache_read_tokens + cache_creation_tokens + output_tokens ELSE total_tokens END, \
             cached_tokens = MAX(cached_tokens, cache_read_tokens + cache_creation_tokens) \
             WHERE input_tokens > 0 AND cache_read_tokens + cache_creation_tokens > input_tokens AND lower(trim(model)) <> 'unknown' \
               AND (lower(executor_type) = 'claudeexecutor' OR lower(provider) = 'claude' OR lower(provider) LIKE '%anthropic%')",
            [],
        )
        .map_err(db_err("Failed to migrate Claude usage records"))?;
    let deleted = tx
        .execute("DELETE FROM usage_events WHERE lower(trim(model)) = 'unknown'", [])
        .map_err(db_err("Failed to delete historical unknown records"))?;
    tx.commit().map_err(db_err("Failed to commit Claude usage record migration"))?;
    Ok(UsageRepairResult {
        scanned: candidate_count.max(0) as u64,
        repaired: migrated as u64,
        deleted: deleted as u64,
        backup_path: Some(backup_str),
    })
}

fn migrate_usage_database(connection: &mut Connection, root: &Path) -> Result<(), String> {
    match detect_usage_database_layout(connection)? {
        UsageDatabaseLayout::Empty => initialize_usage_schema(connection),
        UsageDatabaseLayout::CurrentV3 => {
            initialize_usage_schema(connection)?;
            migrate_usage_event_key_uniqueness(connection)
        }
        UsageDatabaseLayout::LegacyV2 => {
            let backup_path = create_usage_migration_backup(connection, root)?;
            if let Err(error) = migrate_legacy_v2_usage_schema(connection) {
                return Err(format!("Failed to migrate legacy usage records database; backup retained at {}: {error}", backup_path.display()));
            }
            initialize_usage_schema(connection)
        }
    }
}

fn detect_usage_database_layout(connection: &Connection) -> Result<UsageDatabaseLayout, String> {
    if !usage_table_exists(connection, "usage_events")? {
        return Ok(UsageDatabaseLayout::Empty);
    }
    let columns = usage_table_columns(connection, "usage_events")?;
    const LEGACY_COLS: &[&str] = &["event_key", "timestamp_ms", "local_hour", "api_key_hash", "api_key_display", "api_key_remark"];
    if !LEGACY_COLS.iter().all(|c| columns.contains(*c)) {
        return Err("Unrecognized usage records database schema; automatic migration refused".to_string());
    }
    const KEEPER_COLS: &[&str] = &["api_group_key", "model_alias", "client_ip", "x_forwarded_for", "user_agent", "generate", "cached_tokens", "collector_source"];
    let keeper_count = KEEPER_COLS.iter().filter(|c| columns.contains(**c)).count();
    if keeper_count == 0 && !usage_table_exists(connection, "usage_inbox")? {
        return Ok(UsageDatabaseLayout::LegacyV2);
    }
    if keeper_count == KEEPER_COLS.len()
        && usage_table_exists(connection, "usage_inbox")?
        && usage_table_exists(connection, "usage_aggregation_checkpoints")?
    {
        return Ok(UsageDatabaseLayout::CurrentV3);
    }
    Err("Incomplete usage records database migration detected; further modifications refused".to_string())
}

fn usage_table_exists(connection: &Connection, table: &str) -> Result<bool, String> {
    connection
        .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", params![table], |r| r.get::<_, i64>(0))
        .map(|exists| exists != 0)
        .map_err(|e| format!("Failed to inspect SQLite table {table}: {e}"))
}

fn usage_table_columns(connection: &Connection, table: &str) -> Result<HashSet<String>, String> {
    Ok(query_vec(connection, "SELECT name FROM pragma_table_info(?1)", params![table], &format!("Failed to read SQLite table schema {table}"), |r| r.get(0))?
        .into_iter()
        .collect())
}

fn migrate_usage_event_key_uniqueness(connection: &mut Connection) -> Result<(), String> {
    if get_metadata(connection, USAGE_EVENT_KEY_MIGRATION_KEY, "read usage event key migration state failed")?.is_some() {
        return Ok(());
    }
    let tx = connection.transaction().map_err(db_err("begin usage event key migration failed"))?;
    ensure_usage_event_key_non_unique_in_transaction(&tx)?;
    set_metadata(&tx, USAGE_EVENT_KEY_MIGRATION_KEY, &Local::now().to_rfc3339(), "record usage event key migration state failed")?;
    tx.commit().map_err(db_err("commit usage event key migration failed"))
}

fn ensure_usage_event_key_non_unique_in_transaction(connection: &Connection) -> Result<(), String> {
    if !usage_table_exists(connection, "usage_events")? {
        return Ok(());
    }
    let unique_indexes = usage_event_key_unique_indexes(connection)?;
    if unique_indexes.is_empty() {
        return create_usage_event_key_index(connection);
    }
    if unique_indexes.iter().all(|(_, is_auto)| !is_auto) {
        for (name, _) in unique_indexes {
            connection
                .execute(&format!("DROP INDEX IF EXISTS {}", quote_sqlite_identifier(&name)), [])
                .map_err(|e| format!("drop unique usage event key index {name} failed: {e}"))?;
        }
        return create_usage_event_key_index(connection);
    }
    rebuild_usage_events_without_event_key_unique(connection, &unique_indexes)
}

fn usage_event_key_unique_indexes(connection: &Connection) -> Result<Vec<(String, bool)>, String> {
    let names = query_vec(
        connection,
        "SELECT name FROM pragma_index_list(?1) WHERE \"unique\" != 0 ORDER BY seq",
        params!["usage_events"],
        "query usage event key indexes failed",
        |r| r.get::<_, String>(0),
    )?;
    let mut matches = Vec::new();
    for name in names {
        let cols = query_vec(
            connection,
            "SELECT name FROM pragma_index_info(?1) ORDER BY seqno",
            params![name.as_str()],
            "query usage event key index columns failed",
            |r| r.get::<_, String>(0),
        )?;
        if cols.len() == 1 && cols[0] == "event_key" {
            let is_auto = name.starts_with("sqlite_autoindex_");
            matches.push((name, is_auto));
        }
    }
    Ok(matches)
}

fn rebuild_usage_events_without_event_key_unique(
    connection: &Connection,
    unique_indexes: &[(String, bool)],
) -> Result<(), String> {
    let table_sql: String = connection
        .query_row("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'usage_events'", [], |r| r.get(0))
        .map_err(db_err("read usage events table schema failed"))?;
    let temp = format!("usage_events_rebuild_{}", unique_file_stamp());
    let create_sql = replace_sql_fragment_case_insensitive(&table_sql, "create table usage_events", &format!("CREATE TABLE {temp}"))
        .or_else(|| replace_sql_fragment_case_insensitive(&table_sql, "create table if not exists usage_events", &format!("CREATE TABLE {temp}")))
        .ok_or_else(|| "usage events table schema has an unsupported CREATE TABLE form".to_string())?;
    let create_sql = replace_sql_fragment_case_insensitive(&create_sql, "event_key text not null unique", "event_key TEXT NOT NULL")
        .ok_or_else(|| "usage events table schema does not contain the expected unique event_key constraint".to_string())?;
    let unique_names: HashSet<&str> = unique_indexes.iter().map(|(n, _)| n.as_str()).collect();
    let index_sqls: Vec<String> = query_vec(
        connection,
        "SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name = 'usage_events' AND sql IS NOT NULL ORDER BY name",
        [],
        "query usage event index schemas failed",
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )?
    .into_iter()
    .filter(|(name, _)| !unique_names.contains(name.as_str()))
    .map(|(_, sql)| sql)
    .collect();
    let quoted_temp = quote_sqlite_identifier(&temp);
    connection.execute_batch(&create_sql).map_err(db_err("create rebuilt usage events table failed"))?;
    connection.execute(&format!("INSERT INTO {quoted_temp} SELECT * FROM usage_events"), []).map_err(db_err("copy usage events during event key migration failed"))?;
    connection.execute("DROP TABLE usage_events", []).map_err(db_err("drop old usage events table failed"))?;
    connection.execute(&format!("ALTER TABLE {quoted_temp} RENAME TO usage_events"), []).map_err(db_err("rename rebuilt usage events table failed"))?;
    for sql in index_sqls {
        connection.execute_batch(&sql).map_err(db_err("restore usage event index failed"))?;
    }
    create_usage_event_key_index(connection)?;
    ensure_usage_rollup_triggers(connection)
}

fn create_usage_event_key_index(connection: &Connection) -> Result<(), String> {
    connection
        .execute("CREATE INDEX IF NOT EXISTS idx_usage_events_event_key ON usage_events(event_key)", [])
        .map(|_| ())
        .map_err(db_err("create usage event key index failed"))
}

fn quote_sqlite_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn replace_sql_fragment_case_insensitive(value: &str, needle: &str, replacement: &str) -> Option<String> {
    let start = value.to_ascii_lowercase().find(&needle.to_ascii_lowercase())?;
    Some(format!("{}{replacement}{}", &value[..start], &value[start + needle.len()..]))
}

fn create_usage_migration_backup(connection: &Connection, root: &Path) -> Result<PathBuf, String> {
    let backup_dir = root.join(USAGE_BACKUP_DIR_NAME);
    fs::create_dir_all(&backup_dir).map_err(|e| format!("Failed to create usage records backup directory: {e}"))?;
    let backup_path = backup_dir.join(format!("usage-before-keeper-v3-{}.db", unique_file_stamp()));
    connection
        .execute("VACUUM INTO ?1", params![backup_path.to_string_lossy().as_ref()])
        .map_err(db_err("Failed to back up legacy usage records database"))?;
    Ok(backup_path)
}

fn migrate_legacy_v2_usage_schema(connection: &mut Connection) -> Result<(), String> {
    let before = load_usage_migration_snapshot(connection)?;
    let tx = connection.transaction().map_err(db_err("Failed to begin usage records database migration transaction"))?;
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
             generate = CASE WHEN failed = 0 AND executor_type = 'CodexWebsocketsExecutor' \
                 AND input_tokens = 0 AND output_tokens = 0 AND reasoning_tokens = 0 \
                 AND cache_read_tokens = 0 AND cache_creation_tokens = 0 AND total_tokens = 0 THEN 0 ELSE 1 END, \
             cached_tokens = cache_read_tokens + cache_creation_tokens, \
             collector_source = 'legacy_migration';",
    )
    .map_err(db_err("Failed to convert legacy usage record fields"))?;
    let after = load_usage_migration_snapshot(&tx)?;
    if before != after {
        return Err(format!("Usage record migration verification mismatch: before {before:?}, after {after:?}"));
    }
    initialize_usage_schema(&tx)?;
    ensure_usage_event_key_non_unique_in_transaction(&tx)?;
    let now = Local::now().to_rfc3339();
    set_metadata(&tx, USAGE_EVENT_KEY_MIGRATION_KEY, &now, "record usage event key migration state failed")?;
    set_metadata(&tx, USAGE_DATABASE_MIGRATION_KEY, &now, "Failed to write usage record migration marker")?;
    tx.commit().map_err(db_err("Failed to commit usage records database migration"))
}

fn load_usage_migration_snapshot(connection: &Connection) -> Result<UsageMigrationSnapshot, String> {
    connection
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0), \
             COALESCE(SUM(reasoning_tokens), 0), COALESCE(SUM(cache_read_tokens), 0), \
             COALESCE(SUM(cache_creation_tokens), 0), COALESCE(SUM(total_tokens), 0), \
             COALESCE(SUM(CASE WHEN failed = 0 THEN 1 ELSE 0 END), 0), \
             COALESCE(SUM(CASE WHEN failed != 0 THEN 1 ELSE 0 END), 0), \
             MIN(timestamp), MAX(timestamp) FROM usage_events",
            [],
            |r| {
                Ok(UsageMigrationSnapshot {
                    records: r.get(0)?, input_tokens: r.get(1)?, output_tokens: r.get(2)?,
                    reasoning_tokens: r.get(3)?, cache_read_tokens: r.get(4)?, cache_creation_tokens: r.get(5)?,
                    total_tokens: r.get(6)?, successes: r.get(7)?, failures: r.get(8)?,
                    first_timestamp: r.get(9)?, last_timestamp: r.get(10)?,
                })
            },
        )
        .map_err(db_err("Failed to read usage record migration verification snapshot"))
}

/// Shared single-source DDL for `usage_ranking_config` and `usage_ranking_day_state`.
pub fn ensure_ranking_tables(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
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
        )
        .map_err(db_err("Failed to initialize ranking tables"))?;
    if !usage_table_columns(connection, "usage_ranking_config")?.contains("sync_interval_seconds") {
        connection
            .execute("ALTER TABLE usage_ranking_config ADD COLUMN sync_interval_seconds INTEGER NOT NULL DEFAULT 120", [])
            .map_err(db_err("Failed to add usage_ranking_config.sync_interval_seconds column"))?;
    }
    Ok(())
}

fn initialize_usage_schema(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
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
                request_id TEXT NOT NULL DEFAULT '', api_group_key TEXT NOT NULL DEFAULT '',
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
        )
        .map_err(db_err("Failed to initialize SQLite usage records schema"))?;
    ensure_usage_columns(connection)?;
    ensure_ranking_tables(connection)?;
    connection
        .execute("CREATE INDEX IF NOT EXISTS idx_usage_events_canceled_timestamp ON usage_events(canceled, timestamp_ms DESC)", [])
        .map_err(db_err("Failed to create SQLite canceled-record index"))?;
    connection.execute_batch(ROLLUP_TABLES_AND_INDEXES_SQL).map_err(db_err("Failed to initialize SQLite usage rollup schema"))?;
    ensure_usage_rollup_triggers(connection)?;
    connection.pragma_update(None, "user_version", USAGE_DATABASE_SCHEMA_VERSION).map_err(db_err("Failed to update SQLite usage records version"))
}

fn ensure_usage_columns(connection: &Connection) -> Result<(), String> {
    let mut columns = usage_table_columns(connection, "usage_events")?;
    for (col, def) in [
        ("canceled", "INTEGER NOT NULL DEFAULT 0"),
        ("failure_status", "INTEGER NOT NULL DEFAULT 0"),
        ("failure_body", "TEXT NOT NULL DEFAULT ''"),
        ("response_model", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if !columns.contains(col) {
            connection
                .execute(&format!("ALTER TABLE usage_events ADD COLUMN {col} {def}"), [])
                .map_err(|e| format!("Failed to add SQLite usage record field {col}: {e}"))?;
            columns.insert(col.to_string());
        }
    }
    backfill_usage_failure_details(connection)
}

fn backfill_usage_failure_details(connection: &Connection) -> Result<(), String> {
    if get_metadata(connection, USAGE_FAILURE_MIGRATION_KEY, "Failed to read usage record failure-details migration status")?.is_some() {
        return Ok(());
    }
    if usage_table_exists(connection, "usage_inbox")? {
        let rows = query_vec(
            connection,
            "SELECT usage_event_key, raw_message FROM usage_inbox WHERE status = 'processed' AND usage_event_key != ''",
            [],
            "Failed to read usage record failure details",
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?;
        let mut update = connection
            .prepare("UPDATE usage_events SET canceled = ?1, failure_status = ?2, failure_body = ?3 WHERE event_key = ?4")
            .map_err(db_err("Failed to backfill usage record failure details"))?;
        for (event_key, raw_message) in rows {
            let Some(object) = serde_json::from_str::<Value>(&raw_message).ok().and_then(|v| v.as_object().cloned()) else {
                continue;
            };
            if !object.get("failed").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let (status, body) = usage_failure_details(&object);
            update
                .execute(params![usage_failure_is_canceled(status, &body), i64::from(status), body, event_key])
                .map_err(db_err("Failed to backfill usage record failure details"))?;
        }
    }
    set_metadata(connection, USAGE_FAILURE_MIGRATION_KEY, &Local::now().to_rfc3339(), "Failed to record usage record failure-details migration status")
}

pub fn open_usage_database_at(root: &Path) -> Result<Connection, String> {
    fs::create_dir_all(root).map_err(|e| format!("Failed to create usage records directory: {e}"))?;
    let path = root.join(USAGE_DATABASE_FILE);
    let connection = Connection::open(&path)
        .map_err(|e| format!("Failed to open SQLite usage records database {}: {e}", path.display()))?;
    connection.busy_timeout(Duration::from_secs(SQLITE_BUSY_TIMEOUT_SECONDS)).map_err(db_err("Failed to set SQLite busy timeout"))?;
    connection
        .execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16384; PRAGMA mmap_size = 67108864;")
        .map_err(db_err("Failed to configure SQLite pragmas"))?;
    Ok(connection)
}

fn load_usage_database_limit(connection: &Connection) -> Result<u64, String> {
    get_metadata(connection, USAGE_DATABASE_MAX_MB_KEY, "Failed to read usage records database size limit")?
        .map(|v| v.parse::<u64>().map_err(|e| format!("Invalid usage records database size limit: {e}")))
        .transpose()
        .map(|v| v.unwrap_or(0))
}

fn save_usage_database_limit(connection: &Connection, max_database_size_mb: u64) -> Result<(), String> {
    max_database_size_mb.checked_mul(BYTES_PER_MB).ok_or_else(|| "Usage records database size limit is too large".to_string())?;
    set_metadata(connection, USAGE_DATABASE_MAX_MB_KEY, &max_database_size_mb.to_string(), "Failed to save usage records database size limit")
}

#[derive(Clone, Copy, Debug)]
struct UsageDatabasePageStats {
    page_size: u64,
    page_count: u64,
    freelist_count: u64,
}

impl UsageDatabasePageStats {
    fn allocated_bytes(self) -> Result<u64, String> {
        self.page_count.checked_mul(self.page_size).ok_or_else(|| "Usage records database size overflow".to_string())
    }
    fn active_bytes(self) -> Result<u64, String> {
        self.page_count.saturating_sub(self.freelist_count).checked_mul(self.page_size).ok_or_else(|| "Usage records database size overflow".to_string())
    }
}

fn pragma_u64(connection: &Connection, pragma: &str, context: &str) -> Result<u64, String> {
    connection.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get::<_, u64>(0)).map_err(db_err(context))
}

fn usage_database_page_count(connection: &Connection) -> Result<u64, String> {
    pragma_u64(connection, "page_count", "Failed to read usage records database page count")
}

fn usage_database_page_stats(connection: &Connection) -> Result<UsageDatabasePageStats, String> {
    Ok(UsageDatabasePageStats {
        page_size: pragma_u64(connection, "page_size", "Failed to read usage records database page size")?,
        page_count: usage_database_page_count(connection)?,
        freelist_count: pragma_u64(connection, "freelist_count", "Failed to read usage records database free page count")?,
    })
}

fn usage_database_auto_vacuum(connection: &Connection) -> Result<i64, String> {
    connection.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0)).map_err(db_err("Failed to read usage records database auto_vacuum mode"))
}

fn usage_database_active_bytes(connection: &Connection) -> Result<u64, String> {
    usage_database_page_stats(connection)?.active_bytes()
}

fn usage_database_file_bytes(database_path: &Path) -> Result<u64, String> {
    let mut wal_path = database_path.as_os_str().to_os_string();
    wal_path.push("-wal");
    let mut total = 0_u64;
    for path in [database_path.to_path_buf(), PathBuf::from(wal_path)] {
        match fs::metadata(&path) {
            Ok(meta) => total = total.saturating_add(meta.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Failed to read usage records database file size {}: {e}", path.display())),
        }
    }
    Ok(total)
}

fn usage_database_disk_bytes(root: &Path) -> Result<u64, String> {
    usage_database_file_bytes(&root.join(USAGE_DATABASE_FILE))
}

fn usage_database_connection_disk_bytes(connection: &Connection) -> Result<u64, String> {
    let path = connection.path().ok_or_else(|| "Unable to read usage records database file path".to_string())?;
    usage_database_file_bytes(Path::new(path))
}

fn truncate_usage_database_wal(connection: &Connection) {
    let _ = connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
    });
}

fn load_usage_storage_settings(connection: &Connection, root: &Path, deleted_records: u64) -> Result<UsageStorageSettings, String> {
    let total_records = connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |r| r.get::<_, u64>(0))
        .map_err(db_err("Failed to count usage records"))?;
    Ok(UsageStorageSettings {
        max_database_size_mb: load_usage_database_limit(connection)?,
        database_size_bytes: usage_database_disk_bytes(root)?,
        total_records,
        deleted_records,
    })
}

fn usage_auto_limit_watermarks(max_bytes: u64) -> (u64, u64) {
    let wal_headroom = (max_bytes / 10).min(USAGE_DATABASE_WAL_HEADROOM_MAX_BYTES);
    let prune_band = (max_bytes / 10).min(USAGE_DATABASE_PRUNE_BAND_MAX_BYTES);
    let high_active_bytes = max_bytes.saturating_sub(wal_headroom);
    (high_active_bytes.saturating_sub(prune_band), high_active_bytes)
}

fn should_skip_full_vacuum_due_to_cooldown(db_key: Option<&PathBuf>, allocated_bytes: u64, max_bytes: u64) -> bool {
    let Some(db_key) = db_key else { return false };
    let Ok(cooldowns) = USAGE_PHYSICAL_VACUUM_COOLDOWNS.lock() else { return false };
    let Some(&(last_at, last_allocated)) = cooldowns.get(db_key) else { return false };
    if last_at.elapsed() >= USAGE_DATABASE_PHYSICAL_RECLAIM_COOLDOWN {
        return false;
    }
    let threshold = last_allocated.max(max_bytes).saturating_mul(USAGE_DATABASE_FORCE_RECLAIM_OVERAGE_NUM)
        / USAGE_DATABASE_FORCE_RECLAIM_OVERAGE_DEN;
    allocated_bytes <= threshold
}

fn record_full_vacuum(db_key: Option<&PathBuf>, post_allocated_bytes: u64) {
    let Some(db_key) = db_key else { return };
    if let Ok(mut cooldowns) = USAGE_PHYSICAL_VACUUM_COOLDOWNS.lock() {
        cooldowns.insert(db_key.clone(), (Instant::now(), post_allocated_bytes));
    }
    #[cfg(test)]
    if let Ok(mut counts) = USAGE_FULL_VACUUM_COUNTS.lock() {
        *counts.entry(db_key.clone()).or_insert(0) += 1;
    }
}

fn delete_oldest_usage_records_to_active_target(
    connection: &mut Connection,
    target_active_bytes: u64,
) -> Result<(usize, u64), String> {
    let tx = connection.transaction().map_err(db_err("Failed to begin usage records cleanup transaction"))?;
    let inbox_deleted = tx
        .execute("DELETE FROM usage_inbox WHERE status IN ('processed', 'decode_failed', 'discarded')", [])
        .map_err(db_err("Failed to clean up temporary usage data"))?;
    let _ = clear_usage_rollups(&tx);
    let mut active_bytes = usage_database_active_bytes(&tx)?;
    let mut deleted_records = 0_u64;

    if active_bytes > target_active_bytes {
        let mut remaining = tx
            .query_row("SELECT COUNT(*) FROM usage_events", [], |r| r.get::<_, u64>(0))
            .map_err(db_err("Failed to count usage records pending cleanup"))?;
        let (mut min_batch, mut iteration) = (1_u64, 0_u32);
        while active_bytes > target_active_bytes && remaining > 0 {
            let excess = active_bytes.saturating_sub(target_active_bytes);
            let mut estimated = ((remaining as u128 * excess as u128)
                .saturating_add(active_bytes.saturating_sub(1) as u128)
                / active_bytes.max(1) as u128) as u64;
            if iteration > 0 {
                estimated = estimated.saturating_add(estimated / 10);
            }
            let batch_u64 = estimated.max(min_batch).min(remaining);
            let deleted = tx
                .execute(
                    "DELETE FROM usage_events WHERE id IN (SELECT id FROM usage_events ORDER BY timestamp_ms ASC, id ASC LIMIT ?1)",
                    params![batch_u64.min(i64::MAX as u64) as i64],
                )
                .map_err(db_err("Failed to delete oldest usage records"))? as u64;
            if deleted == 0 {
                break;
            }
            deleted_records = deleted_records.saturating_add(deleted);
            remaining = remaining.saturating_sub(deleted);
            let next_active = usage_database_active_bytes(&tx)?;
            min_batch = if next_active >= active_bytes { batch_u64.saturating_mul(2).max(64) } else { 1 };
            active_bytes = next_active;
            iteration = iteration.saturating_add(1);
        }
    }

    if deleted_records > 0 {
        let surviving_min_ms: Option<i64> = tx
            .query_row("SELECT MIN(timestamp_ms) FROM usage_events", [], |r| r.get(0))
            .map_err(db_err("Failed to read remaining usage record horizon"))?;
        let candidate = surviving_min_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        let existing = get_metadata(&tx, USAGE_RANKING_HORIZON_KEY, "Failed to read ranking detail horizon")?
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        set_metadata(&tx, USAGE_RANKING_HORIZON_KEY, &existing.max(candidate).to_string(), "Failed to update ranking detail horizon")?;
    }

    tx.commit().map_err(db_err("Failed to commit usage records cleanup transaction"))?;
    Ok((inbox_deleted, deleted_records))
}

fn reclaim_usage_database_space(
    connection: &Connection,
    max_bytes: u64,
    physical_target_bytes: u64,
    reclaimed_anything: bool,
    respect_cooldown: bool,
) -> Result<(), String> {
    let mut stats = usage_database_page_stats(connection)?;
    let mut allocated_bytes = stats.allocated_bytes()?;
    if allocated_bytes <= max_bytes {
        return Ok(());
    }
    let db_key = connection.path().map(PathBuf::from);
    let auto_vacuum = usage_database_auto_vacuum(connection)?;

    if auto_vacuum == SQLITE_AUTO_VACUUM_INCREMENTAL && stats.freelist_count > 0 {
        let pages_to_free = allocated_bytes.saturating_sub(physical_target_bytes).div_ceil(stats.page_size.max(1)).max(1);
        {
            let mut stmt = connection.prepare(&format!("PRAGMA incremental_vacuum({pages_to_free})")).map_err(db_err("Failed to prepare incremental usage records vacuum"))?;
            let mut rows = stmt.query([]).map_err(db_err("Failed to start incremental usage records vacuum"))?;
            while rows.next().map_err(db_err("Failed to incrementally reclaim usage records space"))?.is_some() {}
        }
        #[cfg(test)]
        if let Some(ref key) = db_key {
            if let Ok(mut counts) = USAGE_INCREMENTAL_VACUUM_COUNTS.lock() {
                *counts.entry(key.clone()).or_insert(0) += 1;
            }
        }
        truncate_usage_database_wal(connection);
        stats = usage_database_page_stats(connection)?;
        allocated_bytes = stats.allocated_bytes()?;
        if allocated_bytes <= max_bytes {
            return Ok(());
        }
    }

    if (auto_vacuum == SQLITE_AUTO_VACUUM_INCREMENTAL && !reclaimed_anything && stats.freelist_count == 0)
        || (respect_cooldown && should_skip_full_vacuum_due_to_cooldown(db_key.as_ref(), allocated_bytes, max_bytes))
    {
        return Ok(());
    }
    if auto_vacuum != SQLITE_AUTO_VACUUM_INCREMENTAL {
        connection.pragma_update(None, "auto_vacuum", "INCREMENTAL").map_err(db_err("Failed to switch usage records database to incremental auto_vacuum"))?;
    }
    connection.execute_batch("VACUUM;").map_err(db_err("Failed to reclaim usage records database space"))?;
    truncate_usage_database_wal(connection);
    record_full_vacuum(db_key.as_ref(), usage_database_page_stats(connection)?.allocated_bytes()?);
    Ok(())
}

fn enforce_usage_database_limit(connection: &mut Connection) -> Result<u64, String> {
    enforce_usage_database_limit_with_cooldown(connection, true)
}

fn enforce_usage_database_limit_with_cooldown(connection: &mut Connection, respect_cooldown: bool) -> Result<u64, String> {
    let max_mb = load_usage_database_limit(connection)?;
    if max_mb == 0 {
        return Ok(0);
    }
    let max_bytes = max_mb.checked_mul(BYTES_PER_MB).ok_or_else(|| "Usage records database size limit is too large".to_string())?;
    let (low_target_bytes, high_active_bytes) = usage_auto_limit_watermarks(max_bytes);
    let disk_bytes = usage_database_connection_disk_bytes(connection)?;
    if disk_bytes <= high_active_bytes {
        return Ok(0);
    }
    if disk_bytes > max_bytes {
        truncate_usage_database_wal(connection);
    }
    let stats = usage_database_page_stats(connection)?;
    if stats.allocated_bytes()? <= max_bytes && stats.active_bytes()? <= high_active_bytes {
        return Ok(0);
    }
    let (inbox_deleted, deleted_records) = delete_oldest_usage_records_to_active_target(connection, low_target_bytes)?;
    if usage_database_connection_disk_bytes(connection)? > max_bytes {
        truncate_usage_database_wal(connection);
    }
    reclaim_usage_database_space(connection, max_bytes, high_active_bytes, inbox_deleted > 0 || deleted_records > 0, respect_cooldown)?;
    Ok(deleted_records)
}

fn shrink_usage_database_to_mb(connection: &mut Connection, target_database_size_mb: u64) -> Result<u64, String> {
    if target_database_size_mb == 0 {
        return Err("Database compaction target must be greater than 0 MB".to_string());
    }
    let target_bytes = target_database_size_mb.checked_mul(BYTES_PER_MB).ok_or_else(|| "Database compaction target is too large".to_string())?;
    if usage_database_connection_disk_bytes(connection)? <= target_bytes {
        return Ok(0);
    }
    truncate_usage_database_wal(connection);
    let stats = usage_database_page_stats(connection)?;
    if stats.allocated_bytes()? <= target_bytes {
        return Ok(0);
    }
    let target_active_bytes = if usage_database_auto_vacuum(connection)? == SQLITE_AUTO_VACUUM_INCREMENTAL {
        target_bytes
    } else {
        target_bytes.saturating_sub((target_bytes / 128).max(stats.page_size.saturating_mul(4)).min(target_bytes / 4))
    };
    let (inbox_deleted, deleted_records) = delete_oldest_usage_records_to_active_target(connection, target_active_bytes)?;
    truncate_usage_database_wal(connection);
    reclaim_usage_database_space(connection, target_bytes, target_bytes, inbox_deleted > 0 || deleted_records > 0, false)?;
    Ok(deleted_records)
}

fn migrate_legacy_json_storage(connection: &mut Connection, root: &Path) -> Result<(), String> {
    if get_metadata(connection, LEGACY_JSON_MIGRATION_KEY, "Failed to read legacy usage record migration status")?.is_some() {
        return Ok(());
    }
    let tx = connection.transaction().map_err(db_err("Failed to begin legacy usage record migration transaction"))?;
    let mut migrated = 0_usize;
    for (dir, label) in [(LEGACY_USAGE_EVENTS_DIR, "legacy usage record"), (LEGACY_USAGE_INBOX_DIR, "legacy usage record inbox")] {
        for path in sorted_json_files(&root.join(dir))? {
            let content = fs::read_to_string(&path).map_err(|e| format!("Failed to read {label} {}: {e}", path.display()))?;
            let file = serde_json::from_str::<LegacyUsageRecordsFile>(&content).map_err(|e| format!("Failed to parse {label} {}: {e}", path.display()))?;
            if file.schema_version != USAGE_SCHEMA_VERSION {
                return Err(format!("Unsupported legacy usage record version {}: {}", file.schema_version, path.display()));
            }
            migrated = migrated.saturating_add(insert_usage_records_in_transaction(&tx, &file.records)?);
        }
    }
    set_metadata(&tx, LEGACY_JSON_MIGRATION_KEY, &migrated.to_string(), "Failed to record legacy usage record migration status")?;
    tx.commit().map_err(db_err("Failed to commit legacy usage record migration"))
}

fn sorted_json_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    if !directory.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(directory)
        .map_err(|e| format!("Failed to read legacy usage records directory {}: {e}", directory.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|v| v.to_str()) == Some("json"))
        .collect();
    paths.sort();
    Ok(paths)
}

#[derive(Default)]
struct RedisUsageQueueSource {
    selected_key: Option<&'static str>,
}

struct RawUsageQueueBatch {
    source: String,
    messages: Vec<String>,
}

impl RedisUsageQueueSource {
    async fn pull(&mut self, config: &GuiConfigFile) -> Result<RawUsageQueueBatch, String> {
        if let Some(key) = self.selected_key {
            return Self::pull_key(config, key).await;
        }
        match Self::pull_key(config, USAGE_QUEUE_KEY).await {
            Ok(batch) => {
                self.selected_key = Some(USAGE_QUEUE_KEY);
                Ok(batch)
            }
            Err(usage_err) if redis_pull_can_try_legacy_queue(&usage_err) => {
                match Self::pull_key(config, LEGACY_USAGE_QUEUE_KEY).await {
                    Ok(batch) => {
                        self.selected_key = Some(LEGACY_USAGE_QUEUE_KEY);
                        Ok(batch)
                    }
                    Err(legacy_err) => Err(format!("Failed to fetch Redis usage queue (usage: {usage_err}; queue: {legacy_err})")),
                }
            }
            Err(error) => Err(error),
        }
    }

    async fn pull_key(config: &GuiConfigFile, queue_key: &'static str) -> Result<RawUsageQueueBatch, String> {
        let messages = pull_usage_queue(config.port, &config.management_secret_key, queue_key, USAGE_QUEUE_BATCH_SIZE).await?;
        Ok(RawUsageQueueBatch { source: format!("redis_pull:{queue_key}"), messages })
    }
}

fn redis_pull_can_try_legacy_queue(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("unsupported channel") || lower.contains("unsupported queue")
}

pub fn start_usage_collector(app: crate::runtime::AppHandle) {
    let Some(token) = app.state::<UsageCollectorState>().start() else { return };
    crate::runtime::async_runtime::spawn_blocking(move || {
        crate::runtime::async_runtime::block_on(async move {
            let _serial = COLLECTOR_SLOT.lock().await;
            if token.is_cancelled() {
                return;
            }
            let target = match app.state::<crate::remote_cpa::RemoteCpaState>().usage_target(None).await {
                Ok(target) => target,
                Err(error) => return set_collector_error(&app, error),
            };
            if token.is_cancelled() {
                return;
            }
            USAGE_TARGET
                .scope(target.clone(), async move {
                    if let Err(error) = initialize_usage_storage() {
                        return set_collector_error(&app, error);
                    }
                    let state = app.state::<UsageCollectorState>();
                    state.set_status(UsageCollectorStatus::waiting());
                    state.set_total_records(total_usage_records().unwrap_or(0));
                    if let Some(target) = target {
                        collect_external(&app, &target, token).await;
                    } else {
                        usage_collector_loop(app, token).await;
                    }
                })
                .await;
        });
    });
}

pub(crate) fn switch_collector(app: &crate::runtime::AppHandle) {
    stop_usage_collector(app);
    start_usage_collector(app.clone());
    if let Some(hooks) = app.try_state::<crate::runtime::RegisteredRankingHooks>() {
        hooks.0.wake_sync(app);
    }
}

pub(crate) fn stop_usage_collector(app: &crate::runtime::AppHandle) {
    app.state::<UsageCollectorState>().stop();
}

async fn collect_external_batch(
    root: &Path,
    target: &crate::remote_cpa::Target,
    config: &GuiConfigFile,
) -> Result<(UsagePersistOutcome, u64), String> {
    let batch = target
        .request(reqwest::Method::GET, "observability/usage/queue")
        .map_err(|_| "Invalid usage endpoint")?
        .query(&[("count", USAGE_INBOX_PROCESS_LIMIT)])
        .send().await.map_err(|_| "Cannot reach selected CPA")?
        .error_for_status().map_err(|e| format!("Usage queue: HTTP {:?}", e.status()))?
        .json::<Vec<Value>>().await.map_err(|_| "Invalid usage queue response")?;
    let delay = if batch.len() >= USAGE_INBOX_PROCESS_LIMIT { 0 } else if batch.is_empty() { 3 } else { 1 };
    Ok((persist_queue_items_from_source(root, HTTP_USAGE_QUEUE_SOURCE, batch, config)?, delay))
}

async fn collect_external(app: &crate::runtime::AppHandle, target: &crate::remote_cpa::Target, token: CancellationToken) {
    let root = match usage_root_dir() {
        Ok(root) => root,
        Err(error) => return set_collector_error(app, error),
    };
    let config = GuiConfigFile::default();
    let (mut housekeeping, mut check_enabled, mut enabled) = (tokio::time::Instant::now(), tokio::time::Instant::now(), true);
    while !token.is_cancelled() {
        let result: Result<u64, String> = async {
            if tokio::time::Instant::now() >= housekeeping {
                let recovered = with_usage_database_at(&root, |conn| {
                    let recovered = process_usage_inbox(conn, &config)?;
                    cleanup_usage_inbox(conn, Local::now())?;
                    Ok(recovered)
                })?;
                if recovered.inserted > 0 {
                    publish_collected_records(app, recovered, "Recovered queued events");
                }
                housekeeping = tokio::time::Instant::now() + Duration::from_secs(3600);
            }
            if tokio::time::Instant::now() >= check_enabled {
                let response = target
                    .request(reqwest::Method::GET, "config/observability/usage/usage-statistics-enabled")
                    .map_err(|_| "Invalid usage endpoint")?
                    .send().await.map_err(|_| "Cannot reach selected CPA")?;
                enabled = if response.status() == reqwest::StatusCode::NOT_FOUND {
                    if response.json::<Value>().await.ok().is_some_and(|body| body["error"] == "not_found") {
                        false
                    } else {
                        return Err("Usage settings API unavailable on this CPA".into());
                    }
                } else {
                    response.error_for_status().map_err(|e| format!("Usage settings: HTTP {:?}", e.status()))?
                        .json::<bool>().await.map_err(|_| "Invalid usage setting")?
                };
                check_enabled = tokio::time::Instant::now() + Duration::from_secs(10);
            }
            if !enabled {
                set_collector_status(app, "disabled", "Usage statistics disabled on selected CPA", None);
                return Ok(3);
            }
            if token.is_cancelled() {
                return Ok(0);
            }
            let (outcome, delay) = collect_external_batch(&root, target, &config).await?;
            if !token.is_cancelled() {
                publish_collected_records(app, outcome, "Collecting from selected CPA");
            }
            Ok(delay)
        }
        .await;
        let delay = result.unwrap_or_else(|error| {
            if !token.is_cancelled() {
                set_collector_error(app, error);
            }
            5
        });
        wait_or_cancel(&token, delay).await;
    }
}

async fn usage_collector_loop(app: crate::runtime::AppHandle, token: CancellationToken) {
    let root = match usage_root_dir() {
        Ok(root) => root,
        Err(error) => return set_collector_error(&app, error),
    };
    let mut retry_seconds = 1_u64;
    let mut subscription: Option<UsageSubscription> = None;
    let mut subscription_config: Option<(u16, String)> = None;
    let mut redis_queue = RedisUsageQueueSource::default();
    let now = tokio::time::Instant::now();
    let (mut subscribe_retry_at, mut next_inbox_cleanup_at, mut next_inbox_recovery_at, mut next_core_check_at) =
        (now, now + Duration::from_secs(3600), now, now);
    let (mut core_ready, mut idle_polls) = (false, 0_u32);

    while !token.is_cancelled() {
        let config = match app.state::<GuiConfigState>().snapshot() {
            Ok(config) => config,
            Err(error) => {
                set_collector_error(&app, error);
                wait_or_cancel(&token, retry_seconds).await;
                retry_seconds = (retry_seconds * 2).min(10);
                continue;
            }
        };
        if subscription_config.as_ref().is_some_and(|(p, s)| *p != config.port || s != &config.management_secret_key) {
            subscription = None;
            subscription_config = None;
            redis_queue = RedisUsageQueueSource::default();
            subscribe_retry_at = tokio::time::Instant::now();
        }
        if tokio::time::Instant::now() >= next_inbox_cleanup_at {
            if let Err(error) = with_usage_database_at(&root, |conn| cleanup_usage_inbox(conn, Local::now())) {
                eprintln!("Failed to clean up usage records inbox: {error}");
            }
            next_inbox_cleanup_at = tokio::time::Instant::now() + Duration::from_secs(3600);
        }
        if tokio::time::Instant::now() >= next_inbox_recovery_at {
            match with_usage_database_at(&root, |conn| process_usage_inbox(conn, &config)) {
                Ok(outcome) if outcome.inserted > 0 || outcome.deleted > 0 => {
                    let collected_at = Local::now().to_rfc3339();
                    app.state::<UsageCollectorState>().apply_record_changes(outcome.inserted, outcome.deleted);
                    set_collector_status(&app, "collecting", &format!("Restored {} pending records", outcome.inserted), Some(collected_at.clone()));
                    emit_usage_updated(&app, collected_at);
                    retry_seconds = 1;
                    continue;
                }
                Ok(_) => next_inbox_recovery_at = tokio::time::Instant::now() + Duration::from_secs(2),
                Err(error) => {
                    set_collector_error(&app, error);
                    wait_or_cancel(&token, retry_seconds).await;
                    retry_seconds = (retry_seconds * 2).min(10);
                    continue;
                }
            }
        }
        if tokio::time::Instant::now() >= next_core_check_at {
            let process_state = app.state::<CoreProcessState>();
            core_ready = current_core_status(Some(process_state.inner()), Some(config.port)).map(|s| s.ready).unwrap_or(false);
            next_core_check_at = tokio::time::Instant::now() + Duration::from_secs(if core_ready { 10 } else { 2 });
        }
        if !core_ready {
            subscription = None;
            subscription_config = None;
            redis_queue = RedisUsageQueueSource::default();
            subscribe_retry_at = tokio::time::Instant::now();
            set_collector_status(&app, "waiting-core", "Waiting for kernel to become ready", None);
            retry_seconds = 1;
            wait_or_cancel(&token, 1).await;
            continue;
        }
        if subscription.is_none() && tokio::time::Instant::now() >= subscribe_retry_at {
            match UsageSubscription::connect(config.port, &config.management_secret_key).await {
                Ok(next_sub) => {
                    subscription = Some(next_sub);
                    subscription_config = Some((config.port, config.management_secret_key.clone()));
                    set_collector_status(&app, "collecting", "Connected to CPA usage live subscription", None);
                    match backfill_usage_queue(&root, &config, &mut redis_queue).await {
                        Ok(outcome) => {
                            publish_collected_records(&app, outcome, &format!("Live subscription connected; imported {} queued records", outcome.inserted));
                            retry_seconds = 1;
                        }
                        Err(error) => set_collector_status(&app, "collecting", &format!("Live subscription connected, but historical queue import failed: {error}"), None),
                    }
                    continue;
                }
                Err(error) => {
                    subscribe_retry_at = tokio::time::Instant::now() + Duration::from_secs(USAGE_SUBSCRIBE_RETRY_SECONDS);
                    set_collector_status(&app, "collecting", &format!("Collecting in HTTP compatibility mode; live subscription unavailable: {error}"), None);
                }
            }
        }
        if let Some(active_sub) = subscription.as_mut() {
            let batch = receive_subscription_batch(
                active_sub, &token, Duration::from_secs(2),
                Duration::from_millis(USAGE_SUBSCRIBE_BATCH_WINDOW_MS), USAGE_SUBSCRIBE_BATCH_MAX_MESSAGES,
            ).await;
            if !batch.messages.is_empty() {
                match persist_raw_usage_messages_from_source(&root, "redis_subscribe:usage", batch.messages, &config) {
                    Ok(outcome) => {
                        publish_collected_records(&app, outcome, &format!("Live subscription saved {} new records", outcome.inserted));
                        retry_seconds = 1;
                    }
                    Err(error) => {
                        set_collector_error(&app, error);
                        wait_or_cancel(&token, retry_seconds).await;
                        retry_seconds = (retry_seconds * 2).min(10);
                    }
                }
            }
            if batch.cancelled {
                return;
            }
            if let Some(error) = batch.disconnect_error {
                subscription = None;
                subscription_config = None;
                subscribe_retry_at = tokio::time::Instant::now() + Duration::from_secs(USAGE_SUBSCRIBE_RETRY_SECONDS);
                set_collector_status(&app, "collecting", &format!("Live subscription disconnected; switched to HTTP compatibility mode: {error}"), None);
            } else {
                if !batch.received_any {
                    set_collector_status(&app, "collecting", "Collecting from CPA usage live subscription", None);
                    retry_seconds = 1;
                }
                continue;
            }
        }
        match pull_usage_queue_with_fallback(&mut redis_queue, &config).await {
            Ok(batch) if batch.messages.is_empty() => {
                set_collector_status(&app, "collecting", &format!("Collecting usage records ({})", collector_source_label(&batch.source)), None);
                retry_seconds = 1;
                idle_polls = idle_polls.saturating_add(1);
                wait_or_cancel(&token, idle_poll_seconds(idle_polls)).await;
            }
            Ok(batch) => {
                idle_polls = 0;
                let source_label = collector_source_label(&batch.source);
                match persist_raw_usage_messages_from_source(&root, &batch.source, batch.messages, &config) {
                    Ok(outcome) => {
                        publish_collected_records(&app, outcome, &format!("{source_label} saved {} new records", outcome.inserted));
                        retry_seconds = 1;
                    }
                    Err(error) => {
                        set_collector_error(&app, error);
                        wait_or_cancel(&token, retry_seconds).await;
                        retry_seconds = (retry_seconds * 2).min(10);
                    }
                }
            }
            Err(error) => {
                set_collector_error(&app, error);
                wait_or_cancel(&token, retry_seconds).await;
                retry_seconds = (retry_seconds * 2).min(10);
            }
        }
    }
}

struct SubscriptionBatch {
    messages: Vec<String>,
    received_any: bool,
    disconnect_error: Option<String>,
    cancelled: bool,
}

async fn receive_subscription_batch(
    subscription: &mut UsageSubscription,
    token: &CancellationToken,
    idle_timeout: Duration,
    batch_window: Duration,
    max_messages: usize,
) -> SubscriptionBatch {
    let first = tokio::select! {
        _ = token.cancelled() => return SubscriptionBatch { messages: Vec::new(), received_any: false, disconnect_error: None, cancelled: true },
        result = tokio::time::timeout(idle_timeout, subscription.next_message()) => result,
    };
    let mut messages = match first {
        Ok(Ok(payload)) => {
            let mut batch = Vec::with_capacity(max_messages.clamp(1, 16));
            batch.push(payload);
            batch
        }
        Ok(Err(error)) => return SubscriptionBatch { messages: Vec::new(), received_any: false, disconnect_error: Some(error), cancelled: false },
        Err(_) => return SubscriptionBatch { messages: Vec::new(), received_any: false, disconnect_error: None, cancelled: false },
    };
    let (limit, deadline) = (max_messages.max(1), tokio::time::Instant::now() + batch_window);
    let (mut disconnect_error, mut cancelled) = (None, false);
    while messages.len() < limit {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let next = tokio::select! {
            _ = token.cancelled() => { cancelled = true; break; }
            result = tokio::time::timeout(remaining, subscription.next_message()) => result,
        };
        match next {
            Ok(Ok(payload)) => messages.push(payload),
            Ok(Err(error)) => { disconnect_error = Some(error); break; }
            Err(_) => break,
        }
    }
    SubscriptionBatch { messages, received_any: true, disconnect_error, cancelled }
}

async fn backfill_usage_queue(
    root: &Path,
    config: &GuiConfigFile,
    redis_queue: &mut RedisUsageQueueSource,
) -> Result<UsagePersistOutcome, String> {
    let mut outcome = UsagePersistOutcome::default();
    let mut use_http = false;
    loop {
        let (source, messages) = if use_http {
            (HTTP_USAGE_QUEUE_SOURCE.to_string(), fetch_usage_queue_raw(config).await?)
        } else {
            match redis_queue.pull(config).await {
                Ok(batch) => (batch.source, batch.messages),
                Err(redis_err) => {
                    use_http = true;
                    let messages = fetch_usage_queue_raw(config)
                        .await
                        .map_err(|http_err| format!("Failed to import queue (Redis: {redis_err}; HTTP: {http_err})"))?;
                    (HTTP_USAGE_QUEUE_SOURCE.to_string(), messages)
                }
            }
        };
        let fetched = messages.len();
        if fetched == 0 {
            return Ok(outcome);
        }
        outcome.add(persist_raw_usage_messages_from_source(root, &source, messages, config)?);
        if fetched < USAGE_QUEUE_BATCH_SIZE {
            return Ok(outcome);
        }
    }
}

fn publish_collected_records(app: &crate::runtime::AppHandle, outcome: UsagePersistOutcome, message: &str) {
    let saved = outcome.inserted;
    let collected_at = Local::now().to_rfc3339();
    if saved > 0 || outcome.deleted > 0 {
        app.state::<UsageCollectorState>().apply_record_changes(saved, outcome.deleted);
    }
    set_collector_status(app, "collecting", message, (saved > 0).then_some(collected_at.clone()));
    if saved > 0 {
        emit_usage_updated(app, collected_at);
    }
}

pub(crate) fn persist_local_usage_event(
    app: &crate::runtime::AppHandle,
    collector_source: &str,
    mut value: Value,
) -> Result<usize, String> {
    if let Some(object) = value.as_object_mut() {
        if string_field(object, "request_id").is_none() {
            object.insert("request_id".to_string(), Value::String(format!("{collector_source}-{}", unique_file_stamp())));
        }
    }
    initialize_usage_storage()?;
    let config = app.state::<GuiConfigState>().snapshot()?;
    let outcome = persist_queue_items_from_source(&usage_root_dir()?, collector_source, vec![value], &config)?;
    publish_collected_records(app, outcome, "Saved desktop health check usage record");
    Ok(outcome.inserted)
}

fn idle_poll_seconds(consecutive_empty: u32) -> u64 {
    match consecutive_empty { 0 | 1 => 1, 2 => 2, _ => 3 }
}

async fn wait_or_cancel(token: &CancellationToken, seconds: u64) {
    tokio::select! { _ = token.cancelled() => {}, _ = tokio::time::sleep(Duration::from_secs(seconds)) => {} }
}

async fn fetch_usage_queue(config: &GuiConfigFile) -> Result<Vec<Value>, String> {
    let response = management_http_client()?
        .get(management_endpoint(config, "observability/usage/queue")?)
        .header("Authorization", management_authorization(config)?)
        .query(&[("count", USAGE_QUEUE_BATCH_SIZE)])
        .send().await.map_err(|e| format_management_request_error("Failed to read CPA usage records queue", &e))?;
    let status = response.status();
    let text = response.text().await.map_err(|e| format_management_request_error("Failed to read CPA usage records response", &e))?;
    if !status.is_success() {
        return Err(format!("CPA usage records queue returned HTTP {}: {}", status.as_u16(), text.trim()));
    }
    serde_json::from_str::<Vec<Value>>(&text).map_err(|e| format!("Failed to parse CPA usage records: {e}"))
}

async fn fetch_usage_queue_raw(config: &GuiConfigFile) -> Result<Vec<String>, String> {
    fetch_usage_queue(config)
        .await?
        .into_iter()
        .map(|item| serde_json::to_string(&item).map_err(|e| format!("Failed to serialize CPA usage records: {e}")))
        .collect()
}

async fn pull_usage_queue_with_fallback(
    redis_queue: &mut RedisUsageQueueSource,
    config: &GuiConfigFile,
) -> Result<RawUsageQueueBatch, String> {
    match redis_queue.pull(config).await {
        Ok(batch) => Ok(batch),
        Err(redis_error) => fetch_usage_queue_raw(config)
            .await
            .map(|messages| RawUsageQueueBatch { source: HTTP_USAGE_QUEUE_SOURCE.to_string(), messages })
            .map_err(|http_error| format!("Failed to read CPA usage records (Redis: {redis_error}; HTTP: {http_error})")),
    }
}

fn collector_source_label(source: &str) -> &'static str {
    if source.starts_with("redis_pull:") { "Redis queue" } else { "HTTP compatibility mode" }
}

fn set_collector_error(app: &crate::runtime::AppHandle, error: String) {
    set_collector_status(app, "error", &error, None);
}

fn set_collector_status(app: &crate::runtime::AppHandle, state_name: &str, message: &str, last_collected_at: Option<String>) {
    let state = app.state::<UsageCollectorState>();
    let previous = state.status().ok();
    state.set_status(UsageCollectorStatus {
        state: state_name.to_string(),
        message: message.to_string(),
        last_collected_at: last_collected_at.or_else(|| previous.as_ref().and_then(|v| v.last_collected_at.clone())),
        total_records: previous.map(|v| v.total_records).unwrap_or(0),
    });
}

fn persist_queue_items_from_source(
    root: &Path,
    source: &str,
    items: Vec<Value>,
    config: &GuiConfigFile,
) -> Result<UsagePersistOutcome, String> {
    with_usage_database_at(root, |conn| {
        enqueue_usage_queue_items(conn, source, items)?;
        process_usage_inbox(conn, config)
    })
}

fn enqueue_usage_queue_items(connection: &mut Connection, source: &str, items: Vec<Value>) -> Result<usize, String> {
    let messages = items
        .into_iter()
        .map(|item| serde_json::to_string(&item).map_err(|e| format!("Failed to serialize CPA usage records: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    enqueue_usage_raw_messages(connection, source, messages)
}

fn enqueue_usage_raw_messages(connection: &mut Connection, source: &str, messages: Vec<String>) -> Result<usize, String> {
    let messages: Vec<String> = messages.into_iter().filter(|m| !is_ignorable_usage_message(m)).collect();
    if messages.is_empty() {
        return Ok(0);
    }
    let tx = connection.transaction().map_err(db_err("Failed to begin SQLite usage records inbox transaction"))?;
    let mut stmt = tx
        .prepare_cached(
            "INSERT INTO usage_inbox (source, message_hash, raw_message, status, attempt_count, received_at, created_at, updated_at) \
             VALUES (?1, ?2, ?3, 'pending', 0, ?4, ?4, ?4)",
        )
        .map_err(db_err("Failed to prepare SQLite usage records inbox write"))?;
    let received_at = Local::now().to_rfc3339();
    let mut inserted = 0_usize;
    for raw_message in messages {
        inserted = inserted.saturating_add(
            stmt.execute(params![source, hash_text(&raw_message), raw_message, received_at])
                .map_err(db_err("Failed to write SQLite usage records inbox"))?,
        );
    }
    drop(stmt);
    tx.commit().map_err(db_err("Failed to commit SQLite usage records inbox"))?;
    Ok(inserted)
}

fn is_ignorable_usage_message(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return true;
    }
    if trimmed.contains("\"request_id\"") {
        return false;
    }
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(trimmed) else { return false };
    object.len() == 1
        && (object.get("refresh").and_then(Value::as_bool) == Some(true)
            || object.get("support_refresh").and_then(Value::as_bool) == Some(true))
}

fn persist_raw_usage_messages_from_source(
    root: &Path,
    source: &str,
    raw_messages: Vec<String>,
    config: &GuiConfigFile,
) -> Result<UsagePersistOutcome, String> {
    with_usage_database_at(root, |conn| {
        enqueue_usage_raw_messages(conn, source, raw_messages)?;
        process_usage_inbox(conn, config)
    })
}

fn process_usage_inbox(connection: &mut Connection, config: &GuiConfigFile) -> Result<UsagePersistOutcome, String> {
    let rows = query_vec(
        connection,
        "SELECT id, source, raw_message, attempt_count FROM usage_inbox \
         WHERE status IN ('pending', 'process_failed') AND attempt_count < ?1 ORDER BY id ASC LIMIT ?2",
        params![USAGE_INBOX_MAX_ATTEMPTS, USAGE_INBOX_PROCESS_LIMIT.min(i64::MAX as usize) as i64],
        "Failed to read SQLite usage records inbox",
        |r| Ok(UsageInboxRow { id: r.get(0)?, source: r.get(1)?, raw_message: r.get(2)?, attempt_count: r.get(3)? }),
    )?;
    if rows.is_empty() {
        return Ok(UsagePersistOutcome::default());
    }
    let (mut valid_rows, mut records) = (Vec::with_capacity(rows.len()), Vec::with_capacity(rows.len()));
    for row in rows {
        match serde_json::from_str::<Value>(&row.raw_message)
            .map_err(|e| format!("Failed to parse inbox JSON: {e}"))
            .and_then(|v| normalize_usage_record(v, config))
        {
            Ok(mut record) => {
                record.collector_source = row.source.clone();
                valid_rows.push(row);
                records.push(record);
            }
            Err(error) => {
                let now = Local::now().to_rfc3339();
                connection
                    .execute(
                        "UPDATE usage_inbox SET status = 'decode_failed', attempt_count = attempt_count + 1, \
                         last_error = ?1, processed_at = ?2, updated_at = ?2 WHERE id = ?3",
                        params![bounded_usage_inbox_error(&error), now, row.id],
                    )
                    .map_err(db_err("Error marking SQLite usage records inbox decode failure"))?;
            }
        }
    }
    if records.is_empty() {
        return Ok(UsagePersistOutcome { inserted: 0, deleted: enforce_usage_database_limit(connection)? });
    }
    let persist_result = (|| -> Result<usize, String> {
        let tx = connection.transaction().map_err(db_err("Failed to begin SQLite inbox processing transaction"))?;
        let inserted = insert_usage_records_in_transaction(&tx, &records)?;
        let processed_at = Local::now().to_rfc3339();
        let mut update = tx
            .prepare_cached(
                "UPDATE usage_inbox SET status = 'processed', attempt_count = attempt_count + 1, \
                 last_error = '', usage_event_key = ?1, processed_at = ?2, updated_at = ?2 WHERE id = ?3",
            )
            .map_err(db_err("Failed to mark SQLite usage records inbox as processed"))?;
        for (row, record) in valid_rows.iter().zip(records.iter()) {
            update.execute(params![record.id, processed_at, row.id]).map_err(db_err("Failed to mark SQLite usage records inbox as processed"))?;
        }
        drop(update);
        tx.commit().map_err(db_err("Failed to commit SQLite inbox processing transaction"))?;
        Ok(inserted)
    })();
    match persist_result {
        Ok(inserted) => {
            if connection
                .query_row("SELECT last_usage_event_id FROM usage_aggregation_checkpoints WHERE name = ?1", params![ROLLUP_CHECKPOINT_NAME], |r| r.get::<_, i64>(0))
                .optional().ok().flatten().is_some_and(|id| id >= 0)
            {
                let _ = sync_usage_rollups(connection);
            }
            Ok(UsagePersistOutcome { inserted, deleted: enforce_usage_database_limit(connection)? })
        }
        Err(error) => {
            let now = Local::now().to_rfc3339();
            let bounded = bounded_usage_inbox_error(&error);
            let mut stmt = connection
                .prepare_cached(
                    "UPDATE usage_inbox SET status = ?1, attempt_count = ?2, last_error = ?3, \
                     processed_at = CASE WHEN ?1 = 'discarded' THEN ?4 ELSE NULL END, updated_at = ?4 WHERE id = ?5",
                )
                .map_err(db_err("Error marking SQLite usage records inbox processing failure"))?;
            for row in &valid_rows {
                let next_attempt = row.attempt_count.saturating_add(1);
                let status = if next_attempt >= USAGE_INBOX_MAX_ATTEMPTS { "discarded" } else { "process_failed" };
                stmt.execute(params![status, next_attempt, bounded, now, row.id])
                    .map_err(db_err("Error marking SQLite usage records inbox processing failure"))?;
            }
            Err(error)
        }
    }
}

fn bounded_usage_inbox_error(error: &str) -> String {
    error.chars().take(1_000).collect()
}

fn cleanup_usage_inbox(connection: &Connection, now: DateTime<Local>) -> Result<(), String> {
    let processed_cutoff = now.date_naive().and_hms_opt(0, 0, 0).and_then(|v| v.and_local_timezone(Local).single()).unwrap_or(now).to_rfc3339();
    let failed_cutoff = (now - chrono::Duration::days(7)).to_rfc3339();
    connection
        .execute("DELETE FROM usage_inbox WHERE status = 'processed' AND processed_at < ?1", params![processed_cutoff])
        .map_err(db_err("Failed to clean up processed usage records inbox"))?;
    connection
        .execute("DELETE FROM usage_inbox WHERE status IN ('decode_failed', 'discarded') AND updated_at < ?1", params![failed_cutoff])
        .map_err(db_err("Failed to clean up failed usage records inbox"))?;
    Ok(())
}

#[cfg(test)]
fn insert_usage_records(connection: &mut Connection, records: &[UsageRecord]) -> Result<usize, String> {
    let tx = connection.transaction().map_err(db_err("Failed to begin SQLite usage records transaction"))?;
    let inserted = insert_usage_records_in_transaction(&tx, records)?;
    tx.commit().map_err(db_err("Failed to commit SQLite usage records"))?;
    Ok(inserted)
}

fn insert_usage_records_in_transaction(transaction: &Transaction<'_>, records: &[UsageRecord]) -> Result<usize, String> {
    if records.is_empty() {
        return Ok(0);
    }
    let mut stmt = transaction
        .prepare_cached(
            "INSERT INTO usage_events ( \
                event_key, timestamp, timestamp_ms, local_hour, latency_ms, ttft_ms, \
                source, auth_index, failed, provider, model, alias, reasoning_effort, \
                service_tier, response_service_tier, executor_type, endpoint, auth_type, \
                api_key_hash, api_key_display, api_key_remark, request_id, \
                api_group_key, model_alias, client_ip, x_forwarded_for, user_agent, \
                generate, cached_tokens, collector_source, \
                input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, \
                cache_creation_tokens, total_tokens, canceled, failure_status, \
                failure_body, created_at, response_model \
             ) VALUES ( \
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, \
                ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40, ?41 \
             )",
        )
        .map_err(db_err("Failed to prepare SQLite usage records write"))?;
    let created_at = Local::now().to_rfc3339();
    let mut inserted = 0_usize;
    for r in records {
        let api_group_key = [r.api_group_key.as_str(), r.api_key_hash.as_str(), r.provider.as_str(), r.endpoint.as_str()]
            .into_iter().find(|s| !s.trim().is_empty()).unwrap_or("unknown");
        let collector_source = if r.collector_source.trim().is_empty() { "legacy_json" } else { r.collector_source.as_str() };
        inserted = inserted.saturating_add(
            stmt.execute(params![
                r.id, r.timestamp, record_timestamp_millis(r), record_local_hour(r), to_sql_i64(r.latency_ms),
                r.ttft_ms.map(to_sql_i64), r.source, r.auth_index, r.failed, r.provider, r.model, r.alias,
                r.reasoning_effort, r.service_tier, r.response_service_tier, r.executor_type, r.endpoint,
                r.auth_type, r.api_key_hash, r.api_key_display, r.api_key_remark, r.request_id, api_group_key,
                (!r.alias.trim().is_empty()).then_some(r.alias.as_str()), r.client_ip, r.x_forwarded_for,
                r.user_agent, r.generate, to_sql_i64(r.cached_tokens), collector_source,
                to_sql_i64(r.tokens.input_tokens), to_sql_i64(r.tokens.output_tokens),
                to_sql_i64(r.tokens.reasoning_tokens), to_sql_i64(r.tokens.cache_read_tokens),
                to_sql_i64(r.tokens.cache_creation_tokens), to_sql_i64(r.tokens.total_tokens),
                r.canceled, i64::from(r.failure_status), r.failure_body, created_at, r.response_model,
            ])
            .map_err(db_err("Failed to write SQLite usage records"))?,
        );
    }
    Ok(inserted)
}

fn normalize_usage_record(value: Value, config: &GuiConfigFile) -> Result<UsageRecord, String> {
    let object = value.as_object().ok_or_else(|| "CPA usage record must be a JSON object".to_string())?;
    let timestamp = string_field(object, "timestamp")
        .filter(|v| DateTime::parse_from_rfc3339(v).is_ok())
        .unwrap_or_else(|| Local::now().to_rfc3339());
    let request_id = string_field(object, "request_id").ok_or_else(|| "CPA usage record must contain request_id".to_string())?;
    let api_key = string_field(object, "api_key").unwrap_or_default();
    let api_key_hash = hash_text(&api_key);
    let api_key_remark = config.api_keys.iter().find(|e| e.key == api_key).map(|e| e.remark.clone()).unwrap_or_default();
    let provider = string_field(object, "provider").unwrap_or_default();
    let executor_type = string_field(object, "executor_type").unwrap_or_default();
    let auth_type = string_field(object, "auth_type").unwrap_or_default();
    let tokens_obj = object.get("tokens").and_then(Value::as_object);
    let cache_read_present = tokens_obj.and_then(|t| t.get("cache_read_tokens")).is_some();
    let token_breakdown = parse_token_breakdown(object, tokens_obj, cache_read_present);
    let norm = normalize_keeper_tokens(
        &executor_type, &provider, &auth_type, token_breakdown,
        KeeperTokenValues {
            input: token_u64(tokens_obj, "input_tokens"),
            output: token_u64(tokens_obj, "output_tokens"),
            reasoning: token_u64(tokens_obj, "reasoning_tokens"),
            cached: token_u64(tokens_obj, "cached_tokens").max(token_u64(tokens_obj, "cache_tokens")),
            cache_read: token_u64(tokens_obj, "cache_read_tokens"),
            cache_read_present,
            cache_creation: token_u64(tokens_obj, "cache_creation_tokens"),
            total: token_u64(tokens_obj, "total_tokens"),
            clamped: ClampedTokenFields {
                input: token_was_negative(tokens_obj, "input_tokens"),
                output: token_was_negative(tokens_obj, "output_tokens"),
                reasoning: token_was_negative(tokens_obj, "reasoning_tokens"),
                cached: token_was_negative(tokens_obj, "cached_tokens") || token_was_negative(tokens_obj, "cache_tokens"),
                cache_read: token_was_negative(tokens_obj, "cache_read_tokens"),
                cache_creation: token_was_negative(tokens_obj, "cache_creation_tokens"),
                total: token_was_negative(tokens_obj, "total_tokens"),
            },
        },
    );
    let tokens = UsageTokenStats {
        input_tokens: norm.input, output_tokens: norm.output, reasoning_tokens: norm.reasoning,
        cache_read_tokens: norm.cache_read, cache_creation_tokens: norm.cache_creation, total_tokens: norm.total,
    };
    let endpoint = string_field(object, "endpoint").unwrap_or_default();
    let failed = object.get("failed").and_then(Value::as_bool).unwrap_or(false);
    let (failure_status, failure_body) = usage_failure_details(object);
    let canceled = failed && usage_failure_is_canceled(failure_status, &failure_body);
    let generate = object.get("generate").and_then(Value::as_bool).unwrap_or_else(|| {
        !(executor_type == "CodexWebsocketsExecutor" && !failed
            && tokens.input_tokens == 0 && tokens.output_tokens == 0 && tokens.reasoning_tokens == 0
            && tokens.cache_read_tokens == 0 && tokens.cache_creation_tokens == 0 && tokens.total_tokens == 0)
    });
    let api_group_key = [api_key_hash.as_str(), provider.as_str(), endpoint.as_str()]
        .into_iter().find(|s| !s.is_empty()).unwrap_or("unknown").to_string();
    Ok(UsageRecord {
        id: request_id.clone(), row_id: None, timestamp,
        latency_ms: u64_field(object, "latency_ms"),
        ttft_ms: optional_u64_field(object, "ttft_ms"),
        source: string_field(object, "source").unwrap_or_default(),
        source_display: String::new(),
        auth_index: string_field(object, "auth_index").unwrap_or_default(),
        failed, canceled, failure_status, failure_body, provider, api_group_key,
        model: string_field(object, "resolved_model").or_else(|| string_field(object, "resolvedModel"))
            .or_else(|| string_field(object, "model")).unwrap_or_else(|| "unknown".to_string()),
        response_model: string_field(object, "response_model").or_else(|| string_field(object, "responseModel")).unwrap_or_default(),
        cost: None,
        alias: string_field(object, "alias").or_else(|| string_field(object, "requested_model"))
            .or_else(|| string_field(object, "requestedModel")).unwrap_or_default(),
        client_ip: string_field(object, "client_ip"),
        x_forwarded_for: string_field(object, "x_forwarded_for"),
        user_agent: string_field(object, "user_agent"),
        reasoning_effort: string_field(object, "reasoning_effort").unwrap_or_default(),
        service_tier: string_field(object, "service_tier").unwrap_or_default(),
        response_service_tier: string_field(object, "response_service_tier").unwrap_or_default(),
        executor_type, endpoint, auth_type, api_key_hash,
        api_key_display: mask_api_key(&api_key), api_key_remark, request_id, generate,
        cached_tokens: norm.cached, collector_source: HTTP_USAGE_QUEUE_SOURCE.to_string(), tokens,
    })
}

fn usage_failure_body(value: &Value) -> String {
    let body = match value {
        Value::String(v) => v.trim().to_string(),
        Value::Null => String::new(),
        v => serde_json::to_string(v).unwrap_or_default(),
    };
    if body.chars().count() <= MAX_USAGE_FAILURE_BODY_CHARS {
        body
    } else {
        let mut bounded: String = body.chars().take(MAX_USAGE_FAILURE_BODY_CHARS).collect();
        bounded.push('…');
        bounded
    }
}

fn usage_failure_details(object: &serde_json::Map<String, Value>) -> (u16, String) {
    let failure = object.get("fail").and_then(Value::as_object);
    let status = failure
        .and_then(|v| v.get("status_code").or_else(|| v.get("statusCode")))
        .and_then(Value::as_u64).unwrap_or_default().min(u16::MAX as u64) as u16;
    let body = failure.and_then(|v| v.get("body")).map(usage_failure_body).unwrap_or_default();
    (status, body)
}

fn usage_failure_is_canceled(status: u16, body: &str) -> bool {
    status == 499 || {
        let lower = body.to_ascii_lowercase();
        lower.contains("context canceled") || lower.contains("client closed request")
    }
}

fn default_usage_generate() -> bool { true }

fn build_usage_filter(query: &UsageQuery) -> UsageSqlFilter {
    let (mut clauses, mut params) = (Vec::<String>::new(), Vec::<SqlValue>::new());
    if let Some(start) = query.start.as_deref().and_then(parse_timestamp_millis) {
        clauses.push("timestamp_ms >= ?".to_string());
        params.push(SqlValue::Integer(start));
    }
    if let Some(end) = query.end.as_deref().and_then(parse_timestamp_millis) {
        clauses.push("timestamp_ms <= ?".to_string());
        params.push(SqlValue::Integer(end));
    }
    for (col, val) in [
        (USAGE_DISPLAY_MODEL_SQL, query.model.as_deref()),
        ("provider", query.provider.as_deref()),
        ("source", query.source.as_deref()),
        ("api_key_hash", query.api_key_hash.as_deref()),
    ] {
        if let Some(v) = val.map(str::trim).filter(|v| !v.is_empty()) {
            clauses.push(format!("{col} = ? COLLATE NOCASE"));
            params.push(SqlValue::Text(v.to_string()));
        }
    }
    if let Some(upstream) = query.upstream.as_deref().filter(|v| !v.is_empty()) {
        if let Some(group) = upstream.strip_prefix("group:") {
            match serde_json::from_str::<Vec<String>>(group) {
                Ok(keys) if !keys.is_empty() && keys.iter().all(|k| k.starts_with("auth:")) => {
                    clauses.push(format!("({USAGE_UPSTREAM_SQL}) IN (SELECT value FROM json_each(?))"));
                    params.push(SqlValue::Text(group.to_string()));
                }
                _ => clauses.push("0 = 1".to_string()),
            }
        } else {
            clauses.push(format!("({USAGE_UPSTREAM_SQL}) = ?"));
            params.push(SqlValue::Text(upstream.to_string()));
        }
    }
    if let Some(canceled) = query.canceled {
        clauses.push("canceled = ?".to_string());
        params.push(SqlValue::Integer(i64::from(canceled)));
    }
    if let Some(failed) = query.failed {
        clauses.push(if failed { "failed != 0 AND canceled = 0" } else { "failed = 0" }.to_string());
    }
    UsageSqlFilter {
        clause: if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) },
        params,
    }
}

// =============================================================================
// RPC Commands (all signatures & JSON shapes preserved 100%)
// =============================================================================

async fn run_sourced_query<T: Send + 'static>(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    f: impl FnOnce(&mut Connection, &GuiConfigFile, &HashMap<String, sources::Source>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    scoped_usage(remote, target_revision, || async move {
        let config = if usage_target().is_some() { GuiConfigFile::default() } else { gui_config_state.snapshot()? };
        let metadata = sources::fetch(&config).await;
        run_usage_task(move || {
            with_usage_database(|conn| {
                let registry = sources::resolve(conn, metadata)?;
                f(conn, &config, &registry)
            })
        }).await
    }).await
}

async fn run_storage_mutation(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    app: crate::runtime::AppHandle,
    mutate: impl FnOnce(&mut Connection) -> Result<u64, String> + Send + 'static,
) -> Result<UsageStorageSettings, String> {
    scoped_usage(remote, target_revision, || async move {
        let settings = run_usage_task(move || {
            let root = usage_root_dir()?;
            evict_usage_database_pool(&root);
            let mut conn = open_usage_database_at(&root)?;
            let deleted = mutate(&mut conn)?;
            load_usage_storage_settings(&conn, &root, deleted)
        }).await?;
        app.state::<UsageCollectorState>().set_total_records(settings.total_records);
        if settings.deleted_records > 0 {
            emit_usage_updated(&app, Local::now().to_rfc3339());
        }
        Ok(settings)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_collector_status(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    state: crate::runtime::State<'_, UsageCollectorState>,
) -> Result<UsageCollectorStatus, String> {
    scoped_usage(remote, target_revision, || async move { state.status() }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_overview(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    query: UsageQuery,
) -> Result<UsageOverview, String> {
    scoped_usage(remote, target_revision, || async move {
        run_usage_task(move || with_usage_database(|conn| load_usage_overview(conn, &query))).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_pricing(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    query: UsageQuery,
) -> Result<UsagePricing, String> {
    scoped_usage(remote, target_revision, || async move {
        run_usage_task(move || with_usage_database(|conn| load_usage_pricing(conn, &query))).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_model_price(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    mut price: ModelPrice,
) -> Result<(), String> {
    scoped_usage(remote, target_revision, || async move {
        price.model = price.model.trim().to_string();
        price.source = "manual".to_string();
        price.source_model_id.clear();
        price.updated_at_ms = Local::now().timestamp_millis();
        run_usage_task(move || with_usage_database(|conn| upsert_model_price(conn, &price))).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn delete_usage_model_price(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    model: String,
) -> Result<(), String> {
    scoped_usage(remote, target_revision, || async move {
        run_usage_task(move || {
            with_usage_database(|conn| {
                conn.execute("DELETE FROM model_prices WHERE model = ?1 COLLATE NOCASE", params![model.trim()])
                    .map_err(db_err("Failed to delete model pricing"))?;
                bump_model_price_cache();
                Ok(())
            })
        }).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn preview_usage_model_prices(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    query: UsageQuery,
    source: String,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<ModelPriceSyncPreview, String> {
    scoped_usage(remote, target_revision, || async move {
        let (source_name, source_url) = match source.as_str() {
            "models-dev" => ("Models.dev", MODEL_PRICE_SYNC_URL),
            "litellm" => ("LiteLLM", LITELLM_PRICE_SYNC_URL),
            _ => return Err("Unsupported pricing source".to_string()),
        };
        let config = gui_config_state.snapshot()?;
        let builder = reqwest::Client::builder()
            .user_agent("EasyCLIProxyAPI/0.2.97")
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(60));
        let client = apply_configured_proxy(builder, config.proxy_url.trim())
            .map_err(|e| format!("Failed to configure pricing synchronization proxy: {e}"))?
            .build().map_err(|e| format!("Failed to create pricing synchronization client: {e}"))?;
        let content = fetch_model_price_catalog(&client, source_name, source_url).await?;
        let now = Local::now().timestamp_millis();
        let remote_prices = if source == "models-dev" {
            parse_models_dev_prices(&content, now)?
        } else {
            parse_litellm_prices(&content, now)?
        };
        run_usage_task(move || {
            with_usage_database(|conn| {
                let models = collect_price_preview_models(conn, &query)?;
                Ok(build_model_price_preview(&models, &remote_prices, source_name, source_url))
            })
        }).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn apply_usage_model_prices(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    prices: Vec<ModelPrice>,
) -> Result<ModelPriceSyncResult, String> {
    scoped_usage(remote, target_revision, || async move {
        let mut seen = HashSet::new();
        for price in &prices {
            validate_model_price(price)?;
            if !matches!(price.source.as_str(), "models.dev" | "litellm-sync") || price.source_model_id.trim().is_empty() {
                return Err("Invalid pricing synchronization source".to_string());
            }
            if !seen.insert(price.model.to_ascii_lowercase()) {
                return Err(format!("Duplicate model pricing: {}", price.model));
            }
        }
        run_usage_task(move || {
            with_usage_database(|conn| {
                let tx = conn.transaction().map_err(db_err("Failed to begin saving model pricing"))?;
                let now = Local::now().timestamp_millis();
                for mut price in prices.iter().cloned() {
                    price.model = price.model.trim().to_string();
                    price.updated_at_ms = now;
                    upsert_model_price(&tx, &price)?;
                }
                tx.commit().map_err(db_err("Failed to commit model pricing"))?;
                bump_model_price_cache();
                Ok(ModelPriceSyncResult { imported: prices.len() })
            })
        }).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_analysis(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    query: UsageQuery,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<UsageAnalysis, String> {
    run_sourced_query(remote, target_revision, gui_config_state, move |conn, config, registry| {
        let mut analysis = load_usage_analysis_with_notes(conn, &query, config, &HashMap::new())?;
        sources::apply_analysis(&mut analysis, registry);
        Ok(analysis)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_events(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    query: UsageQuery,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<UsageEventPage, String> {
    run_sourced_query(remote, target_revision, gui_config_state, move |conn, config, registry| {
        let mut events = load_usage_events_with_notes(conn, &query, config, &HashMap::new())?;
        sources::apply_events(&mut events, registry, config);
        Ok(events)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_events_export(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    path: String,
    contents: String,
) -> Result<(), String> {
    scoped_usage(remote, target_revision, || async move {
        crate::runtime::async_runtime::spawn_blocking(move || write_usage_events_export(&path, &contents))
            .await
            .map_err(|e| format!("Failed to save usage export: {e}"))?
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn repair_usage_cache_records(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
) -> Result<UsageRepairResult, String> {
    scoped_usage(remote, target_revision, || async move {
        run_usage_task(|| repair_usage_cache_records_at(&usage_root_dir()?)).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_storage_settings(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
) -> Result<UsageStorageSettings, String> {
    scoped_usage(remote, target_revision, || async move {
        run_usage_task(|| {
            let root = usage_root_dir()?;
            with_usage_database_at(&root, |conn| load_usage_storage_settings(conn, &root, 0))
        }).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_storage_settings(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    app: crate::runtime::AppHandle,
    max_database_size_mb: u64,
) -> Result<UsageStorageSettings, String> {
    run_storage_mutation(remote, target_revision, app, move |conn| {
        save_usage_database_limit(conn, max_database_size_mb)?;
        enforce_usage_database_limit_with_cooldown(conn, false)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn shrink_usage_database(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: u32,
    app: crate::runtime::AppHandle,
    target_database_size_mb: u64,
) -> Result<UsageStorageSettings, String> {
    run_storage_mutation(remote, target_revision, app, move |conn| {
        shrink_usage_database_to_mb(conn, target_database_size_mb)
    }).await
}

// =============================================================================
// Analysis / Events / Export / Helpers
// =============================================================================

#[cfg(test)]
fn load_usage_analysis(connection: &Connection, query: &UsageQuery, config: &GuiConfigFile) -> Result<UsageAnalysis, String> {
    load_usage_analysis_with_notes(connection, query, config, &HashMap::new())
}

fn usage_upstream_label(config: &GuiConfigFile, provider: &str, source: &str, _auth_index: &str) -> String {
    let trimmed = source.trim();
    if !trimmed.is_empty() && !config.api_keys.iter().any(|e| e.key == trimmed) {
        return usage_source_display(config, provider, source);
    }
    if provider.trim().is_empty() { "Unknown source".to_string() } else { provider.trim().to_string() }
}

fn sorted_usage_categories(categories: HashMap<String, UsageCategory>) -> Vec<UsageCategory> {
    let mut list: Vec<_> = categories.into_values().collect();
    list.sort_by(|l, r| r.tokens.cmp(&l.tokens).then_with(|| r.requests.cmp(&l.requests)).then_with(|| l.key.cmp(&r.key)));
    list
}

#[cfg(test)]
fn load_source_categories(connection: &Connection, query: &UsageQuery, config: &GuiConfigFile) -> Result<Vec<UsageCategory>, String> {
    let mut categories = load_simple_categories(connection, query, "source", "Unknown source")?;
    for c in &mut categories {
        c.label = usage_source_display(config, "", &c.key);
    }
    Ok(categories)
}

#[cfg(test)]
fn load_simple_categories(connection: &Connection, query: &UsageQuery, column: &str, fallback: &str) -> Result<Vec<UsageCategory>, String> {
    let filter = build_usage_filter(query);
    let sql = format!(
        "SELECT COALESCE(NULLIF(TRIM({column}), ''), ?), COUNT(*), \
         COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0), COALESCE(SUM(total_tokens), 0) \
         FROM usage_events{} GROUP BY 1 ORDER BY 4 DESC, 2 DESC",
        filter.clause
    );
    let mut values = Vec::with_capacity(filter.params.len() + 1);
    values.push(SqlValue::Text(fallback.to_string()));
    values.extend(filter.params);
    query_vec(connection, &sql, params_from_iter(values.iter()), "Failed to read SQLite usage analytics", |r| {
        let key: String = r.get(0)?;
        Ok(UsageCategory { label: key.clone(), key, requests: from_sql_i64(r.get(1)?), failures: from_sql_i64(r.get(2)?), tokens: from_sql_i64(r.get(3)?) })
    })
}

#[cfg(test)]
fn load_api_key_categories(connection: &Connection, query: &UsageQuery) -> Result<Vec<UsageCategory>, String> {
    let filter = build_usage_filter(query);
    let sql = format!(
        "SELECT COALESCE(NULLIF(TRIM(api_key_hash), ''), 'Unrecorded key'), MAX(TRIM(api_key_remark)), MAX(TRIM(api_key_display)), \
         COUNT(*), COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0), COALESCE(SUM(total_tokens), 0) \
         FROM usage_events{} GROUP BY 1 ORDER BY 6 DESC, 4 DESC",
        filter.clause
    );
    query_vec(connection, &sql, params_from_iter(filter.params.iter()), "Failed to read SQLite API Key usage analytics", |r| {
        Ok(UsageCategory {
            key: r.get(0)?,
            label: api_key_category_label(r.get(1)?, r.get(2)?),
            requests: from_sql_i64(r.get(3)?),
            failures: from_sql_i64(r.get(4)?),
            tokens: from_sql_i64(r.get(5)?),
        })
    })
}

fn write_usage_events_export(path: &str, contents: &str) -> Result<(), String> {
    let path = validated_usage_export_path(path)?;
    fs::write(&path, contents.as_bytes()).map_err(|e| format!("Failed to write usage export {}: {e}", path.display()))
}

fn validated_usage_export_path(path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("Usage export path is invalid".to_string());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Usage export path must be an absolute file path".to_string());
    }
    if path.file_name().is_none_or(|n| n.is_empty()) {
        return Err("Usage export path must include a file name".to_string());
    }
    if path.is_dir() {
        return Err("Usage export path is a directory".to_string());
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or_else(|| "Usage export path has no directory".to_string())?;
    if !parent.is_dir() {
        return Err(format!("Usage export directory does not exist: {}", parent.display()));
    }
    Ok(path)
}

fn load_usage_events_with_notes(
    connection: &Connection,
    query: &UsageQuery,
    config: &GuiConfigFile,
    _notes: &HashMap<String, String>,
) -> Result<UsageEventPage, String> {
    let filter = build_usage_filter(query);
    let total = count_usage_events_for_query(connection, query, &filter)?;
    let page_size = query.page_size.unwrap_or(50).clamp(1, 5_000);
    let total_pages = total.div_ceil(page_size).max(1);
    let page = query.page.unwrap_or(1).clamp(1, total_pages);
    let offset = (page - 1).saturating_mul(page_size);

    let sql = format!(
        "SELECT event_key, timestamp, latency_ms, ttft_ms, source, auth_index, failed, \
         provider, model, alias, reasoning_effort, service_tier, response_service_tier, \
         executor_type, endpoint, auth_type, api_key_hash, api_key_display, api_key_remark, \
         request_id, api_group_key, client_ip, x_forwarded_for, user_agent, generate, \
         cached_tokens, collector_source, input_tokens, output_tokens, reasoning_tokens, \
         cache_read_tokens, cache_creation_tokens, total_tokens, canceled, failure_status, \
         failure_body, id, response_model \
         FROM usage_events{} ORDER BY timestamp_ms DESC, id DESC LIMIT ? OFFSET ?",
        filter.clause
    );
    let mut values = filter.params;
    values.push(SqlValue::Integer(page_size as i64));
    values.push(SqlValue::Integer(offset.min(i64::MAX as usize) as i64));
    let mut items = query_vec(connection, &sql, params_from_iter(values.iter()), "Failed to read SQLite usage events", usage_record_from_row)?;
    let prices = load_model_price_index(connection)?;
    let current_key_labels = usage_api_key_labels(config);
    let configured_keys: HashSet<&str> = config.api_keys.iter().map(|e| e.key.as_str()).collect();
    let mut source_hashes = HashMap::<String, String>::new();
    for item in &mut items {
        if let Some((remark, display)) = current_key_labels.get(&item.api_key_hash) {
            item.api_key_remark = remark.clone();
            item.api_key_display = display.clone();
        }
        let trimmed_source = item.source.trim();
        let source_is_client_key = configured_keys.contains(trimmed_source)
            || (!trimmed_source.is_empty()
                && !item.api_key_hash.is_empty()
                && source_hashes.entry(trimmed_source.to_string()).or_insert_with(|| hash_text(trimmed_source)).as_str() == item.api_key_hash);
        item.source_display = if item.auth_index.trim().is_empty() && !trimmed_source.is_empty() && !source_is_client_key {
            usage_source_display(config, &item.provider, &item.source)
        } else {
            usage_upstream_label(config, &item.provider, if source_is_client_key { "" } else { &item.source }, &item.auth_index)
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
        generate: r.get::<_, i64>(24)? != 0, cached_tokens: from_sql_i64(r.get(25)?), collector_source: r.get(26)?,
        tokens: UsageTokenStats {
            input_tokens: from_sql_i64(r.get(27)?), output_tokens: from_sql_i64(r.get(28)?),
            reasoning_tokens: from_sql_i64(r.get(29)?), cache_read_tokens: from_sql_i64(r.get(30)?),
            cache_creation_tokens: from_sql_i64(r.get(31)?), total_tokens: from_sql_i64(r.get(32)?),
        },
    })
}

fn total_usage_records() -> Result<u64, String> {
    with_usage_database(|conn| {
        conn.query_row("SELECT COUNT(*) FROM usage_events", [], |r| r.get::<_, i64>(0))
            .map(from_sql_i64)
            .map_err(db_err("Failed to count total SQLite usage records"))
    })
}

fn query_window_minutes(query: &UsageQuery, first: Option<i64>, last: Option<i64>) -> f64 {
    let start = query.start.as_deref().and_then(parse_timestamp_millis).or(first).unwrap_or(0);
    let end = query.end.as_deref().and_then(parse_timestamp_millis).or(last).unwrap_or(start);
    ((end.saturating_sub(start)) as f64 / 60_000.0).max(1.0)
}

pub(crate) fn usage_root_dir() -> Result<PathBuf, String> {
    Ok(database_root(core_base_dir()?.join(USAGE_DIR_NAME), usage_target().as_ref()))
}

pub fn database_root(root: PathBuf, target: Option<&crate::remote_cpa::Target>) -> PathBuf {
    match target { Some(t) => root.join("instances").join(t.usage_id()), None => root }
}

pub fn usage_database_path() -> Result<PathBuf, String> {
    Ok(usage_root_dir()?.join(USAGE_DATABASE_FILE))
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) async fn fixture_usage_totals(
    base: &Path,
    external: Option<&crate::remote_cpa::Target>,
    config: &GuiConfigFile,
    collect: bool,
) -> Result<(u64, u64), String> {
    let root = database_root(base.to_owned(), external);
    initialize_usage_storage_at(&root)?;
    if collect {
        if let Some(target) = external {
            collect_external_batch(&root, target, config).await?;
        } else {
            persist_queue_items_from_source(&root, HTTP_USAGE_QUEUE_SOURCE, fetch_usage_queue(config).await?, config)?;
        }
    }
    let ov = load_usage_overview(&open_usage_database_at(&root)?, &UsageQuery::default())?;
    Ok((ov.total_requests, ov.total_tokens))
}

fn record_local_hour(record: &UsageRecord) -> String {
    DateTime::parse_from_rfc3339(&record.timestamp)
        .ok()
        .map(|ts| ts.with_timezone(&Local).format("%Y-%m-%d-%H").to_string())
        .unwrap_or_else(|| Local::now().format("%Y-%m-%d-%H").to_string())
}

fn record_timestamp_millis(record: &UsageRecord) -> i64 { parse_timestamp_millis(&record.timestamp).unwrap_or(0) }
fn parse_timestamp_millis(value: &str) -> Option<i64> { DateTime::parse_from_rfc3339(value).ok().map(|ts| ts.timestamp_millis()) }
fn to_sql_i64(value: u64) -> i64 { value.min(i64::MAX as u64) as i64 }
fn from_sql_i64(value: i64) -> u64 { value.max(0) as u64 }
fn unique_file_stamp() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) }

fn string_field(object: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    object.get(key).and_then(|v| match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }).filter(|s| !s.is_empty())
}

fn u64_field(object: &serde_json::Map<String, Value>, key: &str) -> u64 { optional_u64_field(object, key).unwrap_or(0) }

fn optional_u64_field(object: &serde_json::Map<String, Value>, key: &str) -> Option<u64> {
    object.get(key).and_then(|v| {
        v.as_u64().or_else(|| v.as_i64().map(|n| n.max(0) as u64)).or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
    })
}

fn parse_token_breakdown(
    object: &serde_json::Map<String, Value>,
    tokens_object: Option<&serde_json::Map<String, Value>>,
    cache_read_present: bool,
) -> Option<TokenBreakdownValues> {
    let bd = object.get("token_breakdown")?.as_object()?;
    if bd.get("schema_version").and_then(Value::as_u64) != Some(2) {
        return None;
    }
    let quality = TokenQuality::parse(bd.get("quality").and_then(Value::as_str));
    if quality == TokenQuality::Unknown {
        return None;
    }
    let (input, output) = (bd.get("input")?.as_object()?, bd.get("output")?.as_object()?);
    let f = |scope: &serde_json::Map<String, Value>, key: &str| scope.get(key)?.as_u64();
    let parsed = TokenBreakdownValues {
        input_total: f(input, "total_tokens")?, uncached: f(input, "uncached_tokens")?,
        cache_read: f(input, "cache_read_tokens")?, cache_write: f(input, "cache_write_tokens")?,
        output_total: f(output, "total_tokens")?, non_reasoning: f(output, "non_reasoning_tokens")?,
        reasoning: f(output, "reasoning_tokens")?, total: f(bd, "total_tokens")?,
        unclassified: f(bd, "unclassified_tokens")?, quality,
    };
    let (raw_in, raw_out, raw_reason, raw_cr, raw_cw, raw_tot) = (
        token_u64(tokens_object, "input_tokens"), token_u64(tokens_object, "output_tokens"),
        token_u64(tokens_object, "reasoning_tokens"), token_u64(tokens_object, "cache_read_tokens"),
        token_u64(tokens_object, "cache_creation_tokens"), token_u64(tokens_object, "total_tokens"),
    );
    let matches = (raw_tot == 0 || raw_tot == parsed.total)
        && (raw_in == parsed.input_total || raw_in == parsed.uncached)
        && (raw_out == parsed.output_total || raw_out == parsed.non_reasoning)
        && raw_reason == parsed.reasoning
        && (!(cache_read_present || raw_cr != 0) || raw_cr == parsed.cache_read)
        && raw_cw == parsed.cache_write;
    matches.then_some(parsed)
}

fn token_u64(object: Option<&serde_json::Map<String, Value>>, key: &str) -> u64 {
    object.map(|o| u64_field(o, key)).unwrap_or(0)
}

fn token_was_negative(object: Option<&serde_json::Map<String, Value>>, key: &str) -> bool {
    object.and_then(|o| o.get(key))
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok())))
        .is_some_and(|v| v < 0)
}

fn hash_text(value: &str) -> String {
    if value.is_empty() { String::new() } else { format!("{:x}", Sha256::digest(value.as_bytes())) }
}

fn mask_api_key(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    let count = value.chars().count();
    if count <= 8 {
        return format!("{}••••", value.chars().take(2).collect::<String>());
    }
    format!("{}••••{}", value.chars().take(4).collect::<String>(), value.chars().skip(count - 4).collect::<String>())
}

fn usage_api_key_labels(config: &GuiConfigFile) -> HashMap<String, (String, String)> {
    config.api_keys.iter().map(|e| (hash_text(&e.key), (e.remark.trim().to_string(), mask_api_key(&e.key)))).collect()
}

fn api_key_category_label(remark: String, display: String) -> String {
    if !remark.is_empty() { remark } else if !display.is_empty() { mask_api_key(&display) } else { "Unrecorded key".to_string() }
}

fn usage_source_display(config: &GuiConfigFile, provider: &str, source: &str) -> String {
    let source = source.trim();
    if source.is_empty() {
        return "Unknown source".to_string();
    }
    if let Some(remark) = config.api_access_remark_for_source(provider, source) {
        return remark.to_string();
    }
    let looks_like_secret = !source.contains('@') && !source.chars().any(char::is_whitespace)
        && (source.starts_with("sk-") || source.starts_with("AIza") || source.starts_with("key-") || source.chars().count() >= 48);
    if looks_like_secret { mask_api_key(source) } else { source.to_string() }
}

#[cfg(test)]
mod save_usage_events_export_tests {
    use super::{validated_usage_export_path, write_usage_events_export};
    use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!("cpa-usage-export-{}-{label}-{stamp}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path { &self.0 }
    }
    impl Drop for TempDir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    #[test]
    fn writes_the_selected_csv_and_replaces_an_existing_file() {
        let dir = TempDir::new("write");
        let path = dir.path().join("usage.csv");
        fs::write(&path, "old").unwrap();
        write_usage_events_export(&path.to_string_lossy(), "\u{feff}id\r\n1").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}id\r\n1");
    }

    #[test]
    fn rejects_relative_paths_missing_directories_and_directories() {
        let dir = TempDir::new("reject");
        assert!(validated_usage_export_path("usage.csv").is_err());
        assert!(validated_usage_export_path(&dir.path().to_string_lossy()).is_err());
        assert!(write_usage_events_export(&dir.path().join("missing/usage.csv").to_string_lossy(), "id").is_err());
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod idle_poll_tests {
    use super::idle_poll_seconds;

    #[test]
    fn idle_poll_backs_off_and_caps_at_three_seconds() {
        assert_eq!(idle_poll_seconds(1), 1);
        assert_eq!(idle_poll_seconds(2), 2);
        assert_eq!(idle_poll_seconds(3), 3);
        assert_eq!(idle_poll_seconds(u32::MAX), 3);
    }
}
