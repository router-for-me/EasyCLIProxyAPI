use base64::Engine;
use chrono::Utc;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, ToSql};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub mod context;

const DEFAULT_PAGE_SIZE: usize = 50;
const MAX_PAGE_SIZE: usize = 100;
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const REPAIR_BACKUP_KEEP_COUNT: usize = 5;
const REPAIR_PROGRESS_EVENT: &str = "codex-session-repair-progress";
const SESSION_DIRS: [&str; 2] = ["sessions", "archived_sessions"];
const BUF_READ_CAP: usize = 64 * 1024;
const REFERENCE_TABLE_COLUMNS: [(&str, &str); 12] = [
    ("threads", "id"),
    ("local_thread_catalog", "thread_id"),
    ("automation_runs", "thread_id"),
    ("inbox_items", "thread_id"),
    ("sessions", "id"),
    ("messages", "session_id"),
    ("thread_dynamic_tools", "thread_id"),
    ("thread_goals", "thread_id"),
    ("thread_spawn_edges", "parent_thread_id"),
    ("thread_spawn_edges", "child_thread_id"),
    ("stage1_outputs", "thread_id"),
    ("agent_job_items", "assigned_thread_id"),
];
const THREAD_RELATED_TABLES: [(&str, &str); 4] = [
    ("thread_dynamic_tools", "thread_id"),
    ("thread_goals", "thread_id"),
    ("stage1_outputs", "thread_id"),
    ("agent_job_items", "assigned_thread_id"),
];
const SHARED_CLEANUP_TABLES: [(&str, &str); 2] = [
    ("local_thread_catalog", "thread_id"),
    ("thread_timeline_ledger", "thread_id"),
];

static CODEX_SESSION_WRITE_LOCK: Mutex<()> = Mutex::new(());
static BACKUP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

type SessionIndexCacheEntry = ((u64, u128), Arc<HashMap<String, SessionIndexMetadata>>);
static SESSION_INDEX_CACHE: LazyLock<Mutex<HashMap<PathBuf, SessionIndexCacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone)]
struct CachedDbListing {
    stamp: (u64, u32, u128, usize),
    has_session_tables: bool,
    sessions: Vec<CodexSessionSummary>,
    ids: Vec<String>,
}
static DB_LIST_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedDbListing>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListCodexSessionsRequest {
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_page_size")]
    limit: usize,
}
fn default_page_size() -> usize {
    DEFAULT_PAGE_SIZE
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionSummary {
    id: String,
    title: String,
    cwd: String,
    model_provider: String,
    archived: bool,
    updated_at_ms: Option<i64>,
    database_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionPage {
    codex_home: String,
    database_paths: Vec<String>,
    sessions: Vec<CodexSessionSummary>,
    total_count: usize,
    offset: usize,
    limit: usize,
    has_more: bool,
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeleteCodexSessionsRequest {
    session_ids: Vec<String>,
    #[serde(default)]
    skip_backup: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionDeleteResult {
    session_id: String,
    status: String,
    message: String,
    backup_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionDeleteBatchResult {
    results: Vec<CodexSessionDeleteResult>,
    deleted_count: usize,
    failed_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionRepairProgress {
    phase: String,
    percent: u8,
    processed: usize,
    total: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionRepairResult {
    target_provider: String,
    changed_rollout_files: usize,
    sqlite_rows_updated: usize,
    skipped_locked_files: Vec<String>,
    backup_path: Option<String>,
    encrypted_content_warning: Option<String>,
    warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionIndexCleanupCandidate {
    id: String,
    thread_name: String,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionIndexCleanupPreview {
    snapshot_sha256: String,
    candidates: Vec<SessionIndexCleanupCandidate>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApplySessionIndexCleanupRequest {
    snapshot_sha256: String,
    thread_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionIndexCleanupResult {
    pruned_entries: usize,
    backup_path: Option<String>,
}

#[derive(Debug)]
struct DatabaseDeletePlan {
    path: PathBuf,
    tables: Map<String, Value>,
    rollout_paths: Vec<PathBuf>,
    has_thread_row: bool,
    has_automation_rows: bool,
}

#[derive(Debug, Clone)]
struct RolloutRepair {
    path: PathBuf,
    original_mtime: Option<SystemTime>,
    thread_id: Option<String>,
    cwd: Option<String>,
    has_user_event: bool,
    providers: Vec<String>,
    encrypted_content: bool,
    changed: bool,
}

#[derive(Debug)]
struct SessionIndexPlan {
    path: PathBuf,
    original: Vec<u8>,
    original_text: String,
    snapshot_sha256: String,
    candidates: Vec<SessionIndexCleanupCandidate>,
}

#[derive(Debug, Clone)]
struct SessionIndexMetadata {
    title: String,
    updated_at_ms: Option<i64>,
}

#[inline]
fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    const W: usize = std::mem::size_of::<usize>();
    const LO: usize = usize::MAX / 0xFF;
    const HI: usize = LO << 7;
    let (splat, mut i) = (LO * (needle as usize), 0);
    while i + W <= haystack.len() {
        let xor = usize::from_ne_bytes(haystack[i..i + W].try_into().unwrap()) ^ splat;
        let mask = xor.wrapping_sub(LO) & !xor & HI;
        if mask != 0 {
            let off = if cfg!(target_endian = "little") { mask.trailing_zeros() } else { mask.leading_zeros() } as usize >> 3;
            return Some(i + off);
        }
        i += W;
    }
    haystack[i..].iter().position(|&b| b == needle).map(|p| i + p)
}

#[inline]
pub(crate) fn bytes_contains(haystack: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else { return true };
    if needle.len() > haystack.len() { return false; }
    let (end, mut i) = (haystack.len() - rest.len(), 0);
    while i < end {
        let Some(rel) = find_byte(&haystack[i..end], first) else { return false };
        let pos = i + rel;
        if &haystack[pos + 1..pos + 1 + rest.len()] == rest { return true; }
        i = pos + 1;
    }
    false
}

pub(crate) fn lock_codex_writes() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    CODEX_SESSION_WRITE_LOCK
        .lock()
        .map_err(|_| "Codex session write lock is poisoned".to_string())
}

fn mtime_nanos(meta: &fs::Metadata) -> u128 {
    meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos())
}

pub(crate) fn write_backup_metadata(dir: &Path, kind: &str, mut fields: Value) -> Result<(), String> {
    if let Some(obj) = fields.as_object_mut() {
        obj.insert("schemaVersion".to_string(), json!(1));
        obj.insert("kind".to_string(), json!(kind));
        obj.insert("createdAt".to_string(), json!(Utc::now().to_rfc3339()));
        obj.insert("managedBy".to_string(), json!("EasyCLIProxyAPI"));
    }
    write_json_atomically(&dir.join("metadata.json"), &fields)
}

pub(crate) fn invalidate_session_index_cache(path: &Path) {
    if let Ok(mut cache) = SESSION_INDEX_CACHE.lock() {
        cache.remove(path);
    }
}

pub(crate) async fn run_codex_task<T, F>(
    app: &ecpa_runtime::runtime::AppHandle,
    error_label: &str,
    task: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(PathBuf) -> Result<T, String> + Send + 'static,
{
    let user_home = app
        .path()
        .home_dir()
        .map_err(|e| format!("Failed to get user directory: {e}"))?;
    let codex_home = resolve_codex_home(&user_home);
    ecpa_runtime::runtime::async_runtime::spawn_blocking(move || task(codex_home))
        .await
        .map_err(|e| format!("{error_label}: {e}"))?
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn list_codex_sessions(
    app: ecpa_runtime::runtime::AppHandle,
    request: Option<ListCodexSessionsRequest>,
) -> Result<CodexSessionPage, String> {
    let req = request.unwrap_or(ListCodexSessionsRequest {
        offset: 0,
        limit: DEFAULT_PAGE_SIZE,
    });
    run_codex_task(&app, "Failed to read Codex session task", move |home| {
        list_codex_sessions_from_home(&home, req.offset, req.limit)
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn delete_codex_sessions(
    app: ecpa_runtime::runtime::AppHandle,
    request: DeleteCodexSessionsRequest,
) -> Result<CodexSessionDeleteBatchResult, String> {
    run_codex_task(&app, "Failed to delete Codex session task", move |home| {
        delete_codex_sessions_from_home(&home, request.session_ids, request.skip_backup)
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn repair_codex_session_metadata(
    app: ecpa_runtime::runtime::AppHandle,
    expected_provider: Option<String>,
) -> Result<CodexSessionRepairResult, String> {
    let progress_app = app.clone();
    run_codex_task(&app, "Failed to restore Codex historical session task", move |home| {
        let _guard = ecpa_runtime::AGENT_CONFIG_FILE_LOCK
            .lock()
            .map_err(|_| "Agent configuration file lock is poisoned".to_string())?;
        let target_provider = resolve_current_codex_provider(&home)?;
        if expected_provider.as_deref().is_some_and(|e| e != target_provider) {
            return Err("Codex provider changed before session synchronization. Refresh and try again".to_string());
        }
        repair_codex_session_metadata_from_home(&home, &target_provider, |progress| {
            let _ = progress_app.emit(REPAIR_PROGRESS_EVENT, progress);
        })
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn preview_codex_session_index_cleanup(
    app: ecpa_runtime::runtime::AppHandle,
) -> Result<SessionIndexCleanupPreview, String> {
    run_codex_task(&app, "Failed to preview Codex session index task", move |home| {
        preview_session_index_cleanup_from_home(&home)
    })
    .await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn apply_codex_session_index_cleanup(
    app: ecpa_runtime::runtime::AppHandle,
    request: ApplySessionIndexCleanupRequest,
) -> Result<SessionIndexCleanupResult, String> {
    run_codex_task(&app, "Failed to clean up Codex session index task", move |home| {
        apply_session_index_cleanup_from_home(&home, &request.snapshot_sha256, &request.thread_ids, true)
    })
    .await
}

fn existing_env_directory(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os(name).map(PathBuf::from)?;
    (!path.as_os_str().is_empty() && path.is_dir()).then_some(path)
}
fn resolve_codex_home(user_home: &Path) -> PathBuf {
    existing_env_directory("CODEX_HOME").unwrap_or_else(|| user_home.join(".codex"))
}
fn resolve_sqlite_home(codex_home: &Path) -> PathBuf {
    existing_env_directory("CODEX_SQLITE_HOME").unwrap_or_else(|| codex_home.to_path_buf())
}

fn open_db(path: &Path, read_write: bool) -> Result<Connection, String> {
    let flags = if read_write { OpenFlags::SQLITE_OPEN_READ_WRITE } else { OpenFlags::SQLITE_OPEN_READ_ONLY }
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)
        .map_err(|e| format!("Failed to open database {}: {e}", path.display()))?;
    conn.busy_timeout(SQLITE_BUSY_TIMEOUT)
        .map_err(|e| format!("Failed to set database timeout {}: {e}", path.display()))?;
    Ok(conn)
}
fn open_read_only(path: &Path) -> Result<Connection, String> {
    open_db(path, false)
}
fn open_read_write(path: &Path) -> Result<Connection, String> {
    open_db(path, true)
}

fn query_vec<T>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    err_ctx: &str,
    map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| format!("{err_ctx}: {e}"))?;
    let rows = stmt.query_map(params, map).map_err(|e| format!("{err_ctx}: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("{err_ctx}: {e}"))
}

fn sqlite_candidate(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ["db", "sqlite", "sqlite3"].iter().any(|c| ext.eq_ignore_ascii_case(c)))
}

fn candidate_database_paths(codex_home: &Path) -> Vec<PathBuf> {
    let sqlite_home = resolve_sqlite_home(codex_home);
    let mut candidates = Vec::new();
    if let Ok(entries) = fs::read_dir(sqlite_home.join("sqlite")) {
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_file() && sqlite_candidate(&path) {
                candidates.push(path);
            }
        }
    }
    let legacy = sqlite_home.join("state_5.sqlite");
    if legacy.is_file() && !candidates.contains(&legacy) {
        candidates.push(legacy.clone());
    }
    candidates.sort_by_key(|p| {
        (
            usize::from(p == &legacy),
            usize::from(p.file_name().and_then(OsStr::to_str) != Some("codex-dev.db")),
            p.file_name().map(OsStr::to_os_string),
        )
    });
    candidates
}

fn existing_tables(conn: &Connection) -> Result<HashSet<String>, String> {
    Ok(query_vec(
        conn,
        "SELECT name FROM sqlite_master WHERE type = 'table'",
        [],
        "Failed to read SQLite table list",
        |r| r.get::<_, String>(0),
    )?
    .into_iter()
    .collect())
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    match conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
        [table],
        |_| Ok(()),
    ) {
        Ok(()) => Ok(true),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
        Err(e) => Err(format!("Failed to read SQLite table list: {e}")),
    }
}

fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    if !table_exists(conn, table)? {
        return Ok(HashSet::new());
    }
    Ok(query_vec(
        conn,
        &format!("PRAGMA table_info(\"{}\")", table.replace('"', "\"\"")),
        [],
        &format!("Failed to read {table} table schema"),
        |r| r.get::<_, String>(1),
    )?
    .into_iter()
    .collect())
}

fn discover_database_paths(codex_home: &Path, reference_only: bool) -> (Vec<PathBuf>, Vec<String>) {
    let wanted: HashSet<&str> = if reference_only {
        REFERENCE_TABLE_COLUMNS.iter().map(|(t, _)| *t).collect()
    } else {
        ["threads", "automation_runs", "inbox_items"].into_iter().collect()
    };
    let (mut discovered, mut warnings) = (Vec::new(), Vec::new());
    for path in candidate_database_paths(codex_home) {
        let conn = match open_read_only(&path) {
            Ok(c) => c,
            Err(e) => {
                warnings.push(e);
                continue;
            }
        };
        match existing_tables(&conn) {
            Ok(tables) if wanted.iter().any(|t| tables.contains(*t)) => discovered.push(path),
            Ok(_) => {}
            Err(e) => warnings.push(format!("Failed to inspect database schema {}: {e}", path.display())),
        }
    }
    (discovered, warnings)
}

fn optional_column<'a>(columns: &HashSet<String>, column: &'a str, fallback: &'a str) -> &'a str {
    if columns.contains(column) { column } else { fallback }
}

fn normalized_millis_expression(column: &str) -> String {
    format!(
        "CASE WHEN {column} IS NULL THEN NULL WHEN ABS({column}) < 100000000000 THEN CAST({column} * 1000 AS INTEGER) ELSE CAST({column} AS INTEGER) END"
    )
}

/// Reads the SQLite rollback-journal file change counter (header bytes 24..28) alongside
/// `(file_len, mtime_ns)`. Returns `None` if a `-wal` sidecar is present or header is invalid.
fn sqlite_clean_stamp(path: &Path, fetch_limit: usize) -> Option<(u64, u32, u128, usize)> {
    let wal = PathBuf::from(format!("{}-wal", path.to_string_lossy()));
    if wal.exists() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if meta.len() < 100 {
        return None;
    }
    let mut header = [0u8; 28];
    file.read_exact(&mut header).ok()?;
    if &header[..16] != b"SQLite format 3\0" {
        return None;
    }
    let change_counter = u32::from_be_bytes([header[24], header[25], header[26], header[27]]);
    Some((meta.len(), change_counter, mtime_nanos(&meta), fetch_limit))
}

fn append_table_listing(
    conn: &Connection,
    path: &Path,
    table: &str,
    id_col: &str,
    fetch_limit: usize,
    items: Result<Vec<CodexSessionSummary>, String>,
    db_sessions: &mut Vec<CodexSessionSummary>,
    db_ids: &mut HashSet<String>,
    warnings: &mut Vec<String>,
    had_err: &mut bool,
) {
    match items {
        Ok(rows) => {
            let truncated = rows.len() >= fetch_limit;
            for item in &rows {
                let key = session_identity_key(&item.id);
                if !key.is_empty() { db_ids.insert(key); }
            }
            db_sessions.extend(rows);
            if truncated {
                if let Err(e) = collect_table_ids(conn, path, table, id_col, db_ids) {
                    warnings.push(e);
                    *had_err = true;
                }
            }
        }
        Err(e) => {
            warnings.push(e);
            *had_err = true;
        }
    }
}

fn list_codex_sessions_from_home(
    codex_home: &Path,
    offset: usize,
    requested_limit: usize,
) -> Result<CodexSessionPage, String> {
    let limit = requested_limit.clamp(1, MAX_PAGE_SIZE);
    let fetch_limit = offset.saturating_add(limit).saturating_add(1);
    let (mut database_paths, mut warnings, mut sessions) = (Vec::new(), Vec::new(), Vec::new());
    let mut total_session_ids = HashSet::new();

    for path in candidate_database_paths(codex_home) {
        let stamp = sqlite_clean_stamp(&path, fetch_limit);
        if let Some(stamp) = stamp {
            if let Ok(cache) = DB_LIST_CACHE.lock() {
                if let Some(entry) = cache.get(&path).filter(|e| e.stamp == stamp) {
                    if entry.has_session_tables {
                        database_paths.push(path);
                        sessions.extend(entry.sessions.iter().cloned());
                        total_session_ids.extend(entry.ids.iter().cloned());
                    }
                    continue;
                }
            }
        }
        let conn = match open_read_only(&path) {
            Ok(c) => c,
            Err(e) => { warnings.push(e); continue; }
        };
        let tables = match existing_tables(&conn) {
            Ok(t) => t,
            Err(e) => { warnings.push(format!("Failed to inspect database schema {}: {e}", path.display())); continue; }
        };
        let (has_threads, has_auto) = (tables.contains("threads"), tables.contains("automation_runs"));
        let has_session_tables = has_threads || has_auto || tables.contains("inbox_items");
        let (mut db_sessions, mut db_ids, mut had_err) = (Vec::new(), HashSet::new(), false);
        if has_session_tables {
            database_paths.push(path.clone());
            if has_threads {
                append_table_listing(&conn, &path, "threads", "id", fetch_limit, list_thread_rows(&conn, &path, fetch_limit), &mut db_sessions, &mut db_ids, &mut warnings, &mut had_err);
            }
            if has_auto {
                append_table_listing(&conn, &path, "automation_runs", "thread_id", fetch_limit, list_automation_rows(&conn, &path, fetch_limit), &mut db_sessions, &mut db_ids, &mut warnings, &mut had_err);
            }
            sessions.extend(db_sessions.iter().cloned());
            total_session_ids.extend(db_ids.iter().cloned());
        }
        if !had_err {
            if let Some(stamp) = stamp {
                if let Ok(mut cache) = DB_LIST_CACHE.lock() {
                    if cache.len() >= 32 { cache.clear(); }
                    cache.insert(path, CachedDbListing { stamp, has_session_tables, sessions: db_sessions, ids: db_ids.into_iter().collect() });
                }
            }
        }
    }

    let (mut rollout_sessions, rollout_warnings) = list_sessions_from_rollouts(codex_home, &total_session_ids);
    sessions.append(&mut rollout_sessions);
    warnings.extend(rollout_warnings);
    for s in &sessions {
        let id = session_identity_key(&s.id);
        if !id.is_empty() {
            total_session_ids.insert(id);
        }
    }
    let mut sessions = merge_session_summaries(sessions);
    sessions.sort_by(|l, r| {
        r.updated_at_ms
            .cmp(&l.updated_at_ms)
            .then_with(|| r.id.cmp(&l.id))
            .then_with(|| l.database_path.cmp(&r.database_path))
    });
    let has_more = sessions.len() > offset.saturating_add(limit);
    Ok(CodexSessionPage {
        codex_home: codex_home.to_string_lossy().to_string(),
        database_paths: database_paths.iter().map(|p| p.to_string_lossy().to_string()).collect(),
        sessions: sessions.into_iter().skip(offset).take(limit).collect(),
        total_count: total_session_ids.len(),
        offset,
        limit,
        has_more,
        warnings,
    })
}

fn collect_table_ids(
    conn: &Connection,
    path: &Path,
    table: &str,
    column: &str,
    ids: &mut HashSet<String>,
) -> Result<(), String> {
    if !table_columns(conn, table)?.contains(column) {
        return Ok(());
    }
    let sql = format!("SELECT \"{column}\" FROM \"{table}\" WHERE COALESCE(\"{column}\", '') <> ''");
    for raw in query_vec(conn, &sql, [], &format!("Failed to count sessions {}", path.display()), |r| {
        r.get::<_, String>(0)
    })? {
        let key = session_identity_key(&raw);
        if !key.is_empty() {
            ids.insert(key);
        }
    }
    Ok(())
}

fn merge_session_summaries(sessions: Vec<CodexSessionSummary>) -> Vec<CodexSessionSummary> {
    let mut merged = Vec::<CodexSessionSummary>::with_capacity(sessions.len());
    let mut positions = HashMap::<String, usize>::with_capacity(sessions.len());
    for session in sessions {
        let key = session_identity_key(&session.id);
        let Some(&idx) = positions.get(&key) else {
            positions.insert(key, merged.len());
            merged.push(session);
            continue;
        };
        let existing = &mut merged[idx];
        if session.updated_at_ms > existing.updated_at_ms {
            let mut next = session;
            fill_missing_session_fields(&mut next, existing);
            *existing = next;
        } else {
            fill_missing_session_fields(existing, &session);
        }
    }
    merged
}

fn fill_missing_session_fields(target: &mut CodexSessionSummary, fallback: &CodexSessionSummary) {
    if target.title.trim().is_empty() { target.title = fallback.title.clone(); }
    if target.cwd.trim().is_empty() { target.cwd = fallback.cwd.clone(); }
    if target.model_provider.trim().is_empty() { target.model_provider = fallback.model_provider.clone(); }
    if target.database_path.trim().is_empty() { target.database_path = fallback.database_path.clone(); }
    if target.updated_at_ms.is_none() { target.updated_at_ms = fallback.updated_at_ms; }
}

fn list_sessions_from_rollouts(
    codex_home: &Path,
    indexed_ids: &HashSet<String>,
) -> (Vec<CodexSessionSummary>, Vec<String>) {
    let mut warnings = Vec::new();
    let metadata = read_session_index_metadata(codex_home).unwrap_or_else(|e| {
        warnings.push(e);
        Arc::new(HashMap::new())
    });
    let paths = match collect_rollout_files(codex_home) {
        Ok(p) => p,
        Err(e) => {
            warnings.push(e);
            return (Vec::new(), warnings);
        }
    };
    let archived_root = codex_home.join("archived_sessions");
    let mut sessions = Vec::new();
    for path in paths {
        let Some(id) = rollout_thread_id_from_file_name(&path) else { continue };
        if indexed_ids.contains(&session_identity_key(&id)) {
            continue;
        }
        let normalized_id = normalize_thread_id(&id);
        let meta = metadata.get(&id).or_else(|| metadata.get(&normalized_id));
        let updated_at_ms = meta.and_then(|m| m.updated_at_ms).or_else(|| {
            fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_millis()).ok())
        });
        sessions.push(CodexSessionSummary {
            id,
            title: meta.map(|m| m.title.clone()).unwrap_or_default(),
            cwd: String::new(),
            model_provider: String::new(),
            archived: path.starts_with(&archived_root),
            updated_at_ms,
            database_path: String::new(),
        });
    }
    (sessions, warnings)
}

#[derive(Deserialize)]
struct RawIndexRecord<'a> {
    #[serde(borrow, default)]
    id: Option<&'a str>,
    #[serde(borrow, default)]
    thread_name: Option<&'a str>,
    #[serde(borrow, default)]
    updated_at: Option<&'a str>,
}

fn read_session_index_metadata(
    codex_home: &Path,
) -> Result<Arc<HashMap<String, SessionIndexMetadata>>, String> {
    let path = codex_home.join("session_index.jsonl");
    let Ok(meta) = fs::metadata(&path) else {
        return Ok(Arc::new(HashMap::new()));
    };
    if !meta.is_file() {
        return Ok(Arc::new(HashMap::new()));
    }
    let cacheable = meta.len() >= 4096;
    let stamp = (meta.len(), mtime_nanos(&meta));
    if cacheable {
        if let Ok(cache) = SESSION_INDEX_CACHE.lock() {
            if let Some((cached_stamp, data)) = cache.get(&path) {
                if *cached_stamp == stamp {
                    return Ok(Arc::clone(data));
                }
            }
        }
    }
    let file = File::open(&path).map_err(|e| format!("Failed to read session_index.jsonl: {e}"))?;
    let mut reader = BufReader::with_capacity(BUF_READ_CAP, file);
    let mut line = String::new();
    let mut metadata = HashMap::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).map_err(|e| format!("Failed to read session_index.jsonl: {e}"))? == 0 {
            break;
        }
        let Ok(rec) = serde_json::from_str::<RawIndexRecord<'_>>(&line) else { continue };
        let Some(id) = rec.id.map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let item = SessionIndexMetadata {
            title: rec.thread_name.unwrap_or_default().to_string(),
            updated_at_ms: rec.updated_at.and_then(parse_session_timestamp_millis),
        };
        let normalized = normalize_thread_id(id);
        metadata.insert(id.to_string(), item.clone());
        if !normalized.is_empty() {
            metadata.entry(normalized).or_insert(item);
        }
    }
    let arc = Arc::new(metadata);
    if cacheable {
        if let Ok(mut cache) = SESSION_INDEX_CACHE.lock() {
            if cache.len() >= 16 {
                cache.clear();
            }
            cache.insert(path, (stamp, Arc::clone(&arc)));
        }
    }
    Ok(arc)
}

fn parse_session_timestamp_millis(value: &str) -> Option<i64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(v) = value.parse::<i64>() {
        return Some(if v.abs() < 100_000_000_000 { v.saturating_mul(1_000) } else { v });
    }
    chrono::DateTime::parse_from_rfc3339(value).ok().map(|ts| ts.timestamp_millis())
}

fn pick_updated_expr(cols: &HashSet<String>, candidates: &[(&str, bool)]) -> String {
    for &(col, needs_norm) in candidates {
        if cols.contains(col) {
            return if needs_norm { normalized_millis_expression(col) } else { col.to_string() };
        }
    }
    "NULL".to_string()
}

fn list_thread_rows(conn: &Connection, path: &Path, limit: usize) -> Result<Vec<CodexSessionSummary>, String> {
    let cols = table_columns(conn, "threads")?;
    if !cols.contains("id") { return Ok(Vec::new()); }
    let title = if cols.contains("title") && cols.contains("name") {
        "COALESCE(NULLIF(title, ''), NULLIF(name, ''), '')"
    } else {
        optional_column(&cols, "title", optional_column(&cols, "name", "''"))
    };
    let updated = pick_updated_expr(&cols, &[("updated_at_ms", false), ("updated_at", true), ("created_at_ms", false), ("created_at", true)]);
    let sql = format!(
        "SELECT id, {title}, {}, {}, {}, {updated} FROM threads ORDER BY COALESCE({updated}, 0) DESC, id DESC LIMIT ?1",
        optional_column(&cols, "cwd", "''"),
        optional_column(&cols, "model_provider", "''"),
        optional_column(&cols, "archived", "0"),
    );
    let db_str = path.to_string_lossy().to_string();
    query_vec(conn, &sql, [i64::try_from(limit).unwrap_or(i64::MAX)], &format!("Failed to read session database {}", path.display()), |row| {
        Ok(CodexSessionSummary {
            id: row.get(0)?,
            title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            cwd: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            model_provider: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            archived: row.get::<_, Option<i64>>(4)?.unwrap_or_default() != 0,
            updated_at_ms: row.get(5)?,
            database_path: db_str.clone(),
        })
    })
}

fn list_automation_rows(conn: &Connection, path: &Path, limit: usize) -> Result<Vec<CodexSessionSummary>, String> {
    let cols = table_columns(conn, "automation_runs")?;
    if !cols.contains("thread_id") { return Ok(Vec::new()); }
    let updated = pick_updated_expr(&cols, &[("updated_at", true), ("created_at", true)]);
    let sql = format!(
        "SELECT thread_id, {}, {}, {}, {updated} FROM automation_runs WHERE COALESCE(thread_id, '') <> '' ORDER BY COALESCE({updated}, 0) DESC, thread_id DESC LIMIT ?1",
        optional_column(&cols, "thread_title", "''"),
        optional_column(&cols, "source_cwd", "''"),
        optional_column(&cols, "status", "''"),
    );
    let db_str = path.to_string_lossy().to_string();
    query_vec(conn, &sql, [i64::try_from(limit).unwrap_or(i64::MAX)], &format!("Failed to read automation session database {}", path.display()), |row| {
        Ok(CodexSessionSummary {
            id: row.get(0)?,
            title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            cwd: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            model_provider: String::new(),
            archived: row.get::<_, Option<String>>(3)?.unwrap_or_default().eq_ignore_ascii_case("archived"),
            updated_at_ms: row.get(4)?,
            database_path: db_str.clone(),
        })
    })
}

fn normalize_thread_id(value: &str) -> String {
    let trimmed = value.trim();
    trimmed.strip_prefix("local:").unwrap_or(trimmed).trim().to_string()
}

fn session_identity_key(value: &str) -> String {
    let normalized = normalize_thread_id(value);
    if normalized.is_empty() { value.trim().to_string() } else { normalized }
}

fn delete_codex_sessions_from_home(
    codex_home: &Path,
    session_ids: Vec<String>,
    skip_backup: bool,
) -> Result<CodexSessionDeleteBatchResult, String> {
    let _guard = lock_codex_writes()?;
    let (mut unique, mut seen) = (Vec::new(), HashSet::new());
    for value in session_ids {
        let id = normalize_thread_id(&value);
        if !id.is_empty() && seen.insert(id.clone()) {
            unique.push(id);
        }
    }
    if unique.is_empty() {
        return Err("Select at least one valid session ID".to_string());
    }
    if unique.len() > MAX_PAGE_SIZE {
        return Err(format!("You can delete up to {MAX_PAGE_SIZE} sessions at a time"));
    }
    let (database_paths, database_warnings) = discover_database_paths(codex_home, false);
    if !database_warnings.is_empty() {
        return Err(format!(
            "Unable to safely inspect all Codex session databases; deletion aborted: {}",
            database_warnings.join("；")
        ));
    }
    let results: Vec<_> = unique
        .into_iter()
        .map(|id| delete_one_session(codex_home, &database_paths, &id, skip_backup))
        .collect();
    let deleted_count = results.iter().filter(|r| matches!(r.status.as_str(), "deleted" | "partial")).count();
    let failed_count = results.len().saturating_sub(deleted_count);
    Ok(CodexSessionDeleteBatchResult { results, deleted_count, failed_count })
}

fn unique_plan_rollout_paths(plans: &[DatabaseDeletePlan]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = plans.iter().flat_map(|p| p.rollout_paths.iter().cloned()).collect();
    paths.sort();
    paths.dedup();
    paths
}

fn delete_result(session_id: &str, status: &str, message: impl Into<String>, backup_path: Option<String>) -> CodexSessionDeleteResult {
    CodexSessionDeleteResult { session_id: session_id.to_string(), status: status.to_string(), message: message.into(), backup_path }
}

fn delete_one_session(
    codex_home: &Path,
    database_paths: &[PathBuf],
    session_id: &str,
    skip_backup: bool,
) -> CodexSessionDeleteResult {
    let outcome = (|| -> Result<CodexSessionDeleteResult, String> {
        let mut plans = Vec::new();
        for path in database_paths {
            if let Some(plan) = build_database_delete_plan(path, session_id)? {
                plans.push(plan);
            }
        }
        if plans.is_empty() {
            return Ok(delete_result(session_id, "notFound", "Session not found in the local database", None));
        }
        let backup_path = (!skip_backup)
            .then(|| create_delete_backup(codex_home, session_id, &plans).map(|p| p.to_string_lossy().to_string()))
            .transpose()?;
        for (committed, plan) in plans.iter().enumerate() {
            if let Err(error) = apply_database_delete_plan(plan, session_id) {
                let status = if committed > 0 { "partial" } else { "failed" };
                return Ok(delete_result(
                    session_id, status,
                    format!("Committed {committed} database transactions; deletion failed for the remaining databases: {error}"),
                    backup_path,
                ));
            }
        }
        let mut rollout_errors = Vec::new();
        for path in unique_plan_rollout_paths(&plans) {
            if !rollout_candidate(codex_home, &path).is_file() { continue; }
            match validated_rollout_path(codex_home, &path) {
                Ok(Some(valid)) => {
                    if let Err(err) = fs::remove_file(&valid) {
                        if err.kind() != std::io::ErrorKind::NotFound {
                            rollout_errors.push(format!("{}: {err}", valid.display()));
                        }
                    }
                }
                Ok(None) => rollout_errors.push(format!("Preserved rollout outside the Codex session directory: {}", path.display())),
                Err(err) => rollout_errors.push(err),
            }
        }
        if rollout_errors.is_empty() {
            Ok(delete_result(session_id, "deleted", "Deleted local database records and rollout files", backup_path))
        } else {
            Ok(delete_result(session_id, "partial", format!("Database records were deleted, but some rollouts were not: {}", rollout_errors.join("；")), backup_path))
        }
    })();
    outcome.unwrap_or_else(|message| delete_result(session_id, "failed", message, None))
}

fn push_table_rows(
    conn: &Connection,
    tables: &mut Map<String, Value>,
    table: &str,
    col: &str,
    clause: &str,
    session_id: &str,
) -> Result<bool, String> {
    let req = if col.is_empty() { &[][..] } else { &[col][..] };
    let rows = select_rows_if_supported(conn, table, req, clause, &[&session_id])?;
    let non_empty = !rows.is_empty();
    if non_empty {
        tables.insert(table.to_string(), Value::Array(rows));
    }
    Ok(non_empty)
}

fn build_database_delete_plan(path: &Path, session_id: &str) -> Result<Option<DatabaseDeletePlan>, String> {
    let conn = open_read_only(path)?;
    let (mut tables, mut rollout_paths) = (Map::new(), Vec::new());
    let thread_rows = select_rows_if_supported(&conn, "threads", &["id"], "id = ?1", &[&session_id])?;
    let has_thread_row = !thread_rows.is_empty();
    if has_thread_row {
        for row in &thread_rows {
            if let Some(p) = row.get("rollout_path").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                rollout_paths.push(PathBuf::from(p));
            }
        }
        tables.insert("threads".to_string(), Value::Array(thread_rows));
        for (table, col) in THREAD_RELATED_TABLES {
            push_table_rows(&conn, &mut tables, table, col, &format!("{col} = ?1"), session_id)?;
        }
        if let Some(clause) = thread_spawn_edge_clause(&conn)? {
            push_table_rows(&conn, &mut tables, "thread_spawn_edges", "", clause, session_id)?;
        }
    }
    let has_auto = push_table_rows(&conn, &mut tables, "automation_runs", "thread_id", "thread_id = ?1", session_id)?
        | push_table_rows(&conn, &mut tables, "inbox_items", "thread_id", "thread_id = ?1", session_id)?;
    if !has_thread_row && !has_auto {
        return Ok(None);
    }
    for (table, col) in SHARED_CLEANUP_TABLES {
        push_table_rows(&conn, &mut tables, table, col, &format!("{col} = ?1"), session_id)?;
    }
    Ok(Some(DatabaseDeletePlan {
        path: path.to_path_buf(),
        tables,
        rollout_paths,
        has_thread_row,
        has_automation_rows: has_auto,
    }))
}

fn select_rows_if_supported(
    conn: &Connection,
    table: &str,
    required_columns: &[&str],
    where_clause: &str,
    params: &[&dyn ToSql],
) -> Result<Vec<Value>, String> {
    let cols = table_columns(conn, table)?;
    if cols.is_empty() || required_columns.iter().any(|c| !cols.contains(*c)) {
        return Ok(Vec::new());
    }
    let sql = format!("SELECT * FROM \"{}\" WHERE {where_clause}", table.replace('"', "\"\""));
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to prepare session backup query: {e}"))?;
    let col_names: Vec<String> = stmt.column_names().iter().map(|n| n.to_string()).collect();
    let rows = stmt
        .query_map(params, |row| {
            let mut map = Map::with_capacity(col_names.len());
            for (i, col) in col_names.iter().enumerate() {
                map.insert(col.clone(), sql_value_to_json(row.get_ref(i)?));
            }
            Ok(Value::Object(map))
        })
        .map_err(|e| format!("Failed to read session backup data: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("Failed to read session backup data: {e}"))
}

fn thread_spawn_edge_clause(conn: &Connection) -> Result<Option<&'static str>, String> {
    let cols = table_columns(conn, "thread_spawn_edges")?;
    Ok(match (cols.contains("parent_thread_id"), cols.contains("child_thread_id")) {
        (true, true) => Some("parent_thread_id = ?1 OR child_thread_id = ?1"),
        (true, false) => Some("parent_thread_id = ?1"),
        (false, true) => Some("child_thread_id = ?1"),
        (false, false) => None,
    })
}

fn sql_value_to_json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(v) => json!(v),
        ValueRef::Real(v) => json!(v),
        ValueRef::Text(v) => Value::String(String::from_utf8_lossy(v).to_string()),
        ValueRef::Blob(v) => json!({ "$base64": base64::engine::general_purpose::STANDARD.encode(v) }),
    }
}

fn create_operation_directory(codex_home: &Path, category: &str, label: &str) -> Result<PathBuf, String> {
    let safe_label: String = label
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    let seq = BACKUP_SEQUENCE.fetch_add(1, AtomicOrdering::Relaxed);
    let name = format!(
        "{}-{}-{seq:020}-{}",
        Utc::now().format("%Y%m%d-%H%M%S%.3f"),
        std::process::id(),
        if safe_label.is_empty() { "operation" } else { &safe_label }
    );
    let dir = codex_home.join("backups_state").join("easy-cli-proxy-api").join(category).join(name);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create session backup directory {}: {e}", dir.display()))?;
    Ok(dir)
}

fn create_delete_backup(
    codex_home: &Path,
    session_id: &str,
    plans: &[DatabaseDeletePlan],
) -> Result<PathBuf, String> {
    let dir = create_operation_directory(codex_home, "deletions", session_id)?;
    let mut sources = Vec::with_capacity(plans.len());
    for (index, plan) in plans.iter().enumerate() {
        let file_name = format!("database-{index}-rows.json");
        write_json_atomically(
            &dir.join(&file_name),
            &json!({ "databasePath": plan.path.to_string_lossy(), "tables": plan.tables }),
        )?;
        sources.push(json!({ "databasePath": plan.path.to_string_lossy(), "rowsFile": file_name }));
    }
    let rollout_dir = dir.join("rollouts");
    let mut rollout_files = Vec::new();
    for (index, path) in unique_plan_rollout_paths(plans).iter().enumerate() {
        if !rollout_candidate(codex_home, path).is_file() { continue; }
        let Some(valid) = validated_rollout_path(codex_home, path)? else {
            rollout_files.push(json!({ "originalPath": path.to_string_lossy(), "backupPath": Value::Null, "skipped": "outside Codex session directories" }));
            continue;
        };
        if !valid.is_file() { continue; }
        fs::create_dir_all(&rollout_dir).map_err(|e| format!("Failed to create rollout backup directory {}: {e}", rollout_dir.display()))?;
        let file_name = repair_backup_file_name(index, &valid);
        fs::copy(&valid, rollout_dir.join(&file_name)).map_err(|e| format!("Failed to back up rollout {}: {e}", valid.display()))?;
        rollout_files.push(json!({ "originalPath": valid.to_string_lossy(), "backupPath": format!("rollouts/{file_name}") }));
    }
    write_backup_metadata(&dir, "codex-session-deletion", json!({
        "sessionId": session_id, "codexHome": codex_home.to_string_lossy(),
        "sources": sources, "rolloutFiles": rollout_files
    }))?;
    Ok(dir)
}

fn rollout_candidate(codex_home: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() { path.to_path_buf() } else { codex_home.join(path) }
}

fn validated_rollout_path(codex_home: &Path, path: &Path) -> Result<Option<PathBuf>, String> {
    let candidate = rollout_candidate(codex_home, path);
    if !candidate.is_file() {
        return Ok(None);
    }
    let home = fs::canonicalize(codex_home)
        .map_err(|e| format!("Failed to resolve Codex home {}: {e}", codex_home.display()))?;
    let canonical = fs::canonicalize(&candidate)
        .map_err(|e| format!("Failed to resolve rollout path {}: {e}", candidate.display()))?;
    for dir in SESSION_DIRS {
        if let Ok(root) = fs::canonicalize(codex_home.join(dir)) {
            if root.starts_with(&home)
                && canonical.starts_with(&root)
                && canonical.extension().and_then(OsStr::to_str) == Some("jsonl")
            {
                return Ok(Some(canonical));
            }
        }
    }
    Ok(None)
}

fn apply_database_delete_plan(plan: &DatabaseDeletePlan, session_id: &str) -> Result<(), String> {
    let mut conn = open_read_write(&plan.path)?;
    let tx = conn
        .transaction()
        .map_err(|e| format!("Failed to begin database transaction {}: {e}", plan.path.display()))?;
    if plan.has_thread_row {
        for (table, col) in [("thread_dynamic_tools", "thread_id"), ("thread_goals", "thread_id"), ("stage1_outputs", "thread_id")] {
            delete_where_if_supported(&tx, table, &[col], &format!("{col} = ?1"), &[&session_id])?;
        }
        if let Some(clause) = thread_spawn_edge_clause(&tx)? {
            delete_where_if_supported(&tx, "thread_spawn_edges", &[], clause, &[&session_id])?;
        }
        if table_columns(&tx, "agent_job_items")?.contains("assigned_thread_id") {
            tx.execute("UPDATE agent_job_items SET assigned_thread_id = NULL WHERE assigned_thread_id = ?1", [session_id])
                .map_err(|e| format!("Failed to update agent_job_items: {e}"))?;
        }
        delete_where_if_supported(&tx, "threads", &["id"], "id = ?1", &[&session_id])?;
    }
    if plan.has_automation_rows {
        for table in ["automation_runs", "inbox_items"] {
            delete_where_if_supported(&tx, table, &["thread_id"], "thread_id = ?1", &[&session_id])?;
        }
    }
    for (table, col) in SHARED_CLEANUP_TABLES {
        delete_where_if_supported(&tx, table, &[col], &format!("{col} = ?1"), &[&session_id])?;
    }
    tx.commit()
        .map_err(|e| format!("Failed to commit database deletion {}: {e}", plan.path.display()))
}

fn delete_where_if_supported(
    conn: &Connection,
    table: &str,
    required_columns: &[&str],
    where_clause: &str,
    params: &[&dyn ToSql],
) -> Result<(), String> {
    let cols = table_columns(conn, table)?;
    if cols.is_empty() || required_columns.iter().any(|c| !cols.contains(*c)) {
        return Ok(());
    }
    conn.execute(&format!("DELETE FROM \"{}\" WHERE {where_clause}", table.replace('"', "\"\"")), params)
        .map(|_| ())
        .map_err(|e| format!("Failed to delete related records from {table}: {e}"))
}

fn write_json_atomically(path: &Path, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| format!("Failed to serialize session backup: {e}"))?;
    ecpa_runtime::write_bytes_atomically(path, &bytes)
}

fn resolve_current_codex_provider(codex_home: &Path) -> Result<String, String> {
    let path = codex_home.join("config.toml");
    if !path.is_file() {
        return Ok("openai".to_string());
    }
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read Codex configuration {}: {e}", path.display()))?;
    let doc = text.parse::<toml::Value>().map_err(|e| format!("Failed to parse Codex configuration: {e}"))?;
    Ok(doc
        .get("model_provider")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("openai")
        .to_string())
}

fn par_map<T: Sync, R: Send>(items: &[T], min_par: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism().map(|n| n.get().min(8)).unwrap_or(4);
    if items.len() < min_par || workers <= 1 { return items.iter().map(f).collect(); }
    let chunk_size = items.len().div_ceil(workers);
    std::thread::scope(|s| {
        let handles: Vec<_> = items.chunks(chunk_size).map(|c| { let f = &f; s.spawn(move || c.iter().map(f).collect::<Vec<_>>()) }).collect();
        let mut out = Vec::with_capacity(items.len());
        for h in handles { out.extend(h.join().expect("rollout worker thread panicked")); }
        out
    })
}

fn repair_backup_file_name(index: usize, path: &Path) -> String {
    format!("{index}-{}", path.file_name().and_then(OsStr::to_str).unwrap_or("rollout.jsonl"))
}

fn repair_codex_session_metadata_from_home<F>(
    codex_home: &Path,
    target_provider: &str,
    mut progress: F,
) -> Result<CodexSessionRepairResult, String>
where
    F: FnMut(CodexSessionRepairProgress),
{
    let target_provider = target_provider.trim();
    if target_provider.is_empty() { return Err("Current Codex provider cannot be empty".to_string()); }
    let _guard = lock_codex_writes()?;
    let mut emit = |phase: &str, percent: u8, processed: usize, total: usize| {
        progress(CodexSessionRepairProgress { phase: phase.to_string(), percent, processed, total });
    };
    emit("scanning", 10, 0, 0);
    let rollout_paths = collect_rollout_files(codex_home)?;
    let total = rollout_paths.len();
    let scan_results = par_map(&rollout_paths, 8, |p| process_rollout_provider(p, target_provider, false));
    let (mut repairs, mut skipped_locked_files, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
    for (idx, (path, result)) in rollout_paths.iter().zip(scan_results).enumerate() {
        match result {
            Ok(Some(repair)) => repairs.push(repair),
            Ok(None) => {}
            Err(e) if is_locked_error_message(&e) => skipped_locked_files.push(path.to_string_lossy().to_string()),
            Err(e) => warnings.push(e),
        }
        if idx % 25 == 0 || idx + 1 == total {
            emit("scanning", 10 + (((idx + 1) * 25 / total.max(1)) as u8), idx + 1, total);
        }
    }
    let projectless = load_projectless_thread_ids(codex_home)?;
    let (database_paths, db_warnings) = discover_database_paths(codex_home, false);
    warnings.extend(db_warnings);
    let (sqlite_updates_needed, count_warnings) =
        run_sqlite_repairs(&database_paths, &repairs, &projectless, target_provider, true)?;
    let sqlite_scan_incomplete = !count_warnings.is_empty();
    warnings.extend(count_warnings);
    let changed_repairs: Vec<&RolloutRepair> = repairs.iter().filter(|r| r.changed).collect();

    let backup_path = if changed_repairs.is_empty() && sqlite_updates_needed == 0 && !sqlite_scan_incomplete {
        None
    } else {
        emit("backingUp", 45, 0, changed_repairs.len());
        Some(create_repair_backup(codex_home, &database_paths, &changed_repairs, "provider-repair", target_provider)?)
    };
    emit("rewriting", 60, 0, changed_repairs.len());
    let mut written: Vec<(&RolloutRepair, PathBuf)> = Vec::new();
    let rollback_written = |written: &[(&RolloutRepair, PathBuf)]| {
        for (repair, backup_file) in written.iter().rev() {
            if let Ok(bytes) = fs::read(backup_file) {
                let _ = ecpa_runtime::write_bytes_atomically(&repair.path, &bytes);
                restore_modified_time(&repair.path, repair.original_mtime);
            }
        }
    };
    let rewrite_results = par_map(&changed_repairs, 4, |repair| {
        process_rollout_provider(&repair.path, target_provider, true).map(|_| {
            restore_modified_time(&repair.path, repair.original_mtime);
        })
    });
    let mut first_fatal = None;
    for (idx, (&repair, res)) in changed_repairs.iter().zip(rewrite_results).enumerate() {
        let backup_file = backup_path
            .as_ref()
            .map(|dir| dir.join("rollouts").join(repair_backup_file_name(idx, &repair.path)))
            .unwrap_or_default();
        match res {
            Ok(()) => written.push((repair, backup_file)),
            Err(e) if is_locked_error_message(&e) => {
                let p = repair.path.to_string_lossy().to_string();
                if !skipped_locked_files.contains(&p) {
                    skipped_locked_files.push(p);
                }
            }
            Err(e) if first_fatal.is_none() => first_fatal = Some(e),
            Err(_) => {}
        }
        emit("rewriting", 60 + (((idx + 1) * 20 / changed_repairs.len().max(1)) as u8), idx + 1, changed_repairs.len());
    }
    if let Some(e) = first_fatal {
        rollback_written(&written);
        return Err(format!("Failed to write historical session; rollback attempted: {e}"));
    }
    emit("updatingDatabase", 85, 0, database_paths.len());
    let sqlite_rows_updated = match run_sqlite_repairs(&database_paths, &repairs, &projectless, target_provider, false) {
        Ok((updated, lock_warnings)) => {
            warnings.extend(lock_warnings);
            updated
        }
        Err(e) => {
            rollback_written(&written);
            return Err(format!(
                "Failed to update session database; rollout rollback attempted and backup retained: {e}"
            ));
        }
    };
    if backup_path.is_some() {
        prune_repair_backups(codex_home)?;
    }
    let encrypted_content_warning = encrypted_content_warning(&repairs, target_provider);
    emit("complete", 100, total, total);
    Ok(CodexSessionRepairResult {
        target_provider: target_provider.to_string(),
        changed_rollout_files: written.len(),
        sqlite_rows_updated,
        skipped_locked_files,
        backup_path: backup_path.map(|p| p.to_string_lossy().to_string()),
        encrypted_content_warning,
        warnings,
    })
}

fn collect_rollout_files(codex_home: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let mut stack: Vec<PathBuf> = SESSION_DIRS.iter().map(|d| codex_home.join(d)).collect();
    while let Some(dir) = stack.pop() {
        if !dir.exists() { continue; }
        for entry in fs::read_dir(&dir).map_err(|e| format!("Failed to scan session directory {}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| format!("Failed to read session directory entry: {e}"))?;
            let ft = entry.file_type().map_err(|e| format!("Failed to read session directory entry type: {e}"))?;
            if ft.is_symlink() { continue; }
            let path = entry.path();
            if ft.is_dir() { stack.push(path); } else if ft.is_file() && path.extension().and_then(OsStr::to_str) == Some("jsonl") { files.push(path); }
        }
    }
    files.sort();
    Ok(files)
}

/// Streaming, byte-prefiltered rollout scanner & optional rewriter. When `rewrite == false`,
/// never buffers the file in memory; when `rewrite == true`, streams untouched lines verbatim.
fn process_rollout_provider(
    path: &Path,
    target_provider: &str,
    rewrite: bool,
) -> Result<Option<RolloutRepair>, String> {
    let file = File::open(path).map_err(|e| format!("Failed to read rollout {}: {e}", path.display()))?;
    let meta = file.metadata().ok();
    let original_mtime = meta.as_ref().and_then(|m| m.modified().ok());
    let mut reader = BufReader::with_capacity(BUF_READ_CAP, file);
    let mut buf = Vec::with_capacity(4096);
    let mut next = if rewrite {
        Vec::with_capacity(meta.map_or(0, |m| m.len() as usize).saturating_add(256))
    } else {
        Vec::new()
    };
    let (mut changed, mut session_meta_count, mut has_user_event, mut encrypted_content) = (false, 0usize, false, false);
    let (mut thread_id, mut cwd, mut providers) = (None, None, Vec::new());

    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).map_err(|e| format!("Failed to read rollout {}: {e}", path.display()))? == 0 {
            break;
        }
        let text = std::str::from_utf8(&buf).map_err(|e| format!("Rollout is not UTF-8 {}: {e}", path.display()))?;
        if !rewrite {
            if !has_user_event && (bytes_contains(&buf, b"\"user_message\"") || bytes_contains(&buf, b"\"user_input\"")) {
                has_user_event = true;
            }
            if !encrypted_content && bytes_contains(&buf, b"encrypted_content") {
                encrypted_content = true;
            }
        }
        if !bytes_contains(&buf, b"session_meta") && !bytes_contains(&buf, b"thread_settings_applied") {
            if rewrite {
                next.extend_from_slice(&buf);
            }
            continue;
        }
        let (body_cr, nl) = text.strip_suffix('\n').map_or((text, ""), |b| (b, "\n"));
        let (body, cr) = body_cr.strip_suffix('\r').map_or((body_cr, ""), |b| (b, "\r"));
        let mut rewritten = None;
        if let Ok(mut record) = serde_json::from_str::<Value>(body) {
            let rec_type = record.get("type").and_then(Value::as_str).unwrap_or_default();
            let mut mutate_label: Option<&str> = None;
            if rec_type == "session_meta" {
                if let Some(p) = record.get_mut("payload").and_then(Value::as_object_mut) {
                    session_meta_count += 1;
                    if thread_id.is_none() {
                        thread_id = p.get("id").and_then(Value::as_str).filter(|v| !v.trim().is_empty()).map(ToString::to_string);
                    }
                    if cwd.is_none() {
                        cwd = p.get("cwd").and_then(Value::as_str).and_then(normalize_workspace_path);
                    }
                    let cur = p.get("model_provider").and_then(Value::as_str);
                    if let Some(pr) = cur { providers.push(pr.to_string()); }
                    if cur != Some(target_provider) {
                        changed = true;
                        if rewrite {
                            p.insert("model_provider".to_string(), json!(target_provider));
                            mutate_label = Some("session_meta");
                        }
                    }
                }
            } else if rec_type == "event_msg" {
                if let Some(p) = record.get_mut("payload").and_then(Value::as_object_mut) {
                    if p.get("type").and_then(Value::as_str) == Some("thread_settings_applied") {
                        if let Some(s) = p.get_mut("thread_settings").and_then(Value::as_object_mut) {
                            if let Some(pr) = s.get("model_provider_id").and_then(Value::as_str) {
                                providers.push(pr.to_string());
                                if pr != target_provider {
                                    changed = true;
                                    if rewrite {
                                        s.insert("model_provider_id".to_string(), json!(target_provider));
                                        mutate_label = Some("thread_settings_applied");
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(label) = mutate_label {
                rewritten = Some(serde_json::to_string(&record).map_err(|e| format!("Failed to serialize {label}: {e}"))?);
            }
        }
        if rewrite {
            if let Some(out) = rewritten {
                next.extend_from_slice(out.as_bytes());
                next.extend_from_slice(cr.as_bytes());
                next.extend_from_slice(nl.as_bytes());
            } else {
                next.extend_from_slice(&buf);
            }
        }
    }
    if rewrite {
        ecpa_runtime::write_bytes_atomically(path, &next)?;
        return Ok(None);
    }
    if session_meta_count == 0 {
        return Ok(None);
    }
    Ok(Some(RolloutRepair {
        path: path.to_path_buf(),
        original_mtime,
        thread_id,
        cwd,
        has_user_event,
        providers,
        encrypted_content,
        changed,
    }))
}

fn normalize_workspace_path(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value.to_ascii_lowercase().starts_with(r"\\?\unc\") {
        return Some(format!(r"\\{}", value[8..].replace('/', r"\")));
    }
    if let Some(stripped) = value.strip_prefix(r"\\?\") {
        return Some(stripped.replace('\\', "/"));
    }
    Some(value.to_string())
}

fn is_locked_error_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "os error 32", "os error 33", "database is locked", "database is busy",
        "sharing violation", "being used by another process", "permission denied", "access is denied",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn load_projectless_thread_ids(codex_home: &Path) -> Result<HashSet<String>, String> {
    let path = codex_home.join(".codex-global-state.json");
    if !path.is_file() {
        return Ok(HashSet::new());
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("Failed to read Codex global state: {e}"))?;
    let value: Value = serde_json::from_str(&raw).map_err(|e| format!("Failed to parse Codex global state: {e}"))?;
    Ok(value
        .get("projectless-thread-ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(ToString::to_string)
        .collect())
}

fn local_catalog_scope(conn: &Connection) -> Result<Option<&'static str>, String> {
    let cols = table_columns(conn, "local_thread_catalog")?;
    if !cols.contains("model_provider") || !cols.contains("host_id") {
        return Ok(None);
    }
    Ok(Some(if table_exists(conn, "local_thread_catalog_hosts")? {
        "host_id IN (SELECT host_id FROM local_thread_catalog_hosts WHERE host_kind = 'local')"
    } else {
        "host_id = 'local'"
    }))
}

fn stmt_step(stmt: &mut rusqlite::Statement<'_>, dry_run: bool, params: impl rusqlite::Params, ctx: &str) -> Result<usize, String> {
    if dry_run {
        stmt.query_row(params, |r| r.get::<_, i64>(0)).map(|v| v as usize)
    } else {
        stmt.execute(params)
    }
    .map_err(|e| format!("Failed to {ctx}: {e}"))
}

fn sqlite_step(conn: &Connection, dry_run: bool, sql_count: &str, sql_upd: &str, params: impl rusqlite::Params, ctx: &str) -> Result<usize, String> {
    let mut stmt = conn.prepare(if dry_run { sql_count } else { sql_upd }).map_err(|e| format!("Failed to {ctx}: {e}"))?;
    stmt_step(&mut stmt, dry_run, params, ctx)
}

fn run_sqlite_repairs_on(
    conn: &Connection,
    cols: &HashSet<String>,
    catalog_scope: Option<&str>,
    user_event_ids: &HashSet<&str>,
    cwd_by_id: &HashMap<&str, &str>,
    target_provider: &str,
    dry_run: bool,
) -> Result<usize, String> {
    let mut n = 0usize;
    if cols.contains("model_provider") {
        n += sqlite_step(
            conn, dry_run,
            "SELECT COUNT(*) FROM threads WHERE COALESCE(model_provider, '') <> ?1",
            "UPDATE threads SET model_provider = ?1 WHERE COALESCE(model_provider, '') <> ?1",
            [target_provider], "update session provider",
        )?;
    }
    if cols.contains("has_user_event") && !user_event_ids.is_empty() {
        let mut stmt = conn.prepare(if dry_run {
            "SELECT COUNT(*) FROM threads WHERE id = ?1 AND COALESCE(has_user_event, 0) <> 1"
        } else {
            "UPDATE threads SET has_user_event = 1 WHERE id = ?1 AND COALESCE(has_user_event, 0) <> 1"
        }).map_err(|e| format!("Failed to prepare user-event repair: {e}"))?;
        for id in user_event_ids {
            n += stmt_step(&mut stmt, dry_run, [id], "update session user-event flag")?;
        }
    }
    if cols.contains("cwd") && !cwd_by_id.is_empty() {
        let mut stmt = conn.prepare(if dry_run {
            "SELECT COUNT(*) FROM threads WHERE id = ?2 AND COALESCE(cwd, '') <> ?1"
        } else {
            "UPDATE threads SET cwd = ?1 WHERE id = ?2 AND COALESCE(cwd, '') <> ?1"
        }).map_err(|e| format!("Failed to prepare project path repair: {e}"))?;
        for (id, cwd) in cwd_by_id {
            n += stmt_step(&mut stmt, dry_run, (cwd, id), "update session project path")?;
        }
    }
    if let Some(scope) = catalog_scope {
        n += sqlite_step(
            conn, dry_run,
            &format!("SELECT COUNT(*) FROM local_thread_catalog WHERE COALESCE(model_provider, '') <> ?1 AND {scope}"),
            &format!("UPDATE local_thread_catalog SET model_provider = ?1 WHERE COALESCE(model_provider, '') <> ?1 AND {scope}"),
            [target_provider], "update session catalog provider",
        )?;
    }
    Ok(n)
}

fn run_sqlite_repairs(
    paths: &[PathBuf],
    repairs: &[RolloutRepair],
    projectless: &HashSet<String>,
    target_provider: &str,
    dry_run: bool,
) -> Result<(usize, Vec<String>), String> {
    let user_event_ids: HashSet<&str> = repairs.iter().filter(|r| r.has_user_event).filter_map(|r| r.thread_id.as_deref()).collect();
    let cwd_by_id: HashMap<&str, &str> = repairs
        .iter()
        .filter_map(|r| Some((r.thread_id.as_deref()?, r.cwd.as_deref()?)))
        .filter(|(id, _)| !projectless.contains(*id))
        .collect();
    let (mut total, mut warnings) = (0usize, Vec::new());
    for path in paths {
        let res = (|| -> Result<usize, String> {
            let mut conn = open_db(path, !dry_run)?;
            let cols = table_columns(&conn, "threads")?;
            let scope = local_catalog_scope(&conn)?;
            if cols.is_empty() && scope.is_none() {
                return Ok(0);
            }
            if dry_run {
                return run_sqlite_repairs_on(&conn, &cols, scope, &user_event_ids, &cwd_by_id, target_provider, true);
            }
            let tx = conn.transaction().map_err(|e| format!("Failed to begin historical session restoration transaction {}: {e}", path.display()))?;
            let updated = run_sqlite_repairs_on(&tx, &cols, scope, &user_event_ids, &cwd_by_id, target_provider, false)?;
            tx.commit().map_err(|e| format!("Failed to commit historical session restoration transaction {}: {e}", path.display()))?;
            Ok(updated)
        })();
        match res {
            Ok(n) => total += n,
            Err(e) if is_locked_error_message(&e) => {
                let prefix = if dry_run { "cannot pre-count synchronization rows" } else { "skipped this synchronization" };
                warnings.push(format!("Database is in use; {prefix} {}: {e}", path.display()));
            }
            Err(e) => return Err(e),
        }
    }
    Ok((total, warnings))
}

fn create_repair_backup(
    codex_home: &Path, database_paths: &[PathBuf], repairs: &[&RolloutRepair], label: &str, target_provider: &str,
) -> Result<PathBuf, String> {
    let dir = create_operation_directory(codex_home, "session-repair", label)?;
    for name in ["config.toml", ".codex-global-state.json", ".codex-global-state.json.bak"] {
        let source = codex_home.join(name);
        if source.is_file() {
            fs::copy(&source, dir.join(name)).map_err(|e| format!("Failed to back up {name}: {e}"))?;
        }
    }
    let sqlite_home = resolve_sqlite_home(codex_home);
    let mut database_files = Vec::new();
    for db_path in database_paths {
        for suffix in ["", "-wal", "-shm"] {
            let source = if suffix.is_empty() { db_path.clone() } else { PathBuf::from(format!("{}{suffix}", db_path.to_string_lossy())) };
            if !source.is_file() { continue; }
            let relative = source.strip_prefix(&sqlite_home).unwrap_or(source.as_path()).to_path_buf();
            let target = dir.join("databases").join(&relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Failed to create database backup directory: {e}"))?;
            }
            fs::copy(&source, &target).map_err(|e| format!("Failed to back up database {}: {e}", source.display()))?;
            database_files.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
    let mut rollout_files = Vec::with_capacity(repairs.len());
    let rollouts_dir = dir.join("rollouts");
    if !repairs.is_empty() {
        fs::create_dir_all(&rollouts_dir).map_err(|e| format!("Failed to create rollout backup directory: {e}"))?;
        let jobs: Vec<_> = repairs.iter().enumerate().map(|(idx, r)| {
            let name = repair_backup_file_name(idx, &r.path);
            (r.path.clone(), rollouts_dir.join(&name), name)
        }).collect();
        for res in par_map(&jobs, 4, |(src, dst, _)| fs::copy(src, dst).map(|_| ()).map_err(|e| format!("Failed to back up rollout {}: {e}", src.display()))) {
            res?;
        }
        rollout_files.extend(jobs.into_iter().map(|(src, _, name)| json!({ "originalPath": src.to_string_lossy(), "backupPath": format!("rollouts/{name}") })));
    }
    write_backup_metadata(&dir, label, json!({
        "targetProvider": target_provider, "databaseFiles": database_files, "rolloutFiles": rollout_files
    }))?;
    Ok(dir)
}

fn restore_modified_time(path: &Path, modified: Option<SystemTime>) {
    let Some(modified) = modified else { return };
    if let Ok(file) = File::options().write(true).open(path) {
        let _ = file.set_times(fs::FileTimes::new().set_modified(modified));
    }
}

fn encrypted_content_warning(repairs: &[RolloutRepair], target_provider: &str) -> Option<String> {
    let mut providers: Vec<String> = repairs
        .iter()
        .filter(|r| r.encrypted_content)
        .flat_map(|r| r.providers.iter().cloned())
        .filter(|p| p != target_provider)
        .collect();
    providers.sort();
    providers.dedup();
    (!providers.is_empty()).then(|| {
        format!(
            "Some historical sessions contain encrypted_content from {}; metadata was synchronized to {}, but continuing or compacting these sessions may fail.",
            providers.join("、"),
            target_provider
        )
    })
}

pub(crate) fn prune_operation_backups(
    codex_home: &Path,
    category: &str,
    keep_count: usize,
    ignore_remove_errors: bool,
) -> Result<(), String> {
    let root = codex_home.join("backups_state").join("easy-cli-proxy-api").join(category);
    if !root.is_dir() {
        return Ok(());
    }
    let mut dirs: Vec<_> = fs::read_dir(&root)
        .map_err(|e| format!("Failed to read backup directory {category}: {e}"))?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|ft| ft.is_dir()))
        .collect();
    dirs.sort_by_key(|e| e.file_name());
    let remove_count = dirs.len().saturating_sub(keep_count);
    for entry in dirs.into_iter().take(remove_count) {
        let path = entry.path();
        if path.starts_with(&root) {
            if let Err(e) = fs::remove_dir_all(&path) {
                if !ignore_remove_errors {
                    return Err(format!("Failed to clean up old backup {}: {e}", path.display()));
                }
            }
        }
    }
    Ok(())
}

fn prune_repair_backups(codex_home: &Path) -> Result<(), String> {
    prune_operation_backups(codex_home, "session-repair", REPAIR_BACKUP_KEEP_COUNT, false)
}

fn preview_session_index_cleanup_from_home(codex_home: &Path) -> Result<SessionIndexCleanupPreview, String> {
    let live_ids = collect_live_thread_ids(codex_home)?;
    let Some(plan) = build_session_index_plan(&codex_home.join("session_index.jsonl"), &live_ids)? else {
        return Ok(SessionIndexCleanupPreview { snapshot_sha256: sha256_hex(&[]), candidates: Vec::new() });
    };
    Ok(SessionIndexCleanupPreview { snapshot_sha256: plan.snapshot_sha256, candidates: plan.candidates })
}

fn scan_live_ids_in_rollout(path: &Path) -> Result<Vec<String>, String> {
    let mut found: Vec<String> = rollout_thread_id_from_file_name(path).into_iter().collect();
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if is_locked_io_error(&e) => return Ok(found),
        Err(e) => return Err(format!("Failed to read rollout {}: {e}", path.display())),
    };
    let (mut reader, mut buf) = (BufReader::with_capacity(BUF_READ_CAP, file), Vec::with_capacity(4096));
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if is_locked_io_error(&e) => break,
            Err(e) => return Err(format!("Failed to read rollout {}: {e}", path.display())),
        }
        if !bytes_contains(&buf, b"session_meta") { continue; }
        let Ok(record) = serde_json::from_slice::<Value>(&buf) else { continue };
        if record.get("type").and_then(Value::as_str) == Some("session_meta") {
            if let Some(id) = record.pointer("/payload/id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                found.extend([id.to_string(), normalize_thread_id(id)]);
            }
        }
    }
    Ok(found)
}

fn collect_live_thread_ids(codex_home: &Path) -> Result<HashSet<String>, String> {
    let mut ids = HashSet::new();
    let rollouts = collect_rollout_files(codex_home)?;
    for batch in par_map(&rollouts, 8, |p| scan_live_ids_in_rollout(p)) {
        ids.extend(batch?);
    }
    let (database_paths, db_warnings) = discover_database_paths(codex_home, true);
    if !db_warnings.is_empty() {
        return Err(format!(
            "Unable to fully verify all Codex databases; invalid session record check aborted: {}",
            db_warnings.join("；")
        ));
    }
    for path in database_paths {
        let conn = open_read_only(&path)?;
        let tables = existing_tables(&conn)?;
        for (table, column) in REFERENCE_TABLE_COLUMNS {
            if !tables.contains(table) || !table_columns(&conn, table)?.contains(column) {
                continue;
            }
            let sql = format!("SELECT DISTINCT \"{column}\" FROM \"{table}\" WHERE COALESCE(\"{column}\", '') <> ''");
            for id in query_vec(&conn, &sql, [], &format!("Failed to read session reference {}", path.display()), |r| {
                r.get::<_, String>(0)
            })? {
                ids.insert(normalize_thread_id(&id));
                ids.insert(id);
            }
        }
    }
    Ok(ids)
}

fn rollout_thread_id_from_file_name(path: &Path) -> Option<String> {
    let stem = path.file_name()?.to_str()?.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    if stem.len() < 36 {
        return None;
    }
    let candidate = &stem[stem.len() - 36..];
    candidate
        .bytes()
        .enumerate()
        .all(|(i, b)| match i { 8 | 13 | 18 | 23 => b == b'-', _ => b.is_ascii_hexdigit() })
        .then(|| candidate.to_string())
}

fn build_session_index_plan(path: &Path, live_ids: &HashSet<String>) -> Result<Option<SessionIndexPlan>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let original = fs::read(path).map_err(|e| format!("Failed to read session_index.jsonl: {e}"))?;
    let original_text = String::from_utf8(original.clone()).map_err(|e| format!("session_index.jsonl is not UTF-8: {e}"))?;
    let mut seen = HashSet::new();
    let candidates = original_text
        .lines()
        .filter_map(known_session_index_candidate)
        .filter(|c| !live_ids.contains(&c.id) && !live_ids.contains(&normalize_thread_id(&c.id)))
        .filter(|c| seen.insert(c.id.clone()))
        .collect();
    Ok(Some(SessionIndexPlan {
        path: path.to_path_buf(),
        snapshot_sha256: sha256_hex(&original),
        original,
        original_text,
        candidates,
    }))
}

fn known_session_index_candidate(line: &str) -> Option<SessionIndexCleanupCandidate> {
    let record = serde_json::from_str::<Value>(line).ok()?;
    let obj = record.as_object()?;
    if obj.len() != 3 {
        return None;
    }
    let id = obj.get("id")?.as_str()?.trim();
    let thread_name = obj.get("thread_name")?.as_str()?;
    let updated_at = obj.get("updated_at")?.as_str()?;
    (!id.is_empty() && !updated_at.trim().is_empty()).then(|| SessionIndexCleanupCandidate {
        id: id.to_string(),
        thread_name: thread_name.to_string(),
        updated_at: updated_at.to_string(),
    })
}

fn apply_session_index_cleanup_from_home(
    codex_home: &Path,
    expected_snapshot: &str,
    confirmed_ids: &[String],
    require_stopped_app: bool,
) -> Result<SessionIndexCleanupResult, String> {
    let _guard = lock_codex_writes()?;
    if require_stopped_app { ensure_codex_apps_stopped()?; }
    let live_ids = collect_live_thread_ids(codex_home)?;
    let plan = build_session_index_plan(&codex_home.join("session_index.jsonl"), &live_ids)?
        .ok_or_else(|| "session_index.jsonl does not exist and cannot be cleaned".to_string())?;
    if plan.snapshot_sha256 != expected_snapshot {
        return Err("session_index.jsonl changed after preview. Preview it again".to_string());
    }
    let candidate_ids: HashSet<&str> = plan.candidates.iter().map(|c| c.id.as_str()).collect();
    let selected: HashSet<String> = confirmed_ids.iter().map(|id| id.trim()).filter(|id| !id.is_empty()).map(ToString::to_string).collect();
    if selected.iter().any(|id| !candidate_ids.contains(id.as_str())) {
        return Err("The confirmation list has expired or contains non-candidate sessions. Preview again".to_string());
    }
    if selected.is_empty() {
        return Ok(SessionIndexCleanupResult { pruned_entries: 0, backup_path: None });
    }
    let (next, removed) = filter_session_index(&plan.original_text, &selected);
    if removed == 0 {
        return Ok(SessionIndexCleanupResult { pruned_entries: 0, backup_path: None });
    }
    let backup_dir = create_operation_directory(codex_home, "session-index-cleanup", "index-cleanup")?;
    fs::write(backup_dir.join("session_index.jsonl"), &plan.original)
        .map_err(|e| format!("Failed to back up session_index.jsonl: {e}"))?;
    write_backup_metadata(&backup_dir, "session-index-cleanup", json!({
        "snapshotSha256": plan.snapshot_sha256, "removedEntries": removed
    }))?;
    if fs::read(&plan.path).map_err(|e| format!("Failed to reread session_index.jsonl before writing: {e}"))? != plan.original {
        return Err(format!("session_index.jsonl changed again before writing; new content was not overwritten, and the backup is at {}", backup_dir.display()));
    }
    if require_stopped_app { ensure_codex_apps_stopped()?; }
    let expected_after = sha256_hex(next.as_bytes());
    ecpa_runtime::write_bytes_atomically(&plan.path, next.as_bytes())?;
    invalidate_session_index_cache(&plan.path);
    let written = fs::read(&plan.path).map_err(|e| format!("Failed to verify session_index.jsonl after writing: {e}"))?;
    if sha256_hex(&written) != expected_after {
        return Err(format!("session_index.jsonl SHA-256 verification failed after writing; the original file backup is at {}", backup_dir.display()));
    }
    Ok(SessionIndexCleanupResult { pruned_entries: removed, backup_path: Some(backup_dir.to_string_lossy().to_string()) })
}

fn filter_session_index(text: &str, selected: &HashSet<String>) -> (String, usize) {
    let mut next = String::with_capacity(text.len());
    let mut removed = 0usize;
    for segment in text.split_inclusive('\n') {
        let (body_cr, nl) = segment.strip_suffix('\n').map_or((segment, ""), |b| (b, "\n"));
        let body = body_cr.strip_suffix('\r').unwrap_or(body_cr);
        if known_session_index_candidate(body).is_some_and(|c| selected.contains(&c.id)) {
            removed += 1;
        } else {
            next.push_str(body_cr);
            next.push_str(nl);
        }
    }
    (next, removed)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn is_locked_io_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied || matches!(error.raw_os_error(), Some(32 | 33))
}

fn ensure_codex_apps_stopped() -> Result<(), String> {
    let running = codex_app_process_ids()?;
    if running.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Codex App / ChatGPT is still running (process: {}). Exit it completely, then preview and clean again",
        running.iter().map(u32::to_string).collect::<Vec<_>>().join("、")
    ))
}

#[cfg(target_os = "windows")]
fn codex_app_process_ids() -> Result<Vec<u32>, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let mut ids = Vec::new();
    for name in ["ChatGPT.exe", "Codex.exe"] {
        let output = Command::new("tasklist")
            .args(["/FI", &format!("IMAGENAME eq {name}"), "/FO", "CSV", "/NH"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to check {name} process status: {e}"))?;
        if !output.status.success() {
            return Err(format!("Error checking {name} process status: {}", String::from_utf8_lossy(&output.stderr).trim()));
        }
        ids.extend(parse_windows_tasklist_process_ids(&output.stdout));
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[cfg(target_os = "windows")]
fn parse_windows_tasklist_process_ids(output: &[u8]) -> Vec<u32> {
    String::from_utf8_lossy(output)
        .lines()
        .filter_map(|line| line.trim().trim_matches('"').split("\",\"").nth(1)?.parse::<u32>().ok())
        .collect()
}

#[cfg(not(target_os = "windows"))]
fn codex_app_process_ids() -> Result<Vec<u32>, String> {
    let mut ids = Vec::new();
    for name in ["ChatGPT", "Codex"] {
        let output = Command::new("pgrep")
            .args(["-x", name])
            .output()
            .map_err(|e| format!("Failed to check {name} process status: {e}"))?;
        match output.status.code() {
            Some(0) => ids.extend(String::from_utf8_lossy(&output.stdout).lines().filter_map(|l| l.trim().parse::<u32>().ok())),
            Some(1) => {}
            _ => return Err(format!("Error checking {name} process status: {}", String::from_utf8_lossy(&output.stderr).trim())),
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[cfg(test)]
mod tests;
