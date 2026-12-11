use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Timelike, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::agent_usage::{
    add_counter as merge_counter, antigravity_covered_steps, antigravity_session_database,
    antigravity_session_id, build_source_context, is_sqlite_ext, logical_file_key,
    normalize_key_slashes, parse_source_changed_files, proxy_codex_delta, row_u64, source_files,
    source_uses_cross_file_dedup, sqlite_has_column, with_path_suffix, FileDelta, UsageCounter,
    SOURCE_NAMES,
};
use ecpa_usage::{load_agent_usage_prices, resolve_agent_usage_price, ModelPrice};

const STORE_DIRECTORY: &str = "agent-usage";
const STORE_DATABASE: &str = "agent_usage.db";
const STORE_SCHEMA_VERSION: i64 = 4;
const HOURLY_RETENTION_DAYS: i64 = 30;
const PROXY_FILE_KEY: &str = "codex:proxy-usage-db";
const SYNC_BATCH_FILES: usize = 32;
const MODEL_ROUTE_PREFIXES: &[&str] = &["workbuddyglobal-"];
const COUNTER_COLS: &str = "input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens, total_tokens, samples, cache_creation_1h_tokens, reported_cost_usd, reported_samples, speed_output_tokens, speed_generation_ms, est_speed_output_tokens, est_speed_duration_ms";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct AgentUsageQuery {
    pub(crate) range: String,
    pub(crate) sources: Vec<String>,
    pub(crate) group_by: String,
    pub(crate) granularity: String,
    pub(crate) start: String,
    pub(crate) end: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TokenMetrics {
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cache_creation_tokens: u64,
    pub(crate) cache_read_tokens: u64,
    pub(crate) reasoning_tokens: u64,
    pub(crate) total_tokens: u64,
    #[serde(rename = "costUSD")]
    pub(crate) cost_usd: f64,
    #[serde(default)]
    pub(crate) speed_output_tokens: u64,
    #[serde(default)]
    pub(crate) speed_generation_ms: u64,
    #[serde(default)]
    pub(crate) est_speed_output_tokens: u64,
    #[serde(default)]
    pub(crate) est_speed_duration_ms: u64,
}

impl TokenMetrics {
    fn from_counter(c: &UsageCounter, cost_usd: f64) -> Self {
        Self {
            input_tokens: c.input_tokens, output_tokens: c.output_tokens,
            cache_creation_tokens: c.cache_creation_tokens, cache_read_tokens: c.cache_read_tokens,
            reasoning_tokens: c.reasoning_tokens, total_tokens: c.total_tokens, cost_usd,
            speed_output_tokens: c.speed_output_tokens, speed_generation_ms: c.speed_generation_ms,
            est_speed_output_tokens: c.est_speed_output_tokens, est_speed_duration_ms: c.est_speed_duration_ms,
        }
    }
    fn add(&mut self, c: &UsageCounter, cost: f64) {
        self.input_tokens = self.input_tokens.saturating_add(c.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(c.output_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(c.cache_read_tokens);
        self.cache_creation_tokens = self.cache_creation_tokens.saturating_add(c.cache_creation_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(c.reasoning_tokens);
        self.total_tokens = self.total_tokens.saturating_add(c.total_tokens);
        self.cost_usd += cost;
        self.speed_output_tokens = self.speed_output_tokens.saturating_add(c.speed_output_tokens);
        self.speed_generation_ms = self.speed_generation_ms.saturating_add(c.speed_generation_ms);
        self.est_speed_output_tokens = self.est_speed_output_tokens.saturating_add(c.est_speed_output_tokens);
        self.est_speed_duration_ms = self.est_speed_duration_ms.saturating_add(c.est_speed_duration_ms);
    }
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageTotals {
    #[serde(flatten)]
    metrics: TokenMetrics,
    samples: u64,
    days: u64,
}
impl Deref for AgentUsageTotals { type Target = TokenMetrics; fn deref(&self) -> &Self::Target { &self.metrics } }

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
    #[serde(flatten)]
    metrics: TokenMetrics,
    priced: bool,
    prompt: Option<f64>,
    completion: Option<f64>,
    cache_read: Option<f64>,
    cache_creation: Option<f64>,
    days: u64,
}
impl Deref for AgentUsageModelRow { type Target = TokenMetrics; fn deref(&self) -> &Self::Target { &self.metrics } }

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageBucket {
    bucket: String,
    #[serde(flatten)]
    metrics: TokenMetrics,
    samples: u64,
}
impl Deref for AgentUsageBucket { type Target = TokenMetrics; fn deref(&self) -> &Self::Target { &self.metrics } }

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
pub(crate) struct AgentUsageHourRow { weekday: u8, hour: u8, total_tokens: u64, samples: u64 }

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentUsageSyncResult {
    pub(crate) skipped: bool,
    pub(crate) changed_files: u64,
    pub(crate) scanned_files: u64,
    pub(crate) duration_ms: u64,
    pub(crate) last_sync_at: String,
}

#[derive(Debug, Clone, Serialize, Default)]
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
struct SourceMeta { last_present_at: i64, last_scan_at: i64, status: String, error: String }

struct AggregatedRow { source: String, day: String, hour: u8, model: String, counter: UsageCounter }

fn err<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> String + '_ { move |e| format!("Failed to {ctx}: {e}") }

pub(crate) fn store_path() -> Result<PathBuf, String> {
    Ok(ecpa_core::core_runtime::core_base_dir()?.join(STORE_DIRECTORY).join(STORE_DATABASE))
}
pub(crate) fn open_store() -> Result<Connection, String> { open_store_at(&store_path()?) }

pub(crate) fn open_store_at(path: &Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() { fs::create_dir_all(parent).map_err(err("create agent usage directory"))?; }
    let mut conn = Connection::open(path).map_err(err("open agent usage database"))?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(err("configure agent usage database"))?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA cache_size = -2048; PRAGMA mmap_size = 0;")
        .map_err(err("configure agent usage pragmas"))?;
    initialize_schema(&mut conn)?;
    Ok(conn)
}

fn initialize_schema(conn: &mut Connection) -> Result<(), String> {
    let prev: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap_or(0);
    if prev == STORE_SCHEMA_VERSION {
        let has_idx: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_usage_daily_day')", [], |r| r.get(0),
        ).unwrap_or(false);
        if has_idx {
            return Ok(());
        }
        conn.execute("CREATE INDEX IF NOT EXISTS idx_agent_usage_daily_day ON agent_usage_daily(day)", [])
            .map_err(err("create agent usage daily index"))?;
        return Ok(());
    }
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err("begin agent usage schema transaction"))?;
    let prev: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap_or(0);
    if prev == STORE_SCHEMA_VERSION {
        tx.execute("CREATE INDEX IF NOT EXISTS idx_agent_usage_daily_day ON agent_usage_daily(day)", [])
            .map_err(err("create agent usage daily index"))?;
        tx.commit().map_err(err("commit agent usage schema transaction"))?;
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_usage_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS agent_usage_sources (
             source TEXT PRIMARY KEY NOT NULL, last_present_at INTEGER NOT NULL DEFAULT 0,
             last_scan_at INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'empty', error TEXT NOT NULL DEFAULT '');
         CREATE TABLE IF NOT EXISTS agent_usage_files (
             file_key TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL, path TEXT NOT NULL,
             size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, scanned_at INTEGER NOT NULL, present INTEGER NOT NULL DEFAULT 1);
         CREATE INDEX IF NOT EXISTS idx_agent_usage_files_source ON agent_usage_files(source, present);
         CREATE TABLE IF NOT EXISTS agent_usage_daily (
             file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, model TEXT NOT NULL,
             input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL,
             cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL,
             samples INTEGER NOT NULL, cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0,
             reported_cost_usd REAL NOT NULL DEFAULT 0, reported_samples INTEGER NOT NULL DEFAULT 0,
             speed_output_tokens INTEGER NOT NULL DEFAULT 0, speed_generation_ms INTEGER NOT NULL DEFAULT 0,
             est_speed_output_tokens INTEGER NOT NULL DEFAULT 0, est_speed_duration_ms INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (file_key, day, model)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS idx_agent_usage_daily_source_day ON agent_usage_daily(source, day);
         CREATE INDEX IF NOT EXISTS idx_agent_usage_daily_day ON agent_usage_daily(day);
         CREATE TABLE IF NOT EXISTS agent_usage_hourly (
             file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL,
             input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL,
             cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL,
             samples INTEGER NOT NULL, cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0,
             reported_cost_usd REAL NOT NULL DEFAULT 0, reported_samples INTEGER NOT NULL DEFAULT 0,
             speed_output_tokens INTEGER NOT NULL DEFAULT 0, speed_generation_ms INTEGER NOT NULL DEFAULT 0,
             est_speed_output_tokens INTEGER NOT NULL DEFAULT 0, est_speed_duration_ms INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (file_key, day, hour, model)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS idx_agent_usage_hourly_day ON agent_usage_hourly(day);
         CREATE TABLE IF NOT EXISTS agent_usage_seen_ids (
             source TEXT NOT NULL, msg_id TEXT NOT NULL, owner_file_key TEXT NOT NULL, PRIMARY KEY (source, msg_id)) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS idx_agent_usage_seen_ids_owner ON agent_usage_seen_ids(source, owner_file_key);",
    ).map_err(err("initialize agent usage schema"))?;

    if prev > 0 && prev < STORE_SCHEMA_VERSION {
        for table in ["agent_usage_daily", "agent_usage_hourly"] {
            for (col, def) in [
                ("cache_creation_1h_tokens", "INTEGER NOT NULL DEFAULT 0"),
                ("reported_cost_usd", "REAL NOT NULL DEFAULT 0"),
                ("reported_samples", "INTEGER NOT NULL DEFAULT 0"),
                ("speed_output_tokens", "INTEGER NOT NULL DEFAULT 0"),
                ("speed_generation_ms", "INTEGER NOT NULL DEFAULT 0"),
                ("est_speed_output_tokens", "INTEGER NOT NULL DEFAULT 0"),
                ("est_speed_duration_ms", "INTEGER NOT NULL DEFAULT 0"),
            ] {
                if !sqlite_has_column(&tx, table, col) {
                    tx.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {def}"), [])
                        .map_err(|e| format!("Failed to add column {col} to agent usage table {table}: {e}"))?;
                }
            }
        }
        if prev < 2 {
            migrate_v1_keys_and_retire_duplicates(&tx)?;
        }
        if prev < 3 {
            tx.execute("UPDATE agent_usage_files SET size = -1, mtime_ns = -1", [])
                .map_err(err("schedule agent usage rescan"))?;
        } else if prev < 4 {
            tx.execute(
                "UPDATE agent_usage_files SET size = -1, mtime_ns = -1 \
                 WHERE source = 'antigravity' AND ( \
                     EXISTS (SELECT 1 FROM agent_usage_daily d WHERE d.file_key = agent_usage_files.file_key AND d.model GLOB 'MODEL_*') \
                     OR EXISTS (SELECT 1 FROM agent_usage_hourly h WHERE h.file_key = agent_usage_files.file_key AND h.model GLOB 'MODEL_*') \
                 )",
                [],
            )
            .map_err(err("schedule antigravity internal model rescan"))?;
        }
    }
    tx.pragma_update(None, "user_version", STORE_SCHEMA_VERSION).map_err(err("update agent usage schema version"))?;
    tx.commit().map_err(err("commit agent usage schema transaction"))
}

fn clean_legacy_antigravity_files(conn: &Connection, ctx: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM agent_usage_files WHERE source = 'antigravity' AND file_key NOT LIKE 'antigravity:v2:%' \
         AND NOT EXISTS (SELECT 1 FROM agent_usage_daily WHERE agent_usage_daily.file_key = agent_usage_files.file_key) \
         AND NOT EXISTS (SELECT 1 FROM agent_usage_hourly WHERE agent_usage_hourly.file_key = agent_usage_files.file_key)", [],
    ).map(|_| ()).map_err(err(ctx))
}

fn begin_tx(conn: &mut Connection) -> Result<rusqlite::Transaction<'_>, String> { conn.transaction().map_err(err("start agent usage transaction")) }
fn finish_tx(tx: rusqlite::Transaction<'_>) -> Result<(), String> { tx.commit().map_err(err("commit agent usage transaction")) }

fn migrate_v1_keys_and_retire_duplicates(conn: &Connection) -> Result<(), String> {
    #[cfg(windows)]
    conn.execute_batch(
        "DELETE FROM agent_usage_daily WHERE instr(file_key, '/') > 0 AND EXISTS (
             SELECT 1 FROM agent_usage_daily d2 WHERE d2.file_key = replace(agent_usage_daily.file_key, '/', '\\') AND d2.day = agent_usage_daily.day AND d2.model = agent_usage_daily.model);
         UPDATE agent_usage_daily SET file_key = replace(file_key, '/', '\\') WHERE instr(file_key, '/') > 0;
         DELETE FROM agent_usage_hourly WHERE instr(file_key, '/') > 0 AND EXISTS (
             SELECT 1 FROM agent_usage_hourly h2 WHERE h2.file_key = replace(agent_usage_hourly.file_key, '/', '\\') AND h2.day = agent_usage_hourly.day AND h2.hour = agent_usage_hourly.hour AND h2.model = agent_usage_hourly.model);
         UPDATE agent_usage_hourly SET file_key = replace(file_key, '/', '\\') WHERE instr(file_key, '/') > 0;
         DELETE FROM agent_usage_files WHERE instr(file_key, '/') > 0 AND EXISTS (
             SELECT 1 FROM agent_usage_files f2 WHERE f2.file_key = replace(agent_usage_files.file_key, '/', '\\'));
         UPDATE agent_usage_files SET file_key = replace(file_key, '/', '\\'), path = replace(path, '/', '\\') WHERE instr(file_key, '/') > 0 OR instr(path, '/') > 0;",
    ).map_err(err("normalize v1 agent usage file keys"))?;

    if conn.query_row("SELECT EXISTS(SELECT 1 FROM agent_usage_files WHERE source = 'opencode' AND lower(file_key) LIKE '%.db')", [], |r| r.get::<_, bool>(0)).unwrap_or(false) {
        conn.execute_batch(
            "DELETE FROM agent_usage_daily WHERE source = 'opencode' AND lower(file_key) LIKE '%.json';
             DELETE FROM agent_usage_hourly WHERE source = 'opencode' AND lower(file_key) LIKE '%.json';
             DELETE FROM agent_usage_files WHERE source = 'opencode' AND lower(file_key) LIKE '%.json';",
        ).map_err(err("retire v1 opencode json rows"))?;
    }
    clean_legacy_antigravity_files(conn, "clean legacy antigravity file rows")
}

fn now_millis() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis().min(i64::MAX as u128) as i64).unwrap_or(0) }
fn millis_to_rfc3339(v: i64) -> String { DateTime::<Utc>::from_timestamp_millis(v).map(|t| t.to_rfc3339()).unwrap_or_default() }
fn file_key(source: &str, path: &Path) -> String { logical_file_key(source, path) }
fn antigravity_key_path(key: &str) -> Option<&str> { key.strip_prefix("antigravity:v2:").or_else(|| key.strip_prefix("antigravity:")) }
fn same_key_path(left: &str, right: &str) -> bool {
    #[cfg(windows)] { normalize_key_slashes(left).eq_ignore_ascii_case(&normalize_key_slashes(right)) }
    #[cfg(not(windows))] { left == right }
}

fn delete_file_key_rows(tx: &rusqlite::Transaction<'_>, key: &str) -> Result<(), String> {
    for table in ["agent_usage_daily", "agent_usage_hourly", "agent_usage_files"] {
        tx.execute(&format!("DELETE FROM {table} WHERE file_key = ?1"), [key]).map_err(err("drop Agent usage rows"))?;
    }
    Ok(())
}

fn remove_antigravity_duplicate_rows(
    tx: &rusqlite::Transaction<'_>, existing: &HashMap<String, (i64, i64, bool)>,
    seen: &BTreeSet<String>, ready: &BTreeSet<String>, failed: &BTreeSet<String>, partial: bool,
) -> Result<(), String> {
    let (mut canonical, mut canonical_paths, mut unresolved) = (HashMap::<String, BTreeSet<String>>::new(), BTreeSet::new(), BTreeSet::new());
    for key in seen {
        let Some(path) = antigravity_key_path(key) else { continue };
        let readable = ready.contains(key) && !failed.contains(key);
        if readable { canonical_paths.insert(path); }
        let Some(session) = antigravity_session_id(Path::new(path)) else { continue };
        if readable { canonical.entry(session).or_default().insert(key.clone()); } else { unresolved.insert(session); }
    }
    if canonical.is_empty() && unresolved.is_empty() && canonical_paths.is_empty() { return Ok(()); }

    let has_readable = |path: &str| seen.iter().any(|k| antigravity_key_path(k).is_some_and(|p| same_key_path(p, path)) && ready.contains(k) && !failed.contains(k));
    let mirror_covered = |session: &str, path: &str| -> bool {
        if seen.iter().any(|k| antigravity_key_path(k).is_some_and(|p| same_key_path(p, path))) { return false; }
        let Some(own) = antigravity_covered_steps(Path::new(path)) else { return false };
        canonical.get(session).is_some_and(|keys| keys.iter().any(|k| antigravity_key_path(k).and_then(|c| antigravity_covered_steps(Path::new(c))).is_some_and(|s| s.is_superset(&own))))
    };

    let mut old_by_session: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for key in existing.keys().filter(|k| !seen.contains(*k)) {
        let Some(path) = antigravity_key_path(key) else { continue };
        let session = antigravity_session_id(Path::new(path));
        if session.as_ref().is_some_and(|s| unresolved.contains(s)) { continue; }
        let Some(session) = session else {
            if has_readable(path) { delete_file_key_rows(tx, key)?; }
            continue;
        };
        if has_readable(path) || mirror_covered(&session, path) { delete_file_key_rows(tx, key)?; }
        else { old_by_session.entry(session).or_default().push(key.clone()); }
    }
    if partial { return Ok(()); }

    for (session, mut keys) in old_by_session {
        if canonical.contains_key(&session) || keys.len() <= 1 { continue; }
        keys.sort();
        let (mut seen_paths, mut survivors) = (BTreeSet::new(), Vec::new());
        for key in keys.iter().filter(|k| k.starts_with("antigravity:v2:")).chain(keys.iter().filter(|k| !k.starts_with("antigravity:v2:"))) {
            let Some(path) = antigravity_key_path(key) else { continue };
            if !seen_paths.insert(normalize_key_slashes(path)) { delete_file_key_rows(tx, key)?; } else { survivors.push(key.clone()); }
        }
        if survivors.len() <= 1 || survivors.iter().all(|k| antigravity_key_path(k).is_some_and(|p| p.contains("/chunks/") || p.contains("\\chunks\\"))) {
            continue;
        }
        let keeper = survivors.iter().enumerate().max_by_key(|(_, k)| {
            let p = antigravity_key_path(k).unwrap_or_default();
            let rank = if p.ends_with("transcript.jsonl") { 2u8 } else if p.ends_with("transcript_full.jsonl") { 1 } else { 0 };
            (k.starts_with("antigravity:v2:"), rank)
        }).map_or(0, |(i, _)| i);
        for (i, key) in survivors.iter().enumerate() { if i != keeper { delete_file_key_rows(tx, key)?; } }
    }
    clean_legacy_antigravity_files(tx, "drop stale Agent usage files")
}

fn single_file_stamp(path: &Path) -> Option<(i64, i64)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() { return None; }
    let nanos = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos().min(i64::MAX as u128) as i64;
    Some((meta.len().min(i64::MAX as u64) as i64, nanos))
}

fn raw_file_stamp(path: &Path) -> Option<(i64, i64)> {
    let (size, mtime) = single_file_stamp(path)?;
    if !is_sqlite_ext(path) { return Some((size, mtime)); }
    Some(single_file_stamp(&with_path_suffix(path, "-wal")).map_or((size, mtime), |(ws, wm)| (size.saturating_add(ws), mtime.max(wm))))
}

fn file_stamp_for_source(source: &str, path: &Path) -> Option<(i64, i64)> {
    let (size, mtime) = raw_file_stamp(path)?;
    if source.is_empty() || source == "antigravity" {
        if let Some((ds, dm)) = antigravity_session_database(path).and_then(|db| raw_file_stamp(&db)) {
            return Some((size.saturating_add(ds), mtime.max(dm)));
        }
    }
    Some((size, mtime))
}

fn file_stamp(path: &Path) -> Option<(i64, i64)> { file_stamp_for_source("", path) }

fn newest_first_for_source(source: &str, files: Vec<PathBuf>) -> Vec<(PathBuf, (i64, i64))> {
    let mut stamped: Vec<_> = files.into_iter().filter_map(|p| file_stamp_for_source(source, &p).map(|s| (p, s))).collect();
    stamped.sort_by(|l, r| r.1 .1.cmp(&l.1 .1).then_with(|| l.0.cmp(&r.0)));
    stamped
}

#[cfg(test)]
fn newest_first(files: Vec<PathBuf>) -> Vec<(PathBuf, (i64, i64))> { newest_first_for_source("", files) }

fn read_meta(conn: &Connection, key: &str) -> String {
    conn.query_row("SELECT value FROM agent_usage_meta WHERE key = ?1", [key], |r| r.get::<_, String>(0)).optional().ok().flatten().unwrap_or_default()
}

fn write_meta(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute("INSERT INTO agent_usage_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])
        .map(|_| ()).map_err(err("store agent usage metadata"))
}

fn load_sources(conn: &Connection) -> HashMap<String, SourceMeta> {
    conn.prepare("SELECT source, last_present_at, last_scan_at, status, error FROM agent_usage_sources").ok()
        .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, SourceMeta {
            last_present_at: r.get(1)?, last_scan_at: r.get(2)?, status: r.get(3)?, error: r.get(4)?,
        }))).ok().map(|rows| rows.flatten().collect())).unwrap_or_default()
}

fn save_source(conn: &Connection, source: &str, last_present_at: i64, last_scan_at: i64, status: &str, error: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO agent_usage_sources (source, last_present_at, last_scan_at, status, error) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(source) DO UPDATE SET last_present_at = excluded.last_present_at, last_scan_at = excluded.last_scan_at, status = excluded.status, error = excluded.error",
        params![source, last_present_at, last_scan_at, status, error],
    ).map(|_| ()).map_err(err("store agent usage source"))
}

fn replace_file_rows(tx: &rusqlite::Transaction<'_>, source: &str, key: &str, delta: &FileDelta) -> Result<(), String> {
    for table in ["agent_usage_daily", "agent_usage_hourly"] {
        tx.execute(&format!("DELETE FROM {table} WHERE file_key = ?1"), [key]).map_err(err("replace agent usage rows"))?;
    }
    if !delta.daily.is_empty() {
        let mut stmt = tx.prepare_cached(&format!("INSERT INTO agent_usage_daily (file_key, source, day, model, {COUNTER_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)"))
            .map_err(err("prepare agent usage insert"))?;
        for ((day, model), c) in &delta.daily {
            stmt.execute(params![key, source, day, model, c.input_tokens, c.output_tokens, c.cache_read_tokens, c.cache_creation_tokens, c.reasoning_tokens, c.total_tokens, c.samples, c.cache_creation_1h_tokens, c.reported_cost_usd, c.reported_samples, c.speed_output_tokens, c.speed_generation_ms, c.est_speed_output_tokens, c.est_speed_duration_ms])
                .map_err(err("store agent usage row"))?;
        }
    }
    if !delta.hourly.is_empty() {
        let mut stmt = tx.prepare_cached(&format!("INSERT INTO agent_usage_hourly (file_key, source, day, hour, model, {COUNTER_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)"))
            .map_err(err("prepare agent usage insert"))?;
        for ((day, hour, model), c) in &delta.hourly {
            stmt.execute(params![key, source, day, hour, model, c.input_tokens, c.output_tokens, c.cache_read_tokens, c.cache_creation_tokens, c.reasoning_tokens, c.total_tokens, c.samples, c.cache_creation_1h_tokens, c.reported_cost_usd, c.reported_samples, c.speed_output_tokens, c.speed_generation_ms, c.est_speed_output_tokens, c.est_speed_duration_ms])
                .map_err(err("store agent usage row"))?;
        }
    }
    Ok(())
}

fn store_file(tx: &rusqlite::Transaction<'_>, source: &str, key: &str, path: &Path, size: i64, mtime_ns: i64) -> Result<(), String> {
    tx.prepare_cached(
        "INSERT INTO agent_usage_files (file_key, source, path, size, mtime_ns, scanned_at, present) VALUES (?1,?2,?3,?4,?5,?6,1) \
         ON CONFLICT(file_key) DO UPDATE SET source=excluded.source, path=excluded.path, size=excluded.size, mtime_ns=excluded.mtime_ns, scanned_at=excluded.scanned_at, present=1",
    ).map_err(err("store agent usage file"))?
    .execute(params![key, source, path.to_string_lossy(), size, mtime_ns, now_millis()]).map(|_| ()).map_err(err("store agent usage file"))
}

fn load_all_existing_files(conn: &Connection) -> HashMap<String, HashMap<String, (i64, i64, bool)>> {
    let mut by_source: HashMap<String, HashMap<String, (i64, i64, bool)>> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT source, file_key, size, mtime_ns, present FROM agent_usage_files") {
        if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, (r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)? != 0)))) {
            for (src, key, info) in rows.flatten() { by_source.entry(src).or_default().insert(key, info); }
        }
    }
    by_source
}

fn load_seen_ids(conn: &Connection, source: &str) -> HashMap<String, Vec<String>> {
    let mut by_owner: HashMap<String, Vec<String>> = HashMap::new();
    if let Ok(mut stmt) = conn.prepare("SELECT owner_file_key, msg_id FROM agent_usage_seen_ids WHERE source = ?1") {
        if let Ok(rows) = stmt.query_map([source], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
            for (owner, id) in rows.flatten() { by_owner.entry(owner).or_default().push(id); }
        }
    }
    by_owner
}

fn replace_seen_ids(tx: &rusqlite::Transaction<'_>, source: &str, key: &str, claimed: &[String]) -> Result<(), String> {
    tx.execute("DELETE FROM agent_usage_seen_ids WHERE source = ?1 AND owner_file_key = ?2", params![source, key]).map_err(err("clear agent usage dedup ids"))?;
    if !claimed.is_empty() {
        let mut stmt = tx.prepare_cached("INSERT OR IGNORE INTO agent_usage_seen_ids (source, msg_id, owner_file_key) VALUES (?1, ?2, ?3)").map_err(err("prepare agent usage dedup insert"))?;
        for id in claimed { stmt.execute(params![source, id, key]).map_err(err("store agent usage dedup id"))?; }
    }
    Ok(())
}

fn sync_proxy_codex(conn: &mut Connection, proxy_database: Option<&Path>) -> Result<bool, String> {
    let has_local = conn.query_row("SELECT EXISTS(SELECT 1 FROM agent_usage_daily WHERE source = 'codex' AND file_key <> ?1)", [PROXY_FILE_KEY], |r| r.get::<_, i64>(0)).is_ok_and(|v| v != 0);
    let delete_proxy = |conn: &mut Connection| -> Result<(), String> {
        let tx = begin_tx(conn)?;
        delete_file_key_rows(&tx, PROXY_FILE_KEY)?;
        finish_tx(tx)
    };
    if has_local { delete_proxy(conn)?; return Ok(false); }
    let Some(path) = proxy_database else { return Ok(false) };
    let Some((size, mtime_ns)) = file_stamp(path) else { return Ok(false) };
    let unchanged = conn.query_row("SELECT size, mtime_ns FROM agent_usage_files WHERE file_key = ?1", [PROXY_FILE_KEY], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        .optional().ok().flatten().is_some_and(|(s, m)| s == size && m == mtime_ns);
    if unchanged { return Ok(false); }
    let Some(delta) = proxy_codex_delta(path) else { delete_proxy(conn)?; return Ok(false); };
    let tx = begin_tx(conn)?;
    replace_file_rows(&tx, "codex", PROXY_FILE_KEY, &delta)?;
    store_file(&tx, "codex", PROXY_FILE_KEY, path, size, mtime_ns)?;
    finish_tx(tx)?;
    Ok(true)
}

struct PreparedSource {
    source: &'static str,
    files: Vec<(PathBuf, (i64, i64), String)>,
    existing: HashMap<String, (i64, i64, bool)>,
    cross_file_dedup: bool,
    parsed: HashMap<usize, Result<FileDelta, ()>>,
}

fn parse_changed_files_for_source(
    source: &'static str, files: &[(PathBuf, (i64, i64), String)],
    existing: &HashMap<String, (i64, i64, bool)>, cross_file_dedup: bool, mut seen_by_owner: HashMap<String, Vec<String>>,
) -> HashMap<usize, Result<FileDelta, ()>> {
    let changed: Vec<usize> = files.iter().enumerate()
        .filter_map(|(i, (_, (sz, mt), key))| (!existing.get(key).is_some_and(|(s, m, _)| s == sz && m == mt)).then_some(i)).collect();
    if changed.is_empty() { return HashMap::new(); }
    let all_paths: Vec<PathBuf> = files.iter().map(|(p, _, _)| p.clone()).collect();
    let mut ctx = build_source_context(source, &all_paths, true);
    if cross_file_dedup { for ids in seen_by_owner.values() { ctx.seen_ids.extend(ids.iter().cloned()); } }
    parse_source_changed_files(source, files, &changed, &mut ctx, &mut seen_by_owner)
}

pub(crate) fn sync(
    conn: &mut Connection, home: &Path, proxy_database: Option<&Path>, mut progress: impl FnMut(AgentUsageSyncProgress),
) -> Result<AgentUsageSyncResult, String> {
    let started = Instant::now();
    let (mut changed_files, mut scanned_files) = (0u64, 0u64);
    let previous_sources = load_sources(conn);
    let mut all_existing = load_all_existing_files(conn);

    // Phase 1: discover & stamp files across all 16 sources in parallel.
    let discovered: Vec<(&'static str, Vec<(PathBuf, (i64, i64), String)>)> = std::thread::scope(|s| {
        SOURCE_NAMES.iter().map(|&source| s.spawn(move || {
            let mut stamped = newest_first_for_source(source, source_files(home, source));
            if source_uses_cross_file_dedup(source) { stamped.reverse(); }
            (source, stamped.into_iter().map(|(p, st)| { let k = file_key(source, &p); (p, st, k) }).collect())
        })).collect::<Vec<_>>().into_iter().map(|h| h.join().expect("source discovery thread panicked")).collect()
    });

    // Phase 2: preload cross-file dedup IDs for changed dedup sources on the main thread.
    let parse_inputs: Vec<_> = discovered.into_iter().map(|(source, files)| {
        let existing = all_existing.remove(source).unwrap_or_default();
        let dedup = source_uses_cross_file_dedup(source);
        let any_changed = files.iter().any(|(_, (sz, mt), key)| !existing.get(key).is_some_and(|(s, m, _)| s == sz && m == mt));
        let seen_by_owner = if dedup && any_changed { load_seen_ids(conn, source) } else { HashMap::new() };
        (source, files, existing, dedup, any_changed, seen_by_owner)
    }).collect();

    // Phase 3: parse changed files across all sources in parallel.
    let prepared: Vec<PreparedSource> = std::thread::scope(|s| {
        parse_inputs.into_iter().map(|(source, files, existing, cross_file_dedup, any_changed, seen_by_owner)| s.spawn(move || {
            let parsed = if any_changed { parse_changed_files_for_source(source, &files, &existing, cross_file_dedup, seen_by_owner) } else { HashMap::new() };
            PreparedSource { source, files, existing, cross_file_dedup, parsed }
        })).collect::<Vec<_>>().into_iter().map(|h| h.join().expect("source parse thread panicked")).collect()
    });

    // Phase 4: commit parsed deltas and source metadata cleanly on the main thread.
    let mut source_meta_updates = Vec::with_capacity(prepared.len());
    for mut item in prepared {
        let (source, total) = (item.source, item.files.len() as u64);
        let (mut readable, mut seen, mut ready, mut failed) = (0u64, BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let needs_present_flip = item.files.iter().any(|(_, (sz, mt), k)| item.existing.get(k).is_some_and(|(s, m, p)| s == sz && m == mt && !*p));
        let live_keys: BTreeSet<&str> = item.files.iter().map(|(_, _, k)| k.as_str()).collect();
        let has_unseen_existing = item.existing.keys().any(|k| !live_keys.contains(k.as_str()));

        if item.parsed.is_empty() && !needs_present_flip && !has_unseen_existing {
            scanned_files += total;
            readable = total;
        } else {
            let (mut tx, mut pending) = (begin_tx(conn)?, 0usize);
            for (idx, (path, (size, mtime_ns), key)) in item.files.iter().enumerate() {
                scanned_files += 1;
                seen.insert(key.clone());
                if let Some(res) = item.parsed.remove(&idx) {
                    match res {
                        Ok(delta) => {
                            ready.insert(key.clone());
                            readable += 1;
                            replace_file_rows(&tx, source, key, &delta)?;
                            if item.cross_file_dedup { replace_seen_ids(&tx, source, key, &delta.claimed_ids)?; }
                            store_file(&tx, source, key, path, *size, *mtime_ns)?;
                            changed_files += 1;
                            pending += 1;
                        }
                        Err(()) => { failed.insert(key.clone()); }
                    }
                } else {
                    if item.existing.get(key).is_some_and(|(_, _, p)| !*p) {
                        tx.execute("UPDATE agent_usage_files SET present = 1 WHERE file_key = ?1", [key]).map_err(err("update agent usage file"))?;
                    }
                    ready.insert(key.clone());
                    readable += 1;
                    continue;
                }
                if pending >= SYNC_BATCH_FILES {
                    if source == "antigravity" && has_unseen_existing {
                        remove_antigravity_duplicate_rows(&tx, &item.existing, &seen, &ready, &failed, true)?;
                    }
                    finish_tx(tx)?;
                    tx = begin_tx(conn)?;
                    pending = 0;
                    progress(AgentUsageSyncProgress { source: source.to_string(), scanned: idx as u64 + 1, total, finished: false });
                } else if idx % 16 == 0 {
                    progress(AgentUsageSyncProgress { source: source.to_string(), scanned: idx as u64 + 1, total, finished: false });
                }
            }
            if source == "antigravity" && has_unseen_existing {
                remove_antigravity_duplicate_rows(&tx, &item.existing, &seen, &ready, &failed, false)?;
            }
            for key in item.existing.keys().filter(|k| !seen.contains(*k)) {
                tx.execute("UPDATE agent_usage_files SET present = 0 WHERE file_key = ?1", [key]).map_err(err("update agent usage file"))?;
            }
            finish_tx(tx)?;
        }

        let prev = previous_sources.get(source);
        let status = if item.files.is_empty() || readable == 0 {
            prev.map(|m| m.status.as_str()).filter(|s| *s != "error").unwrap_or("empty")
        } else { "ok" };
        let scan_time = now_millis();
        let last_present_at = if item.files.is_empty() { prev.map_or(0, |m| m.last_present_at) } else { scan_time };
        source_meta_updates.push((source, last_present_at, scan_time, status));
        progress(AgentUsageSyncProgress { source: source.to_string(), scanned: total, total, finished: true });
    }

    sync_proxy_codex(conn, proxy_database)?;
    let last_sync_at = Utc::now().to_rfc3339();
    let cutoff = (Local::now().date_naive() - Duration::days(HOURLY_RETENTION_DAYS - 1)).format("%Y-%m-%d").to_string();
    let tx = begin_tx(conn)?;
    for (source, last_present_at, scan_time, status) in source_meta_updates { save_source(&tx, source, last_present_at, scan_time, status, "")?; }
    tx.execute("DELETE FROM agent_usage_hourly WHERE day < ?1", [cutoff]).map_err(err("prune agent usage rows"))?;
    write_meta(&tx, "last_sync_at", &last_sync_at)?;
    finish_tx(tx)?;

    Ok(AgentUsageSyncResult {
        skipped: false, changed_files, scanned_files,
        duration_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64, last_sync_at,
    })
}

pub(crate) fn empty_storage() -> AgentUsageStorage { AgentUsageStorage::default() }

pub(crate) fn storage(conn: &Connection, path: &Path) -> Result<AgentUsageStorage, String> {
    let count = |table: &str| conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).map(|v| v.max(0) as u64).unwrap_or(0);
    let database_size_bytes = ["", "-wal", "-shm"].iter().filter_map(|s| fs::metadata(with_path_suffix(path, s)).ok()).map(|m| m.len()).sum();
    Ok(AgentUsageStorage {
        database_size_bytes, daily_rows: count("agent_usage_daily"), hourly_rows: count("agent_usage_hourly"),
        file_rows: count("agent_usage_files"), last_sync_at: read_meta(conn, "last_sync_at"),
    })
}

pub(crate) fn clear(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "DELETE FROM agent_usage_daily; DELETE FROM agent_usage_hourly; DELETE FROM agent_usage_files; \
         DELETE FROM agent_usage_sources; DELETE FROM agent_usage_meta; DELETE FROM agent_usage_seen_ids; VACUUM;",
    ).map_err(err("clear agent usage history"))
}

fn query_rows(conn: &Connection, hourly: bool, start: &str, end: &str) -> Vec<AggregatedRow> {
    const SUMS: &str = "SUM(input_tokens), SUM(output_tokens), SUM(cache_read_tokens), SUM(cache_creation_tokens), SUM(reasoning_tokens), SUM(total_tokens), SUM(samples), SUM(cache_creation_1h_tokens), SUM(reported_cost_usd), SUM(reported_samples), SUM(speed_output_tokens), SUM(speed_generation_ms), SUM(est_speed_output_tokens), SUM(est_speed_duration_ms)";
    let sql = if hourly {
        format!("SELECT source, day, hour, model, {SUMS} FROM agent_usage_hourly WHERE day BETWEEN ?1 AND ?2 GROUP BY source, day, hour, model")
    } else {
        format!("SELECT source, day, 0, model, {SUMS} FROM agent_usage_daily WHERE day BETWEEN ?1 AND ?2 GROUP BY source, day, model")
    };
    let Ok(mut stmt) = conn.prepare_cached(&sql) else { return Vec::new() };
    stmt.query_map(params![start, end], |r| {
        let rc = r.get::<_, f64>(12).unwrap_or(0.0);
        Ok(AggregatedRow {
            source: r.get(0)?, day: r.get(1)?, hour: r.get::<_, i64>(2)?.clamp(0, 23) as u8,
            model: normalize_model(&r.get::<_, String>(3)?),
            counter: UsageCounter {
                input_tokens: row_u64(r, 4), output_tokens: row_u64(r, 5), cache_read_tokens: row_u64(r, 6),
                cache_creation_tokens: row_u64(r, 7), reasoning_tokens: row_u64(r, 8), total_tokens: row_u64(r, 9),
                samples: row_u64(r, 10), cache_creation_1h_tokens: row_u64(r, 11), cost_usd: 0.0,
                reported_cost_usd: if rc.is_finite() && rc > 0.0 { rc } else { 0.0 }, reported_samples: row_u64(r, 13),
                speed_output_tokens: row_u64(r, 14), speed_generation_ms: row_u64(r, 15),
                est_speed_output_tokens: row_u64(r, 16), est_speed_duration_ms: row_u64(r, 17),
            },
        })
    }).map(|rows| rows.flatten().filter(|r| r.counter.total_tokens > 0).collect()).unwrap_or_default()
}

fn query_hourly_heatmap(conn: &Connection, start: &str, end: &str, included: &dyn Fn(&str) -> bool) -> Vec<AgentUsageHourRow> {
    let Ok(mut stmt) = conn.prepare_cached(
        "SELECT source, day, hour, SUM(total_tokens), SUM(samples) FROM agent_usage_hourly WHERE day BETWEEN ?1 AND ?2 GROUP BY source, day, hour HAVING SUM(total_tokens) > 0",
    ) else { return Vec::new() };
    let Ok(rows) = stmt.query_map(params![start, end], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?.clamp(0, 23) as u8, row_u64(r, 3), row_u64(r, 4)))
    }) else { return Vec::new() };
    let mut cells: BTreeMap<(u8, u8), (u64, u64)> = BTreeMap::new();
    for (_, day, hour, tokens, samples) in rows.flatten().filter(|(s, ..)| included(s)) {
        if let Some(date) = parse_day(&day) {
            let cell = cells.entry((date.weekday().num_days_from_monday() as u8, hour)).or_default();
            cell.0 = cell.0.saturating_add(tokens);
            cell.1 = cell.1.saturating_add(samples);
        }
    }
    cells.into_iter().map(|((weekday, hour), (total_tokens, samples))| AgentUsageHourRow { weekday, hour, total_tokens, samples }).collect()
}

fn normalize_model(value: &str) -> String {
    let tail = ecpa_usage::normalized_model_tail(value);
    let stripped = match tail.split_once(':') {
        Some((p, rest)) if (matches!(p, "global" | "us" | "eu" | "ap" | "cn") || p.starts_with("custom-")) && !rest.trim().is_empty() => rest.trim().to_string(),
        _ => tail,
    };
    MODEL_ROUTE_PREFIXES.iter().find_map(|p| stripped.strip_prefix(p).filter(|r| !r.is_empty())).map(str::to_string).unwrap_or(stripped)
}

fn parse_day(value: &str) -> Option<NaiveDate> { NaiveDate::parse_from_str(value, "%Y-%m-%d").ok() }
fn fmt_day(d: NaiveDate) -> String { d.format("%Y-%m-%d").to_string() }

fn bucket_key(day: &str, hour: u8, kind: &str) -> String {
    match kind {
        "hour" => format!("{day}T{hour:02}"),
        "week" => parse_day(day).map(|d| fmt_day(d - Duration::days(d.weekday().num_days_from_monday() as i64))).unwrap_or_else(|| day.to_string()),
        "month" => day.get(..7).unwrap_or(day).to_string(),
        _ => day.to_string(),
    }
}

fn cost_for(c: &UsageCounter, price: Option<&ModelPrice>) -> f64 {
    let catalog = price.map_or(0.0, |p| cost_for_tokens(c, p.prompt, p.completion, p.cache_read, p.cache_creation));
    if c.reported_cost_usd > 0.0 {
        if c.samples == 0 || c.reported_samples >= c.samples { return c.reported_cost_usd; }
        let ratio = c.samples.saturating_sub(c.reported_samples) as f64 / c.samples as f64;
        return c.reported_cost_usd + catalog * ratio;
    }
    catalog
}

fn cost_for_tokens(c: &UsageCounter, prompt: f64, completion: f64, cache_read: f64, cache_creation: f64) -> f64 {
    let cc_1h = c.cache_creation_1h_tokens.min(c.cache_creation_tokens);
    let cc_5m = c.cache_creation_tokens.saturating_sub(cc_1h);
    (c.input_tokens as f64 * prompt + c.output_tokens as f64 * completion + c.cache_read_tokens as f64 * cache_read + (cc_5m as f64 + cc_1h as f64 * 1.6) * cache_creation) / 1_000_000.0
}

fn add_totals(target: &mut AgentUsageTotals, c: &UsageCounter, cost: f64) {
    target.metrics.add(c, cost);
    target.samples = target.samples.saturating_add(c.samples);
}

fn add_counter_with_cost(target: &mut UsageCounter, counter: &UsageCounter, cost: f64) {
    merge_counter(target, counter);
    target.cost_usd += cost - counter.cost_usd;
}

fn bucket_row(bucket: &str, c: &UsageCounter, cost: f64) -> AgentUsageBucket {
    AgentUsageBucket { bucket: bucket.to_string(), metrics: TokenMetrics::from_counter(c, cost), samples: c.samples }
}

struct Window { start: NaiveDate, end: NaiveDate, hours: Option<BTreeSet<(String, u8)>>, hourly: bool }

impl Window {
    fn rows(&self, conn: &Connection) -> Vec<AggregatedRow> {
        let rows = query_rows(conn, self.hourly, &fmt_day(self.start), &fmt_day(self.end));
        match &self.hours {
            Some(hours) => rows.into_iter().filter(|r| hours.contains(&(r.day.clone(), r.hour))).collect(),
            None => rows,
        }
    }
    fn buckets(&self, kind: &str) -> Vec<String> {
        if let Some(hours) = &self.hours {
            return hours.iter().map(|(d, h)| bucket_key(d, *h, kind)).collect::<BTreeSet<_>>().into_iter().collect();
        }
        let (now, mut date, mut keys) = (Local::now(), self.start, BTreeSet::new());
        while date <= self.end {
            let day = fmt_day(date);
            if kind == "hour" {
                let last = if date == now.date_naive() { now.hour() as u8 } else { 23 };
                for hour in 0..=last { keys.insert(bucket_key(&day, hour, kind)); }
            } else { keys.insert(bucket_key(&day, 0, kind)); }
            date += Duration::days(1);
        }
        keys.into_iter().collect()
    }
}

fn hours_of_day(date: NaiveDate, last: u32) -> BTreeSet<(String, u8)> {
    let day = fmt_day(date);
    (0..=last).map(|h| (day.clone(), h as u8)).collect()
}

fn earliest_day(conn: &Connection) -> Option<NaiveDate> {
    conn.query_row("SELECT MIN(day) FROM agent_usage_daily", [], |r| r.get::<_, Option<String>>(0))
        .optional().ok().flatten().flatten().and_then(|v| parse_day(&v))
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

fn resolve_windows(q: &AgentUsageQuery, today: NaiveDate, now_hour: u32, earliest: Option<NaiveDate>) -> (Window, Option<Window>, &'static str) {
    let days = |count: i64, offset: i64, hourly: bool| Window { start: today - Duration::days(offset + count - 1), end: today - Duration::days(offset), hours: None, hourly };
    match q.range.as_str() {
        "today" => {
            let yday = today - Duration::days(1);
            (
                Window { start: today, end: today, hours: Some(hours_of_day(today, now_hour)), hourly: true },
                Some(Window { start: yday, end: yday, hours: Some(hours_of_day(yday, now_hour)), hourly: true }),
                resolve_kind(&q.granularity, true, 1),
            )
        }
        "7d" | "30d" => {
            let count = if q.range == "7d" { 7 } else { 30 };
            let kind = resolve_kind(&q.granularity, true, count);
            (days(count, 0, kind == "hour"), Some(days(count, count, false)), kind)
        }
        "custom" => {
            let end = parse_day(&q.end).unwrap_or(today).min(today);
            let start = parse_day(&q.start).unwrap_or(end).min(end);
            let count = (end - start).num_days() + 1;
            let kind = resolve_kind(&q.granularity, start > today - Duration::days(HOURLY_RETENTION_DAYS), count);
            (Window { start, end, hours: None, hourly: kind == "hour" }, Some(Window { start: start - Duration::days(count), end: start - Duration::days(1), hours: None, hourly: false }), kind)
        }
        _ => {
            let start = earliest.unwrap_or(today).min(today);
            (Window { start, end: today, hours: None, hourly: false }, None, resolve_kind(&q.granularity, false, (today - start).num_days() + 1))
        }
    }
}

pub(crate) fn report(conn: &Connection, query: &AgentUsageQuery) -> Result<AgentUsageReport, String> {
    let prices = load_agent_usage_prices();
    let mut price_cache: HashMap<String, Option<ModelPrice>> = HashMap::new();
    let mut price_of = |model: &str| -> Option<ModelPrice> {
        price_cache.entry(model.to_string()).or_insert_with(|| resolve_agent_usage_price(&prices, model).cloned()).clone()
    };
    let now = Local::now();
    let today = now.date_naive();
    let earliest = earliest_day(conn);
    let calendar_start = earliest.unwrap_or(today).min(today);
    let (window, previous_window, kind) = resolve_windows(query, today, now.hour(), earliest);

    let selected: BTreeSet<&str> = query.sources.iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
    let included = |s: &str| selected.is_empty() || selected.contains(s);
    let all_rows = window.rows(conn);
    let source_meta = load_sources(conn);
    let group_by_model = query.group_by == "model";

    let (mut totals, mut days) = (AgentUsageTotals::default(), BTreeSet::new());
    let (mut source_totals, mut source_days) = (BTreeMap::<String, AgentUsageTotals>::new(), BTreeMap::<String, BTreeSet<String>>::new());
    let mut source_buckets: BTreeMap<String, BTreeMap<String, UsageCounter>> = BTreeMap::new();
    let mut timeline: BTreeMap<String, UsageCounter> = window.buckets(kind).into_iter().map(|b| (b, UsageCounter::default())).collect();
    let mut model_totals: BTreeMap<(String, String), (UsageCounter, BTreeSet<String>)> = BTreeMap::new();
    let mut calendar: BTreeMap<String, (u64, f64)> = BTreeMap::new();
    let reuse_for_calendar = !window.hourly && window.start == calendar_start && window.end == today;

    for row in &all_rows {
        let cost = cost_for(&row.counter, price_of(&row.model).as_ref());
        add_totals(source_totals.entry(row.source.clone()).or_default(), &row.counter, cost);
        source_days.entry(row.source.clone()).or_default().insert(row.day.clone());
        if !included(&row.source) { continue; }
        let bucket = bucket_key(&row.day, row.hour, kind);
        add_totals(&mut totals, &row.counter, cost);
        days.insert(row.day.clone());
        if reuse_for_calendar {
            let day = calendar.entry(row.day.clone()).or_default();
            day.0 = day.0.saturating_add(row.counter.total_tokens);
            day.1 += cost;
        }
        let gkey = if group_by_model { format!("{bucket}|{}", row.model) } else { bucket.clone() };
        add_counter_with_cost(source_buckets.entry(row.source.clone()).or_default().entry(gkey).or_default(), &row.counter, cost);
        add_counter_with_cost(timeline.entry(bucket).or_default(), &row.counter, cost);
        let model = model_totals.entry((row.source.clone(), row.model.clone())).or_default();
        add_counter_with_cost(&mut model.0, &row.counter, cost);
        model.1.insert(row.day.clone());
    }
    totals.days = days.len() as u64;

    let previous = previous_window.map(|w| {
        let mut p = AgentUsagePeriodTotals::default();
        for row in w.rows(conn).into_iter().filter(|r| included(&r.source)) {
            p.total_tokens = p.total_tokens.saturating_add(row.counter.total_tokens);
            p.cost_usd += cost_for(&row.counter, price_of(&row.model).as_ref());
        }
        p
    });

    if !reuse_for_calendar {
        for row in query_rows(conn, false, &fmt_day(calendar_start), &fmt_day(today)).iter().filter(|r| included(&r.source)) {
            let day = calendar.entry(row.day.clone()).or_default();
            day.0 = day.0.saturating_add(row.counter.total_tokens);
            day.1 += cost_for(&row.counter, price_of(&row.model).as_ref());
        }
    }
    let hourly = query_hourly_heatmap(conn, &fmt_day(today - Duration::days(HOURLY_RETENTION_DAYS - 1)), &fmt_day(today), &included);

    let sources = SOURCE_NAMES.iter().map(|source| {
        let meta = source_meta.get(*source);
        let status = if source_totals.contains_key(*source) {
            if meta.is_some_and(|m| m.last_present_at < m.last_scan_at) { "archived" } else { "ok" }
        } else if meta.is_some_and(|m| m.status == "error") { "error" }
        else if meta.is_some_and(|m| m.last_present_at > 0 && m.last_present_at < m.last_scan_at) { "archived" }
        else if meta.is_some_and(|m| m.last_present_at > 0) { "ok" }
        else { "empty" };
        let archived_at = if status == "archived" { meta.map(|m| millis_to_rfc3339(m.last_present_at)).unwrap_or_default() } else { String::new() };
        let error = if status == "error" { meta.map(|m| m.error.clone()).unwrap_or_default() } else { String::new() };
        let mut models: Vec<AgentUsageModelRow> = model_totals.iter().filter(|((rs, _), _)| rs == source).map(|((_, model), (c, md))| {
            let p = price_of(model);
            AgentUsageModelRow {
                model: model.clone(), metrics: TokenMetrics::from_counter(c, c.cost_usd),
                priced: p.is_some() || c.reported_cost_usd > 0.0,
                prompt: p.as_ref().map(|x| x.prompt), completion: p.as_ref().map(|x| x.completion),
                cache_read: p.as_ref().map(|x| x.cache_read), cache_creation: p.as_ref().map(|x| x.cache_creation),
                days: md.len() as u64,
            }
        }).collect();
        models.sort_by(|l, r| r.total_tokens.cmp(&l.total_tokens).then_with(|| l.model.cmp(&r.model)));
        let series = source_buckets.remove(*source).map(|b| b.into_iter().map(|(k, c)| bucket_row(&k, &c, c.cost_usd)).collect()).unwrap_or_default();
        let mut st = source_totals.remove(*source).unwrap_or_default();
        st.days = source_days.get(*source).map_or(0, |d| d.len() as u64);
        AgentUsageSource { source: (*source).to_string(), status: status.to_string(), archived_at, error, totals: st, models, series }
    }).collect();

    Ok(AgentUsageReport {
        schema_version: 2, generated_at: Utc::now().to_rfc3339(), last_sync_at: read_meta(conn, "last_sync_at"),
        syncing: false, bucket: kind.to_string(), range_start: fmt_day(window.start), range_end: fmt_day(window.end),
        totals, previous, sources,
        timeline: timeline.into_iter().map(|(b, c)| bucket_row(&b, &c, c.cost_usd)).collect(),
        calendar: calendar.into_iter().map(|(date, (total_tokens, cost_usd))| AgentUsageCalendarRow { date, total_tokens, cost_usd }).collect(),
        hourly,
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod speed_tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    struct TempDir(PathBuf);
    impl Drop for TempDir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    fn temp_dir(name: &str) -> TempDir {
        let p = std::env::temp_dir().join("ecpa-agent-usage-speed-tests").join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    #[test]
    fn migrates_v2_to_v3_rescans_live_and_preserves_archived_and_dedup() {
        let root = temp_dir("v2-to-v3");
        let (home, db_path) = (root.0.join("home"), root.0.join("agent_usage.db"));
        let ts = Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap().to_rfc3339();

        // Live Claude files with cross-file shared message id
        let shared = json!({"type": "assistant", "timestamp": ts, "message": {"id": "msg-shared", "model": "claude-sonnet-4-6", "stop_reason": "end_turn", "usage": {"input_tokens": 100, "output_tokens": 250}}});
        let fork_only = json!({"type": "assistant", "timestamp": ts, "message": {"id": "msg-fork", "model": "claude-sonnet-4-6", "stop_reason": "end_turn", "usage": {"input_tokens": 50, "output_tokens": 220}}});
        let parent_path = home.join(".claude/projects/p/parent.jsonl");
        let fork_path = home.join(".claude/projects/p/fork.jsonl");
        fs::create_dir_all(parent_path.parent().unwrap()).unwrap();
        fs::write(&parent_path, format!("{shared}\n")).unwrap();
        fs::write(&fork_path, format!("{shared}\n{fork_only}\n")).unwrap();
        let (p_sz, p_mt) = file_stamp(&parent_path).unwrap();
        let (f_sz, f_mt) = file_stamp(&fork_path).unwrap();
        let p_key = file_key("claude", &parent_path);
        let f_key = file_key("claude", &fork_path);

        // Seed a schema v2 database (without the 4 speed columns)
        let raw = Connection::open(&db_path).unwrap();
        raw.execute_batch(
            "CREATE TABLE agent_usage_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
             CREATE TABLE agent_usage_sources (source TEXT PRIMARY KEY NOT NULL, last_present_at INTEGER NOT NULL DEFAULT 0, last_scan_at INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'empty', error TEXT NOT NULL DEFAULT '');
             CREATE TABLE agent_usage_files (file_key TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, scanned_at INTEGER NOT NULL, present INTEGER NOT NULL DEFAULT 1);
             CREATE TABLE agent_usage_daily (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0, reported_cost_usd REAL NOT NULL DEFAULT 0, reported_samples INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (file_key, day, model)) WITHOUT ROWID;
             CREATE TABLE agent_usage_hourly (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0, reported_cost_usd REAL NOT NULL DEFAULT 0, reported_samples INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (file_key, day, hour, model)) WITHOUT ROWID;
             CREATE TABLE agent_usage_seen_ids (source TEXT NOT NULL, msg_id TEXT NOT NULL, owner_file_key TEXT NOT NULL, PRIMARY KEY (source, msg_id)) WITHOUT ROWID;
             PRAGMA user_version = 2;",
        ).unwrap();
        raw.execute("INSERT INTO agent_usage_files VALUES (?1, 'claude', ?2, ?3, ?4, 1, 1)", params![p_key, parent_path.to_string_lossy().to_string(), p_sz, p_mt]).unwrap();
        raw.execute("INSERT INTO agent_usage_files VALUES (?1, 'claude', ?2, ?3, ?4, 1, 1)", params![f_key, fork_path.to_string_lossy().to_string(), f_sz, f_mt]).unwrap();
        // Deliberately stale token values on live rows to prove rescan runs and replaces them
        raw.execute("INSERT INTO agent_usage_daily VALUES (?1, 'claude', '2026-10-29', 'claude-sonnet-4-6', 9999, 0, 0, 0, 0, 9999, 1, 0, 0, 0)", [&p_key]).unwrap();
        raw.execute("INSERT INTO agent_usage_daily VALUES (?1, 'claude', '2026-10-29', 'claude-sonnet-4-6', 8888, 0, 0, 0, 0, 8888, 1, 0, 0, 0)", [&f_key]).unwrap();
        raw.execute("INSERT INTO agent_usage_seen_ids VALUES ('claude', 'msg-shared', ?1)", [&p_key]).unwrap();
        raw.execute("INSERT INTO agent_usage_seen_ids VALUES ('claude', 'msg-fork', ?1)", [&f_key]).unwrap();
        // Archived file absent from disk
        raw.execute("INSERT INTO agent_usage_files VALUES ('pi:deleted-session', 'pi', 'deleted-session', 100, 100, 1, 0)", []).unwrap();
        raw.execute("INSERT INTO agent_usage_daily VALUES ('pi:deleted-session', 'pi', '2026-10-20', 'gpt-5', 300, 200, 0, 0, 0, 500, 1, 0, 0, 0)", []).unwrap();
        drop(raw);

        let mut conn = open_store_at(&db_path).unwrap();
        let ver: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(ver, STORE_SCHEMA_VERSION);
        for table in ["agent_usage_daily", "agent_usage_hourly"] {
            for col in ["speed_output_tokens", "speed_generation_ms", "est_speed_output_tokens", "est_speed_duration_ms"] {
                assert!(sqlite_has_column(&conn, table, col), "missing {col} on {table}");
            }
        }
        let res = sync(&mut conn, &home, None, |_| {}).unwrap();
        assert_eq!(res.changed_files, 2);

        let rep = report(&conn, &AgentUsageQuery { range: "all".into(), ..Default::default() }).unwrap();
        let cl = rep.sources.iter().find(|s| s.source == "claude").unwrap();
        let pi = rep.sources.iter().find(|s| s.source == "pi").unwrap();
        // Live claude files re-parsed cleanly: (100+250) + (50+220) = 620, 2 samples (no drop, no double count)
        assert_eq!((cl.totals.samples, cl.totals.total_tokens), (2, 620));
        // Archived pi row untouched
        assert_eq!(pi.totals.total_tokens, 500);
    }

    #[test]
    fn report_aggregates_speed_columns_and_serializes_camel_case_with_defaults() {
        let root = temp_dir("speed-report");
        let db_path = root.0.join("agent_usage.db");
        let conn = open_store_at(&db_path).unwrap();
        let today = fmt_day(Local::now().date_naive());
        let yesterday = fmt_day(Local::now().date_naive() - Duration::days(1));

        conn.execute(
            &format!("INSERT INTO agent_usage_daily (file_key, source, day, model, {COUNTER_COLS}) VALUES ('f1', 'codex', ?1, 'gpt-5', 100, 400, 0, 0, 0, 500, 1, 0, 0, 0, 400, 2000, 0, 0)"),
            [&today],
        ).unwrap();
        conn.execute(
            &format!("INSERT INTO agent_usage_daily (file_key, source, day, model, {COUNTER_COLS}) VALUES ('f2', 'codex', ?1, 'gpt-5', 100, 600, 0, 0, 0, 700, 1, 0, 0, 0, 600, 3000, 300, 1500)"),
            [&yesterday],
        ).unwrap();
        conn.execute(
            &format!("INSERT INTO agent_usage_daily (file_key, source, day, model, {COUNTER_COLS}) VALUES ('f3', 'claude', ?1, 'claude-sonnet-4-6', 100, 500, 0, 0, 0, 600, 1, 0, 0, 0, 0, 0, 500, 5000)"),
            [&today],
        ).unwrap();

        let rep = report(&conn, &AgentUsageQuery { range: "7d".into(), ..Default::default() }).unwrap();
        // Global totals sum across all sources
        assert_eq!(
            (rep.totals.speed_output_tokens, rep.totals.speed_generation_ms, rep.totals.est_speed_output_tokens, rep.totals.est_speed_duration_ms),
            (1000, 5000, 800, 6500)
        );
        // Source totals & model rows
        let codex = rep.sources.iter().find(|s| s.source == "codex").unwrap();
        assert_eq!(
            (codex.totals.speed_output_tokens, codex.totals.speed_generation_ms, codex.totals.est_speed_output_tokens, codex.totals.est_speed_duration_ms),
            (1000, 5000, 300, 1500)
        );
        assert_eq!(
            (codex.models[0].speed_output_tokens, codex.models[0].speed_generation_ms, codex.models[0].est_speed_output_tokens, codex.models[0].est_speed_duration_ms),
            (1000, 5000, 300, 1500)
        );
        // Timeline bucket sums
        let today_bucket = rep.timeline.iter().find(|b| b.bucket == today).unwrap();
        assert_eq!(
            (today_bucket.speed_output_tokens, today_bucket.speed_generation_ms, today_bucket.est_speed_output_tokens, today_bucket.est_speed_duration_ms),
            (400, 2000, 500, 5000)
        );

        // Verify camelCase JSON contract across totals, sources[].totals, sources[].models[], timeline[]
        let val = serde_json::to_value(&rep).unwrap();
        let codex_json = val["sources"].as_array().unwrap().iter().find(|s| s["source"] == "codex").unwrap();
        for obj in [&val["totals"], &val["timeline"][0], &codex_json["totals"], &codex_json["models"][0]] {
            for key in ["speedOutputTokens", "speedGenerationMs", "estSpeedOutputTokens", "estSpeedDurationMs"] {
                assert!(obj.get(key).is_some(), "missing camelCase key `{key}` in {obj}");
            }
        }

        // Backwards compatibility: old TokenMetrics JSON without speed fields defaults to 0
        let legacy: TokenMetrics = serde_json::from_value(json!({
            "inputTokens": 10, "outputTokens": 20, "cacheCreationTokens": 0,
            "cacheReadTokens": 0, "reasoningTokens": 0, "totalTokens": 30, "costUSD": 0.1
        })).unwrap();
        assert_eq!((legacy.speed_output_tokens, legacy.speed_generation_ms, legacy.est_speed_output_tokens, legacy.est_speed_duration_ms), (0, 0, 0, 0));
    }

    #[test]
    fn concurrent_v2_to_v3_migration_is_race_free() {
        let root = temp_dir("concurrent-v2-v3");
        let db_path = root.0.join("agent_usage.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE agent_usage_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
                 CREATE TABLE agent_usage_sources (source TEXT PRIMARY KEY NOT NULL, last_present_at INTEGER NOT NULL DEFAULT 0, last_scan_at INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'empty', error TEXT NOT NULL DEFAULT '');
                 CREATE TABLE agent_usage_files (file_key TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, scanned_at INTEGER NOT NULL, present INTEGER NOT NULL DEFAULT 1);
                 CREATE TABLE agent_usage_daily (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0, reported_cost_usd REAL NOT NULL DEFAULT 0, reported_samples INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (file_key, day, model)) WITHOUT ROWID;
                 CREATE TABLE agent_usage_hourly (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0, reported_cost_usd REAL NOT NULL DEFAULT 0, reported_samples INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (file_key, day, hour, model)) WITHOUT ROWID;
                 CREATE TABLE agent_usage_seen_ids (source TEXT NOT NULL, msg_id TEXT NOT NULL, owner_file_key TEXT NOT NULL, PRIMARY KEY (source, msg_id)) WITHOUT ROWID;
                 PRAGMA user_version = 2;",
            ).unwrap();
        }
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(6));
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let path = db_path.clone();
                let b = barrier.clone();
                std::thread::spawn(move || {
                    b.wait();
                    open_store_at(&path)
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap().expect("concurrent migration should succeed");
        }
        let conn = open_store_at(&db_path).unwrap();
        let ver: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(ver, STORE_SCHEMA_VERSION);
    }
}
