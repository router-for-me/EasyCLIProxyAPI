use rusqlite::Connection;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::{
    collect_ext_from_roots, env_path, for_each_jsonl_value, for_each_sqlite_row, is_sqlite_ext,
    local_from_epoch_ms, read_sqlite_file, record_flat_usage, record_sample, row_u64, sanitize_opt,
    sqlite_has_column, sqlite_table_exists, FileDelta, UsageCounter,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut files = BTreeSet::new();
    let data_dir = env_path("MINIMAX_DATA_DIR").or_else(|| env_path("MAVIS_DATA_DIR")).unwrap_or_else(|| home.join(".minimax"));
    let sqlite_path = data_dir.join("v2/sqlite/runtime-state.sqlite");
    if sqlite_path.is_file() { files.insert(sqlite_path); }
    files.extend(collect_ext_from_roots([home.join(".mcode/sessions")], "jsonl"));
    files.into_iter().collect()
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    if is_sqlite_ext(path) {
        return read_sqlite_file(path, "cpa-mcode", |conn| read_sqlite_conn(conn, delta));
    }
    for_each_jsonl_value(path, &[b"usage"], |_, value| record_flat_usage(&value, path, delta, true, true, true))
}

struct HistoryModels<'a> {
    conn: &'a Connection,
    rows_loaded: bool,
    rows_cache: HashMap<(String, i64), String>,
    legacy_stmt: Option<rusqlite::Statement<'a>>,
    legacy_cache: HashMap<String, HashMap<i64, String>>,
}

impl<'a> HistoryModels<'a> {
    fn new(conn: &'a Connection) -> Self {
        Self { conn, rows_loaded: false, rows_cache: HashMap::new(), legacy_stmt: None, legacy_cache: HashMap::new() }
    }

    /// Preloads all assistant history models in one query on first miss (eliminates N+1 SQL).
    fn lookup(&mut self, session_id: &str, ts: i64) -> Option<String> {
        if !self.rows_loaded {
            self.rows_loaded = true;
            let _ = for_each_sqlite_row(
                self.conn,
                "SELECT session_id, created_at_ms, json_extract(data_json, '$.model') FROM local_runtime_pi_history_rows WHERE role = 'assistant'",
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?)),
                |(sid, created, model)| {
                    if let Some(m) = model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                        self.rows_cache.entry((sid, created)).or_insert(m);
                    }
                },
            );
        }
        if let Some(model) = self.rows_cache.get(&(session_id.to_string(), ts)) { return Some(model.clone()); }
        if !self.legacy_cache.contains_key(session_id) {
            if self.legacy_stmt.is_none() {
                self.legacy_stmt = self.conn.prepare(
                    "SELECT json_extract(message.value, '$.timestamp'), json_extract(message.value, '$.model') \
                     FROM local_runtime_messages, json_each(pi_history_json) AS message \
                     WHERE session_id = ?1 AND json_extract(message.value, '$.role') = 'assistant'",
                ).ok();
            }
            let mut map = HashMap::new();
            if let Some(stmt) = self.legacy_stmt.as_mut() {
                if let Ok(rows) = stmt.query_map([session_id], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?))) {
                    for (t, m) in rows.flatten() {
                        if let (Some(t), Some(m)) = (t, m.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())) { map.insert(t, m); }
                    }
                }
            }
            self.legacy_cache.insert(session_id.to_string(), map);
        }
        self.legacy_cache.get(session_id).and_then(|map| map.get(&ts).cloned())
    }
}

struct MessageTimings {
    by_tokens: HashMap<(String, u64, u64), Vec<(Option<String>, i64, Option<u64>)>>,
    has_turn_id: bool,
}

impl MessageTimings {
    /// Preloads assistant message request durations from `local_runtime_message_rows` in one query.
    /// Matches assistant rows by `(session_id, turn_id, created_at_ms >= ts, input_tokens, output_tokens)`.
    fn load(conn: &Connection) -> Result<Self, ()> {
        let mut by_tokens: HashMap<(String, u64, u64), Vec<(Option<String>, i64, Option<u64>)>> = HashMap::new();
        if !sqlite_table_exists(conn, "local_runtime_message_rows") {
            return Ok(Self { by_tokens, has_turn_id: false });
        }
        let has_turn_id = sqlite_has_column(conn, "local_runtime_message_rows", "turn_id");
        let turn_expr = if has_turn_id { "turn_id" } else { "NULL" };
        let sql = format!(
            "SELECT session_id, {turn_expr}, created_at_ms, \
                    json_extract(data_json, '$.usage.input_tokens'), \
                    json_extract(data_json, '$.usage.output_tokens'), \
                    json_extract(data_json, '$.usage.request_duration_ms') \
             FROM local_runtime_message_rows \
             WHERE role = 'assistant' \
               AND json_extract(data_json, '$.usage.input_tokens') IS NOT NULL \
               AND json_extract(data_json, '$.usage.output_tokens') IS NOT NULL \
             ORDER BY created_at_ms ASC"
        );
        let read_u64 = |r: &rusqlite::Row<'_>, idx: usize| -> Option<u64> {
            r.get::<_, Option<i64>>(idx)
                .ok()
                .flatten()
                .filter(|&v| v >= 0)
                .map(|v| v as u64)
                .or_else(|| {
                    r.get::<_, Option<f64>>(idx)
                        .ok()
                        .flatten()
                        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= u64::MAX as f64)
                        .map(|v| v.round() as u64)
                })
        };
        for_each_sqlite_row(
            conn,
            &sql,
            |r| {
                Ok((
                    r.get::<_, String>(0).unwrap_or_default(),
                    r.get::<_, Option<String>>(1).ok().flatten(),
                    r.get::<_, i64>(2)?,
                    read_u64(r, 3),
                    read_u64(r, 4),
                    r.get::<_, Option<f64>>(5).ok().flatten(),
                ))
            },
            |(sid, turn_id, created_at_ms, input, output, request_ms)| {
                let (Some(input), Some(output)) = (input, output) else { return };
                let duration = request_ms
                    .filter(|ms| ms.is_finite() && *ms > 0.0 && *ms <= u64::MAX as f64)
                    .map(|ms| ms.round() as u64);
                by_tokens
                    .entry((sid, input, output))
                    .or_default()
                    .push((turn_id, created_at_ms, duration));
            },
        )
        .map_err(|_| ())?;
        Ok(Self { by_tokens, has_turn_id })
    }

    fn lookup(&self, session_id: &str, turn_id: Option<&str>, ts: i64, input: u64, output: u64) -> Option<u64> {
        let entries = self.by_tokens.get(&(session_id.to_string(), input, output))?;
        entries
            .iter()
            .find(|(row_turn, created_at_ms, _)| {
                *created_at_ms >= ts
                    && (!self.has_turn_id
                        || match turn_id {
                            None => true,
                            Some(tid) => row_turn.as_deref() == Some(tid),
                        })
            })
            .and_then(|(_, _, duration)| *duration)
    }
}

fn read_sqlite_conn(conn: &Connection, delta: &mut FileDelta) -> Result<(), ()> {
    if !sqlite_table_exists(conn, "local_runtime_token_usage") { return Ok(()); }
    let mut history = HistoryModels::new(conn);
    let timings = MessageTimings::load(conn)?;
    let turn_expr = if sqlite_has_column(conn, "local_runtime_token_usage", "turn_id") {
        "turn_id"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT session_id, {turn_expr}, model, ts, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_write_tokens, cost_usd \
         FROM local_runtime_token_usage ORDER BY id ASC"
    );
    for_each_sqlite_row(
        conn,
        &sql,
        |r| Ok((
            r.get::<_, String>(0).unwrap_or_default(),
            r.get::<_, Option<String>>(1).ok().flatten(),
            r.get::<_, Option<String>>(2)?,
            r.get::<_, i64>(3)?,
            row_u64(r, 4),
            row_u64(r, 5),
            row_u64(r, 6),
            row_u64(r, 7),
            row_u64(r, 8),
            r.get::<_, Option<f64>>(9).ok().flatten(),
        )),
        |(sid, turn_id, native_model, ts, input, output, reasoning, cache_read, cache_write, cost)| {
            let latency_ms = timings.lookup(&sid, turn_id.as_deref(), ts, input, output);
            let Some(counter) = UsageCounter::new(input, output.saturating_add(reasoning), cache_read, cache_write, reasoning)
                .map(|c| c.with_cost(cost).with_estimated_latency_ms(latency_ms)) else { return };
            let Some(time) = local_from_epoch_ms(ts) else { return };
            let model = native_model.filter(|m| !m.trim().is_empty())
                .or_else(|| history.lookup(&sid, ts))
                .and_then(|m| sanitize_opt(m.split_once('/').map_or(m.as_str(), |(_, r)| r)));
            record_sample(delta, time, model, counter);
        },
    )
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use crate::agent_usage::add_counter;
    use chrono::{Local, TimeZone};

    #[test]
    fn extracts_request_duration_ms_matching_session_turn_and_tokens() {
        let ts = Local.with_ymd_and_hms(2026, 10, 29, 14, 0, 0).unwrap().timestamp_millis();
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE local_runtime_token_usage (
                id INTEGER PRIMARY KEY, session_id TEXT NOT NULL, turn_id TEXT, model TEXT, ts INTEGER NOT NULL,
                input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL, cache_write_tokens INTEGER NOT NULL, cost_usd REAL
            );
            CREATE TABLE local_runtime_message_rows (
                id INTEGER PRIMARY KEY, session_id TEXT NOT NULL, role TEXT NOT NULL, turn_id TEXT,
                created_at_ms INTEGER NOT NULL, data_json TEXT NOT NULL
            );",
        )
        .unwrap();

        // 1. Matches raw input/output while UsageCounter output includes reasoning (300 + 84 = 384),
        //    and uses request_duration_ms (16616), NOT decode_duration_ms (14595).
        conn.execute(
            "INSERT INTO local_runtime_token_usage VALUES (1, 's1', 't1', 'custom:p/k3', ?1, 12828, 300, 84, 0, 0, 0.0)",
            [ts],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json)
             VALUES ('s1', 'assistant', 't1', ?1, ?2)",
            rusqlite::params![
                ts + 16_610,
                r#"{"usage":{"input_tokens":12828,"output_tokens":300,"decode_duration_ms":14595,"request_duration_ms":16616}}"#
            ],
        )
        .unwrap();

        // 2. Same tokens in another turn ('t9') must NOT be picked for 't2'.
        conn.execute(
            "INSERT INTO local_runtime_token_usage VALUES (2, 's1', 't2', 'custom:p/k3', ?1, 797, 250, 0, 0, 0, 0.0)",
            [ts + 20_000],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json)
             VALUES ('s1', 'assistant', 't9', ?1, ?2)",
            rusqlite::params![
                ts + 21_000,
                r#"{"usage":{"input_tokens":797,"output_tokens":250,"decode_duration_ms":500,"request_duration_ms":1000}}"#
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json)
             VALUES ('s1', 'assistant', 't2', ?1, ?2)",
            rusqlite::params![
                ts + 28_880,
                r#"{"usage":{"input_tokens":797,"output_tokens":250,"decode_duration_ms":797,"request_duration_ms":8880}}"#
            ],
        )
        .unwrap();

        // 3. Matching message without request_duration_ms yields no timing (does not skip to later row).
        conn.execute(
            "INSERT INTO local_runtime_token_usage VALUES (3, 's1', 't3', 'custom:p/k3', ?1, 354, 210, 0, 0, 0, 0.0)",
            [ts + 40_000],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json)
             VALUES ('s1', 'assistant', 't3', ?1, ?2)",
            rusqlite::params![
                ts + 43_000,
                r#"{"usage":{"input_tokens":354,"output_tokens":210}}"#
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, turn_id, created_at_ms, data_json)
             VALUES ('s1', 'assistant', 't3', ?1, ?2)",
            rusqlite::params![
                ts + 50_000,
                r#"{"usage":{"input_tokens":354,"output_tokens":210,"request_duration_ms":4000}}"#
            ],
        )
        .unwrap();

        let mut delta = FileDelta::default();
        read_sqlite_conn(&conn, &mut delta).unwrap();
        let mut total = UsageCounter::default();
        for c in delta.daily.values() {
            add_counter(&mut total, c);
        }
        assert_eq!(total.output_tokens, 384 + 250 + 210);
        assert_eq!(total.samples, 3);
        assert_eq!((total.speed_output_tokens, total.speed_generation_ms), (0, 0));
        assert_eq!(
            (total.est_speed_output_tokens, total.est_speed_duration_ms),
            (384 + 250, 16_616 + 8_880)
        );

        // Asymmetric schema: token_usage has turn_id while message_rows lacks turn_id.
        let legacy_conn = Connection::open_in_memory().unwrap();
        legacy_conn.execute_batch(
            "CREATE TABLE local_runtime_token_usage (id INTEGER PRIMARY KEY, session_id TEXT, turn_id TEXT, model TEXT, ts INTEGER, input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER, cache_read_tokens INTEGER, cache_write_tokens INTEGER, cost_usd REAL);
             CREATE TABLE local_runtime_message_rows (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, created_at_ms INTEGER, data_json TEXT);",
        ).unwrap();
        legacy_conn.execute(
            "INSERT INTO local_runtime_token_usage VALUES (1, 's1', 't1', 'custom:p/k1', ?1, 300, 220, 0, 0, 0, 0.0)",
            [ts],
        ).unwrap();
        legacy_conn.execute(
            "INSERT INTO local_runtime_message_rows (session_id, role, created_at_ms, data_json) VALUES ('s1', 'assistant', ?1, ?2)",
            rusqlite::params![ts + 3_000, r#"{"usage":{"input_tokens":300,"output_tokens":220,"request_duration_ms":3200}}"#],
        ).unwrap();
        let mut legacy_delta = FileDelta::default();
        read_sqlite_conn(&legacy_conn, &mut legacy_delta).unwrap();
        let legacy_total: UsageCounter = legacy_delta.daily.values().fold(UsageCounter::default(), |mut acc, c| { add_counter(&mut acc, c); acc });
        assert_eq!((legacy_total.est_speed_output_tokens, legacy_total.est_speed_duration_ms), (220, 3_200));
    }
}
