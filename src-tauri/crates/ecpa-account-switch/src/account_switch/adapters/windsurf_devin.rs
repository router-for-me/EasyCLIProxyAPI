use super::common::{
    http_client, json_f64, json_i64, json_str, parse_expiry_timestamp, platform_app_data_dir,
    require_token, send_json, vscdb_ensure_table, vscdb_get, vscdb_path, vscdb_set,
};
use crate::account_switch::crypto::os_crypt;
use crate::account_switch::types::{
    compute_fingerprint, now_millis, token_prefix, AccountRecord, AccountSource,
    PlatformCredentials, QuotaMetric, QuotaSnapshot, SwitchPlatformId,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const AUTH_STATUS_KEY: &str = "windsurfAuthStatus";
const EXT_STATE_KEY: &str = "codeium.windsurf";
const SESSIONS_SECRET_KEY: &str = r#"secret://{"extensionId":"codeium.windsurf","key":"windsurf_auth.sessions"}"#;
const API_SERVER_SECRET_KEY: &str = r#"secret://{"extensionId":"codeium.windsurf","key":"windsurf_auth.apiServerUrl"}"#;
const SELECTED_AUTH_KEY: &str = "windsurf_auth.selectedAccount";
const DEFAULT_API_SERVER_URL: &str = "https://server.codeium.com";
const DEVIN_QUOTA_URL: &str = "https://server.codeium.com/exa.seat_management_pb.SeatManagementService/GetUserStatus";

#[cfg(target_os = "macos")]
const MACOS_DEVIN_KEYCHAIN: &[(&str, Option<&str>)] = &[
    ("Devin Safe Storage", Some("Devin")), ("Devin Safe Storage", Some("Devin Key")), ("Devin Safe Storage", None),
    ("Windsurf Safe Storage", Some("Windsurf Key")), ("Windsurf Safe Storage", Some("Windsurf")), ("Windsurf Safe Storage", None),
];
#[cfg(not(target_os = "macos"))]
const MACOS_DEVIN_KEYCHAIN: &[(&str, Option<&str>)] = &[];
const LINUX_DEVIN_APPS: &[&str] = &["devin", "Devin", "windsurf", "Windsurf"];

fn candidate_data_dirs(home: &Path) -> [PathBuf; 2] {
    [platform_app_data_dir(home, "Devin"), platform_app_data_dir(home, "Windsurf")]
}

fn score_profile_dir(dir: &Path) -> i32 {
    let db = vscdb_path(dir);
    if !db.is_file() { return i32::from(dir.is_dir()); }
    let Ok(conn) = Connection::open(&db) else { return 10; };
    let mut score = 10;
    if let Some(raw) = vscdb_get(&conn, EXT_STATE_KEY) {
        score += 20;
        if serde_json::from_str::<Value>(&raw).ok().and_then(|v| json_str(&v, &["codeium.installationId"])).is_some() {
            score += 100;
        }
    }
    if vscdb_get(&conn, AUTH_STATUS_KEY).is_some() { score += 30; }
    score
}

pub(crate) fn preferred_data_dir(home: &Path) -> PathBuf {
    let candidates = candidate_data_dirs(home);
    candidates.iter().max_by_key(|d| score_profile_dir(d)).cloned().unwrap_or_else(|| candidates[0].clone())
}

#[cfg(target_os = "linux")]
pub(crate) fn find_linux_windsurf_devin_executable(home: &Path) -> Option<PathBuf> {
    [
        "/opt/Devin/devin", "/opt/devin/devin", "/usr/bin/devin", "/usr/local/bin/devin",
        "/usr/share/windsurf/windsurf", "/usr/share/windsurf/bin/windsurf",
        "/opt/Windsurf/windsurf", "/opt/windsurf/windsurf", "/usr/bin/windsurf", "/usr/local/bin/windsurf",
    ].into_iter().map(PathBuf::from)
        .chain([home.join(".local/bin/devin"), home.join(".local/bin/windsurf")])
        .find(|p| p.is_file())
}

pub(crate) fn is_installed(home: &Path) -> bool {
    #[cfg(target_os = "linux")]
    if find_linux_windsurf_devin_executable(home).is_some() { return true; }
    candidate_data_dirs(home).iter().any(|d| vscdb_path(d).is_file() || d.is_dir())
}

pub(crate) fn read_local_account(home: &Path) -> Result<Option<AccountRecord>, String> {
    let db_path = vscdb_path(&preferred_data_dir(home));
    if !db_path.is_file() { return Ok(None); }
    let conn = Connection::open(&db_path).map_err(|e| format!("Failed to open Devin/Windsurf state.vscdb: {e}"))?;
    let Some(raw) = vscdb_get(&conn, AUTH_STATUS_KEY) else { return Ok(None); };
    let status: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid windsurfAuthStatus JSON: {e}"))?;
    let Some(api_key) = json_str(&status, &["apiKey"]) else { return Ok(None); };
    let (email, name, plan) = (json_str(&status, &["email"]), json_str(&status, &["name"]), json_str(&status, &["planName"]));
    let server = json_str(&status, &["apiServerUrl"]).unwrap_or_else(|| DEFAULT_API_SERVER_URL.into());
    let label = email.clone().or_else(|| name.clone()).unwrap_or_else(|| "Devin / Windsurf".into());
    let fp = compute_fingerprint(SwitchPlatformId::WindsurfDevin, &[email.as_deref(), name.as_deref(), token_prefix(Some(&api_key), 20)]);
    Ok(Some(AccountRecord::new(SwitchPlatformId::WindsurfDevin, AccountSource::Local, label, email, name, plan, fp, PlatformCredentials {
        api_key: Some(api_key.clone()), access_token: Some(api_key), api_server_url: Some(server), ..Default::default()
    })))
}

pub(crate) fn inject_into_profile(profile_dir: &Path, record: &AccountRecord) -> Result<(), String> {
    let token = require_token(
        record.credentials.api_key.as_deref().or(record.credentials.access_token.as_deref()),
        "Devin / Windsurf account is missing api_key / access_token",
    )?;
    let server = record.credentials.api_server_url.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(DEFAULT_API_SERVER_URL);
    let label = record.email.as_deref().unwrap_or(record.label.as_str());
    let db_path = vscdb_path(profile_dir);
    if let Some(p) = db_path.parent() { std::fs::create_dir_all(p).map_err(|e| format!("Failed to create Windsurf/Devin profile dir: {e}"))?; }
    let conn = Connection::open(&db_path).map_err(|e| format!("Failed to open Devin/Windsurf state.vscdb: {e}"))?;
    vscdb_ensure_table(&conn)?;

    vscdb_set(&conn, AUTH_STATUS_KEY, &json!({
        "name": record.account_id.as_deref().unwrap_or(label), "email": record.email.as_deref().unwrap_or(label),
        "apiKey": token, "apiServerUrl": server, "planName": record.plan_type.as_deref().unwrap_or("Pro"),
    }).to_string())?;

    let sessions_plain = serde_json::to_vec(&json!([{
        "id": uuid::Uuid::new_v4().to_string(), "accessToken": token,
        "account": { "label": label, "id": label }, "scopes": []
    }])).map_err(|e| e.to_string())?;
    for (k, plain) in [(SESSIONS_SECRET_KEY, sessions_plain.as_slice()), (API_SERVER_SECRET_KEY, server.as_bytes())] {
        if let Ok(enc) = os_crypt::encrypt_electron_secret(profile_dir, plain, MACOS_DEVIN_KEYCHAIN, LINUX_DEVIN_APPS, None) {
            vscdb_set(&conn, k, &os_crypt::encode_buffer_json(&enc)?)?;
        }
    }
    vscdb_set(&conn, SELECTED_AUTH_KEY, label)?;

    // Preserve existing `codeium.installationId` so Windsurf/Devin does not trigger anti-cheat error 12.
    let mut ext = vscdb_get(&conn, EXT_STATE_KEY).as_deref()
        .and_then(|r| serde_json::from_str::<Value>(r).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    if let Some(obj) = ext.as_object_mut() {
        obj.insert("apiServerUrl".into(), json!(server));
        obj.insert("windsurf.pendingApiKeyMigration".into(), json!(token));
        if obj.get("codeium.installationId").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty()) {
            obj.insert("codeium.installationId".into(), json!(uuid::Uuid::new_v4().to_string()));
        }
    }
    vscdb_set(&conn, EXT_STATE_KEY, &ext.to_string())?;

    let ts = now_millis();
    vscdb_set(&conn, "windsurfOnboarding", &json!({ "completed": true, "version": 1, "timestamp": ts }).to_string())?;
    let _ = conn.execute("DELETE FROM ItemTable WHERE key LIKE 'windsurf_auth-%'", []);
    vscdb_set(&conn, &format!("windsurf_auth-{label}"), "[]")?;
    vscdb_set(&conn, &format!("windsurf_auth-{label}-usages"), &json!([{
        "extensionId": "codeium.windsurf", "extensionName": "Devin", "scopes": [], "lastUsed": ts
    }]).to_string())
}

pub(crate) fn apply_account(home: &Path, record: &AccountRecord) -> Result<(), String> {
    inject_into_profile(&preferred_data_dir(home), record)
}

pub(crate) async fn fetch_quota(record: &AccountRecord, proxy: Option<&str>) -> Result<QuotaSnapshot, String> {
    let token = require_token(
        record.credentials.api_key.as_deref().or(record.credentials.access_token.as_deref()),
        "Missing Devin / Windsurf token",
    )?;
    let val = send_json(
        http_client(proxy)?.post(DEVIN_QUOTA_URL)
            .header("Content-Type", "application/json").header("Connect-Protocol-Version", "1")
            .json(&json!({ "metadata": {
                "ideName": "chisel", "ideVersion": "3000.10.21", "apiKey": token,
                "locale": "en", "os": std::env::consts::OS, "extensionVersion": "3000.10.21", "clientName": "chisel",
            }})),
        "Devin/Windsurf quota API", false,
    ).await?;
    let ps = val.get("userStatus").and_then(|u| u.get("planStatus")).unwrap_or(&Value::Null);
    let plan = ps.get("planInfo").and_then(|p| json_str(p, &["planName"])).or_else(|| record.plan_type.clone());
    let metrics = [
        ("daily", "Daily Quota", "dailyQuotaRemainingPercent", "dailyQuotaResetAtUnix"),
        ("weekly", "Weekly Quota", "weeklyQuotaRemainingPercent", "weeklyQuotaResetAtUnix"),
    ].into_iter().filter_map(|(id, label, pk, rk)| {
        let (pct, reset) = (json_f64(ps, pk), json_i64(ps, rk));
        (pct.is_some() || reset.is_some()).then(|| QuotaMetric::from_remaining(id, label, pct, reset, None))
    }).collect();
    let plan_exp = parse_expiry_timestamp(ps.get("planEnd").or_else(|| ps.get("planEndUnix")).or_else(|| ps.get("expiresAt")))
        .or(record.credentials.plan_expires_at);
    Ok(QuotaSnapshot::ok(plan, plan_exp, metrics))
}
