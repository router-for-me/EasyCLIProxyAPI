use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Timelike, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::agent_usage::{
    antigravity_covered_steps, antigravity_session_database, antigravity_session_id,
    build_source_context, logical_file_key, proxy_codex_delta, read_usage_file_with_context,
    source_files, source_uses_cross_file_dedup, FileDelta, UsageCounter, SOURCE_NAMES,
};
use ecpa_usage::{load_agent_usage_prices, resolve_agent_usage_price, ModelPrice};

const STORE_DIRECTORY: &str = "agent-usage";
const STORE_DATABASE: &str = "agent_usage.db";
const STORE_SCHEMA_VERSION: i64 = 2;
const HOURLY_RETENTION_DAYS: i64 = 30;
const PROXY_FILE_KEY: &str = "codex:proxy-usage-db";
const SYNC_BATCH_FILES: usize = 32;
const MODEL_ROUTE_PREFIXES: &[&str] = &["workbuddyglobal-"];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageQuery {
    #[serde(default)]
    pub(crate) range: String,
    #[serde(default)]
    pub(crate) sources: Vec<String>,
    #[serde(default)]
    pub(crate) group_by: String,
    #[serde(default)]
    pub(crate) granularity: String,
    #[serde(default)]
    pub(crate) start: String,
    #[serde(default)]
    pub(crate) end: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageTotals {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_tokens: u64,
    cache_read_tokens: u64,
    reasoning_tokens: u64,
    total_tokens: u64,
    #[serde(rename = "costUSD")]
    cost_usd: f64,
    samples: u64,
    days: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageReport {
    pub(crate) schema_version: u8,
    pub(crate) generated_at: String,
    pub(crate) last_sync_at: String,
    pub(crate) syncing: bool,
    pub(crate) bucket: String,
    pub(crate) range_start: String,
    pub(crate) range_end: String,
    pub(crate) totals: AgentUsageTotals,
    pub(crate) previous: Option<AgentUsagePeriodTotals>,
    pub(crate) sources: Vec<AgentUsageSource>,
    pub(crate) timeline: Vec<AgentUsageBucket>,
    pub(crate) calendar: Vec<AgentUsageCalendarRow>,
    pub(crate) hourly: Vec<AgentUsageHourRow>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsagePeriodTotals {
    total_tokens: u64,
    #[serde(rename = "costUSD")]
    cost_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageSource {
    source: String,
    status: String,
    archived_at: String,
    error: String,
    totals: AgentUsageTotals,
    models: Vec<AgentUsageModelRow>,
    series: Vec<AgentUsageBucket>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageModelRow {
    model: String,
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_tokens: u64,
    cache_read_tokens: u64,
    reasoning_tokens: u64,
    total_tokens: u64,
    #[serde(rename = "costUSD")]
    cost_usd: f64,
    priced: bool,
    prompt: Option<f64>,
    completion: Option<f64>,
    cache_read: Option<f64>,
    cache_creation: Option<f64>,
    days: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageBucket {
    bucket: String,
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_tokens: u64,
    cache_read_tokens: u64,
    reasoning_tokens: u64,
    total_tokens: u64,
    #[serde(rename = "costUSD")]
    cost_usd: f64,
    samples: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageCalendarRow {
    date: String,
    total_tokens: u64,
    #[serde(rename = "costUSD")]
    cost_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageHourRow {
    weekday: u8,
    hour: u8,
    total_tokens: u64,
    samples: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageSyncResult {
    pub(crate) skipped: bool,
    pub(crate) changed_files: u64,
    pub(crate) scanned_files: u64,
    pub(crate) duration_ms: u64,
    pub(crate) last_sync_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageStorage {
    pub(crate) database_size_bytes: u64,
    pub(crate) daily_rows: u64,
    pub(crate) hourly_rows: u64,
    pub(crate) file_rows: u64,
    pub(crate) last_sync_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageSyncProgress {
    pub(crate) source: String,
    pub(crate) scanned: u64,
    pub(crate) total: u64,
    pub(crate) finished: bool,
}

#[derive(Debug, Clone)]
struct SourceMeta {
    last_present_at: i64,
    last_scan_at: i64,
    status: String,
    error: String,
}

#[derive(Debug)]
struct AggregatedRow {
    source: String,
    day: String,
    hour: u8,
    model: String,
    counter: UsageCounter,
}

pub(crate) fn store_directory() -> Result<PathBuf, String> {
    Ok(ecpa_core::core_runtime::core_base_dir()?.join(STORE_DIRECTORY))
}

pub(crate) fn store_path() -> Result<PathBuf, String> {
    Ok(store_directory()?.join(STORE_DATABASE))
}

pub(crate) fn open_store() -> Result<Connection, String> {
    open_store_at(&store_path()?)
}

pub(crate) fn open_store_at(path: &Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create agent usage directory: {error}"))?;
    }
    let connection = Connection::open(path)
        .map_err(|error| format!("Failed to open agent usage database: {error}"))?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| format!("Failed to configure agent usage database: {error}"))?;
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .map_err(|error| format!("Failed to enable agent usage WAL: {error}"))?;
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .map_err(|error| format!("Failed to configure agent usage sync: {error}"))?;
    connection
        .pragma_update(None, "cache_size", -2048)
        .map_err(|error| format!("Failed to configure agent usage cache: {error}"))?;
    connection
        .pragma_update(None, "mmap_size", 0)
        .map_err(|error| format!("Failed to configure agent usage memory map: {error}"))?;
    initialize_schema(&connection)?;
    Ok(connection)
}

fn ensure_column_exists(
    connection: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), String> {
    let mut statement = connection
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|error| format!("Failed to inspect agent usage table {table}: {error}"))?;
    let existing = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|error| format!("Failed to read columns of {table}: {error}"))?
        .flatten()
        .any(|name| name.eq_ignore_ascii_case(column));
    if !existing {
        connection
            .execute(
                &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
                [],
            )
            .map_err(|error| {
                format!("Failed to add column {column} to agent usage table {table}: {error}")
            })?;
    }
    Ok(())
}

fn initialize_schema(connection: &Connection) -> Result<(), String> {
    let prev_version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap_or(0);

    connection
        .execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS agent_usage_meta (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS agent_usage_sources (
                source TEXT PRIMARY KEY NOT NULL,
                last_present_at INTEGER NOT NULL DEFAULT 0,
                last_scan_at INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'empty',
                error TEXT NOT NULL DEFAULT ''
            );

            CREATE TABLE IF NOT EXISTS agent_usage_files (
                file_key TEXT PRIMARY KEY NOT NULL,
                source TEXT NOT NULL,
                path TEXT NOT NULL,
                size INTEGER NOT NULL,
                mtime_ns INTEGER NOT NULL,
                scanned_at INTEGER NOT NULL,
                present INTEGER NOT NULL DEFAULT 1
            );
            CREATE INDEX IF NOT EXISTS idx_agent_usage_files_source
                ON agent_usage_files(source, present);

            CREATE TABLE IF NOT EXISTS agent_usage_daily (
                file_key TEXT NOT NULL,
                source TEXT NOT NULL,
                day TEXT NOT NULL,
                model TEXT NOT NULL,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL,
                cache_creation_tokens INTEGER NOT NULL,
                reasoning_tokens INTEGER NOT NULL,
                total_tokens INTEGER NOT NULL,
                samples INTEGER NOT NULL,
                cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0,
                reported_cost_usd REAL NOT NULL DEFAULT 0,
                reported_samples INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (file_key, day, model)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS idx_agent_usage_daily_source_day
                ON agent_usage_daily(source, day);

            CREATE TABLE IF NOT EXISTS agent_usage_hourly (
                file_key TEXT NOT NULL,
                source TEXT NOT NULL,
                day TEXT NOT NULL,
                hour INTEGER NOT NULL,
                model TEXT NOT NULL,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL,
                cache_creation_tokens INTEGER NOT NULL,
                reasoning_tokens INTEGER NOT NULL,
                total_tokens INTEGER NOT NULL,
                samples INTEGER NOT NULL,
                cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0,
                reported_cost_usd REAL NOT NULL DEFAULT 0,
                reported_samples INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (file_key, day, hour, model)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS idx_agent_usage_hourly_day
                ON agent_usage_hourly(day);

            CREATE TABLE IF NOT EXISTS agent_usage_seen_ids (
                source TEXT NOT NULL,
                msg_id TEXT NOT NULL,
                owner_file_key TEXT NOT NULL,
                PRIMARY KEY (source, msg_id)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS idx_agent_usage_seen_ids_owner
                ON agent_usage_seen_ids(source, owner_file_key);
            "#,
        )
        .map_err(|error| format!("Failed to initialize agent usage schema: {error}"))?;

    if prev_version > 0 && prev_version < STORE_SCHEMA_VERSION {
        for table in ["agent_usage_daily", "agent_usage_hourly"] {
            ensure_column_exists(
                connection,
                table,
                "cache_creation_1h_tokens",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
            ensure_column_exists(
                connection,
                table,
                "reported_cost_usd",
                "REAL NOT NULL DEFAULT 0",
            )?;
            ensure_column_exists(
                connection,
                table,
                "reported_samples",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
        }
        migrate_v1_keys_and_retire_duplicates(connection)?;
        // Invalidate stamps of live files so upgraded parsers re-read and replace v1 rows
        // while keeping archived (`present = 0`) history untouched.
        connection
            .execute(
                "UPDATE agent_usage_files SET size = -1, mtime_ns = -1 WHERE present = 1",
                [],
            )
            .map_err(|error| format!("Failed to schedule v2 agent usage rescan: {error}"))?;
    }

    connection
        .pragma_update(None, "user_version", STORE_SCHEMA_VERSION)
        .map_err(|error| format!("Failed to update agent usage schema version: {error}"))
}

fn migrate_v1_keys_and_retire_duplicates(connection: &Connection) -> Result<(), String> {
    // On Windows, v1 stored mixed `/` and `\` path separators in `file_key` for sources
    // like `pi`, `omp`, and `gemini`. Normalize them to `\` so v2 scans replace existing
    // rows in place instead of creating duplicates alongside `present = 0` ghosts.
    #[cfg(windows)]
    {
        connection
            .execute_batch(
                r#"
                DELETE FROM agent_usage_daily
                 WHERE instr(file_key, '/') > 0
                   AND EXISTS (
                       SELECT 1 FROM agent_usage_daily d2
                        WHERE d2.file_key = replace(agent_usage_daily.file_key, '/', '\')
                          AND d2.day = agent_usage_daily.day
                          AND d2.model = agent_usage_daily.model
                   );
                UPDATE agent_usage_daily
                   SET file_key = replace(file_key, '/', '\')
                 WHERE instr(file_key, '/') > 0;

                DELETE FROM agent_usage_hourly
                 WHERE instr(file_key, '/') > 0
                   AND EXISTS (
                       SELECT 1 FROM agent_usage_hourly h2
                        WHERE h2.file_key = replace(agent_usage_hourly.file_key, '/', '\')
                          AND h2.day = agent_usage_hourly.day
                          AND h2.hour = agent_usage_hourly.hour
                          AND h2.model = agent_usage_hourly.model
                   );
                UPDATE agent_usage_hourly
                   SET file_key = replace(file_key, '/', '\')
                 WHERE instr(file_key, '/') > 0;

                DELETE FROM agent_usage_files
                 WHERE instr(file_key, '/') > 0
                   AND EXISTS (
                       SELECT 1 FROM agent_usage_files f2
                        WHERE f2.file_key = replace(agent_usage_files.file_key, '/', '\')
                   );
                UPDATE agent_usage_files
                   SET file_key = replace(file_key, '/', '\'),
                       path = replace(path, '/', '\')
                 WHERE instr(file_key, '/') > 0 OR instr(path, '/') > 0;
                "#,
            )
            .map_err(|error| format!("Failed to normalize v1 agent usage file keys: {error}"))?;
    }

    // In v1, OpenCode scanned individual JSON files under storage/message and storage/part
    // alongside `opencode.db`, duplicating database rows. When `opencode.db` is present,
    // retire those legacy JSON rows so v2's SQLite scan does not double-count them.
    let has_opencode_db: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_usage_files WHERE source = 'opencode' AND lower(file_key) LIKE '%.db')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if has_opencode_db {
        connection
            .execute_batch(
                r#"
                DELETE FROM agent_usage_daily
                 WHERE source = 'opencode' AND lower(file_key) LIKE '%.json';
                DELETE FROM agent_usage_hourly
                 WHERE source = 'opencode' AND lower(file_key) LIKE '%.json';
                DELETE FROM agent_usage_files
                 WHERE source = 'opencode' AND lower(file_key) LIKE '%.json';
                "#,
            )
            .map_err(|error| format!("Failed to retire v1 opencode json rows: {error}"))?;
    }

    // Drop empty legacy non-v2 Antigravity metadata files (e.g. argv.json, settings.json).
    connection
        .execute(
            "DELETE FROM agent_usage_files
              WHERE source = 'antigravity'
                AND file_key NOT LIKE 'antigravity:v2:%'
                AND NOT EXISTS (
                    SELECT 1 FROM agent_usage_daily
                     WHERE agent_usage_daily.file_key = agent_usage_files.file_key
                )
                AND NOT EXISTS (
                    SELECT 1 FROM agent_usage_hourly
                     WHERE agent_usage_hourly.file_key = agent_usage_files.file_key
                )",
            [],
        )
        .map_err(|error| format!("Failed to clean legacy antigravity file rows: {error}"))?;

    Ok(())
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn millis_to_rfc3339(value: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(value)
        .map(|time| time.to_rfc3339())
        .unwrap_or_default()
}

fn file_key(source: &str, path: &Path) -> String {
    logical_file_key(source, path)
}

fn antigravity_key_path(key: &str) -> Option<&str> {
    key.strip_prefix("antigravity:v2:")
        .or_else(|| key.strip_prefix("antigravity:"))
}

fn normalized_key_path(path: &str) -> String {
    #[cfg(windows)]
    {
        path.replace('/', "\\")
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

fn same_key_path(left: &str, right: &str) -> bool {
    #[cfg(windows)]
    {
        normalized_key_path(left).eq_ignore_ascii_case(&normalized_key_path(right))
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

/// Drops rows only when better evidence replaces them. A file whose read failed keeps
/// its cached rows, so a transient SQLite/IO error can never shrink the reported total,
/// and a mid-sync batch never treats unscanned files as archived.
/// True when `path` is no longer selected but a canonical file of the same session was
/// read and provably covers every request in it. Without that proof the rows stay.
fn skipped_mirror_is_covered(
    canonical: &HashMap<String, BTreeSet<String>>,
    session: &str,
    path: &str,
    seen: &BTreeSet<String>,
) -> bool {
    if seen
        .iter()
        .any(|key| antigravity_key_path(key).is_some_and(|p| same_key_path(p, path)))
    {
        return false;
    }
    let Some(own) = antigravity_covered_steps(Path::new(path)) else {
        return false;
    };
    canonical.get(session).is_some_and(|keys| {
        keys.iter().any(|key| {
            antigravity_key_path(key)
                .and_then(|candidate| antigravity_covered_steps(Path::new(candidate)))
                .is_some_and(|steps| steps.is_superset(&own))
        })
    })
}

/// Removes a legacy-key row set that is superseded by the same path under its v2 key.
fn retire_legacy_key(transaction: &rusqlite::Transaction<'_>, key: &str) -> Result<(), String> {
    for table in [
        "agent_usage_daily",
        "agent_usage_hourly",
        "agent_usage_files",
    ] {
        transaction
            .execute(&format!("DELETE FROM {table} WHERE file_key = ?1"), [key])
            .map_err(|error| format!("Failed to drop retired Agent usage rows: {error}"))?;
    }
    Ok(())
}

fn readable_key_for_path<'a>(
    path: &str,
    seen: &'a BTreeSet<String>,
    ready: &BTreeSet<String>,
    failed: &BTreeSet<String>,
) -> Option<&'a String> {
    seen.iter().find(|key| {
        antigravity_key_path(key).is_some_and(|p| same_key_path(p, path))
            && ready.contains(*key)
            && !failed.contains(*key)
    })
}

fn remove_antigravity_duplicate_rows(
    transaction: &rusqlite::Transaction<'_>,
    existing: &HashMap<String, (i64, i64, bool)>,
    seen: &BTreeSet<String>,
    ready: &BTreeSet<String>,
    failed: &BTreeSet<String>,
    partial: bool,
) -> Result<(), String> {
    let mut canonical: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut canonical_paths: BTreeSet<&str> = BTreeSet::new();
    // Sessions that still carry a canonical file this sync could not read.
    let mut unresolved: BTreeSet<String> = BTreeSet::new();
    for key in seen {
        let Some(path) = antigravity_key_path(key) else {
            continue;
        };
        let readable = ready.contains(key) && !failed.contains(key);
        if readable {
            canonical_paths.insert(path);
        }
        let Some(session) = antigravity_session_id(Path::new(path)) else {
            continue;
        };
        if readable {
            canonical.entry(session).or_default().insert(key.clone());
        } else {
            unresolved.insert(session);
        }
    }
    // Legacy layouts have no session directory, so a readable path alone must still
    // reach the exact-path retirement below.
    if canonical.is_empty() && unresolved.is_empty() && canonical_paths.is_empty() {
        return Ok(());
    }
    let mut old_by_session: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for key in existing.keys() {
        if seen.contains(key) {
            continue;
        }
        let Some(path) = antigravity_key_path(key) else {
            continue;
        };
        let session = antigravity_session_id(Path::new(path));
        // A session with any unreadable canonical file keeps every cached row: those
        // rows are the only remaining record of its usage.
        if session
            .as_ref()
            .is_some_and(|session| unresolved.contains(session))
        {
            continue;
        }
        // Legacy layouts have no session directory: the exact path is the whole identity.
        let Some(session) = session else {
            if readable_key_for_path(path, seen, ready, failed).is_some() {
                retire_legacy_key(transaction, key)?;
            }
            continue;
        };
        let superseded = readable_key_for_path(path, seen, ready, failed).is_some()
            || skipped_mirror_is_covered(&canonical, &session, path, seen);
        if !superseded {
            old_by_session.entry(session).or_default().push(key.clone());
            continue;
        }
        transaction
            .execute("DELETE FROM agent_usage_daily WHERE file_key = ?1", [key])
            .map_err(|error| format!("Failed to drop duplicate Agent usage rows: {error}"))?;
        transaction
            .execute("DELETE FROM agent_usage_hourly WHERE file_key = ?1", [key])
            .map_err(|error| format!("Failed to drop duplicate Agent usage rows: {error}"))?;
        transaction
            .execute("DELETE FROM agent_usage_files WHERE file_key = ?1", [key])
            .map_err(|error| format!("Failed to drop duplicate Agent usage files: {error}"))?;
    }
    if partial {
        // The file list is only partially scanned: a key outside `seen` is not evidence
        // that its session was archived, so session-level consolidation must wait.
        return Ok(());
    }
    for (session, mut keys) in old_by_session {
        if canonical.contains_key(&session) || keys.len() <= 1 {
            continue;
        }
        // `existing` is a HashMap: a stable order keeps the keeper choice repeatable.
        keys.sort();
        // Collapse legacy/v2 pairs for the same path: the v2 key is the live copy, and
        // migrating a legacy keeper onto it would let the deletion below remove both.
        let mut seen_paths: BTreeSet<String> = BTreeSet::new();
        let mut survivors = Vec::new();
        for key in keys
            .iter()
            .filter(|key| key.starts_with("antigravity:v2:"))
            .chain(
                keys.iter()
                    .filter(|key| !key.starts_with("antigravity:v2:")),
            )
        {
            let Some(path) = antigravity_key_path(key) else {
                continue;
            };
            if !seen_paths.insert(normalized_key_path(path)) {
                retire_legacy_key(transaction, key)?;
                continue;
            }
            survivors.push(key.clone());
        }
        let keys = survivors;
        if keys.len() <= 1 {
            continue;
        }
        // A chunk-only session is one transcript split over several files: a single
        // chunk holds just part of it, so it must never become the sole survivor.
        if keys.iter().all(|key| {
            antigravity_key_path(key)
                .is_some_and(|path| path.contains("/chunks/") || path.contains("\\chunks\\"))
        }) {
            continue;
        }
        let keeper = keys
            .iter()
            .enumerate()
            .max_by_key(|(_, key)| {
                let v2 = key.starts_with("antigravity:v2:");
                let path = antigravity_key_path(key).unwrap_or_default();
                let rank = if path.ends_with("transcript.jsonl") {
                    2u8
                } else if path.ends_with("transcript_full.jsonl") {
                    1u8
                } else {
                    0u8
                };
                (v2, rank)
            })
            .map(|(index, _)| index)
            .unwrap_or(0);
        for (index, key) in keys.iter().enumerate() {
            if index == keeper {
                continue;
            }
            transaction
                .execute("DELETE FROM agent_usage_daily WHERE file_key = ?1", [key])
                .map_err(|error| format!("Failed to drop archived Agent usage rows: {error}"))?;
            transaction
                .execute("DELETE FROM agent_usage_hourly WHERE file_key = ?1", [key])
                .map_err(|error| format!("Failed to drop archived Agent usage rows: {error}"))?;
            transaction
                .execute("DELETE FROM agent_usage_files WHERE file_key = ?1", [key])
                .map_err(|error| format!("Failed to drop archived Agent usage files: {error}"))?;
        }
    }
    transaction
        .execute(
            "DELETE FROM agent_usage_files
             WHERE source = 'antigravity'
               AND file_key NOT LIKE 'antigravity:v2:%'
               AND NOT EXISTS (
                   SELECT 1 FROM agent_usage_daily
                   WHERE agent_usage_daily.file_key = agent_usage_files.file_key
               )
               AND NOT EXISTS (
                   SELECT 1 FROM agent_usage_hourly
                   WHERE agent_usage_hourly.file_key = agent_usage_files.file_key
               )",
            [],
        )
        .map_err(|error| format!("Failed to drop stale Agent usage files: {error}"))?;
    Ok(())
}

fn raw_file_stamp(path: &Path) -> Option<(i64, i64)> {
    let stamp = |path: &Path| -> Option<(i64, i64)> {
        let metadata = fs::metadata(path).ok()?;
        if !metadata.is_file() {
            return None;
        }
        let nanos = metadata
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos()
            .min(i64::MAX as u128) as i64;
        Some((metadata.len().min(i64::MAX as u64) as i64, nanos))
    };
    let (size, mtime) = stamp(path)?;
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    Some(match stamp(Path::new(&wal)) {
        Some((wal_size, wal_mtime)) => (size.saturating_add(wal_size), mtime.max(wal_mtime)),
        None => (size, mtime),
    })
}

fn file_stamp(path: &Path) -> Option<(i64, i64)> {
    let (size, mtime) = raw_file_stamp(path)?;
    if let Some(database) = antigravity_session_database(path) {
        if let Some((db_size, db_mtime)) = raw_file_stamp(&database) {
            return Some((size.saturating_add(db_size), mtime.max(db_mtime)));
        }
    }
    Some((size, mtime))
}

fn read_meta(connection: &Connection, key: &str) -> String {
    connection
        .query_row(
            "SELECT value FROM agent_usage_meta WHERE key = ?1",
            [key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn write_meta(connection: &Connection, key: &str, value: &str) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO agent_usage_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|error| format!("Failed to store agent usage metadata: {error}"))?;
    Ok(())
}

fn load_sources(connection: &Connection) -> HashMap<String, SourceMeta> {
    let Ok(mut statement) = connection.prepare(
        "SELECT source, last_present_at, last_scan_at, status, error FROM agent_usage_sources",
    ) else {
        return HashMap::new();
    };
    let Ok(rows) = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            SourceMeta {
                last_present_at: row.get(1)?,
                last_scan_at: row.get(2)?,
                status: row.get(3)?,
                error: row.get(4)?,
            },
        ))
    }) else {
        return HashMap::new();
    };
    rows.flatten().collect()
}

fn save_source(
    connection: &Connection,
    source: &str,
    last_present_at: i64,
    last_scan_at: i64,
    status: &str,
    error: &str,
) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO agent_usage_sources (source, last_present_at, last_scan_at, status, error)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(source) DO UPDATE SET
                last_present_at = excluded.last_present_at,
                last_scan_at = excluded.last_scan_at,
                status = excluded.status,
                error = excluded.error",
            params![source, last_present_at, last_scan_at, status, error],
        )
        .map_err(|error| format!("Failed to store agent usage source: {error}"))?;
    Ok(())
}

fn replace_file_rows(
    transaction: &rusqlite::Transaction<'_>,
    source: &str,
    key: &str,
    delta: &FileDelta,
) -> Result<(), String> {
    transaction
        .execute("DELETE FROM agent_usage_daily WHERE file_key = ?1", [key])
        .map_err(|error| format!("Failed to replace agent usage rows: {error}"))?;
    transaction
        .execute("DELETE FROM agent_usage_hourly WHERE file_key = ?1", [key])
        .map_err(|error| format!("Failed to replace agent usage rows: {error}"))?;
    {
        let mut statement = transaction
            .prepare(
                "INSERT INTO agent_usage_daily (
                    file_key, source, day, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples, cache_creation_1h_tokens,
                    reported_cost_usd, reported_samples
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )
            .map_err(|error| format!("Failed to prepare agent usage insert: {error}"))?;
        for ((day, model), counter) in &delta.daily {
            statement
                .execute(params![
                    key,
                    source,
                    day,
                    model,
                    counter.input_tokens,
                    counter.output_tokens,
                    counter.cache_read_tokens,
                    counter.cache_creation_tokens,
                    counter.reasoning_tokens,
                    counter.total_tokens,
                    counter.samples,
                    counter.cache_creation_1h_tokens,
                    counter.reported_cost_usd,
                    counter.reported_samples,
                ])
                .map_err(|error| format!("Failed to store agent usage row: {error}"))?;
        }
    }
    {
        let mut statement = transaction
            .prepare(
                "INSERT INTO agent_usage_hourly (
                    file_key, source, day, hour, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples, cache_creation_1h_tokens,
                    reported_cost_usd, reported_samples
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )
            .map_err(|error| format!("Failed to prepare agent usage insert: {error}"))?;
        for ((day, hour, model), counter) in &delta.hourly {
            statement
                .execute(params![
                    key,
                    source,
                    day,
                    hour,
                    model,
                    counter.input_tokens,
                    counter.output_tokens,
                    counter.cache_read_tokens,
                    counter.cache_creation_tokens,
                    counter.reasoning_tokens,
                    counter.total_tokens,
                    counter.samples,
                    counter.cache_creation_1h_tokens,
                    counter.reported_cost_usd,
                    counter.reported_samples,
                ])
                .map_err(|error| format!("Failed to store agent usage row: {error}"))?;
        }
    }
    Ok(())
}

fn store_file(
    transaction: &rusqlite::Transaction<'_>,
    source: &str,
    key: &str,
    path: &Path,
    size: i64,
    mtime_ns: i64,
) -> Result<(), String> {
    transaction
        .execute(
            "INSERT INTO agent_usage_files (file_key, source, path, size, mtime_ns, scanned_at, present)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1)
             ON CONFLICT(file_key) DO UPDATE SET
                source = excluded.source,
                path = excluded.path,
                size = excluded.size,
                mtime_ns = excluded.mtime_ns,
                scanned_at = excluded.scanned_at,
                present = 1",
            params![
                key,
                source,
                path.to_string_lossy(),
                size,
                mtime_ns,
                now_millis()
            ],
        )
        .map_err(|error| format!("Failed to store agent usage file: {error}"))?;
    Ok(())
}

fn newest_first(files: Vec<PathBuf>) -> Vec<(PathBuf, (i64, i64))> {
    let mut stamped: Vec<(PathBuf, (i64, i64))> = files
        .into_iter()
        .filter_map(|path| file_stamp(&path).map(|stamp| (path, stamp)))
        .collect();
    stamped.sort_by(|left, right| {
        right
            .1
             .1
            .cmp(&left.1 .1)
            .then_with(|| left.0.cmp(&right.0))
    });
    stamped
}

fn existing_files(
    transaction: &rusqlite::Transaction<'_>,
    source: &str,
) -> HashMap<String, (i64, i64, bool)> {
    let Ok(mut statement) = transaction.prepare(
        "SELECT file_key, size, mtime_ns, present FROM agent_usage_files WHERE source = ?1",
    ) else {
        return HashMap::new();
    };
    let Ok(rows) = statement.query_map([source], |row| {
        Ok((
            row.get::<_, String>(0)?,
            (
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)? != 0,
            ),
        ))
    }) else {
        return HashMap::new();
    };
    rows.flatten().collect()
}

fn codex_has_local_rows(connection: &Connection) -> bool {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_usage_daily WHERE source = 'codex' AND file_key <> ?1)",
            [PROXY_FILE_KEY],
            |row| row.get::<_, i64>(0),
        )
        .map(|value| value != 0)
        .unwrap_or(false)
}

fn delete_proxy_rows(connection: &mut Connection) -> Result<(), String> {
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Failed to start agent usage transaction: {error}"))?;
    for table in [
        "agent_usage_daily",
        "agent_usage_hourly",
        "agent_usage_files",
    ] {
        transaction
            .execute(
                &format!("DELETE FROM {table} WHERE file_key = ?1"),
                [PROXY_FILE_KEY],
            )
            .map_err(|error| format!("Failed to clear agent usage rows: {error}"))?;
    }
    transaction
        .commit()
        .map_err(|error| format!("Failed to commit agent usage transaction: {error}"))
}

fn sync_proxy_codex(
    connection: &mut Connection,
    proxy_database: Option<&Path>,
) -> Result<bool, String> {
    if codex_has_local_rows(connection) {
        delete_proxy_rows(connection)?;
        return Ok(false);
    }
    let Some(path) = proxy_database else {
        return Ok(false);
    };
    let Some((size, mtime_ns)) = file_stamp(path) else {
        return Ok(false);
    };
    let unchanged = connection
        .query_row(
            "SELECT size, mtime_ns FROM agent_usage_files WHERE file_key = ?1",
            [PROXY_FILE_KEY],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .ok()
        .flatten()
        .is_some_and(|(stored_size, stored_mtime)| stored_size == size && stored_mtime == mtime_ns);
    if unchanged {
        return Ok(false);
    }
    let Some(delta) = proxy_codex_delta(path) else {
        delete_proxy_rows(connection)?;
        return Ok(false);
    };
    let transaction = connection
        .transaction()
        .map_err(|error| format!("Failed to start agent usage transaction: {error}"))?;
    replace_file_rows(&transaction, "codex", PROXY_FILE_KEY, &delta)?;
    store_file(&transaction, "codex", PROXY_FILE_KEY, path, size, mtime_ns)?;
    transaction
        .commit()
        .map_err(|error| format!("Failed to commit agent usage transaction: {error}"))?;
    Ok(true)
}

fn load_seen_ids(
    connection: &Connection,
    source: &str,
) -> HashMap<String, Vec<String>> {
    let Ok(mut stmt) = connection.prepare(
        "SELECT owner_file_key, msg_id FROM agent_usage_seen_ids WHERE source = ?1",
    ) else {
        return HashMap::new();
    };
    let Ok(rows) = stmt.query_map([source], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return HashMap::new();
    };
    let mut by_owner: HashMap<String, Vec<String>> = HashMap::new();
    for (owner, msg_id) in rows.flatten() {
        by_owner.entry(owner).or_default().push(msg_id);
    }
    by_owner
}

fn replace_seen_ids(
    transaction: &rusqlite::Transaction<'_>,
    source: &str,
    key: &str,
    claimed_ids: &[String],
) -> Result<(), String> {
    transaction
        .execute(
            "DELETE FROM agent_usage_seen_ids WHERE source = ?1 AND owner_file_key = ?2",
            params![source, key],
        )
        .map_err(|error| format!("Failed to clear agent usage dedup ids: {error}"))?;
    if claimed_ids.is_empty() {
        return Ok(());
    }
    let mut stmt = transaction
        .prepare(
            "INSERT OR IGNORE INTO agent_usage_seen_ids (source, msg_id, owner_file_key)
             VALUES (?1, ?2, ?3)",
        )
        .map_err(|error| format!("Failed to prepare agent usage dedup insert: {error}"))?;
    for id in claimed_ids {
        stmt.execute(params![source, id, key])
            .map_err(|error| format!("Failed to store agent usage dedup id: {error}"))?;
    }
    Ok(())
}

pub(crate) fn sync(
    connection: &mut Connection,
    home: &Path,
    proxy_database: Option<&Path>,
    mut progress: impl FnMut(AgentUsageSyncProgress),
) -> Result<AgentUsageSyncResult, String> {
    let started = Instant::now();
    let mut changed_files = 0u64;
    let mut scanned_files = 0u64;
    let previous_sources = load_sources(connection);

    for source in SOURCE_NAMES {
        let mut files = newest_first(source_files(home, source));
        let cross_file_dedup = source_uses_cross_file_dedup(source);
        if cross_file_dedup {
            // Process oldest files first so original/parent sessions claim shared message IDs
            // before newer forked copies are scanned.
            files.reverse();
        }
        let total = files.len() as u64;
        let mut readable = 0u64;
        let existing = {
            let transaction = connection
                .transaction()
                .map_err(|error| format!("Failed to start agent usage transaction: {error}"))?;
            existing_files(&transaction, source)
        };

        let any_changed = files.iter().any(|(path, (size, mtime_ns))| {
            let key = file_key(source, path);
            !existing.get(&key).is_some_and(|(stored_size, stored_mtime, _)| {
                stored_size == size && stored_mtime == mtime_ns
            })
        });
        let all_paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.clone()).collect();
        let mut source_ctx = build_source_context(source, &all_paths, any_changed);
        let mut seen_by_owner = if cross_file_dedup && any_changed {
            let map = load_seen_ids(connection, source);
            for ids in map.values() {
                for id in ids {
                    source_ctx.seen_ids.insert(id.clone());
                }
            }
            map
        } else {
            HashMap::new()
        };

        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut ready: BTreeSet<String> = BTreeSet::new();
        let mut failed: BTreeSet<String> = BTreeSet::new();
        let mut transaction = connection
            .transaction()
            .map_err(|error| format!("Failed to start agent usage transaction: {error}"))?;
        let mut pending = 0usize;

        for (index, (path, (size, mtime_ns))) in files.iter().enumerate() {
            scanned_files += 1;
            let key = file_key(source, path);
            seen.insert(key.clone());
            let stored = existing.get(&key);
            if stored.is_some_and(|(stored_size, stored_mtime, _)| {
                stored_size == size && stored_mtime == mtime_ns
            }) {
                if stored.is_some_and(|(_, _, present)| !*present) {
                    transaction
                        .execute(
                            "UPDATE agent_usage_files SET present = 1 WHERE file_key = ?1",
                            [&key],
                        )
                        .map_err(|error| format!("Failed to update agent usage file: {error}"))?;
                }
                ready.insert(key.clone());
                readable += 1;
                continue;
            }
            let previous_owned = if cross_file_dedup {
                let owned = seen_by_owner.remove(&key).unwrap_or_default();
                for id in &owned {
                    source_ctx.seen_ids.remove(id);
                }
                owned
            } else {
                Vec::new()
            };
            let mut delta = FileDelta::default();
            match read_usage_file_with_context(path, source, &mut source_ctx, &mut delta) {
                Ok(()) => {
                    ready.insert(key.clone());
                    readable += 1;
                    replace_file_rows(&transaction, source, &key, &delta)?;
                    if cross_file_dedup {
                        replace_seen_ids(&transaction, source, &key, &delta.claimed_ids)?;
                        seen_by_owner.insert(key.clone(), delta.claimed_ids);
                    }
                    store_file(&transaction, source, &key, path, *size, *mtime_ns)?;
                    changed_files += 1;
                    pending += 1;
                }
                Err(()) => {
                    if cross_file_dedup && !previous_owned.is_empty() {
                        for id in &previous_owned {
                            source_ctx.seen_ids.insert(id.clone());
                        }
                        seen_by_owner.insert(key.clone(), previous_owned);
                    }
                    failed.insert(key.clone());
                }
            }
            if pending >= SYNC_BATCH_FILES {
                if *source == "antigravity" {
                    // Retire superseded rows in the same batch that wrote their
                    // replacements, so an interrupted sync cannot leave both counted.
                    remove_antigravity_duplicate_rows(
                        &transaction,
                        &existing,
                        &seen,
                        &ready,
                        &failed,
                        true,
                    )?;
                }
                transaction.commit().map_err(|error| {
                    format!("Failed to commit agent usage transaction: {error}")
                })?;
                transaction = connection
                    .transaction()
                    .map_err(|error| format!("Failed to start agent usage transaction: {error}"))?;
                pending = 0;
                progress(AgentUsageSyncProgress {
                    source: (*source).to_string(),
                    scanned: index as u64 + 1,
                    total,
                    finished: false,
                });
            } else if index % 16 == 0 {
                progress(AgentUsageSyncProgress {
                    source: (*source).to_string(),
                    scanned: index as u64 + 1,
                    total,
                    finished: false,
                });
            }
        }

        if *source == "antigravity" {
            remove_antigravity_duplicate_rows(
                &transaction,
                &existing,
                &seen,
                &ready,
                &failed,
                false,
            )?;
        }

        for key in existing.keys() {
            if !seen.contains(key) {
                transaction
                    .execute(
                        "UPDATE agent_usage_files SET present = 0 WHERE file_key = ?1",
                        [key],
                    )
                    .map_err(|error| format!("Failed to update agent usage file: {error}"))?;
            }
        }

        transaction
            .commit()
            .map_err(|error| format!("Failed to commit agent usage transaction: {error}"))?;

        let previous = previous_sources.get(*source);
        let status = if files.is_empty() || readable == 0 {
            previous
                .map(|meta| meta.status.as_str())
                .filter(|status| *status != "error")
                .unwrap_or("empty")
        } else {
            "ok"
        };
        let error = "";
        // Use a single timestamp for both `last_present_at` and `last_scan_at` so active
        // sources never get misclassified as archived when the clock ticks between calls.
        let scan_time = now_millis();
        let last_present_at = if files.is_empty() {
            previous.map(|meta| meta.last_present_at).unwrap_or(0)
        } else {
            scan_time
        };
        save_source(connection, source, last_present_at, scan_time, status, error)?;
        progress(AgentUsageSyncProgress {
            source: (*source).to_string(),
            scanned: total,
            total,
            finished: true,
        });
    }

    sync_proxy_codex(connection, proxy_database)?;

    let cutoff = (Local::now().date_naive() - Duration::days(HOURLY_RETENTION_DAYS - 1))
        .format("%Y-%m-%d")
        .to_string();
    connection
        .execute("DELETE FROM agent_usage_hourly WHERE day < ?1", [cutoff])
        .map_err(|error| format!("Failed to prune agent usage rows: {error}"))?;

    let last_sync_at = Utc::now().to_rfc3339();
    write_meta(connection, "last_sync_at", &last_sync_at)?;

    Ok(AgentUsageSyncResult {
        skipped: false,
        changed_files,
        scanned_files,
        duration_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        last_sync_at,
    })
}

pub(crate) fn empty_storage() -> AgentUsageStorage {
    AgentUsageStorage {
        database_size_bytes: 0,
        daily_rows: 0,
        hourly_rows: 0,
        file_rows: 0,
        last_sync_at: String::new(),
    }
}

pub(crate) fn storage(connection: &Connection, path: &Path) -> Result<AgentUsageStorage, String> {
    let count = |table: &str| -> u64 {
        connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|value| value.max(0) as u64)
            .unwrap_or(0)
    };
    let database_size_bytes = ["", "-wal", "-shm"]
        .iter()
        .filter_map(|suffix| {
            let mut candidate = path.as_os_str().to_owned();
            candidate.push(suffix);
            fs::metadata(PathBuf::from(candidate)).ok()
        })
        .map(|metadata| metadata.len())
        .sum();
    Ok(AgentUsageStorage {
        database_size_bytes,
        daily_rows: count("agent_usage_daily"),
        hourly_rows: count("agent_usage_hourly"),
        file_rows: count("agent_usage_files"),
        last_sync_at: read_meta(connection, "last_sync_at"),
    })
}

pub(crate) fn clear(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
            "DELETE FROM agent_usage_daily;
             DELETE FROM agent_usage_hourly;
             DELETE FROM agent_usage_files;
             DELETE FROM agent_usage_sources;
             DELETE FROM agent_usage_meta;
             DELETE FROM agent_usage_seen_ids;
             VACUUM;",
        )
        .map_err(|error| format!("Failed to clear agent usage history: {error}"))
}

fn query_rows(connection: &Connection, hourly: bool, start: &str, end: &str) -> Vec<AggregatedRow> {
    let sql = if hourly {
        "SELECT source, day, hour, model, SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens),
                SUM(cache_creation_tokens), SUM(reasoning_tokens), SUM(total_tokens), SUM(samples),
                SUM(cache_creation_1h_tokens), SUM(reported_cost_usd), SUM(reported_samples)
         FROM agent_usage_hourly WHERE day BETWEEN ?1 AND ?2
         GROUP BY source, day, hour, model"
    } else {
        "SELECT source, day, 0, model, SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens),
                SUM(cache_creation_tokens), SUM(reasoning_tokens), SUM(total_tokens), SUM(samples),
                SUM(cache_creation_1h_tokens), SUM(reported_cost_usd), SUM(reported_samples)
         FROM agent_usage_daily WHERE day BETWEEN ?1 AND ?2
         GROUP BY source, day, model"
    };
    let Ok(mut statement) = connection.prepare(sql) else {
        return Vec::new();
    };
    statement
        .query_map(params![start, end], |row| {
            let reported_cost = row.get::<_, f64>(12).unwrap_or(0.0);
            let reported_cost = if reported_cost.is_finite() && reported_cost > 0.0 {
                reported_cost
            } else {
                0.0
            };
            Ok(AggregatedRow {
                source: row.get(0)?,
                day: row.get(1)?,
                hour: row.get::<_, i64>(2)?.clamp(0, 23) as u8,
                model: normalize_model(&row.get::<_, String>(3)?),
                counter: UsageCounter {
                    input_tokens: row.get::<_, i64>(4)?.max(0) as u64,
                    output_tokens: row.get::<_, i64>(5)?.max(0) as u64,
                    cache_read_tokens: row.get::<_, i64>(6)?.max(0) as u64,
                    cache_creation_tokens: row.get::<_, i64>(7)?.max(0) as u64,
                    cache_creation_1h_tokens: row.get::<_, i64>(11).unwrap_or(0).max(0) as u64,
                    reasoning_tokens: row.get::<_, i64>(8)?.max(0) as u64,
                    total_tokens: row.get::<_, i64>(9)?.max(0) as u64,
                    cost_usd: 0.0,
                    reported_cost_usd: reported_cost,
                    reported_samples: row.get::<_, i64>(13).unwrap_or(0).max(0) as u64,
                    samples: row.get::<_, i64>(10)?.max(0) as u64,
                },
            })
        })
        .map(|rows| {
            rows.flatten()
                .filter(|row| row.counter.total_tokens > 0)
                .collect()
        })
        .unwrap_or_default()
}

fn normalize_model(value: &str) -> String {
    let tail = ecpa_usage::normalized_model_tail(value);
    let stripped_colon = if let Some((prefix, rest)) = tail.split_once(':') {
        if (matches!(prefix, "global" | "us" | "eu" | "ap" | "cn") || prefix.starts_with("custom-"))
            && !rest.trim().is_empty()
        {
            rest.trim().to_string()
        } else {
            tail
        }
    } else {
        tail
    };
    MODEL_ROUTE_PREFIXES
        .iter()
        .find_map(|prefix| {
            stripped_colon
                .strip_prefix(prefix)
                .filter(|rest| !rest.is_empty())
        })
        .map(str::to_string)
        .unwrap_or(stripped_colon)
}

fn parse_day(value: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()
}

fn bucket_key(day: &str, hour: u8, kind: &str) -> String {
    match kind {
        "hour" => format!("{day}T{hour:02}"),
        "week" => parse_day(day)
            .map(|date| {
                (date - Duration::days(date.weekday().num_days_from_monday() as i64))
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .unwrap_or_else(|| day.to_string()),
        "month" => day.get(..7).unwrap_or(day).to_string(),
        _ => day.to_string(),
    }
}

fn cost_for(counter: &UsageCounter, price: Option<&ModelPrice>) -> f64 {
    let catalog = price
        .map(|p| cost_for_tokens(counter, p.prompt, p.completion, p.cache_read, p.cache_creation))
        .unwrap_or(0.0);
    if counter.reported_cost_usd > 0.0 {
        if counter.samples == 0 || counter.reported_samples >= counter.samples {
            return counter.reported_cost_usd;
        }
        let unreported_ratio =
            counter.samples.saturating_sub(counter.reported_samples) as f64 / counter.samples as f64;
        return counter.reported_cost_usd + catalog * unreported_ratio;
    }
    catalog
}

fn cost_for_tokens(
    counter: &UsageCounter,
    prompt: f64,
    completion: f64,
    cache_read: f64,
    cache_creation: f64,
) -> f64 {
    let cc_1h = counter
        .cache_creation_1h_tokens
        .min(counter.cache_creation_tokens);
    let cc_5m = counter.cache_creation_tokens.saturating_sub(cc_1h);
    (counter.input_tokens as f64 * prompt
        + counter.output_tokens as f64 * completion
        + counter.cache_read_tokens as f64 * cache_read
        + (cc_5m as f64 + cc_1h as f64 * 1.6) * cache_creation)
        / 1_000_000.0
}

fn add_totals(target: &mut AgentUsageTotals, counter: &UsageCounter, cost: f64) {
    target.input_tokens = target.input_tokens.saturating_add(counter.input_tokens);
    target.output_tokens = target.output_tokens.saturating_add(counter.output_tokens);
    target.cache_read_tokens = target
        .cache_read_tokens
        .saturating_add(counter.cache_read_tokens);
    target.cache_creation_tokens = target
        .cache_creation_tokens
        .saturating_add(counter.cache_creation_tokens);
    target.reasoning_tokens = target
        .reasoning_tokens
        .saturating_add(counter.reasoning_tokens);
    target.total_tokens = target.total_tokens.saturating_add(counter.total_tokens);
    target.samples = target.samples.saturating_add(counter.samples);
    target.cost_usd += cost;
}

fn bucket_row(bucket: &str, counter: &UsageCounter, cost: f64) -> AgentUsageBucket {
    AgentUsageBucket {
        bucket: bucket.to_string(),
        input_tokens: counter.input_tokens,
        output_tokens: counter.output_tokens,
        cache_creation_tokens: counter.cache_creation_tokens,
        cache_read_tokens: counter.cache_read_tokens,
        reasoning_tokens: counter.reasoning_tokens,
        total_tokens: counter.total_tokens,
        cost_usd: cost,
        samples: counter.samples,
    }
}

struct Window {
    start: NaiveDate,
    end: NaiveDate,
    hours: Option<BTreeSet<(String, u8)>>,
    hourly: bool,
}

impl Window {
    fn rows(&self, connection: &Connection) -> Vec<AggregatedRow> {
        let rows = query_rows(
            connection,
            self.hourly,
            &self.start.format("%Y-%m-%d").to_string(),
            &self.end.format("%Y-%m-%d").to_string(),
        );
        match &self.hours {
            Some(hours) => rows
                .into_iter()
                .filter(|row| hours.contains(&(row.day.clone(), row.hour)))
                .collect(),
            None => rows,
        }
    }

    fn buckets(&self, kind: &str) -> Vec<String> {
        let mut keys = BTreeSet::new();
        if let Some(hours) = &self.hours {
            for (day, hour) in hours {
                keys.insert(bucket_key(day, *hour, kind));
            }
            return keys.into_iter().collect();
        }
        let now = Local::now();
        let mut date = self.start;
        while date <= self.end {
            let day = date.format("%Y-%m-%d").to_string();
            if kind == "hour" {
                let last = if date == now.date_naive() {
                    now.hour() as u8
                } else {
                    23
                };
                for hour in 0..=last {
                    keys.insert(bucket_key(&day, hour, kind));
                }
            } else {
                keys.insert(bucket_key(&day, 0, kind));
            }
            date += Duration::days(1);
        }
        keys.into_iter().collect()
    }
}

fn hours_of_day(date: NaiveDate, last: u32) -> BTreeSet<(String, u8)> {
    let day = date.format("%Y-%m-%d").to_string();
    (0..=last).map(|hour| (day.clone(), hour as u8)).collect()
}

fn earliest_day(connection: &Connection) -> Option<NaiveDate> {
    connection
        .query_row("SELECT MIN(day) FROM agent_usage_daily", [], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()
        .ok()
        .flatten()
        .flatten()
        .and_then(|value| parse_day(&value))
}

fn resolve_kind(granularity: &str, hour_allowed: bool, span_days: i64) -> &'static str {
    match granularity {
        "hour" if hour_allowed => "hour",
        "hour" | "day" => "day",
        "week" => "week",
        "month" => "month",
        _ if hour_allowed && span_days <= 1 => "hour",
        _ if span_days > 92 => "week",
        _ => "day",
    }
}

fn resolve_windows(
    connection: &Connection,
    query: &AgentUsageQuery,
) -> (Window, Option<Window>, &'static str) {
    let now = Local::now();
    let today = now.date_naive();
    let days = |count: i64, offset: i64, hourly: bool| Window {
        start: today - Duration::days(offset + count - 1),
        end: today - Duration::days(offset),
        hours: None,
        hourly,
    };
    match query.range.as_str() {
        "today" => {
            let kind = resolve_kind(&query.granularity, true, 1);
            let yesterday = today - Duration::days(1);
            (
                Window {
                    start: today,
                    end: today,
                    hours: Some(hours_of_day(today, now.hour())),
                    hourly: true,
                },
                Some(Window {
                    start: yesterday,
                    end: yesterday,
                    hours: Some(hours_of_day(yesterday, now.hour())),
                    hourly: true,
                }),
                kind,
            )
        }
        "7d" | "30d" => {
            let count = if query.range == "7d" { 7 } else { 30 };
            let kind = resolve_kind(&query.granularity, true, count);
            let hourly = kind == "hour";
            (
                days(count, 0, hourly),
                Some(days(count, count, false)),
                kind,
            )
        }
        "custom" => {
            let end = parse_day(&query.end).unwrap_or(today).min(today);
            let start = parse_day(&query.start).unwrap_or(end).min(end);
            let count = (end - start).num_days() + 1;
            let hour_allowed = start > today - Duration::days(HOURLY_RETENTION_DAYS);
            let kind = resolve_kind(&query.granularity, hour_allowed, count);
            (
                Window {
                    start,
                    end,
                    hours: None,
                    hourly: kind == "hour",
                },
                Some(Window {
                    start: start - Duration::days(count),
                    end: start - Duration::days(1),
                    hours: None,
                    hourly: false,
                }),
                kind,
            )
        }
        _ => {
            let start = earliest_day(connection).unwrap_or(today).min(today);
            let span = (today - start).num_days() + 1;
            let kind = resolve_kind(&query.granularity, false, span);
            (
                Window {
                    start,
                    end: today,
                    hours: None,
                    hourly: false,
                },
                None,
                kind,
            )
        }
    }
}

fn add_counter(target: &mut UsageCounter, counter: &UsageCounter, cost: f64) {
    target.input_tokens = target.input_tokens.saturating_add(counter.input_tokens);
    target.output_tokens = target.output_tokens.saturating_add(counter.output_tokens);
    target.cache_read_tokens = target
        .cache_read_tokens
        .saturating_add(counter.cache_read_tokens);
    target.cache_creation_tokens = target
        .cache_creation_tokens
        .saturating_add(counter.cache_creation_tokens);
    target.cache_creation_1h_tokens = target
        .cache_creation_1h_tokens
        .saturating_add(counter.cache_creation_1h_tokens);
    target.reasoning_tokens = target
        .reasoning_tokens
        .saturating_add(counter.reasoning_tokens);
    target.total_tokens = target.total_tokens.saturating_add(counter.total_tokens);
    target.reported_cost_usd += counter.reported_cost_usd;
    target.reported_samples = target
        .reported_samples
        .saturating_add(counter.reported_samples);
    target.samples = target.samples.saturating_add(counter.samples);
    target.cost_usd += cost;
}

pub(crate) fn report(
    connection: &Connection,
    query: &AgentUsageQuery,
) -> Result<AgentUsageReport, String> {
    let prices = load_agent_usage_prices();
    let mut price_cache: HashMap<String, Option<ModelPrice>> = HashMap::new();
    let mut price_of = |model: &str| -> Option<ModelPrice> {
        price_cache
            .entry(model.to_string())
            .or_insert_with(|| resolve_agent_usage_price(&prices, model).cloned())
            .clone()
    };
    let (window, previous_window, kind) = resolve_windows(connection, query);
    let selected: BTreeSet<&str> = query
        .sources
        .iter()
        .map(String::as_str)
        .filter(|source| !source.is_empty())
        .collect();
    let included = |source: &str| selected.is_empty() || selected.contains(source);
    let all_rows = window.rows(connection);
    let source_meta = load_sources(connection);
    let group_by_model = query.group_by == "model";

    let mut totals = AgentUsageTotals::default();
    let mut days: BTreeSet<String> = BTreeSet::new();
    let mut source_totals: BTreeMap<String, AgentUsageTotals> = BTreeMap::new();
    let mut source_days: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut source_buckets: BTreeMap<String, BTreeMap<String, UsageCounter>> = BTreeMap::new();
    let mut timeline: BTreeMap<String, UsageCounter> = window
        .buckets(kind)
        .into_iter()
        .map(|bucket| (bucket, UsageCounter::default()))
        .collect();
    let mut model_totals: BTreeMap<(String, String), (UsageCounter, BTreeSet<String>)> =
        BTreeMap::new();

    for row in &all_rows {
        let price = price_of(&row.model);
        let cost = cost_for(&row.counter, price.as_ref());
        add_totals(
            source_totals.entry(row.source.clone()).or_default(),
            &row.counter,
            cost,
        );
        source_days
            .entry(row.source.clone())
            .or_default()
            .insert(row.day.clone());
        if !included(&row.source) {
            continue;
        }
        let bucket = bucket_key(&row.day, row.hour, kind);
        add_totals(&mut totals, &row.counter, cost);
        days.insert(row.day.clone());
        let group_key = if group_by_model {
            format!("{}|{}", bucket, row.model)
        } else {
            bucket.clone()
        };
        add_counter(
            source_buckets
                .entry(row.source.clone())
                .or_default()
                .entry(group_key)
                .or_default(),
            &row.counter,
            cost,
        );
        add_counter(timeline.entry(bucket).or_default(), &row.counter, cost);
        let model = model_totals
            .entry((row.source.clone(), row.model.clone()))
            .or_default();
        add_counter(&mut model.0, &row.counter, cost);
        model.1.insert(row.day.clone());
    }
    totals.days = days.len() as u64;

    let previous = previous_window.map(|window| {
        let mut period = AgentUsagePeriodTotals::default();
        for row in window.rows(connection) {
            if included(&row.source) {
                let price = price_of(&row.model);
                period.total_tokens = period.total_tokens.saturating_add(row.counter.total_tokens);
                period.cost_usd += cost_for(&row.counter, price.as_ref());
            }
        }
        period
    });

    let today = Local::now().date_naive();
    let day_text = |day: NaiveDate| day.format("%Y-%m-%d").to_string();
    let mut calendar: BTreeMap<String, (u64, f64)> = BTreeMap::new();
    let calendar_start = earliest_day(connection).unwrap_or(today).min(today);
    for row in query_rows(
        connection,
        false,
        &day_text(calendar_start),
        &day_text(today),
    )
    .iter()
    .filter(|row| included(&row.source))
    {
        let price = price_of(&row.model);
        let day = calendar.entry(row.day.clone()).or_default();
        day.0 = day.0.saturating_add(row.counter.total_tokens);
        day.1 += cost_for(&row.counter, price.as_ref());
    }
    let hourly_start = today - Duration::days(HOURLY_RETENTION_DAYS - 1);
    let hourly_rows = query_rows(connection, true, &day_text(hourly_start), &day_text(today));
    let mut cells: BTreeMap<(u8, u8), (u64, u64)> = BTreeMap::new();
    for row in hourly_rows.iter().filter(|row| included(&row.source)) {
        let Some(date) = parse_day(&row.day) else {
            continue;
        };
        let cell = cells
            .entry((date.weekday().num_days_from_monday() as u8, row.hour))
            .or_default();
        cell.0 = cell.0.saturating_add(row.counter.total_tokens);
        cell.1 = cell.1.saturating_add(row.counter.samples);
    }
    let hourly = cells
        .into_iter()
        .map(
            |((weekday, hour), (total_tokens, samples))| AgentUsageHourRow {
                weekday,
                hour,
                total_tokens,
                samples,
            },
        )
        .collect();

    let sources = SOURCE_NAMES
        .iter()
        .map(|source| {
            let meta = source_meta.get(*source);
            let has_rows = source_totals.contains_key(*source);
            let status = if has_rows {
                match meta {
                    Some(meta) if meta.last_present_at < meta.last_scan_at => "archived",
                    _ => "ok",
                }
            } else if meta.is_some_and(|meta| meta.status == "error") {
                "error"
            } else if meta.is_some_and(|meta| {
                meta.last_present_at > 0 && meta.last_present_at < meta.last_scan_at
            }) {
                "archived"
            } else if meta.is_some_and(|meta| meta.last_present_at > 0) {
                "ok"
            } else {
                "empty"
            };
            let archived_at = if status == "archived" {
                meta.map(|meta| millis_to_rfc3339(meta.last_present_at))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let error = if status == "error" {
                meta.map(|meta| meta.error.clone()).unwrap_or_default()
            } else {
                String::new()
            };
            let mut models: Vec<AgentUsageModelRow> = model_totals
                .iter()
                .filter(|((row_source, _), _)| row_source == source)
                .map(|((_, model), (counter, model_days))| {
                    let price = price_of(model);
                    AgentUsageModelRow {
                        model: model.clone(),
                        input_tokens: counter.input_tokens,
                        output_tokens: counter.output_tokens,
                        cache_creation_tokens: counter.cache_creation_tokens,
                        cache_read_tokens: counter.cache_read_tokens,
                        reasoning_tokens: counter.reasoning_tokens,
                        total_tokens: counter.total_tokens,
                        cost_usd: counter.cost_usd,
                        priced: price.is_some() || counter.reported_cost_usd > 0.0,
                        prompt: price.as_ref().map(|price| price.prompt),
                        completion: price.as_ref().map(|price| price.completion),
                        cache_read: price.as_ref().map(|price| price.cache_read),
                        cache_creation: price.as_ref().map(|price| price.cache_creation),
                        days: model_days.len() as u64,
                    }
                })
                .collect();
            models.sort_by(|left, right| {
                right
                    .total_tokens
                    .cmp(&left.total_tokens)
                    .then_with(|| left.model.cmp(&right.model))
            });
            let series = source_buckets
                .remove(*source)
                .map(|buckets| {
                    buckets
                        .into_iter()
                        .map(|(bucket, counter)| bucket_row(&bucket, &counter, counter.cost_usd))
                        .collect()
                })
                .unwrap_or_default();
            let mut totals = source_totals.remove(*source).unwrap_or_default();
            totals.days = source_days
                .get(*source)
                .map(|days| days.len() as u64)
                .unwrap_or(0);
            AgentUsageSource {
                source: (*source).to_string(),
                status: status.to_string(),
                archived_at,
                error,
                totals,
                models,
                series,
            }
        })
        .collect();

    Ok(AgentUsageReport {
        schema_version: 2,
        generated_at: Utc::now().to_rfc3339(),
        last_sync_at: read_meta(connection, "last_sync_at"),
        syncing: false,
        bucket: kind.to_string(),
        range_start: window.start.format("%Y-%m-%d").to_string(),
        range_end: window.end.format("%Y-%m-%d").to_string(),
        totals,
        previous,
        sources,
        timeline: timeline
            .into_iter()
            .map(|(bucket, counter)| bucket_row(&bucket, &counter, counter.cost_usd))
            .collect(),
        calendar: calendar
            .into_iter()
            .map(|(date, (total_tokens, cost_usd))| AgentUsageCalendarRow {
                date,
                total_tokens,
                cost_usd,
            })
            .collect(),
        hourly,
    })
}

#[cfg(test)]
mod tests;
