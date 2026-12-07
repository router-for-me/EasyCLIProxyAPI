use chrono::{Local, TimeZone};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{
    collect_ext_from_roots, env_path, for_each_jsonl_value, for_each_sqlite_row, is_sqlite_ext,
    read_sqlite_file, record_flat_usage, record_sample, row_u64, sanitize_model_name,
    sqlite_has_column, sqlite_table_exists, FileDelta, UsageCounter,
};

pub(super) fn read_custom_data_dir(home: &Path) -> Option<PathBuf> {
    let value: Value = serde_json::from_str(&fs::read_to_string(home.join(".zcode/v2/setting.json")).ok()?).ok()?;
    let dir = value.get("dataBaseDir")?.as_str()?.trim();
    let path = PathBuf::from(dir);
    (!dir.is_empty() && path.is_dir()).then_some(path)
}

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for custom in [env_path("ZCODE_DATA_BASE_DIR"), read_custom_data_dir(home)].into_iter().flatten() {
        dirs.extend([custom.join(".zcode/cli/db"), custom.join("cli/db"), custom.join("v2"), custom]);
    }
    let root = home.join(".zcode");
    dirs.extend([root.join("cli/db"), root.join("v2"), root.clone()]);
    let mut files: BTreeSet<PathBuf> = dirs.iter()
        .flat_map(|d| ["db.sqlite", "model_usage.db"].into_iter().map(|n| d.join(n)))
        .filter(|p| p.is_file()).collect();
    if files.is_empty() { files.extend(collect_ext_from_roots([root.join("sessions")], "jsonl")); }
    files.into_iter().collect()
}

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    if is_sqlite_ext(path) { return read_database(path, delta); }
    for_each_jsonl_value(path, &[b"usage"], |_, value| record_flat_usage(&value, path, delta, false, false, false))
}

pub(super) fn read_database(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    read_sqlite_file(path, "cpa-zcode", |conn| read_database_conn(conn, delta))
}

fn read_database_conn(conn: &Connection, delta: &mut FileDelta) -> Result<(), ()> {
    if !sqlite_table_exists(conn, "model_usage") { return Ok(()); }
    let duration_expr = if sqlite_has_column(conn, "model_usage", "duration_ms") { "duration_ms" } else { "NULL" };
    let status_expr = if sqlite_has_column(conn, "model_usage", "status") { "status" } else { "NULL" };
    let sql = format!(
        "SELECT started_at, coalesce(model_id, 'unknown'), coalesce(input_tokens, 0), coalesce(output_tokens, 0), \
                coalesce(cache_read_input_tokens, 0), coalesce(cache_creation_input_tokens, 0), \
                coalesce(reasoning_tokens, 0), coalesce(computed_total_tokens, 0), \
                {duration_expr}, {status_expr} \
         FROM model_usage \
         WHERE lower(coalesce(provider_id, '')) NOT LIKE 'account:%' AND lower(coalesce(provider_id, '')) NOT LIKE 'official%' \
         ORDER BY started_at ASC"
    );
    for_each_sqlite_row(
        conn,
        &sql,
        |r| {
            let duration_ms = r.get::<_, Option<i64>>(8).ok().flatten().or_else(|| {
                r.get::<_, Option<f64>>(8)
                    .ok()
                    .flatten()
                    .filter(|n| n.is_finite() && *n > 0.0 && *n <= i64::MAX as f64)
                    .map(|n| n.round() as i64)
            });
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                row_u64(r, 2),
                row_u64(r, 3),
                row_u64(r, 4),
                row_u64(r, 5),
                row_u64(r, 6),
                row_u64(r, 7),
                duration_ms,
                r.get::<_, Option<String>>(9).ok().flatten(),
            ))
        },
        |(started_at, model, input, output, cache_read, cache_creation, reasoning, computed_total, duration_ms, status)| {
            let Some(time) = Local.timestamp_millis_opt(started_at).single() else { return };
            let cr = cache_read.min(input);
            let fresh = input.saturating_sub(cr);
            let total = if computed_total > 0 { computed_total } else { fresh.saturating_add(output).saturating_add(cr).saturating_add(cache_creation) };
            if total == 0 { return; }
            let status_ok = !status.as_deref().map(str::trim).is_some_and(|s| {
                s.eq_ignore_ascii_case("error")
                    || s.eq_ignore_ascii_case("cancelled")
                    || s.eq_ignore_ascii_case("running")
            });
            let latency_ms = status_ok
                .then(|| duration_ms.filter(|&ms| ms > 0).map(|ms| ms as u64))
                .flatten();
            let counter = UsageCounter {
                input_tokens: fresh, output_tokens: output, cache_creation_tokens: cache_creation,
                cache_read_tokens: cr, reasoning_tokens: reasoning, total_tokens: total, samples: 1, ..Default::default()
            }.with_estimated_latency_ms(latency_ms);
            record_sample(delta, time, Some(sanitize_model_name(&model)), counter);
        },
    )
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use crate::agent_usage::add_counter;

    #[test]
    fn extracts_duration_ms_for_completed_rows_and_handles_legacy_schema() {
        let ts = Local.with_ymd_and_hms(2026, 11, 2, 14, 0, 0).unwrap().timestamp_millis();

        // 1. Modern schema with duration_ms, time_to_first_token_ms, and status
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE model_usage (
                id TEXT PRIMARY KEY, started_at INTEGER NOT NULL, model_id TEXT, provider_id TEXT,
                input_tokens INTEGER, output_tokens INTEGER, cache_read_input_tokens INTEGER,
                cache_creation_input_tokens INTEGER, reasoning_tokens INTEGER, computed_total_tokens INTEGER,
                duration_ms INTEGER, time_to_first_token_ms INTEGER, status TEXT
            );",
        )
        .unwrap();
        // Eligible completed row (must use full duration_ms=2400, not minus ttft=500)
        conn.execute(
            "INSERT INTO model_usage VALUES ('1', ?1, 'GLM-5.2', 'bigmodel', 1000, 350, 200, 0, 50, 1350, 2400, 500, 'completed')",
            [ts],
        )
        .unwrap();
        // Non-2xx status rows: tokens preserved, speed excluded
        conn.execute(
            "INSERT INTO model_usage VALUES ('2', ?1, 'GLM-5.2', 'bigmodel', 500, 300, 0, 0, 0, 800, 2000, 300, 'error')",
            [ts + 1000],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO model_usage VALUES ('3', ?1, 'GLM-5.2', 'bigmodel', 500, 300, 0, 0, 0, 800, 2000, 300, 'cancelled')",
            [ts + 2000],
        )
        .unwrap();
        // Below minimum duration (500ms < 1000ms): speed excluded
        conn.execute(
            "INSERT INTO model_usage VALUES ('4', ?1, 'GLM-5.2', 'bigmodel', 500, 300, 0, 0, 0, 800, 500, 100, 'completed')",
            [ts + 3000],
        )
        .unwrap();

        let mut delta = FileDelta::default();
        read_database_conn(&conn, &mut delta).unwrap();
        let mut total = UsageCounter::default();
        for c in delta.daily.values() {
            add_counter(&mut total, c);
        }
        assert_eq!(total.output_tokens, 350 + 300 + 300 + 300);
        assert_eq!(total.samples, 4);
        assert_eq!((total.speed_output_tokens, total.speed_generation_ms), (0, 0));
        assert_eq!((total.est_speed_output_tokens, total.est_speed_duration_ms), (350, 2400));

        // 2. Legacy schema without duration_ms/status columns still parses cleanly
        let legacy = Connection::open_in_memory().unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE model_usage (
                    id TEXT PRIMARY KEY, started_at INTEGER NOT NULL, model_id TEXT, provider_id TEXT,
                    input_tokens INTEGER, output_tokens INTEGER, cache_read_input_tokens INTEGER,
                    cache_creation_input_tokens INTEGER, reasoning_tokens INTEGER, computed_total_tokens INTEGER
                );",
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO model_usage VALUES ('1', ?1, 'GLM-5.2', 'bigmodel', 1000, 400, 0, 0, 0, 1400)",
                [ts],
            )
            .unwrap();
        let mut legacy_delta = FileDelta::default();
        read_database_conn(&legacy, &mut legacy_delta).unwrap();
        let mut legacy_total = UsageCounter::default();
        for c in legacy_delta.daily.values() {
            add_counter(&mut legacy_total, c);
        }
        assert_eq!(legacy_total.output_tokens, 400);
        assert_eq!((legacy_total.est_speed_output_tokens, legacy_total.est_speed_duration_ms), (0, 0));
    }
}
