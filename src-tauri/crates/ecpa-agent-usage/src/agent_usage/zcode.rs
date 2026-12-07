use chrono::{Local, TimeZone};
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{
    collect_ext_from_roots, env_path, for_each_jsonl_value, for_each_sqlite_row, is_sqlite_ext,
    read_sqlite_file, record_flat_usage, record_sample, row_u64, sanitize_model_name,
    sqlite_table_exists, FileDelta, UsageCounter,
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
    for_each_sqlite_row(
        conn,
        "SELECT started_at, coalesce(model_id, 'unknown'), coalesce(input_tokens, 0), coalesce(output_tokens, 0), \
                coalesce(cache_read_input_tokens, 0), coalesce(cache_creation_input_tokens, 0), \
                coalesce(reasoning_tokens, 0), coalesce(computed_total_tokens, 0) \
         FROM model_usage \
         WHERE lower(coalesce(provider_id, '')) NOT LIKE 'account:%' AND lower(coalesce(provider_id, '')) NOT LIKE 'official%' \
         ORDER BY started_at ASC",
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, row_u64(r, 2), row_u64(r, 3), row_u64(r, 4), row_u64(r, 5), row_u64(r, 6), row_u64(r, 7))),
        |(started_at, model, input, output, cache_read, cache_creation, reasoning, computed_total)| {
            let Some(time) = Local.timestamp_millis_opt(started_at).single() else { return };
            let cr = cache_read.min(input);
            let fresh = input.saturating_sub(cr);
            let total = if computed_total > 0 { computed_total } else { fresh.saturating_add(output).saturating_add(cr).saturating_add(cache_creation) };
            if total == 0 { return; }
            record_sample(delta, time, Some(sanitize_model_name(&model)), UsageCounter {
                input_tokens: fresh, output_tokens: output, cache_creation_tokens: cache_creation,
                cache_read_tokens: cr, reasoning_tokens: reasoning, total_tokens: total, samples: 1, ..Default::default()
            });
        },
    )
}
