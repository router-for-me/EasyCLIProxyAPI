use super::super::types::{
    normalize_epoch_secs, now_millis, now_secs, AccountRecord, LocalCredentialPreview,
    QuotaSnapshot,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

const ACCOUNT_SWITCH_USER_AGENT: &str = "EasyCLIProxyAPI/AccountSwitch";
const ACCOUNT_SWITCH_TIMEOUT: Duration = Duration::from_secs(25);

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_config_dir_from(home: &Path, xdg: Option<&Path>, in_flatpak: bool) -> PathBuf {
    if !in_flatpak {
        if let Some(dir) = xdg.filter(|p| p.is_absolute()) { return dir.to_path_buf(); }
    }
    home.join(".config")
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_config_dir(home: &Path) -> PathBuf {
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    linux_config_dir_from(home, xdg.as_deref(), Path::new("/.flatpak-info").is_file())
}

pub(crate) fn platform_app_data_dir(home: &Path, folder: &str) -> PathBuf {
    #[cfg(target_os = "windows")]
    { std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Roaming")).join(folder) }
    #[cfg(target_os = "macos")]
    { home.join("Library").join("Application Support").join(folder) }
    #[cfg(target_os = "linux")]
    { linux_config_dir(home).join(folder) }
}

pub(crate) fn vscdb_path(data_root: &Path) -> PathBuf {
    data_root.join("User").join("globalStorage").join("state.vscdb")
}

pub(crate) fn vscdb_ensure_table(conn: &Connection) -> Result<(), String> {
    conn.execute("CREATE TABLE IF NOT EXISTS ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB)", [])
        .map(|_| ()).map_err(|e| format!("Failed to ensure ItemTable schema: {e}"))
}

pub(crate) fn vscdb_get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM ItemTable WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
}

pub(crate) fn vscdb_set(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute("INSERT OR REPLACE INTO ItemTable (key, value) VALUES (?1, ?2)", params![key, value])
        .map(|_| ()).map_err(|e| format!("Failed to write state.vscdb key `{key}`: {e}"))
}

pub(crate) fn http_client(proxy_url: Option<&str>) -> Result<reqwest::Client, String> {
    ecpa_core::shared_http_client(proxy_url.unwrap_or_default(), false, true)
}

pub(crate) async fn send_json(req: reqwest::RequestBuilder, label: &str, include_body: bool) -> Result<Value, String> {
    let resp = req
        .timeout(ACCOUNT_SWITCH_TIMEOUT)
        .header(reqwest::header::USER_AGENT, ACCOUNT_SWITCH_USER_AGENT)
        .send().await.map_err(|e| format!("{label} request failed: {e}"))?;
    let status = resp.status();
    let body = resp.text().await.map_err(|e| format!("Failed to read {label} response: {e}"))?;
    if !status.is_success() {
        return Err(if include_body { format!("{label} failed ({status}): {body}") } else { format!("{label} error ({status})") });
    }
    serde_json::from_str(&body).map_err(|e| format!("Invalid {label} JSON: {e}"))
}

pub(crate) enum RefreshBody { Form(Vec<(&'static str, String)>), Json(Value) }

pub(crate) async fn refresh_oauth_token(
    record: &mut AccountRecord, force: bool, proxy_url: Option<&str>,
    token_url: &str, label: &str, parse_id_token: bool,
    build_body: impl FnOnce(&str) -> RefreshBody,
) -> Result<bool, String> {
    if !force && !token_needs_refresh(record, 300) { return Ok(false); }
    let rt = require_token(record.credentials.refresh_token.as_deref(), &format!("{label} account does not have a refresh_token"))?.to_string();
    let client = http_client(proxy_url)?;
    let req = match build_body(&rt) {
        RefreshBody::Form(pairs) => client.post(token_url).form(&pairs),
        RefreshBody::Json(payload) => client.post(token_url).json(&payload),
    };
    let val = send_json(req, &format!("{label} token refresh"), true).await?;
    if let Some(a) = json_str(&val, &["access_token"]) { record.credentials.access_token = Some(a); }
    if let Some(r) = json_str(&val, &["refresh_token"]) { record.credentials.refresh_token = Some(r); }
    if parse_id_token {
        if let Some(id) = json_str(&val, &["id_token"]) { record.credentials.id_token = Some(id); }
    }
    if let Some(exp_in) = val.get("expires_in").and_then(Value::as_i64) {
        record.credentials.expires_at = Some(now_secs() + exp_in);
    } else if parse_id_token {
        if let Some(exp) = record.credentials.access_token.as_deref().and_then(decode_jwt_payload).and_then(|c| c.get("exp").and_then(Value::as_i64)) {
            record.credentials.expires_at = Some(exp);
        }
    }
    record.updated_at = now_millis();
    Ok(true)
}

pub(crate) fn require_token<'a>(value: Option<&'a str>, err: &str) -> Result<&'a str, String> {
    value.filter(|v| !v.trim().is_empty()).ok_or_else(|| err.to_string())
}

pub(crate) fn json_insert_opts(map: &mut Map<String, Value>, entries: &[(&str, Option<&str>)]) {
    for &(k, v) in entries {
        if let Some(val) = v { map.insert(k.to_string(), Value::String(val.to_string())); }
    }
}

pub(crate) fn json_str(obj: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|&k| obj.get(k)?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
}

pub(crate) fn json_nested_str(obj: &Value, containers: &[&str], keys: &[&str]) -> Option<String> {
    json_str(obj, keys).or_else(|| containers.iter().find_map(|c| json_str(obj.get(*c)?, keys)))
}

pub(crate) fn json_f64(obj: &Value, key: &str) -> Option<f64> {
    obj.get(key).and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
}

pub(crate) fn json_i64(obj: &Value, key: &str) -> Option<i64> {
    obj.get(key).and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
}

pub(crate) fn parse_rfc3339_secs(raw: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw).ok().map(|dt| dt.timestamp())
}

pub(crate) fn parse_expiry_timestamp(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(n) = value.as_i64() { return (n > 0).then(|| normalize_epoch_secs(n)); }
    if let Some(n) = value.as_f64().filter(|n| n.is_finite() && *n > 0.0) {
        return Some(if n > 1e12 { (n / 1000.0) as i64 } else { n as i64 });
    }
    let text = value.as_str().map(str::trim).filter(|s| !s.is_empty())?;
    parse_rfc3339_secs(text).or_else(|| text.parse::<i64>().ok().map(normalize_epoch_secs))
}

pub(crate) fn decode_jwt_payload(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?).ok()
}

#[derive(Default)]
pub(crate) struct OpenAiJwtClaims {
    pub(crate) email: Option<String>,
    pub(crate) account_id: Option<String>,
    pub(crate) plan_type: Option<String>,
    pub(crate) plan_expires_at: Option<i64>,
    pub(crate) expires_at: Option<i64>,
}

pub(crate) fn extract_openai_jwt_claims(id_token: Option<&str>, access_token: Option<&str>) -> OpenAiJwtClaims {
    let Some(c) = id_token.and_then(decode_jwt_payload).or_else(|| access_token.and_then(decode_jwt_payload)) else {
        return OpenAiJwtClaims::default();
    };
    let auth = c.get("https://api.openai.com/auth");
    OpenAiJwtClaims {
        email: json_str(&c, &["email"]).or_else(|| json_str(c.get("https://api.openai.com/profile")?, &["email"])),
        account_id: auth.and_then(|a| json_str(a, &["chatgpt_account_id", "user_id"])).or_else(|| json_str(&c, &["sub", "account_id", "accountId"])),
        plan_type: auth.and_then(|a| json_str(a, &["chatgpt_plan_type"])),
        plan_expires_at: auth.and_then(|a| parse_expiry_timestamp(a.get("chatgpt_subscription_active_until").or_else(|| a.get("subscription_active_until")))),
        expires_at: c.get("exp").and_then(Value::as_i64),
    }
}

pub(crate) fn token_needs_refresh(record: &AccountRecord, lead_seconds: i64) -> bool {
    if !record.credentials.refresh_token.as_deref().is_some_and(|v| !v.trim().is_empty()) { return false; }
    if !record.credentials.access_token.as_deref().is_some_and(|v| !v.trim().is_empty()) { return true; }
    record.credentials.expires_at.is_some_and(|exp| normalize_epoch_secs(exp) <= now_secs() + lead_seconds)
}

pub(crate) fn preview_from_record(record: Option<AccountRecord>, existing: &[AccountRecord]) -> LocalCredentialPreview {
    let Some(local) = record else { return LocalCredentialPreview::default(); };
    let matched_account_id = existing.iter()
        .find(|i| !local.fingerprint.is_empty() && i.fingerprint == local.fingerprint)
        .map(|i| i.id.clone());
    LocalCredentialPreview {
        detected: true, label: Some(local.label), email: local.email,
        account_id: local.account_id, fingerprint: Some(local.fingerprint), matched_account_id,
    }
}

pub(crate) fn static_quota_snapshot(record: &AccountRecord, plan: Option<String>) -> QuotaSnapshot {
    QuotaSnapshot::ok(plan, record.credentials.plan_expires_at, Vec::new())
}

pub(crate) mod proto {
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 { out.push(b); break; }
            out.push(b | 0x80);
        }
    }

    fn bytes_field(field: u32, data: &[u8], out: &mut Vec<u8>) {
        varint(((field as u64) << 3) | 2, out);
        varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    pub(crate) fn encode_antigravity_oauth_topic(access: &str, refresh: &str, expiry_secs: i64) -> Vec<u8> {
        let mut ti = Vec::new();
        bytes_field(1, access.as_bytes(), &mut ti);
        bytes_field(2, b"Bearer", &mut ti);
        if !refresh.is_empty() { bytes_field(3, refresh.as_bytes(), &mut ti); }
        if expiry_secs > 0 {
            let mut ts = Vec::new();
            varint(1 << 3, &mut ts);
            varint(expiry_secs as u64, &mut ts);
            bytes_field(4, &ts, &mut ti);
        }
        let (mut row, mut entry, mut topic) = (Vec::new(), Vec::new(), Vec::new());
        bytes_field(1, BASE64.encode(&ti).as_bytes(), &mut row);
        bytes_field(1, b"oauthTokenInfo", &mut entry);
        bytes_field(2, &row, &mut entry);
        bytes_field(1, &entry, &mut topic);
        topic
    }
}
