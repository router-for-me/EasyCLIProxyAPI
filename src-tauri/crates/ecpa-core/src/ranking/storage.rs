use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};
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

pub(crate) fn normalize_sync_interval_secs(raw: i64) -> i64 {
    if raw <= 0 {
        DEFAULT_RANKING_SYNC_INTERVAL_SECS
    } else {
        raw.clamp(MIN_RANKING_SYNC_INTERVAL_SECS, MAX_RANKING_SYNC_INTERVAL_SECS)
    }
}

const RANKING_DAY_STATE_RETENTION_DAYS: i64 = 14;
const DAY_BUCKET_MS: i64 = 86_400_000;

#[derive(Clone, Debug)]
pub(crate) struct RankingConfig {
    pub(crate) service_url: String,
    pub(crate) reporting_enabled: bool,
    pub(crate) participation_state: String,
    pub(crate) credential_ciphertext: Vec<u8>,
    pub(crate) credential_nonce: Vec<u8>,
    pub(crate) has_credential: bool,
    pub(crate) bound_server_id: String,
    pub(crate) client_id: String,
    pub(crate) display_name: String,
    pub(crate) avatar_id: String,
    pub(crate) avatar_url: String,
    pub(crate) pending_request_id: String,
    pub(crate) pending_authorize_url: String,
    pub(crate) pending_started_at_ms: Option<i64>,
    pub(crate) pending_expires_at_ms: Option<i64>,
    pub(crate) last_sync_at_ms: Option<i64>,
    pub(crate) last_error_code: String,
    pub(crate) last_error_message: String,
    pub(crate) last_error_at_ms: Option<i64>,
    pub(crate) sync_interval_seconds: i64,
    pub(crate) config_revision: i64,
    pub(crate) updated_at_ms: i64,
}

impl RankingConfig {
    pub(crate) fn default_opt_out() -> Self {
        Self {
            service_url: DEFAULT_RANKING_SERVICE_URL.to_string(),
            reporting_enabled: false,
            participation_state: RANKING_STATE_NOT_JOINED.to_string(),
            credential_ciphertext: Vec::new(),
            credential_nonce: Vec::new(),
            has_credential: false,
            bound_server_id: String::new(),
            client_id: String::new(),
            display_name: String::new(),
            avatar_id: String::new(),
            avatar_url: String::new(),
            pending_request_id: String::new(),
            pending_authorize_url: String::new(),
            pending_started_at_ms: None,
            pending_expires_at_ms: None,
            last_sync_at_ms: None,
            last_error_code: String::new(),
            last_error_message: String::new(),
            last_error_at_ms: None,
            sync_interval_seconds: DEFAULT_RANKING_SYNC_INTERVAL_SECS,
            config_revision: 0,
            updated_at_ms: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RankingDayState {
    pub(crate) utc_day: String,
    pub(crate) service_url: String,
    pub(crate) server_id: String,
    pub(crate) pending_revision: Option<i64>,
    pub(crate) pending_digest: String,
    pub(crate) pending_payload_json: String,
    pub(crate) pending_requests: i64,
    pub(crate) pending_tokens: i64,
    pub(crate) pending_models: i64,
    pub(crate) committed_revision: i64,
    pub(crate) committed_digest: String,
    pub(crate) committed_requests: i64,
    pub(crate) committed_tokens: i64,
    pub(crate) committed_models: i64,
    pub(crate) committed_at_ms: Option<i64>,
    pub(crate) remote_conflict_revision: Option<i64>,
    pub(crate) last_attempt_at_ms: Option<i64>,
    pub(crate) last_status: String,
    pub(crate) last_error_code: String,
    pub(crate) last_error_message: String,
    pub(crate) next_retry_at_ms: Option<i64>,
    pub(crate) consecutive_failures: i64,
    pub(crate) updated_at_ms: i64,
}

impl RankingDayState {
    pub(crate) fn idle(utc_day: &str, service_url: &str, server_id: &str) -> Self {
        Self {
            utc_day: utc_day.to_string(),
            service_url: service_url.to_string(),
            server_id: server_id.to_string(),
            pending_revision: None,
            pending_digest: String::new(),
            pending_payload_json: String::new(),
            pending_requests: 0,
            pending_tokens: 0,
            pending_models: 0,
            committed_revision: 0,
            committed_digest: String::new(),
            committed_requests: 0,
            committed_tokens: 0,
            committed_models: 0,
            committed_at_ms: None,
            remote_conflict_revision: None,
            last_attempt_at_ms: None,
            last_status: RANKING_DAY_IDLE.to_string(),
            last_error_code: String::new(),
            last_error_message: String::new(),
            next_retry_at_ms: None,
            consecutive_failures: 0,
            updated_at_ms: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RankingModelAggregate {
    pub(crate) model: String,
    pub(crate) response_model: String,
    pub(crate) total_tokens: i64,
    pub(crate) input_tokens: i64,
    pub(crate) output_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_write_tokens: i64,
    pub(crate) reasoning_tokens: i64,
    pub(crate) request_count: i64,
    pub(crate) success_count: i64,
    pub(crate) ttft_sum_ms: i64,
    pub(crate) ttft_samples: i64,
    pub(crate) latency_sum_ms: i64,
    pub(crate) latency_samples: i64,
}

#[derive(Clone, Debug)]
pub(crate) struct RankingDailySnapshot {
    #[allow(dead_code)]
    pub(crate) utc_day: String,
    pub(crate) source: String,
    pub(crate) is_detail_retained: bool,
    pub(crate) pending_inbox_count: i64,
    pub(crate) has_ingest_gap: bool,
    pub(crate) models: Vec<RankingModelAggregate>,
}

pub(crate) fn ensure_ranking_tables(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS usage_ranking_config (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                service_url TEXT NOT NULL DEFAULT 'https://ranking.router-for.ai',
                reporting_enabled INTEGER NOT NULL DEFAULT 0 CHECK (reporting_enabled IN (0, 1)),
                participation_state TEXT NOT NULL DEFAULT 'not_joined',
                credential_ciphertext BLOB,
                credential_nonce BLOB,
                bound_server_id TEXT NOT NULL DEFAULT '',
                client_id TEXT NOT NULL DEFAULT '',
                display_name TEXT NOT NULL DEFAULT '',
                avatar_id TEXT NOT NULL DEFAULT '',
                avatar_url TEXT NOT NULL DEFAULT '',
                pending_request_id TEXT NOT NULL DEFAULT '',
                pending_authorize_url TEXT NOT NULL DEFAULT '',
                pending_started_at_ms INTEGER,
                pending_expires_at_ms INTEGER,
                last_sync_at_ms INTEGER,
                last_error_code TEXT NOT NULL DEFAULT '',
                last_error_message TEXT NOT NULL DEFAULT '',
                last_error_at_ms INTEGER,
                sync_interval_seconds INTEGER NOT NULL DEFAULT 120,
                config_revision INTEGER NOT NULL DEFAULT 1,
                updated_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS usage_ranking_day_state (
                utc_day TEXT PRIMARY KEY,
                service_url TEXT NOT NULL DEFAULT '',
                server_id TEXT NOT NULL DEFAULT '',
                pending_revision INTEGER,
                pending_digest TEXT NOT NULL DEFAULT '',
                pending_payload_json TEXT NOT NULL DEFAULT '',
                pending_requests INTEGER NOT NULL DEFAULT 0,
                pending_tokens INTEGER NOT NULL DEFAULT 0,
                pending_models INTEGER NOT NULL DEFAULT 0,
                committed_revision INTEGER NOT NULL DEFAULT 0,
                committed_digest TEXT NOT NULL DEFAULT '',
                committed_requests INTEGER NOT NULL DEFAULT 0,
                committed_tokens INTEGER NOT NULL DEFAULT 0,
                committed_models INTEGER NOT NULL DEFAULT 0,
                committed_at_ms INTEGER,
                remote_conflict_revision INTEGER,
                last_attempt_at_ms INTEGER,
                last_status TEXT NOT NULL DEFAULT 'idle',
                last_error_code TEXT NOT NULL DEFAULT '',
                last_error_message TEXT NOT NULL DEFAULT '',
                next_retry_at_ms INTEGER,
                consecutive_failures INTEGER NOT NULL DEFAULT 0,
                updated_at_ms INTEGER NOT NULL
            ) WITHOUT ROWID;
            "#,
        )
        .map_err(|error| format!("Failed to ensure ranking SQLite tables: {error}"))?;
    ensure_ranking_config_columns(connection)
}

pub(crate) fn ensure_ranking_config_columns(connection: &Connection) -> Result<(), String> {
    let mut stmt = connection
        .prepare("PRAGMA table_info(usage_ranking_config)")
        .map_err(|error| format!("Failed to inspect usage_ranking_config columns: {error}"))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|error| format!("Failed to read usage_ranking_config columns: {error}"))?;
    let mut has_sync_interval = false;
    for col in cols {
        let name = col.map_err(|error| format!("Failed to scan ranking column name: {error}"))?;
        if name == "sync_interval_seconds" {
            has_sync_interval = true;
            break;
        }
    }
    if !has_sync_interval {
        connection
            .execute(
                "ALTER TABLE usage_ranking_config ADD COLUMN sync_interval_seconds INTEGER NOT NULL DEFAULT 120",
                [],
            )
            .map_err(|error| {
                format!("Failed to add usage_ranking_config.sync_interval_seconds column: {error}")
            })?;
    }
    Ok(())
}

fn normalize_config_for_write(mut cfg: RankingConfig, now_ms: i64) -> RankingConfig {
    cfg.service_url = cfg.service_url.trim().to_string();
    if cfg.service_url.is_empty() {
        cfg.service_url = DEFAULT_RANKING_SERVICE_URL.to_string();
    }
    cfg.participation_state = cfg.participation_state.trim().to_string();
    if cfg.participation_state.is_empty() {
        cfg.participation_state = RANKING_STATE_NOT_JOINED.to_string();
    }
    cfg.sync_interval_seconds = normalize_sync_interval_secs(cfg.sync_interval_seconds);
    if cfg.updated_at_ms <= 0 {
        cfg.updated_at_ms = now_ms;
    }
    cfg
}

fn nullable_blob(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.is_empty() {
        None
    } else {
        Some(bytes)
    }
}

pub(crate) fn get_ranking_config(connection: &Connection) -> Result<RankingConfig, String> {
    let row = connection
        .query_row(
            r#"
            SELECT service_url, reporting_enabled, participation_state,
                   credential_ciphertext, credential_nonce, bound_server_id,
                   client_id, display_name, avatar_id, avatar_url,
                   pending_request_id, pending_authorize_url,
                   pending_started_at_ms, pending_expires_at_ms,
                   last_sync_at_ms, last_error_code, last_error_message, last_error_at_ms,
                   sync_interval_seconds, config_revision, updated_at_ms
            FROM usage_ranking_config
            WHERE id = 1
            "#,
            [],
            |row| {
                let reporting_int: i64 = row.get(1)?;
                let ciphertext: Option<Vec<u8>> = row.get(3)?;
                let nonce: Option<Vec<u8>> = row.get(4)?;
                let ct = ciphertext.unwrap_or_default();
                let nc = nonce.unwrap_or_default();
                let has_credential = !ct.is_empty() && !nc.is_empty();
                let mut service_url: String = row.get(0)?;
                if service_url.trim().is_empty() {
                    service_url = DEFAULT_RANKING_SERVICE_URL.to_string();
                }
                let mut participation_state: String = row.get(2)?;
                if participation_state.trim().is_empty() {
                    participation_state = RANKING_STATE_NOT_JOINED.to_string();
                }
                let raw_interval: i64 = row.get(18)?;
                Ok(RankingConfig {
                    service_url,
                    reporting_enabled: reporting_int == 1,
                    participation_state,
                    credential_ciphertext: ct,
                    credential_nonce: nc,
                    has_credential,
                    bound_server_id: row.get(5)?,
                    client_id: row.get(6)?,
                    display_name: row.get(7)?,
                    avatar_id: row.get(8)?,
                    avatar_url: row.get(9)?,
                    pending_request_id: row.get(10)?,
                    pending_authorize_url: row.get(11)?,
                    pending_started_at_ms: row.get(12)?,
                    pending_expires_at_ms: row.get(13)?,
                    last_sync_at_ms: row.get(14)?,
                    last_error_code: row.get(15)?,
                    last_error_message: row.get(16)?,
                    last_error_at_ms: row.get(17)?,
                    sync_interval_seconds: normalize_sync_interval_secs(raw_interval),
                    config_revision: row.get(19)?,
                    updated_at_ms: row.get(20)?,
                })
            },
        )
        .optional()
        .map_err(|error| format!("Failed to read usage ranking config: {error}"))?;
    Ok(row.unwrap_or_else(RankingConfig::default_opt_out))
}

pub(crate) fn save_ranking_config(
    connection: &Connection,
    cfg: RankingConfig,
    expected_revision: i64,
    now_ms: i64,
) -> Result<i64, String> {
    let cfg = normalize_config_for_write(cfg, now_ms);
    let reporting_int: i64 = if cfg.reporting_enabled { 1 } else { 0 };
    let affected = if expected_revision == 0 {
        connection
            .execute(
                r#"
                INSERT INTO usage_ranking_config (
                    id, service_url, reporting_enabled, participation_state,
                    credential_ciphertext, credential_nonce, bound_server_id,
                    client_id, display_name, avatar_id, avatar_url,
                    pending_request_id, pending_authorize_url,
                    pending_started_at_ms, pending_expires_at_ms,
                    last_sync_at_ms, last_error_code, last_error_message, last_error_at_ms,
                    sync_interval_seconds, config_revision, updated_at_ms
                ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, 1, ?20)
                ON CONFLICT(id) DO NOTHING
                "#,
                params![
                    cfg.service_url,
                    reporting_int,
                    cfg.participation_state,
                    nullable_blob(&cfg.credential_ciphertext),
                    nullable_blob(&cfg.credential_nonce),
                    cfg.bound_server_id,
                    cfg.client_id,
                    cfg.display_name,
                    cfg.avatar_id,
                    cfg.avatar_url,
                    cfg.pending_request_id,
                    cfg.pending_authorize_url,
                    cfg.pending_started_at_ms,
                    cfg.pending_expires_at_ms,
                    cfg.last_sync_at_ms,
                    cfg.last_error_code,
                    cfg.last_error_message,
                    cfg.last_error_at_ms,
                    cfg.sync_interval_seconds,
                    cfg.updated_at_ms,
                ],
            )
            .map_err(|error| format!("Failed to insert usage ranking config: {error}"))?
    } else {
        connection
            .execute(
                r#"
                UPDATE usage_ranking_config
                SET service_url = ?1, reporting_enabled = ?2, participation_state = ?3,
                    credential_ciphertext = ?4, credential_nonce = ?5, bound_server_id = ?6,
                    client_id = ?7, display_name = ?8, avatar_id = ?9, avatar_url = ?10,
                    pending_request_id = ?11, pending_authorize_url = ?12,
                    pending_started_at_ms = ?13, pending_expires_at_ms = ?14,
                    last_sync_at_ms = ?15, last_error_code = ?16, last_error_message = ?17, last_error_at_ms = ?18,
                    sync_interval_seconds = ?19,
                    config_revision = config_revision + 1, updated_at_ms = ?20
                WHERE id = 1 AND config_revision = ?21
                "#,
                params![
                    cfg.service_url,
                    reporting_int,
                    cfg.participation_state,
                    nullable_blob(&cfg.credential_ciphertext),
                    nullable_blob(&cfg.credential_nonce),
                    cfg.bound_server_id,
                    cfg.client_id,
                    cfg.display_name,
                    cfg.avatar_id,
                    cfg.avatar_url,
                    cfg.pending_request_id,
                    cfg.pending_authorize_url,
                    cfg.pending_started_at_ms,
                    cfg.pending_expires_at_ms,
                    cfg.last_sync_at_ms,
                    cfg.last_error_code,
                    cfg.last_error_message,
                    cfg.last_error_at_ms,
                    cfg.sync_interval_seconds,
                    cfg.updated_at_ms,
                    expected_revision,
                ],
            )
            .map_err(|error| format!("Failed to update usage ranking config: {error}"))?
    };
    if affected != 1 {
        return Err(RANKING_CONFIG_CONFLICT_ERR.to_string());
    }
    Ok(if expected_revision == 0 {
        1
    } else {
        expected_revision + 1
    })
}

pub(crate) fn upsert_ranking_config(
    connection: &Connection,
    cfg: RankingConfig,
    now_ms: i64,
) -> Result<i64, String> {
    let cfg = normalize_config_for_write(cfg, now_ms);
    let reporting_int: i64 = if cfg.reporting_enabled { 1 } else { 0 };
    connection
        .execute(
            r#"
            INSERT INTO usage_ranking_config (
                id, service_url, reporting_enabled, participation_state,
                credential_ciphertext, credential_nonce, bound_server_id,
                client_id, display_name, avatar_id, avatar_url,
                pending_request_id, pending_authorize_url,
                pending_started_at_ms, pending_expires_at_ms,
                last_sync_at_ms, last_error_code, last_error_message, last_error_at_ms,
                sync_interval_seconds, config_revision, updated_at_ms
            ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, 1, ?20)
            ON CONFLICT(id) DO UPDATE SET
                service_url = excluded.service_url,
                reporting_enabled = excluded.reporting_enabled,
                participation_state = excluded.participation_state,
                credential_ciphertext = excluded.credential_ciphertext,
                credential_nonce = excluded.credential_nonce,
                bound_server_id = excluded.bound_server_id,
                client_id = excluded.client_id,
                display_name = excluded.display_name,
                avatar_id = excluded.avatar_id,
                avatar_url = excluded.avatar_url,
                pending_request_id = excluded.pending_request_id,
                pending_authorize_url = excluded.pending_authorize_url,
                pending_started_at_ms = excluded.pending_started_at_ms,
                pending_expires_at_ms = excluded.pending_expires_at_ms,
                last_sync_at_ms = excluded.last_sync_at_ms,
                last_error_code = excluded.last_error_code,
                last_error_message = excluded.last_error_message,
                last_error_at_ms = excluded.last_error_at_ms,
                sync_interval_seconds = excluded.sync_interval_seconds,
                config_revision = usage_ranking_config.config_revision + 1,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![
                cfg.service_url,
                reporting_int,
                cfg.participation_state,
                nullable_blob(&cfg.credential_ciphertext),
                nullable_blob(&cfg.credential_nonce),
                cfg.bound_server_id,
                cfg.client_id,
                cfg.display_name,
                cfg.avatar_id,
                cfg.avatar_url,
                cfg.pending_request_id,
                cfg.pending_authorize_url,
                cfg.pending_started_at_ms,
                cfg.pending_expires_at_ms,
                cfg.last_sync_at_ms,
                cfg.last_error_code,
                cfg.last_error_message,
                cfg.last_error_at_ms,
                cfg.sync_interval_seconds,
                cfg.updated_at_ms,
            ],
        )
        .map_err(|error| format!("Failed to upsert usage ranking config: {error}"))?;
    connection
        .query_row(
            "SELECT config_revision FROM usage_ranking_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("Failed to read updated ranking config revision: {error}"))
}

/// Records sync outcome (last_sync_at_ms, last_error_*) without bumping config_revision.
pub(crate) fn record_ranking_sync_outcome(
    connection: &Connection,
    cfg: &RankingConfig,
    now_ms: i64,
) -> Result<(), String> {
    let updated_at_ms = if cfg.updated_at_ms > 0 {
        cfg.updated_at_ms
    } else {
        now_ms
    };
    connection
        .execute(
            r#"
            UPDATE usage_ranking_config
            SET last_sync_at_ms = ?1, last_error_code = ?2, last_error_message = ?3,
                last_error_at_ms = ?4, updated_at_ms = ?5
            WHERE id = 1
            "#,
            params![
                cfg.last_sync_at_ms,
                cfg.last_error_code,
                cfg.last_error_message,
                cfg.last_error_at_ms,
                updated_at_ms,
            ],
        )
        .map_err(|error| format!("Failed to record usage ranking sync outcome: {error}"))?;
    Ok(())
}

pub(crate) fn reset_ranking_state(
    connection: &mut Connection,
    service_url: &str,
    now_ms: i64,
) -> Result<RankingConfig, String> {
    let mut normalized_url = service_url.trim().to_string();
    if normalized_url.is_empty() {
        normalized_url = DEFAULT_RANKING_SERVICE_URL.to_string();
    }
    let tx = connection
        .transaction()
        .map_err(|error| format!("Failed to begin ranking reset transaction: {error}"))?;
    tx.execute("DELETE FROM usage_ranking_day_state", [])
        .map_err(|error| format!("Failed to clear ranking day state: {error}"))?;
    tx.execute(
        r#"
        INSERT INTO usage_ranking_config (
            id, service_url, reporting_enabled, participation_state,
            credential_ciphertext, credential_nonce, bound_server_id,
            client_id, display_name, avatar_id, avatar_url,
            pending_request_id, pending_authorize_url,
            pending_started_at_ms, pending_expires_at_ms,
            last_sync_at_ms, last_error_code, last_error_message, last_error_at_ms,
            sync_interval_seconds, config_revision, updated_at_ms
        ) VALUES (1, ?1, 0, ?2, NULL, NULL, '', '', '', '', '', '', '', NULL, NULL, NULL, '', '', NULL, ?3, 1, ?4)
        ON CONFLICT(id) DO UPDATE SET
            service_url = excluded.service_url,
            reporting_enabled = 0,
            participation_state = excluded.participation_state,
            credential_ciphertext = NULL,
            credential_nonce = NULL,
            bound_server_id = '',
            client_id = '',
            display_name = '',
            avatar_id = '',
            avatar_url = '',
            pending_request_id = '',
            pending_authorize_url = '',
            pending_started_at_ms = NULL,
            pending_expires_at_ms = NULL,
            last_sync_at_ms = NULL,
            last_error_code = '',
            last_error_message = '',
            last_error_at_ms = NULL,
            sync_interval_seconds = excluded.sync_interval_seconds,
            config_revision = usage_ranking_config.config_revision + 1,
            updated_at_ms = excluded.updated_at_ms
        "#,
        params![
            normalized_url,
            RANKING_STATE_NOT_JOINED,
            DEFAULT_RANKING_SYNC_INTERVAL_SECS,
            now_ms
        ],
    )
    .map_err(|error| format!("Failed to reset usage ranking config: {error}"))?;
    let rev: i64 = tx
        .query_row(
            "SELECT config_revision FROM usage_ranking_config WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("Failed to read reset ranking revision: {error}"))?;
    tx.commit()
        .map_err(|error| format!("Failed to commit ranking reset transaction: {error}"))?;

    let mut out = RankingConfig::default_opt_out();
    out.service_url = normalized_url;
    out.config_revision = rev;
    out.updated_at_ms = now_ms;
    Ok(out)
}

fn scan_day_state(row: &rusqlite::Row<'_>) -> rusqlite::Result<RankingDayState> {
    Ok(RankingDayState {
        utc_day: row.get(0)?,
        service_url: row.get(1)?,
        server_id: row.get(2)?,
        pending_revision: row.get(3)?,
        pending_digest: row.get(4)?,
        pending_payload_json: row.get(5)?,
        pending_requests: row.get(6)?,
        pending_tokens: row.get(7)?,
        pending_models: row.get(8)?,
        committed_revision: row.get(9)?,
        committed_digest: row.get(10)?,
        committed_requests: row.get(11)?,
        committed_tokens: row.get(12)?,
        committed_models: row.get(13)?,
        committed_at_ms: row.get(14)?,
        remote_conflict_revision: row.get(15)?,
        last_attempt_at_ms: row.get(16)?,
        last_status: row.get(17)?,
        last_error_code: row.get(18)?,
        last_error_message: row.get(19)?,
        next_retry_at_ms: row.get(20)?,
        consecutive_failures: row.get(21)?,
        updated_at_ms: row.get(22)?,
    })
}

const SELECT_DAY_STATE_COLS: &str = r#"
    utc_day, service_url, server_id,
    pending_revision, pending_digest, pending_payload_json,
    pending_requests, pending_tokens, pending_models,
    committed_revision, committed_digest,
    committed_requests, committed_tokens, committed_models, committed_at_ms,
    remote_conflict_revision, last_attempt_at_ms, last_status,
    last_error_code, last_error_message, next_retry_at_ms,
    consecutive_failures, updated_at_ms
"#;

pub(crate) fn get_ranking_day_state(
    connection: &Connection,
    utc_day: &str,
) -> Result<Option<RankingDayState>, String> {
    parse_ranking_utc_day(utc_day)?;
    let sql = format!(
        "SELECT {SELECT_DAY_STATE_COLS} FROM usage_ranking_day_state WHERE utc_day = ?1"
    );
    connection
        .query_row(&sql, params![utc_day], scan_day_state)
        .optional()
        .map_err(|error| format!("Failed to read ranking day state: {error}"))
}

pub(crate) fn list_ranking_day_states(
    connection: &Connection,
    utc_days: &[&str],
) -> Result<HashMap<String, RankingDayState>, String> {
    let mut map = HashMap::new();
    for day in utc_days {
        if let Some(state) = get_ranking_day_state(connection, day)? {
            map.insert(state.utc_day.clone(), state);
        }
    }
    Ok(map)
}

pub(crate) fn upsert_ranking_day_state(
    connection: &Connection,
    state: &RankingDayState,
    now_utc: DateTime<Utc>,
) -> Result<(), String> {
    parse_ranking_utc_day(&state.utc_day)?;
    let updated_at_ms = if state.updated_at_ms > 0 {
        state.updated_at_ms
    } else {
        now_utc.timestamp_millis()
    };
    let last_status = if state.last_status.trim().is_empty() {
        RANKING_DAY_IDLE
    } else {
        state.last_status.trim()
    };
    connection
        .execute(
            r#"
            INSERT INTO usage_ranking_day_state (
                utc_day, service_url, server_id,
                pending_revision, pending_digest, pending_payload_json,
                pending_requests, pending_tokens, pending_models,
                committed_revision, committed_digest,
                committed_requests, committed_tokens, committed_models, committed_at_ms,
                remote_conflict_revision, last_attempt_at_ms, last_status,
                last_error_code, last_error_message, next_retry_at_ms,
                consecutive_failures, updated_at_ms
            ) VALUES (
                ?1, ?2, ?3,
                ?4, ?5, ?6,
                ?7, ?8, ?9,
                ?10, ?11,
                ?12, ?13, ?14, ?15,
                ?16, ?17, ?18,
                ?19, ?20, ?21,
                ?22, ?23
            )
            ON CONFLICT(utc_day) DO UPDATE SET
                service_url = excluded.service_url,
                server_id = excluded.server_id,
                pending_revision = excluded.pending_revision,
                pending_digest = excluded.pending_digest,
                pending_payload_json = excluded.pending_payload_json,
                pending_requests = excluded.pending_requests,
                pending_tokens = excluded.pending_tokens,
                pending_models = excluded.pending_models,
                committed_revision = excluded.committed_revision,
                committed_digest = excluded.committed_digest,
                committed_requests = excluded.committed_requests,
                committed_tokens = excluded.committed_tokens,
                committed_models = excluded.committed_models,
                committed_at_ms = excluded.committed_at_ms,
                remote_conflict_revision = excluded.remote_conflict_revision,
                last_attempt_at_ms = excluded.last_attempt_at_ms,
                last_status = excluded.last_status,
                last_error_code = excluded.last_error_code,
                last_error_message = excluded.last_error_message,
                next_retry_at_ms = excluded.next_retry_at_ms,
                consecutive_failures = excluded.consecutive_failures,
                updated_at_ms = excluded.updated_at_ms
            "#,
            params![
                state.utc_day,
                state.service_url,
                state.server_id,
                state.pending_revision,
                state.pending_digest,
                state.pending_payload_json,
                state.pending_requests,
                state.pending_tokens,
                state.pending_models,
                state.committed_revision,
                state.committed_digest,
                state.committed_requests,
                state.committed_tokens,
                state.committed_models,
                state.committed_at_ms,
                state.remote_conflict_revision,
                state.last_attempt_at_ms,
                last_status,
                state.last_error_code,
                state.last_error_message,
                state.next_retry_at_ms,
                state.consecutive_failures,
                updated_at_ms,
            ],
        )
        .map_err(|error| format!("Failed to upsert ranking day state: {error}"))?;

    let cutoff = (now_utc - Duration::days(RANKING_DAY_STATE_RETENTION_DAYS))
        .format("%Y-%m-%d")
        .to_string();
    let _ = connection.execute(
        "DELETE FROM usage_ranking_day_state WHERE utc_day < ?1",
        params![cutoff],
    );
    Ok(())
}

pub(crate) fn parse_ranking_utc_day(raw: &str) -> Result<DateTime<Utc>, String> {
    let trimmed = raw.trim();
    if trimmed.len() != 10 {
        return Err(format!("invalid UTC day {raw:?}"));
    }
    let date = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .map_err(|_| format!("invalid UTC day {raw:?}"))?;
    if date.format("%Y-%m-%d").to_string() != trimmed {
        return Err(format!("invalid UTC day {raw:?}"));
    }
    let naive = date
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| format!("invalid UTC day {raw:?}"))?;
    Ok(Utc.from_utc_datetime(&naive))
}

/// Aggregates one UTC calendar day's local usage from `usage_events` using ECPA's
/// canonical Keeper-normalized token columns, excluding zero-token non-generation
/// warmups and taking TTFT/latency timing samples only from successful generations
/// within upstream protocol bounds `(0, 3_600_000]` ms.
pub(crate) fn read_ranking_daily_snapshot(
    connection: &Connection,
    utc_day: &str,
) -> Result<RankingDailySnapshot, String> {
    let day_start = parse_ranking_utc_day(utc_day)?;
    let day_start_ms = day_start.timestamp_millis();
    let day_end_ms = day_start_ms + DAY_BUCKET_MS - 1;

    let horizon_ms: i64 = connection
        .query_row(
            "SELECT value FROM usage_metadata WHERE key = ?1",
            params![crate::usage::USAGE_RANKING_HORIZON_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| format!("Failed to read ranking detail horizon: {error}"))?
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);

    let pending_inbox_count: i64 = connection
        .query_row(
            "SELECT COUNT(1) FROM usage_inbox WHERE status = 'pending'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("Failed to read pending usage inbox count: {error}"))?;

    if horizon_ms > day_start_ms {
        return Ok(RankingDailySnapshot {
            utc_day: utc_day.to_string(),
            source: "usage_detail_pruned".to_string(),
            is_detail_retained: false,
            pending_inbox_count,
            has_ingest_gap: false,
            models: Vec::new(),
        });
    }

    let mut stmt = connection
        .prepare(
            r#"
            SELECT
                model,
                COALESCE(response_model, '') AS response_model,
                COALESCE(SUM(MAX(total_tokens, 0)), 0) AS total_tokens,
                COALESCE(SUM(MAX(input_tokens, 0)), 0) AS input_tokens,
                COALESCE(SUM(MAX(output_tokens, 0)), 0) AS output_tokens,
                COALESCE(SUM(MAX(cache_read_tokens, 0)), 0) AS cache_read_tokens,
                COALESCE(SUM(MAX(cache_creation_tokens, 0)), 0) AS cache_write_tokens,
                COALESCE(SUM(MAX(reasoning_tokens, 0)), 0) AS reasoning_tokens,
                COUNT(1) AS request_count,
                COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 THEN 1 ELSE 0 END), 0) AS success_count,
                COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 AND generate != 0 AND ttft_ms IS NOT NULL AND ttft_ms > 0 AND ttft_ms <= 3600000 THEN ttft_ms ELSE 0 END), 0) AS ttft_sum_ms,
                COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 AND generate != 0 AND ttft_ms IS NOT NULL AND ttft_ms > 0 AND ttft_ms <= 3600000 THEN 1 ELSE 0 END), 0) AS ttft_samples,
                COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 AND generate != 0 AND latency_ms > 0 AND latency_ms <= 3600000 THEN latency_ms ELSE 0 END), 0) AS latency_sum_ms,
                COALESCE(SUM(CASE WHEN failed = 0 AND canceled = 0 AND generate != 0 AND latency_ms > 0 AND latency_ms <= 3600000 THEN 1 ELSE 0 END), 0) AS latency_samples
            FROM usage_events
            WHERE timestamp_ms >= ?1 AND timestamp_ms <= ?2
              AND (
                  generate != 0
                  OR total_tokens > 0
                  OR input_tokens > 0
                  OR output_tokens > 0
                  OR cached_tokens > 0
                  OR cache_read_tokens > 0
                  OR cache_creation_tokens > 0
                  OR reasoning_tokens > 0
              )
            GROUP BY model, COALESCE(response_model, '')
            ORDER BY total_tokens DESC, request_count DESC, model ASC, response_model ASC
            "#,
        )
        .map_err(|error| format!("Failed to prepare ranking daily snapshot query: {error}"))?;

    let rows = stmt
        .query_map(params![day_start_ms, day_end_ms], |row| {
            Ok(RankingModelAggregate {
                model: row.get(0)?,
                response_model: row.get(1)?,
                total_tokens: row.get(2)?,
                input_tokens: row.get(3)?,
                output_tokens: row.get(4)?,
                cache_read_tokens: row.get(5)?,
                cache_write_tokens: row.get(6)?,
                reasoning_tokens: row.get(7)?,
                request_count: row.get(8)?,
                success_count: row.get(9)?,
                ttft_sum_ms: row.get(10)?,
                ttft_samples: row.get(11)?,
                latency_sum_ms: row.get(12)?,
                latency_samples: row.get(13)?,
            })
        })
        .map_err(|error| format!("Failed to query ranking daily snapshot: {error}"))?;

    let mut models = Vec::new();
    for item in rows {
        models.push(
            item.map_err(|error| format!("Failed to scan ranking daily model row: {error}"))?,
        );
    }

    Ok(RankingDailySnapshot {
        utc_day: utc_day.to_string(),
        source: "usage_events".to_string(),
        is_detail_retained: true,
        pending_inbox_count,
        has_ingest_gap: false,
        models,
    })
}
