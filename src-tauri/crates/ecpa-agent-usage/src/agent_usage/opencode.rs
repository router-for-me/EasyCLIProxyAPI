use rusqlite::Connection;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::{
    env_path, estimated_latency_ms, extract_standard_tokens, first_cost, first_counter,
    for_each_sqlite_row, local_from_epoch_ms, model_opt, read_sqlite_file, record_sample,
    sample_time, sqlite_has_column, sqlite_table_exists, string_field, FileDelta, UsageCounter,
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

    let latency_ms = value.pointer("/time/created").and_then(Value::as_i64).filter(|&start| start > 0).and_then(|start_ms| {
        let end_ms = value.pointer("/time/streamed").and_then(Value::as_i64)
            .filter(|&end| end > start_ms)
            .or_else(|| value.pointer("/time/completed").and_then(Value::as_i64))?;
        estimated_latency_ms(start_ms, end_ms)
    });
    let counter = UsageCounter::new(input, output.saturating_add(reasoning), cache_read, cache_write, reasoning)?
        .with_cost(first_cost(obj, &["cost", "costUSD", "cost_usd"]))
        .with_estimated_latency_ms(latency_ms);
    let model = model_opt(string_field(obj, &["modelID", "modelId", "model"])
        .or_else(|| obj.get("model").and_then(Value::as_object).and_then(|m| string_field(m, &["modelID", "modelId", "id"]))));
    let time = value.pointer("/time/completed").and_then(Value::as_i64)
        .or_else(|| value.pointer("/time/created").and_then(Value::as_i64))
        .or(row_created).and_then(local_from_epoch_ms).or_else(|| sample_time(value, path))?;
    Some((counter, model, time))
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    #[test]
    fn prefers_time_streamed_and_falls_back_to_time_completed() {
        let dir = std::env::temp_dir().join(format!("ecpa-opencode-speed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("opencode.db");
        let base_ms = chrono::Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap().timestamp_millis();

        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE message (id TEXT PRIMARY KEY, time_updated INTEGER, time_created INTEGER, data TEXT);").unwrap();
        // m1: has time.streamed (+4000ms) earlier than time.completed (+15000ms with tools) -> uses 4000ms; output+reasoning = 250
        let m1 = json!({
            "role": "assistant", "modelID": "claude-sonnet-4-5",
            "time": {"created": base_ms, "streamed": base_ms + 4_000, "completed": base_ms + 15_000},
            "tokens": {"input": 500, "output": 180, "reasoning": 70, "cache": {"read": 100, "write": 0}}
        });
        // m2: no time.streamed -> falls back to time.completed - time.created (6000ms)
        let m2 = json!({
            "role": "assistant", "modelID": "claude-sonnet-4-5",
            "time": {"created": base_ms + 20_000, "completed": base_ms + 26_000},
            "tokens": {"input": 300, "output": 300, "reasoning": 0}
        });
        // m3: inverted time.streamed (< created) -> falls back to time.completed (+3000ms)
        let m3 = json!({
            "role": "assistant", "modelID": "claude-sonnet-4-5",
            "time": {"created": base_ms + 30_000, "streamed": base_ms + 29_000, "completed": base_ms + 33_000},
            "tokens": {"input": 200, "output": 200, "reasoning": 0}
        });
        conn.execute(
            "INSERT INTO message VALUES ('m1', 1, ?1, ?2), ('m2', 2, ?1, ?3), ('m3', 3, ?1, ?4)",
            (base_ms, m1.to_string(), m2.to_string(), m3.to_string()),
        ).unwrap();
        drop(conn);

        let mut delta = FileDelta::default();
        read_file(&db, &mut delta).unwrap();
        let c = delta.daily.get(&("2026-10-29".into(), "claude-sonnet-4-5".into())).unwrap();
        assert_eq!(c.output_tokens, 750);
        assert_eq!(c.est_speed_output_tokens, 750);
        assert_eq!(c.est_speed_duration_ms, 13_000);
        assert_eq!((c.speed_output_tokens, c.speed_generation_ms), (0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
