use rusqlite::Connection;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::{
    env_path, extract_standard_tokens, first_cost, first_counter, for_each_sqlite_row,
    local_from_epoch_ms, model_opt, read_sqlite_file, record_sample, sample_time,
    sqlite_has_column, sqlite_table_exists, string_field, FileDelta, UsageCounter,
    MAX_JSON_LINE_BYTES,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(p) = env_path("OPENCODE_DB") { candidates.push(p); }
    candidates.extend(["XDG_DATA_HOME", "APPDATA", "LOCALAPPDATA"].into_iter().filter_map(env_path).map(|b| b.join("opencode/opencode.db")));
    candidates.extend([home.join(".local/share/opencode/opencode.db"), home.join(".opencode/opencode.db")]);
    candidates.into_iter().filter(|p| p.is_file()).collect::<BTreeSet<_>>().into_iter().collect()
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
    read_sqlite_file(path, "cpa-opencode", |conn| read_database(conn, path, delta))
}

fn read_database(conn: &Connection, path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let mut rows = Vec::new();
    for (table, is_v2) in [("message", false), ("session_message", true)] {
        if sqlite_table_exists(conn, table) { query_schema_rows(conn, table, is_v2, &mut rows)?; }
    }
    if rows.is_empty() { return Ok(()); }

    let (mut keyed, mut unkeyed) = (HashMap::<String, RawRow>::new(), Vec::new());
    for row in rows {
        if let Some(id) = row.id.clone().filter(|s| !s.is_empty()) {
            if !keyed.get(&id).is_some_and(|p| (p.time_updated, p.is_v2) >= (row.time_updated, row.is_v2)) {
                keyed.insert(id, row);
            }
        } else { unkeyed.push(row); }
    }
    for row in keyed.into_values().chain(unkeyed) {
        if row.data.len() > MAX_JSON_LINE_BYTES { continue; }
        let Ok(value) = serde_json::from_str::<Value>(&row.data) else { continue };
        if let Some((counter, model, time)) = extract_opencode_message(&value, row.is_v2, row.v2_type.as_deref(), row.time_created, path) {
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
    let (type_col, type_filter) = if has_type { ("type", "AND type IN ('assistant', 'compaction')") } else { ("NULL", "") };
    // Push token/usage prefilter into SQL so non-usage user/tool payloads are skipped before allocation.
    let sql = format!(
        "SELECT {id_col}, {upd_col}, {crt_col}, {type_col}, data FROM {table} \
         WHERE length(data) <= {MAX_JSON_LINE_BYTES} {type_filter} \
         AND (instr(data, '\"tokens\"') > 0 OR instr(data, '\"usage\"') > 0)"
    );
    for_each_sqlite_row(
        conn, &sql,
        |r| Ok(RawRow {
            id: r.get::<_, Option<String>>(0)?,
            time_updated: r.get::<_, i64>(1).unwrap_or(0),
            time_created: r.get::<_, Option<i64>>(2).ok().flatten(),
            is_v2,
            v2_type: r.get::<_, Option<String>>(3).ok().flatten(),
            data: r.get::<_, String>(4)?,
        }),
        |r| out.push(r),
    )
}

fn extract_opencode_message(
    value: &Value, is_v2: bool, v2_type: Option<&str>, row_created: Option<i64>, path: &Path,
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
        if role != "assistant" || (obj.get("time").is_some_and(Value::is_object) && value.pointer("/time/completed").and_then(Value::as_i64).is_none() && obj.get("finish").is_none()) {
            return None;
        }
    }
    let tokens = obj.get("tokens").or_else(|| obj.get("usage")).and_then(Value::as_object)?;
    let (input, output, flat_cr, flat_cw, reasoning) = extract_standard_tokens(tokens);
    let cache = tokens.get("cache").and_then(Value::as_object);
    let cache_read = cache.and_then(|c| first_counter(c, &["read"])).unwrap_or(flat_cr);
    let cache_write = cache.and_then(|c| first_counter(c, &["write"])).unwrap_or(flat_cw);

    let counter = UsageCounter::new(input, output.saturating_add(reasoning), cache_read, cache_write, reasoning)?
        .with_cost(first_cost(obj, &["cost", "costUSD", "cost_usd"]));
    let model = model_opt(string_field(obj, &["modelID", "modelId", "model"])
        .or_else(|| obj.get("model").and_then(Value::as_object).and_then(|m| string_field(m, &["modelID", "modelId", "id"]))));
    let time = value.pointer("/time/completed").and_then(Value::as_i64)
        .or_else(|| value.pointer("/time/created").and_then(Value::as_i64))
        .or(row_created).and_then(local_from_epoch_ms).or_else(|| sample_time(value, path))?;
    Some((counter, model, time))
}
