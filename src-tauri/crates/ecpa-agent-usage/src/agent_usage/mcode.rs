use rusqlite::Connection;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::{
    collect_ext_from_roots, env_path, for_each_jsonl_value, is_non_empty_regular_file,
    is_sqlite_ext, is_transient_sqlite_error, local_from_epoch_ms, record_flat_usage,
    record_sample, sanitize_model_name, sqlite_table_exists, with_sqlite_readonly, FileDelta,
    UsageCounter,
};

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut files = BTreeSet::new();
    let data_dir = env_path("MINIMAX_DATA_DIR")
        .or_else(|| env_path("MAVIS_DATA_DIR"))
        .unwrap_or_else(|| home.join(".minimax"));
    let sqlite_path = data_dir.join("v2/sqlite/runtime-state.sqlite");
    if sqlite_path.is_file() {
        files.insert(sqlite_path);
    }
    files.extend(collect_ext_from_roots([home.join(".mcode/sessions")], "jsonl"));
    files.into_iter().collect()
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    if is_sqlite_ext(path) {
        if !is_non_empty_regular_file(path) {
            return Ok(());
        }
        return with_sqlite_readonly(path, "cpa-mcode", |conn| read_sqlite_conn(conn, delta));
    }
    for_each_jsonl_value(path, &[b"usage"], |_, value| {
        record_flat_usage(&value, path, delta, true, true, true);
    })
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
        Self {
            conn,
            rows_loaded: false,
            rows_cache: HashMap::new(),
            legacy_stmt: None,
            legacy_cache: HashMap::new(),
        }
    }

    /// Preloads all assistant history models in one query on first miss (eliminates N+1 SQL).
    fn lookup(&mut self, session_id: &str, ts: i64) -> Option<String> {
        if !self.rows_loaded {
            self.rows_loaded = true;
            if let Ok(mut stmt) = self.conn.prepare(
                "SELECT session_id, created_at_ms, json_extract(data_json, '$.model') \
                 FROM local_runtime_pi_history_rows WHERE role = 'assistant'",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?))
                }) {
                    for (sid, created, model) in rows.flatten() {
                        if let Some(m) = model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                            self.rows_cache.entry((sid, created)).or_insert(m);
                        }
                    }
                }
            }
        }
        if let Some(model) = self.rows_cache.get(&(session_id.to_string(), ts)) {
            return Some(model.clone());
        }
        if !self.legacy_cache.contains_key(session_id) {
            if self.legacy_stmt.is_none() {
                self.legacy_stmt = self
                    .conn
                    .prepare(
                        "SELECT json_extract(message.value, '$.timestamp'), json_extract(message.value, '$.model') \
                         FROM local_runtime_messages, json_each(pi_history_json) AS message \
                         WHERE session_id = ?1 AND json_extract(message.value, '$.role') = 'assistant'",
                    )
                    .ok();
            }
            let mut map = HashMap::new();
            if let Some(stmt) = self.legacy_stmt.as_mut() {
                if let Ok(rows) = stmt.query_map([session_id], |r| {
                    Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?))
                }) {
                    for (t, m) in rows.flatten() {
                        if let (Some(t), Some(m)) = (t, m.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())) {
                            map.insert(t, m);
                        }
                    }
                }
            }
            self.legacy_cache.insert(session_id.to_string(), map);
        }
        self.legacy_cache.get(session_id).and_then(|map| map.get(&ts).cloned())
    }
}

fn read_sqlite_conn(conn: &Connection, delta: &mut FileDelta) -> Result<(), ()> {
    if !sqlite_table_exists(conn, "local_runtime_token_usage") {
        return Ok(());
    }
    let mut history = HistoryModels::new(conn);
    let mut stmt = match conn.prepare(
        "SELECT session_id, model, ts, input_tokens, output_tokens, reasoning_tokens, \
                cache_read_tokens, cache_write_tokens, cost_usd \
         FROM local_runtime_token_usage ORDER BY id ASC",
    ) {
        Ok(s) => s,
        Err(e) if is_transient_sqlite_error(&e) => return Err(()),
        Err(_) => return Ok(()),
    };
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0).unwrap_or_default(),
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3).unwrap_or(0).max(0) as u64,
                r.get::<_, i64>(4).unwrap_or(0).max(0) as u64,
                r.get::<_, i64>(5).unwrap_or(0).max(0) as u64,
                r.get::<_, i64>(6).unwrap_or(0).max(0) as u64,
                r.get::<_, i64>(7).unwrap_or(0).max(0) as u64,
                r.get::<_, Option<f64>>(8).ok().flatten(),
            ))
        })
        .map_err(|_| ())?;

    for row in rows {
        let (sid, native_model, ts, input, output, reasoning, cache_read, cache_write, cost) = match row {
            Ok(tuple) => tuple,
            Err(e) if is_transient_sqlite_error(&e) => return Err(()),
            Err(_) => continue,
        };
        let Some(counter) = UsageCounter::new(input, output.saturating_add(reasoning), cache_read, cache_write, reasoning)
            .map(|c| c.with_cost(cost))
        else {
            continue;
        };
        let Some(time) = local_from_epoch_ms(ts) else { continue };
        let model = native_model
            .filter(|m| !m.trim().is_empty())
            .or_else(|| history.lookup(&sid, ts))
            .map(|m| sanitize_model_name(m.split_once('/').map_or(m.as_str(), |(_, r)| r)))
            .filter(|m| !m.is_empty());
        record_sample(delta, time, model, counter);
    }
    Ok(())
}
