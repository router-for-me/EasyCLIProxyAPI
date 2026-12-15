use crate::rollout::{
    open_rollout_reader, rollout_file_ids_from_file_name, stream_reader_lines, stream_rollout_lines,
    try_acquire_existing_writer_locks, RolloutFileIdentity,
};
use crate::{
    bytes_contains, collect_rollout_files, create_operation_directory,
    discover_database_paths, discover_thread_history_databases, in_tx, is_locked_error_message,
    is_locked_io_error, is_unusable_sqlite_error_message, lock_codex_writes, open_db, par_map,
    prune_operation_backups, resolve_sqlite_home, select_rows_if_supported, split_line_ending,
    table_columns, table_exists, write_backup_metadata, write_json_atomically,
    CodexSessionRepairProgress, CodexSessionRepairResult, REPAIR_BACKUP_KEEP_COUNT,
};
use chrono::Utc;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params_from_iter, Connection, OptionalExtension, ToSql};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use tempfile::NamedTempFile;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use toml_edit::DocumentMut;

const UTF8_BOM: char = '\u{feff}';
const PROJECTS_TABLE_PREFIX: &str = "[projects.";
const GLOBAL_STATE_FILE: &str = ".codex-global-state.json";
const PROJECTLESS_OWNER_PREFIX: &str = "electron-owner-value:projectless-thread-ids:";
const HISTORY_OFFSET_TABLES: [(&str, &str); 2] = [
    ("thread_history_projection_state", "thread_id"),
    ("thread_turns", "thread_id"),
];
const HISTORY_PROJECTION_TABLES: [(&str, &str); 4] = [
    ("thread_history_projection_state", "thread_id"),
    ("thread_turns", "thread_id"),
    ("thread_items", "thread_id"),
    ("thread_realtime_items", "thread_id"),
];

#[derive(Debug, Clone)]
pub(crate) struct RolloutRepair {
    pub(crate) path: PathBuf,
    pub(crate) identity: Option<RolloutFileIdentity>,
    pub(crate) original_mtime: Option<SystemTime>,
    pub(crate) logical_thread_id: Option<String>,
    pub(crate) physical_thread_id: Option<String>,
    pub(crate) history_base_thread_id: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) has_user_event: bool,
    pub(crate) is_subagent: bool,
    pub(crate) providers: Vec<String>,
    pub(crate) encrypted_content: bool,
    pub(crate) decoded_len: u64,
    pub(crate) changed: bool,
}

#[derive(Debug, Clone)]
struct RolloutOffsetRewrite {
    physical_thread_id: String,
    old_decoded_len: i64,
    new_decoded_len: i64,
    // Input is already ordered. Keep exact boundaries without a hash table per file.
    boundaries: Vec<(i64, i64)>,
}

impl RolloutOffsetRewrite {
    fn map_offset(&self, offset: i64) -> Option<i64> {
        let i = self.boundaries.binary_search_by_key(&offset, |&(old, _)| old).ok()?;
        Some(self.boundaries[i].1)
    }
}

#[derive(Debug, Clone)]
struct CatalogThreadRecord {
    id: String,
    display_title: String,
    source_created_at: f64,
    source_updated_at: f64,
    source_recency_at: Option<f64>,
    cwd: String,
    source_kind: String,
    source_detail: String,
    git_branch: Option<String>,
    thread_source: Option<String>,
    project_id: Option<String>,
    backfill_eligible: bool,
}

#[derive(Debug, Default)]
pub(crate) struct RepairBackupSummary {
    pub(crate) dir: PathBuf,
    backed_up_dbs: Vec<(PathBuf, PathBuf)>,
    skipped_dbs: HashSet<PathBuf>,
    backed_up_rollouts: Vec<(usize, PathBuf)>,
    skipped_locked_rollout_indices: HashSet<usize>,
    backed_up_global_state: Option<PathBuf>,
    backed_up_history_dbs: HashSet<PathBuf>,
    skipped_history_dbs: HashSet<PathBuf>,
    warnings: Vec<String>,
}

enum RolloutScanOutcome {
    Matched(RolloutRepair),
    SkippedNonUtf8(String),
    NotSessionMeta,
}

enum RolloutWriteOutcome {
    Written(Option<RolloutOffsetRewrite>),
    SkippedLocked,
}

fn decode_utf16_units(bytes: &[u8], little_endian: bool) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| {
            if little_endian {
                u16::from_le_bytes([c[0], c[1]])
            } else {
                u16::from_be_bytes([c[0], c[1]])
            }
        })
        .collect();
    String::from_utf16(&units).ok()
}

fn decode_text_file_bytes(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Ok(String::new());
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16_units(&bytes[2..], true)
            .ok_or_else(|| "file is invalid UTF-16 LE".to_string());
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16_units(&bytes[2..], false)
            .ok_or_else(|| "file is invalid UTF-16 BE".to_string());
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.strip_prefix(UTF8_BOM).unwrap_or(text).to_string()),
        Err(_) => decode_utf16_units(bytes, true)
            .map(|text| text.strip_prefix(UTF8_BOM).unwrap_or(&text).to_string())
            .ok_or_else(|| "file is neither valid UTF-8 nor UTF-16".to_string()),
    }
}

fn table_header_offsets(content: &str) -> Vec<usize> {
    let mut offset = 0usize;
    let mut headers = Vec::new();
    for line in content.split_inclusive('\n') {
        if line.trim_start().starts_with('[') {
            headers.push(offset);
        }
        offset += line.len();
    }
    headers
}

fn parse_config_toml_tolerant(content: &str) -> Result<DocumentMut, String> {
    let content = content.strip_prefix(UTF8_BOM).unwrap_or(content);
    let mut err = match content.parse::<DocumentMut>() {
        Ok(doc) => return Ok(doc),
        Err(e) => e,
    };
    let mut repaired = content.to_owned();
    for _ in 0..64 {
        let Some(offset) = err.span().map(|s| s.start) else {
            return Err(err.to_string());
        };
        let headers = table_header_offsets(&repaired);
        let Some((idx, &start)) = headers
            .iter()
            .enumerate()
            .rev()
            .find(|(_, &start)| start <= offset && repaired[..start].parse::<DocumentMut>().is_ok())
        else {
            return Err(err.to_string());
        };
        let end = headers.get(idx + 1).copied().unwrap_or(repaired.len());
        if !repaired[start..end]
            .trim_start()
            .starts_with(PROJECTS_TABLE_PREFIX)
        {
            return Err(err.to_string());
        }
        repaired.replace_range(start..end, "");
        match repaired.parse::<DocumentMut>() {
            Ok(doc) => return Ok(doc),
            Err(next) => err = next,
        }
    }
    Err(err.to_string())
}

pub(crate) fn resolve_current_codex_provider(codex_home: &Path) -> Result<String, String> {
    let path = codex_home.join("config.toml");
    if !path.is_file() {
        return Ok("openai".to_string());
    }
    let bytes = fs::read(&path)
        .map_err(|e| format!("Failed to read Codex configuration {}: {e}", path.display()))?;
    let text = decode_text_file_bytes(&bytes)
        .map_err(|e| format!("Failed to decode Codex configuration {}: {e}", path.display()))?;
    if text.trim().is_empty() {
        return Ok("openai".to_string());
    }
    let doc = parse_config_toml_tolerant(&text)
        .map_err(|e| format!("Failed to parse Codex configuration: {e}"))?;
    Ok(doc
        .get("model_provider")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("openai")
        .to_string())
}

fn is_windows_workspace_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    value.starts_with(r"\\")
        || value.starts_with("//")
        || bytes.get(1).is_some_and(|sep| *sep == b':')
}

fn trim_safe_windows_trailing_separators(value: &mut String) {
    while matches!(value.as_bytes().last(), Some(b'\\' | b'/')) {
        let bytes = value.as_bytes();
        let is_drive_root = bytes.len() == 3
            && bytes.get(1) == Some(&b':')
            && matches!(bytes.get(2), Some(b'\\' | b'/'));
        if is_drive_root {
            break;
        }
        if value.starts_with(r"\\") || value.starts_with("//") {
            let trimmed = value[2..].trim_end_matches(['\\', '/']);
            let parts = trimmed
                .split(['\\', '/'])
                .filter(|part| !part.is_empty())
                .count();
            if parts <= 2 {
                value.pop();
                continue;
            }
        }
        value.pop();
    }
}

pub(crate) fn normalize_workspace_path(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    let mut normalized = if lower.starts_with(r"\\?\unc\") {
        format!(r"\\{}", &value[8..])
    } else if lower.starts_with(r"\\?\") {
        value[4..].to_string()
    } else {
        value.to_string()
    };
    if is_windows_workspace_path(&normalized) {
        trim_safe_windows_trailing_separators(&mut normalized);
    }
    Some(normalized)
}

// New desktop versions retain a stale JSON snapshot after migrating to SQLite.
// Read the shared project keys together, never merge different owners' preferences.
fn read_sqlite_project_state(conn: &Connection) -> Result<Map<String, Value>, String> {
    let mut stmt = conn.prepare(
        "SELECT key, value FROM settings WHERE scope = 'global' AND (key IN (
            'app-server-project-id-by-legacy-project-id-by-host', 'thread-project-assignments',
            'projectless-thread-ids', 'thread-projectless-output-directories',
            'project-order', 'local-projects', 'remote-projects', 'pinned-project-ids'
        ) OR key LIKE 'electron-owner-value:projectless-thread-ids:%')",
    ).map_err(|e| format!("Cannot query Codex project settings: {e}"))?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
        .map_err(|e| format!("Cannot read Codex project settings: {e}"))?;
    let mut state = Map::new();
    for row in rows {
        let (key, raw) = row.map_err(|e| format!("Cannot read Codex project setting: {e}"))?;
        let value = serde_json::from_str(&raw).map_err(|e| format!("Invalid Codex project setting {key}: {e}"))?;
        state.insert(key, value);
    }
    Ok(state)
}

const API_SIDEBAR_SCOPE: &str = "electron-owner-atoms:signed-out";
const SIDEBAR_ORDER: &str = "unified-sidebar-project-order-v1";

// Only project references already shared by this home belong in the API sidebar.
// Never copy account-specific thread lists, remote permissions or connection settings.
fn sync_api_sidebar(conn: &Connection, state: &Map<String, Value>, dry_run: bool) -> Result<usize, String> {
    let Some(shared) = state.get("project-order").and_then(Value::as_array) else { return Ok(0) };
    let local = state.get("local-projects").and_then(Value::as_object);
    let remote: HashSet<_> = state.get("remote-projects").and_then(Value::as_array)
        .into_iter().flatten().filter_map(|r| r.get("id")?.as_str()).collect();
    let pinned: HashSet<_> = state.get("pinned-project-ids").and_then(Value::as_array)
        .into_iter().flatten().filter_map(Value::as_str).collect();
    let raw: Option<String> = conn.query_row(
        "SELECT value FROM settings WHERE scope=?1 AND key=?2",
        [API_SIDEBAR_SCOPE, SIDEBAR_ORDER], |row| row.get(0),
    ).optional().map_err(|e| format!("Cannot read API sidebar order: {e}"))?;
    let mut order: Vec<String> = serde_json::from_str(raw.as_deref().unwrap_or("[]"))
        .map_err(|e| format!("Invalid API sidebar order: {e}"))?;
    // Insert before the next shared neighbour without reordering existing entries.
    let mut before = order.len();
    let mut missing = Vec::new();
    for id in shared.iter().rev().filter_map(Value::as_str) {
        if id.is_empty() || pinned.contains(id)
            || !(local.is_some_and(|m| m.contains_key(id)) || remote.contains(id)) {
            continue;
        }
        let entry = format!("codex:project:{id}");
        if let Some(index) = order.iter().position(|item| item == &entry) {
            before = index;
        } else {
            order.insert(before, entry);
            missing.push(id);
        }
    }
    if missing.is_empty() || dry_run { return Ok(usize::from(!missing.is_empty())); }
    let mut changed = conn.execute(
        "INSERT INTO settings(scope,key,value) VALUES (?1,?2,?3)
         ON CONFLICT(scope,key) DO UPDATE SET value=excluded.value",
        (API_SIDEBAR_SCOPE, SIDEBAR_ORDER, json!(order).to_string()),
    ).map_err(|e| format!("Cannot update API sidebar order: {e}"))?;
    let assigned: HashSet<_> = state.get("thread-project-assignments").and_then(Value::as_object)
        .into_iter().flat_map(|m| m.values()).filter_map(|a| a.get("projectId")?.as_str()).collect();
    for id in missing.into_iter().filter(|id| assigned.contains(id)) {
        changed += conn.execute(
            "INSERT INTO settings(scope,key,value) VALUES (?1,?2,'true') ON CONFLICT(scope,key) DO NOTHING",
            (API_SIDEBAR_SCOPE, format!("sidebar-project-expanded-v1-codex:{id}")),
        ).map_err(|e| format!("Cannot initialize API project expansion: {e}"))?;
    }
    Ok(changed)
}

fn read_global_state_tolerant(codex_home: &Path) -> (Option<Map<String, Value>>, Vec<String>) {
    let path = codex_home.join(GLOBAL_STATE_FILE);
    if !path.is_file() {
        return (None, Vec::new());
    }
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            return (
                None,
                vec![format!(
                    "Skipped unreadable Codex global state {}: {e}",
                    path.display()
                )],
            );
        }
    };
    let text = match decode_text_file_bytes(&bytes) {
        Ok(t) => t,
        Err(e) => {
            return (
                None,
                vec![format!(
                    "Skipped undecodable Codex global state {}: {e}",
                    path.display()
                )],
            );
        }
    };
    if text.trim().is_empty() {
        return (None, Vec::new());
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => (Some(map), Vec::new()),
        Ok(_) => (
            None,
            vec![format!(
                "Skipped Codex global state {}: root JSON value is not an object",
                path.display()
            )],
        ),
        Err(e) => (
            None,
            vec![format!(
                "Skipped malformed Codex global state {}: {e}",
                path.display()
            )],
        ),
    }
}

fn collect_string_array_ids(value: Option<&Value>, out: &mut HashSet<String>) {
    for item in value.and_then(Value::as_array).into_iter().flatten() {
        if let Some(id) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.insert(id.to_string());
        }
    }
}

pub(crate) fn extract_projectless_thread_ids(state: &Map<String, Value>) -> HashSet<String> {
    let mut ids = HashSet::new();
    collect_string_array_ids(state.get("projectless-thread-ids"), &mut ids);
    for (key, value) in state {
        if key.starts_with(PROJECTLESS_OWNER_PREFIX) {
            collect_string_array_ids(Some(value), &mut ids);
        }
    }
    if let Some(map) = state
        .get("thread-projectless-output-directories")
        .and_then(Value::as_object)
    {
        for key in map.keys() {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                ids.insert(trimmed.to_string());
            }
        }
    }
    ids
}

fn normalized_workspace_paths(value: &Value) -> Vec<String> {
    let values: Vec<&str> = if let Some(arr) = value.as_array() {
        arr.iter().filter_map(Value::as_str).collect()
    } else {
        value.as_str().into_iter().collect()
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in values {
        let Some(normalized) = normalize_workspace_path(raw) else {
            continue;
        };
        let key = normalized
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if seen.insert(key) {
            out.push(normalized);
        }
    }
    out
}

fn plan_global_state_normalization(state: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut next = state.clone();
    let mut changed = false;

    for key in ["electron-saved-workspace-roots", "active-workspace-roots"] {
        let Some(value) = state.get(key) else {
            continue;
        };
        let paths = normalized_workspace_paths(value);
        let replacement = if key == "active-workspace-roots" && !value.is_array() {
            paths
                .first()
                .cloned()
                .map(Value::String)
                .unwrap_or_else(|| value.clone())
        } else {
            Value::Array(paths.into_iter().map(Value::String).collect())
        };
        if &replacement != value {
            next.insert(key.to_string(), replacement);
            changed = true;
        }
    }

    if let Some(order) = state.get("project-order").and_then(Value::as_array) {
        let mut seen = HashSet::new();
        let values: Vec<Value> = order
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|path| {
                        is_windows_workspace_path(path)
                            || path.to_ascii_lowercase().starts_with(r"\\?\")
                    })
                    .and_then(normalize_workspace_path)
                    .map(Value::String)
                    .unwrap_or_else(|| item.clone())
            })
            .filter(|item| seen.insert(item.to_string()))
            .collect();
        let replacement = Value::Array(values);
        if state.get("project-order") != Some(&replacement) {
            next.insert("project-order".to_string(), replacement);
            changed = true;
        }
    }

    if let Some(labels) = state
        .get("electron-workspace-root-labels")
        .and_then(Value::as_object)
    {
        let mut updated = Map::new();
        for (path, label) in labels {
            updated.insert(
                normalize_workspace_path(path).unwrap_or_else(|| path.clone()),
                label.clone(),
            );
        }
        let replacement = Value::Object(updated);
        if state.get("electron-workspace-root-labels") != Some(&replacement) {
            next.insert("electron-workspace-root-labels".to_string(), replacement);
            changed = true;
        }
    }

    if let Some(prefs) = state
        .get("open-in-target-preferences")
        .and_then(Value::as_object)
    {
        if let Some(per_path) = prefs.get("perPath").and_then(Value::as_object) {
            let mut next_per_path = Map::new();
            for (path, pref) in per_path {
                next_per_path.insert(
                    normalize_workspace_path(path).unwrap_or_else(|| path.clone()),
                    pref.clone(),
                );
            }
            let mut next_prefs = prefs.clone();
            next_prefs.insert("perPath".to_string(), Value::Object(next_per_path));
            let replacement = Value::Object(next_prefs);
            if state.get("open-in-target-preferences") != Some(&replacement) {
                next.insert("open-in-target-preferences".to_string(), replacement);
                changed = true;
            }
        }
    }

    changed.then_some(next)
}

fn source_text_marks_non_root(source: &str) -> bool {
    let lower = source.trim().to_ascii_lowercase();
    !lower.is_empty()
        && (lower.contains("subagent")
            || lower.contains("thread_spawn")
            || lower.contains("memory_consolidation")
            || lower.contains("internal"))
}

fn source_value_marks_non_root(value: &Value) -> bool {
    match value {
        Value::String(s) => source_text_marks_non_root(s),
        Value::Object(map) => map.iter().any(|(k, v)| {
            source_text_marks_non_root(k) || source_value_marks_non_root(v)
        }),
        Value::Array(items) => items.iter().any(source_value_marks_non_root),
        _ => false,
    }
}

fn thread_source_marks_non_root(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| {
        v.eq_ignore_ascii_case("subagent")
            || v.eq_ignore_ascii_case("memory_consolidation")
            || v.eq_ignore_ascii_case("ambient_suggestions")
    })
}

fn scan_rollout_provider(path: &Path, target_provider: &str) -> Result<RolloutScanOutcome, String> {
    let err_ctx = format!("Failed to read rollout {}", path.display());
    let meta = fs::metadata(path).map_err(|e| format!("{err_ctx}: {e}"))?;
    let identity = Some(RolloutFileIdentity::from_metadata(&meta));
    let original_mtime = meta.modified().ok();
    let filename_ids = rollout_file_ids_from_file_name(path);

    let mut changed = false;
    let mut session_meta_count = 0usize;
    let mut has_user_event = false;
    let mut encrypted_content = false;
    let mut is_subagent = false;
    let mut meta_thread_id: Option<String> = None;
    let mut history_base_thread_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut providers = Vec::new();
    let mut non_utf8 = false;

    let (_, decoded_len) = stream_rollout_lines(path, &err_ctx, |buf| {
        if non_utf8 {
            return Ok(());
        }
        let Ok(text) = std::str::from_utf8(buf) else {
            non_utf8 = true;
            return Ok(());
        };
        if !has_user_event
            && (bytes_contains(buf, b"\"user_message\"") || bytes_contains(buf, b"\"user_input\""))
        {
            has_user_event = true;
        }
        if !encrypted_content && bytes_contains(buf, b"encrypted_content") {
            encrypted_content = true;
        }
        if !bytes_contains(buf, b"session_meta") && !bytes_contains(buf, b"thread_settings_applied")
        {
            return Ok(());
        }
        let (body, _) = split_line_ending(text);
        if let Ok(record) = serde_json::from_str::<Value>(body.trim_start_matches('\u{feff}')) {
            let rec_type = record.get("type").and_then(Value::as_str).unwrap_or_default();
            if let Some(p) = record.get("payload").and_then(Value::as_object) {
                let mut check_provider = |map: &Map<String, Value>, key: &str, allow_missing: bool| {
                    let cur = map.get(key).and_then(Value::as_str);
                    if let Some(pr) = cur {
                        providers.push(pr.to_string());
                    }
                    if (allow_missing || map.contains_key(key)) && cur != Some(target_provider) {
                        changed = true;
                    }
                };
                match rec_type {
                    "session_meta" => {
                        session_meta_count += 1;
                        if meta_thread_id.is_none() {
                            meta_thread_id = p
                                .get("id")
                                .and_then(Value::as_str)
                                .filter(|v| !v.trim().is_empty())
                                .map(ToString::to_string);
                        }
                        if cwd.is_none() {
                            cwd = p
                                .get("cwd")
                                .and_then(Value::as_str)
                                .and_then(normalize_workspace_path);
                        }
                        if !is_subagent {
                            if let Some(source) = p.get("source") {
                                is_subagent = source_value_marks_non_root(source);
                            }
                        }
                        if history_base_thread_id.is_none() {
                            history_base_thread_id = p
                                .get("history_base")
                                .and_then(|hb| hb.get("thread_id"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|v| !v.is_empty())
                                .map(ToString::to_string);
                        }
                        check_provider(p, "model_provider", true);
                    }
                    "event_msg"
                        if p.get("type").and_then(Value::as_str)
                            == Some("thread_settings_applied") =>
                    {
                        if let Some(s) = p.get("thread_settings").and_then(Value::as_object) {
                            check_provider(s, "model_provider_id", false);
                        }
                    }
                    _ => {}
                }
            } else if rec_type == "session_meta" {
                return Err(format!("Invalid session metadata in {}", path.display()));
            }
        } else {
            return Err(format!("Unreadable session metadata in {}", path.display()));
        }
        Ok(())
    })?;

    if non_utf8 {
        return Ok(RolloutScanOutcome::SkippedNonUtf8(format!(
            "Skipped non-UTF-8 rollout {}",
            path.display()
        )));
    }
    if session_meta_count == 0 {
        return Ok(RolloutScanOutcome::NotSessionMeta);
    }

    let logical_thread_id = meta_thread_id
        .clone()
        .or_else(|| filename_ids.as_ref().map(|(l, _)| l.clone()));
    let physical_thread_id = filename_ids
        .as_ref()
        .map(|(_, p)| p.clone())
        .or(meta_thread_id);

    Ok(RolloutScanOutcome::Matched(RolloutRepair {
        path: path.to_path_buf(),
        identity,
        original_mtime,
        logical_thread_id,
        physical_thread_id,
        history_base_thread_id,
        cwd,
        has_user_event,
        is_subagent,
        providers,
        encrypted_content,
        decoded_len,
        changed,
    }))
}

fn rollout_tempfile(path: &Path) -> io::Result<NamedTempFile> {
    NamedTempFile::new_in(path.parent().ok_or_else(|| io::Error::other("Missing rollout directory"))?)
}

fn restore_rollout_backup(repair: &RolloutRepair, backup: &Path) -> io::Result<()> {
    let mut temp = rollout_tempfile(&repair.path)?;
    io::copy(&mut File::open(backup)?, &mut temp)?;
    temp.as_file().sync_all()?;
    ecpa_runtime::replace_file_atomically(&temp.into_temp_path(), &repair.path)?;
    restore_modified_time(&repair.path, repair.original_mtime);
    Ok(())
}

fn rewrite_rollout_provider(
    codex_home: &Path,
    repair: &RolloutRepair,
    target_provider: &str,
    has_history_db: bool,
) -> Result<RolloutWriteOutcome, String> {
    if let Some(expected) = repair.identity {
        match expected.matches_path(&repair.path) {
            Ok(true) => {}
            Ok(false) => return Ok(RolloutWriteOutcome::SkippedLocked),
            Err(e) if is_locked_io_error(&e) => return Ok(RolloutWriteOutcome::SkippedLocked),
            Err(e) => {
                return Err(format!(
                    "Failed to verify rollout {} before writing: {e}",
                    repair.path.display()
                ))
            }
        }
    }

    let mut lock_ids = Vec::new();
    if let Some(id) = repair.logical_thread_id.as_deref() {
        lock_ids.push(id);
    }
    if let Some(id) = repair.physical_thread_id.as_deref() {
        if !lock_ids.contains(&id) {
            lock_ids.push(id);
        }
    }
    let Some(_writer_locks) = try_acquire_existing_writer_locks(codex_home, &lock_ids)? else {
        return Ok(RolloutWriteOutcome::SkippedLocked);
    };

    let err_ctx = format!("Failed to read rollout {}", repair.path.display());
    let write_error = |e: io::Error| format!("Failed to write rollout {}: {e}", repair.path.display());
    let (reader, compressed) = open_rollout_reader(&repair.path).map_err(|e| format!("{err_ctx}: {e}"))?;
    let mut temp = rollout_tempfile(&repair.path).map_err(write_error)?;
    let mut output = BufWriter::with_capacity(256 * 1024, temp.as_file_mut());
    let mut encoder = None;
    let writer: &mut dyn Write = if compressed {
        encoder.insert(zstd::stream::Encoder::new(&mut output, 3).map_err(write_error)?)
    } else {
        &mut output
    };
    let track_offsets = has_history_db && repair.physical_thread_id.is_some();
    let mut old_offset = 0i64;
    let mut new_offset = 0i64;
    let mut boundaries = Vec::new();
    let mut mutated_any = false;

    stream_reader_lines(reader, &err_ctx, |buf| {
        let text = std::str::from_utf8(buf)
            .map_err(|e| format!("Rollout is not UTF-8 {}: {e}", repair.path.display()))?;
        if track_offsets { boundaries.push((old_offset, new_offset)); }

        let mut rewritten = None;
        if bytes_contains(buf, b"session_meta") || bytes_contains(buf, b"thread_settings_applied") {
            let (body, ending) = split_line_ending(text);
            let json_body = body.trim_start_matches('\u{feff}');
            if let Ok(mut record) = serde_json::from_str::<Value>(json_body) {
                let rec_type = record
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let mut mutate_label = None;
                if let Some(p) = record.get_mut("payload").and_then(Value::as_object_mut) {
                    let mut apply = |map: &mut Map<String, Value>,
                                     key: &str,
                                     label: &'static str,
                                     allow_missing: bool| {
                        let cur = map.get(key).and_then(Value::as_str);
                        if (allow_missing || map.contains_key(key)) && cur != Some(target_provider) {
                            map.insert(key.to_string(), json!(target_provider));
                            mutate_label = Some(label);
                        }
                    };
                    match rec_type.as_str() {
                        "session_meta" => apply(p, "model_provider", "session_meta", true),
                        "event_msg"
                            if p.get("type").and_then(Value::as_str)
                                == Some("thread_settings_applied") =>
                        {
                            if let Some(s) =
                                p.get_mut("thread_settings").and_then(Value::as_object_mut)
                            {
                                apply(s, "model_provider_id", "thread_settings_applied", false);
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(label) = mutate_label {
                    let serialized = serde_json::to_string(&record)
                        .map_err(|e| format!("Failed to serialize {label}: {e}"))?;
                    let prefix = &body[..body.len() - json_body.len()];
                    rewritten = Some((format!("{prefix}{serialized}"), ending.to_string()));
                    mutated_any = true;
                }
            }
        }

        let written_len = if let Some((out, ending)) = rewritten {
            writer.write_all(out.as_bytes()).map_err(write_error)?;
            writer.write_all(ending.as_bytes()).map_err(write_error)?;
            out.len() + ending.len()
        } else {
            writer.write_all(buf).map_err(write_error)?;
            buf.len()
        };

        old_offset += buf.len() as i64;
        new_offset += written_len as i64;
        Ok(())
    })?;
    if track_offsets { boundaries.push((old_offset, new_offset)); }

    if !mutated_any {
        return Ok(RolloutWriteOutcome::SkippedLocked);
    }

    if let Some(encoder) = encoder { encoder.finish().map_err(write_error)?; }
    output.flush().map_err(write_error)?;
    drop(output);
    temp.as_file().sync_all().map_err(write_error)?;

    // Read back the finalized stream before publishing it or updating any SQLite index.
    match scan_rollout_provider(temp.path(), target_provider)? {
        RolloutScanOutcome::Matched(check) if !check.changed
            && check.decoded_len == new_offset as u64
            && check.providers.iter().all(|p| p == target_provider) => {}
        _ => return Err(format!("Provider verification failed for {}", repair.path.display())),
    }

    // Re-check file identity right before atomic replace so concurrent appends are never lost.
    if let Some(expected) = repair.identity {
        match expected.matches_path(&repair.path) {
            Ok(true) => {}
            Ok(false) => return Ok(RolloutWriteOutcome::SkippedLocked),
            Err(e) if is_locked_io_error(&e) => return Ok(RolloutWriteOutcome::SkippedLocked),
            Err(e) => {
                return Err(format!(
                    "Failed to re-verify rollout {} before replacing: {e}",
                    repair.path.display()
                ))
            }
        }
    }

    ecpa_runtime::replace_file_atomically(&temp.into_temp_path(), &repair.path).map_err(write_error)?;
    restore_modified_time(&repair.path, repair.original_mtime);

    let offset_rewrite = repair
        .physical_thread_id
        .as_ref()
        .filter(|_| track_offsets)
        .map(|physical_thread_id| RolloutOffsetRewrite {
            physical_thread_id: physical_thread_id.clone(),
            old_decoded_len: old_offset,
            new_decoded_len: new_offset,
            boundaries,
        });
    Ok(RolloutWriteOutcome::Written(offset_rewrite))
}

fn sqlite_text_expr(columns: &HashSet<String>, column: &str, fallback: &str) -> String {
    if columns.contains(column) {
        format!("COALESCE({column}, {fallback})")
    } else {
        fallback.to_string()
    }
}

fn sqlite_time_expr(
    columns: &HashSet<String>,
    seconds_column: &str,
    millis_column: &str,
) -> String {
    if columns.contains(millis_column) {
        format!("COALESCE({millis_column} / 1000.0, 0)")
    } else if columns.contains(seconds_column) {
        format!(
            "CASE WHEN COALESCE({seconds_column}, 0) > 9999999999 THEN {seconds_column} / 1000.0 ELSE COALESCE({seconds_column}, 0) END"
        )
    } else {
        "0".to_string()
    }
}

fn collect_non_root_and_attached_thread_ids(
    paths: &[PathBuf],
    rollout_subagents: &HashSet<String>,
) -> (HashSet<String>, HashSet<String>, Vec<String>) {
    let mut ids = rollout_subagents.clone();
    let mut attached_ids = HashSet::new();
    let mut explicit_user_ids = HashSet::new();
    let mut warnings = Vec::new();

    for path in paths {
        let conn = match open_db(path, false) {
            Ok(c) => c,
            Err(e) if is_locked_error_message(&e) || is_unusable_sqlite_error_message(&e) => {
                warnings.push(format!("Skipped inspecting {}: {e}", path.display()));
                continue;
            }
            Err(e) => {
                warnings.push(e);
                continue;
            }
        };
        for (table, column) in [
            ("thread_spawn_edges", "child_thread_id"),
            ("agent_job_items", "assigned_thread_id"),
        ] {
            if let Ok(cols) = table_columns(&conn, table) {
                if cols.contains(column) {
                    let sql = format!(
                        "SELECT DISTINCT {column} FROM {table} WHERE COALESCE({column}, '') <> ''"
                    );
                    if let Ok(mut stmt) = conn.prepare(&sql) {
                        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                            for id in rows.flatten() {
                                ids.insert(id);
                            }
                        }
                    }
                }
            }
        }
        for (table, id_col, source_col) in [
            ("threads", "id", "source"),
            ("local_thread_catalog", "thread_id", "source_kind"),
        ] {
            let Ok(cols) = table_columns(&conn, table) else {
                continue;
            };
            if !cols.contains(id_col) {
                continue;
            }
            if table == "threads" && cols.contains("attached_thread_parent_id") {
                let sql = "SELECT id FROM threads WHERE COALESCE(attached_thread_parent_id, '') <> ''";
                if let Ok(mut stmt) = conn.prepare(sql) {
                    if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                        attached_ids.extend(rows.flatten());
                    }
                }
            }
            let src = sqlite_text_expr(&cols, source_col, "''");
            let tsrc = sqlite_text_expr(&cols, "thread_source", "NULL");
            let sql = format!(
                "SELECT {id_col}, {src}, {tsrc} FROM {table} WHERE COALESCE({id_col}, '') <> ''"
            );
            let Ok(mut stmt) = conn.prepare(&sql) else {
                continue;
            };
            let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1).unwrap_or_default(),
                    r.get::<_, Option<String>>(2).unwrap_or(None),
                ))
            }) else {
                continue;
            };
            for (tid, source, thread_source) in rows.flatten() {
                if thread_source
                    .as_deref()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("user"))
                {
                    explicit_user_ids.insert(tid);
                } else if thread_source_marks_non_root(thread_source.as_deref())
                    || source_text_marks_non_root(&source)
                    || serde_json::from_str::<Value>(&source)
                        .is_ok_and(|v| source_value_marks_non_root(&v))
                {
                    ids.insert(tid);
                }
            }
        }
    }

    ids.retain(|tid| !explicit_user_ids.contains(tid));
    (ids, attached_ids, warnings)
}

// Legacy sidebar IDs are not app-server project IDs. Only trust explicit
// assignments with a migration entry for this home, never a cwd match.
fn local_project_assignments(
    home: &Path,
    state: Option<&Map<String, Value>>,
    projectless: &HashSet<String>,
) -> HashMap<String, String> {
    let Some(state) = state else { return HashMap::new() };
    let home = normalize_workspace_path(&home.to_string_lossy());
    let mappings = state.get("app-server-project-id-by-legacy-project-id-by-host")
        .and_then(Value::as_object)
        .and_then(|hosts| hosts.iter().find_map(|(host, ids)| {
            let path = normalize_workspace_path(host.strip_prefix("local:")?)?;
            let home = home.as_deref()?;
            (path == home || (cfg!(windows) && path.eq_ignore_ascii_case(home)))
                .then(|| ids.as_object()).flatten()
        }));
    let Some(mappings) = mappings else { return HashMap::new() };
    state.get("thread-project-assignments").and_then(Value::as_object)
        .into_iter().flatten().filter_map(|(id, assignment)| {
            if projectless.contains(id) || assignment.get("projectKind")?.as_str()? != "local" {
                return None;
            }
            let project = mappings.get(assignment.get("projectId")?.as_str()?)?.as_str()?;
            (!project.is_empty()).then(|| (id.clone(), project.to_string()))
        }).collect()
}

fn collect_catalog_thread_records(
    paths: &[PathBuf],
    assignments: &HashMap<String, String>,
    non_root_ids: &mut HashSet<String>,
    attached_ids: &HashSet<String>,
) -> HashMap<String, CatalogThreadRecord> {
    let mut records: HashMap<String, CatalogThreadRecord> = HashMap::new();
    for path in paths {
        let Ok(conn) = open_db(path, false) else {
            continue;
        };
        let Ok(cols) = table_columns(&conn, "threads") else {
            continue;
        };
        if !cols.contains("id") {
            continue;
        }
        let title = if cols.contains("title") && cols.contains("first_user_message") {
            "COALESCE(NULLIF(title, ''), NULLIF(first_user_message, ''), '')"
        } else if cols.contains("title") {
            "COALESCE(title, '')"
        } else if cols.contains("first_user_message") {
            "COALESCE(first_user_message, '')"
        } else {
            "''"
        };
        let created = sqlite_time_expr(&cols, "created_at", "created_at_ms");
        let updated = sqlite_time_expr(&cols, "updated_at", "updated_at_ms");
        let recency = sqlite_time_expr(&cols, "recency_at", "recency_at_ms");
        let cwd = sqlite_text_expr(&cols, "cwd", "''");
        let source = sqlite_text_expr(&cols, "source", "''");
        let git_branch = sqlite_text_expr(&cols, "git_branch", "NULL");
        let thread_source = sqlite_text_expr(&cols, "thread_source", "NULL");
        let project_id = sqlite_text_expr(&cols, "project_id", "NULL");
        let projects = if cols.contains("project_id") && !assignments.is_empty() {
            conn.prepare("SELECT id FROM projects").and_then(|mut stmt| {
                stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()
            }).unwrap_or_default()
        } else {
            HashSet::new()
        };
        let archived = if cols.contains("archived") {
            "COALESCE(archived, 0)"
        } else {
            "0"
        };
        let sql = format!(
            "SELECT id, {title}, {created}, {updated}, {cwd}, {source}, {git_branch}, {thread_source}, {project_id}, NULLIF({recency}, 0), {archived} FROM threads WHERE COALESCE(id, '') <> ''"
        );
        let Ok(mut stmt) = conn.prepare(&sql) else {
            continue;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            let raw_cwd = row.get::<_, String>(4).unwrap_or_default();
            let norm_cwd = normalize_workspace_path(&raw_cwd).unwrap_or(raw_cwd);
            let source_val = row.get::<_, String>(5).unwrap_or_default();
            let is_archived = row.get::<_, i64>(10).unwrap_or(0) != 0;
            let is_headless_exec = source_val.trim().eq_ignore_ascii_case("exec");
            Ok(CatalogThreadRecord {
                id: row.get(0)?,
                display_title: row.get::<_, String>(1).unwrap_or_default(),
                source_created_at: row.get::<_, f64>(2).unwrap_or_default(),
                source_updated_at: row.get::<_, f64>(3).unwrap_or_default(),
                cwd: norm_cwd,
                source_kind: source_val.clone(),
                source_detail: source_val,
                git_branch: row.get::<_, Option<String>>(6).unwrap_or(None),
                thread_source: row.get::<_, Option<String>>(7).unwrap_or(None),
                project_id: row.get::<_, Option<String>>(8).unwrap_or(None),
                source_recency_at: row.get::<_, Option<f64>>(9).unwrap_or(None),
                backfill_eligible: !is_archived && !is_headless_exec,
            })
        }) else {
            continue;
        };
        for mut record in rows.flatten() {
            // Side chats are user conversations, but are not independent sidebar roots.
            // Keep this separate from non_root_ids so provider synchronization still applies.
            if attached_ids.contains(&record.id) {
                continue;
            }
            let explicit_user = record
                .thread_source
                .as_deref()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("user"));
            if explicit_user {
                non_root_ids.remove(&record.id);
            }
            if !explicit_user
                && (non_root_ids.contains(&record.id)
                    || thread_source_marks_non_root(record.thread_source.as_deref())
                    || source_text_marks_non_root(&record.source_kind)
                    || serde_json::from_str::<Value>(&record.source_kind)
                        .is_ok_and(|v| source_value_marks_non_root(&v)))
            {
                non_root_ids.insert(record.id.clone());
                continue;
            }
            if record.backfill_eligible && record.project_id.as_deref().unwrap_or_default().is_empty() {
                record.project_id = assignments.get(&record.id).filter(|id| projects.contains(*id)).cloned();
            }
            match records.entry(record.id.clone()) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    let cur = entry.get_mut();
                    let recency = [cur.source_recency_at, record.source_recency_at]
                        .into_iter()
                        .flatten()
                        .reduce(f64::max);
                    if record.source_updated_at > cur.source_updated_at {
                        record.source_recency_at = recency;
                        *cur = record;
                    } else {
                        cur.source_recency_at = recency;
                    }
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(record);
                }
            }
        }
    }
    for id in non_root_ids.iter() {
        records.remove(id);
    }
    records
}

fn local_catalog_host_ids(conn: &Connection) -> Result<Vec<String>, String> {
    let cols = table_columns(conn, "local_thread_catalog_hosts")?;
    if !cols.contains("host_id") {
        return Ok(vec!["local".to_string()]);
    }
    let sql = if cols.contains("host_kind") {
        "SELECT host_id FROM local_thread_catalog_hosts WHERE LOWER(COALESCE(host_kind, '')) = 'local' ORDER BY host_id"
    } else {
        "SELECT host_id FROM local_thread_catalog_hosts WHERE host_id = 'local' ORDER BY host_id"
    };
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("Failed to read local catalog hosts: {e}"))?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| format!("Failed to query local catalog hosts: {e}"))?;
    let mut hosts = Vec::new();
    for row in rows {
        let host = row.map_err(|e| format!("Failed to decode local catalog host: {e}"))?;
        if !host.trim().is_empty() {
            hosts.push(host);
        }
    }
    Ok(hosts)
}

// Read-only index verification after an explicitly requested sync.
pub(crate) fn provider_mismatch_count(
    home: &Path, provider: &str, subagents: &HashSet<String>,
) -> Result<usize, String> {
    let (paths, mut warnings) = discover_database_paths(home, false);
    let (excluded, _, errors) = collect_non_root_and_attached_thread_ids(&paths, subagents);
    warnings.extend(errors);
    if !warnings.is_empty() { return Err(warnings.join("\n")); }
    let mut count = 0;
    for path in paths {
        let db = open_db(&path, false)?;
        for (table, key) in [("threads", "id"), ("local_thread_catalog", "thread_id")] {
            let cols = table_columns(&db, table)?;
            if !cols.contains("model_provider") { continue; }
            let id = sqlite_text_expr(&cols, key, "''");
            let mut sql = format!("SELECT {id} FROM {table} WHERE COALESCE(model_provider, '') <> ?1");
            let hosts = if table == "local_thread_catalog" {
                if !cols.contains("host_id") { continue; }
                sql.push_str(" AND host_id = ?2");
                local_catalog_host_ids(&db)?.into_iter().map(Some).collect()
            } else {
                vec![None]
            };
            let mut stmt = db.prepare(&sql).map_err(|e| e.to_string())?;
            for host in hosts {
                let params = std::iter::once(provider).chain(host.as_deref());
                let mut rows = stmt.query(params_from_iter(params)).map_err(|e| e.to_string())?;
                while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                    let id: String = row.get(0).map_err(|e| e.to_string())?;
                    if !excluded.contains(&id) { count += 1; }
                }
            }
        }
    }
    Ok(count)
}

fn repair_sql(dry_run: bool, table: &str, set: &str, cond: &str) -> String {
    if dry_run {
        format!("SELECT COUNT(*) FROM {table} WHERE {cond}")
    } else {
        format!("UPDATE {table} SET {set} WHERE {cond}")
    }
}

fn stmt_step(
    stmt: &mut rusqlite::Statement<'_>,
    dry_run: bool,
    params: impl rusqlite::Params,
    ctx: &str,
) -> Result<usize, String> {
    (if dry_run {
        stmt.query_row(params, |r| r.get::<_, i64>(0))
            .map(|v| v.max(0) as usize)
    } else {
        stmt.execute(params)
    })
    .map_err(|e| format!("Failed to {ctx}: {e}"))
}

fn build_threads_repair_clauses(cols: &HashSet<String>) -> Option<(String, String)> {
    let mut predicates = Vec::new();
    let mut assignments = Vec::new();

    if cols.contains("model_provider") {
        predicates.push("COALESCE(model_provider, '') <> ?1");
        assignments.push("model_provider = ?1");
    }
    if cols.contains("has_user_event") && cols.contains("first_user_message") {
        predicates
            .push("(COALESCE(first_user_message, '') <> '' AND COALESCE(has_user_event, 0) <> 1)");
        assignments.push(
            "has_user_event = CASE WHEN COALESCE(first_user_message, '') <> '' THEN 1 ELSE has_user_event END",
        );
    }
    if cols.contains("thread_source") && cols.contains("first_user_message") {
        predicates
            .push("(COALESCE(first_user_message, '') <> '' AND COALESCE(thread_source, '') = '')");
        assignments.push(
            "thread_source = CASE WHEN COALESCE(thread_source, '') = '' AND COALESCE(first_user_message, '') <> '' THEN 'user' ELSE thread_source END",
        );
    }
    if cols.contains("preview") && cols.contains("first_user_message") {
        predicates.push("(COALESCE(preview, '') = '' AND COALESCE(first_user_message, '') <> '')");
        assignments.push(
            "preview = CASE WHEN COALESCE(preview, '') = '' THEN first_user_message ELSE preview END",
        );
    }
    if predicates.is_empty() {
        return None;
    }

    let mut where_clause = format!("({})", predicates.join(" OR "));
    let mut exclusions = Vec::new();
    if cols.contains("source") {
        exclusions.push(
            "LOWER(COALESCE(source, '')) NOT LIKE '%subagent%' AND LOWER(COALESCE(source, '')) NOT LIKE '%internal%'",
        );
    }
    if cols.contains("thread_source") {
        exclusions.push(
            "LOWER(COALESCE(thread_source, '')) NOT IN ('subagent', 'memory_consolidation', 'ambient_suggestions')",
        );
    }
    if !exclusions.is_empty() {
        where_clause.push_str(" AND (");
        where_clause.push_str(&exclusions.join(" AND "));
        where_clause.push(')');
    }

    Some((assignments.join(", "), where_clause))
}

fn collect_sqlite_cwd_normalizations(
    conn: &Connection,
    table: &str,
    id_col: &str,
    extra_where: &str,
) -> Result<Vec<(String, String)>, String> {
    let sql = if extra_where.is_empty() {
        format!("SELECT {id_col}, cwd FROM {table} WHERE COALESCE(cwd, '') <> ''")
    } else {
        format!(
            "SELECT {id_col}, cwd FROM {table} WHERE COALESCE(cwd, '') <> '' AND ({extra_where})"
        )
    };
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed to prepare {table} cwd scan: {e}"))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("Failed to query {table} cwd scan: {e}"))?;
    let mut updates = Vec::new();
    for row in rows {
        let (id, cwd) = row.map_err(|e| format!("Failed to read {table} cwd row: {e}"))?;
        if let Some(norm) = normalize_workspace_path(&cwd) {
            if norm != cwd {
                updates.push((id, norm));
            }
        }
    }
    Ok(updates)
}

#[allow(clippy::too_many_arguments)]
fn run_sqlite_repairs_on(
    conn: &Connection,
    cols: &HashSet<String>,
    catalog_cols: &HashSet<String>,
    local_hosts: &[String],
    non_root_ids: &HashSet<String>,
    attached_ids: &HashSet<String>,
    catalog_records: &HashMap<String, CatalogThreadRecord>,
    user_event_ids: &HashSet<&str>,
    cwd_by_id: &HashMap<&str, &str>,
    target_provider: &str,
    dry_run: bool,
) -> Result<usize, String> {
    let mut total = 0usize;

    // 1. Repair `threads` table.
    if !cols.is_empty() {
        if let Some((set_clause, where_clause)) = build_threads_repair_clauses(cols) {
            let has_mp = cols.contains("model_provider");
            if cols.contains("id") && !non_root_ids.is_empty() {
                let sel_sql = format!("SELECT id FROM threads WHERE {where_clause}");
                let mut sel = conn
                    .prepare(&sel_sql)
                    .map_err(|e| format!("Failed to prepare thread eligibility scan: {e}"))?;
                let params = params_from_iter(has_mp.then_some(target_provider));
                let candidate_ids: Vec<String> = sel
                    .query_map(params, |r| r.get::<_, String>(0))
                    .map_err(|e| format!("Failed to scan threads for repair: {e}"))?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(|e| format!("Failed to read thread IDs for repair: {e}"))?
                    .into_iter()
                    .filter(|id| !non_root_ids.contains(id))
                    .collect();
                if dry_run {
                    total += candidate_ids.len();
                } else if !candidate_ids.is_empty() {
                    if has_mp {
                        let sql = format!("UPDATE threads SET {set_clause} WHERE id = ?2");
                        let mut upd = conn
                            .prepare(&sql)
                            .map_err(|e| format!("Failed to prepare thread update: {e}"))?;
                        for id in &candidate_ids {
                            total += upd
                                .execute((target_provider, id.as_str()))
                                .map_err(|e| format!("Failed to update thread {id}: {e}"))?;
                        }
                    } else {
                        let sql = format!("UPDATE threads SET {set_clause} WHERE id = ?1");
                        let mut upd = conn
                            .prepare(&sql)
                            .map_err(|e| format!("Failed to prepare thread update: {e}"))?;
                        for id in &candidate_ids {
                            total += upd
                                .execute([id.as_str()])
                                .map_err(|e| format!("Failed to update thread {id}: {e}"))?;
                        }
                    }
                }
            } else {
                let sql = repair_sql(dry_run, "threads", &set_clause, &where_clause);
                let mut stmt = conn
                    .prepare(&sql)
                    .map_err(|e| format!("Failed to prepare session provider repair: {e}"))?;
                let params = params_from_iter(has_mp.then_some(target_provider));
                total += stmt_step(&mut stmt, dry_run, params, "update session metadata")?;
            }
        }

        if cols.contains("has_user_event") && cols.contains("id") && !user_event_ids.is_empty() {
            let mut stmt = conn
                .prepare(&repair_sql(
                    dry_run,
                    "threads",
                    "has_user_event = 1",
                    "id = ?1 AND COALESCE(has_user_event, 0) <> 1",
                ))
                .map_err(|e| format!("Failed to prepare user-event repair: {e}"))?;
            for &id in user_event_ids {
                if non_root_ids.contains(id) {
                    continue;
                }
                total += stmt_step(&mut stmt, dry_run, [id], "update session user-event flag")?;
            }
        }

        if cols.contains("cwd") && cols.contains("id") {
            let mut handled_cwd_ids = HashSet::new();
            if !cwd_by_id.is_empty() {
                let mut stmt = conn
                    .prepare(&repair_sql(
                        dry_run,
                        "threads",
                        "cwd = ?1",
                        "id = ?2 AND COALESCE(cwd, '') <> ?1",
                    ))
                    .map_err(|e| format!("Failed to prepare project path repair: {e}"))?;
                for (&id, &cwd) in cwd_by_id {
                    if non_root_ids.contains(id) {
                        continue;
                    }
                    handled_cwd_ids.insert(id.to_string());
                    total +=
                        stmt_step(&mut stmt, dry_run, (cwd, id), "update session project path")?;
                }
            }
            let direct_norm = collect_sqlite_cwd_normalizations(conn, "threads", "id", "")?;
            if !direct_norm.is_empty() {
                let mut stmt = conn
                    .prepare(&repair_sql(
                        dry_run,
                        "threads",
                        "cwd = ?1",
                        "id = ?2 AND COALESCE(cwd, '') <> ?1",
                    ))
                    .map_err(|e| format!("Failed to prepare thread cwd normalization: {e}"))?;
                for (id, norm_cwd) in direct_norm {
                    if handled_cwd_ids.contains(&id) || non_root_ids.contains(&id) {
                        continue;
                    }
                    total += stmt_step(
                        &mut stmt,
                        dry_run,
                        (norm_cwd.as_str(), id.as_str()),
                        "normalize session project path",
                    )?;
                }
            }
        }
    }

    if cols.contains("id") && cols.contains("project_id") && table_columns(conn, "projects")?.contains("id") {
        let sql = repair_sql(dry_run, "threads", "project_id = ?1",
            "id = ?2 AND COALESCE(project_id, '') = '' AND EXISTS (SELECT 1 FROM projects WHERE id = ?1)");
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to prepare thread project repair: {e}"))?;
        for record in catalog_records.values().filter(|r| r.backfill_eligible) {
            if let Some(project) = record.project_id.as_deref().filter(|id| !id.is_empty()) {
                total += stmt_step(&mut stmt, dry_run, (project, &record.id), "restore thread project")?;
            }
        }
    }

    // 2. Reconcile `local_thread_catalog` (scoped strictly to local host entries).
    if catalog_cols.contains("model_provider")
        && catalog_cols.contains("host_id")
        && !local_hosts.is_empty()
    {
        let mut catalog_changed = 0usize;
        let has_thread_id = catalog_cols.contains("thread_id");
        let has_missing_candidate = catalog_cols.contains("missing_candidate");
        let has_recency = catalog_cols.contains("source_recency_at")
            && catalog_cols.contains("source_updated_at");
        let has_cwd = catalog_cols.contains("cwd");
        let can_backfill = [
            "host_id",
            "thread_id",
            "display_title",
            "source_created_at",
            "source_updated_at",
            "cwd",
            "source_kind",
            "model_provider",
            "observation_sequence",
        ]
        .iter()
        .all(|c| catalog_cols.contains(*c));

        for host_id in local_hosts {
            // 2a. Remove non-root/subagent and attached side-chat rows from local catalog.
            if has_thread_id && (!non_root_ids.is_empty() || !attached_ids.is_empty()) {
                let sql = if dry_run {
                    "SELECT COUNT(*) FROM local_thread_catalog WHERE host_id = ?1 AND thread_id = ?2"
                } else {
                    "DELETE FROM local_thread_catalog WHERE host_id = ?1 AND thread_id = ?2"
                };
                let mut stmt = conn
                    .prepare(sql)
                    .map_err(|e| format!("Failed to prepare catalog subagent cleanup: {e}"))?;
                for id in non_root_ids.union(attached_ids) {
                    catalog_changed += stmt_step(
                        &mut stmt,
                        dry_run,
                        (host_id.as_str(), id.as_str()),
                        "remove non-root session from catalog",
                    )?;
                }
            }

            // 2b. Update model_provider (+ clear missing_candidate) across remaining local rows.
            let mut set_parts = vec!["model_provider = ?1"];
            let mut where_parts = vec!["COALESCE(model_provider, '') <> ?1"];
            if has_missing_candidate {
                set_parts.push("missing_candidate = 0");
                where_parts.push("COALESCE(missing_candidate, 0) <> 0");
            }
            let cond = format!("host_id = ?2 AND ({})", where_parts.join(" OR "));
            let mut stmt = conn
                .prepare(&repair_sql(
                    dry_run,
                    "local_thread_catalog",
                    &set_parts.join(", "),
                    &cond,
                ))
                .map_err(|e| format!("Failed to prepare catalog provider repair: {e}"))?;
            catalog_changed += stmt_step(
                &mut stmt,
                dry_run,
                (target_provider, host_id.as_str()),
                "update session catalog provider",
            )?;

            if has_thread_id && catalog_cols.contains("project_id") {
                let sql = repair_sql(dry_run, "local_thread_catalog", "project_id = ?1",
                    "host_id = ?2 AND thread_id = ?3 AND COALESCE(project_id, '') = ''");
                let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to prepare catalog project repair: {e}"))?;
                for record in catalog_records.values().filter(|r| r.backfill_eligible) {
                    if let Some(project) = record.project_id.as_deref().filter(|id| !id.is_empty()) {
                        catalog_changed += stmt_step(&mut stmt, dry_run, (project, host_id, &record.id), "restore catalog project")?;
                    }
                }
            }

            // 2c. Normalize Windows verbatim cwd paths in local catalog.
            if has_cwd && has_thread_id {
                let mut sel = conn
                    .prepare(
                        "SELECT thread_id, cwd FROM local_thread_catalog WHERE host_id = ?1 AND COALESCE(cwd, '') <> ''",
                    )
                    .map_err(|e| format!("Failed to prepare catalog cwd scan: {e}"))?;
                let rows: Vec<(String, String)> = sel
                    .query_map([host_id.as_str()], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(|e| format!("Failed to query catalog cwd scan: {e}"))?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(|e| format!("Failed to read catalog cwd scan: {e}"))?;
                let mut upd = conn
                    .prepare(&repair_sql(
                        dry_run,
                        "local_thread_catalog",
                        "cwd = ?1",
                        "host_id = ?2 AND thread_id = ?3 AND COALESCE(cwd, '') <> ?1",
                    ))
                    .map_err(|e| format!("Failed to prepare catalog cwd update: {e}"))?;
                for (tid, cwd) in rows {
                    if let Some(norm) = normalize_workspace_path(&cwd) {
                        if norm != cwd {
                            catalog_changed += stmt_step(
                                &mut upd,
                                dry_run,
                                (norm.as_str(), host_id.as_str(), tid.as_str()),
                                "normalize catalog cwd",
                            )?;
                        }
                    }
                }
            }

            // 2d. Repair stale source_recency_at and backfill missing root threads from `threads`.
            if has_thread_id && !catalog_records.is_empty() {
                if has_recency {
                    let recency_cond =
                        "host_id = ?1 AND thread_id = ?2 AND source_recency_at = source_updated_at AND source_recency_at <> ?3";
                    let mut rec_stmt = conn
                        .prepare(&repair_sql(
                            dry_run,
                            "local_thread_catalog",
                            "source_recency_at = ?3",
                            recency_cond,
                        ))
                        .map_err(|e| format!("Failed to prepare catalog recency repair: {e}"))?;
                    for record in catalog_records.values() {
                        if let Some(recency) = record.source_recency_at {
                            catalog_changed += stmt_step(
                                &mut rec_stmt,
                                dry_run,
                                (host_id.as_str(), record.id.as_str(), recency),
                                "repair catalog recency",
                            )?;
                        }
                    }
                }

                if can_backfill {
                    let mut obs_seq: i64 = conn
                        .query_row(
                            "SELECT COALESCE(MAX(observation_sequence), 0) FROM local_thread_catalog WHERE host_id = ?1",
                            [host_id.as_str()],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    let mut exists_stmt = conn
                        .prepare(
                            "SELECT 1 FROM local_thread_catalog WHERE host_id = ?1 AND thread_id = ?2 LIMIT 1",
                        )
                        .map_err(|e| format!("Failed to prepare catalog existence check: {e}"))?;

                    let mut sorted_records: Vec<&CatalogThreadRecord> =
                        catalog_records.values().collect();
                    sorted_records.sort_by(|a, b| a.id.cmp(&b.id));

                    for record in sorted_records {
                        if !record.backfill_eligible {
                            continue;
                        }
                        let exists = exists_stmt
                            .query_row((host_id.as_str(), record.id.as_str()), |_| Ok(()))
                            .is_ok();
                        if exists {
                            continue;
                        }
                        if dry_run {
                            catalog_changed += 1;
                            continue;
                        }
                        obs_seq += 1;
                        let mut insert_cols = vec![
                            "host_id",
                            "thread_id",
                            "display_title",
                            "source_created_at",
                            "source_updated_at",
                            "cwd",
                            "source_kind",
                            "model_provider",
                            "observation_sequence",
                        ];
                        let mut values = vec![
                            SqlValue::Text(host_id.clone()),
                            SqlValue::Text(record.id.clone()),
                            SqlValue::Text(record.display_title.clone()),
                            SqlValue::Real(record.source_created_at),
                            SqlValue::Real(record.source_updated_at),
                            SqlValue::Text(record.cwd.clone()),
                            SqlValue::Text(record.source_kind.clone()),
                            SqlValue::Text(target_provider.to_string()),
                            SqlValue::Integer(obs_seq),
                        ];
                        for (col, val) in [
                            ("source_detail", SqlValue::Text(record.source_detail.clone())),
                            (
                                "git_branch",
                                record
                                    .git_branch
                                    .clone()
                                    .map(SqlValue::Text)
                                    .unwrap_or(SqlValue::Null),
                            ),
                            (
                                "thread_source",
                                record
                                    .thread_source
                                    .clone()
                                    .map(SqlValue::Text)
                                    .unwrap_or(SqlValue::Null),
                            ),
                            (
                                "project_id",
                                record
                                    .project_id
                                    .clone()
                                    .map(SqlValue::Text)
                                    .unwrap_or(SqlValue::Null),
                            ),
                            ("missing_candidate", SqlValue::Integer(0)),
                            (
                                "source_recency_at",
                                SqlValue::Real(
                                    record.source_recency_at.unwrap_or(record.source_updated_at),
                                ),
                            ),
                            ("pending_observed_title", SqlValue::Integer(0)),
                        ] {
                            if catalog_cols.contains(col) {
                                insert_cols.push(col);
                                values.push(val);
                            }
                        }
                        let placeholders = vec!["?"; insert_cols.len()].join(", ");
                        let sql = format!(
                            "INSERT OR IGNORE INTO local_thread_catalog ({}) VALUES ({placeholders})",
                            insert_cols.join(", ")
                        );
                        catalog_changed += conn
                            .execute(&sql, params_from_iter(values))
                            .map_err(|e| format!("Failed to backfill session catalog: {e}"))?;
                    }

                    // 2e. Bump catalog revision and sync state metadata when rows actually changed.
                    if !dry_run && catalog_changed > 0 {
                        bump_catalog_metadata_and_sync_state(
                            conn,
                            host_id,
                            catalog_changed,
                            obs_seq,
                            catalog_records,
                        )?;
                    }
                } else if !dry_run && catalog_changed > 0 {
                    bump_catalog_metadata_and_sync_state(
                        conn,
                        host_id,
                        catalog_changed,
                        0,
                        catalog_records,
                    )?;
                }
            } else if !dry_run && catalog_changed > 0 {
                bump_catalog_metadata_and_sync_state(
                    conn,
                    host_id,
                    catalog_changed,
                    0,
                    catalog_records,
                )?;
            }
        }

        total += catalog_changed;
    }

    Ok(total)
}

fn bump_catalog_metadata_and_sync_state(
    conn: &Connection,
    host_id: &str,
    changed_rows: usize,
    observation_sequence: i64,
    catalog_records: &HashMap<String, CatalogThreadRecord>,
) -> Result<(), String> {
    let meta_cols = table_columns(conn, "local_thread_catalog_metadata")?;
    if meta_cols.contains("catalog_revision") {
        let updated = conn
            .execute(
                "UPDATE local_thread_catalog_metadata SET catalog_revision = catalog_revision + ?1",
                [changed_rows as i64],
            )
            .map_err(|e| format!("Failed to update catalog revision: {e}"))?;
        if updated == 0 && meta_cols.contains("id") {
            conn.execute(
                "INSERT INTO local_thread_catalog_metadata (id, catalog_revision) VALUES (1, ?1)",
                [changed_rows as i64],
            )
            .map_err(|e| format!("Failed to initialize catalog revision: {e}"))?;
        }
    }

    let sync_cols = table_columns(conn, "local_thread_catalog_sync_state")?;
    if sync_cols.contains("host_id") {
        let max_updated_at = catalog_records
            .values()
            .map(|r| r.source_updated_at)
            .fold(0.0f64, f64::max);
        let now_ts = Utc::now().timestamp();
        let mut set_parts = Vec::new();
        let mut params = Vec::new();
        if sync_cols.contains("initial_build_complete") {
            set_parts.push("initial_build_complete = 1");
        }
        if sync_cols.contains("observation_sequence") {
            set_parts.push("observation_sequence = MAX(COALESCE(observation_sequence, 0), ?)");
            params.push(SqlValue::Integer(observation_sequence));
        }
        if sync_cols.contains("watermark_updated_at") {
            set_parts.push("watermark_updated_at = MAX(COALESCE(watermark_updated_at, 0), ?)");
            params.push(SqlValue::Real(max_updated_at));
        }
        if sync_cols.contains("last_full_reconciled_at") {
            set_parts.push("last_full_reconciled_at = MAX(COALESCE(last_full_reconciled_at, 0), ?)");
            params.push(SqlValue::Integer(now_ts));
        }
        if !set_parts.is_empty() {
            let sql = format!(
                "UPDATE local_thread_catalog_sync_state SET {} WHERE host_id = ?",
                set_parts.join(", ")
            );
            params.push(SqlValue::Text(host_id.to_string()));
            let updated = conn
                .execute(&sql, params_from_iter(params))
                .map_err(|e| format!("Failed to update catalog sync state: {e}"))?;
            if updated == 0 {
                let mut cols = vec!["host_id"];
                let mut vals = vec![SqlValue::Text(host_id.to_string())];
                if sync_cols.contains("watermark_updated_at") {
                    cols.push("watermark_updated_at");
                    vals.push(SqlValue::Real(max_updated_at));
                }
                if sync_cols.contains("initial_build_complete") {
                    cols.push("initial_build_complete");
                    vals.push(SqlValue::Integer(1));
                }
                if sync_cols.contains("observation_sequence") {
                    cols.push("observation_sequence");
                    vals.push(SqlValue::Integer(observation_sequence));
                }
                if sync_cols.contains("last_full_reconciled_at") {
                    cols.push("last_full_reconciled_at");
                    vals.push(SqlValue::Integer(now_ts));
                }
                let placeholders = vec!["?"; cols.len()].join(", ");
                let insert_sql = format!(
                    "INSERT INTO local_thread_catalog_sync_state ({}) VALUES ({placeholders})",
                    cols.join(", ")
                );
                conn.execute(&insert_sql, params_from_iter(vals))
                    .map_err(|e| format!("Failed to initialize catalog sync state: {e}"))?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_sqlite_repairs(
    paths: &[PathBuf],
    skipped_dbs: &HashSet<PathBuf>,
    repairs: &[RolloutRepair],
    projectless: &HashSet<String>,
    non_root_ids: &HashSet<String>,
    attached_ids: &HashSet<String>,
    catalog_records: &HashMap<String, CatalogThreadRecord>,
    target_provider: &str,
    dry_run: bool,
) -> Result<(usize, Vec<String>), String> {
    let user_event_ids: HashSet<&str> = repairs
        .iter()
        .filter(|r| r.has_user_event && !r.is_subagent)
        .filter_map(|r| r.logical_thread_id.as_deref())
        .collect();
    let cwd_by_id: HashMap<&str, &str> = repairs
        .iter()
        .filter(|r| !r.is_subagent)
        .filter_map(|r| Some((r.logical_thread_id.as_deref()?, r.cwd.as_deref()?)))
        .filter(|(id, _)| !projectless.contains(*id))
        .collect();

    let run_on = |c: &Connection| -> Result<usize, String> {
        let cols = table_columns(c, "threads")?;
        let catalog_cols = table_columns(c, "local_thread_catalog")?;
        let local_hosts = if catalog_cols.contains("model_provider")
            && catalog_cols.contains("host_id")
        {
            local_catalog_host_ids(c)?
        } else {
            Vec::new()
        };
        if cols.is_empty() && local_hosts.is_empty() {
            return Ok(0);
        }
        run_sqlite_repairs_on(
            c,
            &cols,
            &catalog_cols,
            &local_hosts,
            non_root_ids,
            attached_ids,
            catalog_records,
            &user_event_ids,
            &cwd_by_id,
            target_provider,
            dry_run,
        )
    };

    let (mut total, mut warnings) = (0usize, Vec::new());
    for path in paths {
        if skipped_dbs.contains(path) {
            continue;
        }
        let res = if dry_run {
            open_db(path, false).and_then(|c| run_on(&c))
        } else {
            in_tx(path, "historical session restoration transaction", |tx| {
                run_on(tx)
            })
        };
        match res {
            Ok(n) => total += n,
            Err(e) if is_locked_error_message(&e) => {
                let prefix = if dry_run {
                    "cannot pre-count synchronization rows"
                } else {
                    "skipped this synchronization"
                };
                warnings.push(format!(
                    "Database is in use; {prefix} {}: {e}",
                    path.display()
                ));
            }
            Err(e) if is_unusable_sqlite_error_message(&e) => {
                warnings.push(format!(
                    "Skipped unusable SQLite database {}: {e}",
                    path.display()
                ));
            }
            Err(e) => return Err(e),
        }
    }
    Ok((total, warnings))
}

fn scan_shrunk_history_projections(
    history_dbs: &[PathBuf],
    decoded_len_by_physical_id: &HashMap<&str, u64>,
) -> (HashSet<String>, Vec<String>) {
    let mut shrunk_ids = HashSet::new();
    let mut warnings = Vec::new();
    if history_dbs.is_empty() || decoded_len_by_physical_id.is_empty() {
        return (shrunk_ids, warnings);
    }
    for db_path in history_dbs {
        let conn = match open_db(db_path, false) {
            Ok(c) => c,
            Err(e) if is_locked_error_message(&e) || is_unusable_sqlite_error_message(&e) => {
                warnings.push(format!(
                    "Skipped inspecting thread history database {}: {e}",
                    db_path.display()
                ));
                continue;
            }
            Err(e) => {
                warnings.push(e);
                continue;
            }
        };
        if !table_exists(&conn, "thread_history_projection_state").unwrap_or(false) {
            continue;
        }
        let Ok(mut stmt) = conn.prepare(
            "SELECT thread_id, next_rollout_byte_offset FROM thread_history_projection_state",
        ) else {
            continue;
        };
        let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        else {
            continue;
        };
        for (tid, byte_offset) in rows.flatten() {
            if let Some(&decoded_len) = decoded_len_by_physical_id.get(tid.as_str()) {
                if byte_offset > decoded_len as i64 {
                    shrunk_ids.insert(tid);
                }
            }
        }
    }
    (shrunk_ids, warnings)
}

fn find_projected_physical_ids_in_db(db_path: &Path, candidate_ids: &HashSet<String>) -> Result<HashSet<String>, String> {
    let mut found = HashSet::new();
    if candidate_ids.is_empty() {
        return Ok(found);
    }
    let conn = open_db(db_path, false)?;
    if !table_exists(&conn, "thread_history_projection_state")? {
        return Ok(found);
    }
    let mut stmt = conn
        .prepare("SELECT 1 FROM thread_history_projection_state WHERE thread_id = ?1 LIMIT 1")
        .map_err(|e| format!("Failed to inspect projection state in {}: {e}", db_path.display()))?;
    for id in candidate_ids {
        if stmt.query_row([id.as_str()], |_| Ok(())).is_ok() {
            found.insert(id.clone());
        }
    }
    Ok(found)
}

fn invalidate_projection_rows(tx: &rusqlite::Transaction<'_>, physical_id: &str) -> Result<usize, String> {
    let mut deleted = 0usize;
    for (table, col) in [
        ("thread_items", "thread_id"),
        ("thread_turns", "thread_id"),
        ("thread_realtime_items", "thread_id"),
        ("thread_history_projection_state", "thread_id"),
    ] {
        if table_exists(tx, table)? {
            deleted += tx
                .execute(
                    &format!("DELETE FROM \"{table}\" WHERE \"{col}\" = ?1"),
                    [physical_id],
                )
                .map_err(|e| format!("Failed to reset {table} projection for {physical_id}: {e}"))?;
        }
    }
    Ok(deleted)
}

fn reconcile_thread_history_projections(
    history_dbs: &[PathBuf],
    skipped_history_dbs: &HashSet<PathBuf>,
    rewrites: &HashMap<String, RolloutOffsetRewrite>,
    preexisting_shrunk_ids: &HashSet<String>,
    backup_dir: Option<&Path>,
) -> Result<(usize, Vec<String>), String> {
    if history_dbs.is_empty() || (rewrites.is_empty() && preexisting_shrunk_ids.is_empty()) {
        return Ok((0, Vec::new()));
    }
    let mut updated_rows = 0usize;
    let mut warnings = Vec::new();
    let mut fallback_invalidated_entries: Vec<Value> = Vec::new();

    for db_path in history_dbs {
        if skipped_history_dbs.contains(db_path) {
            continue;
        }
        let mut fallback_tables: Map<String, Value> = Map::new();
        let res = in_tx(db_path, "thread history projection reconciliation", |tx| {
            if !table_exists(tx, "thread_history_projection_state")? {
                return Ok(0);
            }
            let turn_cols = table_columns(tx, "thread_turns")?;
            let has_turn_offsets = turn_cols.contains("turn_id")
                && turn_cols.contains("rollout_byte_offset")
                && turn_cols.contains("rollout_end_byte_offset");
            let mut db_rows = 0usize;

            for (physical_id, rewrite) in rewrites {
                let current_offset: Option<i64> = tx
                    .query_row(
                        "SELECT next_rollout_byte_offset FROM thread_history_projection_state WHERE thread_id = ?1",
                        [physical_id.as_str()],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| format!("Failed to read projection cursor for {physical_id}: {e}"))?;
                let Some(current_offset) = current_offset else {
                    continue;
                };

                if rewrite.old_decoded_len == rewrite.new_decoded_len
                    && current_offset <= rewrite.new_decoded_len
                {
                    continue;
                }

                // Attempt exact in-place byte-offset remapping when every stored offset lies on a
                // known line boundary; otherwise safely invalidate derived projection rows so Codex
                // re-projects cleanly without throwing `durable rollout shrank before projection`.
                let mapped_cursor = rewrite.map_offset(current_offset);
                let mut turn_updates: Option<Vec<(String, Option<i64>, Option<i64>)>> = None;

                if mapped_cursor.is_some() {
                    if has_turn_offsets {
                        let mut sel = tx
                            .prepare(
                                "SELECT turn_id, rollout_byte_offset, rollout_end_byte_offset FROM thread_turns WHERE thread_id = ?1",
                            )
                            .map_err(|e| {
                                format!("Failed to inspect turn offsets for {physical_id}: {e}")
                            })?;
                        let rows = sel
                            .query_map([physical_id.as_str()], |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, Option<i64>>(1)?,
                                    r.get::<_, Option<i64>>(2)?,
                                ))
                            })
                            .map_err(|e| {
                                format!("Failed to query turn offsets for {physical_id}: {e}")
                            })?;
                        let mut remapped = Vec::new();
                        let mut all_mapped = true;
                        for row in rows {
                            let (turn_id, bo, ebo) = row.map_err(|e| {
                                format!("Failed to read turn offset for {physical_id}: {e}")
                            })?;
                            let next_bo = match bo {
                                Some(v) => match rewrite.map_offset(v) {
                                    Some(nv) => Some(nv),
                                    None => {
                                        all_mapped = false;
                                        break;
                                    }
                                },
                                None => None,
                            };
                            let next_ebo = match ebo {
                                Some(v) => match rewrite.map_offset(v) {
                                    Some(nv) => Some(nv),
                                    None => {
                                        all_mapped = false;
                                        break;
                                    }
                                },
                                None => None,
                            };
                            remapped.push((turn_id, next_bo, next_ebo));
                        }
                        if all_mapped {
                            turn_updates = Some(remapped);
                        }
                    } else {
                        turn_updates = Some(Vec::new());
                    }
                }

                if let (Some(next_cursor), Some(remapped_turns)) = (mapped_cursor, turn_updates) {
                    db_rows += tx
                        .execute(
                            "UPDATE thread_history_projection_state SET next_rollout_byte_offset = ?1 WHERE thread_id = ?2",
                            (next_cursor, physical_id.as_str()),
                        )
                        .map_err(|e| {
                            format!("Failed to remap projection cursor for {physical_id}: {e}")
                        })?;
                    if !remapped_turns.is_empty() {
                        let mut upd = tx
                            .prepare(
                                "UPDATE thread_turns SET rollout_byte_offset = ?1, rollout_end_byte_offset = ?2 WHERE thread_id = ?3 AND turn_id = ?4",
                            )
                            .map_err(|e| {
                                format!("Failed to prepare turn offset remap for {physical_id}: {e}")
                            })?;
                        for (turn_id, next_bo, next_ebo) in remapped_turns {
                            db_rows += upd
                                .execute((
                                    next_bo,
                                    next_ebo,
                                    physical_id.as_str(),
                                    turn_id.as_str(),
                                ))
                                .map_err(|e| {
                                    format!("Failed to remap turn offset for {physical_id}/{turn_id}: {e}")
                                })?;
                        }
                    }
                } else {
                    // Snapshot all 4 derived tables for this thread before invalidating if not
                    // already captured in the pre-existing shrunk backup.
                    if backup_dir.is_some() && !preexisting_shrunk_ids.contains(physical_id) {
                        for (table, col) in HISTORY_PROJECTION_TABLES {
                            let rows = select_rows_if_supported(
                                tx,
                                table,
                                &[col],
                                &format!("{col} = ?1"),
                                &[&physical_id.as_str() as &dyn ToSql],
                            )?;
                            if !rows.is_empty() {
                                fallback_tables
                                    .entry(table.to_string())
                                    .or_insert_with(|| Value::Array(Vec::new()))
                                    .as_array_mut()
                                    .unwrap()
                                    .extend(rows);
                            }
                        }
                    }
                    let removed = invalidate_projection_rows(tx, physical_id)?;
                    if removed > 0 {
                        db_rows += 1;
                    }
                }
            }

            // Also heal pre-existing shrunk projections on non-rewritten rollouts.
            for physical_id in preexisting_shrunk_ids {
                if rewrites.contains_key(physical_id) {
                    continue;
                }
                let removed = invalidate_projection_rows(tx, physical_id)?;
                if removed > 0 {
                    db_rows += 1;
                }
            }

            Ok(db_rows)
        });

        match res {
            Ok(rows) => {
                updated_rows += rows;
                if !fallback_tables.is_empty() {
                    fallback_invalidated_entries.push(json!({
                        "databasePath": db_path.to_string_lossy(),
                        "mode": "full",
                        "tables": fallback_tables,
                    }));
                }
            }
            Err(e) if is_unusable_sqlite_error_message(&e) => {
                warnings.push(format!(
                    "Skipped unusable thread history database {}: {e}",
                    db_path.display()
                ));
            }
            Err(e) => return Err(e),
        }
    }

    if let (Some(dir), false) = (backup_dir, fallback_invalidated_entries.is_empty()) {
        let _ = write_json_atomically(
            &dir.join("thread-history-fallback-invalidated.json"),
            &Value::Array(fallback_invalidated_entries),
        );
    }

    Ok((updated_rows, warnings))
}

fn backup_relative_db_path(
    codex_home: &Path,
    sqlite_home: &Path,
    db_path: &Path,
    index: usize,
) -> PathBuf {
    if let Ok(rel) = db_path.strip_prefix(sqlite_home) {
        if rel.is_relative() && !rel.as_os_str().is_empty() {
            return rel.to_path_buf();
        }
    }
    if let Ok(rel) = db_path.strip_prefix(codex_home) {
        if rel.is_relative() && !rel.as_os_str().is_empty() {
            return rel.to_path_buf();
        }
    }
    let name = db_path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("database.sqlite");
    PathBuf::from(format!("external-{index}-{name}"))
}

fn vacuum_backup_sqlite(source: &Path, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Failed to create database backup directory {}: {e}",
                parent.display()
            )
        })?;
    }
    if target.exists() {
        fs::remove_file(target)
            .map_err(|e| format!("Failed to clear old database backup {}: {e}", target.display()))?;
    }
    let conn = open_db(source, false)?;
    let target_str = target.to_string_lossy().to_string();
    conn.execute("VACUUM main INTO ?1", [target_str.as_str()])
        .map_err(|e| format!("Failed to back up database {}: {e}", source.display()))?;
    Ok(())
}

fn remove_sqlite_sidecar_files(db_path: &Path) {
    let raw = db_path.to_string_lossy();
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{raw}{suffix}"));
        let _ = fs::remove_file(&sidecar);
    }
}

fn restore_sqlite_databases(backed_up_dbs: &[(PathBuf, PathBuf)]) {
    for (original, backup) in backed_up_dbs {
        if !backup.is_file() {
            continue;
        }
        remove_sqlite_sidecar_files(original);
        if fs::copy(backup, original).is_ok() {
            remove_sqlite_sidecar_files(original);
        }
    }
}

fn restore_history_rows_from_file(path: &Path) {
    let Ok(bytes) = fs::read(path) else { return };
    let Ok(Value::Array(entries)) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    for entry in entries {
        let Some(db_path) = entry
            .get("databasePath")
            .and_then(Value::as_str)
            .map(PathBuf::from)
        else {
            continue;
        };
        if !db_path.is_file() {
            continue;
        }
        let mode = entry.get("mode").and_then(Value::as_str).unwrap_or("full");
        let _ = in_tx(&db_path, "thread history rollback", |tx| {
            let Some(tables) = entry.get("tables").and_then(Value::as_object) else {
                return Ok(());
            };
            if mode == "offset" {
                // Restore remapped offsets via UPDATE only so we never trigger AFTER DELETE
                // cleanup on `thread_realtime_items` or touch untouched `thread_items`.
                if let Some(rows) = tables
                    .get("thread_history_projection_state")
                    .and_then(Value::as_array)
                {
                    if table_exists(tx, "thread_history_projection_state")? {
                        for row in rows {
                            if let (Some(tid), Some(off)) = (
                                row.get("thread_id").and_then(Value::as_str),
                                row.get("next_rollout_byte_offset").and_then(Value::as_i64),
                            ) {
                                let _ = tx.execute(
                                    "UPDATE thread_history_projection_state SET next_rollout_byte_offset = ?1 WHERE thread_id = ?2",
                                    (off, tid),
                                );
                            }
                        }
                    }
                }
                if let Some(rows) = tables.get("thread_turns").and_then(Value::as_array) {
                    let cols = table_columns(tx, "thread_turns")?;
                    if cols.contains("turn_id")
                        && cols.contains("rollout_byte_offset")
                        && cols.contains("rollout_end_byte_offset")
                    {
                        for row in rows {
                            if let (Some(tid), Some(turn_id)) = (
                                row.get("thread_id").and_then(Value::as_str),
                                row.get("turn_id").and_then(Value::as_str),
                            ) {
                                let bo = row.get("rollout_byte_offset").and_then(Value::as_i64);
                                let ebo = row.get("rollout_end_byte_offset").and_then(Value::as_i64);
                                let _ = tx.execute(
                                    "UPDATE thread_turns SET rollout_byte_offset = ?1, rollout_end_byte_offset = ?2 WHERE thread_id = ?3 AND turn_id = ?4",
                                    (bo, ebo, tid, turn_id),
                                );
                            }
                        }
                    }
                }
                return Ok(());
            }

            // Full 4-table restore for invalidated threads.
            let mut full_ids = HashSet::new();
            for (table, col) in HISTORY_PROJECTION_TABLES {
                if let Some(rows) = tables.get(table).and_then(Value::as_array) {
                    for row in rows {
                        if let Some(id) = row.get(col).and_then(Value::as_str) {
                            full_ids.insert(id.to_string());
                        }
                    }
                }
            }
            for id in &full_ids {
                let _ = invalidate_projection_rows(tx, id);
            }
            for (table, _) in HISTORY_PROJECTION_TABLES {
                if !table_exists(tx, table)? {
                    continue;
                }
                let Some(rows) = tables.get(table).and_then(Value::as_array) else {
                    continue;
                };
                for row in rows {
                    let Some(map) = row.as_object() else {
                        continue;
                    };
                    if map.is_empty() {
                        continue;
                    }
                    let cols: Vec<&str> = map.keys().map(String::as_str).collect();
                    let col_list = cols
                        .iter()
                        .map(|c| crate::quoted_ident(c))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let placeholders = vec!["?"; cols.len()].join(", ");
                    let params: Vec<SqlValue> = cols
                        .iter()
                        .map(|c| json_to_sql_value(map.get(*c)))
                        .collect();
                    let sql = format!(
                        "INSERT OR REPLACE INTO {} ({col_list}) VALUES ({placeholders})",
                        crate::quoted_ident(table)
                    );
                    tx.execute(&sql, params_from_iter(params))
                        .map_err(|e| format!("Failed to restore {table}: {e}"))?;
                }
            }
            Ok(())
        });
    }
}

fn restore_thread_history_backup_rows(backup_dir: &Path) {
    restore_history_rows_from_file(&backup_dir.join("thread-history-fallback-invalidated.json"));
    restore_history_rows_from_file(&backup_dir.join("thread-history-rows.json"));
}

fn json_to_sql_value(value: Option<&Value>) -> SqlValue {
    match value {
        Some(Value::String(s)) => SqlValue::Text(s.clone()),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                SqlValue::Integer(i)
            } else if let Some(f) = n.as_f64() {
                SqlValue::Real(f)
            } else {
                SqlValue::Null
            }
        }
        Some(Value::Bool(b)) => SqlValue::Integer(i64::from(*b)),
        Some(Value::Object(obj)) => {
            if let Some(b64) = obj.get("$base64").and_then(Value::as_str) {
                if let Ok(decoded) = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    b64,
                ) {
                    return SqlValue::Blob(decoded);
                }
            }
            SqlValue::Null
        }
        _ => SqlValue::Null,
    }
}

fn collect_history_table_rows(
    conn: &Connection,
    db_path: &Path,
    specs: &[(&str, &str)],
    ids: &[&str],
) -> Result<Result<Map<String, Value>, String>, String> {
    let mut tables = Map::new();
    for &(table, col) in specs {
        let mut rows_for_table = Vec::new();
        for id in ids {
            match select_rows_if_supported(
                conn,
                table,
                &[col],
                &format!("{col} = ?1"),
                &[id as &dyn ToSql],
            ) {
                Ok(mut rows) => rows_for_table.append(&mut rows),
                Err(e) if is_locked_error_message(&e) || is_unusable_sqlite_error_message(&e) => {
                    return Ok(Err(format!(
                        "Thread history database is unavailable for backup; skipped {}: {e}",
                        db_path.display()
                    )));
                }
                Err(e) => return Err(e),
            }
        }
        if !rows_for_table.is_empty() {
            tables.insert(table.to_string(), Value::Array(rows_for_table));
        }
    }
    Ok(Ok(tables))
}

fn backup_affected_history_rows(
    history_dbs: &[PathBuf],
    remap_physical_ids: &HashSet<String>,
    invalidate_physical_ids: &HashSet<String>,
    backup_dir: &Path,
) -> Result<(HashSet<PathBuf>, HashSet<PathBuf>, Vec<String>), String> {
    let mut backed_up = HashSet::new();
    let mut skipped = HashSet::new();
    let mut warnings = Vec::new();
    if history_dbs.is_empty()
        || (remap_physical_ids.is_empty() && invalidate_physical_ids.is_empty())
    {
        return Ok((backed_up, skipped, warnings));
    }

    let mut offset_only_ids: Vec<&str> = remap_physical_ids
        .iter()
        .filter(|id| !invalidate_physical_ids.contains(*id))
        .map(String::as_str)
        .collect();
    offset_only_ids.sort_unstable();
    let mut full_ids: Vec<&str> = invalidate_physical_ids.iter().map(String::as_str).collect();
    full_ids.sort_unstable();

    let mut entries = Vec::new();
    for db_path in history_dbs {
        let conn = match open_db(db_path, false) {
            Ok(c) => c,
            Err(e) if is_locked_error_message(&e) || is_unusable_sqlite_error_message(&e) => {
                warnings.push(format!(
                    "Thread history database is unavailable for backup; skipped {}: {e}",
                    db_path.display()
                ));
                skipped.insert(db_path.clone());
                continue;
            }
            Err(e) => return Err(e),
        };
        if !table_exists(&conn, "thread_history_projection_state").unwrap_or(false) {
            backed_up.insert(db_path.clone());
            continue;
        }

        let mut db_ok = true;
        if !offset_only_ids.is_empty() {
            match collect_history_table_rows(&conn, db_path, &HISTORY_OFFSET_TABLES, &offset_only_ids)? {
                Ok(tables) if !tables.is_empty() => entries.push(json!({
                    "databasePath": db_path.to_string_lossy(),
                    "mode": "offset",
                    "tables": tables,
                })),
                Ok(_) => {}
                Err(warn) => {
                    warnings.push(warn);
                    skipped.insert(db_path.clone());
                    db_ok = false;
                }
            }
        }
        if db_ok && !full_ids.is_empty() {
            match collect_history_table_rows(&conn, db_path, &HISTORY_PROJECTION_TABLES, &full_ids)? {
                Ok(tables) if !tables.is_empty() => entries.push(json!({
                    "databasePath": db_path.to_string_lossy(),
                    "mode": "full",
                    "tables": tables,
                })),
                Ok(_) => {}
                Err(warn) => {
                    warnings.push(warn);
                    skipped.insert(db_path.clone());
                    db_ok = false;
                }
            }
        }
        if db_ok {
            backed_up.insert(db_path.clone());
        }
    }

    if !entries.is_empty() {
        write_json_atomically(&backup_dir.join("thread-history-rows.json"), &Value::Array(entries))?;
    }
    Ok((backed_up, skipped, warnings))
}

pub(crate) fn repair_backup_file_name(index: usize, path: &Path) -> String {
    format!(
        "{index}-{}",
        path.file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("rollout.jsonl")
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn create_repair_backup(
    codex_home: &Path,
    database_paths: &[PathBuf],
    repairs: &[&RolloutRepair],
    history_dbs: &[PathBuf],
    remap_history_ids: &HashSet<String>,
    invalidate_history_ids: &HashSet<String>,
    label: &str,
    target_provider: &str,
    progress: impl FnMut(usize),
) -> Result<RepairBackupSummary, String> {
    let dir = create_operation_directory(codex_home, "session-repair", label)?;
    let result = (|| -> Result<RepairBackupSummary, String> {
        let mut summary = RepairBackupSummary {
            dir: dir.clone(),
            ..Default::default()
        };

        for name in ["config.toml", GLOBAL_STATE_FILE, ".codex-global-state.json.bak"] {
            let source = codex_home.join(name);
            if !source.is_file() {
                continue;
            }
            let target = dir.join(name);
            match fs::copy(&source, &target) {
                Ok(_) => {
                    if name == GLOBAL_STATE_FILE {
                        summary.backed_up_global_state = Some(target);
                    }
                }
                Err(e) if is_locked_io_error(&e) => {
                    summary.warnings.push(format!(
                        "File is in use; skipped backing up {name}: {e}"
                    ));
                }
                Err(e) => return Err(format!("Failed to back up {name}: {e}")),
            }
        }

        let sqlite_home = resolve_sqlite_home(codex_home);
        let mut database_files = Vec::new();
        for (idx, db_path) in database_paths.iter().enumerate() {
            if !db_path.is_file() {
                continue;
            }
            let relative = backup_relative_db_path(codex_home, &sqlite_home, db_path, idx);
            let backup_target = dir.join("databases").join(&relative);
            match vacuum_backup_sqlite(db_path, &backup_target) {
                Ok(()) => {
                    summary
                        .backed_up_dbs
                        .push((db_path.clone(), backup_target));
                    database_files.push(relative.to_string_lossy().replace('\\', "/"));
                }
                Err(e)
                    if is_locked_error_message(&e) || is_unusable_sqlite_error_message(&e) =>
                {
                    let _ = fs::remove_file(&backup_target);
                    summary.skipped_dbs.insert(db_path.clone());
                    summary.warnings.push(format!(
                        "Database could not be backed up and will be skipped {}: {e}",
                        db_path.display()
                    ));
                }
                Err(e) => return Err(e),
            }
        }

        let (backed_up_history, skipped_history, history_warnings) =
            backup_affected_history_rows(history_dbs, remap_history_ids, invalidate_history_ids, &dir)?;
        summary.backed_up_history_dbs = backed_up_history;
        summary.skipped_history_dbs = skipped_history;
        summary.warnings.extend(history_warnings);

        let mut rollout_files = Vec::with_capacity(repairs.len());
        let rollouts_dir = dir.join("rollouts");
        if !repairs.is_empty() {
            fs::create_dir_all(&rollouts_dir)
                .map_err(|e| format!("Failed to create rollout backup directory: {e}"))?;
            let jobs: Vec<_> = repairs
                .iter()
                .enumerate()
                .map(|(idx, r)| {
                    let name = repair_backup_file_name(idx, &r.path);
                    (idx, r.path.clone(), rollouts_dir.join(&name), name)
                })
                .collect();
            let copy_results = par_map(&jobs, REPAIR_WORKERS, |(idx, src, dst, _)| {
                match fs::copy(src, dst) {
                    Ok(_) => Ok((*idx, dst.clone(), true)),
                    Err(e) if is_locked_io_error(&e) => {
                        let _ = fs::remove_file(dst);
                        Ok((*idx, dst.clone(), false))
                    }
                    Err(e) => Err(format!("Failed to back up rollout {}: {e}", src.display())),
                }
            }, progress);
            for (res, (_, src, _, name)) in copy_results.into_iter().zip(jobs) {
                let (idx, dst, copied) = res?;
                if copied {
                    summary.backed_up_rollouts.push((idx, dst));
                    rollout_files.push(json!({
                        "originalPath": src.to_string_lossy(),
                        "backupPath": format!("rollouts/{name}")
                    }));
                } else {
                    summary.skipped_locked_rollout_indices.insert(idx);
                }
            }
        }

        write_backup_metadata(
            &dir,
            label,
            json!({
                "targetProvider": target_provider,
                "databaseFiles": database_files,
                "rolloutFiles": rollout_files,
                "historyProjectionBackedUp": !summary.backed_up_history_dbs.is_empty(),
            }),
        )?;
        Ok(summary)
    })();

    if result.is_err() {
        let _ = fs::remove_dir_all(&dir);
    }
    result
}

pub(crate) fn restore_modified_time(path: &Path, modified: Option<SystemTime>) {
    if let (Some(modified), Ok(file)) = (modified, File::options().write(true).open(path)) {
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

pub(crate) fn prune_repair_backups(codex_home: &Path) -> Result<(), String> {
    prune_operation_backups(
        codex_home,
        "session-repair",
        REPAIR_BACKUP_KEEP_COUNT,
        false,
    )
}

const REPAIR_WORKERS: usize = 2;

fn phase_progress<'a>(
    emit: &'a mut impl FnMut(&str, u8, usize, usize),
    phase: &'static str, start: u8, span: u8, total: usize,
) -> impl FnMut(usize) + 'a {
    let mut last = std::time::Instant::now();
    move |done| {
        if done == total || last.elapsed().as_millis() >= 100 {
            emit(phase, start + (done * span as usize / total.max(1)) as u8, done, total);
            last = std::time::Instant::now();
        }
    }
}

pub(crate) fn repair_codex_session_metadata_from_home<F>(
    codex_home: &Path,
    target_provider: &str,
    mut progress: F,
) -> Result<CodexSessionRepairResult, String>
where
    F: FnMut(CodexSessionRepairProgress),
{
    sync_history_from_home(codex_home, target_provider, false, &mut progress)
}

// Configuration changes require a complete migration. Manual repair can salvage readable files.
pub(crate) fn sync_history_from_home(
    codex_home: &Path,
    target_provider: &str,
    strict: bool,
    mut progress: impl FnMut(CodexSessionRepairProgress),
) -> Result<CodexSessionRepairResult, String> {
    let target_provider = target_provider.trim();
    if target_provider.is_empty() {
        return Err("Current Codex provider cannot be empty".to_string());
    }
    let _guard = lock_codex_writes()?;
    let mut emit = |phase: &str, percent: u8, processed: usize, total: usize| {
        progress(CodexSessionRepairProgress {
            phase: phase.to_string(),
            percent,
            processed,
            total,
        });
    };

    emit("scanning", 10, 0, 0);
    let rollout_paths = collect_rollout_files(codex_home)?;
    let total = rollout_paths.len();
    let scan_results = par_map(&rollout_paths, REPAIR_WORKERS, |p| {
        scan_rollout_provider(p, target_provider)
    }, phase_progress(&mut emit, "scanning", 10, 25, total));

    let (mut repairs, mut skipped_locked_files, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
    for (path, result) in rollout_paths.iter().zip(scan_results) {
        match result {
            Ok(RolloutScanOutcome::Matched(repair)) => repairs.push(repair),
            Ok(RolloutScanOutcome::SkippedNonUtf8(warning)) => warnings.push(warning),
            Ok(RolloutScanOutcome::NotSessionMeta) => {}
            Err(e) if is_locked_error_message(&e) => {
                skipped_locked_files.push(path.to_string_lossy().to_string());
            }
            Err(e) => warnings.push(e),
        }
    }

    if strict {
        if let Some(error) = warnings.first() { return Err(error.clone()); }
        if let Some(path) = skipped_locked_files.first() {
            return Err(format!("Quit Codex and retry. Session in use: {path}"));
        }
    }

    // Protect ancestor rollouts referenced by any descendant's `history_base.thread_id`,
    // and avoid mutating subagent rollouts.
    let protected_ancestors: HashSet<String> = repairs
        .iter()
        .filter_map(|r| r.history_base_thread_id.clone())
        .collect();
    let rollout_subagents: HashSet<String> = repairs
        .iter()
        .filter(|r| r.is_subagent)
        .filter_map(|r| r.logical_thread_id.clone())
        .collect();
    for repair in &mut repairs {
        if repair.is_subagent {
            repair.changed = false;
        }
        if repair
            .physical_thread_id
            .as_deref()
            .is_some_and(|id| protected_ancestors.contains(id))
        {
            repair.changed = false;
        }
    }

    let settings_path = codex_home.join(".codex-global-state.sqlite");
    let mut sidebar_needed = false;
    let (global_state_obj, global_state_plan) = if settings_path.is_file() {
        // A deleted assignment must not be resurrected from the legacy file.
        let state = match open_db(&settings_path, false).and_then(|conn| {
            let state = read_sqlite_project_state(&conn)?;
            if target_provider == "cpa-gui" {
                match sync_api_sidebar(&conn, &state, true) {
                    Ok(n) => sidebar_needed = n > 0,
                    Err(e) if strict => return Err(e),
                    Err(e) => warnings.push(e),
                }
            }
            Ok(state)
        }) {
            Ok(state) => Some(state),
            Err(e) if strict => return Err(e),
            Err(e) => {
                warnings.push(e);
                None
            }
        };
        (state, None)
    } else {
        let (state, gs_warnings) = read_global_state_tolerant(codex_home);
        warnings.extend(gs_warnings);
        let plan = state.as_ref().and_then(plan_global_state_normalization);
        (state, plan)
    };
    let projectless = global_state_obj
        .as_ref()
        .map(extract_projectless_thread_ids)
        .unwrap_or_default();

    let (database_paths, db_warnings) = discover_database_paths(codex_home, false);
    if strict && !db_warnings.is_empty() { return Err(db_warnings.join("\n")); }
    warnings.extend(db_warnings);

    let (mut non_root_ids, attached_ids, non_root_warnings) =
        collect_non_root_and_attached_thread_ids(&database_paths, &rollout_subagents);
    warnings.extend(non_root_warnings);
    let assignments = local_project_assignments(codex_home, global_state_obj.as_ref(), &projectless);
    let catalog_records = collect_catalog_thread_records(&database_paths, &assignments, &mut non_root_ids, &attached_ids);

    let empty_skipped = HashSet::new();
    let (sqlite_updates_needed, count_warnings) = run_sqlite_repairs(
        &database_paths,
        &empty_skipped,
        &repairs,
        &projectless,
        &non_root_ids,
        &attached_ids,
        &catalog_records,
        target_provider,
        true,
    )?;
    let sqlite_scan_incomplete = !count_warnings.is_empty();
    if strict && sqlite_scan_incomplete { return Err(count_warnings.join("\n")); }
    warnings.extend(count_warnings);

    let history_dbs = discover_thread_history_databases(codex_home);
    let decoded_len_by_physical: HashMap<&str, u64> = repairs
        .iter()
        .filter_map(|r| Some((r.physical_thread_id.as_deref()?, r.decoded_len)))
        .collect();
    let (preexisting_shrunk_ids, history_scan_warnings) =
        scan_shrunk_history_projections(&history_dbs, &decoded_len_by_physical);
    if strict && !history_scan_warnings.is_empty() { return Err(history_scan_warnings.join("\n")); }
    warnings.extend(history_scan_warnings);

    let changed_repairs: Vec<&RolloutRepair> = repairs.iter().filter(|r| r.changed).collect();
    let remap_history_ids: HashSet<String> = changed_repairs
        .iter()
        .filter_map(|r| r.physical_thread_id.clone())
        .collect();
    let mut affected_history_ids = preexisting_shrunk_ids.clone();
    affected_history_ids.extend(remap_history_ids.iter().cloned());

    let needs_work = !changed_repairs.is_empty()
        || sidebar_needed
        || sqlite_updates_needed > 0
        || sqlite_scan_incomplete
        || global_state_plan.is_some()
        || !preexisting_shrunk_ids.is_empty();

    let backup_summary = if !needs_work {
        None
    } else {
        emit("backingUp", 45, 0, changed_repairs.len());
        let mut backup_paths = database_paths.clone();
        if sidebar_needed && !backup_paths.contains(&settings_path) {
            backup_paths.push(settings_path.clone());
        }
        let summary = create_repair_backup(
            codex_home,
            &backup_paths,
            &changed_repairs,
            &history_dbs,
            &remap_history_ids,
            &preexisting_shrunk_ids,
            "provider-repair",
            target_provider,
            phase_progress(&mut emit, "backingUp", 45, 15, changed_repairs.len()),
        )?;
        if strict && (!summary.skipped_dbs.is_empty() || !summary.skipped_history_dbs.is_empty()
            || !summary.skipped_locked_rollout_indices.is_empty()) {
            return Err(format!("Incomplete session backup. Quit Codex and retry. Backup: {}", summary.dir.display()));
        }
        warnings.extend(summary.warnings.iter().cloned());
        Some(summary)
    };

    // If any thread_history DB was locked during backup, avoid byte-rewriting rollouts
    // whose projections live in that locked DB (prevents creating shrunk projections).
    let mut blocked_by_locked_history = HashSet::new();
    if let Some(summary) = backup_summary.as_ref() {
        for locked_hdb in &summary.skipped_history_dbs {
            if let Ok(ids) = find_projected_physical_ids_in_db(locked_hdb, &affected_history_ids) {
                blocked_by_locked_history.extend(ids);
            } else {
                // Conservatively block all changed rollouts that could have projections when the
                // history DB cannot even be queried.
                for r in &changed_repairs {
                    if let Some(pid) = r.physical_thread_id.as_ref() {
                        blocked_by_locked_history.insert(pid.clone());
                    }
                }
            }
        }
    }

    let skipped_backup_indices: HashSet<usize> = backup_summary
        .as_ref()
        .map(|s| s.skipped_locked_rollout_indices.clone())
        .unwrap_or_default();
    let rollout_backup_map: HashMap<usize, PathBuf> = backup_summary
        .as_ref()
        .map(|s| s.backed_up_rollouts.iter().cloned().collect())
        .unwrap_or_default();

    let mut eligible_rewrites: Vec<(usize, &RolloutRepair)> = Vec::new();
    for (idx, &repair) in changed_repairs.iter().enumerate() {
        if skipped_backup_indices.contains(&idx)
            || repair
                .physical_thread_id
                .as_deref()
                .is_some_and(|pid| blocked_by_locked_history.contains(pid))
        {
            let p = repair.path.to_string_lossy().to_string();
            if !skipped_locked_files.contains(&p) {
                skipped_locked_files.push(p);
            }
            continue;
        }
        eligible_rewrites.push((idx, repair));
    }

    // Workers share the batch coordination lock but still check individual thread locks.
    let coordination = if eligible_rewrites.is_empty() {
        Vec::new()
    } else {
        crate::rollout::acquire_batch_coordination(codex_home)?
    };
    emit("rewriting", 60, 0, eligible_rewrites.len());
    let mut written: Vec<(&RolloutRepair, PathBuf)> = Vec::new();
    let mut offset_rewrites: HashMap<String, RolloutOffsetRewrite> = HashMap::new();

    let rollback_written = |written: &[(&RolloutRepair, PathBuf)]| {
        for (repair, backup_file) in written.iter().rev() {
            let _ = restore_rollout_backup(repair, backup_file);
        }
    };

    // Multiple physical rollouts can share one logical writer lock.
    let mut ids = HashSet::new();
    let overlapping = eligible_rewrites.iter().any(|(_, r)| {
        let logical = r.logical_thread_id.as_deref();
        let physical = r.physical_thread_id.as_deref();
        logical.is_some_and(|id| !ids.insert(id))
            || (physical != logical && physical.is_some_and(|id| !ids.insert(id)))
    });
    let workers = if overlapping { 1 } else { REPAIR_WORKERS };
    let rewrite_results = par_map(&eligible_rewrites, workers, |(_, repair)| {
        rewrite_rollout_provider(codex_home, repair, target_provider, !history_dbs.is_empty())
    }, phase_progress(&mut emit, "rewriting", 60, 15, eligible_rewrites.len()));

    let mut first_fatal = None;
    for ((orig_idx, repair), res) in eligible_rewrites.iter().zip(rewrite_results) {
        let backup_file = rollout_backup_map.get(orig_idx).cloned().unwrap_or_default();
        match res {
            Ok(RolloutWriteOutcome::Written(offset_info)) => {
                written.push((repair, backup_file));
                if let Some(info) = offset_info {
                    offset_rewrites.insert(info.physical_thread_id.clone(), info);
                }
            }
            Ok(RolloutWriteOutcome::SkippedLocked) => {
                let p = repair.path.to_string_lossy().to_string();
                if !skipped_locked_files.contains(&p) {
                    skipped_locked_files.push(p);
                }
            }
            Err(e) if is_locked_error_message(&e) => {
                let p = repair.path.to_string_lossy().to_string();
                if !skipped_locked_files.contains(&p) {
                    skipped_locked_files.push(p);
                }
            }
            Err(e) if first_fatal.is_none() => first_fatal = Some(e),
            Err(_) => {}
        }
    }

    if strict && !skipped_locked_files.is_empty() {
        first_fatal.get_or_insert_with(|| format!(
            "Session changed or in use. Quit Codex and retry. Affected files: {}. First: {}",
            skipped_locked_files.len(), skipped_locked_files[0]
        ));
    }
    if let Some(e) = first_fatal {
        rollback_written(&written);
        return Err(format!(
            "Failed to write historical session; rollback attempted: {e}"
        ));
    }

    // Reconcile thread_history_*.sqlite projections immediately after rollout writes so
    // byte offsets stay aligned and Codex never hits `durable rollout shrank before projection`.
    let skipped_history_dbs = backup_summary
        .as_ref()
        .map(|s| s.skipped_history_dbs.clone())
        .unwrap_or_default();
    let history_rows_updated = match reconcile_thread_history_projections(
        &history_dbs,
        &skipped_history_dbs,
        &offset_rewrites,
        &preexisting_shrunk_ids,
        backup_summary.as_ref().map(|s| s.dir.as_path()),
    ) {
        Ok((rows, h_warnings)) => {
            warnings.extend(h_warnings);
            rows
        }
        Err(e) => {
            rollback_written(&written);
            return Err(format!(
                "Failed to reconcile thread history projection; rollout rollback attempted and backup retained: {e}"
            ));
        }
    };

    emit("updatingDatabase", 85, 0, database_paths.len());
    let skipped_dbs = backup_summary
        .as_ref()
        .map(|s| s.skipped_dbs.clone())
        .unwrap_or_default();
    let mut sqlite_rows_updated = match run_sqlite_repairs(
        &database_paths,
        &skipped_dbs,
        &repairs,
        &projectless,
        &non_root_ids,
        &attached_ids,
        &catalog_records,
        target_provider,
        false,
    ) {
        Ok((updated, lock_warnings)) => {
            // Never overwrite a database another process has opened since preflight.
            if strict && !lock_warnings.is_empty() {
                let backup = backup_summary.as_ref().map(|s| s.dir.display().to_string()).unwrap_or_default();
                return Err(format!("Session sync incomplete. Quit Codex and retry. Backup: {backup}. {}", lock_warnings.join("\n")));
            }
            warnings.extend(lock_warnings);
            updated.saturating_add(history_rows_updated)
        }
        Err(e) => {
            rollback_written(&written);
            if let Some(summary) = backup_summary.as_ref() {
                restore_thread_history_backup_rows(&summary.dir);
                // The sidebar transaction has not started; leave live preferences alone.
                let session_dbs: Vec<_> = summary.backed_up_dbs.iter()
                    .filter(|(path, _)| path != &settings_path).cloned().collect();
                restore_sqlite_databases(&session_dbs);
            }
            return Err(format!(
                "Failed to update session database; rollback attempted and backup retained: {e}"
            ));
        }
    };

    if sidebar_needed && backup_summary.as_ref().is_some_and(|s| {
        s.backed_up_dbs.iter().any(|(path, _)| path == &settings_path)
    }) {
        // Re-read inside the transaction so an intervening sidebar edit is preserved.
        match in_tx(&settings_path, "API sidebar synchronization", |tx| {
            let state = read_sqlite_project_state(tx)?;
            sync_api_sidebar(tx, &state, false)
        }) {
            Ok(n) => sqlite_rows_updated += n,
            Err(e) if strict => return Err(format!("Session metadata updated but API sidebar sync failed: {e}")),
            Err(e) => warnings.push(format!("Skipped API sidebar synchronization: {e}")),
        }
    }
    drop(coordination);
    // Normalize workspace paths in `.codex-global-state.json` if needed and backed up safely.
    if let Some(next_state) = global_state_plan {
        let can_write_global_state = backup_summary
            .as_ref()
            .is_some_and(|s| s.backed_up_global_state.is_some());
        if can_write_global_state {
            let gs_path = codex_home.join(GLOBAL_STATE_FILE);
            if let Err(e) = write_json_atomically(&gs_path, &Value::Object(next_state)) {
                if is_locked_error_message(&e) {
                    warnings.push(format!(
                        "Codex global state is in use; skipped workspace path normalization: {e}"
                    ));
                } else {
                    warnings.push(format!(
                        "Failed to normalize Codex global state workspace paths: {e}"
                    ));
                }
            }
        }
    }

    // Read the published files independently of the repair plan, including protected ancestors.
    emit("verifying", 90, 0, total);
    let final_paths = collect_rollout_files(codex_home)?;
    let checked_files = final_paths.len();
    if final_paths != rollout_paths {
        warnings.push("Session files changed during synchronization. Quit Codex and retry.".into());
    }
    let checks = par_map(&final_paths, REPAIR_WORKERS, |path| {
        matches!(scan_rollout_provider(path, target_provider),
            Ok(RolloutScanOutcome::Matched(r)) if !r.changed || r.is_subagent)
    }, phase_progress(&mut emit, "verifying", 90, 9, checked_files));
    let unresolved_files = final_paths.iter().zip(checks)
        .filter(|(_, ok)| !ok)
        .map(|(path, _)| path.to_string_lossy().into_owned()).collect();
    let mismatched_rows = match provider_mismatch_count(codex_home, target_provider, &rollout_subagents) {
        Ok(count) => Some(count),
        Err(error) => { warnings.push(error); None }
    };
    let backup_path = backup_summary.map(|s| s.dir);
    if backup_path.is_some() {
        prune_repair_backups(codex_home)?;
    }

    let encrypted_content_warning = encrypted_content_warning(&repairs, target_provider);
    emit("complete", 100, total, total);
    Ok(CodexSessionRepairResult {
        target_provider: target_provider.to_string(),
        checked_files, unresolved_files, mismatched_rows,
        changed_rollout_files: written.len(),
        sqlite_rows_updated,
        skipped_locked_files,
        backup_path: backup_path.map(|p| p.to_string_lossy().to_string()),
        encrypted_content_warning,
        warnings,
    })
}
