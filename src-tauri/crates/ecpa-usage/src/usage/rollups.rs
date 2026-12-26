use std::collections::{BTreeMap, HashMap};
use chrono::{Local, TimeZone, Timelike};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension, Row};

use super::{
    api_key_category_label, build_usage_filter, db_err, from_sql_i64, load_model_price_index,
    parse_timestamp_millis, query_vec, query_window_minutes, sorted_usage_categories,
    sum_usage_cost_indexed, usage_api_key_labels, usage_source_display, usage_upstream_label,
    CostTokens, GuiConfigFile, UsageAnalysis, UsageCategory, UsageCostGroup, UsageOverview,
    UsageQuery, UsageSqlFilter, UsageTimelineModel, UsageTimelinePoint, UsageUpstream,
    GROK_47_LONG_CONTEXT_INPUT_TOKEN_THRESHOLD, GROK_47_MODEL_SQL,
    LONG_CONTEXT_INPUT_TOKEN_THRESHOLD, TPS_MIN_GENERATION_MS, USAGE_DISPLAY_MODEL_SQL,
    USAGE_UPSTREAM_SQL,
};

pub(super) const ROLLUP_CHECKPOINT_NAME: &str = "usage_rollups_v2";
const LEGACY_ROLLUP_CHECKPOINT_NAME: &str = "usage_rollups_v1";
const BUCKET_30M_MS: i64 = 1_800_000;
const BUCKET_ANALYSIS_MS: i64 = 21_600_000;

pub(super) const ROLLUP_TABLES_AND_INDEXES_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS idx_usage_events_display_model_nocase ON usage_events(COALESCE(NULLIF(TRIM(alias), ''), NULLIF(TRIM(model), ''), 'unknown') COLLATE NOCASE, timestamp_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_usage_events_provider_nocase ON usage_events(provider COLLATE NOCASE, timestamp_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_usage_events_source_nocase ON usage_events(source COLLATE NOCASE, timestamp_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_usage_events_api_key_nocase ON usage_events(api_key_hash COLLATE NOCASE, timestamp_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_usage_events_upstream ON usage_events(CASE WHEN TRIM(auth_index) != '' THEN 'auth:' || TRIM(auth_index) ELSE 'provider:' || TRIM(provider) END, timestamp_ms DESC, id DESC);
CREATE TABLE IF NOT EXISTS usage_rollups_30m (
    bucket_30m INTEGER NOT NULL, fallback_hour TEXT NOT NULL, display_model TEXT NOT NULL,
    model TEXT NOT NULL, alias TEXT NOT NULL, provider TEXT NOT NULL,
    service_tier TEXT NOT NULL, response_service_tier TEXT NOT NULL, executor_type TEXT NOT NULL,
    auth_type TEXT NOT NULL, failed INTEGER NOT NULL, canceled INTEGER NOT NULL,
    requests INTEGER NOT NULL DEFAULT 0, input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0, cache_read_tokens INTEGER NOT NULL DEFAULT 0, cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
    total_tokens INTEGER NOT NULL DEFAULT 0, latency_ms_sum INTEGER NOT NULL DEFAULT 0,
    tps_out_latency INTEGER NOT NULL DEFAULT 0, tps_dur_latency INTEGER NOT NULL DEFAULT 0, tps_cnt_latency INTEGER NOT NULL DEFAULT 0,
    tps_out_ttft INTEGER NOT NULL DEFAULT 0, tps_dur_ttft INTEGER NOT NULL DEFAULT 0, tps_cnt_ttft INTEGER NOT NULL DEFAULT 0,
    long_input_tokens INTEGER NOT NULL DEFAULT 0, long_output_tokens INTEGER NOT NULL DEFAULT 0,
    long_cache_read_tokens INTEGER NOT NULL DEFAULT 0, long_cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
    min_ts INTEGER NOT NULL, max_ts INTEGER NOT NULL,
    PRIMARY KEY (bucket_30m, fallback_hour, display_model, model, alias, provider, service_tier, response_service_tier, executor_type, auth_type, failed, canceled)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS usage_rollups_analysis (
    bucket_hour INTEGER NOT NULL, dim INTEGER NOT NULL, k1 TEXT NOT NULL, k2 TEXT NOT NULL, k3 TEXT NOT NULL,
    failed INTEGER NOT NULL, canceled INTEGER NOT NULL, requests INTEGER NOT NULL DEFAULT 0,
    tokens INTEGER NOT NULL DEFAULT 0, extra1 TEXT NOT NULL DEFAULT '', extra2 TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (bucket_hour, dim, k1, k2, k3, failed, canceled)
) WITHOUT ROWID;
"#;

pub(super) const ROLLUP_TRIGGERS_SQL: &str = r#"
DROP TRIGGER IF EXISTS trg_usage_events_rollup_dirty_del;
DROP TRIGGER IF EXISTS trg_usage_events_rollup_dirty_upd;
CREATE TRIGGER trg_usage_events_rollup_dirty_del AFTER DELETE ON usage_events
WHEN EXISTS (SELECT 1 FROM usage_aggregation_checkpoints WHERE name = 'usage_rollups_v2' AND last_usage_event_id >= 0)
BEGIN UPDATE usage_aggregation_checkpoints SET last_usage_event_id = -1, updated_at = '' WHERE name = 'usage_rollups_v2'; END;
CREATE TRIGGER trg_usage_events_rollup_dirty_upd AFTER UPDATE ON usage_events
WHEN EXISTS (SELECT 1 FROM usage_aggregation_checkpoints WHERE name = 'usage_rollups_v2' AND last_usage_event_id >= 0)
BEGIN UPDATE usage_aggregation_checkpoints SET last_usage_event_id = -1, updated_at = '' WHERE name = 'usage_rollups_v2'; END;
"#;

const ROLLUP_30M_COLS: &str = "\
    bucket_30m, fallback_hour, display_model, model, alias, provider, service_tier, response_service_tier, \
    executor_type, auth_type, failed, canceled, requests, input_tokens, output_tokens, reasoning_tokens, \
    cache_read_tokens, cache_creation_tokens, total_tokens, latency_ms_sum, tps_out_latency, tps_dur_latency, \
    tps_cnt_latency, tps_out_ttft, tps_dur_ttft, tps_cnt_ttft, long_input_tokens, long_output_tokens, \
    long_cache_read_tokens, long_cache_creation_tokens, min_ts, max_ts";

pub(super) fn ensure_usage_rollup_triggers(connection: &Connection) -> Result<(), String> {
    connection.execute_batch(ROLLUP_TRIGGERS_SQL).map_err(db_err("Failed to initialize SQLite usage rollup triggers"))
}

pub(super) fn clear_usage_rollups(connection: &Connection) -> Result<(), String> {
    connection.execute_batch(
        "DELETE FROM usage_rollups_30m; DELETE FROM usage_rollups_analysis; \
         DELETE FROM usage_aggregation_checkpoints WHERE name = 'usage_rollups_v1'; \
         INSERT INTO usage_aggregation_checkpoints (name, last_usage_event_id, updated_at) VALUES ('usage_rollups_v2', -1, '') \
         ON CONFLICT(name) DO UPDATE SET last_usage_event_id = -1, updated_at = '';",
    ).map_err(db_err("Failed to clear usage rollup tables"))
}

fn long_ctx_sql() -> String {
    format!("input_tokens > {LONG_CONTEXT_INPUT_TOKEN_THRESHOLD} OR (input_tokens > {GROK_47_LONG_CONTEXT_INPUT_TOKEN_THRESHOLD} AND {GROK_47_MODEL_SQL})")
}

fn rollup_30m_select_sql(where_clause: &str, use_sql_local_bucket: bool) -> String {
    let lc = long_ctx_sql();
    let lat = "failed = 0 AND canceled = 0 AND generate != 0 AND output_tokens > 0 AND latency_ms > 0";
    let ttft = format!("failed = 0 AND canceled = 0 AND generate != 0 AND output_tokens > 0 AND ttft_ms IS NOT NULL AND ttft_ms > 0 AND latency_ms > ttft_ms AND latency_ms - ttft_ms >= {TPS_MIN_GENERATION_MS}");
    let (b_col, fh_col) = if use_sql_local_bucket {
        ("-2".to_string(), "CASE WHEN timestamp_ms > 0 THEN strftime('%Y-%m-%d-%H-', datetime(timestamp_ms / 1000, 'unixepoch', 'localtime')) || CASE WHEN CAST(strftime('%M', datetime(timestamp_ms / 1000, 'unixepoch', 'localtime')) AS INTEGER) < 30 THEN '00' ELSE '30' END ELSE local_hour || '-00' END")
    } else {
        (format!("CASE WHEN timestamp_ms > 0 THEN timestamp_ms / {BUCKET_30M_MS} ELSE -1 END"), "CASE WHEN timestamp_ms > 0 THEN '' ELSE local_hour END")
    };
    format!(
        "SELECT {b_col}, {fh_col}, {USAGE_DISPLAY_MODEL_SQL}, model, alias, provider, service_tier, response_service_tier, executor_type, auth_type, \
         CASE WHEN failed != 0 THEN 1 ELSE 0 END, CASE WHEN canceled != 0 THEN 1 ELSE 0 END, COUNT(*), \
         COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(reasoning_tokens),0), \
         COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_creation_tokens),0), COALESCE(SUM(total_tokens),0), COALESCE(SUM(latency_ms),0), \
         COALESCE(SUM(CASE WHEN {lat} THEN output_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN {lat} THEN latency_ms ELSE 0 END),0), COALESCE(SUM(CASE WHEN {lat} THEN 1 ELSE 0 END),0), \
         COALESCE(SUM(CASE WHEN {ttft} THEN output_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN {ttft} THEN latency_ms - ttft_ms ELSE 0 END),0), COALESCE(SUM(CASE WHEN {ttft} THEN 1 ELSE 0 END),0), \
         COALESCE(SUM(CASE WHEN ({lc}) THEN input_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN ({lc}) THEN output_tokens ELSE 0 END),0), \
         COALESCE(SUM(CASE WHEN ({lc}) THEN cache_read_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN ({lc}) THEN cache_creation_tokens ELSE 0 END),0), \
         MIN(timestamp_ms), MAX(timestamp_ms) FROM usage_events{where_clause} GROUP BY 1,2,3,4,5,6,7,8,9,10,11,12"
    )
}

fn rollup_analysis_dim_sql(dim: i64, where_clause: &str) -> String {
    let (k1, k2, k3, e1, e2) = match dim {
        0 => (USAGE_DISPLAY_MODEL_SQL, "''", "''", "''", "''"),
        1 => ("COALESCE(NULLIF(TRIM(provider), ''), 'Unknown Provider')", "''", "''", "''", "''"),
        2 => ("TRIM(source)", "provider", "TRIM(auth_index)", "MAX(source)", "''"),
        _ => ("COALESCE(NULLIF(TRIM(api_key_hash), ''), 'Unrecorded key')", "''", "''", "MAX(TRIM(api_key_remark))", "MAX(TRIM(api_key_display))"),
    };
    format!(
        "SELECT CASE WHEN timestamp_ms > 0 THEN timestamp_ms / {BUCKET_ANALYSIS_MS} ELSE -1 END, {dim}, {k1}, {k2}, {k3}, \
         CASE WHEN failed != 0 THEN 1 ELSE 0 END, CASE WHEN canceled != 0 THEN 1 ELSE 0 END, COUNT(*), COALESCE(SUM(total_tokens),0), {e1}, {e2} \
         FROM usage_events{where_clause} GROUP BY 1,3,4,5,6,7"
    )
}

pub(super) fn sync_usage_rollups(connection: &Connection) -> Result<bool, String> {
    let Ok(max_id) = connection.query_row("SELECT COALESCE(MAX(id), 0) FROM usage_events", [], |r| r.get::<_, i64>(0)) else { return Ok(false); };
    let Ok(checkpoint) = connection.query_row("SELECT last_usage_event_id FROM usage_aggregation_checkpoints WHERE name = ?1", params![ROLLUP_CHECKPOINT_NAME], |r| r.get::<_, i64>(0)).optional() else { return Ok(false); };
    if checkpoint == Some(max_id) && max_id >= 0 { return Ok(true); }
    let use_immediate = connection.is_autocommit();
    if connection.execute_batch(if use_immediate { "BEGIN IMMEDIATE" } else { "SAVEPOINT usage_rollup_sync" }).is_err() {
        return Ok(false);
    }
    let res = (|| -> rusqlite::Result<()> {
        let max_id = connection.query_row("SELECT COALESCE(MAX(id), 0) FROM usage_events", [], |r| r.get::<_, i64>(0))?;
        let checkpoint = connection.query_row("SELECT last_usage_event_id FROM usage_aggregation_checkpoints WHERE name = ?1", params![ROLLUP_CHECKPOINT_NAME], |r| r.get::<_, i64>(0)).optional()?;
        if checkpoint == Some(max_id) && max_id >= 0 { return Ok(()); }
        let need_rebuild = !matches!(checkpoint, Some(id) if id >= 0 && id <= max_id);
        let from_id = if need_rebuild { 0 } else { checkpoint.unwrap_or(0) };
        if need_rebuild {
            connection.execute("DELETE FROM usage_rollups_30m", [])?;
            connection.execute("DELETE FROM usage_rollups_analysis", [])?;
            connection.execute("DELETE FROM usage_aggregation_checkpoints WHERE name = ?1", params![LEGACY_ROLLUP_CHECKPOINT_NAME])?;
        }
        if max_id > from_id {
            let sum_cols = [
                "requests", "input_tokens", "output_tokens", "reasoning_tokens", "cache_read_tokens", "cache_creation_tokens",
                "total_tokens", "latency_ms_sum", "tps_out_latency", "tps_dur_latency", "tps_cnt_latency", "tps_out_ttft",
                "tps_dur_ttft", "tps_cnt_ttft", "long_input_tokens", "long_output_tokens", "long_cache_read_tokens", "long_cache_creation_tokens",
            ].iter().map(|c| format!("{c}=usage_rollups_30m.{c}+excluded.{c}")).collect::<Vec<_>>().join(",");
            let upsert_30m = format!(
                "INSERT INTO usage_rollups_30m ({ROLLUP_30M_COLS}) {} \
                 ON CONFLICT(bucket_30m,fallback_hour,display_model,model,alias,provider,service_tier,response_service_tier,executor_type,auth_type,failed,canceled) \
                 DO UPDATE SET {sum_cols},min_ts=MIN(usage_rollups_30m.min_ts,excluded.min_ts),max_ts=MAX(usage_rollups_30m.max_ts,excluded.max_ts)",
                rollup_30m_select_sql(" WHERE id > ?1 AND id <= ?2", false)
            );
            connection.prepare_cached(&upsert_30m)?.execute(params![from_id, max_id])?;
            for dim in 0..4 {
                let upsert = format!(
                    "INSERT INTO usage_rollups_analysis (bucket_hour,dim,k1,k2,k3,failed,canceled,requests,tokens,extra1,extra2) {} \
                     ON CONFLICT(bucket_hour,dim,k1,k2,k3,failed,canceled) DO UPDATE SET \
                     requests=usage_rollups_analysis.requests+excluded.requests,tokens=usage_rollups_analysis.tokens+excluded.tokens, \
                     extra1=MAX(usage_rollups_analysis.extra1,excluded.extra1),extra2=MAX(usage_rollups_analysis.extra2,excluded.extra2)",
                    rollup_analysis_dim_sql(dim, " WHERE id > ?1 AND id <= ?2")
                );
                connection.prepare_cached(&upsert)?.execute(params![from_id, max_id])?;
            }
        }
        connection.prepare_cached("INSERT INTO usage_aggregation_checkpoints (name,last_usage_event_id,updated_at) VALUES (?1,?2,?3) ON CONFLICT(name) DO UPDATE SET last_usage_event_id=excluded.last_usage_event_id,updated_at=excluded.updated_at")?
            .execute(params![ROLLUP_CHECKPOINT_NAME, max_id, Local::now().to_rfc3339()])?;
        Ok(())
    })();
    let commit_sql = if use_immediate { "COMMIT" } else { "RELEASE SAVEPOINT usage_rollup_sync" };
    if res.is_ok() && connection.execute_batch(commit_sql).is_ok() { Ok(true) } else {
        let rollback_sql = if use_immediate { "ROLLBACK" } else { "ROLLBACK TO SAVEPOINT usage_rollup_sync; RELEASE SAVEPOINT usage_rollup_sync;" };
        let _ = connection.execute_batch(rollback_sql);
        Ok(false)
    }
}

struct BucketSplit { full_buckets: Option<(Option<i64>, Option<i64>)>, edges: Vec<(i64, i64)> }

fn plan_bucket_split(start: Option<i64>, end: Option<i64>, width: i64) -> Option<BucketSplit> {
    if start.is_some_and(|s| s < 0) || end.is_some_and(|e| e <= 0) { return None; }
    if let (Some(s), Some(e)) = (start, end) { if s > e { return Some(BucketSplit { full_buckets: None, edges: Vec::new() }); } }
    let b_start = |b: i64| if b == 0 { 1 } else { b.saturating_mul(width) };
    let b_end = |b: i64| b.saturating_add(1).saturating_mul(width).saturating_sub(1);
    let mut edges = Vec::with_capacity(2);
    let min_b = match start {
        None => None,
        Some(0) => { edges.push((0, 0)); Some(0) }
        Some(s) => { let b = s / width; if s == b_start(b) { Some(b) } else { edges.push((s, b_end(b))); Some(b + 1) } }
    };
    let max_b = match end {
        None => None,
        Some(e) => { let b = e / width; if e == b_end(b) { Some(b) } else { edges.push((b_start(b), e)); Some(b - 1) } }
    };
    if let (Some(lo), Some(hi)) = (min_b, max_b) {
        if lo > hi { return Some(BucketSplit { full_buckets: None, edges: vec![(start.unwrap(), end.unwrap())] }); }
    }
    Some(BucketSplit { full_buckets: Some((min_b, max_b)), edges })
}

fn query_split(q: &UsageQuery, width: i64) -> Option<BucketSplit> {
    plan_bucket_split(q.start.as_deref().and_then(parse_timestamp_millis), q.end.as_deref().and_then(parse_timestamp_millis), width)
}
fn local_tz_aligns_with_30m() -> bool { Local::now().offset().local_minus_utc() % 1800 == 0 }
fn has_text(v: &Option<String>) -> bool { v.as_deref().is_some_and(|s| !s.trim().is_empty()) }
fn can_use_rollup_30m(q: &UsageQuery) -> bool { !has_text(&q.source) && !has_text(&q.upstream) && !has_text(&q.api_key_hash) }
fn can_use_rollup_analysis(q: &UsageQuery) -> bool { !has_text(&q.model) && !has_text(&q.provider) && can_use_rollup_30m(q) }

fn format_bucket_30m(bucket_30m: i64, fallback_hour: &str) -> String {
    if bucket_30m == -2 { return fallback_hour.into(); }
    if bucket_30m < 0 { return format!("{fallback_hour}-00"); }
    let dt = Local.timestamp_opt(bucket_30m.saturating_mul(1800), 0).earliest().unwrap_or_else(Local::now);
    format!("{}-{}", dt.format("%Y-%m-%d-%H"), if dt.minute() < 30 { "00" } else { "30" })
}

fn build_rollup_filter(q: &UsageQuery, bucket_col: &str, min_b: Option<i64>, max_b: Option<i64>, include_mp: bool) -> UsageSqlFilter {
    let (mut clauses, mut params) = (Vec::new(), Vec::new());
    if let Some(lo) = min_b { clauses.push(format!("{bucket_col} >= ?")); params.push(SqlValue::Integer(lo)); }
    if let Some(hi) = max_b { clauses.push(format!("{bucket_col} <= ?")); params.push(SqlValue::Integer(hi)); }
    if include_mp {
        for (col, val) in [("display_model", q.model.as_deref()), ("provider", q.provider.as_deref())] {
            if let Some(v) = val.map(str::trim).filter(|s| !s.is_empty()) {
                clauses.push(format!("{col} = ? COLLATE NOCASE")); params.push(SqlValue::Text(v.into()));
            }
        }
    }
    if let Some(c) = q.canceled { clauses.push("canceled = ?".into()); params.push(SqlValue::Integer(i64::from(c))); }
    if let Some(f) = q.failed { clauses.push(if f { "failed != 0 AND canceled = 0" } else { "failed = 0" }.into()); }
    UsageSqlFilter { clause: if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) }, params }
}

fn build_edge_filter(query: &UsageQuery, start_ms: i64, end_ms: i64) -> UsageSqlFilter {
    let mut eq = query.clone();
    eq.start = None; eq.end = None;
    let mut f = build_usage_filter(&eq);
    f.clause.push_str(if f.clause.is_empty() { " WHERE timestamp_ms >= ? AND timestamp_ms <= ?" } else { " AND timestamp_ms >= ? AND timestamp_ms <= ?" });
    f.params.extend([SqlValue::Integer(start_ms), SqlValue::Integer(end_ms)]);
    f
}

type CostKey = (String, String, String, String, String, String, String);

fn cost_group_from_row(r: &Row<'_>) -> rusqlite::Result<UsageCostGroup> {
    Ok(UsageCostGroup {
        model: r.get(0)?, alias: r.get(1)?, service_tier: r.get(2)?, response_service_tier: r.get(3)?,
        executor_type: r.get(4)?, provider: r.get(5)?, auth_type: r.get(6)?, requests: from_sql_i64(r.get(7)?),
        tokens: CostTokens {
            input: from_sql_i64(r.get(8)?), output: from_sql_i64(r.get(9)?), cache_read: from_sql_i64(r.get(10)?), cache_creation: from_sql_i64(r.get(11)?),
            long_input: from_sql_i64(r.get(12)?), long_output: from_sql_i64(r.get(13)?), long_cache_read: from_sql_i64(r.get(14)?), long_cache_creation: from_sql_i64(r.get(15)?),
        },
        total_tokens: from_sql_i64(r.get(16)?),
    })
}

fn finalize_cost_groups(map: HashMap<CostKey, (u64, CostTokens, u64)>) -> Vec<UsageCostGroup> {
    map.into_iter().map(|((model, alias, service_tier, response_service_tier, executor_type, provider, auth_type), (requests, tokens, total_tokens))| {
        UsageCostGroup { model, alias, service_tier, response_service_tier, executor_type, provider, auth_type, requests, tokens, total_tokens }
    }).collect()
}

#[derive(Default)]
struct OverviewAcc {
    total_requests: u64, success_count: u64, failure_count: u64, canceled_count: u64,
    input_tokens: u64, output_tokens: u64, reasoning_tokens: u64, cache_read_tokens: u64, cache_creation_tokens: u64, total_tokens: u64,
    latency_ms_sum: u64, tps_out_sum: u64, tps_dur_sum: u64, tps_sample_count: u64,
    min_ts: Option<i64>, max_ts: Option<i64>,
    cost_groups: HashMap<CostKey, (u64, CostTokens, u64)>,
    timeline: BTreeMap<String, UsageTimelinePoint>,
    hour_cache: HashMap<(i64, String), String>,
}

impl OverviewAcc {
    fn ingest(&mut self, r: &Row<'_>, ttft: bool) -> rusqlite::Result<()> {
        let (bucket_30m, fallback_hour, display_model): (i64, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let (failed, canceled, req) = (r.get::<_, i64>(10)? != 0, r.get::<_, i64>(11)? != 0, from_sql_i64(r.get(12)?));
        let (input, output, reasoning, cache_read, cache_creation, total, latency) = (
            from_sql_i64(r.get(13)?), from_sql_i64(r.get(14)?), from_sql_i64(r.get(15)?),
            from_sql_i64(r.get(16)?), from_sql_i64(r.get(17)?), from_sql_i64(r.get(18)?), from_sql_i64(r.get(19)?),
        );
        let tps = if ttft { 23 } else { 20 };
        let tokens = CostTokens {
            input, output, cache_read, cache_creation,
            long_input: from_sql_i64(r.get(26)?), long_output: from_sql_i64(r.get(27)?),
            long_cache_read: from_sql_i64(r.get(28)?), long_cache_creation: from_sql_i64(r.get(29)?),
        };
        let (min_ts, max_ts): (i64, i64) = (r.get(30)?, r.get(31)?);
        let (ok, fail, canc) = (if !failed { req } else { 0 }, if failed && !canceled { req } else { 0 }, if canceled { req } else { 0 });
        self.total_requests = self.total_requests.saturating_add(req);
        self.success_count = self.success_count.saturating_add(ok); self.failure_count = self.failure_count.saturating_add(fail); self.canceled_count = self.canceled_count.saturating_add(canc);
        self.input_tokens = self.input_tokens.saturating_add(input); self.output_tokens = self.output_tokens.saturating_add(output);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(reasoning); self.cache_read_tokens = self.cache_read_tokens.saturating_add(cache_read);
        self.cache_creation_tokens = self.cache_creation_tokens.saturating_add(cache_creation); self.total_tokens = self.total_tokens.saturating_add(total);
        self.latency_ms_sum = self.latency_ms_sum.saturating_add(latency);
        self.tps_out_sum = self.tps_out_sum.saturating_add(from_sql_i64(r.get(tps)?));
        self.tps_dur_sum = self.tps_dur_sum.saturating_add(from_sql_i64(r.get(tps + 1)?));
        self.tps_sample_count = self.tps_sample_count.saturating_add(from_sql_i64(r.get(tps + 2)?));
        self.min_ts = Some(self.min_ts.map_or(min_ts, |c| c.min(min_ts)));
        self.max_ts = Some(self.max_ts.map_or(max_ts, |c| c.max(max_ts)));
        let cg = self.cost_groups.entry((r.get(3)?, r.get(4)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(5)?, r.get(9)?)).or_insert_with(|| (0, CostTokens::default(), 0));
        cg.0 = cg.0.saturating_add(req); cg.1.add_assign(&tokens); cg.2 = cg.2.saturating_add(total);
        let hour = self.hour_cache.entry((bucket_30m, fallback_hour)).or_insert_with_key(|(b, fh)| format_bucket_30m(*b, fh)).clone();
        let pt = self.timeline.entry(hour.clone()).or_insert_with(|| UsageTimelinePoint { hour, ..Default::default() });
        pt.requests = pt.requests.saturating_add(req); pt.success = pt.success.saturating_add(ok);
        pt.failure = pt.failure.saturating_add(fail); pt.canceled = pt.canceled.saturating_add(canc); pt.tokens = pt.tokens.saturating_add(total);
        if let Some(ex) = pt.models.iter_mut().find(|m| m.key == display_model) {
            ex.requests = ex.requests.saturating_add(req); ex.tokens = ex.tokens.saturating_add(total);
        } else {
            pt.models.push(UsageTimelineModel { key: display_model.clone(), label: display_model, tokens: total, requests: req });
        }
        Ok(())
    }

    fn run_query(&mut self, conn: &Connection, sql: &str, params: &[SqlValue], ttft: bool) -> Result<(), String> {
        let mut stmt = conn.prepare_cached(sql).map_err(db_err("Failed to prepare usage overview query"))?;
        let mut rows = stmt.query(params_from_iter(params.iter())).map_err(db_err("Failed to query usage overview"))?;
        while let Some(row) = rows.next().map_err(db_err("Failed to read usage overview"))? {
            self.ingest(row, ttft).map_err(db_err("Failed to parse usage overview"))?;
        }
        Ok(())
    }

    fn finish(self, connection: &Connection, query: &UsageQuery) -> Result<UsageOverview, String> {
        let (estimated_cost, priced_requests) = sum_usage_cost_indexed(&finalize_cost_groups(self.cost_groups), load_model_price_index(connection)?.as_ref());
        let timeline = self.timeline.into_values().map(|mut p| { p.models.sort_by(|l, r| r.tokens.cmp(&l.tokens).then_with(|| l.key.cmp(&r.key))); p }).collect();
        let mut ov = UsageOverview {
            first_seen_ms: self.min_ts, last_seen_ms: self.max_ts,
            total_requests: self.total_requests, success_count: self.success_count, failure_count: self.failure_count, canceled_count: self.canceled_count,
            input_tokens: self.input_tokens, output_tokens: self.output_tokens, reasoning_tokens: self.reasoning_tokens,
            cache_read_tokens: self.cache_read_tokens, cache_creation_tokens: self.cache_creation_tokens, total_tokens: self.total_tokens,
            estimated_cost, priced_requests, timeline, ..Default::default()
        };
        if ov.total_requests > 0 {
            let completed = ov.success_count.saturating_add(ov.failure_count);
            if completed > 0 { ov.success_rate = ov.success_count as f64 * 100.0 / completed as f64; }
            ov.average_latency_ms = self.latency_ms_sum as f64 / ov.total_requests as f64;
            ov.tps = if self.tps_dur_sum > 0 { self.tps_out_sum as f64 * 1000.0 / self.tps_dur_sum as f64 } else { 0.0 };
            ov.tps_sample_count = self.tps_sample_count;
            if ov.input_tokens > 0 { ov.cache_hit_rate = (ov.cache_read_tokens as f64 / ov.input_tokens as f64).min(1.0); }
            let mins = query_window_minutes(query, self.min_ts, self.max_ts);
            ov.rpm = ov.total_requests as f64 / mins; ov.tpm = ov.total_tokens as f64 / mins;
        }
        Ok(ov)
    }
}

pub(super) fn load_usage_overview(connection: &Connection, query: &UsageQuery) -> Result<UsageOverview, String> {
    let (ttft, tz_aligned, mut acc) = (query.speed_mode.as_deref() == Some("ttft"), local_tz_aligns_with_30m(), OverviewAcc::default());
    if tz_aligned && can_use_rollup_30m(query) && sync_usage_rollups(connection)? {
        if let Some(split) = query_split(query, BUCKET_30M_MS) {
            if let Some((lo, hi)) = split.full_buckets {
                let rf = build_rollup_filter(query, "bucket_30m", lo, hi, true);
                acc.run_query(connection, &format!("SELECT {ROLLUP_30M_COLS} FROM usage_rollups_30m{}", rf.clause), &rf.params, ttft)?;
            }
            for (s, e) in split.edges {
                let ef = build_edge_filter(query, s, e);
                acc.run_query(connection, &rollup_30m_select_sql(&ef.clause, false), &ef.params, ttft)?;
            }
            return acc.finish(connection, query);
        }
    }
    let f = build_usage_filter(query);
    acc.run_query(connection, &rollup_30m_select_sql(&f.clause, !tz_aligned), &f.params, ttft)?;
    acc.finish(connection, query)
}

pub(super) fn load_usage_cost_groups(connection: &Connection, filter: &UsageSqlFilter) -> Result<Vec<UsageCostGroup>, String> {
    let lc = long_ctx_sql();
    let sql = format!(
        "SELECT model,alias,service_tier,response_service_tier,executor_type,provider,auth_type,COUNT(*),\
         COALESCE(SUM(input_tokens),0),COALESCE(SUM(output_tokens),0),COALESCE(SUM(cache_read_tokens),0),COALESCE(SUM(cache_creation_tokens),0),\
         COALESCE(SUM(CASE WHEN ({lc}) THEN input_tokens ELSE 0 END),0),COALESCE(SUM(CASE WHEN ({lc}) THEN output_tokens ELSE 0 END),0),\
         COALESCE(SUM(CASE WHEN ({lc}) THEN cache_read_tokens ELSE 0 END),0),COALESCE(SUM(CASE WHEN ({lc}) THEN cache_creation_tokens ELSE 0 END),0),\
         COALESCE(SUM(total_tokens),0) FROM usage_events{} GROUP BY 1,2,3,4,5,6,7", filter.clause
    );
    query_vec(connection, &sql, params_from_iter(filter.params.iter()), "Failed to read usage costs", cost_group_from_row)
}

pub(super) fn load_usage_cost_groups_for_query(connection: &Connection, query: &UsageQuery) -> Result<Vec<UsageCostGroup>, String> {
    if can_use_rollup_30m(query) && sync_usage_rollups(connection)? {
        if let Some(split) = query_split(query, BUCKET_30M_MS) {
            let mut merged = HashMap::<CostKey, (u64, CostTokens, u64)>::new();
            let mut absorb = |g: UsageCostGroup| {
                let e = merged.entry((g.model, g.alias, g.service_tier, g.response_service_tier, g.executor_type, g.provider, g.auth_type)).or_insert_with(|| (0, CostTokens::default(), 0));
                e.0 = e.0.saturating_add(g.requests); e.1.add_assign(&g.tokens); e.2 = e.2.saturating_add(g.total_tokens);
            };
            if let Some((lo, hi)) = split.full_buckets {
                let rf = build_rollup_filter(query, "bucket_30m", lo, hi, true);
                let sql = format!(
                    "SELECT model,alias,service_tier,response_service_tier,executor_type,provider,auth_type,SUM(requests),\
                     SUM(input_tokens),SUM(output_tokens),SUM(cache_read_tokens),SUM(cache_creation_tokens),\
                     SUM(long_input_tokens),SUM(long_output_tokens),SUM(long_cache_read_tokens),SUM(long_cache_creation_tokens),SUM(total_tokens) \
                     FROM usage_rollups_30m{} GROUP BY 1,2,3,4,5,6,7", rf.clause
                );
                for g in query_vec(connection, &sql, params_from_iter(rf.params.iter()), "Failed to read rollup costs", cost_group_from_row)? { absorb(g); }
            }
            for (s, e) in split.edges { for g in load_usage_cost_groups(connection, &build_edge_filter(query, s, e))? { absorb(g); } }
            return Ok(finalize_cost_groups(merged));
        }
    }
    load_usage_cost_groups(connection, &build_usage_filter(query))
}

pub(super) fn count_usage_events_for_query(connection: &Connection, query: &UsageQuery, filter: &UsageSqlFilter) -> Result<usize, String> {
    let count_sql = |sql: &str, params: &[SqlValue], ctx: &str| -> Result<u64, String> {
        connection.prepare_cached(sql).and_then(|mut s| s.query_row(params_from_iter(params.iter()), |r| r.get::<_, i64>(0)))
            .map(from_sql_i64).map_err(db_err(ctx))
    };
    let total = if can_use_rollup_30m(query) && sync_usage_rollups(connection)? {
        if let Some(split) = query_split(query, BUCKET_30M_MS) {
            let mut sum = 0_u64;
            if let Some((lo, hi)) = split.full_buckets {
                let rf = build_rollup_filter(query, "bucket_30m", lo, hi, true);
                sum = sum.saturating_add(count_sql(&format!("SELECT COALESCE(SUM(requests),0) FROM usage_rollups_30m{}", rf.clause), &rf.params, "Failed to count usage rollup events")?);
            }
            for (s, e) in split.edges {
                let ef = build_edge_filter(query, s, e);
                sum = sum.saturating_add(count_sql(&format!("SELECT COUNT(*) FROM usage_events{}", ef.clause), &ef.params, "Failed to count usage edge events")?);
            }
            sum
        } else { count_sql(&format!("SELECT COUNT(*) FROM usage_events{}", filter.clause), &filter.params, "Failed to count SQLite usage events")? }
    } else { count_sql(&format!("SELECT COUNT(*) FROM usage_events{}", filter.clause), &filter.params, "Failed to count SQLite usage events")? };
    Ok(total.min(usize::MAX as u64) as usize)
}

#[derive(Default)]
struct UpstreamAcc { max_provider: String, max_source: String, max_auth: String, requests: u64, failures: u64, tokens: u64, seen: bool }

#[derive(Default)]
struct AnalysisAcc {
    cats: [HashMap<String, UsageCategory>; 4],
    key_labels: HashMap<String, (String, String)>,
    source_labels: HashMap<String, String>,
    source_notes: HashMap<String, Option<String>>,
    upstreams: HashMap<String, UpstreamAcc>,
}

impl AnalysisAcc {
    fn add_cat(&mut self, idx: usize, key: String, req: u64, fail: u64, tok: u64) {
        let c = self.cats[idx].entry(key.clone()).or_insert_with(|| UsageCategory { label: key.clone(), key, ..Default::default() });
        c.requests = c.requests.saturating_add(req); c.failures = c.failures.saturating_add(fail); c.tokens = c.tokens.saturating_add(tok);
    }
    fn add_key_label(&mut self, key: &str, remark: String, display: String) {
        let l = self.key_labels.entry(key.into()).or_default();
        if remark > l.0 { l.0 = remark; }
        if display > l.1 { l.1 = display; }
    }
    fn add_source_meta(&mut self, config: &GuiConfigFile, notes: &HashMap<String, String>, src: &str, prov: &str, auth: &str) {
        if let Some(note) = notes.get(auth) {
            self.source_notes.entry(src.into()).and_modify(|cur| { if cur.as_ref() != Some(note) { *cur = None; } }).or_insert_with(|| Some(note.clone()));
        }
        let label = usage_source_display(config, prov, src);
        self.source_labels.entry(src.into()).and_modify(|cur| { if *cur != label { *cur = usage_source_display(config, "", src); } }).or_insert(label);
    }
    fn add_upstream(&mut self, key: String, prov: &str, src: &str, auth: &str, req: u64, fail: u64, tok: u64) {
        let u = self.upstreams.entry(key).or_default();
        if !u.seen { u.max_provider = prov.into(); u.max_source = src.into(); u.max_auth = auth.into(); u.seen = true; } else {
            if prov > u.max_provider.as_str() { u.max_provider = prov.into(); }
            if src > u.max_source.as_str() { u.max_source = src.into(); }
            if auth > u.max_auth.as_str() { u.max_auth = auth.into(); }
        }
        u.requests = u.requests.saturating_add(req); u.failures = u.failures.saturating_add(fail); u.tokens = u.tokens.saturating_add(tok);
    }
    fn ingest_dim_row(&mut self, config: &GuiConfigFile, notes: &HashMap<String, String>, r: &Row<'_>, off: usize) -> rusqlite::Result<()> {
        let (dim, k1, k2, k3): (i64, String, String, String) = (r.get(off)?, r.get(off + 1)?, r.get(off + 2)?, r.get(off + 3)?);
        let (failed, canceled, req, tok) = (r.get::<_, i64>(off + 4)?, r.get::<_, i64>(off + 5)?, from_sql_i64(r.get(off + 6)?), from_sql_i64(r.get(off + 7)?));
        let (e1, e2): (String, String) = (r.get(off + 8)?, r.get(off + 9)?);
        let fail = if failed != 0 && canceled == 0 { req } else { 0 };
        match dim {
            0 | 1 => self.add_cat(dim as usize, k1, req, fail, tok),
            2 => {
                let src_key = if k1.is_empty() { "Unknown source".into() } else { k1 };
                let prov_disp = if k2.trim().is_empty() { "Unknown Provider" } else { k2.trim() };
                self.add_source_meta(config, notes, &src_key, prov_disp, &k3);
                self.add_cat(2, src_key, req, fail, tok);
                let up_key = if !k3.is_empty() { format!("auth:{k3}") } else { format!("provider:{}", k2.trim()) };
                self.add_upstream(up_key, &k2, &e1, &k3, req, fail, tok);
            }
            3 => { self.add_key_label(&k1, e1, e2); self.add_cat(3, k1, req, fail, tok); }
            _ => {}
        }
        Ok(())
    }
    fn run_dim_query(&mut self, conn: &Connection, sql: &str, params: &[SqlValue], off: usize, config: &GuiConfigFile, notes: &HashMap<String, String>) -> Result<(), String> {
        let mut stmt = conn.prepare_cached(sql).map_err(db_err("Failed to prepare usage analysis query"))?;
        let mut rows = stmt.query(params_from_iter(params.iter())).map_err(db_err("Failed to query usage analysis"))?;
        while let Some(r) = rows.next().map_err(db_err("Failed to read usage analysis"))? {
            self.ingest_dim_row(config, notes, r, off).map_err(db_err("Failed to parse usage analysis"))?;
        }
        Ok(())
    }
    fn finish(mut self, config: &GuiConfigFile) -> UsageAnalysis {
        let [models, providers, sources, api_keys] = self.cats.map(sorted_usage_categories);
        let sources = sources.into_iter().map(|mut c| {
            if let Some(Some(n)) = self.source_notes.get(&c.key) { c.label = n.clone(); }
            else if let Some(l) = self.source_labels.get(&c.key) { c.label = l.clone(); }
            c
        }).collect();
        let current_keys = usage_api_key_labels(config);
        let api_keys = api_keys.into_iter().map(|mut c| {
            let (r, d) = current_keys.get(&c.key).cloned().unwrap_or_else(|| self.key_labels.remove(&c.key).unwrap_or_default());
            c.label = api_key_category_label(r, d);
            c
        }).collect();
        let mut upstreams: Vec<_> = self.upstreams.into_iter().map(|(key, u)| UsageUpstream {
            category: UsageCategory { key, label: usage_upstream_label(config, &u.max_provider, &u.max_source, &u.max_auth), requests: u.requests, failures: u.failures, tokens: u.tokens },
            provider: u.max_provider, is_default: u.max_auth.trim().is_empty(),
        }).collect();
        upstreams.sort_by(|l, r| r.category.tokens.cmp(&l.category.tokens).then_with(|| l.category.key.cmp(&r.category.key)));
        UsageAnalysis { models, providers, sources, api_keys, upstreams }
    }
}

pub(super) fn load_usage_analysis_with_notes(connection: &Connection, query: &UsageQuery, config: &GuiConfigFile, notes: &HashMap<String, String>) -> Result<UsageAnalysis, String> {
    let mut acc = AnalysisAcc::default();
    if can_use_rollup_analysis(query) && sync_usage_rollups(connection)? {
        if let Some(split) = query_split(query, BUCKET_ANALYSIS_MS) {
            if let Some((lo, hi)) = split.full_buckets {
                let rf = build_rollup_filter(query, "bucket_hour", lo, hi, false);
                let sql = format!("SELECT dim,k1,k2,k3,failed,canceled,SUM(requests),SUM(tokens),MAX(extra1),MAX(extra2) FROM usage_rollups_analysis{} GROUP BY 1,2,3,4,5,6", rf.clause);
                acc.run_dim_query(connection, &sql, &rf.params, 0, config, notes)?;
            }
            for (s, e) in split.edges {
                let ef = build_edge_filter(query, s, e);
                for dim in 0..4 { acc.run_dim_query(connection, &rollup_analysis_dim_sql(dim, &ef.clause), &ef.params, 1, config, notes)?; }
            }
            return Ok(acc.finish(config));
        }
    }
    let f = build_usage_filter(query);
    let sql = format!(
        "SELECT {USAGE_DISPLAY_MODEL_SQL}, COALESCE(NULLIF(TRIM(provider),''),'Unknown Provider'), COALESCE(NULLIF(TRIM(source),''),'Unknown source'), \
         COALESCE(NULLIF(TRIM(api_key_hash),''),'Unrecorded key'), MAX(TRIM(api_key_remark)), MAX(TRIM(api_key_display)), \
         COUNT(*), COALESCE(SUM(CASE WHEN failed != 0 AND canceled = 0 THEN 1 ELSE 0 END),0), COALESCE(SUM(total_tokens),0), TRIM(auth_index), \
         {USAGE_UPSTREAM_SQL}, MAX(provider), MAX(source) FROM usage_events{} GROUP BY 1,2,3,4,10,11", f.clause
    );
    let mut stmt = connection.prepare_cached(&sql).map_err(db_err("Failed to prepare usage analytics query"))?;
    let mut rows = stmt.query(params_from_iter(f.params.iter())).map_err(db_err("Failed to query usage analytics"))?;
    (|| -> rusqlite::Result<()> {
        while let Some(r) = rows.next()? {
            let (req, fail, tok) = (from_sql_i64(r.get(6)?), from_sql_i64(r.get(7)?), from_sql_i64(r.get(8)?));
            let (prov, src, auth): (String, String, String) = (r.get(1)?, r.get(2)?, r.get(9)?);
            acc.add_source_meta(config, notes, &src, &prov, &auth);
            acc.add_cat(0, r.get(0)?, req, fail, tok); acc.add_cat(1, prov, req, fail, tok); acc.add_cat(2, src, req, fail, tok);
            let k3: String = r.get(3)?;
            acc.add_key_label(&k3, r.get(4)?, r.get(5)?); acc.add_cat(3, k3, req, fail, tok);
            acc.add_upstream(r.get(10)?, &r.get::<_, String>(11)?, &r.get::<_, String>(12)?, &auth, req, fail, tok);
        }
        Ok(())
    })().map_err(db_err("Failed to read usage analytics"))?;
    Ok(acc.finish(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{initialize_usage_schema, insert_usage_records, load_usage_events_with_notes, load_usage_pricing, tests::sample_record};
    use std::time::Instant;

    fn load_raw_overview(conn: &Connection, q: &UsageQuery) -> Result<UsageOverview, String> {
        let (mut acc, f) = (OverviewAcc::default(), build_usage_filter(q));
        acc.run_query(conn, &rollup_30m_select_sql(&f.clause, true), &f.params, q.speed_mode.as_deref() == Some("ttft"))?;
        acc.finish(conn, q)
    }

    fn assert_overview_eq(a: &UsageOverview, b: &UsageOverview) {
        let (va, vb) = (serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
        for k in ["totalRequests", "successCount", "failureCount", "canceledCount", "inputTokens", "outputTokens", "reasoningTokens", "cacheReadTokens", "cacheCreationTokens", "totalTokens", "tpsSampleCount", "pricedRequests", "timeline"] {
            assert_eq!(va[k], vb[k], "mismatch on {k}");
        }
        assert!((a.estimated_cost - b.estimated_cost).abs() < 1e-9 && (a.tps - b.tps).abs() < 1e-6 && (a.rpm - b.rpm).abs() < 1e-6);
    }

    #[test]
    fn rollups_match_raw_queries_across_boundaries_filters_and_mutations() {
        let (mut conn, config) = (Connection::open_in_memory().unwrap(), GuiConfigFile::default());
        initialize_usage_schema(&conn).unwrap();
        let ts = ["2026-09-25T00:05:00Z", "2026-09-25T00:29:59Z", "2026-09-25T00:30:00Z", "2026-09-25T01:15:00Z", "2026-09-25T01:45:00Z", "2026-09-25T02:10:00Z", "2026-09-25T07:55:00Z"];
        let batch: Vec<_> = ts.iter().enumerate().map(|(i, t)| {
            let mut r = sample_record(&format!("r-{i}"), t, if i % 2 == 0 { "gpt-5" } else { "claude-sonnet-4-5" });
            r.provider = if i % 3 == 0 { "openai" } else { "anthropic" }.into();
            r.source = format!("src-{}", i % 2);
            r.auth_index = if i % 2 == 0 { format!("auth-{}", i % 3) } else { String::new() };
            r.api_key_hash = format!("key-{}", i % 2);
            r.failed = i == 3 || i == 5; r.canceled = i == 5; r.latency_ms = 500 + (i as u64) * 100; r.ttft_ms = Some(150);
            r.tokens.input_tokens = if i == 4 { 300_000 } else { 1_000 }; r.tokens.output_tokens = 250;
            r.tokens.total_tokens = r.tokens.input_tokens + r.tokens.output_tokens;
            r
        }).collect();
        insert_usage_records(&mut conn, &batch[..4]).unwrap();
        let _ = load_usage_overview(&conn, &UsageQuery::default()).unwrap();
        insert_usage_records(&mut conn, &batch[4..]).unwrap();

        for q in [
            UsageQuery::default(),
            UsageQuery { speed_mode: Some("ttft".into()), ..Default::default() },
            UsageQuery { start: Some("2026-09-25T00:10:00Z".into()), end: Some("2026-09-25T07:05:00Z".into()), ..Default::default() },
            UsageQuery { start: Some("2026-09-25T00:05:00Z".into()), end: Some("2026-09-25T00:25:00Z".into()), ..Default::default() },
            UsageQuery { model: Some("GPT-5".into()), failed: Some(false), ..Default::default() },
            UsageQuery { provider: Some("ANTHROPIC".into()), failed: Some(true), ..Default::default() },
            UsageQuery { canceled: Some(true), ..Default::default() },
        ] {
            let fast = load_usage_overview(&conn, &q).unwrap();
            assert_overview_eq(&fast, &load_raw_overview(&conn, &q).unwrap());
            let an = load_usage_analysis_with_notes(&conn, &q, &config, &HashMap::new()).unwrap();
            assert_eq!(an.models.iter().map(|m| m.requests).sum::<u64>(), fast.total_requests);
            assert_eq!(an.upstreams.iter().map(|u| u.category.requests).sum::<u64>(), fast.total_requests);
            let pr = load_usage_pricing(&conn, &q).unwrap();
            assert_eq!(pr.total_requests, fast.total_requests);
            assert!((pr.total_cost - fast.estimated_cost).abs() < 1e-9);
            assert_eq!(load_usage_events_with_notes(&conn, &q, &config, &HashMap::new()).unwrap().total as u64, fast.total_requests);
        }
        conn.execute("DELETE FROM usage_events WHERE event_key = 'r-0'", []).unwrap();
        conn.execute("UPDATE usage_events SET total_tokens = total_tokens + 500 WHERE event_key = 'r-1'", []).unwrap();
        let after = load_usage_overview(&conn, &UsageQuery::default()).unwrap();
        assert_overview_eq(&after, &load_raw_overview(&conn, &UsageQuery::default()).unwrap());
        assert_eq!(after.total_requests, 6);
    }

    #[test]
    fn concurrent_rollup_sync_never_double_counts_or_rewinds_checkpoint() {
        use std::sync::{Arc, Barrier};
        use crate::usage::{initialize_usage_storage_at, open_usage_database_at};

        let dir = std::env::temp_dir().join(format!("ecpa-rollup-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        initialize_usage_storage_at(&dir).unwrap();

        let make_batch = |prefix: &str, count: usize| -> Vec<_> {
            (0..count).map(|i| {
                let mut r = sample_record(&format!("{prefix}-{i}"), "2026-09-25T01:15:00Z", "gpt-5");
                r.provider = "openai".into();
                r.tokens.input_tokens = 1_000;
                r.tokens.output_tokens = 250;
                r.tokens.total_tokens = 1_250;
                r
            }).collect()
        };

        let mut writer = open_usage_database_at(&dir).unwrap();
        insert_usage_records(&mut writer, &make_batch("seed", 10)).unwrap();
        let seed_ov = load_usage_overview(&writer, &UsageQuery::default()).unwrap();
        assert_eq!(seed_ov.total_requests, 10);

        for round in 0..12 {
            insert_usage_records(&mut writer, &make_batch(&format!("r{round}"), 5)).unwrap();
            let barrier = Arc::new(Barrier::new(4));
            let handles: Vec<_> = (0..4).map(|_| {
                let (d, b) = (dir.clone(), Arc::clone(&barrier));
                std::thread::spawn(move || {
                    let conn = open_usage_database_at(&d).unwrap();
                    b.wait();
                    assert!(sync_usage_rollups(&conn).unwrap());
                })
            }).collect();
            for h in handles { h.join().unwrap(); }
        }

        let fast = load_usage_overview(&writer, &UsageQuery::default()).unwrap();
        let raw = load_raw_overview(&writer, &UsageQuery::default()).unwrap();
        let an = load_usage_analysis_with_notes(&writer, &UsageQuery::default(), &GuiConfigFile::default(), &HashMap::new()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(fast.total_requests, 70);
        assert_eq!(fast.total_tokens, 70 * 1_250);
        assert_overview_eq(&fast, &raw);
        assert_eq!(an.models.iter().map(|m| m.requests).sum::<u64>(), 70);
        assert_eq!(an.models.iter().map(|m| m.tokens).sum::<u64>(), 70 * 1_250);
    }

    #[test]
    fn legacy_v1_rollups_and_triggers_rebuild_cleanly_on_upgrade() {
        let mut conn = Connection::open_in_memory().unwrap();
        initialize_usage_schema(&conn).unwrap();
        let mut r = sample_record("legacy-1", "2026-09-25T01:15:00Z", "gpt-5");
        r.tokens.input_tokens = 1_000;
        r.tokens.output_tokens = 250;
        r.tokens.total_tokens = 1_250;
        insert_usage_records(&mut conn, &[r]).unwrap();

        // Simulate a database previously corrupted under usage_rollups_v1 with v1 triggers.
        let _ = load_usage_overview(&conn, &UsageQuery::default()).unwrap();
        conn.execute_batch(
            "UPDATE usage_rollups_30m SET requests = requests * 3, total_tokens = total_tokens * 3; \
             UPDATE usage_rollups_analysis SET requests = requests * 3, tokens = tokens * 3; \
             DELETE FROM usage_aggregation_checkpoints; \
             INSERT INTO usage_aggregation_checkpoints (name, last_usage_event_id, updated_at) VALUES ('usage_rollups_v1', 1, '2026-09-25T01:15:00Z'); \
             DROP TRIGGER IF EXISTS trg_usage_events_rollup_dirty_del; \
             DROP TRIGGER IF EXISTS trg_usage_events_rollup_dirty_upd; \
             CREATE TRIGGER trg_usage_events_rollup_dirty_del AFTER DELETE ON usage_events \
             WHEN EXISTS (SELECT 1 FROM usage_aggregation_checkpoints WHERE name = 'usage_rollups_v1' AND last_usage_event_id >= 0) \
             BEGIN UPDATE usage_aggregation_checkpoints SET last_usage_event_id = -1, updated_at = '' WHERE name = 'usage_rollups_v1'; END; \
             CREATE TRIGGER trg_usage_events_rollup_dirty_upd AFTER UPDATE ON usage_events \
             WHEN EXISTS (SELECT 1 FROM usage_aggregation_checkpoints WHERE name = 'usage_rollups_v1' AND last_usage_event_id >= 0) \
             BEGIN UPDATE usage_aggregation_checkpoints SET last_usage_event_id = -1, updated_at = '' WHERE name = 'usage_rollups_v1'; END;",
        ).unwrap();

        // Schema initialization replaces v1 triggers and the next query rebuilds exact v2 rollups.
        initialize_usage_schema(&conn).unwrap();
        let ov = load_usage_overview(&conn, &UsageQuery::default()).unwrap();
        assert_eq!((ov.total_requests, ov.total_tokens), (1, 1_250));
        let legacy_left: i64 = conn.query_row("SELECT COUNT(*) FROM usage_aggregation_checkpoints WHERE name = 'usage_rollups_v1'", [], |r| r.get(0)).unwrap();
        assert_eq!(legacy_left, 0);

        // Upgraded trigger invalidates v2 checkpoint on subsequent UPDATE/DELETE.
        conn.execute("UPDATE usage_events SET total_tokens = 2000 WHERE event_key = 'legacy-1'", []).unwrap();
        let after = load_usage_overview(&conn, &UsageQuery::default()).unwrap();
        assert_eq!((after.total_requests, after.total_tokens), (1, 2_000));
    }

    #[test]
    #[ignore = "Run explicitly with `cargo test --release -p ecpa-usage benchmark_usage_dashboard -- --ignored --nocapture`"]
    fn benchmark_usage_dashboard_10k_100k_300k() {
        let (mut conn, config, base_ms) = (Connection::open_in_memory().unwrap(), GuiConfigFile::default(), 1_788_566_400_000_i64);
        initialize_usage_schema(&conn).unwrap();
        let (models, providers) = (["gpt-5", "claude-sonnet-4-5", "gemini-2.5-pro", "deepseek-chat", "o3-mini"], ["openai", "anthropic", "google", "deepseek", "xai"]);
        let mut inserted = 0usize;
        for size in [10_000usize, 100_000, 300_000] {
            let tx = conn.transaction().unwrap();
            {
                let mut stmt = tx.prepare("INSERT INTO usage_events(event_key,timestamp,timestamp_ms,local_hour,model,provider,source,auth_index,api_key_hash,latency_ms,ttft_ms,input_tokens,output_tokens,total_tokens,created_at) VALUES (?1,'2026-09-05T00:00:00Z',?2,?3,?4,?5,?6,?7,?8,3000,1000,1000,200,1200,'2026-09-05T00:00:00Z')").unwrap();
                while inserted < size {
                    inserted += 1;
                    stmt.execute(params![format!("ev-{inserted}"), base_ms + (inserted as i64) * 2_000, format!("2026-09-05-{:02}", inserted % 24), models[inserted % 5], providers[inserted % 5], format!("source-{}", inserted % 20), format!("auth-{}", inserted % 10), format!("key-{}", inserted % 15)]).unwrap();
                }
            }
            tx.commit().unwrap();
            let q = UsageQuery::default();
            let t_sync = Instant::now(); sync_usage_rollups(&conn).unwrap(); let sync_ms = t_sync.elapsed().as_secs_f64() * 1000.0;
            let t_raw = Instant::now(); let raw = load_raw_overview(&conn, &q).unwrap(); let raw_ms = t_raw.elapsed().as_secs_f64() * 1000.0;
            let mut samples: Vec<f64> = (0..4).map(|_| {
                let t = Instant::now();
                let ov = load_usage_overview(&conn, &q).unwrap();
                let _ = load_usage_analysis_with_notes(&conn, &q, &config, &HashMap::new()).unwrap();
                let _ = load_usage_pricing(&conn, &q).unwrap();
                let _ = load_usage_events_with_notes(&conn, &q, &config, &HashMap::new()).unwrap();
                assert_eq!(ov.total_requests, raw.total_requests);
                t.elapsed().as_secs_f64() * 1000.0
            }).collect();
            samples.sort_by(|a, b| a.total_cmp(b));
            println!("BENCH rows={size} raw_overview_only_ms={raw_ms:.2} fast_full_dashboard_4rpc_ms={:.2} speedup={:.1}x rollup_catchup_ms={sync_ms:.2}", samples[1], raw_ms / samples[1].max(0.01));
        }
    }
}
