mod client_agent;
mod resp;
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
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

use self::{
    resp::{pull_usage_queue, UsageSubscription},
    token::{
        normalize as normalize_keeper_tokens, ClampedTokenFields, TokenBreakdownValues,
        TokenQuality, TokenValues as KeeperTokenValues,
    },
};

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

fn emit_usage_updated(app: &crate::runtime::AppHandle, collected_at: String) {
    // #493: collection persists in Rust while hidden; do not keep feeding JS
    // events into the suspended WebView. The UI fetches current data on resume.
    if app.host().is_ui_active() {
        let _ = app.emit_to("main", USAGE_UPDATED_EVENT, collected_at);
    }
}
const USAGE_SCHEMA_VERSION: u8 = 1;
const USAGE_DATABASE_SCHEMA_VERSION: i64 = 7;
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
const TOKENS_PER_PRICE_UNIT: f64 = 1_000_000.0;
const LONG_CONTEXT_INPUT_TOKEN_THRESHOLD: u64 = 272_000;
const GROK_47_LONG_CONTEXT_INPUT_TOKEN_THRESHOLD: u64 = 200_000;
const GROK_47_MODEL_SQL: &str = concat!(
    "(LOWER(TRIM(model)) = 'grok-4.7'",
    " OR LOWER(TRIM(model)) LIKE 'grok-4.7-%'",
    " OR LOWER(TRIM(model)) LIKE '%/grok-4.7'",
    " OR LOWER(TRIM(model)) LIKE '%/grok-4.7-%')"
);
const BUNDLED_MODEL_PRICE_CATALOG: &str = include_str!("../../../resources/model_prices.json");
const MODEL_PRICE_SYNC_URL: &str = "https://models.dev/api.json";
const LITELLM_PRICE_SYNC_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const MODEL_PRICE_SYNC_MAX_BYTES: usize = 16 * 1024 * 1024;
const MODEL_PRICE_SYNC_ATTEMPTS: usize = 2;
const MODEL_CAPABILITY_SYNC_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;
const USAGE_DISPLAY_MODEL_SQL: &str =
    "COALESCE(NULLIF(TRIM(alias), ''), NULLIF(TRIM(model), ''), 'unknown')";

use crate::remote_cpa::USAGE_TARGET;

static COLLECTOR_SLOT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static USAGE_PHYSICAL_VACUUM_COOLDOWNS: LazyLock<Mutex<HashMap<PathBuf, (Instant, u64)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(test)]
static USAGE_FULL_VACUUM_COUNTS: LazyLock<Mutex<HashMap<PathBuf, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(test)]
static USAGE_INCREMENTAL_VACUUM_COUNTS: LazyLock<Mutex<HashMap<PathBuf, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn usage_target() -> Option<crate::remote_cpa::Target> {
    crate::remote_cpa::USAGE_TARGET
        .try_with(Clone::clone)
        .ok()
        .flatten()
}

static USAGE_QUERY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

async fn run_usage_task<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let target = usage_target();
    let permit = USAGE_QUERY_SLOTS
        .acquire()
        .await
        .map_err(|error| error.to_string())?;
    crate::runtime::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        USAGE_TARGET.sync_scope(target, || { if usage_target().is_some() { initialize_usage_storage()?; } task() })
    })
    .await
    .map_err(|error| format!("Usage records background task failed: {error}"))?
}

pub struct UsageCollectorState {
    inner: Mutex<UsageCollectorInner>,
}

struct UsageCollectorInner {
    token: Option<CancellationToken>,
    statuses: HashMap<Option<String>, UsageCollectorStatus>,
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

impl Default for UsageCollectorState {
    fn default() -> Self {
        Self {
            inner: Mutex::new(UsageCollectorInner {
                token: None,
                statuses: HashMap::new(),
            }),
        }
    }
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
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    reasoning_tokens: u64,
    #[serde(default)]
    cache_read_tokens: u64,
    #[serde(default)]
    cache_creation_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct UsageRecord {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    row_id: Option<String>,
    timestamp: String,
    #[serde(default)]
    latency_ms: u64,
    #[serde(default)]
    ttft_ms: Option<u64>,
    #[serde(default)]
    source: String,
    #[serde(default)]
    source_display: String,
    #[serde(default)]
    auth_index: String,
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    canceled: bool,
    #[serde(default)]
    failure_status: u16,
    #[serde(default)]
    failure_body: String,
    #[serde(default)]
    provider: String,
    #[serde(default, skip_serializing)]
    api_group_key: String,
    #[serde(default)]
    model: String,
    #[serde(default, alias = "responseModel")]
    response_model: String,
    // Derived from the active price catalog when reading a page; never trust imported estimates.
    #[serde(default, skip_deserializing)]
    cost: Option<UsageRecordCost>,
    #[serde(default)]
    alias: String,
    #[serde(default, skip_serializing)]
    client_ip: Option<String>,
    #[serde(default, skip_serializing)]
    x_forwarded_for: Option<String>,
    #[serde(
        default,
        rename(serialize = "client_agent"),
        alias = "client_agent",
        skip_serializing_if = "Option::is_none",
        serialize_with = "client_agent::serialize",
        deserialize_with = "client_agent::deserialize"
    )]
    user_agent: Option<String>,
    #[serde(default)]
    reasoning_effort: String,
    #[serde(default)]
    service_tier: String,
    #[serde(default)]
    response_service_tier: String,
    #[serde(default)]
    executor_type: String,
    #[serde(default)]
    endpoint: String,
    #[serde(default)]
    auth_type: String,
    #[serde(default)]
    api_key_hash: String,
    #[serde(default)]
    api_key_display: String,
    #[serde(default)]
    api_key_remark: String,
    #[serde(default)]
    request_id: String,
    #[serde(default = "default_usage_generate", skip_serializing)]
    generate: bool,
    #[serde(default, skip_serializing)]
    cached_tokens: u64,
    #[serde(default, skip_serializing)]
    collector_source: String,
    #[serde(default)]
    tokens: UsageTokenStats,
}

#[derive(Clone, Serialize)]
struct UsageRecordCost {
    total: f64,
    pricing_model: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyUsageHourFile {
    schema_version: u8,
    records: Vec<UsageRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyUsageInboxFile {
    schema_version: u8,
    records: Vec<UsageRecord>,
}

#[derive(Clone, Default, Deserialize)]
pub(crate) struct UsageQuery {
    #[serde(default)]
    speed_mode: Option<String>,
    #[serde(default)]
    start: Option<String>,
    #[serde(default)]
    end: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    upstream: Option<String>,
    #[serde(default)]
    api_key_hash: Option<String>,
    #[serde(default)]
    failed: Option<bool>,
    #[serde(default)]
    canceled: Option<bool>,
    #[serde(default)]
    page: Option<usize>,
    #[serde(default)]
    page_size: Option<usize>,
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

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPrice {
    model: String,
    pub prompt: f64,
    pub completion: f64,
    pub cache_read: f64,
    pub cache_creation: f64,
    prompt_configured: bool,
    completion_configured: bool,
    cache_read_configured: bool,
    cache_creation_configured: bool,
    source: String,
    source_model_id: String,
    updated_at_ms: i64,
}

pub use ecpa_core::model_capabilities::{
    canonical_model_tail, find_model_capabilities, normalized_model_tail, ModelCapabilities,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelPriceCatalog {
    schema_version: u8,
    #[serde(default)]
    updated_at: String,
    models: HashMap<String, CatalogModelPrice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogModelPrice {
    input_per_1_m: f64,
    output_per_1_m: f64,
    #[serde(default)]
    cache_read_per_1_m: Option<f64>,
    #[serde(default)]
    cache_creation_per_1_m: Option<f64>,
}

#[derive(Default)]
struct CostTokens {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_creation: u64,
    long_input: u64,
    long_output: u64,
    long_cache_read: u64,
    long_cache_creation: u64,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsagePricing {
    rows: Vec<UsagePriceRow>,
    total_cost: f64,
    total_requests: u64,
    priced_requests: u64,
    saved_prices: usize,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct UsagePriceRow {
    model: String,
    requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_creation_tokens: u64,
    total_tokens: u64,
    estimated_cost: f64,
    price: Option<ModelPrice>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelPriceSyncResult {
    imported: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelPriceSyncPreview {
    source: String,
    source_url: String,
    matches: Vec<ModelPrice>,
    unmatched: Vec<String>,
}

struct UsageCostGroup {
    model: String,
    alias: String,
    service_tier: String,
    response_service_tier: String,
    executor_type: String,
    provider: String,
    auth_type: String,
    requests: u64,
    tokens: CostTokens,
    total_tokens: u64,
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
    #[serde(flatten)]
    category: UsageCategory,
    provider: String,
    #[serde(rename = "isDefault")]
    is_default: bool,
}

// Old records without an identity can only be grouped by route, never by a
// raw source value that could contain an upstream or client secret.
const USAGE_UPSTREAM_SQL: &str = "CASE WHEN TRIM(auth_index) != '' THEN 'auth:' || TRIM(auth_index) ELSE 'provider:' || TRIM(provider) END";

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
            inner.statuses.insert(usage_target().map(|target| target.usage_id()), status);
        }
    }

    fn set_total_records(&self, total_records: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.statuses.entry(usage_target().map(|target| target.usage_id())).or_insert_with(UsageCollectorStatus::waiting).total_records = total_records;
        }
    }

    fn apply_record_changes(&self, inserted: usize, deleted: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            let status = inner.statuses.entry(usage_target().map(|target| target.usage_id())).or_insert_with(UsageCollectorStatus::waiting);
            status.total_records = status.total_records
                .saturating_add(inserted as u64)
                .saturating_sub(deleted);
        }
    }

    fn status(&self) -> Result<UsageCollectorStatus, String> {
        self.inner
            .lock()
            .map(|inner| inner.statuses.get(&usage_target().map(|target| target.usage_id())).cloned().unwrap_or_else(UsageCollectorStatus::waiting))
            .map_err(|_| "Usage collection status lock is poisoned".to_string())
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
    let legacy = executable_dir()?.join(USAGE_DIR_NAME);
    migrate_usage_storage_directory(&legacy, target)
}

#[cfg(not(target_os = "macos"))]
fn migrate_legacy_usage_storage(target: &Path) -> Result<(), String> {
    let _ = target;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn migrate_usage_storage_directory(source: &Path, target: &Path) -> Result<(), String> {
    if source == target || !source.is_dir() || target.exists() {
        return Ok(());
    }
    let target_parent = target
        .parent()
        .ok_or_else(|| "Usage records target directory has no parent directory".to_string())?;
    fs::create_dir_all(target_parent)
        .map_err(|error| format!("Failed to create usage records migration target directory: {error}"))?;
    if fs::rename(source, target).is_ok() {
        return Ok(());
    }

    if let Err(error) = copy_usage_storage_directory(source, target) {
        let _ = fs::remove_dir_all(target);
        return Err(format!("Failed to migrate legacy usage records: {error}"));
    }
    if let Err(error) = fs::remove_dir_all(source) {
        eprintln!(
            "Legacy usage records were copied, but the original directory could not be cleaned up {}: {error}",
            source.display()
        );
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn copy_usage_storage_directory(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|error| format!("Failed to create usage records directory: {error}"))?;
    let entries = fs::read_dir(source).map_err(|error| format!("Failed to read legacy usage records: {error}"))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("Failed to read legacy usage record entry: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("Failed to read legacy usage record entry type: {error}"))?;
        let destination = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_usage_storage_directory(&entry.path(), &destination)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &destination)
                .map_err(|error| format!("Failed to copy legacy usage records: {error}"))?;
        } else {
            return Err(format!(
                "Legacy usage records contain an unsupported file type: {}",
                entry.path().display()
            ));
        }
    }
    Ok(())
}

pub fn initialize_usage_storage_at(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|error| format!("Failed to create usage records directory: {error}"))?;
    let mut connection = open_usage_database_at(root)?;
    // Brand-new databases enable incremental auto_vacuum before the first page
    // is allocated so future physical reclamation stays O(reclaimed pages).
    // Existing databases are left untouched here to guarantee zero-cost upgrades.
    if usage_database_page_count(&connection)? == 0 {
        connection
            .pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .map_err(|error| format!("Failed to enable SQLite incremental auto_vacuum: {error}"))?;
    }
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .map_err(|error| format!("Failed to enable SQLite WAL: {error}"))?;
    migrate_usage_database(&mut connection, root)?;
    migrate_legacy_json_storage(&mut connection, root)?;
    cleanup_usage_inbox(&connection, Local::now())?;
    enforce_usage_database_limit(&mut connection).map(|_| ())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn repair_usage_cache_records(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, ) -> Result<UsageRepairResult, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        run_usage_task(|| repair_usage_cache_records_at(&usage_root_dir()?)).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_storage_settings(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, ) -> Result<UsageStorageSettings, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        run_usage_task(|| {
            let root = usage_root_dir()?;
            let connection = open_usage_database_at(&root)?;
            load_usage_storage_settings(&connection, &root, 0)
        })
        .await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_storage_settings(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, app: crate::runtime::AppHandle,
    max_database_size_mb: u64,) -> Result<UsageStorageSettings, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        let settings = run_usage_task(move || {
            let root = usage_root_dir()?;
            let mut connection = open_usage_database_at(&root)?;
            save_usage_database_limit(&connection, max_database_size_mb)?;
            let deleted = enforce_usage_database_limit_with_cooldown(&mut connection, false)?;
            load_usage_storage_settings(&connection, &root, deleted)
        })
        .await?;
        app.state::<UsageCollectorState>()
            .set_total_records(settings.total_records);
        if settings.deleted_records > 0 {
            emit_usage_updated(&app, Local::now().to_rfc3339());
        }
        Ok(settings)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn shrink_usage_database(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, app: crate::runtime::AppHandle,
    target_database_size_mb: u64,) -> Result<UsageStorageSettings, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        let settings = run_usage_task(move || {
            let root = usage_root_dir()?;
            let mut connection = open_usage_database_at(&root)?;
            let deleted = shrink_usage_database_to_mb(&mut connection, target_database_size_mb)?;
            load_usage_storage_settings(&connection, &root, deleted)
        })
        .await?;
        app.state::<UsageCollectorState>()
            .set_total_records(settings.total_records);
        if settings.deleted_records > 0 {
            emit_usage_updated(&app, Local::now().to_rfc3339());
        }
        Ok(settings)
    }).await
}

fn repair_usage_cache_records_at(root: &Path) -> Result<UsageRepairResult, String> {
    let mut connection = open_usage_database_at(root)?;
    let candidate_count: i64 = connection
        .query_row(
            r#"SELECT COUNT(*) FROM usage_events
               WHERE lower(trim(model)) = 'unknown'
                  OR (input_tokens > 0
                      AND cache_read_tokens + cache_creation_tokens > input_tokens
                      AND (lower(executor_type) = 'claudeexecutor'
                           OR lower(provider) = 'claude'
                           OR lower(provider) LIKE '%anthropic%'))"#,
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("Failed to check historical usage records for invalid rows: {error}"))?;

    if candidate_count <= 0 {
        return Ok(UsageRepairResult::default());
    }

    let backup_path = {
        let backup_dir = root.join(USAGE_BACKUP_DIR_NAME);
        fs::create_dir_all(&backup_dir)
            .map_err(|error| format!("Failed to create Claude usage record migration backup directory: {error}"))?;
        let backup_path = backup_dir.join(format!(
            "usage-before-history-repair-v2-{}.db",
            unique_file_stamp()
        ));
        connection
            .execute(
                "VACUUM INTO ?1",
                params![backup_path.to_string_lossy().to_string()],
            )
            .map_err(|error| format!("Failed to back up Claude usage records: {error}"))?;
        backup_path.to_string_lossy().to_string()
    };

    let transaction = connection
        .transaction()
        .map_err(|error| format!("Failed to begin Claude usage record migration transaction: {error}"))?;
    let migrated = transaction
        .execute(
            r#"UPDATE usage_events
               SET input_tokens = input_tokens + cache_read_tokens + cache_creation_tokens,
                   total_tokens = CASE
                       WHEN total_tokens = 0
                            OR total_tokens = input_tokens + output_tokens
                       THEN input_tokens + cache_read_tokens + cache_creation_tokens + output_tokens
                       ELSE total_tokens
                   END,
                   cached_tokens = MAX(cached_tokens, cache_read_tokens + cache_creation_tokens)
               WHERE input_tokens > 0
                 AND cache_read_tokens + cache_creation_tokens > input_tokens
                 AND lower(trim(model)) <> 'unknown'
                 AND (lower(executor_type) = 'claudeexecutor'
                      OR lower(provider) = 'claude'
                      OR lower(provider) LIKE '%anthropic%')"#,
            [],
        )
        .map_err(|error| format!("Failed to migrate Claude usage records: {error}"))?;
    let deleted = transaction
        .execute(
            "DELETE FROM usage_events WHERE lower(trim(model)) = 'unknown'",
            [],
        )
        .map_err(|error| format!("Failed to delete historical unknown records: {error}"))?;
    transaction
        .commit()
        .map_err(|error| format!("Failed to commit Claude usage record migration: {error}"))?;
    Ok(UsageRepairResult {
        scanned: candidate_count.max(0) as u64,
        repaired: migrated as u64,
        deleted: deleted as u64,
        backup_path: Some(backup_path),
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
                return Err(format!(
                    "Failed to migrate legacy usage records database; backup retained at {}: {error}",
                    backup_path.display()
                ));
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
    let legacy_columns = [
        "event_key",
        "timestamp_ms",
        "local_hour",
        "api_key_hash",
        "api_key_display",
        "api_key_remark",
    ];
    if !legacy_columns
        .iter()
        .all(|column| columns.contains(*column))
    {
        return Err("Unrecognized usage records database schema; automatic migration refused".to_string());
    }
    let keeper_columns = [
        "api_group_key",
        "model_alias",
        "client_ip",
        "x_forwarded_for",
        "user_agent",
        "generate",
        "cached_tokens",
        "collector_source",
    ];
    let keeper_column_count = keeper_columns
        .iter()
        .filter(|column| columns.contains(**column))
        .count();
    if keeper_column_count == 0 && !usage_table_exists(connection, "usage_inbox")? {
        return Ok(UsageDatabaseLayout::LegacyV2);
    }
    if keeper_column_count == keeper_columns.len()
        && usage_table_exists(connection, "usage_inbox")?
        && usage_table_exists(connection, "usage_aggregation_checkpoints")?
    {
        return Ok(UsageDatabaseLayout::CurrentV3);
    }
    Err("Incomplete usage records database migration detected; further modifications refused".to_string())
}

fn usage_table_exists(connection: &Connection, table: &str) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            params![table],
            |row| row.get::<_, i64>(0),
        )
        .map(|exists| exists != 0)
        .map_err(|error| format!("Failed to inspect SQLite table {table}: {error}"))
}

fn usage_table_columns(connection: &Connection, table: &str) -> Result<HashSet<String>, String> {
    let mut statement = connection
        .prepare("SELECT name FROM pragma_table_info(?1)")
        .map_err(|error| format!("Failed to prepare SQLite table schema read for {table}: {error}"))?;
    let columns = statement
        .query_map(params![table], |row| row.get::<_, String>(0))
        .map_err(|error| format!("Failed to read SQLite table schema {table}: {error}"))?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|error| format!("Failed to parse SQLite table schema {table}: {error}"))?;
    Ok(columns)
}

fn migrate_usage_event_key_uniqueness(connection: &mut Connection) -> Result<(), String> {
    let migrated = connection
        .query_row(
            "SELECT value FROM usage_metadata WHERE key = ?1",
            params![USAGE_EVENT_KEY_MIGRATION_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| format!("read usage event key migration state failed: {error}"))?;
    if migrated.is_some() {
        return Ok(());
    }

    let transaction = connection
        .transaction()
        .map_err(|error| format!("begin usage event key migration failed: {error}"))?;
    ensure_usage_event_key_non_unique_in_transaction(&transaction)?;
    transaction
        .execute(
            "INSERT INTO usage_metadata (key, value) VALUES (?1, ?2)",
            params![USAGE_EVENT_KEY_MIGRATION_KEY, Local::now().to_rfc3339()],
        )
        .map_err(|error| format!("record usage event key migration state failed: {error}"))?;
    transaction
        .commit()
        .map_err(|error| format!("commit usage event key migration failed: {error}"))
}

fn ensure_usage_event_key_non_unique_in_transaction(connection: &Connection) -> Result<(), String> {
    if !usage_table_exists(connection, "usage_events")? {
        return Ok(());
    }

    let unique_indexes = usage_event_key_unique_indexes(connection)?;
    if unique_indexes.is_empty() {
        create_usage_event_key_index(connection)?;
        return Ok(());
    }

    if unique_indexes
        .iter()
        .all(|(_, is_auto_index)| !is_auto_index)
    {
        for (index_name, _) in unique_indexes {
            connection
                .execute(
                    &format!(
                        "DROP INDEX IF EXISTS {}",
                        quote_sqlite_identifier(&index_name)
                    ),
                    [],
                )
                .map_err(|error| {
                    format!("drop unique usage event key index {index_name} failed: {error}")
                })?;
        }
        create_usage_event_key_index(connection)?;
        return Ok(());
    }

    rebuild_usage_events_without_event_key_unique(connection, &unique_indexes)
}

fn usage_event_key_unique_indexes(connection: &Connection) -> Result<Vec<(String, bool)>, String> {
    let index_names = {
        let mut statement = connection
            .prepare("SELECT name FROM pragma_index_list(?1) WHERE \"unique\" != 0 ORDER BY seq")
            .map_err(|error| format!("prepare usage event key index query failed: {error}"))?;
        let index_names = statement
            .query_map(params!["usage_events"], |row| row.get::<_, String>(0))
            .map_err(|error| format!("query usage event key indexes failed: {error}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("read usage event key indexes failed: {error}"))?;
        index_names
    };

    let mut matches = Vec::new();
    for index_name in index_names {
        let mut statement = connection
            .prepare("SELECT name FROM pragma_index_info(?1) ORDER BY seqno")
            .map_err(|error| format!("prepare usage event key index columns failed: {error}"))?;
        let columns = statement
            .query_map(params![index_name.as_str()], |row| row.get::<_, String>(0))
            .map_err(|error| format!("query usage event key index columns failed: {error}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("read usage event key index columns failed: {error}"))?;
        if columns.len() == 1 && columns[0] == "event_key" {
            matches.push((
                index_name.clone(),
                index_name.starts_with("sqlite_autoindex_"),
            ));
        }
    }
    Ok(matches)
}

fn rebuild_usage_events_without_event_key_unique(
    connection: &Connection,
    unique_indexes: &[(String, bool)],
) -> Result<(), String> {
    let table_sql = connection
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params!["usage_events"],
            |row| row.get::<_, String>(0),
        )
        .map_err(|error| format!("read usage events table schema failed: {error}"))?;
    let temporary_table = format!("usage_events_rebuild_{}", unique_file_stamp());
    let create_table_sql = replace_sql_fragment_case_insensitive(
        &table_sql,
        "create table usage_events",
        &format!("CREATE TABLE {temporary_table}"),
    )
    .or_else(|| {
        replace_sql_fragment_case_insensitive(
            &table_sql,
            "create table if not exists usage_events",
            &format!("CREATE TABLE {temporary_table}"),
        )
    })
    .ok_or_else(|| "usage events table schema has an unsupported CREATE TABLE form".to_string())?;
    let create_table_sql = replace_sql_fragment_case_insensitive(
        &create_table_sql,
        "event_key text not null unique",
        "event_key TEXT NOT NULL",
    )
    .ok_or_else(|| {
        "usage events table schema does not contain the expected unique event_key constraint"
            .to_string()
    })?;

    let unique_index_names = unique_indexes
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<HashSet<_>>();
    let index_sqls = {
        let mut statement = connection
            .prepare(
                "SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name = ?1 AND sql IS NOT NULL ORDER BY name",
            )
            .map_err(|error| format!("prepare usage event index schema query failed: {error}"))?;
        let index_sqls = statement
            .query_map(params!["usage_events"], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| format!("query usage event index schemas failed: {error}"))?
            .filter_map(|row| match row {
                Ok((name, sql)) if !unique_index_names.contains(name.as_str()) => Some(Ok(sql)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("read usage event index schemas failed: {error}"))?;
        index_sqls
    };

    connection
        .execute_batch(&create_table_sql)
        .map_err(|error| format!("create rebuilt usage events table failed: {error}"))?;
    connection
        .execute(
            &format!(
                "INSERT INTO {} SELECT * FROM usage_events",
                quote_sqlite_identifier(&temporary_table)
            ),
            [],
        )
        .map_err(|error| format!("copy usage events during event key migration failed: {error}"))?;
    connection
        .execute("DROP TABLE usage_events", [])
        .map_err(|error| format!("drop old usage events table failed: {error}"))?;
    connection
        .execute(
            &format!(
                "ALTER TABLE {} RENAME TO usage_events",
                quote_sqlite_identifier(&temporary_table)
            ),
            [],
        )
        .map_err(|error| format!("rename rebuilt usage events table failed: {error}"))?;

    for index_sql in index_sqls {
        connection
            .execute_batch(&index_sql)
            .map_err(|error| format!("restore usage event index failed: {error}"))?;
    }
    create_usage_event_key_index(connection)
}

fn create_usage_event_key_index(connection: &Connection) -> Result<(), String> {
    connection
        .execute(
            "CREATE INDEX IF NOT EXISTS idx_usage_events_event_key ON usage_events(event_key)",
            [],
        )
        .map(|_| ())
        .map_err(|error| format!("create usage event key index failed: {error}"))
}

fn quote_sqlite_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn replace_sql_fragment_case_insensitive(
    value: &str,
    needle: &str,
    replacement: &str,
) -> Option<String> {
    let value_lower = value.to_ascii_lowercase();
    let needle_lower = needle.to_ascii_lowercase();
    let start = value_lower.find(&needle_lower)?;
    let mut result = String::with_capacity(value.len() + replacement.len());
    result.push_str(&value[..start]);
    result.push_str(replacement);
    result.push_str(&value[start + needle.len()..]);
    Some(result)
}

fn create_usage_migration_backup(connection: &Connection, root: &Path) -> Result<PathBuf, String> {
    let backup_dir = root.join(USAGE_BACKUP_DIR_NAME);
    fs::create_dir_all(&backup_dir)
        .map_err(|error| format!("Failed to create usage records backup directory: {error}"))?;
    let backup_path = backup_dir.join(format!("usage-before-keeper-v3-{}.db", unique_file_stamp()));
    connection
        .execute(
            "VACUUM INTO ?1",
            params![backup_path.to_string_lossy().to_string()],
        )
        .map_err(|error| format!("Failed to back up legacy usage records database: {error}"))?;
    Ok(backup_path)
}

fn migrate_legacy_v2_usage_schema(connection: &mut Connection) -> Result<(), String> {
    let before = load_usage_migration_snapshot(connection)?;
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Failed to begin usage records database migration transaction: {error}"))?;
    transaction
        .execute_batch(
            r#"
            ALTER TABLE usage_events ADD COLUMN api_group_key TEXT NOT NULL DEFAULT '';
            ALTER TABLE usage_events ADD COLUMN model_alias TEXT;
            ALTER TABLE usage_events ADD COLUMN client_ip TEXT;
            ALTER TABLE usage_events ADD COLUMN x_forwarded_for TEXT;
            ALTER TABLE usage_events ADD COLUMN user_agent TEXT;
            ALTER TABLE usage_events ADD COLUMN generate INTEGER NOT NULL DEFAULT 1;
            ALTER TABLE usage_events ADD COLUMN cached_tokens INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE usage_events ADD COLUMN collector_source TEXT NOT NULL DEFAULT 'legacy_migration';

            UPDATE usage_events
            SET api_group_key = CASE
                    WHEN api_key_hash != '' THEN api_key_hash
                    WHEN provider != '' THEN provider
                    WHEN endpoint != '' THEN endpoint
                    ELSE 'unknown'
                END,
                model_alias = NULLIF(alias, ''),
                generate = CASE
                    WHEN failed = 0
                         AND executor_type = 'CodexWebsocketsExecutor'
                         AND input_tokens = 0
                         AND output_tokens = 0
                         AND reasoning_tokens = 0
                         AND cache_read_tokens = 0
                         AND cache_creation_tokens = 0
                         AND total_tokens = 0
                    THEN 0 ELSE 1
                END,
                cached_tokens = cache_read_tokens + cache_creation_tokens,
                collector_source = 'legacy_migration';
            "#,
        )
        .map_err(|error| format!("Failed to convert legacy usage record fields: {error}"))?;
    let after = load_usage_migration_snapshot(&transaction)?;
    if before != after {
        return Err(format!(
            "Usage record migration verification mismatch: before {before:?}, after {after:?}"
        ));
    }
    initialize_usage_schema(&transaction)?;
    ensure_usage_event_key_non_unique_in_transaction(&transaction)?;
    transaction
        .execute(
            "INSERT INTO usage_metadata (key, value) VALUES (?1, ?2)",
            params![USAGE_EVENT_KEY_MIGRATION_KEY, Local::now().to_rfc3339()],
        )
        .map_err(|error| format!("record usage event key migration state failed: {error}"))?;
    transaction
        .execute(
            "INSERT INTO usage_metadata (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![USAGE_DATABASE_MIGRATION_KEY, Local::now().to_rfc3339()],
        )
        .map_err(|error| format!("Failed to write usage record migration marker: {error}"))?;
    transaction
        .commit()
        .map_err(|error| format!("Failed to commit usage records database migration: {error}"))
}

fn load_usage_migration_snapshot(
    connection: &Connection,
) -> Result<UsageMigrationSnapshot, String> {
    connection
        .query_row(
            r#"
            SELECT
                COUNT(*),
                COALESCE(SUM(input_tokens), 0),
                COALESCE(SUM(output_tokens), 0),
                COALESCE(SUM(reasoning_tokens), 0),
                COALESCE(SUM(cache_read_tokens), 0),
                COALESCE(SUM(cache_creation_tokens), 0),
                COALESCE(SUM(total_tokens), 0),
                COALESCE(SUM(CASE WHEN failed = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN failed != 0 THEN 1 ELSE 0 END), 0),
                MIN(timestamp),
                MAX(timestamp)
            FROM usage_events
            "#,
            [],
            |row| {
                Ok(UsageMigrationSnapshot {
                    records: row.get(0)?,
                    input_tokens: row.get(1)?,
                    output_tokens: row.get(2)?,
                    reasoning_tokens: row.get(3)?,
                    cache_read_tokens: row.get(4)?,
                    cache_creation_tokens: row.get(5)?,
                    total_tokens: row.get(6)?,
                    successes: row.get(7)?,
                    failures: row.get(8)?,
                    first_timestamp: row.get(9)?,
                    last_timestamp: row.get(10)?,
                })
            },
        )
        .map_err(|error| format!("Failed to read usage record migration verification snapshot: {error}"))
}

fn initialize_usage_schema(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS usage_metadata (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS usage_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                event_key TEXT NOT NULL,
                timestamp TEXT NOT NULL,
                timestamp_ms INTEGER NOT NULL,
                local_hour TEXT NOT NULL,
                latency_ms INTEGER NOT NULL DEFAULT 0,
                ttft_ms INTEGER,
                source TEXT NOT NULL DEFAULT '',
                auth_index TEXT NOT NULL DEFAULT '',
                failed INTEGER NOT NULL DEFAULT 0,
                canceled INTEGER NOT NULL DEFAULT 0,
                failure_status INTEGER NOT NULL DEFAULT 0,
                failure_body TEXT NOT NULL DEFAULT '',
                provider TEXT NOT NULL DEFAULT '',
                model TEXT NOT NULL DEFAULT '',
                response_model TEXT NOT NULL DEFAULT '',
                alias TEXT NOT NULL DEFAULT '',
                reasoning_effort TEXT NOT NULL DEFAULT '',
                service_tier TEXT NOT NULL DEFAULT '',
                response_service_tier TEXT NOT NULL DEFAULT '',
                executor_type TEXT NOT NULL DEFAULT '',
                endpoint TEXT NOT NULL DEFAULT '',
                auth_type TEXT NOT NULL DEFAULT '',
                api_key_hash TEXT NOT NULL DEFAULT '',
                api_key_display TEXT NOT NULL DEFAULT '',
                api_key_remark TEXT NOT NULL DEFAULT '',
                request_id TEXT NOT NULL DEFAULT '',
                api_group_key TEXT NOT NULL DEFAULT '',
                model_alias TEXT,
                client_ip TEXT,
                x_forwarded_for TEXT,
                user_agent TEXT,
                generate INTEGER NOT NULL DEFAULT 1,
                cached_tokens INTEGER NOT NULL DEFAULT 0,
                collector_source TEXT NOT NULL DEFAULT '',
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                reasoning_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                total_tokens INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_usage_events_timestamp
                ON usage_events(timestamp_ms DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_usage_events_event_key
                ON usage_events(event_key);
            CREATE INDEX IF NOT EXISTS idx_usage_events_local_hour
                ON usage_events(local_hour, timestamp_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_usage_events_model_timestamp
                ON usage_events(model, timestamp_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_usage_events_provider_timestamp
                ON usage_events(provider, timestamp_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_usage_events_source_timestamp
                ON usage_events(source, timestamp_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_usage_events_api_key_timestamp
                ON usage_events(api_key_hash, timestamp_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_usage_events_failed_timestamp
                ON usage_events(failed, timestamp_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_usage_events_api_group_timestamp
                ON usage_events(api_group_key, timestamp_ms DESC);

            CREATE TABLE IF NOT EXISTS usage_inbox (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source TEXT NOT NULL,
                message_hash TEXT NOT NULL,
                raw_message TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                attempt_count INTEGER NOT NULL DEFAULT 0,
                last_error TEXT NOT NULL DEFAULT '',
                usage_event_key TEXT NOT NULL DEFAULT '',
                received_at TEXT NOT NULL,
                processed_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_usage_inbox_status_id
                ON usage_inbox(status, id);

            CREATE TABLE IF NOT EXISTS usage_aggregation_checkpoints (
                name TEXT PRIMARY KEY NOT NULL,
                last_usage_event_id INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS model_prices (
                model TEXT PRIMARY KEY NOT NULL,
                prompt_per_1m REAL NOT NULL DEFAULT 0,
                completion_per_1m REAL NOT NULL DEFAULT 0,
                cache_per_1m REAL NOT NULL DEFAULT 0,
                cache_read_per_1m REAL NOT NULL DEFAULT 0,
                cache_creation_per_1m REAL NOT NULL DEFAULT 0,
                prompt_configured INTEGER NOT NULL DEFAULT 0,
                completion_configured INTEGER NOT NULL DEFAULT 0,
                cache_read_configured INTEGER NOT NULL DEFAULT 0,
                cache_creation_configured INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL DEFAULT '',
                source_model_id TEXT NOT NULL DEFAULT '',
                updated_at_ms INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS model_capabilities (
                model TEXT PRIMARY KEY NOT NULL,
                context_window INTEGER,
                max_output_tokens INTEGER,
                input_modalities TEXT NOT NULL DEFAULT '',
                source TEXT NOT NULL DEFAULT '',
                source_model_id TEXT NOT NULL DEFAULT '',
                updated_at_ms INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS usage_ranking_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                service_url TEXT NOT NULL DEFAULT 'https://ranking.router-for.ai',
                reporting_enabled INTEGER NOT NULL DEFAULT 0 CHECK (reporting_enabled IN (0, 1)),
                participation_state TEXT NOT NULL DEFAULT 'not_joined',
                credential_ciphertext BLOB,
                credential_nonce BLOB,
                bound_server_id TEXT NOT NULL DEFAULT '',
                client_id TEXT NOT NULL DEFAULT '',
                display_name TEXT NOT NULL DEFAULT '',
                avatar_id TEXT NOT NULL DEFAULT '',
                avatar_url TEXT NOT NULL DEFAULT '',
                pending_request_id TEXT NOT NULL DEFAULT '',
                pending_authorize_url TEXT NOT NULL DEFAULT '',
                pending_started_at_ms INTEGER,
                pending_expires_at_ms INTEGER,
                last_sync_at_ms INTEGER,
                last_error_code TEXT NOT NULL DEFAULT '',
                last_error_message TEXT NOT NULL DEFAULT '',
                last_error_at_ms INTEGER,
                sync_interval_seconds INTEGER NOT NULL DEFAULT 120,
                config_revision INTEGER NOT NULL DEFAULT 1,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS usage_ranking_day_state (
                utc_day TEXT PRIMARY KEY,
                service_url TEXT NOT NULL DEFAULT '',
                server_id TEXT NOT NULL DEFAULT '',
                pending_revision INTEGER,
                pending_digest TEXT NOT NULL DEFAULT '',
                pending_payload_json TEXT NOT NULL DEFAULT '',
                pending_requests INTEGER NOT NULL DEFAULT 0,
                pending_tokens INTEGER NOT NULL DEFAULT 0,
                pending_models INTEGER NOT NULL DEFAULT 0,
                committed_revision INTEGER NOT NULL DEFAULT 0,
                committed_digest TEXT NOT NULL DEFAULT '',
                committed_requests INTEGER NOT NULL DEFAULT 0,
                committed_tokens INTEGER NOT NULL DEFAULT 0,
                committed_models INTEGER NOT NULL DEFAULT 0,
                committed_at_ms INTEGER,
                remote_conflict_revision INTEGER,
                last_attempt_at_ms INTEGER,
                last_status TEXT NOT NULL DEFAULT 'idle',
                last_error_code TEXT NOT NULL DEFAULT '',
                last_error_message TEXT NOT NULL DEFAULT '',
                next_retry_at_ms INTEGER,
                consecutive_failures INTEGER NOT NULL DEFAULT 0,
                updated_at_ms INTEGER NOT NULL
            ) WITHOUT ROWID;
            "#,
        )
        .map_err(|error| format!("Failed to initialize SQLite usage records schema: {error}"))?;
    ensure_usage_failure_columns(connection)?;
    ensure_usage_response_model_column(connection)?;
    ensure_ranking_config_columns(connection)?;
    connection
        .execute(
            "CREATE INDEX IF NOT EXISTS idx_usage_events_canceled_timestamp ON usage_events(canceled, timestamp_ms DESC)",
            [],
        )
        .map_err(|error| format!("Failed to create SQLite canceled-record index: {error}"))?;
    connection
        .pragma_update(None, "user_version", USAGE_DATABASE_SCHEMA_VERSION)
        .map_err(|error| format!("Failed to update SQLite usage records version: {error}"))
}

fn ensure_usage_response_model_column(connection: &Connection) -> Result<(), String> {
    if !usage_table_columns(connection, "usage_events")?.contains("response_model") {
        connection
            .execute(
                "ALTER TABLE usage_events ADD COLUMN response_model TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(|error| {
                format!("Failed to add SQLite usage record response_model field: {error}")
            })?;
    }
    Ok(())
}

fn ensure_usage_failure_columns(connection: &Connection) -> Result<(), String> {
    let mut columns = usage_table_columns(connection, "usage_events")?;
    for (column, definition) in [
        ("canceled", "INTEGER NOT NULL DEFAULT 0"),
        ("failure_status", "INTEGER NOT NULL DEFAULT 0"),
        ("failure_body", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if columns.contains(column) {
            continue;
        }
        connection
            .execute(
                &format!("ALTER TABLE usage_events ADD COLUMN {column} {definition}"),
                [],
            )
            .map_err(|error| format!("Failed to add SQLite usage record field {column}: {error}"))?;
        columns.insert(column.to_string());
    }
    backfill_usage_failure_details(connection)?;
    Ok(())
}

fn backfill_usage_failure_details(connection: &Connection) -> Result<(), String> {
    let migrated = connection
        .query_row(
            "SELECT value FROM usage_metadata WHERE key = ?1",
            params![USAGE_FAILURE_MIGRATION_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| format!("Failed to read usage record failure-details migration status: {error}"))?;
    if migrated.is_some() {
        return Ok(());
    }

    if usage_table_exists(connection, "usage_inbox")? {
        let rows = {
            let mut statement = connection
                .prepare(
                    r#"
                    SELECT usage_event_key, raw_message
                    FROM usage_inbox
                    WHERE status = 'processed' AND usage_event_key != ''
                    "#,
                )
                .map_err(|error| format!("Failed to prepare usage record failure-details backfill: {error}"))?;
            let rows = statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| format!("Failed to query usage record failure details: {error}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("Failed to read usage record failure details: {error}"))?;
            rows
        };
        for (event_key, raw_message) in rows {
            let Some(object) = serde_json::from_str::<Value>(&raw_message)
                .ok()
                .and_then(|value| value.as_object().cloned())
            else {
                continue;
            };
            if !object
                .get("failed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let (failure_status, failure_body) = usage_failure_details(&object);
            let canceled = usage_failure_is_canceled(failure_status, &failure_body);
            connection
                .execute(
                    r#"
                    UPDATE usage_events
                    SET canceled = ?1, failure_status = ?2, failure_body = ?3
                    WHERE event_key = ?4
                    "#,
                    params![canceled, i64::from(failure_status), failure_body, event_key],
                )
                .map_err(|error| format!("Failed to backfill usage record failure details: {error}"))?;
        }
    }

    connection
        .execute(
            "INSERT INTO usage_metadata (key, value) VALUES (?1, ?2)",
            params![USAGE_FAILURE_MIGRATION_KEY, Local::now().to_rfc3339()],
        )
        .map_err(|error| format!("Failed to record usage record failure-details migration status: {error}"))?;
    Ok(())
}

pub(crate) fn open_usage_database() -> Result<Connection, String> {
    open_usage_database_at(&usage_root_dir()?)
}

pub fn open_usage_database_at(root: &Path) -> Result<Connection, String> {
    fs::create_dir_all(root).map_err(|error| format!("Failed to create usage records directory: {error}"))?;
    let path = root.join(USAGE_DATABASE_FILE);
    let connection = Connection::open(&path)
        .map_err(|error| format!("Failed to open SQLite usage records database {}: {error}", path.display()))?;
    connection
        .busy_timeout(Duration::from_secs(SQLITE_BUSY_TIMEOUT_SECONDS))
        .map_err(|error| format!("Failed to set SQLite busy timeout: {error}"))?;
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .map_err(|error| format!("Failed to enable SQLite foreign keys: {error}"))?;
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .map_err(|error| format!("Failed to set SQLite synchronous mode: {error}"))?;
    Ok(connection)
}

fn load_usage_database_limit(connection: &Connection) -> Result<u64, String> {
    let value = connection
        .query_row(
            "SELECT value FROM usage_metadata WHERE key = ?1",
            params![USAGE_DATABASE_MAX_MB_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| format!("Failed to read usage records database size limit: {error}"))?;
    value
        .map(|value| {
            value
                .parse::<u64>()
                .map_err(|error| format!("Invalid usage records database size limit: {error}"))
        })
        .transpose()
        .map(|value| value.unwrap_or(0))
}

fn save_usage_database_limit(
    connection: &Connection,
    max_database_size_mb: u64,
) -> Result<(), String> {
    max_database_size_mb
        .checked_mul(BYTES_PER_MB)
        .ok_or_else(|| "Usage records database size limit is too large".to_string())?;
    connection
        .execute(
            r#"INSERT INTO usage_metadata (key, value) VALUES (?1, ?2)
               ON CONFLICT(key) DO UPDATE SET value = excluded.value"#,
            params![USAGE_DATABASE_MAX_MB_KEY, max_database_size_mb.to_string()],
        )
        .map(|_| ())
        .map_err(|error| format!("Failed to save usage records database size limit: {error}"))
}

#[derive(Clone, Copy, Debug)]
struct UsageDatabasePageStats {
    page_size: u64,
    page_count: u64,
    freelist_count: u64,
}

impl UsageDatabasePageStats {
    fn allocated_bytes(self) -> Result<u64, String> {
        self.page_count
            .checked_mul(self.page_size)
            .ok_or_else(|| "Usage records database size overflow".to_string())
    }

    fn active_bytes(self) -> Result<u64, String> {
        self.page_count
            .saturating_sub(self.freelist_count)
            .checked_mul(self.page_size)
            .ok_or_else(|| "Usage records database size overflow".to_string())
    }
}

fn usage_database_page_count(connection: &Connection) -> Result<u64, String> {
    connection
        .query_row("PRAGMA page_count", [], |row| row.get::<_, u64>(0))
        .map_err(|error| format!("Failed to read usage records database page count: {error}"))
}

fn usage_database_page_stats(connection: &Connection) -> Result<UsageDatabasePageStats, String> {
    let page_size = connection
        .query_row("PRAGMA page_size", [], |row| row.get::<_, u64>(0))
        .map_err(|error| format!("Failed to read usage records database page size: {error}"))?;
    let page_count = usage_database_page_count(connection)?;
    let freelist_count = connection
        .query_row("PRAGMA freelist_count", [], |row| row.get::<_, u64>(0))
        .map_err(|error| format!("Failed to read usage records database free page count: {error}"))?;
    Ok(UsageDatabasePageStats {
        page_size,
        page_count,
        freelist_count,
    })
}

fn usage_database_auto_vacuum(connection: &Connection) -> Result<i64, String> {
    connection
        .query_row("PRAGMA auto_vacuum", [], |row| row.get::<_, i64>(0))
        .map_err(|error| format!("Failed to read usage records database auto_vacuum mode: {error}"))
}

fn usage_database_active_bytes(connection: &Connection) -> Result<u64, String> {
    usage_database_page_stats(connection)?.active_bytes()
}

fn usage_database_allocated_bytes(connection: &Connection) -> Result<u64, String> {
    usage_database_page_stats(connection)?.allocated_bytes()
}

fn usage_database_file_bytes(database_path: &Path) -> Result<u64, String> {
    let mut wal_path = database_path.as_os_str().to_os_string();
    wal_path.push("-wal");
    let paths = [database_path.to_path_buf(), PathBuf::from(wal_path)];
    let mut total = 0_u64;
    for path in paths {
        match fs::metadata(&path) {
            Ok(metadata) => total = total.saturating_add(metadata.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "Failed to read usage records database file size {}: {error}",
                    path.display()
                ));
            }
        }
    }
    Ok(total)
}

fn usage_database_disk_bytes(root: &Path) -> Result<u64, String> {
    usage_database_file_bytes(&root.join(USAGE_DATABASE_FILE))
}

fn usage_database_connection_disk_bytes(connection: &Connection) -> Result<u64, String> {
    let path = connection
        .path()
        .ok_or_else(|| "Unable to read usage records database file path".to_string())?;
    usage_database_file_bytes(Path::new(path))
}

fn truncate_usage_database_wal(connection: &Connection) {
    let _ = connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    });
}

fn load_usage_storage_settings(
    connection: &Connection,
    root: &Path,
    deleted_records: u64,
) -> Result<UsageStorageSettings, String> {
    let total_records = connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
            row.get::<_, u64>(0)
        })
        .map_err(|error| format!("Failed to count usage records: {error}"))?;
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
    let low_target_bytes = high_active_bytes.saturating_sub(prune_band);
    (low_target_bytes, high_active_bytes)
}

fn usage_database_tracking_key(connection: &Connection) -> Option<PathBuf> {
    connection.path().map(PathBuf::from)
}

fn should_skip_full_vacuum_due_to_cooldown(
    db_key: Option<&PathBuf>,
    allocated_bytes: u64,
    max_bytes: u64,
) -> bool {
    let Some(db_key) = db_key else {
        return false;
    };
    let Ok(cooldowns) = USAGE_PHYSICAL_VACUUM_COOLDOWNS.lock() else {
        return false;
    };
    let Some(&(last_at, last_allocated_bytes)) = cooldowns.get(db_key) else {
        return false;
    };
    if last_at.elapsed() >= USAGE_DATABASE_PHYSICAL_RECLAIM_COOLDOWN {
        return false;
    }
    let baseline = last_allocated_bytes.max(max_bytes);
    let force_threshold = baseline
        .saturating_mul(USAGE_DATABASE_FORCE_RECLAIM_OVERAGE_NUM)
        / USAGE_DATABASE_FORCE_RECLAIM_OVERAGE_DEN;
    allocated_bytes <= force_threshold
}

fn record_full_vacuum(db_key: Option<&PathBuf>, post_allocated_bytes: u64) {
    let Some(db_key) = db_key else {
        return;
    };
    if let Ok(mut cooldowns) = USAGE_PHYSICAL_VACUUM_COOLDOWNS.lock() {
        cooldowns.insert(db_key.clone(), (Instant::now(), post_allocated_bytes));
    }
    #[cfg(test)]
    if let Ok(mut counts) = USAGE_FULL_VACUUM_COUNTS.lock() {
        *counts.entry(db_key.clone()).or_insert(0) += 1;
    }
}

#[cfg(test)]
fn record_incremental_vacuum(db_key: Option<&PathBuf>) {
    let Some(db_key) = db_key else {
        return;
    };
    if let Ok(mut counts) = USAGE_INCREMENTAL_VACUUM_COUNTS.lock() {
        *counts.entry(db_key.clone()).or_insert(0) += 1;
    }
}

fn delete_oldest_usage_records_to_active_target(
    connection: &mut Connection,
    target_active_bytes: u64,
) -> Result<(usize, u64), String> {
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Failed to begin usage records cleanup transaction: {error}"))?;
    let inbox_deleted = transaction
        .execute(
            "DELETE FROM usage_inbox WHERE status IN ('processed', 'decode_failed', 'discarded')",
            [],
        )
        .map_err(|error| format!("Failed to clean up temporary usage data: {error}"))?;
    let mut active_bytes = usage_database_active_bytes(&transaction)?;
    let mut deleted_records = 0_u64;

    if active_bytes > target_active_bytes {
        let mut remaining_records = transaction
            .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
                row.get::<_, u64>(0)
            })
            .map_err(|error| format!("Failed to count usage records pending cleanup: {error}"))?;
        let mut min_batch = 1_u64;
        let mut iteration = 0_u32;

        while active_bytes > target_active_bytes && remaining_records > 0 {
            let excess = active_bytes.saturating_sub(target_active_bytes);
            let mut estimated = ((remaining_records as u128 * excess as u128)
                .saturating_add(active_bytes.saturating_sub(1) as u128)
                / active_bytes.max(1) as u128) as u64;
            if iteration > 0 {
                estimated = estimated.saturating_add(estimated / 10);
            }
            let batch_u64 = estimated.max(min_batch).min(remaining_records);
            let batch = batch_u64.min(i64::MAX as u64) as i64;
            let deleted = transaction
                .execute(
                    r#"DELETE FROM usage_events
                       WHERE id IN (
                           SELECT id FROM usage_events
                           ORDER BY timestamp_ms ASC, id ASC
                           LIMIT ?1
                       )"#,
                    params![batch],
                )
                .map_err(|error| format!("Failed to delete oldest usage records: {error}"))?
                as u64;
            if deleted == 0 {
                break;
            }
            deleted_records = deleted_records.saturating_add(deleted);
            remaining_records = remaining_records.saturating_sub(deleted);
            let next_active_bytes = usage_database_active_bytes(&transaction)?;
            if next_active_bytes >= active_bytes {
                // Partially filled pages may stay allocated across several small deletes;
                // grow the batch geometrically so fragmented B-trees still finish quickly.
                min_batch = batch_u64.saturating_mul(2).max(64);
            } else {
                min_batch = 1;
            }
            active_bytes = next_active_bytes;
            iteration = iteration.saturating_add(1);
        }
    }

    if deleted_records > 0 {
        let surviving_min_ms: Option<i64> = transaction
            .query_row("SELECT MIN(timestamp_ms) FROM usage_events", [], |row| {
                row.get(0)
            })
            .map_err(|error| format!("Failed to read remaining usage record horizon: {error}"))?;
        let candidate_horizon = surviving_min_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        let existing_horizon = transaction
            .query_row(
                "SELECT value FROM usage_metadata WHERE key = ?1",
                params![USAGE_RANKING_HORIZON_KEY],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| format!("Failed to read ranking detail horizon: {error}"))?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let next_horizon = existing_horizon.max(candidate_horizon);
        transaction
            .execute(
                "INSERT INTO usage_metadata (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![USAGE_RANKING_HORIZON_KEY, next_horizon.to_string()],
            )
            .map_err(|error| format!("Failed to update ranking detail horizon: {error}"))?;
    }

    transaction
        .commit()
        .map_err(|error| format!("Failed to commit usage records cleanup transaction: {error}"))?;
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

    let db_key = usage_database_tracking_key(connection);
    let auto_vacuum = usage_database_auto_vacuum(connection)?;

    if auto_vacuum == SQLITE_AUTO_VACUUM_INCREMENTAL && stats.freelist_count > 0 {
        let excess_bytes = allocated_bytes.saturating_sub(physical_target_bytes);
        let pages_to_free = excess_bytes.div_ceil(stats.page_size.max(1)).max(1);
        // NOTE: Do not use rusqlite's `execute_batch` here because it only calls
        // `sqlite3_step` once, whereas SQLite's `PRAGMA incremental_vacuum(N)`
        // steps through pages until `SQLITE_DONE`.
        {
            let mut statement = connection
                .prepare(&format!("PRAGMA incremental_vacuum({pages_to_free})"))
                .map_err(|error| format!("Failed to prepare incremental usage records vacuum: {error}"))?;
            let mut rows = statement
                .query([])
                .map_err(|error| format!("Failed to start incremental usage records vacuum: {error}"))?;
            while rows
                .next()
                .map_err(|error| format!("Failed to incrementally reclaim usage records space: {error}"))?
                .is_some()
            {}
        }
        #[cfg(test)]
        record_incremental_vacuum(db_key.as_ref());
        truncate_usage_database_wal(connection);
        stats = usage_database_page_stats(connection)?;
        allocated_bytes = stats.allocated_bytes()?;
        if allocated_bytes <= max_bytes {
            return Ok(());
        }
    }

    // Nothing was deleted, no free pages exist, and auto_vacuum is already upgraded:
    // a full VACUUM cannot meaningfully shrink non-evictable tables below max_bytes.
    if auto_vacuum == SQLITE_AUTO_VACUUM_INCREMENTAL
        && !reclaimed_anything
        && stats.freelist_count == 0
    {
        return Ok(());
    }

    if respect_cooldown
        && should_skip_full_vacuum_due_to_cooldown(db_key.as_ref(), allocated_bytes, max_bytes)
    {
        return Ok(());
    }

    if auto_vacuum != SQLITE_AUTO_VACUUM_INCREMENTAL {
        connection
            .pragma_update(None, "auto_vacuum", "INCREMENTAL")
            .map_err(|error| format!("Failed to switch usage records database to incremental auto_vacuum: {error}"))?;
    }
    connection
        .execute_batch("VACUUM;")
        .map_err(|error| format!("Failed to reclaim usage records database space: {error}"))?;
    truncate_usage_database_wal(connection);
    let post_allocated_bytes = usage_database_allocated_bytes(connection)?;
    record_full_vacuum(db_key.as_ref(), post_allocated_bytes);
    Ok(())
}

fn enforce_usage_database_limit(connection: &mut Connection) -> Result<u64, String> {
    enforce_usage_database_limit_with_cooldown(connection, true)
}

fn enforce_usage_database_limit_with_cooldown(
    connection: &mut Connection,
    respect_cooldown: bool,
) -> Result<u64, String> {
    let max_database_size_mb = load_usage_database_limit(connection)?;
    if max_database_size_mb == 0 {
        return Ok(0);
    }
    let max_bytes = max_database_size_mb
        .checked_mul(BYTES_PER_MB)
        .ok_or_else(|| "Usage records database size limit is too large".to_string())?;
    let (low_target_bytes, high_active_bytes) = usage_auto_limit_watermarks(max_bytes);

    let disk_bytes = usage_database_connection_disk_bytes(connection)?;
    if disk_bytes <= high_active_bytes {
        return Ok(0);
    }
    if disk_bytes > max_bytes {
        truncate_usage_database_wal(connection);
    }

    let stats = usage_database_page_stats(connection)?;
    let allocated_bytes = stats.allocated_bytes()?;
    let active_bytes = stats.active_bytes()?;
    if allocated_bytes <= max_bytes && active_bytes <= high_active_bytes {
        return Ok(0);
    }

    let (inbox_deleted, deleted_records) =
        delete_oldest_usage_records_to_active_target(connection, low_target_bytes)?;

    if usage_database_connection_disk_bytes(connection)? > max_bytes {
        truncate_usage_database_wal(connection);
    }

    reclaim_usage_database_space(
        connection,
        max_bytes,
        high_active_bytes,
        inbox_deleted > 0 || deleted_records > 0,
        respect_cooldown,
    )?;
    Ok(deleted_records)
}

fn shrink_usage_database_to_mb(
    connection: &mut Connection,
    target_database_size_mb: u64,
) -> Result<u64, String> {
    if target_database_size_mb == 0 {
        return Err("Database compaction target must be greater than 0 MB".to_string());
    }
    let target_bytes = target_database_size_mb
        .checked_mul(BYTES_PER_MB)
        .ok_or_else(|| "Database compaction target is too large".to_string())?;
    if usage_database_connection_disk_bytes(connection)? <= target_bytes {
        return Ok(0);
    }
    truncate_usage_database_wal(connection);
    let stats = usage_database_page_stats(connection)?;
    if stats.allocated_bytes()? <= target_bytes {
        return Ok(0);
    }

    let auto_vacuum = usage_database_auto_vacuum(connection)?;
    let target_active_bytes = if auto_vacuum == SQLITE_AUTO_VACUUM_INCREMENTAL {
        target_bytes
    } else {
        // Reserve a small allowance for pointer-map pages introduced when
        // switching a legacy database from auto_vacuum=NONE to INCREMENTAL.
        let reserve = (target_bytes / 128)
            .max(stats.page_size.saturating_mul(4))
            .min(target_bytes / 4);
        target_bytes.saturating_sub(reserve)
    };
    let (inbox_deleted, deleted_records) =
        delete_oldest_usage_records_to_active_target(connection, target_active_bytes)?;
    truncate_usage_database_wal(connection);
    reclaim_usage_database_space(
        connection,
        target_bytes,
        target_bytes,
        inbox_deleted > 0 || deleted_records > 0,
        false,
    )?;
    Ok(deleted_records)
}

fn migrate_legacy_json_storage(connection: &mut Connection, root: &Path) -> Result<(), String> {
    let migrated = connection
        .query_row(
            "SELECT value FROM usage_metadata WHERE key = ?1",
            params![LEGACY_JSON_MIGRATION_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| format!("Failed to read legacy usage record migration status: {error}"))?
        .is_some();
    if migrated {
        return Ok(());
    }

    let transaction = connection
        .transaction()
        .map_err(|error| format!("Failed to begin legacy usage record migration transaction: {error}"))?;
    let mut migrated_records = 0_usize;

    for path in sorted_json_files(&root.join(LEGACY_USAGE_EVENTS_DIR))? {
        let content = fs::read_to_string(&path)
            .map_err(|error| format!("Failed to read legacy usage record {}: {error}", path.display()))?;
        let file = serde_json::from_str::<LegacyUsageHourFile>(&content)
            .map_err(|error| format!("Failed to parse legacy usage record {}: {error}", path.display()))?;
        validate_legacy_schema(file.schema_version, &path)?;
        migrated_records = migrated_records.saturating_add(insert_usage_records_in_transaction(
            &transaction,
            &file.records,
        )?);
    }

    for path in sorted_json_files(&root.join(LEGACY_USAGE_INBOX_DIR))? {
        let content = fs::read_to_string(&path)
            .map_err(|error| format!("Failed to read legacy usage record inbox {}: {error}", path.display()))?;
        let file = serde_json::from_str::<LegacyUsageInboxFile>(&content)
            .map_err(|error| format!("Failed to parse legacy usage record inbox {}: {error}", path.display()))?;
        validate_legacy_schema(file.schema_version, &path)?;
        migrated_records = migrated_records.saturating_add(insert_usage_records_in_transaction(
            &transaction,
            &file.records,
        )?);
    }

    transaction
        .execute(
            "INSERT INTO usage_metadata (key, value) VALUES (?1, ?2)",
            params![LEGACY_JSON_MIGRATION_KEY, migrated_records.to_string()],
        )
        .map_err(|error| format!("Failed to record legacy usage record migration status: {error}"))?;
    transaction
        .commit()
        .map_err(|error| format!("Failed to commit legacy usage record migration: {error}"))?;
    Ok(())
}

fn sorted_json_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    if !directory.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths = fs::read_dir(directory)
        .map_err(|error| format!("Failed to read legacy usage records directory {}: {error}", directory.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

fn validate_legacy_schema(version: u8, path: &Path) -> Result<(), String> {
    if version == USAGE_SCHEMA_VERSION {
        Ok(())
    } else {
        Err(format!(
            "Unsupported legacy usage record version {version}: {}",
            path.display()
        ))
    }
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
        if let Some(queue_key) = self.selected_key {
            return Self::pull_key(config, queue_key).await;
        }

        match Self::pull_key(config, USAGE_QUEUE_KEY).await {
            Ok(batch) => {
                self.selected_key = Some(USAGE_QUEUE_KEY);
                Ok(batch)
            }
            Err(usage_error) if redis_pull_can_try_legacy_queue(&usage_error) => {
                match Self::pull_key(config, LEGACY_USAGE_QUEUE_KEY).await {
                    Ok(batch) => {
                        self.selected_key = Some(LEGACY_USAGE_QUEUE_KEY);
                        Ok(batch)
                    }
                    Err(legacy_error) => Err(format!(
                        "Failed to fetch Redis usage queue (usage: {usage_error}; queue: {legacy_error})"
                    )),
                }
            }
            Err(error) => Err(error),
        }
    }

    async fn pull_key(
        config: &GuiConfigFile,
        queue_key: &'static str,
    ) -> Result<RawUsageQueueBatch, String> {
        let messages = pull_usage_queue(
            config.port,
            &config.management_secret_key,
            queue_key,
            USAGE_QUEUE_BATCH_SIZE,
        )
        .await?;
        Ok(RawUsageQueueBatch {
            source: format!("redis_pull:{queue_key}"),
            messages,
        })
    }
}

fn redis_pull_can_try_legacy_queue(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("unsupported channel") || error.contains("unsupported queue")
}

pub fn start_usage_collector(app: crate::runtime::AppHandle) {
    let state = app.state::<UsageCollectorState>();

    let Some(token) = state.start() else {
        return;
    };
    crate::runtime::async_runtime::spawn_blocking(move || {
        crate::runtime::async_runtime::block_on(async move {
            let _serial = COLLECTOR_SLOT.lock().await;
            if token.is_cancelled() { return; }
            let target = match app.state::<crate::remote_cpa::RemoteCpaState>().usage_target(None).await {
                Ok(target) => target, Err(error) => { set_collector_error(&app, error); return; }
            };
            if token.is_cancelled() { return; }
            USAGE_TARGET.scope(target.clone(), async move {
                if let Err(error) = initialize_usage_storage() { set_collector_error(&app, error); return; }
                let state = app.state::<UsageCollectorState>();
                state.set_status(UsageCollectorStatus::waiting());
                state.set_total_records(total_usage_records().unwrap_or(0));
                if let Some(target) = target { collect_external(&app, &target, token).await; }
                else { usage_collector_loop(app, token).await; }
            }).await;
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

fn ensure_ranking_config_columns(connection: &Connection) -> Result<(), String> {
    let mut stmt = connection
        .prepare("PRAGMA table_info(usage_ranking_config)")
        .map_err(|error| format!("Failed to inspect usage_ranking_config columns: {error}"))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|error| format!("Failed to read usage_ranking_config columns: {error}"))?;
    let mut has_sync_interval = false;
    for col in cols {
        let name = col.map_err(|error| format!("Failed to scan ranking column name: {error}"))?;
        if name == "sync_interval_seconds" {
            has_sync_interval = true;
            break;
        }
    }
    if !has_sync_interval {
        connection
            .execute(
                "ALTER TABLE usage_ranking_config ADD COLUMN sync_interval_seconds INTEGER NOT NULL DEFAULT 120",
                [],
            )
            .map_err(|error| {
                format!("Failed to add usage_ranking_config.sync_interval_seconds column: {error}")
            })?;
    }
    Ok(())
}

async fn collect_external_batch(root: &Path, target: &crate::remote_cpa::Target, config: &GuiConfigFile) -> Result<(UsagePersistOutcome, u64), String> {
    let batch = target.request(reqwest::Method::GET, "observability/usage/queue").map_err(|_| "Invalid usage endpoint")?
        .query(&[("count", USAGE_INBOX_PROCESS_LIMIT)]).send().await.map_err(|_| "Cannot reach selected CPA")?
        .error_for_status().map_err(|error| format!("Usage queue: HTTP {:?}", error.status()))?
        .json::<Vec<Value>>().await.map_err(|_| "Invalid usage queue response")?;
    let delay = if batch.len() >= USAGE_INBOX_PROCESS_LIMIT { 0 } else if batch.is_empty() { 3 } else { 1 };
    let saved = persist_queue_items_from_source(root, HTTP_USAGE_QUEUE_SOURCE, batch, config)?;
    Ok((saved, delay))
}

async fn collect_external(app: &crate::runtime::AppHandle, target: &crate::remote_cpa::Target, token: CancellationToken) {
    let root = match usage_root_dir() { Ok(root) => root, Err(error) => { set_collector_error(app, error); return; } };
    let config = GuiConfigFile::default();
    let mut housekeeping = tokio::time::Instant::now();
    let mut check_enabled = tokio::time::Instant::now();
    let mut enabled = true;
    while !token.is_cancelled() {
        let result: Result<u64, String> = async {
            if tokio::time::Instant::now() >= housekeeping {
                let mut connection = open_usage_database_at(&root)?;
                let recovered = process_usage_inbox(&mut connection, &config)?;
                cleanup_usage_inbox(&connection, Local::now())?;
                if recovered.inserted > 0 { publish_collected_records(app, recovered, "Recovered queued events"); }
                housekeeping = tokio::time::Instant::now() + Duration::from_secs(3600);
            }
            if tokio::time::Instant::now() >= check_enabled {
                let response = target.request(reqwest::Method::GET, "config/observability/usage/usage-statistics-enabled").map_err(|_| "Invalid usage endpoint")?.send().await.map_err(|_| "Cannot reach selected CPA")?;
                enabled = if response.status() == reqwest::StatusCode::NOT_FOUND {
                    if response.json::<Value>().await.ok().is_some_and(|body| body["error"] == "not_found") { false }
                    else { return Err("Usage settings API unavailable on this CPA".into()); }
                } else {
                    response.error_for_status().map_err(|error| format!("Usage settings: HTTP {:?}", error.status()))?.json::<bool>().await.map_err(|_| "Invalid usage setting")?
                };
                check_enabled = tokio::time::Instant::now() + Duration::from_secs(10);
            }
            if !enabled { set_collector_status(app, "disabled", "Usage statistics disabled on selected CPA", None); return Ok(3); }
            if token.is_cancelled() { return Ok(0); }
            let (outcome, delay) = collect_external_batch(&root, target, &config).await?;
            if !token.is_cancelled() { publish_collected_records(app, outcome, "Collecting from selected CPA"); }
            Ok(delay)
        }.await;
        let delay = result.unwrap_or_else(|error| { if !token.is_cancelled() { set_collector_error(app, error); } 5 });
        wait_or_cancel(&token, delay).await;
    }
}

pub(crate) fn stop_usage_collector(app: &crate::runtime::AppHandle) {
    app.state::<UsageCollectorState>().stop();
}

async fn usage_collector_loop(app: crate::runtime::AppHandle, token: CancellationToken) {
    let root = match usage_root_dir() {
        Ok(root) => root,
        Err(error) => {
            set_collector_error(&app, error);
            return;
        }
    };

    let mut retry_seconds = 1_u64;
    let mut subscription: Option<UsageSubscription> = None;
    let mut subscription_config: Option<(u16, String)> = None;
    let mut redis_queue = RedisUsageQueueSource::default();
    let mut subscribe_retry_at = tokio::time::Instant::now();
    let mut next_inbox_cleanup_at = tokio::time::Instant::now() + Duration::from_secs(60 * 60);
    let mut next_inbox_recovery_at = tokio::time::Instant::now();
    let mut next_core_check_at = tokio::time::Instant::now();
    let mut core_ready = false;
    let mut idle_polls = 0u32;
    loop {
        if token.is_cancelled() {
            return;
        }
        let config = match app.state::<GuiConfigState>().snapshot() {
            Ok(config) => config,
            Err(error) => {
                set_collector_error(&app, error);
                wait_or_cancel(&token, retry_seconds).await;
                retry_seconds = (retry_seconds * 2).min(10);
                continue;
            }
        };
        if subscription_config.as_ref().is_some_and(|(port, secret)| {
            *port != config.port || secret != &config.management_secret_key
        }) {
            subscription = None;
            subscription_config = None;
            redis_queue = RedisUsageQueueSource::default();
            subscribe_retry_at = tokio::time::Instant::now();
        }
        if tokio::time::Instant::now() >= next_inbox_cleanup_at {
            if let Err(error) = open_usage_database_at(&root)
                .and_then(|connection| cleanup_usage_inbox(&connection, Local::now()))
            {
                eprintln!("Failed to clean up usage records inbox: {error}");
            }
            next_inbox_cleanup_at = tokio::time::Instant::now() + Duration::from_secs(60 * 60);
        }
        if tokio::time::Instant::now() >= next_inbox_recovery_at {
            let recovered = open_usage_database_at(&root)
                .and_then(|mut connection| process_usage_inbox(&mut connection, &config));
            match recovered {
                Ok(outcome) if outcome.inserted > 0 || outcome.deleted > 0 => {
                    let saved = outcome.inserted;
                    let collected_at = Local::now().to_rfc3339();
                    app.state::<UsageCollectorState>()
                        .apply_record_changes(outcome.inserted, outcome.deleted);
                    set_collector_status(
                        &app,
                        "collecting",
                        &format!("Restored {saved} pending records"),
                        Some(collected_at.clone()),
                    );
                    emit_usage_updated(&app, collected_at);
                    retry_seconds = 1;
                    continue;
                }
                Ok(_) => {
                    next_inbox_recovery_at = tokio::time::Instant::now() + Duration::from_secs(2);
                }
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
            core_ready = current_core_status(Some(process_state.inner()), Some(config.port))
                .map(|status| status.ready)
                .unwrap_or(false);
            // A ready kernel rarely changes state and this probe opens a TCP
            // connection every time. Keep it quick while starting or stopped so
            // recovery stays prompt, then settle on the UI's own 10s cadence.
            let delay = if core_ready { 10 } else { 2 };
            next_core_check_at = tokio::time::Instant::now() + Duration::from_secs(delay);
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
                Ok(next_subscription) => {
                    subscription = Some(next_subscription);
                    subscription_config = Some((config.port, config.management_secret_key.clone()));
                    set_collector_status(&app, "collecting", "Connected to CPA usage live subscription", None);
                    match backfill_usage_queue(&root, &config, &mut redis_queue).await {
                        Ok(outcome) => {
                            let saved = outcome.inserted;
                            publish_collected_records(
                                &app,
                                outcome,
                                &format!("Live subscription connected; imported {saved} queued records"),
                            );
                            retry_seconds = 1;
                        }
                        Err(error) => {
                            set_collector_status(
                                &app,
                                "collecting",
                                &format!("Live subscription connected, but historical queue import failed: {error}"),
                                None,
                            );
                        }
                    }
                    continue;
                }
                Err(error) => {
                    subscribe_retry_at = tokio::time::Instant::now()
                        + Duration::from_secs(USAGE_SUBSCRIBE_RETRY_SECONDS);
                    set_collector_status(
                        &app,
                        "collecting",
                        &format!("Collecting in HTTP compatibility mode; live subscription unavailable: {error}"),
                        None,
                    );
                }
            }
        }

        if let Some(active_subscription) = subscription.as_mut() {
            let batch = receive_subscription_batch(
                active_subscription,
                &token,
                Duration::from_secs(2),
                Duration::from_millis(USAGE_SUBSCRIBE_BATCH_WINDOW_MS),
                USAGE_SUBSCRIBE_BATCH_MAX_MESSAGES,
            )
            .await;

            if !batch.messages.is_empty() {
                match persist_raw_usage_messages_from_source(
                    &root,
                    "redis_subscribe:usage",
                    batch.messages,
                    &config,
                ) {
                    Ok(outcome) => {
                        let saved = outcome.inserted;
                        publish_collected_records(
                            &app,
                            outcome,
                            &format!("Live subscription saved {saved} new records"),
                        );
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
                subscribe_retry_at = tokio::time::Instant::now()
                    + Duration::from_secs(USAGE_SUBSCRIBE_RETRY_SECONDS);
                set_collector_status(
                    &app,
                    "collecting",
                    &format!("Live subscription disconnected; switched to HTTP compatibility mode: {error}"),
                    None,
                );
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
                set_collector_status(
                    &app,
                    "collecting",
                    &format!(
                        "Collecting usage records ({})",
                        collector_source_label(&batch.source)
                    ),
                    None,
                );
                retry_seconds = 1;
                idle_polls = idle_polls.saturating_add(1);
                wait_or_cancel(&token, idle_poll_seconds(idle_polls)).await;
            }
            Ok(batch) => {
                idle_polls = 0;
                let source_label = collector_source_label(&batch.source);
                match persist_raw_usage_messages_from_source(
                    &root,
                    &batch.source,
                    batch.messages,
                    &config,
                ) {
                    Ok(outcome) => {
                        let saved = outcome.inserted;
                        publish_collected_records(
                            &app,
                            outcome,
                            &format!("{source_label} saved {saved} new records"),
                        );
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
        _ = token.cancelled() => {
            return SubscriptionBatch {
                messages: Vec::new(),
                received_any: false,
                disconnect_error: None,
                cancelled: true,
            };
        }
        result = tokio::time::timeout(idle_timeout, subscription.next_message()) => result,
    };

    let mut messages = match first {
        Ok(Ok(payload)) => {
            let mut batch = Vec::with_capacity(max_messages.clamp(1, 16));
            batch.push(payload);
            batch
        }
        Ok(Err(error)) => {
            return SubscriptionBatch {
                messages: Vec::new(),
                received_any: false,
                disconnect_error: Some(error),
                cancelled: false,
            };
        }
        Err(_) => {
            return SubscriptionBatch {
                messages: Vec::new(),
                received_any: false,
                disconnect_error: None,
                cancelled: false,
            };
        }
    };

    let limit = max_messages.max(1);
    let deadline = tokio::time::Instant::now() + batch_window;
    let mut disconnect_error = None;
    let mut cancelled = false;

    while messages.len() < limit {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let next = tokio::select! {
            _ = token.cancelled() => {
                cancelled = true;
                break;
            }
            result = tokio::time::timeout(remaining, subscription.next_message()) => result,
        };
        match next {
            Ok(Ok(payload)) => messages.push(payload),
            Ok(Err(error)) => {
                disconnect_error = Some(error);
                break;
            }
            Err(_) => break,
        }
    }

    SubscriptionBatch {
        messages,
        received_any: true,
        disconnect_error,
        cancelled,
    }
}

async fn backfill_usage_queue(
    root: &Path,
    config: &GuiConfigFile,
    redis_queue: &mut RedisUsageQueueSource,
) -> Result<UsagePersistOutcome, String> {
    let mut outcome = UsagePersistOutcome::default();
    loop {
        match redis_queue.pull(config).await {
            Ok(batch) => {
                let fetched = batch.messages.len();
                if fetched == 0 {
                    return Ok(outcome);
                }
                outcome.add(persist_raw_usage_messages_from_source(
                    root,
                    &batch.source,
                    batch.messages,
                    config,
                )?);
                if fetched < USAGE_QUEUE_BATCH_SIZE {
                    return Ok(outcome);
                }
            }
            Err(redis_error) => {
                return backfill_http_usage_queue(root, config, outcome)
                    .await
                    .map_err(|http_error| {
                        format!("Failed to import queue (Redis: {redis_error}; HTTP: {http_error})")
                    });
            }
        }
    }
}

async fn backfill_http_usage_queue(
    root: &Path,
    config: &GuiConfigFile,
    mut outcome: UsagePersistOutcome,
) -> Result<UsagePersistOutcome, String> {
    loop {
        let messages = fetch_usage_queue_raw(config).await?;
        let fetched = messages.len();
        if fetched == 0 {
            return Ok(outcome);
        }
        outcome.add(persist_raw_usage_messages_from_source(
            root,
            HTTP_USAGE_QUEUE_SOURCE,
            messages,
            config,
        )?);
        if fetched < USAGE_QUEUE_BATCH_SIZE {
            return Ok(outcome);
        }
    }
}

fn publish_collected_records(app: &crate::runtime::AppHandle, outcome: UsagePersistOutcome, message: &str) {
    let saved = outcome.inserted;
    let collected_at = Local::now().to_rfc3339();
    if saved > 0 || outcome.deleted > 0 {
        app.state::<UsageCollectorState>()
            .apply_record_changes(saved, outcome.deleted);
    }
    set_collector_status(
        app,
        "collecting",
        message,
        (saved > 0).then_some(collected_at.clone()),
    );
    if saved > 0 {
        emit_usage_updated(&app, collected_at);
    }
}

pub(crate) fn persist_local_usage_event(
    app: &crate::runtime::AppHandle,
    collector_source: &str,
    mut value: Value,
) -> Result<usize, String> {
    if let Some(object) = value.as_object_mut() {
        if string_field(object, "request_id").is_none() {
            object.insert(
                "request_id".to_string(),
                Value::String(format!("{collector_source}-{}", unique_file_stamp())),
            );
        }
    }
    initialize_usage_storage()?;
    let config = app.state::<GuiConfigState>().snapshot()?;
    let root = usage_root_dir()?;
    let outcome = persist_queue_items_from_source(&root, collector_source, vec![value], &config)?;
    publish_collected_records(app, outcome, "Saved desktop health check usage record");
    Ok(outcome.inserted)
}

/// Idle polling in HTTP compatibility mode: pick a burst up immediately, then
/// settle at 3s while the queue stays empty. A live subscription is event-driven
/// and never reaches this path.
fn idle_poll_seconds(consecutive_empty: u32) -> u64 {
    match consecutive_empty {
        0 | 1 => 1,
        2 => 2,
        _ => 3,
    }
}

async fn wait_or_cancel(token: &CancellationToken, seconds: u64) {
    tokio::select! {
        _ = token.cancelled() => {},
        _ = tokio::time::sleep(Duration::from_secs(seconds)) => {},
    }
}

async fn fetch_usage_queue(config: &GuiConfigFile) -> Result<Vec<Value>, String> {
    let client = management_http_client()?;
    let response = client
        .get(management_endpoint(config, "observability/usage/queue")?)
        .header("Authorization", management_authorization(config)?)
        .query(&[("count", USAGE_QUEUE_BATCH_SIZE)])
        .send()
        .await
        .map_err(|error| format_management_request_error("Failed to read CPA usage records queue", &error))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format_management_request_error("Failed to read CPA usage records response", &error))?;
    if !status.is_success() {
        return Err(format!(
            "CPA usage records queue returned HTTP {}: {}",
            status.as_u16(),
            text.trim()
        ));
    }
    serde_json::from_str::<Vec<Value>>(&text)
        .map_err(|error| format!("Failed to parse CPA usage records: {error}"))
}

async fn fetch_usage_queue_raw(config: &GuiConfigFile) -> Result<Vec<String>, String> {
    fetch_usage_queue(config)
        .await?
        .into_iter()
        .map(|item| {
            serde_json::to_string(&item)
                .map_err(|error| format!("Failed to serialize CPA usage records: {error}"))
        })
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
            .map(|messages| RawUsageQueueBatch {
                source: HTTP_USAGE_QUEUE_SOURCE.to_string(),
                messages,
            })
            .map_err(|http_error| {
                format!("Failed to read CPA usage records (Redis: {redis_error}; HTTP: {http_error})")
            }),
    }
}

fn collector_source_label(source: &str) -> &'static str {
    if source.starts_with("redis_pull:") {
        "Redis queue"
    } else {
        "HTTP compatibility mode"
    }
}

fn set_collector_error(app: &crate::runtime::AppHandle, error: String) {
    set_collector_status(app, "error", &error, None);
}

fn set_collector_status(
    app: &crate::runtime::AppHandle,
    state_name: &str,
    message: &str,
    last_collected_at: Option<String>,
) {
    let state = app.state::<UsageCollectorState>();
    let previous = state.status().ok();
    let total_records = previous
        .as_ref()
        .map(|value| value.total_records)
        .unwrap_or(0);
    state.set_status(UsageCollectorStatus {
        state: state_name.to_string(),
        message: message.to_string(),
        last_collected_at: last_collected_at
            .or_else(|| previous.and_then(|value| value.last_collected_at)),
        total_records,
    });
}

fn persist_queue_items_from_source(
    root: &Path,
    source: &str,
    items: Vec<Value>,
    config: &GuiConfigFile,
) -> Result<UsagePersistOutcome, String> {
    let mut connection = open_usage_database_at(root)?;
    enqueue_usage_queue_items(&mut connection, source, items)?;
    process_usage_inbox(&mut connection, config)
}

fn enqueue_usage_queue_items(
    connection: &mut Connection,
    source: &str,
    items: Vec<Value>,
) -> Result<usize, String> {
    let messages = items
        .into_iter()
        .map(|item| {
            serde_json::to_string(&item)
                .map_err(|error| format!("Failed to serialize CPA usage records: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    enqueue_usage_raw_messages(connection, source, messages)
}

fn enqueue_usage_raw_messages(
    connection: &mut Connection,
    source: &str,
    messages: Vec<String>,
) -> Result<usize, String> {
    let messages = messages
        .into_iter()
        .filter(|message| !is_ignorable_usage_message(message))
        .collect::<Vec<_>>();
    if messages.is_empty() {
        return Ok(0);
    }
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Failed to begin SQLite usage records inbox transaction: {error}"))?;
    let mut statement = transaction
        .prepare(
            r#"
            INSERT INTO usage_inbox (
                source, message_hash, raw_message, status, attempt_count,
                received_at, created_at, updated_at
            ) VALUES (?1, ?2, ?3, 'pending', 0, ?4, ?4, ?4)
            "#,
        )
        .map_err(|error| format!("Failed to prepare SQLite usage records inbox write: {error}"))?;
    let received_at = Local::now().to_rfc3339();
    let mut inserted = 0_usize;
    for raw_message in messages {
        inserted = inserted.saturating_add(
            statement
                .execute(params![
                    source,
                    hash_text(&raw_message),
                    raw_message,
                    received_at,
                ])
                .map_err(|error| format!("Failed to write SQLite usage records inbox: {error}"))?,
        );
    }
    drop(statement);
    transaction
        .commit()
        .map_err(|error| format!("Failed to commit SQLite usage records inbox: {error}"))?;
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

    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    if object.len() != 1 {
        return false;
    }
    object
        .get("refresh")
        .and_then(Value::as_bool)
        .is_some_and(|enabled| enabled)
        || object
            .get("support_refresh")
            .and_then(Value::as_bool)
            .is_some_and(|enabled| enabled)
}

fn persist_raw_usage_messages_from_source(
    root: &Path,
    source: &str,
    raw_messages: Vec<String>,
    config: &GuiConfigFile,
) -> Result<UsagePersistOutcome, String> {
    let mut connection = open_usage_database_at(root)?;
    enqueue_usage_raw_messages(&mut connection, source, raw_messages)?;
    process_usage_inbox(&mut connection, config)
}

fn process_usage_inbox(
    connection: &mut Connection,
    config: &GuiConfigFile,
) -> Result<UsagePersistOutcome, String> {
    let rows = list_processable_usage_inbox(connection, USAGE_INBOX_PROCESS_LIMIT)?;
    if rows.is_empty() {
        return Ok(UsagePersistOutcome::default());
    }
    let mut valid_rows = Vec::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in rows {
        let parsed = serde_json::from_str::<Value>(&row.raw_message)
            .map_err(|error| format!("Failed to parse inbox JSON: {error}"))
            .and_then(|value| normalize_usage_record(value, config));
        match parsed {
            Ok(mut record) => {
                record.collector_source = row.source.clone();
                valid_rows.push(row);
                records.push(record);
            }
            Err(error) => mark_usage_inbox_decode_failed(connection, row.id, &error)?,
        }
    }
    if records.is_empty() {
        return Ok(UsagePersistOutcome {
            inserted: 0,
            deleted: enforce_usage_database_limit(connection)?,
        });
    }

    let persist_result = (|| -> Result<usize, String> {
        let transaction = connection
            .transaction()
            .map_err(|error| format!("Failed to begin SQLite inbox processing transaction: {error}"))?;
        let inserted = insert_usage_records_in_transaction(&transaction, &records)?;
        let processed_at = Local::now().to_rfc3339();
        for (row, record) in valid_rows.iter().zip(records.iter()) {
            transaction
                .execute(
                    r#"
                    UPDATE usage_inbox
                    SET status = 'processed', attempt_count = attempt_count + 1,
                        last_error = '', usage_event_key = ?1,
                        processed_at = ?2, updated_at = ?2
                    WHERE id = ?3
                    "#,
                    params![record.id, processed_at, row.id],
                )
                .map_err(|error| format!("Failed to mark SQLite usage records inbox as processed: {error}"))?;
        }
        transaction
            .commit()
            .map_err(|error| format!("Failed to commit SQLite inbox processing transaction: {error}"))?;
        Ok(inserted)
    })();
    match persist_result {
        Ok(inserted) => Ok(UsagePersistOutcome {
            inserted,
            deleted: enforce_usage_database_limit(connection)?,
        }),
        Err(error) => {
            mark_usage_inbox_process_failed(connection, &valid_rows, &error)?;
            Err(error)
        }
    }
}

fn list_processable_usage_inbox(
    connection: &Connection,
    limit: usize,
) -> Result<Vec<UsageInboxRow>, String> {
    let mut statement = connection
        .prepare(
            r#"
            SELECT id, source, raw_message, attempt_count
            FROM usage_inbox
            WHERE status IN ('pending', 'process_failed')
              AND attempt_count < ?1
            ORDER BY id ASC
            LIMIT ?2
            "#,
        )
        .map_err(|error| format!("Failed to prepare SQLite usage records inbox read: {error}"))?;
    let rows = statement
        .query_map(
            params![
                USAGE_INBOX_MAX_ATTEMPTS,
                limit.min(i64::MAX as usize) as i64
            ],
            |row| {
                Ok(UsageInboxRow {
                    id: row.get(0)?,
                    source: row.get(1)?,
                    raw_message: row.get(2)?,
                    attempt_count: row.get(3)?,
                })
            },
        )
        .map_err(|error| format!("Failed to query SQLite usage records inbox: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read SQLite usage records inbox: {error}"))?;
    Ok(rows)
}

fn mark_usage_inbox_decode_failed(
    connection: &Connection,
    id: i64,
    error: &str,
) -> Result<(), String> {
    let now = Local::now().to_rfc3339();
    connection
        .execute(
            r#"
            UPDATE usage_inbox
            SET status = 'decode_failed', attempt_count = attempt_count + 1,
                last_error = ?1, processed_at = ?2, updated_at = ?2
            WHERE id = ?3
            "#,
            params![bounded_usage_inbox_error(error), now, id],
        )
        .map(|_| ())
        .map_err(|update_error| {
            format!("Error marking SQLite usage records inbox decode failure: {update_error}")
        })
}

fn mark_usage_inbox_process_failed(
    connection: &Connection,
    rows: &[UsageInboxRow],
    error: &str,
) -> Result<(), String> {
    let now = Local::now().to_rfc3339();
    let error = bounded_usage_inbox_error(error);
    for row in rows {
        let next_attempt = row.attempt_count.saturating_add(1);
        let status = if next_attempt >= USAGE_INBOX_MAX_ATTEMPTS {
            "discarded"
        } else {
            "process_failed"
        };
        connection
            .execute(
                r#"
                UPDATE usage_inbox
                SET status = ?1, attempt_count = ?2, last_error = ?3,
                    processed_at = CASE WHEN ?1 = 'discarded' THEN ?4 ELSE NULL END,
                    updated_at = ?4
                WHERE id = ?5
                "#,
                params![status, next_attempt, error, now, row.id],
            )
            .map_err(|update_error| {
                format!("Error marking SQLite usage records inbox processing failure: {update_error}")
            })?;
    }
    Ok(())
}

fn bounded_usage_inbox_error(error: &str) -> String {
    error.chars().take(1_000).collect()
}

fn cleanup_usage_inbox(connection: &Connection, now: DateTime<Local>) -> Result<(), String> {
    let processed_cutoff = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|value| value.and_local_timezone(Local).single())
        .unwrap_or(now)
        .to_rfc3339();
    let failed_cutoff = (now - chrono::Duration::days(7)).to_rfc3339();
    connection
        .execute(
            "DELETE FROM usage_inbox WHERE status = 'processed' AND processed_at < ?1",
            params![processed_cutoff],
        )
        .map_err(|error| format!("Failed to clean up processed usage records inbox: {error}"))?;
    connection
        .execute(
            "DELETE FROM usage_inbox WHERE status IN ('decode_failed', 'discarded') AND updated_at < ?1",
            params![failed_cutoff],
        )
        .map_err(|error| format!("Failed to clean up failed usage records inbox: {error}"))?;
    Ok(())
}

#[cfg(test)]
fn insert_usage_records(
    connection: &mut Connection,
    records: &[UsageRecord],
) -> Result<usize, String> {
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Failed to begin SQLite usage records transaction: {error}"))?;
    let inserted = insert_usage_records_in_transaction(&transaction, records)?;
    transaction
        .commit()
        .map_err(|error| format!("Failed to commit SQLite usage records: {error}"))?;
    Ok(inserted)
}

fn insert_usage_records_in_transaction(
    transaction: &Transaction<'_>,
    records: &[UsageRecord],
) -> Result<usize, String> {
    if records.is_empty() {
        return Ok(0);
    }
    let mut statement = transaction
        .prepare(
            r#"
            INSERT INTO usage_events (
                event_key, timestamp, timestamp_ms, local_hour, latency_ms, ttft_ms,
                source, auth_index, failed, provider, model, alias, reasoning_effort,
                service_tier, response_service_tier, executor_type, endpoint, auth_type,
                api_key_hash, api_key_display, api_key_remark, request_id,
                api_group_key, model_alias, client_ip, x_forwarded_for, user_agent,
                generate, cached_tokens, collector_source,
                input_tokens, output_tokens, reasoning_tokens, cache_read_tokens,
                cache_creation_tokens, total_tokens, canceled, failure_status,
                failure_body, created_at, response_model
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20,
                ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30,
                ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40, ?41
            )
            "#,
        )
        .map_err(|error| format!("Failed to prepare SQLite usage records write: {error}"))?;
    let created_at = Local::now().to_rfc3339();
    let mut inserted = 0_usize;
    for record in records {
        let api_group_key = if !record.api_group_key.trim().is_empty() {
            record.api_group_key.as_str()
        } else if !record.api_key_hash.trim().is_empty() {
            record.api_key_hash.as_str()
        } else if !record.provider.trim().is_empty() {
            record.provider.as_str()
        } else if !record.endpoint.trim().is_empty() {
            record.endpoint.as_str()
        } else {
            "unknown"
        };
        let collector_source = if record.collector_source.trim().is_empty() {
            "legacy_json"
        } else {
            record.collector_source.as_str()
        };
        inserted = inserted.saturating_add(
            statement
                .execute(params![
                    record.id,
                    record.timestamp,
                    record_timestamp_millis(record),
                    record_local_hour(record),
                    to_sql_i64(record.latency_ms),
                    record.ttft_ms.map(to_sql_i64),
                    record.source,
                    record.auth_index,
                    record.failed,
                    record.provider,
                    record.model,
                    record.alias,
                    record.reasoning_effort,
                    record.service_tier,
                    record.response_service_tier,
                    record.executor_type,
                    record.endpoint,
                    record.auth_type,
                    record.api_key_hash,
                    record.api_key_display,
                    record.api_key_remark,
                    record.request_id,
                    api_group_key,
                    if record.alias.trim().is_empty() {
                        None::<&str>
                    } else {
                        Some(record.alias.as_str())
                    },
                    record.client_ip,
                    record.x_forwarded_for,
                    record.user_agent,
                    record.generate,
                    to_sql_i64(record.cached_tokens),
                    collector_source,
                    to_sql_i64(record.tokens.input_tokens),
                    to_sql_i64(record.tokens.output_tokens),
                    to_sql_i64(record.tokens.reasoning_tokens),
                    to_sql_i64(record.tokens.cache_read_tokens),
                    to_sql_i64(record.tokens.cache_creation_tokens),
                    to_sql_i64(record.tokens.total_tokens),
                    record.canceled,
                    i64::from(record.failure_status),
                    record.failure_body,
                    created_at,
                    record.response_model,
                ])
                .map_err(|error| format!("Failed to write SQLite usage records: {error}"))?,
        );
    }
    Ok(inserted)
}

fn normalize_usage_record(value: Value, config: &GuiConfigFile) -> Result<UsageRecord, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "CPA usage record must be a JSON object".to_string())?;
    let timestamp = string_field(object, "timestamp")
        .filter(|value| DateTime::parse_from_rfc3339(value).is_ok())
        .unwrap_or_else(|| Local::now().to_rfc3339());
    let request_id = string_field(object, "request_id")
        .ok_or_else(|| "CPA usage record must contain request_id".to_string())?;
    let api_key = string_field(object, "api_key").unwrap_or_default();
    let api_key_hash = hash_text(&api_key);
    let api_key_remark = config
        .api_keys
        .iter()
        .find(|entry| entry.key == api_key)
        .map(|entry| entry.remark.clone())
        .unwrap_or_default();
    let provider = string_field(object, "provider").unwrap_or_default();
    let executor_type = string_field(object, "executor_type").unwrap_or_default();
    let auth_type = string_field(object, "auth_type").unwrap_or_default();
    let tokens_object = object.get("tokens").and_then(Value::as_object);
    let cache_read_present = tokens_object
        .and_then(|tokens| tokens.get("cache_read_tokens"))
        .is_some();
    let raw_cache_read_tokens = token_u64(tokens_object, "cache_read_tokens");
    let cache_creation_tokens = token_u64(tokens_object, "cache_creation_tokens");
    let raw_cached_tokens =
        token_u64(tokens_object, "cached_tokens").max(token_u64(tokens_object, "cache_tokens"));
    let token_breakdown = parse_token_breakdown(object, tokens_object, cache_read_present);
    let normalized_tokens = normalize_keeper_tokens(
        &executor_type,
        &provider,
        &auth_type,
        token_breakdown,
        KeeperTokenValues {
            input: token_u64(tokens_object, "input_tokens"),
            output: token_u64(tokens_object, "output_tokens"),
            reasoning: token_u64(tokens_object, "reasoning_tokens"),
            cached: raw_cached_tokens,
            cache_read: raw_cache_read_tokens,
            cache_read_present,
            cache_creation: cache_creation_tokens,
            total: token_u64(tokens_object, "total_tokens"),
            clamped: ClampedTokenFields {
                input: token_was_negative(tokens_object, "input_tokens"),
                output: token_was_negative(tokens_object, "output_tokens"),
                reasoning: token_was_negative(tokens_object, "reasoning_tokens"),
                cached: token_was_negative(tokens_object, "cached_tokens")
                    || token_was_negative(tokens_object, "cache_tokens"),
                cache_read: token_was_negative(tokens_object, "cache_read_tokens"),
                cache_creation: token_was_negative(tokens_object, "cache_creation_tokens"),
                total: token_was_negative(tokens_object, "total_tokens"),
            },
        },
    );
    let tokens = UsageTokenStats {
        input_tokens: normalized_tokens.input,
        output_tokens: normalized_tokens.output,
        reasoning_tokens: normalized_tokens.reasoning,
        cache_read_tokens: normalized_tokens.cache_read,
        cache_creation_tokens: normalized_tokens.cache_creation,
        total_tokens: normalized_tokens.total,
    };
    let id = request_id.clone();
    let endpoint = string_field(object, "endpoint").unwrap_or_default();
    let failed = object
        .get("failed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (failure_status, failure_body) = usage_failure_details(object);
    let canceled = failed && usage_failure_is_canceled(failure_status, &failure_body);
    let generate = object
        .get("generate")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            !(executor_type == "CodexWebsocketsExecutor"
                && !failed
                && tokens.input_tokens == 0
                && tokens.output_tokens == 0
                && tokens.reasoning_tokens == 0
                && tokens.cache_read_tokens == 0
                && tokens.cache_creation_tokens == 0
                && tokens.total_tokens == 0)
        });
    let api_group_key = if api_key_hash.is_empty() {
        if !provider.is_empty() {
            provider.clone()
        } else if !endpoint.is_empty() {
            endpoint.clone()
        } else {
            "unknown".to_string()
        }
    } else {
        api_key_hash.clone()
    };
    Ok(UsageRecord {
        id,
        row_id: None,
        timestamp,
        latency_ms: u64_field(object, "latency_ms"),
        ttft_ms: optional_u64_field(object, "ttft_ms"),
        source: string_field(object, "source").unwrap_or_default(),
        source_display: String::new(),
        auth_index: string_field(object, "auth_index").unwrap_or_default(),
        failed,
        canceled,
        failure_status,
        failure_body,
        provider,
        api_group_key,
        model: string_field(object, "resolved_model")
            .or_else(|| string_field(object, "resolvedModel"))
            .or_else(|| string_field(object, "model"))
            .unwrap_or_else(|| "unknown".to_string()),
        response_model: string_field(object, "response_model")
            .or_else(|| string_field(object, "responseModel")).unwrap_or_default(),
        cost: None,
        alias: string_field(object, "alias")
            .or_else(|| string_field(object, "requested_model"))
            .or_else(|| string_field(object, "requestedModel")).unwrap_or_default(),
        client_ip: string_field(object, "client_ip"),
        x_forwarded_for: string_field(object, "x_forwarded_for"),
        user_agent: string_field(object, "user_agent"),
        reasoning_effort: string_field(object, "reasoning_effort").unwrap_or_default(),
        service_tier: string_field(object, "service_tier").unwrap_or_default(),
        response_service_tier: string_field(object, "response_service_tier").unwrap_or_default(),
        executor_type,
        endpoint,
        auth_type,
        api_key_hash,
        api_key_display: mask_api_key(&api_key),
        api_key_remark,
        request_id,
        generate,
        cached_tokens: normalized_tokens.cached,
        collector_source: HTTP_USAGE_QUEUE_SOURCE.to_string(),
        tokens,
    })
}

fn usage_failure_body(value: &Value) -> String {
    let body = match value {
        Value::String(value) => value.trim().to_string(),
        Value::Null => String::new(),
        value => serde_json::to_string(value).unwrap_or_default(),
    };
    if body.chars().count() <= MAX_USAGE_FAILURE_BODY_CHARS {
        body
    } else {
        let mut bounded = body
            .chars()
            .take(MAX_USAGE_FAILURE_BODY_CHARS)
            .collect::<String>();
        bounded.push('…');
        bounded
    }
}

fn usage_failure_details(object: &serde_json::Map<String, Value>) -> (u16, String) {
    let failure = object.get("fail").and_then(Value::as_object);
    let status = failure
        .and_then(|value| value.get("status_code").or_else(|| value.get("statusCode")))
        .and_then(Value::as_u64)
        .unwrap_or_default()
        .min(u16::MAX as u64) as u16;
    let body = failure
        .and_then(|value| value.get("body"))
        .map(usage_failure_body)
        .unwrap_or_default();
    (status, body)
}

fn usage_failure_is_canceled(status: u16, body: &str) -> bool {
    if status == 499 {
        return true;
    }
    let body = body.to_ascii_lowercase();
    body.contains("context canceled") || body.contains("client closed request")
}

fn default_usage_generate() -> bool {
    true
}

fn build_usage_filter(query: &UsageQuery) -> UsageSqlFilter {
    let mut clauses = Vec::<String>::new();
    let mut params = Vec::<SqlValue>::new();
    if let Some(start) = query.start.as_deref().and_then(parse_timestamp_millis) {
        clauses.push("timestamp_ms >= ?".to_string());
        params.push(SqlValue::Integer(start));
    }
    if let Some(end) = query.end.as_deref().and_then(parse_timestamp_millis) {
        clauses.push("timestamp_ms <= ?".to_string());
        params.push(SqlValue::Integer(end));
    }
    add_text_filter(
        &mut clauses,
        &mut params,
        USAGE_DISPLAY_MODEL_SQL,
        query.model.as_deref(),
    );
    add_text_filter(
        &mut clauses,
        &mut params,
        "provider",
        query.provider.as_deref(),
    );
    add_text_filter(&mut clauses, &mut params, "source", query.source.as_deref());
    if let Some(upstream) = query.upstream.as_deref().filter(|value| !value.is_empty()) {
        if let Some(group) = upstream.strip_prefix("group:") {
            match serde_json::from_str::<Vec<String>>(group) {
                Ok(keys) if !keys.is_empty() && keys.iter().all(|key| key.starts_with("auth:")) => {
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
    add_text_filter(
        &mut clauses,
        &mut params,
        "api_key_hash",
        query.api_key_hash.as_deref(),
    );
    if let Some(canceled) = query.canceled {
        clauses.push("canceled = ?".to_string());
        params.push(SqlValue::Integer(i64::from(canceled)));
    }
    if let Some(failed) = query.failed {
        if failed {
            clauses.push("failed != 0 AND canceled = 0".to_string());
        } else {
            clauses.push("failed = 0".to_string());
        }
    }
    UsageSqlFilter {
        clause: if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        },
        params,
    }
}

fn add_text_filter(
    clauses: &mut Vec<String>,
    params: &mut Vec<SqlValue>,
    column: &str,
    value: Option<&str>,
) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        clauses.push(format!("{column} = ? COLLATE NOCASE"));
        params.push(SqlValue::Text(value.to_string()));
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_collector_status(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, state: crate::runtime::State<'_, UsageCollectorState>,) -> Result<UsageCollectorStatus, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        state.status()
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_overview(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery) -> Result<UsageOverview, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        run_usage_task(move || load_usage_overview(&open_usage_database()?, &query)).await
    }).await
}

const TPS_MIN_GENERATION_MS: i64 = 100;

fn load_usage_overview(
    connection: &Connection,
    query: &UsageQuery,
) -> Result<UsageOverview, String> {
    let filter = build_usage_filter(query);
    let (speed_predicate, speed_duration) = if query.speed_mode.as_deref() == Some("ttft") {
        (format!("failed = 0 AND canceled = 0 AND generate != 0 AND output_tokens > 0 AND ttft_ms IS NOT NULL AND ttft_ms > 0 AND latency_ms > ttft_ms AND latency_ms - ttft_ms >= {TPS_MIN_GENERATION_MS}"), "latency_ms - ttft_ms")
    } else {
        ("failed = 0 AND canceled = 0 AND generate != 0 AND output_tokens > 0 AND latency_ms > 0".to_string(), "latency_ms")
    };
    let summary_sql = format!(
        r#"
        SELECT
            COUNT(*),
            COALESCE(SUM(CASE WHEN failed = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN canceled != 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(reasoning_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_creation_tokens), 0),
            COALESCE(SUM(total_tokens), 0),
            COALESCE(SUM(latency_ms), 0),
            COALESCE(
                SUM(CASE WHEN {speed_predicate} THEN output_tokens END) * 1000.0
                / NULLIF(SUM(CASE WHEN {speed_predicate} THEN {speed_duration} END), 0),
                0.0
            ),
            COALESCE(SUM(CASE WHEN {speed_predicate} THEN 1 ELSE 0 END), 0),
            MIN(timestamp_ms),
            MAX(timestamp_ms)
        FROM usage_events{}
        "#,
        filter.clause
    );
    let summary = connection
        .query_row(
            &summary_sql,
            params_from_iter(filter.params.iter()),
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, f64>(11)?,
                    row.get::<_, i64>(12)?,
                    row.get::<_, Option<i64>>(13)?,
                    row.get::<_, Option<i64>>(14)?,
                ))
            },
        )
        .map_err(|error| format!("Failed to count SQLite usage records: {error}"))?;

    let (estimated_cost, priced_requests) = load_estimated_cost(connection, &filter)?;

    let timeline_sql = format!(
        r#"
        SELECT
            CASE
                WHEN timestamp_ms > 0 THEN
                    strftime('%Y-%m-%d-%H-', datetime(timestamp_ms / 1000, 'unixepoch', 'localtime'))
                    || CASE
                        WHEN CAST(strftime('%M', datetime(timestamp_ms / 1000, 'unixepoch', 'localtime')) AS INTEGER) < 30
                        THEN '00'
                        ELSE '30'
                    END
                ELSE local_hour || '-00'
            END,
            {USAGE_DISPLAY_MODEL_SQL},
            COUNT(*),
            COALESCE(SUM(CASE WHEN failed = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN canceled != 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(total_tokens), 0)
        FROM usage_events{}
        GROUP BY 1, 2
        ORDER BY 1 ASC, 2 ASC
        "#,
        filter.clause
    );
    let mut statement = connection
        .prepare(&timeline_sql)
        .map_err(|error| format!("Failed to prepare SQLite usage trend query: {error}"))?;
    let timeline_rows = statement
        .query_map(params_from_iter(filter.params.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                from_sql_i64(row.get(2)?),
                from_sql_i64(row.get(3)?),
                from_sql_i64(row.get(4)?),
                from_sql_i64(row.get(5)?),
                from_sql_i64(row.get(6)?),
            ))
        })
        .map_err(|error| format!("Failed to query SQLite usage trends: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read SQLite usage trends: {error}"))?;
    let mut grouped = BTreeMap::<String, UsageTimelinePoint>::new();
    for (hour, model, requests, success, failure, canceled, tokens) in timeline_rows {
        let point = grouped.entry(hour.clone()).or_insert_with(|| UsageTimelinePoint {
            hour,
            ..UsageTimelinePoint::default()
        });
        point.requests = point.requests.saturating_add(requests);
        point.success = point.success.saturating_add(success);
        point.failure = point.failure.saturating_add(failure);
        point.canceled = point.canceled.saturating_add(canceled);
        point.tokens = point.tokens.saturating_add(tokens);
        if let Some(existing) = point.models.iter_mut().find(|item| item.key == model) {
            existing.requests = existing.requests.saturating_add(requests);
            existing.tokens = existing.tokens.saturating_add(tokens);
        } else {
            point.models.push(UsageTimelineModel {
                key: model.clone(),
                label: model,
                tokens,
                requests,
            });
        }
    }
    let timeline = grouped
        .into_values()
        .map(|mut point| {
            point.models.sort_by(|left, right| {
                right
                    .tokens
                    .cmp(&left.tokens)
                    .then_with(|| left.key.cmp(&right.key))
            });
            point
        })
        .collect::<Vec<_>>();

    let mut overview = UsageOverview {
        total_requests: from_sql_i64(summary.0),
        success_count: from_sql_i64(summary.1),
        failure_count: from_sql_i64(summary.2),
        canceled_count: from_sql_i64(summary.3),
        input_tokens: from_sql_i64(summary.4),
        output_tokens: from_sql_i64(summary.5),
        reasoning_tokens: from_sql_i64(summary.6),
        cache_read_tokens: from_sql_i64(summary.7),
        cache_creation_tokens: from_sql_i64(summary.8),
        total_tokens: from_sql_i64(summary.9),
        estimated_cost,
        priced_requests,
        timeline,
        ..UsageOverview::default()
    };
    if overview.total_requests > 0 {
        let completed_requests = overview
            .success_count
            .saturating_add(overview.failure_count);
        if completed_requests > 0 {
            overview.success_rate =
                overview.success_count as f64 * 100.0 / completed_requests as f64;
        }
        overview.average_latency_ms =
            from_sql_i64(summary.10) as f64 / overview.total_requests as f64;
        overview.tps = summary.11;
        overview.tps_sample_count = from_sql_i64(summary.12);
        if overview.input_tokens > 0 {
            overview.cache_hit_rate =
                (overview.cache_read_tokens as f64 / overview.input_tokens as f64).min(1.0);
        }
        let minutes = query_window_minutes(query, summary.13, summary.14);
        overview.rpm = overview.total_requests as f64 / minutes;
        overview.tpm = overview.total_tokens as f64 / minutes;
    }
    Ok(overview)
}

fn load_estimated_cost(
    connection: &Connection,
    filter: &UsageSqlFilter,
) -> Result<(f64, u64), String> {
    let prices = load_model_prices(connection)?;
    let groups = load_usage_cost_groups(connection, filter)?;
    Ok(sum_usage_cost(&groups, &prices))
}

fn load_usage_cost_groups(
    connection: &Connection,
    filter: &UsageSqlFilter,
) -> Result<Vec<UsageCostGroup>, String> {
    let long_context_sql = format!(
        "input_tokens > {LONG_CONTEXT_INPUT_TOKEN_THRESHOLD} OR (input_tokens > {GROK_47_LONG_CONTEXT_INPUT_TOKEN_THRESHOLD} AND {GROK_47_MODEL_SQL})"
    );
    let sql = format!(
        r#"
        SELECT
            model,
            alias,
            service_tier,
            response_service_tier,
            executor_type,
            provider,
            auth_type,
            COUNT(*),
            COALESCE(SUM(input_tokens), 0),
            COALESCE(SUM(output_tokens), 0),
            COALESCE(SUM(cache_read_tokens), 0),
            COALESCE(SUM(cache_creation_tokens), 0),
            COALESCE(SUM(CASE WHEN ({long_context_sql}) THEN input_tokens ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN ({long_context_sql}) THEN output_tokens ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN ({long_context_sql}) THEN cache_read_tokens ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN ({long_context_sql}) THEN cache_creation_tokens ELSE 0 END), 0),
            COALESCE(SUM(total_tokens), 0)
        FROM usage_events{}
        GROUP BY model, alias, service_tier, response_service_tier, executor_type, provider, auth_type
        "#,
        filter.clause
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| format!("Failed to prepare usage cost query: {error}"))?;
    let groups = statement
        .query_map(params_from_iter(filter.params.iter()), |row| {
            Ok(UsageCostGroup {
                model: row.get(0)?,
                alias: row.get(1)?,
                service_tier: row.get(2)?,
                response_service_tier: row.get(3)?,
                executor_type: row.get(4)?,
                provider: row.get(5)?,
                auth_type: row.get(6)?,
                requests: from_sql_i64(row.get(7)?),
                tokens: CostTokens {
                    input: from_sql_i64(row.get(8)?),
                    output: from_sql_i64(row.get(9)?),
                    cache_read: from_sql_i64(row.get(10)?),
                    cache_creation: from_sql_i64(row.get(11)?),
                    long_input: from_sql_i64(row.get(12)?),
                    long_output: from_sql_i64(row.get(13)?),
                    long_cache_read: from_sql_i64(row.get(14)?),
                    long_cache_creation: from_sql_i64(row.get(15)?),
                },
                total_tokens: from_sql_i64(row.get(16)?),
            })
        })
        .map_err(|error| format!("Failed to query usage costs: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read usage costs: {error}"))?;
    Ok(groups)
}

fn sum_usage_cost(groups: &[UsageCostGroup], prices: &HashMap<String, ModelPrice>) -> (f64, u64) {
    let mut total_cost = 0.0;
    let mut priced_requests = 0_u64;
    for group in groups {
        let Some((model, price)) = resolve_model_price(&group.model, &group.alias, prices) else {
            continue;
        };
        let identity = format!(
            "{} {} {}",
            group.executor_type, group.provider, group.auth_type
        )
        .to_ascii_lowercase();
        let service_tier =
            if identity.contains("codex") || group.response_service_tier.trim().is_empty() {
                group.service_tier.as_str()
            } else {
                group.response_service_tier.as_str()
            };
        total_cost += cost_for_price(model, service_tier, &group.tokens, &price);
        priced_requests = priced_requests.saturating_add(group.requests);
    }
    (total_cost, priced_requests)
}

fn cost_for_price(model: &str, service_tier: &str, tokens: &CostTokens, price: &ModelPrice) -> f64 {
    let price = enriched_model_price(model, price);
    let long_output_multiplier = if is_model_family(model, "grok-4.7") {
        2.0
    } else {
        1.5
    };
    let short_cost = cost_for_token_segment(
        tokens.input.saturating_sub(tokens.long_input),
        tokens.output.saturating_sub(tokens.long_output),
        tokens.cache_read.saturating_sub(tokens.long_cache_read),
        tokens
            .cache_creation
            .saturating_sub(tokens.long_cache_creation),
        &price,
        1.0,
        1.0,
    );
    let long_cost = cost_for_token_segment(
        tokens.long_input,
        tokens.long_output,
        tokens.long_cache_read,
        tokens.long_cache_creation,
        &price,
        2.0,
        long_output_multiplier,
    );
    let tier = service_tier.trim().to_ascii_lowercase();
    let multiplier = match tier.as_str() {
        "flex" | "batch" => 0.5,
        "priority" | "fast" => service_tier_multiplier(model),
        _ => 1.0,
    };
    // A grouped total can contain both context lengths. Long-context overrides
    // must not suppress the service-tier multiplier on its short requests.
    let long_multiplier = if matches!(tier.as_str(), "priority" | "fast")
        && !is_model_family(model, "gpt-6")
    {
        1.0
    } else {
        multiplier
    };
    short_cost * multiplier + long_cost * long_multiplier
}

fn usage_record_cost(record: &UsageRecord, prices: &HashMap<String, ModelPrice>) -> Option<UsageRecordCost> {
    let (model, price) = resolve_model_price(&record.model, &record.alias, prices)?;
    let input = record.tokens.input_tokens;
    // Keep the same context buckets and tier selection as the aggregate pricing query.
    let long = input > LONG_CONTEXT_INPUT_TOKEN_THRESHOLD
        || (input > GROK_47_LONG_CONTEXT_INPUT_TOKEN_THRESHOLD && is_model_family(model, "grok-4.7"));
    let tokens = CostTokens {
        input,
        output: record.tokens.output_tokens,
        cache_read: record.tokens.cache_read_tokens,
        cache_creation: record.tokens.cache_creation_tokens,
        long_input: if long { input } else { 0 },
        long_output: if long { record.tokens.output_tokens } else { 0 },
        long_cache_read: if long { record.tokens.cache_read_tokens } else { 0 },
        long_cache_creation: if long { record.tokens.cache_creation_tokens } else { 0 },
    };
    let identity = format!("{} {} {}", record.executor_type, record.provider, record.auth_type).to_ascii_lowercase();
    let tier = if identity.contains("codex") || record.response_service_tier.trim().is_empty() {
        &record.service_tier
    } else {
        &record.response_service_tier
    };
    Some(UsageRecordCost {
        total: cost_for_price(model, tier, &tokens, &price),
        pricing_model: price.model,
    })
}

fn cost_for_token_segment(
    input: u64,
    output: u64,
    cache_read: u64,
    cache_creation: u64,
    price: &ModelPrice,
    input_multiplier: f64,
    output_multiplier: f64,
) -> f64 {
    let prompt = input.saturating_sub(cache_read.saturating_add(cache_creation));
    ((prompt as f64 * price.prompt
        + cache_read as f64 * price.cache_read
        + cache_creation as f64 * price.cache_creation)
        * input_multiplier
        + output as f64 * price.completion * output_multiplier)
        / TOKENS_PER_PRICE_UNIT
}

fn official_model_price(model: &str) -> Option<ModelPrice> {
    find_model_price(cached_bundled_model_prices().ok()?, model).cloned()
}

fn bundled_model_prices() -> Result<HashMap<String, ModelPrice>, String> {
    cached_bundled_model_prices().cloned()
}

fn cached_bundled_model_prices() -> Result<&'static HashMap<String, ModelPrice>, String> {
    static PRICES: LazyLock<Result<HashMap<String, ModelPrice>, String>> =
        LazyLock::new(|| parse_model_price_catalog(BUNDLED_MODEL_PRICE_CATALOG, "builtin", 0));
    PRICES.as_ref().map_err(Clone::clone)
}

fn parse_model_price_catalog(
    content: &str,
    source: &str,
    updated_at_ms: i64,
) -> Result<HashMap<String, ModelPrice>, String> {
    let catalog = serde_json::from_str::<ModelPriceCatalog>(content)
        .map_err(|error| format!("Failed to parse model pricing file: {error}"))?;
    if catalog.schema_version != 1 {
        return Err(format!(
            "Unsupported model pricing file version {}",
            catalog.schema_version
        ));
    }
    if catalog.models.is_empty() {
        return Err("Model pricing file contains no models".to_string());
    }
    let _catalog_updated_at = catalog.updated_at;
    let mut prices = HashMap::with_capacity(catalog.models.len());
    for (model, entry) in catalog.models {
        let cache_read = entry.cache_read_per_1_m.unwrap_or(0.0);
        let cache_creation = entry.cache_creation_per_1_m.unwrap_or(0.0);
        let price = ModelPrice {
            model: model.trim().to_string(),
            prompt: entry.input_per_1_m,
            completion: entry.output_per_1_m,
            cache_read,
            cache_creation,
            prompt_configured: true,
            completion_configured: true,
            cache_read_configured: entry.cache_read_per_1_m.is_some(),
            cache_creation_configured: entry.cache_creation_per_1_m.is_some(),
            source: source.to_string(),
            source_model_id: String::new(),
            updated_at_ms,
        };
        validate_model_price(&price)?;
        prices.insert(price.model.clone(), price);
    }
    Ok(prices)
}

fn parse_models_dev_prices(
    content: &str,
    updated_at_ms: i64,
) -> Result<Vec<ModelPrice>, String> {
    let catalog: Value = serde_json::from_str(content)
        .map_err(|error| format!("Failed to parse models.dev pricing: {error}"))?;
    let providers = catalog
        .get("providers")
        .and_then(Value::as_object)
        .or_else(|| catalog.as_object())
        .ok_or("Invalid models.dev pricing catalog format")?;
    let mut prices = Vec::new();
    for (provider, entry) in providers {
        let Some(models) = entry
            .get("models")
            .and_then(Value::as_object)
        else {
            continue;
        };
        for (model_id, entry) in models {
            let Some(cost) = entry.get("cost") else {
                continue;
            };
            let (Some(prompt), Some(completion)) = (
                cost.get("input").and_then(Value::as_f64),
                cost.get("output").and_then(Value::as_f64),
            ) else {
                continue;
            };
            let cache_read = cost.get("cache_read").and_then(Value::as_f64);
            let cache_creation = cost.get("cache_write").and_then(Value::as_f64);
            let price = ModelPrice {
                model: model_id.trim().to_string(),
                prompt,
                completion,
                cache_read: cache_read.unwrap_or(0.0),
                cache_creation: cache_creation.unwrap_or(0.0),
                prompt_configured: true,
                completion_configured: true,
                cache_read_configured: cache_read.is_some(),
                cache_creation_configured: cache_creation.is_some(),
                source: "models.dev".to_string(),
                source_model_id: format!("{provider}/{model_id}"),
                updated_at_ms,
            };
            validate_model_price(&price)?;
            prices.push(price);
        }
    }
    if prices.is_empty() {
        return Err("models.dev has no available model pricing".to_string());
    }
    Ok(prices)
}

fn parse_litellm_prices(content: &str, updated_at_ms: i64) -> Result<Vec<ModelPrice>, String> {
    let catalog: Value = serde_json::from_str(content)
        .map_err(|error| format!("Failed to parse LiteLLM pricing: {error}"))?;
    let models = catalog.as_object().ok_or("Invalid LiteLLM pricing catalog format")?;
    let mut prices = Vec::new();
    for (model_id, entry) in models {
        let mode = entry.get("mode").and_then(Value::as_str).unwrap_or_default();
        if !matches!(mode, "chat" | "completion" | "responses") {
            continue;
        }
        if let Some(modalities) = entry.get("supported_output_modalities").and_then(Value::as_array) {
            if !modalities.iter().any(|value| value.as_str() == Some("text")) {
                continue;
            }
        }
        let (Some(prompt), Some(completion)) = (
            entry.get("input_cost_per_token").and_then(Value::as_f64),
            entry.get("output_cost_per_token").and_then(Value::as_f64),
        ) else {
            continue;
        };
        let cache_read = entry
            .get("cache_read_input_token_cost")
            .and_then(Value::as_f64)
            .or_else(|| entry.get("input_cost_per_token_cache_hit").and_then(Value::as_f64));
        let cache_creation = entry
            .get("cache_creation_input_token_cost")
            .and_then(Value::as_f64);
        let price = ModelPrice {
            model: model_id.trim().to_string(),
            prompt: prompt * TOKENS_PER_PRICE_UNIT,
            completion: completion * TOKENS_PER_PRICE_UNIT,
            cache_read: cache_read.unwrap_or(0.0) * TOKENS_PER_PRICE_UNIT,
            cache_creation: cache_creation.unwrap_or(0.0) * TOKENS_PER_PRICE_UNIT,
            prompt_configured: true,
            completion_configured: true,
            cache_read_configured: cache_read.is_some(),
            cache_creation_configured: cache_creation.is_some(),
            source: "litellm-sync".to_string(),
            source_model_id: model_id.clone(),
            updated_at_ms,
        };
        if validate_model_price(&price).is_ok() {
            prices.push(price);
        }
    }
    if prices.is_empty() {
        return Err("LiteLLM has no available model pricing".to_string());
    }
    Ok(prices)
}

fn parse_models_dev_capabilities(
    content: &str,
    updated_at_ms: i64,
) -> Result<Vec<ModelCapabilities>, String> {
    let catalog: Value = serde_json::from_str(content)
        .map_err(|error| format!("Failed to parse models.dev capabilities: {error}"))?;
    let providers = catalog
        .as_object()
        .ok_or("Invalid models.dev capabilities catalog format")?;
    let mut capabilities = Vec::new();
    for (provider, entry) in providers {
        let Some(models) = entry.get("models").and_then(Value::as_object) else {
            continue;
        };
        for (model_id, model) in models {
            let limit = model.get("limit");
            let context_window = limit
                .and_then(|limit| limit.get("context"))
                .and_then(Value::as_u64)
                .filter(|value| *value > 0);
            let max_output_tokens = limit
                .and_then(|limit| limit.get("output"))
                .and_then(Value::as_u64)
                .filter(|value| *value > 0);
            let input_modalities = model
                .get("modalities")
                .and_then(|modalities| modalities.get("input"))
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if context_window.is_none()
                && max_output_tokens.is_none()
                && input_modalities.is_empty()
            {
                continue;
            }
            capabilities.push(ModelCapabilities {
                model: model_id.trim().to_string(),
                context_window,
                max_output_tokens,
                input_modalities,
                source: "models.dev".to_string(),
                source_model_id: format!("{provider}/{model_id}"),
                updated_at_ms,
            });
        }
    }
    if capabilities.is_empty() {
        return Err("models.dev has no available model capabilities".to_string());
    }
    Ok(capabilities)
}

fn parse_litellm_capabilities(
    content: &str,
    updated_at_ms: i64,
) -> Result<Vec<ModelCapabilities>, String> {
    let catalog: Value = serde_json::from_str(content)
        .map_err(|error| format!("Failed to parse LiteLLM capabilities: {error}"))?;
    let models = catalog.as_object().ok_or("Invalid LiteLLM capabilities catalog format")?;
    let mut capabilities = Vec::new();
    for (model_id, entry) in models {
        let context_window = entry.get("max_input_tokens").and_then(Value::as_u64).filter(|value| *value > 0);
        let max_output_tokens = entry.get("max_output_tokens").and_then(Value::as_u64).filter(|value| *value > 0);
        let mut input_modalities = vec!["text".to_string()];
        if entry.get("supports_vision").and_then(Value::as_bool) == Some(true) {
            input_modalities.push("image".to_string());
        }
        if entry.get("supports_audio_input").and_then(Value::as_bool) == Some(true) {
            input_modalities.push("audio".to_string());
        }
        if context_window.is_none() && max_output_tokens.is_none() {
            continue;
        }
        capabilities.push(ModelCapabilities {
            model: model_id.trim().to_string(),
            context_window,
            max_output_tokens,
            input_modalities,
            source: "litellm-sync".to_string(),
            source_model_id: model_id.trim().to_string(),
            updated_at_ms,
        });
    }
    if capabilities.is_empty() {
        return Err("LiteLLM has no available model capabilities".to_string());
    }
    Ok(capabilities)
}

fn upsert_model_capabilities(
    connection: &Connection,
    capabilities: &[ModelCapabilities],
) -> Result<(), String> {
    for capability in capabilities {
        let model = capability.model.trim();
        if model.is_empty() {
            continue;
        }
        connection
            .execute(
                r#"
                INSERT INTO model_capabilities (
                    model, context_window, max_output_tokens, input_modalities,
                    source, source_model_id, updated_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ON CONFLICT(model) DO UPDATE SET
                    context_window = excluded.context_window,
                    max_output_tokens = excluded.max_output_tokens,
                    input_modalities = excluded.input_modalities,
                    source = excluded.source,
                    source_model_id = excluded.source_model_id,
                    updated_at_ms = excluded.updated_at_ms
                "#,
                params![
                    model,
                    capability.context_window,
                    capability.max_output_tokens,
                    capability.input_modalities.join(","),
                    capability.source,
                    capability.source_model_id,
                    capability.updated_at_ms,
                ],
            )
            .map_err(|error| format!("Failed to save model capabilities: {error}"))?;
    }
    Ok(())
}

pub(crate) fn load_model_capabilities(
    connection: &Connection,
) -> Result<Vec<ModelCapabilities>, String> {
    let mut statement = connection
        .prepare(
            r#"
            SELECT model, context_window, max_output_tokens, input_modalities,
                   source, source_model_id, updated_at_ms
            FROM model_capabilities
            "#,
        )
        .map_err(|error| format!("Failed to read model capabilities: {error}"))?;
    let rows = statement
        .query_map([], |row| {
            let modalities: String = row.get(3).unwrap_or_default();
            Ok(ModelCapabilities {
                model: row.get(0)?,
                context_window: row.get(1).ok(),
                max_output_tokens: row.get(2).ok(),
                input_modalities: modalities
                    .split(',')
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
                    .collect(),
                source: row.get(4).unwrap_or_default(),
                source_model_id: row.get(5).unwrap_or_default(),
                updated_at_ms: row.get(6).unwrap_or_default(),
            })
        })
        .map_err(|error| format!("Failed to read model capabilities: {error}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read model capabilities: {error}"))
}

/// Loads the external catalog once per operation, without reading request history.
pub fn load_model_capabilities_snapshot() -> Vec<ModelCapabilities> {
    let Ok(connection) = open_usage_database() else {
        return Vec::new();
    };
    load_model_capabilities(&connection).unwrap_or_default()
}

pub(crate) async fn refresh_model_capabilities_catalog() -> Result<usize, String> {
    let client = reqwest::Client::builder()
        .user_agent("EasyCLIProxyAPI/0.2.97")
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| format!("Failed to create capability synchronization client: {error}"))?;
    let now = Local::now().timestamp_millis();
    let mut imported = Vec::new();
    let mut failures = Vec::new();
    for (source_name, source_url, models_dev) in [
        ("Models.dev", MODEL_PRICE_SYNC_URL, true),
        ("LiteLLM", LITELLM_PRICE_SYNC_URL, false),
    ] {
        match fetch_model_price_catalog(&client, source_name, source_url).await {
            Ok(content) => {
                let parsed = if models_dev {
                    parse_models_dev_capabilities(&content, now)
                } else {
                    parse_litellm_capabilities(&content, now)
                };
                match parsed {
                    Ok(capabilities) => imported.extend(capabilities),
                    Err(error) => failures.push(error),
                }
            }
            Err(error) => failures.push(error),
        }
    }
    if imported.is_empty() {
        return Err(if failures.is_empty() {
            "No external model capability catalog is available".to_string()
        } else {
            failures.join("; ")
        });
    }
    let imported_count = imported.len();
    run_usage_task(move || {
        let mut connection = open_usage_database()?;
        let transaction = connection
            .transaction()
            .map_err(|error| format!("Failed to begin saving model capabilities: {error}"))?;
        upsert_model_capabilities(&transaction, &imported)?;
        transaction
            .commit()
            .map_err(|error| format!("Failed to commit model capabilities: {error}"))?;
        Ok(imported_count)
    })
    .await
}

/// Refreshes the external capability catalog at most once per day. Failures are
/// non-fatal: the local catalog simply keeps whatever it imported last time.
pub async fn ensure_model_capabilities_catalog() -> Result<(), String> {
    let stale = run_usage_task(|| {
        let connection = open_usage_database()?;
        let latest: Option<i64> = connection
            .query_row(
                "SELECT MAX(updated_at_ms) FROM model_capabilities",
                [],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()
            .map_err(|error| format!("Failed to read model capability catalog age: {error}"))?
            .flatten();
        Ok(latest.is_none_or(|latest| {
            latest < Local::now().timestamp_millis() - MODEL_CAPABILITY_SYNC_MAX_AGE_MS
        }))
    })
    .await?;
    if stale {
        refresh_model_capabilities_catalog().await?;
    }
    Ok(())
}

fn find_model_price<'a>(
    prices: &'a HashMap<String, ModelPrice>,
    model: &str,
) -> Option<&'a ModelPrice> {
    if let Some(price) = find_exact_model_price(prices, model, |_| true) {
        return Some(price);
    }
    let normalized_tail = normalized_model_tail(model);
    prices
        .iter()
        .filter_map(|(key, price)| {
            let key_tail = normalized_model_tail(key);
            normalized_tail
                .starts_with(&format!("{key_tail}-"))
                .then_some((key_tail.len(), price))
        })
        .max_by_key(|(length, _)| *length)
        .map(|(_, price)| price)
}

fn find_exact_model_price<'a>(
    prices: &'a HashMap<String, ModelPrice>,
    model: &str,
    accepts: impl Fn(&ModelPrice) -> bool,
) -> Option<&'a ModelPrice> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    if let Some(price) = prices.get(model).filter(|price| accepts(price)) {
        return Some(price);
    }
    let case_insensitive = prices
        .iter()
        .filter(|(key, price)| key.eq_ignore_ascii_case(model) && accepts(price))
        .collect::<Vec<_>>();
    if case_insensitive.len() == 1 {
        return Some(case_insensitive[0].1);
    }
    let tail = canonical_model_tail(model);
    let exact_tail = prices
        .iter()
        .filter(|(key, price)| canonical_model_tail(key) == tail && accepts(price))
        .collect::<Vec<_>>();
    if exact_tail.len() == 1 {
        return Some(exact_tail[0].1);
    }
    None
}

fn resolve_model_price<'a>(
    model: &'a str,
    alias: &'a str,
    prices: &HashMap<String, ModelPrice>,
) -> Option<(&'a str, ModelPrice)> {
    // Price the routed model first. Manual entries remain editable in the merged
    // catalog, but must not hide an automatic price from the bundled catalog.
    let automatic = find_exact_model_price(prices, model, |price| price.source != "manual")
        .or_else(|| {
            find_exact_model_price(cached_bundled_model_prices().ok()?, model, |_| true)
        });
    if let Some(price) = automatic {
        return Some((model, price.clone()));
    }
    for candidate in [model, alias] {
        if let Some(price) = find_exact_model_price(prices, candidate, |price| price.source == "manual") {
            return Some((model, price.clone()));
        }
    }
    None
}

fn enriched_model_price(model: &str, price: &ModelPrice) -> ModelPrice {
    let mut price = price.clone();
    if let Some(official) = official_model_price(model) {
        if !price.prompt_configured && price.prompt <= 0.0 {
            price.prompt = official.prompt;
        }
        if !price.completion_configured && price.completion <= 0.0 {
            price.completion = official.completion;
        }
    }
    price
}

fn is_model_family(model: &str, family: &str) -> bool {
    let normalized = model
        .trim()
        .to_ascii_lowercase()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();
    normalized == family || normalized.starts_with(&format!("{family}-"))
}

fn service_tier_multiplier(model: &str) -> f64 {
    if is_model_family(model, "gpt-5.5") {
        2.5
    } else if is_model_family(model, "gpt-6")
        || is_model_family(model, "gpt-5.6")
        || is_model_family(model, "gpt-5.4")
        || is_model_family(model, "gpt-5.4-mini")
        || is_model_family(model, "gpt-5.3-codex")
    {
        2.0
    } else {
        1.0
    }
}

fn load_model_prices(connection: &Connection) -> Result<HashMap<String, ModelPrice>, String> {
    let mut merged = bundled_model_prices()?;
    let mut statement = connection
        .prepare(
            r#"
            SELECT model, prompt_per_1m, completion_per_1m,
                   cache_read_per_1m, cache_creation_per_1m,
                   prompt_configured, completion_configured,
                   cache_read_configured, cache_creation_configured,
                   source, source_model_id, updated_at_ms
            FROM model_prices ORDER BY model
            "#,
        )
        .map_err(|error| format!("Failed to prepare model pricing query: {error}"))?;
    let prices = statement
        .query_map([], |row| {
            Ok(ModelPrice {
                model: row.get(0)?,
                prompt: row.get(1)?,
                completion: row.get(2)?,
                cache_read: row.get(3)?,
                cache_creation: row.get(4)?,
                prompt_configured: row.get(5)?,
                completion_configured: row.get(6)?,
                cache_read_configured: row.get(7)?,
                cache_creation_configured: row.get(8)?,
                source: row.get(9)?,
                source_model_id: row.get(10)?,
                updated_at_ms: row.get(11)?,
            })
        })
        .map_err(|error| format!("Failed to query model pricing: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read model pricing: {error}"))?;
    for price in prices {
        if price.source != "litellm" {
            if let Some(existing) = merged
                .keys()
                .find(|model| model.eq_ignore_ascii_case(&price.model))
                .cloned()
            {
                merged.remove(&existing);
            }
            merged.insert(price.model.clone(), price);
        }
    }
    Ok(merged)
}

fn validate_model_price(price: &ModelPrice) -> Result<(), String> {
    if price.model.trim().is_empty() {
        return Err("Model name cannot be empty".to_string());
    }
    for value in [
        price.prompt,
        price.completion,
        price.cache_read,
        price.cache_creation,
    ] {
        if !value.is_finite() || value < 0.0 {
            return Err(format!("Model {} contains invalid pricing", price.model));
        }
    }
    Ok(())
}

fn upsert_model_price(connection: &Connection, price: &ModelPrice) -> Result<(), String> {
    validate_model_price(price)?;
    connection
        .execute(
            r#"
            INSERT INTO model_prices (
                model, prompt_per_1m, completion_per_1m,
                cache_read_per_1m, cache_creation_per_1m,
                prompt_configured, completion_configured,
                cache_read_configured, cache_creation_configured,
                source, source_model_id, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(model) DO UPDATE SET
                prompt_per_1m = excluded.prompt_per_1m,
                completion_per_1m = excluded.completion_per_1m,
                cache_per_1m = 0,
                cache_read_per_1m = excluded.cache_read_per_1m,
                cache_creation_per_1m = excluded.cache_creation_per_1m,
                prompt_configured = excluded.prompt_configured,
                completion_configured = excluded.completion_configured,
                cache_read_configured = excluded.cache_read_configured,
                cache_creation_configured = excluded.cache_creation_configured,
                source = excluded.source,
                source_model_id = excluded.source_model_id,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![
                price.model.trim(),
                price.prompt,
                price.completion,
                price.cache_read,
                price.cache_creation,
                price.prompt_configured,
                price.completion_configured,
                price.cache_read_configured,
                price.cache_creation_configured,
                price.source,
                price.source_model_id,
                price.updated_at_ms,
            ],
        )
        .map_err(|error| format!("Failed to save model pricing: {error}"))?;
    Ok(())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_pricing(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery) -> Result<UsagePricing, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        run_usage_task(move || load_usage_pricing(&open_usage_database()?, &query)).await
    }).await
}

fn load_usage_pricing(connection: &Connection, query: &UsageQuery) -> Result<UsagePricing, String> {
    let filter = build_usage_filter(query);
    let prices = load_model_prices(connection)?;
    let groups = load_usage_cost_groups(connection, &filter)?;
    let mut rows = HashMap::<String, UsagePriceRow>::new();
    let mut total_requests = 0_u64;
    let mut priced_requests = 0_u64;
    let mut total_cost = 0.0;
    for group in &groups {
        total_requests = total_requests.saturating_add(group.requests);
        let entry = rows
            .entry(group.model.clone())
            .or_insert_with(|| UsagePriceRow {
                model: group.model.clone(),
                ..UsagePriceRow::default()
            });
        entry.requests = entry.requests.saturating_add(group.requests);
        entry.input_tokens = entry.input_tokens.saturating_add(group.tokens.input);
        entry.output_tokens = entry.output_tokens.saturating_add(group.tokens.output);
        entry.cache_read_tokens = entry
            .cache_read_tokens
            .saturating_add(group.tokens.cache_read);
        entry.cache_creation_tokens = entry
            .cache_creation_tokens
            .saturating_add(group.tokens.cache_creation);
        entry.total_tokens = entry.total_tokens.saturating_add(group.total_tokens);

        if let Some((model, price)) = resolve_model_price(&group.model, &group.alias, &prices) {
            let identity = format!(
                "{} {} {}",
                group.executor_type, group.provider, group.auth_type
            )
            .to_ascii_lowercase();
            let service_tier =
                if identity.contains("codex") || group.response_service_tier.trim().is_empty() {
                    group.service_tier.as_str()
                } else {
                    group.response_service_tier.as_str()
                };
            let cost = cost_for_price(model, service_tier, &group.tokens, &price);
            entry.estimated_cost += cost;
            entry.price = Some(enriched_model_price(model, &price));
            total_cost += cost;
            priced_requests = priced_requests.saturating_add(group.requests);
        }
    }
    for price in prices.values() {
        rows.entry(price.model.clone())
            .or_insert_with(|| UsagePriceRow {
                model: price.model.clone(),
                price: Some(enriched_model_price(&price.model, price)),
                ..UsagePriceRow::default()
            });
    }
    let mut rows = rows.into_values().collect::<Vec<_>>();
    rows.sort_by(|left, right| {
        left.price
            .is_some()
            .cmp(&right.price.is_some())
            .then_with(|| right.requests.cmp(&left.requests))
            .then_with(|| left.model.cmp(&right.model))
    });
    Ok(UsagePricing {
        rows,
        total_cost,
        total_requests,
        priced_requests,
        saved_prices: prices.len(),
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_model_price(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, mut price: ModelPrice) -> Result<(), String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        price.model = price.model.trim().to_string();
        price.source = "manual".to_string();
        price.source_model_id.clear();
        price.updated_at_ms = Local::now().timestamp_millis();
        run_usage_task(move || upsert_model_price(&open_usage_database()?, &price)).await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn delete_usage_model_price(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, model: String) -> Result<(), String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        run_usage_task(move || {
            let connection = open_usage_database()?;
            connection
                .execute(
                    "DELETE FROM model_prices WHERE model = ?1 COLLATE NOCASE",
                    params![model.trim()],
                )
                .map_err(|error| format!("Failed to delete model pricing: {error}"))?;
            Ok(())
        })
        .await
    }).await
}

fn sync_price_for_model<'a>(model: &str, prices: &'a [ModelPrice]) -> Option<&'a ModelPrice> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    let exact = prices
        .iter()
        .filter(|price| price.source_model_id.eq_ignore_ascii_case(model))
        .collect::<Vec<_>>();
    if exact.len() == 1 {
        return Some(exact[0]);
    }
    let tail = model.rsplit('/').next().unwrap_or(model);
    let family = tail.to_ascii_lowercase();
    let mut candidates = prices
        .iter()
        .filter(|price| price.model.eq_ignore_ascii_case(tail))
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        let normalized = canonical_model_tail(tail);
        candidates = prices
            .iter()
            .filter(|price| canonical_model_tail(&price.model) == normalized)
            .collect();
    }
    let provider = if family.starts_with("gpt-")
        || family.starts_with("chatgpt-")
        || family.starts_with("o1-")
        || family.starts_with("o3-")
        || family.starts_with("o4-")
    {
        Some("openai")
    } else if family.starts_with("claude-") {
        Some("anthropic")
    } else if family.starts_with("gemini-") {
        Some("google")
    } else if family.starts_with("deepseek-") {
        Some("deepseek")
    } else if family.starts_with("grok-") {
        Some("xai")
    } else {
        None
    };
    if let Some(provider) = provider {
        let official = candidates
            .iter()
            .filter(|price| price.source_model_id.starts_with(&format!("{provider}/")))
            .collect::<Vec<_>>();
        if official.len() == 1 {
            return Some(official[0]);
        }
    }
    (candidates.len() == 1).then(|| candidates[0])
}

fn build_model_price_preview(
    models: &[(String, String)],
    remote_prices: &[ModelPrice],
    source: &str,
    source_url: &str,
) -> ModelPriceSyncPreview {
    let mut matches = Vec::new();
    let mut unmatched = Vec::new();
    for (model, alias) in models {
        let matched = [model.as_str(), alias.as_str()]
            .into_iter()
            .find_map(|candidate| sync_price_for_model(candidate, remote_prices));
        if let Some(price) = matched {
            let mut price = price.clone();
            price.model = model.clone();
            matches.push(price);
        } else {
            unmatched.push(model.clone());
        }
    }
    ModelPriceSyncPreview {
        source: source.to_string(),
        source_url: source_url.to_string(),
        matches,
        unmatched,
    }
}

fn collect_price_preview_models(
    connection: &Connection,
    query: &UsageQuery,
) -> Result<Vec<(String, String)>, String> {
    let mut models = std::collections::BTreeMap::<String, (String, String)>::new();
    for price in load_model_prices(connection)?.values() {
        models.insert(price.model.to_ascii_lowercase(), (price.model.clone(), String::new()));
    }
    let filter = build_usage_filter(query);
    for group in load_usage_cost_groups(connection, &filter)? {
        let entry = models
            .entry(group.model.to_ascii_lowercase())
            .or_insert_with(|| (group.model, String::new()));
        if entry.1.is_empty() && !group.alias.trim().is_empty() {
            entry.1 = group.alias;
        }
    }
    Ok(models.into_values().collect())
}

async fn fetch_model_price_catalog_once(
    client: &reqwest::Client,
    source_name: &str,
    source_url: &str,
) -> Result<String, (bool, String)> {
    let mut response = client
        .get(source_url)
        .send()
        .await
        .map_err(|error| (true, format!("Failed to connect to {source_name}: {error}")))?;
    let status = response.status();
    if !status.is_success() {
        let retryable = status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS;
        return Err((retryable, format!("Failed to read {source_name} pricing: HTTP {status}")));
    }
    if response.content_length().is_some_and(|length| length > MODEL_PRICE_SYNC_MAX_BYTES as u64) {
        return Err((false, format!("{source_name} pricing catalog is too large")));
    }
    let mut content = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| (true, format!("Failed to read {source_name} response: {error}")))?
    {
        if content.len().saturating_add(chunk.len()) > MODEL_PRICE_SYNC_MAX_BYTES {
            return Err((false, format!("{source_name} pricing catalog is too large")));
        }
        content.extend_from_slice(&chunk);
    }
    String::from_utf8(content)
        .map_err(|error| (true, format!("{source_name} response is not UTF-8: {error}")))
}

async fn fetch_model_price_catalog(
    client: &reqwest::Client,
    source_name: &str,
    source_url: &str,
) -> Result<String, String> {
    for attempt in 1..=MODEL_PRICE_SYNC_ATTEMPTS {
        match fetch_model_price_catalog_once(client, source_name, source_url).await {
            Ok(content) => return Ok(content),
            Err((true, _)) if attempt < MODEL_PRICE_SYNC_ATTEMPTS => {
                tokio::time::sleep(Duration::from_millis(400 * attempt as u64)).await;
            }
            Err((retryable, error)) => {
                return Err(if retryable {
                    format!("{error} (attempted {attempt} times)")
                } else {
                    error
                });
            }
        }
    }
    unreachable!("Attempt to read the pricing catalog at least once")
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn preview_usage_model_prices(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery,
    source: String,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,) -> Result<ModelPriceSyncPreview, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        let (source_name, source_url) = match source.as_str() {
            "models-dev" => ("Models.dev", MODEL_PRICE_SYNC_URL),
            "litellm" => ("LiteLLM", LITELLM_PRICE_SYNC_URL),
            _ => return Err("Unsupported pricing source".to_string()),
        };
        let config = gui_config_state.snapshot()?;
        let client_builder = reqwest::Client::builder()
            .user_agent("EasyCLIProxyAPI/0.2.97")
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(60));
        let proxy_url = config.proxy_url.trim();
        let client = apply_configured_proxy(client_builder, proxy_url)
            .map_err(|error| format!("Failed to configure pricing synchronization proxy: {error}"))?
            .build()
            .map_err(|error| format!("Failed to create pricing synchronization client: {error}"))?;
        let content = fetch_model_price_catalog(&client, source_name, source_url).await?;
        let now = Local::now().timestamp_millis();
        let remote_prices = if source == "models-dev" {
            parse_models_dev_prices(&content, now)?
        } else {
            parse_litellm_prices(&content, now)?
        };

        run_usage_task(move || {
            let connection = open_usage_database()?;
            let models = collect_price_preview_models(&connection, &query)?;
            Ok(build_model_price_preview(
                &models,
                &remote_prices,
                source_name,
                source_url,
            ))
        })
        .await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn apply_usage_model_prices(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, prices: Vec<ModelPrice>) -> Result<ModelPriceSyncResult, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        let mut seen = std::collections::HashSet::new();
        for price in &prices {
            validate_model_price(price)?;
            if !matches!(price.source.as_str(), "models.dev" | "litellm-sync")
                || price.source_model_id.trim().is_empty()
            {
                return Err("Invalid pricing synchronization source".to_string());
            }
            if !seen.insert(price.model.to_ascii_lowercase()) {
                return Err(format!("Duplicate model pricing: {}", price.model));
            }
        }
        run_usage_task(move || {
            let mut connection = open_usage_database()?;
            let transaction = connection
                .transaction()
                .map_err(|error| format!("Failed to begin saving model pricing: {error}"))?;
            for mut price in prices.iter().cloned() {
                price.model = price.model.trim().to_string();
                price.updated_at_ms = Local::now().timestamp_millis();
                upsert_model_price(&transaction, &price)?;
            }
            transaction
                .commit()
                .map_err(|error| format!("Failed to commit model pricing: {error}"))?;
            Ok(ModelPriceSyncResult { imported: prices.len() })
        })
        .await
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_analysis(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,) -> Result<UsageAnalysis, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        let config = if usage_target().is_some() { GuiConfigFile::default() } else { gui_config_state.snapshot()? };
        let metadata = sources::fetch(&config).await;
        run_usage_task(move || {
            let connection = open_usage_database()?;
            let registry = sources::resolve(&connection, metadata)?;
            let mut analysis = load_usage_analysis_with_notes(&connection, &query, &config, &HashMap::new())?;
            sources::apply_analysis(&mut analysis, &registry);
            Ok(analysis)
        }).await
    }).await
}

#[cfg(test)]
fn load_usage_analysis(
    connection: &Connection,
    query: &UsageQuery,
    config: &GuiConfigFile,
) -> Result<UsageAnalysis, String> {
    load_usage_analysis_with_notes(connection, query, config, &HashMap::new())
}

fn load_usage_analysis_with_notes(
    connection: &Connection,
    query: &UsageQuery,
    config: &GuiConfigFile,
    notes: &HashMap<String, String>,
) -> Result<UsageAnalysis, String> {
    let filter = build_usage_filter(query);
    let sql = format!(
        r#"
        SELECT
            {USAGE_DISPLAY_MODEL_SQL},
            COALESCE(NULLIF(TRIM(provider), ''), 'Unknown Provider'),
            COALESCE(NULLIF(TRIM(source), ''), 'Unknown source'),
            COALESCE(NULLIF(TRIM(api_key_hash), ''), 'Unrecorded key'),
            MAX(TRIM(api_key_remark)), MAX(TRIM(api_key_display)),
            COUNT(*),
            COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(total_tokens), 0), TRIM(auth_index)
        FROM usage_events{}
        GROUP BY 1, 2, 3, 4, 10
        "#,
        filter.clause
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| format!("Failed to prepare usage analytics query: {error}"))?;
    let mut rows = statement
        .query(params_from_iter(filter.params.iter()))
        .map_err(|error| format!("Failed to query usage analytics: {error}"))?;
    let mut categories: [HashMap<String, UsageCategory>; 4] = Default::default();
    let mut key_labels = HashMap::<String, (String, String)>::new();
    let mut source_labels = HashMap::<String, String>::new();
    let mut source_notes = HashMap::<String, Option<String>>::new();
    let read_result = (|| -> rusqlite::Result<()> {
        while let Some(row) = rows.next()? {
            let requests = from_sql_i64(row.get(6)?);
            let failures = from_sql_i64(row.get(7)?);
            let tokens = from_sql_i64(row.get(8)?);
            let provider: String = row.get(1)?;
            let source: String = row.get(2)?;
            let auth_index: String = row.get(9)?;
            if let Some(note) = notes.get(&auth_index) {
                // Historical indexes can disappear after reimporting a file.
                // Only conflicting known notes make a source ambiguous.
                source_notes.entry(source.clone())
                    .and_modify(|current| {
                        if current.as_ref() != Some(note) {
                            *current = None;
                        }
                    })
                    .or_insert_with(|| Some(note.clone()));
            }
            let label = usage_source_display(config, &provider, &source);
            source_labels.entry(source.clone())
                .and_modify(|current| {
                    // A source may represent several credentials; avoid assigning
                    // one credential's note to an ambiguous aggregate.
                    if *current != label {
                        *current = usage_source_display(config, "", &source);
                    }
                })
                .or_insert(label);
            for (index, group) in categories.iter_mut().enumerate() {
                let key: String = row.get(index)?;
                if index == 3 {
                    let remark: String = row.get(4)?;
                    let display: String = row.get(5)?;
                    let labels = key_labels.entry(key.clone()).or_default();
                    if remark > labels.0 {
                        labels.0 = remark;
                    }
                    if display > labels.1 {
                        labels.1 = display;
                    }
                }
                let category = group.entry(key.clone()).or_insert_with(|| UsageCategory {
                    label: key.clone(),
                    key,
                    ..UsageCategory::default()
                });
                category.requests = category.requests.saturating_add(requests);
                category.failures = category.failures.saturating_add(failures);
                category.tokens = category.tokens.saturating_add(tokens);
            }
        }
        Ok(())
    })();
    read_result.map_err(|error| format!("Failed to read usage analytics: {error}"))?;
    let [models, providers, sources, api_keys] = categories.map(sorted_usage_categories);
    let sources = sources
        .into_iter()
        .map(|mut category| {
            if let Some(Some(note)) = source_notes.get(&category.key) {
                category.label = note.clone();
            } else if let Some(label) = source_labels.get(&category.key) {
                category.label = label.clone();
            }
            category
        })
        .collect();
    let current_key_labels = usage_api_key_labels(config);
    let api_keys = api_keys
        .into_iter()
        .map(|mut category| {
            let (remark, display) = current_key_labels
                .get(&category.key)
                .cloned()
                .unwrap_or_else(|| key_labels.remove(&category.key).unwrap_or_default());
            category.label = api_key_category_label(remark, display);
            category
        })
        .collect();
    Ok(UsageAnalysis {
        models,
        providers,
        sources,
        api_keys,
        upstreams: load_usage_upstreams(connection, query, config)?,
    })
}

// Keep source labels readable like keeper; identity remains in the filter value.
fn usage_upstream_label(config: &GuiConfigFile, provider: &str, source: &str, _auth_index: &str) -> String {
    if !source.trim().is_empty() && !config.api_keys.iter().any(|entry| entry.key == source.trim()) {
        return usage_source_display(config, provider, source);
    }
    if provider.trim().is_empty() { "Unknown source".to_string() } else { provider.trim().to_string() }
}

fn load_usage_upstreams(connection: &Connection, query: &UsageQuery, config: &GuiConfigFile) -> Result<Vec<UsageUpstream>, String> {
    let filter = build_usage_filter(query);
    let sql = format!("SELECT {USAGE_UPSTREAM_SQL}, MAX(provider), MAX(source), MAX(TRIM(auth_index)), COUNT(*), SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), SUM(total_tokens) FROM usage_events{} GROUP BY 1 ORDER BY 7 DESC, 1", filter.clause);
    let mut statement = connection.prepare(&sql).map_err(|error| format!("Failed to prepare upstream query: {error}"))?;
    let rows = statement.query_map(params_from_iter(filter.params.iter()), |row| {
        let provider: String = row.get(1)?;
        let source: String = row.get(2)?;
        let auth_index: String = row.get(3)?;
        Ok(UsageUpstream {
            category: UsageCategory {
                key: row.get(0)?,
                label: usage_upstream_label(config, &provider, &source, &auth_index),
                requests: from_sql_i64(row.get(4)?),
                failures: from_sql_i64(row.get(5)?),
                tokens: from_sql_i64(row.get(6)?),
            },
            provider,
            is_default: auth_index.trim().is_empty(),
        })
    }).map_err(|error| format!("Failed to query upstreams: {error}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|error| format!("Failed to read upstreams: {error}"))
}

fn sorted_usage_categories(categories: HashMap<String, UsageCategory>) -> Vec<UsageCategory> {
    let mut categories: Vec<_> = categories.into_values().collect();
    categories.sort_by(|left, right| {
        right
            .tokens
            .cmp(&left.tokens)
            .then_with(|| right.requests.cmp(&left.requests))
            .then_with(|| left.key.cmp(&right.key))
    });
    categories
}

#[cfg(test)]
fn load_source_categories(
    connection: &Connection,
    query: &UsageQuery,
    config: &GuiConfigFile,
) -> Result<Vec<UsageCategory>, String> {
    let mut categories = load_simple_categories(connection, query, "source", "Unknown source")?;
    for category in &mut categories {
        category.label = usage_source_display(config, "", &category.key);
    }
    Ok(categories)
}

#[cfg(test)]
fn load_simple_categories(
    connection: &Connection,
    query: &UsageQuery,
    column: &str,
    fallback: &str,
) -> Result<Vec<UsageCategory>, String> {
    let filter = build_usage_filter(query);
    let sql = format!(
        r#"
        SELECT
            COALESCE(NULLIF(TRIM({column}), ''), ?),
            COUNT(*),
            COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(total_tokens), 0)
        FROM usage_events{}
        GROUP BY 1
        ORDER BY 4 DESC, 2 DESC
        "#,
        filter.clause
    );
    let mut values = Vec::with_capacity(filter.params.len() + 1);
    values.push(SqlValue::Text(fallback.to_string()));
    values.extend(filter.params);
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| format!("Failed to prepare SQLite usage analytics query: {error}"))?;
    let categories = statement
        .query_map(params_from_iter(values.iter()), |row| {
            let key = row.get::<_, String>(0)?;
            Ok(UsageCategory {
                label: key.clone(),
                key,
                requests: from_sql_i64(row.get(1)?),
                failures: from_sql_i64(row.get(2)?),
                tokens: from_sql_i64(row.get(3)?),
            })
        })
        .map_err(|error| format!("Failed to query SQLite usage analytics: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read SQLite usage analytics: {error}"))?;
    Ok(categories)
}

#[cfg(test)]
fn load_api_key_categories(
    connection: &Connection,
    query: &UsageQuery,
) -> Result<Vec<UsageCategory>, String> {
    let filter = build_usage_filter(query);
    let sql = format!(
        r#"
        SELECT
            COALESCE(NULLIF(TRIM(api_key_hash), ''), 'Unrecorded key'),
            MAX(TRIM(api_key_remark)),
            MAX(TRIM(api_key_display)),
            COUNT(*),
            COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(total_tokens), 0)
        FROM usage_events{}
        GROUP BY 1
        ORDER BY 6 DESC, 4 DESC
        "#,
        filter.clause
    );
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| format!("Failed to prepare SQLite API Key usage analytics query: {error}"))?;
    let categories = statement
        .query_map(params_from_iter(filter.params.iter()), |row| {
            let key = row.get::<_, String>(0)?;
            let remark = row.get::<_, String>(1)?;
            let display = row.get::<_, String>(2)?;
            let label = api_key_category_label(remark, display);
            Ok(UsageCategory {
                key,
                label,
                requests: from_sql_i64(row.get(3)?),
                failures: from_sql_i64(row.get(4)?),
                tokens: from_sql_i64(row.get(5)?),
            })
        })
        .map_err(|error| format!("Failed to query SQLite API Key usage analytics: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read SQLite API Key usage analytics: {error}"))?;
    Ok(categories)
}


#[ecpa_macros::ecpa_command]
pub(crate) async fn save_usage_events_export(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, path: String, contents: String) -> Result<(), String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        crate::runtime::async_runtime::spawn_blocking(move || write_usage_events_export(&path, &contents))
            .await
            .map_err(|error| format!("Failed to save usage export: {error}"))?
    }).await
}

fn write_usage_events_export(path: &str, contents: &str) -> Result<(), String> {
    let path = validated_usage_export_path(path)?;
    fs::write(&path, contents.as_bytes())
        .map_err(|error| format!("Failed to write usage export {}: {error}", path.display()))
}

fn validated_usage_export_path(path: &str) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("Usage export path is invalid".to_string());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("Usage export path must be an absolute file path".to_string());
    }
    if path.file_name().is_none_or(|name| name.is_empty()) {
        return Err("Usage export path must include a file name".to_string());
    }
    if path.is_dir() {
        return Err("Usage export path is a directory".to_string());
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| "Usage export path has no directory".to_string())?;
    if !parent.is_dir() {
        return Err(format!(
            "Usage export directory does not exist: {}",
            parent.display()
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod save_usage_events_export_tests {
    use super::{validated_usage_export_path, write_usage_events_export};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "cpa-usage-export-{}-{}-{}",
                std::process::id(),
                label,
                stamp
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn writes_the_selected_csv_and_replaces_an_existing_file() {
        let directory = TempDir::new("write");
        let path = directory.path().join("usage.csv");
        fs::write(&path, "old").unwrap();
        let selected = path.to_string_lossy().into_owned();
        write_usage_events_export(&selected, "\u{feff}id\r\n1").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "\u{feff}id\r\n1");
    }

    #[test]
    fn rejects_relative_paths_missing_directories_and_directories() {
        let directory = TempDir::new("reject");
        assert!(validated_usage_export_path("usage.csv").is_err());
        assert!(validated_usage_export_path(&directory.path().to_string_lossy()).is_err());
        let missing = directory
            .path()
            .join("missing")
            .join("usage.csv")
            .to_string_lossy()
            .into_owned();
        assert!(write_usage_events_export(&missing, "id").is_err());
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_usage_events(remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>, target_revision: u32, query: UsageQuery,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,) -> Result<UsageEventPage, String> {
    let target = remote.usage_target(Some(target_revision)).await?;
    USAGE_TARGET.scope(target, async move {
        let config = if usage_target().is_some() { GuiConfigFile::default() } else { gui_config_state.snapshot()? };
        let metadata = sources::fetch(&config).await;
        run_usage_task(move || {
            let connection = open_usage_database()?;
            let registry = sources::resolve(&connection, metadata)?;
            let mut events = load_usage_events_with_notes(&connection, &query, &config, &HashMap::new())?;
            sources::apply_events(&mut events, &registry, &config);
            Ok(events)
        }).await
    }).await
}

fn load_usage_events_with_notes(
    connection: &Connection,
    query: &UsageQuery,
    config: &GuiConfigFile,
    _notes: &HashMap<String, String>,
) -> Result<UsageEventPage, String> {
    let filter = build_usage_filter(query);
    let total_sql = format!("SELECT COUNT(*) FROM usage_events{}", filter.clause);
    let total = connection
        .query_row(&total_sql, params_from_iter(filter.params.iter()), |row| {
            row.get::<_, i64>(0)
        })
        .map(from_sql_i64)
        .map_err(|error| format!("Failed to count SQLite usage events: {error}"))?
        .min(usize::MAX as u64) as usize;
    let page_size = query.page_size.unwrap_or(50).clamp(1, 5_000);
    let total_pages = total.div_ceil(page_size).max(1);
    let page = query.page.unwrap_or(1).clamp(1, total_pages);
    let offset = (page - 1).saturating_mul(page_size);

    let sql = format!(
        r#"
        SELECT
            event_key, timestamp, latency_ms, ttft_ms, source, auth_index, failed,
            provider, model, alias, reasoning_effort, service_tier,
            response_service_tier, executor_type, endpoint, auth_type,
            api_key_hash, api_key_display, api_key_remark, request_id,
            api_group_key, client_ip, x_forwarded_for, user_agent, generate,
            cached_tokens, collector_source,
            input_tokens, output_tokens, reasoning_tokens, cache_read_tokens,
            cache_creation_tokens, total_tokens, canceled, failure_status,
            failure_body, id, response_model
        FROM usage_events{}
        ORDER BY timestamp_ms DESC, id DESC
        LIMIT ? OFFSET ?
        "#,
        filter.clause
    );
    let mut values = filter.params;
    values.push(SqlValue::Integer(page_size as i64));
    values.push(SqlValue::Integer(offset.min(i64::MAX as usize) as i64));
    let mut statement = connection
        .prepare(&sql)
        .map_err(|error| format!("Failed to prepare SQLite usage event query: {error}"))?;
    let mut items = statement
        .query_map(params_from_iter(values.iter()), usage_record_from_row)
        .map_err(|error| format!("Failed to query SQLite usage events: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Failed to read SQLite usage events: {error}"))?;
    let prices = load_model_prices(connection)?;
    let current_key_labels = usage_api_key_labels(config);
    for item in &mut items {
        if let Some((remark, display)) = current_key_labels.get(&item.api_key_hash) {
            item.api_key_remark = remark.clone();
            item.api_key_display = display.clone();
        }
        let source_is_client_key = hash_text(item.source.trim()) == item.api_key_hash
            || config.api_keys.iter().any(|entry| entry.key == item.source.trim());
        let identity = if item.auth_index.trim().is_empty() && !item.source.trim().is_empty() && !source_is_client_key {
            usage_source_display(config, &item.provider, &item.source)
        } else {
            usage_upstream_label(config, &item.provider, if source_is_client_key { "" } else { &item.source }, &item.auth_index)
        };
        item.source_display = identity;
        item.cost = usage_record_cost(item, &prices);
    }
    Ok(UsageEventPage {
        items,
        total,
        page,
        page_size,
        total_pages,
    })
}

fn usage_record_from_row(row: &Row<'_>) -> rusqlite::Result<UsageRecord> {
    Ok(UsageRecord {
        id: row.get(0)?,
        row_id: Some(row.get::<_, i64>(36)?.to_string()),
        timestamp: row.get(1)?,
        latency_ms: from_sql_i64(row.get(2)?),
        ttft_ms: row.get::<_, Option<i64>>(3)?.map(from_sql_i64),
        source: row.get(4)?,
        source_display: String::new(),
        auth_index: row.get(5)?,
        failed: row.get::<_, i64>(6)? != 0,
        canceled: row.get::<_, i64>(33)? != 0,
        failure_status: row.get::<_, i64>(34)?.clamp(0, u16::MAX as i64) as u16,
        failure_body: row.get(35)?,
        provider: row.get(7)?,
        api_group_key: row.get(20)?,
        model: row.get(8)?,
        response_model: row.get(37)?,
        cost: None,
        alias: row.get(9)?,
        client_ip: row.get(21)?,
        x_forwarded_for: row.get(22)?,
        user_agent: row.get(23)?,
        reasoning_effort: row.get(10)?,
        service_tier: row.get(11)?,
        response_service_tier: row.get(12)?,
        executor_type: row.get(13)?,
        endpoint: row.get(14)?,
        auth_type: row.get(15)?,
        api_key_hash: row.get(16)?,
        api_key_display: row.get(17)?,
        api_key_remark: row.get(18)?,
        request_id: row.get(19)?,
        generate: row.get::<_, i64>(24)? != 0,
        cached_tokens: from_sql_i64(row.get(25)?),
        collector_source: row.get(26)?,
        tokens: UsageTokenStats {
            input_tokens: from_sql_i64(row.get(27)?),
            output_tokens: from_sql_i64(row.get(28)?),
            reasoning_tokens: from_sql_i64(row.get(29)?),
            cache_read_tokens: from_sql_i64(row.get(30)?),
            cache_creation_tokens: from_sql_i64(row.get(31)?),
            total_tokens: from_sql_i64(row.get(32)?),
        },
    })
}

fn total_usage_records() -> Result<u64, String> {
    let connection = open_usage_database()?;
    connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
            row.get::<_, i64>(0)
        })
        .map(from_sql_i64)
        .map_err(|error| format!("Failed to count total SQLite usage records: {error}"))
}

fn query_window_minutes(query: &UsageQuery, first: Option<i64>, last: Option<i64>) -> f64 {
    let start = query
        .start
        .as_deref()
        .and_then(parse_timestamp_millis)
        .or(first)
        .unwrap_or(0);
    let end = query
        .end
        .as_deref()
        .and_then(parse_timestamp_millis)
        .or(last)
        .unwrap_or(start);
    ((end.saturating_sub(start)) as f64 / 60_000.0).max(1.0)
}

pub(crate) fn usage_root_dir() -> Result<PathBuf, String> {
    Ok(database_root(core_base_dir()?.join(USAGE_DIR_NAME), usage_target().as_ref()))
}

pub fn database_root(root: PathBuf, target: Option<&crate::remote_cpa::Target>) -> PathBuf {
    match target { Some(target) => root.join("instances").join(target.usage_id()), None => root }
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) async fn fixture_usage_totals(base: &Path, external: Option<&crate::remote_cpa::Target>, config: &GuiConfigFile, collect: bool) -> Result<(u64, u64), String> {
    let root = database_root(base.to_owned(), external);
    initialize_usage_storage_at(&root)?;
    if collect {
        if let Some(target) = external { collect_external_batch(&root, target, config).await?; }
        else { persist_queue_items_from_source(&root, HTTP_USAGE_QUEUE_SOURCE, fetch_usage_queue(config).await?, config)?; }
    }
    let overview = load_usage_overview(&open_usage_database_at(&root)?, &UsageQuery::default())?;
    Ok((overview.total_requests, overview.total_tokens))
}

pub fn usage_database_path() -> Result<PathBuf, String> {
    Ok(usage_root_dir()?.join(USAGE_DATABASE_FILE))
}

pub fn load_agent_usage_prices() -> HashMap<String, ModelPrice> {
    let prices = usage_database_path()
        .ok()
        .filter(|path| path.is_file())
        .and_then(|path| {
            Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .ok()
        })
        .and_then(|connection| load_model_prices(&connection).ok());
    prices.unwrap_or_else(|| bundled_model_prices().unwrap_or_default())
}

pub fn resolve_agent_usage_price<'a>(
    prices: &'a HashMap<String, ModelPrice>,
    model: &str,
) -> Option<&'a ModelPrice> {
    resolve_agent_usage_price_inner(prices, model)
}

#[derive(Clone)]
struct AgentPriceCandidate {
    model_id: String,
    allow_prefix_match: bool,
}

fn clean_agent_model_id_for_pricing(model_id: &str) -> String {
    let trimmed = model_id.trim();
    let after_slash = trimmed
        .rsplit('/')
        .find(|part| !part.trim().is_empty() && !part.eq_ignore_ascii_case("models"))
        .unwrap_or(trimmed)
        .trim();
    // Handle both `<route>:<model>` (e.g. `global:deepseek-v4.1-flash`, `custom-local:deepseek-flash`)
    // and `<model>:<variant>` (e.g. `claude-opus-4-6:thinking` or Bedrock `:0`).
    let without_colon = if let Some((left, right)) = after_slash.split_once(':') {
        let left_lower = left.to_ascii_lowercase();
        if matches!(left_lower.as_str(), "global" | "us" | "eu" | "ap" | "cn")
            || left_lower.starts_with("custom")
            || left_lower.starts_with("route")
        {
            right
        } else {
            left
        }
    } else {
        after_slash
    };
    let lower = without_colon
        .trim()
        .to_ascii_lowercase();
    let without_at = if let Some((head, tail)) = lower.split_once('@') {
        if tail == "default" || tail == "latest" {
            head.to_string()
        } else {
            lower.replace('@', "-")
        }
    } else {
        lower
    };
    without_at
        .trim_end_matches("[1m]")
        .trim()
        .to_string()
}

fn strip_agent_known_namespace(model_id: &str) -> Option<String> {
    if let Some(pos) = model_id.rfind("claude-") {
        if pos > 0 {
            return Some(model_id[pos..].to_string());
        }
    }
    for prefix in [
        "openai.",
        "anthropic.",
        "google.",
        "moonshot.",
        "moonshotai.",
        "bedrock.",
        "global.",
        "workbuddyglobal-",
    ] {
        if let Some(stripped) = model_id.strip_prefix(prefix) {
            if !stripped.is_empty() {
                return Some(stripped.to_string());
            }
        }
    }
    None
}

fn strip_agent_non_anthropic_claude_prefix(model_id: &str) -> Option<String> {
    const NON_ANTHROPIC: &[&str] = &[
        "abab", "ark-code", "arctic", "astron", "codex", "command-r", "deepseek",
        "doubao", "ernie", "gemini", "gemma", "glm", "gpt", "grok", "hermes",
        "hy3", "hunyuan", "jamba", "kimi", "lfm", "llama", "longcat", "mercury",
        "mimo", "minimax", "mistral", "mixtral", "moonshot", "nemotron", "nova-",
        "openai", "qianfan", "qwen", "seed-", "solar", "stepfun",
    ];
    let rest = model_id.strip_prefix("claude-")?;
    NON_ANTHROPIC
        .iter()
        .any(|marker| rest.starts_with(marker))
        .then(|| rest.to_string())
}

fn strip_agent_bedrock_version(model_id: &str) -> Option<String> {
    let (base, suffix) = model_id.rsplit_once("-v")?;
    (!base.is_empty() && !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()))
        .then(|| base.to_string())
}

fn strip_agent_date_suffix(model_id: &str) -> Option<String> {
    let bytes = model_id.as_bytes();
    if bytes.len() > 11 {
        let start = bytes.len() - 11;
        let s = &bytes[start..];
        if s[0] == b'-'
            && s[1..5].iter().all(|b| b.is_ascii_digit())
            && s[5] == b'-'
            && s[6..8].iter().all(|b| b.is_ascii_digit())
            && s[8] == b'-'
            && s[9..11].iter().all(|b| b.is_ascii_digit())
        {
            return Some(model_id[..start].to_string());
        }
    }
    let (base, suffix) = model_id.rsplit_once('-')?;
    if base.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if suffix.len() == 8 {
        return Some(base.to_string());
    }
    if suffix.len() == 6 {
        let month: u32 = suffix[2..4].parse().unwrap_or(0);
        let day: u32 = suffix[4..6].parse().unwrap_or(0);
        if (1..=12).contains(&month) && (1..=31).contains(&day) {
            return Some(base.to_string());
        }
    }
    None
}

fn strip_agent_effort_suffix(model_id: &str) -> Option<String> {
    for suffix in ["-minimal", "-low", "-medium", "-high", "-xhigh"] {
        if let Some(base) = model_id.strip_suffix(suffix) {
            if !base.is_empty() {
                return Some(base.to_string());
            }
        }
    }
    // Strip `-max` only for Claude/Gemini effort tiers (avoid stripping `gpt-5.1-codex-max` or `qwen4-max`).
    if (model_id.starts_with("claude-") || model_id.starts_with("gemini-"))
        && model_id.ends_with("-max")
    {
        let base = &model_id[..model_id.len() - 4];
        if !base.is_empty() {
            return Some(base.to_string());
        }
    }
    None
}

fn strip_agent_gemini_flash_tiered(model_id: &str) -> Option<String> {
    let version = model_id
        .strip_prefix("gemini-")?
        .strip_suffix("-flash-tiered")?;
    (!version.is_empty()
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())))
    .then(|| format!("gemini-{version}-flash"))
}

fn strip_agent_claude_thinking(model_id: &str) -> Option<String> {
    if !model_id.starts_with("claude-")
        || strip_agent_non_anthropic_claude_prefix(model_id).is_some()
    {
        return None;
    }
    let base = model_id.strip_suffix("-thinking")?;
    (base.len() > "claude-".len()).then(|| base.to_string())
}

fn agent_should_try_prefix_match(model_id: &str) -> bool {
    if matches!(
        model_id,
        "gemini-4-hydrogen-tiered"
            | "gemini-4-hydrogen-orchestrator"
            | "gemini-flash-worker-agy"
    ) || strip_agent_gemini_flash_tiered(model_id).is_some()
    {
        return false;
    }
    let dash_count = model_id.matches('-').count();
    if model_id.starts_with("claude-") {
        return dash_count >= 3;
    }
    if ["o1", "o3", "o4", "o5"]
        .iter()
        .any(|prefix| model_id.starts_with(prefix))
    {
        return dash_count >= 1;
    }
    [
        "gpt-",
        "gemini-",
        "deepseek-",
        "qwen-",
        "glm-",
        "kimi-",
        "minimax-",
    ]
    .iter()
    .any(|prefix| model_id.starts_with(prefix))
        && dash_count >= 2
}

fn build_agent_price_candidates(model: &str) -> Vec<AgentPriceCandidate> {
    let cleaned = clean_agent_model_id_for_pricing(model);
    if cleaned.is_empty() || matches!(cleaned.as_str(), "unknown" | "null" | "none") {
        return Vec::new();
    }
    let mut candidates: Vec<AgentPriceCandidate> = Vec::new();
    let mut queue = std::collections::VecDeque::from([AgentPriceCandidate {
        model_id: cleaned,
        allow_prefix_match: true,
    }]);

    let push_unique = |list: &mut Vec<AgentPriceCandidate>, item: AgentPriceCandidate| -> bool {
        if item.model_id.is_empty() {
            return false;
        }
        if let Some(existing) = list.iter_mut().find(|entry| entry.model_id == item.model_id) {
            if !existing.allow_prefix_match && item.allow_prefix_match {
                existing.allow_prefix_match = true;
                return true;
            }
            return false;
        }
        list.push(item);
        true
    };

    while let Some(candidate) = queue.pop_front() {
        let allow_prefix_match = candidate.allow_prefix_match;
        if !push_unique(&mut candidates, candidate.clone()) {
            continue;
        }
        let id = candidate.model_id;
        let push_derived = |q: &mut std::collections::VecDeque<AgentPriceCandidate>, next: String| {
            q.push_back(AgentPriceCandidate {
                model_id: next,
                allow_prefix_match,
            });
        };
        if let Some(stripped) = strip_agent_known_namespace(&id) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_agent_non_anthropic_claude_prefix(&id) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_agent_bedrock_version(&id) {
            push_derived(&mut queue, stripped);
        }
        if id.starts_with("claude-")
            && id.contains('.')
            && strip_agent_non_anthropic_claude_prefix(&id).is_none()
        {
            push_derived(&mut queue, id.replace('.', "-"));
        }
        if let Some(stripped) = strip_agent_date_suffix(&id) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_agent_effort_suffix(&id) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_agent_gemini_flash_tiered(&id) {
            queue.push_back(AgentPriceCandidate {
                model_id: stripped,
                allow_prefix_match: false,
            });
        }
        if let Some(mapped) = match id.as_str() {
            "gemini-4-hydrogen-tiered"
            | "gemini-4-hydrogen-orchestrator"
            | "gemini-flash-worker-agy" => Some("gemini-4-hydrogen"),
            "gemini-pro-orchestrator" | "orchestrator-carbon" => Some("gemini-4-carbon"),
            "gemini-pro-orchestrator-argon"
            | "gemini-pro-orchestrator-g1-pro"
            | "orchestrator-argon" => Some("gemini-4-argon"),
            "gemini-pro-orchestrator-neon" | "orchestrator-neon" => Some("gemini-4-neon"),
            _ => None,
        } {
            queue.push_back(AgentPriceCandidate {
                model_id: mapped.to_string(),
                allow_prefix_match: false,
            });
        }
        if let Some(stripped) = strip_agent_claude_thinking(&id) {
            push_derived(&mut queue, stripped);
        }
    }
    candidates
}

fn resolve_agent_usage_price_inner<'a>(
    prices: &'a HashMap<String, ModelPrice>,
    model: &str,
) -> Option<&'a ModelPrice> {
    if let Some(price) = find_exact_model_price(prices, model, |_| true) {
        return Some(price);
    }
    let candidates = build_agent_price_candidates(model);
    if candidates.is_empty() {
        return None;
    }
    // 1. Exact case-insensitive match across normalized candidates.
    for candidate in &candidates {
        if let Some(price) = prices.get(&candidate.model_id) {
            return Some(price);
        }
        if let Some((_, price)) = prices
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(&candidate.model_id))
        {
            return Some(price);
        }
    }
    // 2. Prefix match where a catalog entry starts with `<candidate>-` (e.g. dated catalog row).
    for candidate in &candidates {
        if !candidate.allow_prefix_match || !agent_should_try_prefix_match(&candidate.model_id) {
            continue;
        }
        let prefix = format!("{}-", candidate.model_id);
        if let Some(price) = prices
            .iter()
            .filter(|(key, _)| key.to_ascii_lowercase().starts_with(&prefix))
            .min_by_key(|(key, _)| key.len())
            .map(|(_, price)| price)
        {
            return Some(price);
        }
    }
    // 3. Longest base catalog entry matching `<key>-` prefix of a candidate.
    for candidate in &candidates {
        if !candidate.allow_prefix_match {
            continue;
        }
        if let Some(price) = prices
            .iter()
            .filter_map(|(key, price)| {
                let key_lower = normalized_model_tail(key);
                if key_lower.is_empty() {
                    return None;
                }
                candidate
                    .model_id
                    .starts_with(&format!("{key_lower}-"))
                    .then_some((key_lower.len(), price))
            })
            .max_by_key(|(length, _)| *length)
            .map(|(_, price)| price)
        {
            return Some(price);
        }
    }
    None
}

fn record_local_hour(record: &UsageRecord) -> String {
    local_hour_from_timestamp(&record.timestamp)
        .unwrap_or_else(|| Local::now().format("%Y-%m-%d-%H").to_string())
}

fn local_hour_from_timestamp(value: &str) -> Option<String> {
    DateTime::parse_from_rfc3339(value).ok().map(|timestamp| {
        timestamp
            .with_timezone(&Local)
            .format("%Y-%m-%d-%H")
            .to_string()
    })
}

fn record_timestamp_millis(record: &UsageRecord) -> i64 {
    parse_timestamp_millis(&record.timestamp).unwrap_or(0)
}

fn parse_timestamp_millis(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|timestamp| timestamp.timestamp_millis())
}

fn to_sql_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

fn from_sql_i64(value: i64) -> u64 {
    value.max(0) as u64
}

fn unique_file_stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

fn string_field(object: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(|value| match value {
            Value::String(value) => Some(value.trim().to_string()),
            Value::Number(value) => Some(value.to_string()),
            _ => None,
        })
        .filter(|value| !value.is_empty())
}

fn u64_field(object: &serde_json::Map<String, Value>, key: &str) -> u64 {
    optional_u64_field(object, key).unwrap_or(0)
}

fn optional_u64_field(object: &serde_json::Map<String, Value>, key: &str) -> Option<u64> {
    object.get(key).and_then(|value| {
        value.as_u64().or_else(|| {
            value
                .as_i64()
                .map(|number| number.max(0) as u64)
                .or_else(|| value.as_str().and_then(|text| text.parse::<u64>().ok()))
        })
    })
}

/// Reads the core's schema-v2 `token_breakdown` for a usage record.
///
/// The breakdown is protocol-agnostic: `input` already splits cache reads and
/// cache writes, and `output` already splits reasoning. It is only accepted when
/// it is a well-formed partition; otherwise `None` is returned and the flat
/// legacy fields are normalized per executor type as before.
///
/// Each field of the partition has to be present. Here a zero is a real
/// measurement, so a field the core omitted cannot be read as zero; treating an
/// absent value as one would fabricate the very figure being verified.
fn parse_token_breakdown(
    object: &serde_json::Map<String, Value>,
    tokens_object: Option<&serde_json::Map<String, Value>>,
    cache_read_present: bool,
) -> Option<TokenBreakdownValues> {
    let value = object.get("token_breakdown")?;
    let breakdown = value.as_object()?;
    if breakdown.get("schema_version").and_then(Value::as_u64) != Some(2) {
        return None;
    }
    let quality = TokenQuality::parse(breakdown.get("quality").and_then(Value::as_str));
    if quality == TokenQuality::Unknown {
        return None;
    }
    let input = breakdown.get("input")?.as_object()?;
    let output = breakdown.get("output")?.as_object()?;
    let field = |scope: &serde_json::Map<String, Value>, key: &str| -> Option<u64> {
        scope.get(key)?.as_u64()
    };
    let parsed = TokenBreakdownValues {
        input_total: field(input, "total_tokens")?,
        uncached: field(input, "uncached_tokens")?,
        cache_read: field(input, "cache_read_tokens")?,
        cache_write: field(input, "cache_write_tokens")?,
        output_total: field(output, "total_tokens")?,
        non_reasoning: field(output, "non_reasoning_tokens")?,
        reasoning: field(output, "reasoning_tokens")?,
        total: field(breakdown, "total_tokens")?,
        unclassified: field(breakdown, "unclassified_tokens")?,
        quality,
    };
    let raw = RawTokenCounts {
        input: token_u64(tokens_object, "input_tokens"),
        output: token_u64(tokens_object, "output_tokens"),
        reasoning: token_u64(tokens_object, "reasoning_tokens"),
        cache_read: token_u64(tokens_object, "cache_read_tokens"),
        cache_read_present,
        cache_creation: token_u64(tokens_object, "cache_creation_tokens"),
        total: token_u64(tokens_object, "total_tokens"),
    };
    if !breakdown_matches_raw(parsed, raw) {
        return None;
    }
    Some(parsed)
}

/// The core reports vendors in two dialects: one where `input_tokens` already
/// contains the cache buckets, and one where it does not. Likewise `output_tokens`
/// may or may not include reasoning. The flat counts are therefore checked
/// against either reading, and a partition that agrees with neither is dropped
/// instead of being trusted on its own say-so.
#[derive(Clone, Copy, Default)]
struct RawTokenCounts {
    input: u64,
    output: u64,
    reasoning: u64,
    cache_read: u64,
    cache_read_present: bool,
    cache_creation: u64,
    total: u64,
}

fn breakdown_matches_raw(breakdown: TokenBreakdownValues, raw: RawTokenCounts) -> bool {
    let raw_consistent = raw.total == 0 || raw.total == breakdown.total;
    let input_consistent = raw.input == breakdown.input_total || raw.input == breakdown.uncached;
    let output_consistent =
        raw.output == breakdown.output_total || raw.output == breakdown.non_reasoning;
    let reasoning_consistent = raw.reasoning == breakdown.reasoning;
    let cache_read_consistent = !(raw.cache_read_present || raw.cache_read != 0)
        || raw.cache_read == breakdown.cache_read;
    let cache_write_consistent = raw.cache_creation == breakdown.cache_write;
    raw_consistent
        && input_consistent
        && output_consistent
        && reasoning_consistent
        && cache_read_consistent
        && cache_write_consistent
}

fn token_u64(object: Option<&serde_json::Map<String, Value>>, key: &str) -> u64 {
    object.map(|object| u64_field(object, key)).unwrap_or(0)
}

fn token_was_negative(object: Option<&serde_json::Map<String, Value>>, key: &str) -> bool {
    object
        .and_then(|object| object.get(key))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse::<i64>().ok()))
        })
        .is_some_and(|value| value < 0)
}

fn hash_text(value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn mask_api_key(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.chars().count() <= 8 {
        return format!("{}••••", value.chars().take(2).collect::<String>());
    }
    let start = value.chars().take(4).collect::<String>();
    let end = value
        .chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    format!("{start}••••{end}")
}

fn usage_api_key_labels(config: &GuiConfigFile) -> HashMap<String, (String, String)> {
    config
        .api_keys
        .iter()
        .map(|entry| {
            (
                hash_text(&entry.key),
                (entry.remark.trim().to_string(), mask_api_key(&entry.key)),
            )
        })
        .collect()
}

fn api_key_category_label(remark: String, display: String) -> String {
    if !remark.is_empty() {
        remark
    } else if !display.is_empty() {
        mask_api_key(&display)
    } else {
        "Unrecorded key".to_string()
    }
}

fn usage_source_display(config: &GuiConfigFile, provider: &str, source: &str) -> String {
    let source = source.trim();
    if source.is_empty() {
        return "Unknown source".to_string();
    }
    if let Some(remark) = config.api_access_remark_for_source(provider, source) {
        return remark.to_string();
    }
    let character_count = source.chars().count();
    let looks_like_secret = !source.contains('@')
        && !source.chars().any(char::is_whitespace)
        && (source.starts_with("sk-")
            || source.starts_with("AIza")
            || source.starts_with("key-")
            || character_count >= 48);
    if looks_like_secret {
        mask_api_key(source)
    } else {
        source.to_string()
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
