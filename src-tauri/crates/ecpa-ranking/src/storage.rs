use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension};
use std::collections::HashMap;

pub(crate) const DEFAULT_RANKING_SERVICE_URL: &str = "https://ranking.router-for.ai";
pub(crate) const RANKING_STATE_NOT_JOINED: &str = "not_joined";
pub(crate) const RANKING_STATE_PENDING_OAUTH: &str = "pending_oauth";
pub(crate) const RANKING_STATE_ACTIVE: &str = "active";
pub(crate) const RANKING_STATE_PAUSED: &str = "paused";
pub(crate) const RANKING_STATE_WITHDRAWN: &str = "withdrawn";
pub(crate) const RANKING_STATE_DISABLED: &str = "disabled";
pub(crate) const RANKING_STATE_AUTH_INVALID: &str = "auth_invalid";
pub(crate) const RANKING_STATE_SERVER_ID_MISMATCH: &str = "server_id_mismatch";
pub(crate) const RANKING_STATE_SERVICE_URL_MISMATCH: &str = "service_url_mismatch";

pub(crate) const RANKING_DAY_IDLE: &str = "idle";
pub(crate) const RANKING_DAY_PENDING: &str = "pending";
pub(crate) const RANKING_DAY_SYNCED: &str = "synced";
pub(crate) const RANKING_DAY_RETRYING: &str = "retrying";
pub(crate) const RANKING_DAY_CONFLICT: &str = "conflict";
pub(crate) const RANKING_DAY_REGRESSION_HOLD: &str = "regression_hold";
pub(crate) const RANKING_DAY_EXPIRED: &str = "expired";
pub(crate) const RANKING_DAY_ERROR: &str = "error";
pub(crate) const RANKING_CONFIG_CONFLICT_ERR: &str = "ranking_config_conflict";

pub(crate) const DEFAULT_RANKING_SYNC_INTERVAL_SECS: i64 = 120;
pub(crate) const MIN_RANKING_SYNC_INTERVAL_SECS: i64 = 30;
pub(crate) const MAX_RANKING_SYNC_INTERVAL_SECS: i64 = 86_400;
const RANKING_DAY_STATE_RETENTION_DAYS: i64 = 14;
const DAY_BUCKET_MS: i64 = 86_400_000;

pub(crate) fn normalize_sync_interval_secs(raw: i64) -> i64 {
    if raw <= 0 { DEFAULT_RANKING_SYNC_INTERVAL_SECS } else { raw.clamp(MIN_RANKING_SYNC_INTERVAL_SECS, MAX_RANKING_SYNC_INTERVAL_SECS) }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RankingConfig {
    pub(crate) service_url: String, pub(crate) reporting_enabled: bool, pub(crate) participation_state: String,
    pub(crate) credential_ciphertext: Vec<u8>, pub(crate) credential_nonce: Vec<u8>, pub(crate) has_credential: bool,
    pub(crate) bound_server_id: String, pub(crate) client_id: String, pub(crate) display_name: String,
    pub(crate) avatar_id: String, pub(crate) avatar_url: String, pub(crate) pending_request_id: String,
    pub(crate) pending_authorize_url: String, pub(crate) pending_started_at_ms: Option<i64>,
    pub(crate) pending_expires_at_ms: Option<i64>, pub(crate) last_sync_at_ms: Option<i64>,
    pub(crate) last_error_code: String, pub(crate) last_error_message: String, pub(crate) last_error_at_ms: Option<i64>,
    pub(crate) sync_interval_seconds: i64, pub(crate) config_revision: i64, pub(crate) updated_at_ms: i64,
}

impl RankingConfig {
    pub(crate) fn default_opt_out() -> Self {
        Self {
            service_url: DEFAULT_RANKING_SERVICE_URL.to_string(),
            participation_state: RANKING_STATE_NOT_JOINED.to_string(),
            sync_interval_seconds: DEFAULT_RANKING_SYNC_INTERVAL_SECS,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RankingDayState {
    pub(crate) utc_day: String, pub(crate) service_url: String, pub(crate) server_id: String,
    pub(crate) pending_revision: Option<i64>, pub(crate) pending_digest: String, pub(crate) pending_payload_json: String,
    pub(crate) pending_requests: i64, pub(crate) pending_tokens: i64, pub(crate) pending_models: i64,
    pub(crate) committed_revision: i64, pub(crate) committed_digest: String, pub(crate) committed_requests: i64,
    pub(crate) committed_tokens: i64, pub(crate) committed_models: i64, pub(crate) committed_at_ms: Option<i64>,
    pub(crate) remote_conflict_revision: Option<i64>, pub(crate) last_attempt_at_ms: Option<i64>,
    pub(crate) last_status: String, pub(crate) last_error_code: String, pub(crate) last_error_message: String,
    pub(crate) next_retry_at_ms: Option<i64>, pub(crate) consecutive_failures: i64, pub(crate) updated_at_ms: i64,
}

impl RankingDayState {
    pub(crate) fn idle(utc_day: &str, service_url: &str, server_id: &str) -> Self {
        Self { utc_day: utc_day.into(), service_url: service_url.into(), server_id: server_id.into(), last_status: RANKING_DAY_IDLE.into(), ..Self::default() }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RankingModelAggregate {
    pub(crate) model: String, pub(crate) response_model: String, pub(crate) total_tokens: i64,
    pub(crate) input_tokens: i64, pub(crate) output_tokens: i64, pub(crate) cache_read_tokens: i64,
    pub(crate) cache_write_tokens: i64, pub(crate) reasoning_tokens: i64, pub(crate) request_count: i64,
    pub(crate) success_count: i64, pub(crate) ttft_sum_ms: i64, pub(crate) ttft_samples: i64,
    pub(crate) latency_sum_ms: i64, pub(crate) latency_samples: i64,
}

#[derive(Clone, Debug)]
pub(crate) struct RankingDailySnapshot {
    #[allow(dead_code)] pub(crate) utc_day: String,
    pub(crate) source: String, pub(crate) is_detail_retained: bool,
    pub(crate) pending_inbox_count: i64, pub(crate) has_ingest_gap: bool,
    pub(crate) models: Vec<RankingModelAggregate>,
}

pub(crate) fn ensure_ranking_tables(connection: &Connection) -> Result<(), String> {
    ecpa_usage::ensure_ranking_tables(connection)
}

fn normalize_config_for_write(mut cfg: RankingConfig, now_ms: i64) -> RankingConfig {
    cfg.service_url = cfg.service_url.trim().to_string();
    if cfg.service_url.is_empty() { cfg.service_url = DEFAULT_RANKING_SERVICE_URL.to_string(); }
    cfg.participation_state = cfg.participation_state.trim().to_string();
    if cfg.participation_state.is_empty() { cfg.participation_state = RANKING_STATE_NOT_JOINED.to_string(); }
    cfg.sync_interval_seconds = normalize_sync_interval_secs(cfg.sync_interval_seconds);
    if cfg.updated_at_ms <= 0 { cfg.updated_at_ms = now_ms; }
    cfg
}

fn opt_i64_sql(v: Option<i64>) -> SqlValue { v.map_or(SqlValue::Null, SqlValue::Integer) }
fn opt_blob_sql(bytes: &[u8]) -> SqlValue { if bytes.is_empty() { SqlValue::Null } else { SqlValue::Blob(bytes.to_vec()) } }

pub(crate) fn get_ranking_config(connection: &Connection) -> Result<RankingConfig, String> {
    let mut stmt = connection.prepare_cached(
        "SELECT service_url, reporting_enabled, participation_state, credential_ciphertext, credential_nonce, \
         bound_server_id, client_id, display_name, avatar_id, avatar_url, pending_request_id, pending_authorize_url, \
         pending_started_at_ms, pending_expires_at_ms, last_sync_at_ms, last_error_code, last_error_message, \
         last_error_at_ms, sync_interval_seconds, config_revision, updated_at_ms FROM usage_ranking_config WHERE id = 1",
    ).map_err(|e| format!("Failed to read usage ranking config: {e}"))?;
    let row = stmt.query_row([], |r| {
        let ct: Vec<u8> = r.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default();
        let nc: Vec<u8> = r.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default();
        let url: String = r.get(0)?;
        let st: String = r.get(2)?;
        Ok(RankingConfig {
            service_url: if url.trim().is_empty() { DEFAULT_RANKING_SERVICE_URL.into() } else { url },
            reporting_enabled: r.get::<_, i64>(1)? == 1,
            participation_state: if st.trim().is_empty() { RANKING_STATE_NOT_JOINED.into() } else { st },
            has_credential: !ct.is_empty() && !nc.is_empty(),
            credential_ciphertext: ct, credential_nonce: nc,
            bound_server_id: r.get(5)?, client_id: r.get(6)?, display_name: r.get(7)?, avatar_id: r.get(8)?,
            avatar_url: r.get(9)?, pending_request_id: r.get(10)?, pending_authorize_url: r.get(11)?,
            pending_started_at_ms: r.get(12)?, pending_expires_at_ms: r.get(13)?, last_sync_at_ms: r.get(14)?,
            last_error_code: r.get(15)?, last_error_message: r.get(16)?, last_error_at_ms: r.get(17)?,
            sync_interval_seconds: normalize_sync_interval_secs(r.get(18)?),
            config_revision: r.get(19)?, updated_at_ms: r.get(20)?,
        })
    }).optional().map_err(|e| format!("Failed to read usage ranking config: {e}"))?;
    Ok(row.unwrap_or_else(RankingConfig::default_opt_out))
}

const CONFIG_INSERT_COLS: &str = "id, service_url, reporting_enabled, participation_state, credential_ciphertext, credential_nonce, bound_server_id, client_id, display_name, avatar_id, avatar_url, pending_request_id, pending_authorize_url, pending_started_at_ms, pending_expires_at_ms, last_sync_at_ms, last_error_code, last_error_message, last_error_at_ms, sync_interval_seconds, config_revision, updated_at_ms";

fn exec_config_write(connection: &Connection, sql: &str, cfg: &RankingConfig, expected_rev: Option<i64>, ctx: &str) -> Result<usize, String> {
    let mut vals = vec![
        SqlValue::Text(cfg.service_url.clone()), SqlValue::Integer(i64::from(cfg.reporting_enabled)),
        SqlValue::Text(cfg.participation_state.clone()), opt_blob_sql(&cfg.credential_ciphertext),
        opt_blob_sql(&cfg.credential_nonce), SqlValue::Text(cfg.bound_server_id.clone()),
        SqlValue::Text(cfg.client_id.clone()), SqlValue::Text(cfg.display_name.clone()),
        SqlValue::Text(cfg.avatar_id.clone()), SqlValue::Text(cfg.avatar_url.clone()),
        SqlValue::Text(cfg.pending_request_id.clone()), SqlValue::Text(cfg.pending_authorize_url.clone()),
        opt_i64_sql(cfg.pending_started_at_ms), opt_i64_sql(cfg.pending_expires_at_ms),
        opt_i64_sql(cfg.last_sync_at_ms), SqlValue::Text(cfg.last_error_code.clone()),
        SqlValue::Text(cfg.last_error_message.clone()), opt_i64_sql(cfg.last_error_at_ms),
        SqlValue::Integer(cfg.sync_interval_seconds), SqlValue::Integer(cfg.updated_at_ms),
    ];
    if let Some(rev) = expected_rev { vals.push(SqlValue::Integer(rev)); }
    connection.prepare_cached(sql).and_then(|mut s| s.execute(params_from_iter(vals.iter()))).map_err(|e| format!("{ctx}: {e}"))
}

pub(crate) fn save_ranking_config(connection: &Connection, cfg: RankingConfig, expected_revision: i64, now_ms: i64) -> Result<i64, String> {
    let cfg = normalize_config_for_write(cfg, now_ms);
    let affected = if expected_revision == 0 {
        let sql = format!("INSERT INTO usage_ranking_config ({CONFIG_INSERT_COLS}) VALUES (1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,1,?20) ON CONFLICT(id) DO NOTHING");
        exec_config_write(connection, &sql, &cfg, None, "Failed to insert usage ranking config")?
    } else {
        exec_config_write(
            connection,
            "UPDATE usage_ranking_config SET service_url=?1, reporting_enabled=?2, participation_state=?3, \
             credential_ciphertext=?4, credential_nonce=?5, bound_server_id=?6, client_id=?7, display_name=?8, \
             avatar_id=?9, avatar_url=?10, pending_request_id=?11, pending_authorize_url=?12, pending_started_at_ms=?13, \
             pending_expires_at_ms=?14, last_sync_at_ms=?15, last_error_code=?16, last_error_message=?17, last_error_at_ms=?18, \
             sync_interval_seconds=?19, config_revision=config_revision+1, updated_at_ms=?20 WHERE id=1 AND config_revision=?21",
            &cfg, Some(expected_revision), "Failed to update usage ranking config",
        )?
    };
    if affected != 1 { return Err(RANKING_CONFIG_CONFLICT_ERR.to_string()); }
    Ok(if expected_revision == 0 { 1 } else { expected_revision + 1 })
}

pub(crate) fn upsert_ranking_config(connection: &Connection, cfg: RankingConfig, now_ms: i64) -> Result<i64, String> {
    let cfg = normalize_config_for_write(cfg, now_ms);
    let sql = format!(
        "INSERT INTO usage_ranking_config ({CONFIG_INSERT_COLS}) VALUES (1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,1,?20) \
         ON CONFLICT(id) DO UPDATE SET service_url=excluded.service_url, reporting_enabled=excluded.reporting_enabled, \
         participation_state=excluded.participation_state, credential_ciphertext=excluded.credential_ciphertext, \
         credential_nonce=excluded.credential_nonce, bound_server_id=excluded.bound_server_id, client_id=excluded.client_id, \
         display_name=excluded.display_name, avatar_id=excluded.avatar_id, avatar_url=excluded.avatar_url, \
         pending_request_id=excluded.pending_request_id, pending_authorize_url=excluded.pending_authorize_url, \
         pending_started_at_ms=excluded.pending_started_at_ms, pending_expires_at_ms=excluded.pending_expires_at_ms, \
         last_sync_at_ms=excluded.last_sync_at_ms, last_error_code=excluded.last_error_code, last_error_message=excluded.last_error_message, \
         last_error_at_ms=excluded.last_error_at_ms, sync_interval_seconds=excluded.sync_interval_seconds, \
         config_revision=usage_ranking_config.config_revision+1, updated_at_ms=excluded.updated_at_ms"
    );
    exec_config_write(connection, &sql, &cfg, None, "Failed to upsert usage ranking config")?;
    connection.query_row("SELECT config_revision FROM usage_ranking_config WHERE id = 1", [], |r| r.get(0))
        .map_err(|e| format!("Failed to read updated ranking config revision: {e}"))
}

pub(crate) fn record_ranking_sync_outcome(connection: &Connection, cfg: &RankingConfig, now_ms: i64) -> Result<(), String> {
    let updated_at_ms = if cfg.updated_at_ms > 0 { cfg.updated_at_ms } else { now_ms };
    connection
        .prepare_cached("UPDATE usage_ranking_config SET last_sync_at_ms=?1, last_error_code=?2, last_error_message=?3, last_error_at_ms=?4, updated_at_ms=?5 WHERE id=1")
        .and_then(|mut s| s.execute(params![cfg.last_sync_at_ms, cfg.last_error_code, cfg.last_error_message, cfg.last_error_at_ms, updated_at_ms]))
        .map(|_| ()).map_err(|e| format!("Failed to record usage ranking sync outcome: {e}"))
}

pub(crate) fn reset_ranking_state(connection: &mut Connection, service_url: &str, now_ms: i64) -> Result<RankingConfig, String> {
    let mut cfg = RankingConfig::default_opt_out();
    let trimmed = service_url.trim();
    if !trimmed.is_empty() { cfg.service_url = trimmed.to_string(); }
    cfg.updated_at_ms = now_ms;
    let tx = connection.transaction().map_err(|e| format!("Failed to begin ranking reset transaction: {e}"))?;
    tx.execute("DELETE FROM usage_ranking_day_state", []).map_err(|e| format!("Failed to clear ranking day state: {e}"))?;
    cfg.config_revision = upsert_ranking_config(&tx, cfg.clone(), now_ms)?;
    tx.commit().map_err(|e| format!("Failed to commit ranking reset transaction: {e}"))?;
    Ok(cfg)
}

fn scan_day_state(r: &rusqlite::Row<'_>) -> rusqlite::Result<RankingDayState> {
    Ok(RankingDayState {
        utc_day: r.get(0)?, service_url: r.get(1)?, server_id: r.get(2)?, pending_revision: r.get(3)?,
        pending_digest: r.get(4)?, pending_payload_json: r.get(5)?, pending_requests: r.get(6)?,
        pending_tokens: r.get(7)?, pending_models: r.get(8)?, committed_revision: r.get(9)?,
        committed_digest: r.get(10)?, committed_requests: r.get(11)?, committed_tokens: r.get(12)?,
        committed_models: r.get(13)?, committed_at_ms: r.get(14)?, remote_conflict_revision: r.get(15)?,
        last_attempt_at_ms: r.get(16)?, last_status: r.get(17)?, last_error_code: r.get(18)?,
        last_error_message: r.get(19)?, next_retry_at_ms: r.get(20)?, consecutive_failures: r.get(21)?,
        updated_at_ms: r.get(22)?,
    })
}

const DAY_STATE_COLS: &str = "utc_day, service_url, server_id, pending_revision, pending_digest, pending_payload_json, pending_requests, pending_tokens, pending_models, committed_revision, committed_digest, committed_requests, committed_tokens, committed_models, committed_at_ms, remote_conflict_revision, last_attempt_at_ms, last_status, last_error_code, last_error_message, next_retry_at_ms, consecutive_failures, updated_at_ms";

pub(crate) fn get_ranking_day_state(connection: &Connection, utc_day: &str) -> Result<Option<RankingDayState>, String> {
    parse_ranking_utc_day(utc_day)?;
    let sql = format!("SELECT {DAY_STATE_COLS} FROM usage_ranking_day_state WHERE utc_day = ?1");
    connection.prepare_cached(&sql).and_then(|mut s| s.query_row(params![utc_day], scan_day_state).optional())
        .map_err(|e| format!("Failed to read ranking day state: {e}"))
}

pub(crate) fn list_ranking_day_states(connection: &Connection, utc_days: &[&str]) -> Result<HashMap<String, RankingDayState>, String> {
    let mut map = HashMap::with_capacity(utc_days.len());
    if utc_days.is_empty() { return Ok(map); }
    for day in utc_days { parse_ranking_utc_day(day)?; }
    let sql = format!("SELECT {DAY_STATE_COLS} FROM usage_ranking_day_state WHERE utc_day IN ({})", vec!["?"; utc_days.len()].join(","));
    let mut stmt = connection.prepare_cached(&sql).map_err(|e| format!("Failed to read ranking day states: {e}"))?;
    for row in stmt.query_map(params_from_iter(utc_days.iter()), scan_day_state).map_err(|e| format!("Failed to read ranking day states: {e}"))? {
        let state = row.map_err(|e| format!("Failed to scan ranking day state: {e}"))?;
        map.insert(state.utc_day.clone(), state);
    }
    Ok(map)
}

pub(crate) fn upsert_ranking_day_state(connection: &Connection, s: &RankingDayState, now_utc: DateTime<Utc>) -> Result<(), String> {
    parse_ranking_utc_day(&s.utc_day)?;
    let updated_at_ms = if s.updated_at_ms > 0 { s.updated_at_ms } else { now_utc.timestamp_millis() };
    let last_status = if s.last_status.trim().is_empty() { RANKING_DAY_IDLE } else { s.last_status.trim() };
    let sql = format!(
        "INSERT INTO usage_ranking_day_state ({DAY_STATE_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23) \
         ON CONFLICT(utc_day) DO UPDATE SET service_url=excluded.service_url, server_id=excluded.server_id, \
         pending_revision=excluded.pending_revision, pending_digest=excluded.pending_digest, pending_payload_json=excluded.pending_payload_json, \
         pending_requests=excluded.pending_requests, pending_tokens=excluded.pending_tokens, pending_models=excluded.pending_models, \
         committed_revision=excluded.committed_revision, committed_digest=excluded.committed_digest, committed_requests=excluded.committed_requests, \
         committed_tokens=excluded.committed_tokens, committed_models=excluded.committed_models, committed_at_ms=excluded.committed_at_ms, \
         remote_conflict_revision=excluded.remote_conflict_revision, last_attempt_at_ms=excluded.last_attempt_at_ms, last_status=excluded.last_status, \
         last_error_code=excluded.last_error_code, last_error_message=excluded.last_error_message, next_retry_at_ms=excluded.next_retry_at_ms, \
         consecutive_failures=excluded.consecutive_failures, updated_at_ms=excluded.updated_at_ms"
    );
    connection.prepare_cached(&sql).and_then(|mut st| st.execute(params![
        s.utc_day, s.service_url, s.server_id, s.pending_revision, s.pending_digest, s.pending_payload_json,
        s.pending_requests, s.pending_tokens, s.pending_models, s.committed_revision, s.committed_digest,
        s.committed_requests, s.committed_tokens, s.committed_models, s.committed_at_ms, s.remote_conflict_revision,
        s.last_attempt_at_ms, last_status, s.last_error_code, s.last_error_message, s.next_retry_at_ms,
        s.consecutive_failures, updated_at_ms,
    ])).map_err(|e| format!("Failed to upsert ranking day state: {e}"))?;
    let cutoff = (now_utc - Duration::days(RANKING_DAY_STATE_RETENTION_DAYS)).format("%Y-%m-%d").to_string();
    let _ = connection.execute("DELETE FROM usage_ranking_day_state WHERE utc_day < ?1", params![cutoff]);
    Ok(())
}

pub(crate) fn parse_ranking_utc_day(raw: &str) -> Result<DateTime<Utc>, String> {
    let trimmed = raw.trim();
    if trimmed.len() != 10 { return Err(format!("invalid UTC day {raw:?}")); }
    let date = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").map_err(|_| format!("invalid UTC day {raw:?}"))?;
    if date.format("%Y-%m-%d").to_string() != trimmed { return Err(format!("invalid UTC day {raw:?}")); }
    let naive = date.and_hms_opt(0, 0, 0).ok_or_else(|| format!("invalid UTC day {raw:?}"))?;
    Ok(Utc.from_utc_datetime(&naive))
}

pub(crate) fn read_ranking_daily_snapshot(connection: &Connection, utc_day: &str) -> Result<RankingDailySnapshot, String> {
    let day_start_ms = parse_ranking_utc_day(utc_day)?.timestamp_millis();
    let day_end_ms = day_start_ms + DAY_BUCKET_MS - 1;
    let horizon_ms: i64 = connection
        .prepare_cached("SELECT value FROM usage_metadata WHERE key = ?1")
        .and_then(|mut s| s.query_row(params![ecpa_usage::USAGE_RANKING_HORIZON_KEY], |r| r.get::<_, String>(0)).optional())
        .map_err(|e| format!("Failed to read ranking detail horizon: {e}"))?
        .and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let pending_inbox_count: i64 = connection
        .prepare_cached("SELECT COUNT(1) FROM usage_inbox WHERE status = 'pending'")
        .and_then(|mut s| s.query_row([], |r| r.get(0)))
        .map_err(|e| format!("Failed to read pending usage inbox count: {e}"))?;
    if horizon_ms > day_start_ms {
        return Ok(RankingDailySnapshot {
            utc_day: utc_day.into(), source: "usage_detail_pruned".into(), is_detail_retained: false,
            pending_inbox_count, has_ingest_gap: false, models: Vec::new(),
        });
    }
    let mut stmt = connection.prepare_cached(
        "SELECT model, COALESCE(response_model, '') AS response_model, \
         COALESCE(SUM(MAX(total_tokens, 0)), 0), COALESCE(SUM(MAX(input_tokens, 0)), 0), \
         COALESCE(SUM(MAX(output_tokens, 0)), 0), COALESCE(SUM(MAX(cache_read_tokens, 0)), 0), \
         COALESCE(SUM(MAX(cache_creation_tokens, 0)), 0), COALESCE(SUM(MAX(reasoning_tokens, 0)), 0), \
         COUNT(1), COALESCE(SUM(CASE WHEN failed=0 AND canceled=0 THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN failed=0 AND canceled=0 AND generate!=0 AND ttft_ms IS NOT NULL AND ttft_ms>0 AND ttft_ms<=3600000 THEN ttft_ms ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN failed=0 AND canceled=0 AND generate!=0 AND ttft_ms IS NOT NULL AND ttft_ms>0 AND ttft_ms<=3600000 THEN 1 ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN failed=0 AND canceled=0 AND generate!=0 AND latency_ms>0 AND latency_ms<=3600000 THEN latency_ms ELSE 0 END), 0), \
         COALESCE(SUM(CASE WHEN failed=0 AND canceled=0 AND generate!=0 AND latency_ms>0 AND latency_ms<=3600000 THEN 1 ELSE 0 END), 0) \
         FROM usage_events WHERE timestamp_ms >= ?1 AND timestamp_ms <= ?2 \
         AND (generate!=0 OR total_tokens>0 OR input_tokens>0 OR output_tokens>0 OR cached_tokens>0 OR cache_read_tokens>0 OR cache_creation_tokens>0 OR reasoning_tokens>0) \
         GROUP BY model, COALESCE(response_model, '') ORDER BY 3 DESC, 9 DESC, model ASC, response_model ASC",
    ).map_err(|e| format!("Failed to prepare ranking daily snapshot query: {e}"))?;
    let models = stmt.query_map(params![day_start_ms, day_end_ms], |r| Ok(RankingModelAggregate {
        model: r.get(0)?, response_model: r.get(1)?, total_tokens: r.get(2)?, input_tokens: r.get(3)?,
        output_tokens: r.get(4)?, cache_read_tokens: r.get(5)?, cache_write_tokens: r.get(6)?,
        reasoning_tokens: r.get(7)?, request_count: r.get(8)?, success_count: r.get(9)?,
        ttft_sum_ms: r.get(10)?, ttft_samples: r.get(11)?, latency_sum_ms: r.get(12)?, latency_samples: r.get(13)?,
    })).map_err(|e| format!("Failed to query ranking daily snapshot: {e}"))?
        .collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to scan ranking daily model row: {e}"))?;
    Ok(RankingDailySnapshot { utc_day: utc_day.into(), source: "usage_events".into(), is_detail_retained: true, pending_inbox_count, has_ingest_gap: false, models })
}
