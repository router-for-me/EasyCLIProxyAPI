use crate::ranking::{
    crypto::redact_text,
    url::{build_scoped_http_client, join_endpoint, validate_authorize_url, DEFAULT_HTTP_TIMEOUT},
};
use chrono::DateTime;
use flate2::{write::GzEncoder, Compression};
use regex::Regex;
use reqwest::{header, StatusCode};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::Write,
    sync::LazyLock,
    time::Duration,
};
use url::Url;

pub(crate) const BOARD_OVERALL: &str = "overall";
pub(crate) const BOARD_USAGE: &str = "usage";
pub(crate) const BOARD_CACHE: &str = "cache";
pub(crate) const BOARD_SUCCESS: &str = "success";
pub(crate) const BOARD_TTFT: &str = "ttft";

pub(crate) const PERIOD_TODAY: &str = "today";
pub(crate) const PERIOD_YESTERDAY: &str = "yesterday";
pub(crate) const PERIOD_WEEK: &str = "week";
pub(crate) const PERIOD_MONTH: &str = "month";
pub(crate) const PERIOD_YEAR: &str = "year";
pub(crate) const PERIOD_ALL: &str = "all";

pub(crate) const SCHEMA_VERSION: i32 = 1;
pub(crate) const MAX_REPORT_ITEMS: usize = 1024;
pub(crate) const MAX_REPORT_BYTES: usize = 512 * 1024;
pub(crate) const REPORTING_CLIENT: &str = "easy-cliproxyapi";

const MAX_REPORTING_CLIENTS: usize = 8;
const MAX_LEADERBOARD_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_CATALOG_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_AVATAR_IMAGE_BYTES: usize = 256 * 1024;
const MAX_CONTROL_RESPONSE_BYTES: usize = 64 * 1024;
const GZIP_THRESHOLD_BYTES: usize = 1024;

pub(crate) const GITHUB_AVATAR_ORIGIN: &str = "https://avatars.githubusercontent.com";
const GITHUB_AVATAR_FETCH_SIZE: &str = "112";
const MAX_GITHUB_AVATAR_DIMENSION: u32 = 1024;

static AVATAR_REL_PATH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^images/[a-zA-Z0-9_./-]+$").unwrap());
static GITHUB_USER_ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[1-9][0-9]{0,18}$").unwrap());
static GITHUB_AVATAR_VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]{1,6}$").unwrap());
static REPORTING_CLIENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").unwrap());

static KNOWN_UPSTREAM_ERROR_CODES: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    HashSet::from([
        "invalid_credential",
        "unauthorized",
        "client_disabled",
        "client_withdrawn",
        "github_authorization_denied",
        "github_account_seat_limit",
        "registration_request_expired",
        "registration_closed",
        "registration_not_found",
        "registration_rate_limited",
        "registration_capacity",
        "client_request_rate_limited",
        "report_rate_limited",
        "report_capacity",
        "report_overloaded",
        "revision_conflict",
        "expired_day",
        "future_day",
        "invalid_day",
        "invalid_avatar",
        "invalid_server_id",
        "invalid_request",
        "invalid_source",
        "invalid_parameter",
        "invalid_report",
        "too_many_items",
        "request_too_large",
        "payload_too_large",
        "request_timeout",
        "unsupported_media_type",
        "rate_limited",
        "leaderboard_unavailable",
        "not_found",
        "method_not_allowed",
        "internal_error",
    ])
});

pub(crate) fn is_valid_board(board: &str) -> bool {
    matches!(
        board,
        BOARD_OVERALL | BOARD_USAGE | BOARD_CACHE | BOARD_SUCCESS | BOARD_TTFT
    )
}

pub(crate) fn is_valid_period(period: &str) -> bool {
    matches!(
        period,
        PERIOD_TODAY | PERIOD_YESTERDAY | PERIOD_WEEK | PERIOD_MONTH | PERIOD_YEAR | PERIOD_ALL
    )
}

#[derive(Clone, Debug)]
pub(crate) struct RankingError {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) status_code: Option<u16>,
    pub(crate) retry_after_seconds: i64,
    pub(crate) conflict_revision: Option<i64>,
    pub(crate) is_upstream: bool,
}

impl RankingError {
    pub(crate) fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            status_code: None,
            retry_after_seconds: 0,
            conflict_revision: None,
            is_upstream: false,
        }
    }

    pub(crate) fn invalid_service_url(msg: impl Into<String>) -> Self {
        Self::new("invalid_service_url", msg)
    }

    pub(crate) fn invalid_parameter(msg: impl Into<String>) -> Self {
        Self::new("invalid_parameter", msg)
    }

    pub(crate) fn protocol(msg: impl Into<String>) -> Self {
        Self::new("ranking_protocol_error", msg)
    }

    pub(crate) fn redirect_blocked(msg: impl Into<String>) -> Self {
        Self::new("ranking_redirect_blocked", msg)
    }

    pub(crate) fn request_failed(msg: impl Into<String>) -> Self {
        Self::new("ranking_request_failed", msg)
    }

    pub(crate) fn to_rpc_string(&self) -> String {
        serde_json::json!({
            "code": self.code,
            "message": self.message,
            "retry_after_seconds": self.retry_after_seconds,
        })
        .to_string()
    }
}

impl std::fmt::Display for RankingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct RegisterStartResult {
    pub(crate) request_id: String,
    pub(crate) authorize_url: String,
}

#[derive(Clone, Debug)]
pub(crate) struct RegisterCompleteResult {
    pub(crate) pending: bool,
    pub(crate) retry_after_seconds: i64,
    pub(crate) created: bool,
    pub(crate) client_id: String,
    pub(crate) display_name: String,
    pub(crate) avatar_id: String,
    pub(crate) avatar_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OverallDetails {
    pub total_tokens: String,
    pub request_count: String,
    pub success_rate: String,
    pub cache_read_rate: Option<String>,
    pub ttft_mean_ms: Option<String>,
    pub latency_mean_ms: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct LeaderboardEntry {
    pub(crate) rank: i64,
    pub(crate) client_id: String,
    pub(crate) display_name: String,
    pub(crate) avatar_id: String,
    pub(crate) avatar_url: Option<String>,
    #[serde(default)]
    pub(crate) reporting_clients: Vec<String>,
    pub(crate) metric: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) details: Option<OverallDetails>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct LeaderboardResponse {
    #[serde(default)]
    pub(crate) board: String,
    #[serde(default)]
    pub(crate) period: String,
    #[serde(default)]
    pub(crate) start: String,
    #[serde(default)]
    pub(crate) end: Option<String>,
    #[serde(default)]
    pub(crate) generated_at: String,
    #[serde(default)]
    pub(crate) entries: Vec<LeaderboardEntry>,
    #[serde(skip)]
    pub(crate) etag: String,
    #[serde(skip)]
    pub(crate) not_modified: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AvatarCatalogItem {
    pub(crate) avatar_id: i64,
    pub(crate) path: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AvatarCatalog {
    pub(crate) default_avatar_id: i64,
    pub(crate) avatars: Vec<AvatarCatalogItem>,
}

#[derive(Clone, Debug)]
pub(crate) struct AvatarImage {
    pub(crate) data: Vec<u8>,
    pub(crate) content_type: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReportItem {
    pub model: String,
    pub total_tokens: String,
    pub input_tokens: String,
    pub output_tokens: String,
    pub cache_read_tokens: String,
    pub cache_write_tokens: String,
    pub reasoning_tokens: String,
    pub request_count: String,
    pub success_count: String,
    pub ttft_avg_ms: Option<f64>,
    pub ttft_samples: String,
    pub latency_avg_ms: Option<f64>,
    pub latency_samples: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ReportPayload {
    pub(crate) schema_version: i32,
    pub(crate) revision: String,
    pub(crate) reporting_client: String,
    pub(crate) items: Vec<ReportItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitHubAvatarRef {
    pub(crate) user_id: String,
    pub(crate) version: String,
}

impl GitHubAvatarRef {
    pub(crate) fn is_valid(&self) -> bool {
        GITHUB_USER_ID_RE.is_match(&self.user_id)
            && (self.version.is_empty() || GITHUB_AVATAR_VERSION_RE.is_match(&self.version))
    }

    pub(crate) fn canonical_url(&self) -> String {
        if self.version.is_empty() {
            format!("{GITHUB_AVATAR_ORIGIN}/u/{}", self.user_id)
        } else {
            format!(
                "{GITHUB_AVATAR_ORIGIN}/u/{}?v={}",
                self.user_id, self.version
            )
        }
    }
}

pub(crate) fn parse_github_avatar_url(raw: &str) -> Option<GitHubAvatarRef> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || trimmed.contains(' ')
        || trimmed.contains('\\')
        || trimmed.contains('#')
    {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if !parsed.scheme().eq_ignore_ascii_case("https")
        || !parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("avatars.githubusercontent.com"))
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let user_id = parsed.path().strip_prefix("/u/")?;
    if !GITHUB_USER_ID_RE.is_match(user_id) {
        return None;
    }
    let version = match parsed.query() {
        None | Some("") => String::new(),
        Some(q) => {
            let v = q.strip_prefix("v=")?;
            if !GITHUB_AVATAR_VERSION_RE.is_match(v) {
                return None;
            }
            v.to_string()
        }
    };
    Some(GitHubAvatarRef {
        user_id: user_id.to_string(),
        version,
    })
}

pub(crate) fn normalize_github_avatar_url(raw: Option<String>) -> Option<String> {
    raw.and_then(|value| parse_github_avatar_url(&value).map(|r| r.canonical_url()))
}

pub(crate) fn normalize_reporting_clients(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len().min(MAX_REPORTING_CLIENTS));
    for slug in raw {
        if out.len() >= MAX_REPORTING_CLIENTS {
            break;
        }
        if REPORTING_CLIENT_RE.is_match(&slug) && !out.contains(&slug) {
            out.push(slug);
        }
    }
    out
}

pub(crate) struct RankingHttpClient {
    pub(crate) timeout: Duration,
    pub(crate) github_avatar_origin: String,
}

impl Default for RankingHttpClient {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_HTTP_TIMEOUT,
            github_avatar_origin: GITHUB_AVATAR_ORIGIN.to_string(),
        }
    }
}

impl RankingHttpClient {
    pub(crate) async fn start_registration(
        &self,
        service_url: &str,
        secret: &str,
        server_id: &str,
        proxy_url: Option<&str>,
    ) -> Result<RegisterStartResult, RankingError> {
        let client = build_scoped_http_client(service_url, false, self.timeout, proxy_url).await?;
        let resp = client
            .post(join_endpoint(service_url, "/v1/clients/register/start"))
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .header(header::ACCEPT, "application/json")
            .json(&serde_json::json!({ "server_id": server_id.trim() }))
            .send()
            .await
            .map_err(|err| classify_transport_error(err, &[secret]))?;

        let status = resp.status();
        let headers = resp.headers().clone();
        let body = read_bounded(resp, MAX_CONTROL_RESPONSE_BYTES, &[secret]).await?;
        if status != StatusCode::OK {
            return Err(parse_upstream_error(status, &headers, &body, &[secret]));
        }
        let result: RegisterStartResult = serde_json::from_slice(&body)
            .map_err(|_| RankingError::protocol("invalid registration start response"))?;
        if result.request_id.trim().is_empty() || result.authorize_url.trim().is_empty() {
            return Err(RankingError::protocol(
                "incomplete registration start response",
            ));
        }
        validate_authorize_url(service_url, &result.authorize_url)?;
        if !secret.is_empty()
            && (result.request_id.contains(secret)
                || contains_encoded_secret(&result.authorize_url, secret))
        {
            return Err(RankingError::protocol(
                "registration start response contained sensitive credential material",
            ));
        }
        Ok(result)
    }

    pub(crate) async fn complete_registration(
        &self,
        service_url: &str,
        secret: &str,
        request_id: &str,
        proxy_url: Option<&str>,
    ) -> Result<RegisterCompleteResult, RankingError> {
        let client = build_scoped_http_client(service_url, false, self.timeout, proxy_url).await?;
        let resp = client
            .post(join_endpoint(service_url, "/v1/clients/register/complete"))
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .header(header::ACCEPT, "application/json")
            .json(&serde_json::json!({ "request_id": request_id }))
            .send()
            .await
            .map_err(|err| classify_transport_error(err, &[secret]))?;

        let status = resp.status();
        let headers = resp.headers().clone();
        if status == StatusCode::ACCEPTED {
            let retry_after = parse_retry_after_seconds(headers.get(header::RETRY_AFTER)).max(2);
            return Ok(RegisterCompleteResult {
                pending: true,
                retry_after_seconds: retry_after,
                created: false,
                client_id: String::new(),
                display_name: String::new(),
                avatar_id: String::new(),
                avatar_url: None,
            });
        }

        let body = read_bounded(resp, MAX_CONTROL_RESPONSE_BYTES, &[secret]).await?;
        if status != StatusCode::OK && status != StatusCode::CREATED {
            return Err(parse_upstream_error(status, &headers, &body, &[secret]));
        }

        #[derive(Deserialize)]
        struct WireComplete {
            #[serde(default)]
            client_id: String,
            #[serde(default)]
            display_name: String,
            #[serde(default)]
            avatar_id: String,
            #[serde(default)]
            avatar_url: Option<String>,
        }
        let wire: WireComplete = serde_json::from_slice(&body)
            .map_err(|_| RankingError::protocol("invalid registration completion response"))?;
        if parse_positive_i64(&wire.client_id).is_none() {
            return Err(RankingError::protocol(
                "invalid client_id in registration completion response",
            ));
        }
        if parse_positive_i64(&wire.avatar_id).is_none() {
            return Err(RankingError::protocol(
                "invalid avatar_id in registration completion response",
            ));
        }
        Ok(RegisterCompleteResult {
            pending: false,
            retry_after_seconds: 0,
            created: status == StatusCode::CREATED,
            client_id: wire.client_id,
            display_name: wire.display_name,
            avatar_id: wire.avatar_id,
            avatar_url: normalize_github_avatar_url(wire.avatar_url),
        })
    }

    pub(crate) async fn withdraw(
        &self,
        service_url: &str,
        secret: &str,
        proxy_url: Option<&str>,
    ) -> Result<(), RankingError> {
        let client = build_scoped_http_client(service_url, false, self.timeout, proxy_url).await?;
        let resp = client
            .post(join_endpoint(service_url, "/v1/clients/withdraw"))
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .header(header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|err| classify_transport_error(err, &[secret]))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        if status == StatusCode::NO_CONTENT {
            return Ok(());
        }
        let body = read_bounded(resp, MAX_CONTROL_RESPONSE_BYTES, &[secret]).await?;
        Err(parse_upstream_error(status, &headers, &body, &[secret]))
    }

    pub(crate) async fn put_daily_report(
        &self,
        service_url: &str,
        secret: &str,
        utc_day: &str,
        expected_revision: i64,
        payload_json: &[u8],
        proxy_url: Option<&str>,
    ) -> Result<i64, RankingError> {
        let client = build_scoped_http_client(service_url, false, self.timeout, proxy_url).await?;
        let mut body_bytes = payload_json.to_vec();
        let mut content_encoding: Option<&'static str> = None;
        if payload_json.len() > GZIP_THRESHOLD_BYTES {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            if encoder.write_all(payload_json).is_ok() {
                if let Ok(compressed) = encoder.finish() {
                    if compressed.len() < payload_json.len() {
                        body_bytes = compressed;
                        content_encoding = Some("gzip");
                    }
                }
            }
        }
        let mut req = client
            .put(join_endpoint(
                service_url,
                &format!("/v1/clients/report/{utc_day}"),
            ))
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(body_bytes);
        if let Some(enc) = content_encoding {
            req = req.header(header::CONTENT_ENCODING, enc);
        }

        let resp = req
            .send()
            .await
            .map_err(|err| classify_transport_error(err, &[secret]))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = read_bounded(resp, MAX_CONTROL_RESPONSE_BYTES, &[secret]).await?;
        if status != StatusCode::OK {
            return Err(parse_upstream_error(status, &headers, &body, &[secret]));
        }

        #[derive(Deserialize)]
        struct Ack {
            revision: serde_json::Value,
        }
        let ack: Ack = serde_json::from_slice(&body)
            .map_err(|_| RankingError::protocol("unparseable report acknowledgment"))?;
        let acked = parse_flexible_nonneg_i64(&ack.revision)
            .ok_or_else(|| RankingError::protocol("missing revision in report acknowledgment"))?;
        if acked != expected_revision {
            return Err(RankingError::protocol(format!(
                "report acknowledgment revision mismatch (got {acked}, want {expected_revision})"
            )));
        }
        Ok(acked)
    }

    pub(crate) async fn get_leaderboard(
        &self,
        service_url: &str,
        board: &str,
        period: &str,
        if_none_match: &str,
        proxy_url: Option<&str>,
    ) -> Result<LeaderboardResponse, RankingError> {
        if !is_valid_board(board) || !is_valid_period(period) {
            return Err(RankingError::invalid_parameter(
                "invalid leaderboard board or period",
            ));
        }
        let client = build_scoped_http_client(service_url, true, self.timeout, proxy_url).await?;
        let mut req = client
            .get(join_endpoint(
                service_url,
                &format!("/v1/leaderboards/{board}/{period}"),
            ))
            .header(header::ACCEPT, "application/json");
        let etag_in = if_none_match.trim();
        if !etag_in.is_empty() {
            req = req.header(header::IF_NONE_MATCH, etag_in);
        }
        let resp = req
            .send()
            .await
            .map_err(|err| classify_transport_error(err, &[]))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let resp_etag = headers
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .unwrap_or("")
            .to_string();

        if status == StatusCode::NOT_MODIFIED {
            return Ok(LeaderboardResponse {
                board: board.to_string(),
                period: period.to_string(),
                start: String::new(),
                end: None,
                generated_at: String::new(),
                entries: Vec::new(),
                etag: resp_etag,
                not_modified: true,
            });
        }
        let body = read_bounded(resp, MAX_LEADERBOARD_RESPONSE_BYTES, &[]).await?;
        if status != StatusCode::OK {
            return Err(parse_upstream_error(status, &headers, &body, &[]));
        }
        let mut out: LeaderboardResponse = serde_json::from_slice(&body)
            .map_err(|_| RankingError::protocol("invalid leaderboard payload"))?;
        let trimmed_board = out.board.trim();
        if !trimmed_board.is_empty() && !trimmed_board.eq_ignore_ascii_case(board) {
            return Err(RankingError::protocol(format!(
                "leaderboard board mismatch: got {trimmed_board:?}, want {board:?}"
            )));
        }
        let trimmed_period = out.period.trim();
        if !trimmed_period.is_empty() && !trimmed_period.eq_ignore_ascii_case(period) {
            return Err(RankingError::protocol(format!(
                "leaderboard period mismatch: got {trimmed_period:?}, want {period:?}"
            )));
        }
        out.board = board.to_string();
        out.period = period.to_string();
        for entry in &mut out.entries {
            entry.avatar_url = normalize_github_avatar_url(entry.avatar_url.take());
            entry.reporting_clients =
                normalize_reporting_clients(std::mem::take(&mut entry.reporting_clients));
        }
        out.etag = resp_etag;
        out.not_modified = false;
        Ok(out)
    }

    pub(crate) async fn get_avatar_catalog(
        &self,
        service_url: &str,
        proxy_url: Option<&str>,
    ) -> Result<AvatarCatalog, RankingError> {
        let client = build_scoped_http_client(service_url, true, self.timeout, proxy_url).await?;
        let resp = client
            .get(join_endpoint(service_url, "/avatars/catalog.json"))
            .header(header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|err| classify_transport_error(err, &[]))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = read_bounded(resp, MAX_CATALOG_RESPONSE_BYTES, &[]).await?;
        if status != StatusCode::OK {
            return Err(parse_upstream_error(status, &headers, &body, &[]));
        }
        let mut catalog: AvatarCatalog = serde_json::from_slice(&body)
            .map_err(|_| RankingError::protocol("invalid avatar catalog response"))?;
        if catalog.default_avatar_id <= 0 || catalog.avatars.is_empty() {
            return Err(RankingError::protocol("avatar catalog is empty"));
        }
        let mut valid = Vec::with_capacity(catalog.avatars.len());
        let mut seen = HashSet::with_capacity(catalog.avatars.len());
        let mut has_default = false;
        for item in catalog.avatars {
            if item.avatar_id <= 0 || !is_valid_avatar_rel_path(&item.path) {
                continue;
            }
            if !seen.insert(item.avatar_id) {
                continue;
            }
            if item.avatar_id == catalog.default_avatar_id {
                has_default = true;
            }
            valid.push(item);
        }
        if valid.is_empty() {
            return Err(RankingError::protocol(
                "avatar catalog contains no valid entries",
            ));
        }
        if !has_default {
            catalog.default_avatar_id = valid[0].avatar_id;
        }
        catalog.avatars = valid;
        Ok(catalog)
    }

    pub(crate) async fn get_avatar_image(
        &self,
        service_url: &str,
        rel_path: &str,
        proxy_url: Option<&str>,
    ) -> Result<AvatarImage, RankingError> {
        if !is_valid_avatar_rel_path(rel_path) {
            return Err(RankingError::invalid_parameter("invalid avatar path"));
        }
        let client = build_scoped_http_client(service_url, true, self.timeout, proxy_url).await?;
        let resp = client
            .get(join_endpoint(service_url, &format!("/avatars/{rel_path}")))
            .header(header::ACCEPT, "image/webp,image/*")
            .send()
            .await
            .map_err(|err| classify_transport_error(err, &[]))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let data = read_bounded(resp, MAX_AVATAR_IMAGE_BYTES, &[]).await?;
        if status != StatusCode::OK {
            return Err(parse_upstream_error(status, &headers, &data, &[]));
        }
        if !is_valid_webp(&data) {
            return Err(RankingError::protocol(
                "avatar response is not a valid WebP image",
            ));
        }
        Ok(AvatarImage {
            data,
            content_type: "image/webp".to_string(),
        })
    }

    pub(crate) async fn get_github_avatar(
        &self,
        avatar_ref: &GitHubAvatarRef,
        proxy_url: Option<&str>,
    ) -> Result<AvatarImage, RankingError> {
        if !avatar_ref.is_valid() {
            return Err(RankingError::invalid_parameter(
                "invalid github avatar reference",
            ));
        }
        let origin = &self.github_avatar_origin;
        let client = build_scoped_http_client(origin, true, self.timeout, proxy_url).await?;
        let mut endpoint = join_endpoint(
            origin,
            &format!("/u/{}?s={GITHUB_AVATAR_FETCH_SIZE}", avatar_ref.user_id),
        );
        if !avatar_ref.version.is_empty() {
            endpoint.push_str("&v=");
            endpoint.push_str(&avatar_ref.version);
        }
        let resp = client
            .get(endpoint)
            .header(header::ACCEPT, "image/png,image/jpeg,image/gif")
            .send()
            .await
            .map_err(|err| classify_transport_error(err, &[]))?;
        let status = resp.status();
        if status != StatusCode::OK {
            return Err(RankingError {
                code: "github_avatar_unavailable".to_string(),
                message: "GitHub avatar unavailable".to_string(),
                status_code: Some(status.as_u16()),
                retry_after_seconds: 0,
                conflict_revision: None,
                is_upstream: true,
            });
        }
        let data = read_bounded(resp, MAX_AVATAR_IMAGE_BYTES, &[]).await?;
        let content_type = raster_avatar_type(&data).ok_or_else(|| {
            RankingError::protocol("GitHub avatar is not a supported image")
        })?;
        Ok(AvatarImage {
            data,
            content_type: content_type.to_string(),
        })
    }
}

async fn read_bounded(
    mut resp: reqwest::Response,
    limit: usize,
    secrets: &[&str],
) -> Result<Vec<u8>, RankingError> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|err| classify_transport_error(err, secrets))?
    {
        if buf.len().saturating_add(chunk.len()) > limit {
            return Err(RankingError::protocol(
                "ranking upstream response exceeded maximum size",
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn classify_transport_error(err: reqwest::Error, secrets: &[&str]) -> RankingError {
    let is_timeout = err.is_timeout();
    let raw = err.without_url().to_string();
    let msg = redact_text(&raw, secrets);
    if msg.contains("ranking_redirect_blocked") {
        return RankingError::redirect_blocked("ranking service redirect blocked");
    }
    if is_timeout {
        return RankingError::request_failed("request timed out");
    }
    RankingError::request_failed(msg)
}

fn sanitize_upstream_error_code(raw: &str) -> String {
    let code = raw.trim().to_ascii_lowercase();
    if code.is_empty() {
        return String::new();
    }
    if KNOWN_UPSTREAM_ERROR_CODES.contains(code.as_str()) {
        code
    } else {
        "ranking_upstream_error".to_string()
    }
}

fn parse_upstream_error(
    status: StatusCode,
    headers: &header::HeaderMap,
    body: &[u8],
    secrets: &[&str],
) -> RankingError {
    #[derive(Deserialize)]
    struct InnerErr {
        #[serde(default)]
        code: String,
        #[serde(default)]
        message: String,
    }
    #[derive(Deserialize)]
    struct Envelope {
        error: Option<InnerErr>,
        revision: Option<serde_json::Value>,
    }

    let retry_after_seconds = parse_retry_after_seconds(headers.get(header::RETRY_AFTER));
    let mut code = String::new();
    let mut message = String::new();
    let mut conflict_revision = None;

    if let Ok(env) = serde_json::from_slice::<Envelope>(body) {
        if let Some(err) = env.error {
            code = sanitize_upstream_error_code(&err.code);
            message = redact_text(&err.message, secrets);
        }
        if let Some(rev) = env.revision.as_ref().and_then(parse_flexible_nonneg_i64) {
            conflict_revision = Some(rev);
        }
    }
    if code.is_empty() {
        code = "ranking_upstream_error".to_string();
    }
    if message.is_empty() {
        message = status
            .canonical_reason()
            .unwrap_or("upstream error")
            .to_string();
    }
    RankingError {
        code,
        message,
        status_code: Some(status.as_u16()),
        retry_after_seconds,
        conflict_revision,
        is_upstream: true,
    }
}

fn parse_retry_after_seconds(header_val: Option<&header::HeaderValue>) -> i64 {
    let Some(raw) = header_val.and_then(|v| v.to_str().ok()).map(str::trim) else {
        return 0;
    };
    if raw.is_empty() {
        return 0;
    }
    if let Ok(secs) = raw.parse::<i64>() {
        return secs.max(0);
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(raw) {
        let delta = dt.timestamp() - chrono::Utc::now().timestamp();
        return delta.max(0);
    }
    0
}

pub(crate) fn parse_positive_i64(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) || trimmed.starts_with('0')
    {
        return None;
    }
    trimmed.parse::<i64>().ok().filter(|&v| v > 0)
}

fn parse_flexible_nonneg_i64(val: &serde_json::Value) -> Option<i64> {
    match val {
        serde_json::Value::Number(n) => n.as_i64().filter(|&v| v >= 0),
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            trimmed.parse::<i64>().ok().filter(|&v| v >= 0)
        }
        _ => None,
    }
}

fn contains_encoded_secret(value: &str, secret: &str) -> bool {
    if value.contains(secret) {
        return true;
    }
    if let Ok(parsed) = Url::parse(value) {
        for (k, v) in parsed.query_pairs() {
            if k.contains(secret) || v.contains(secret) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn is_valid_avatar_rel_path(rel: &str) -> bool {
    if !AVATAR_REL_PATH_RE.is_match(rel) {
        return false;
    }
    if rel.contains("..") || rel.contains("/./") || rel.ends_with("/.") || rel.contains("//") {
        return false;
    }
    true
}

/// Validates a RIFF WebP container structure and verifies every chunk fits cleanly.
pub(crate) fn is_valid_webp(data: &[u8]) -> bool {
    if data.len() < 20 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        return false;
    }
    let riff_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
    if riff_size < 12 || riff_size.saturating_add(8) > data.len() {
        return false;
    }
    let first = &data[12..16];
    if first != b"VP8 " && first != b"VP8L" && first != b"VP8X" {
        return false;
    }
    let end = riff_size + 8;
    let mut has_image = false;
    let mut offset = 12usize;
    while offset + 8 <= end {
        let size = u32::from_le_bytes([
            data[offset + 4],
            data[offset + 5],
            data[offset + 6],
            data[offset + 7],
        ]) as usize;
        let body = offset + 8;
        let padded = size.saturating_add(size & 1);
        if padded > end - body {
            return false;
        }
        let fourcc = &data[offset..offset + 4];
        if (fourcc == b"VP8 " || fourcc == b"VP8L" || fourcc == b"ANMF") && size > 0 {
            has_image = true;
        }
        offset = body + padded;
    }
    has_image && offset == end
}

/// Validates PNG, JPEG, or GIF headers and sane dimensions (<= 1024x1024).
pub(crate) fn raster_avatar_type(data: &[u8]) -> Option<&'static str> {
    if data.len() >= 24 && data.starts_with(b"\x89PNG\r\n\x1a\n") && &data[12..16] == b"IHDR" {
        let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        if width > 0
            && height > 0
            && width <= MAX_GITHUB_AVATAR_DIMENSION
            && height <= MAX_GITHUB_AVATAR_DIMENSION
        {
            return Some("image/png");
        }
        return None;
    }
    if data.len() >= 10 && (data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        let width = u16::from_le_bytes([data[6], data[7]]) as u32;
        let height = u16::from_le_bytes([data[8], data[9]]) as u32;
        if width > 0
            && height > 0
            && width <= MAX_GITHUB_AVATAR_DIMENSION
            && height <= MAX_GITHUB_AVATAR_DIMENSION
        {
            return Some("image/gif");
        }
        return None;
    }
    if data.len() >= 4 && data.starts_with(&[0xff, 0xd8, 0xff]) {
        if let Some((width, height)) = jpeg_dimensions(data) {
            if width > 0
                && height > 0
                && width <= MAX_GITHUB_AVATAR_DIMENSION
                && height <= MAX_GITHUB_AVATAR_DIMENSION
            {
                return Some("image/jpeg");
            }
        }
    }
    None
}

fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 1 < data.len() {
        if data[i] != 0xff {
            i += 1;
            continue;
        }
        while i < data.len() && data[i] == 0xff {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if (0xd0..=0xd8).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 1 >= data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            break;
        }
        let is_sof = matches!(
            marker,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf
        );
        if is_sof && seg_len >= 7 {
            let height = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
            let width = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            return Some((width, height));
        }
        i += seg_len;
    }
    None
}
