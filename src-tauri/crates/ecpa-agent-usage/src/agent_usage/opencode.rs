use rusqlite::Connection;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::{
    env_path, first_cost, first_counter, is_non_empty_regular_file, is_transient_sqlite_error,
    local_from_epoch_ms, model_opt, record_sample, sample_time, sqlite_has_column,
    sqlite_table_exists, string_field, with_sqlite_readonly, FileDelta, UsageCounter,
    MAX_JSON_LINE_BYTES,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut candidates = BTreeSet::new();
    let mut push_if_file = |p: PathBuf| {
        if p.is_file() {
            candidates.insert(p);
        }
    };
    if let Some(p) = env_path("OPENCODE_DB") { push_if_file(p); }
    for env_key in ["XDG_DATA_HOME", "APPDATA", "LOCALAPPDATA"] {
        if let Some(base) = env_path(env_key) {
            push_if_file(base.join("opencode/opencode.db"));
        }
    }
    push_if_file(home.join(".local/share/opencode/opencode.db"));
    push_if_file(home.join(".opencode/opencode.db"));
    candidates.into_iter().collect()
}

struct RawRow {
    id: Option<String>,
    time_updated: i64,
    time_created: Option<i64>,
    is_v2: bool,
    v2_type: Option<String>,
    data: String,
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    if !is_non_empty_regular_file(path) {
        return Ok(());
    }
    with_sqlite_readonly(path, "cpa-opencode", |conn| read_database(conn, path, delta))
}

fn read_database(conn: &Connection, path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let has_v1 = sqlite_table_exists(conn, "message");
    let has_v2 = sqlite_table_exists(conn, "session_message");
    if !has_v1 && !has_v2 {
        return Ok(());
    }
    let mut rows = Vec::new();
    if has_v1 {
        query_schema_rows(conn, "message", false, &mut rows)?;
    }
    if has_v2 {
        query_schema_rows(conn, "session_message", true, &mut rows)?;
    }

    let mut keyed: HashMap<String, RawRow> = HashMap::new();
    let mut unkeyed = Vec::new();
    for row in rows {
        if let Some(id) = row.id.clone().filter(|s| !s.is_empty()) {
            if !keyed.get(&id).is_some_and(|p| (p.time_updated, p.is_v2) >= (row.time_updated, row.is_v2)) {
                keyed.insert(id, row);
            }
        } else {
            unkeyed.push(row);
        }
    }

    for row in keyed.into_values().chain(unkeyed) {
        if row.data.len() > MAX_JSON_LINE_BYTES {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&row.data) else { continue };
        if let Some((counter, model, time)) =
            extract_opencode_message(&value, row.is_v2, row.v2_type.as_deref(), row.time_created, path)
        {
            record_sample(delta, time, model, counter);
        }
    }
    Ok(())
}

fn query_schema_rows(conn: &Connection, table: &str, is_v2: bool, out: &mut Vec<RawRow>) -> Result<(), ()> {
    let id_col = if sqlite_has_column(conn, table, "id") { "id" } else { "NULL" };
    let upd_col = if sqlite_has_column(conn, table, "time_updated") { "COALESCE(time_updated, 0)" } else { "0" };
    let crt_col = if sqlite_has_column(conn, table, "time_created") { "time_created" } else { "NULL" };
    let has_type = is_v2 && sqlite_has_column(conn, table, "type");
    let type_col = if has_type { "type" } else { "NULL" };
    let type_filter = if has_type { "AND type IN ('assistant', 'compaction')" } else { "" };
    // Push token/usage prefilter into SQL so non-usage user/tool payloads are skipped before allocation.
    let sql = format!(
        "SELECT {id_col}, {upd_col}, {crt_col}, {type_col}, data FROM {table} \
         WHERE length(data) <= {MAX_JSON_LINE_BYTES} {type_filter} \
         AND (instr(data, '\"tokens\"') > 0 OR instr(data, '\"usage\"') > 0)"
    );
    let mut stmt = match conn.prepare(&sql) {
        Ok(s) => s,
        Err(e) if is_transient_sqlite_error(&e) => return Err(()),
        Err(_) => return Ok(()),
    };
    let iter = stmt
        .query_map([], |r| {
            Ok(RawRow {
                id: r.get::<_, Option<String>>(0)?,
                time_updated: r.get::<_, i64>(1).unwrap_or(0),
                time_created: r.get::<_, Option<i64>>(2).ok().flatten(),
                is_v2,
                v2_type: r.get::<_, Option<String>>(3).ok().flatten(),
                data: r.get::<_, String>(4)?,
            })
        })
        .map_err(|_| ())?;
    for item in iter {
        match item {
            Ok(r) => out.push(r),
            Err(e) if is_transient_sqlite_error(&e) => return Err(()),
            Err(_) => continue,
        }
    }
    Ok(())
}

fn extract_opencode_message(
    value: &Value,
    is_v2: bool,
    v2_type: Option<&str>,
    row_created: Option<i64>,
    path: &Path,
) -> Option<(UsageCounter, Option<String>, chrono::DateTime<chrono::Local>)> {
    let obj = value.as_object()?;
    if is_v2 {
        match v2_type.or_else(|| obj.get("type").and_then(Value::as_str)) {
            Some("assistant") if value.pointer("/time/completed").and_then(Value::as_i64).is_none() => return None,
            Some("compaction") if !matches!(obj.get("status").and_then(Value::as_str), Some("completed" | "failed")) => return None,
            Some("assistant" | "compaction") | None => {}
            Some(_) => return None,
        }
    } else if let Some(role) = obj.get("role").and_then(Value::as_str) {
        if role != "assistant" {
            return None;
        }
        if obj.get("time").is_some_and(Value::is_object)
            && value.pointer("/time/completed").and_then(Value::as_i64).is_none()
            && obj.get("finish").is_none()
        {
            return None;
        }
    }

    let tokens = obj.get("tokens").or_else(|| obj.get("usage")).and_then(Value::as_object)?;
    let input = first_counter(tokens, &["input", "input_tokens", "inputTokens"]).unwrap_or(0);
    let output = first_counter(tokens, &["output", "output_tokens", "outputTokens"]).unwrap_or(0);
    let reasoning = first_counter(tokens, &["reasoning", "reasoning_tokens", "reasoningTokens"]).unwrap_or(0);
    let cache = tokens.get("cache").and_then(Value::as_object);
    let cache_read = cache.and_then(|c| first_counter(c, &["read"]))
        .or_else(|| first_counter(tokens, &["cache_read", "cacheRead", "cache_read_tokens"])).unwrap_or(0);
    let cache_write = cache.and_then(|c| first_counter(c, &["write"]))
        .or_else(|| first_counter(tokens, &["cache_write", "cacheWrite", "cache_creation_tokens"])).unwrap_or(0);

    let counter = UsageCounter::new(input, output.saturating_add(reasoning), cache_read, cache_write, reasoning)?
        .with_cost(first_cost(obj, &["cost", "costUSD", "cost_usd"]));
    let model = model_opt(
        string_field(obj, &["modelID", "modelId", "model"]).or_else(|| {
            obj.get("model").and_then(Value::as_object).and_then(|m| string_field(m, &["modelID", "modelId", "id"]))
        }),
    );
    let time = value.pointer("/time/completed").and_then(Value::as_i64)
        .or_else(|| value.pointer("/time/created").and_then(Value::as_i64))
        .or(row_created)
        .and_then(local_from_epoch_ms)
        .or_else(|| sample_time(value, path))?;
    Some((counter, model, time))
}
