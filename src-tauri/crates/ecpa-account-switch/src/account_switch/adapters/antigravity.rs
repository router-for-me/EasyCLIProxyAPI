use super::common::{
    http_client, json_str, parse_rfc3339_secs, platform_app_data_dir, proto, refresh_oauth_token,
    require_token, send_json, vscdb_ensure_table, vscdb_path, vscdb_set, RefreshBody,
};
use crate::account_switch::crypto::write_atomic_secure;
use crate::account_switch::types::{
    compute_fingerprint, normalize_epoch_secs, now_secs, token_prefix, AccountRecord,
    AccountSource, PlatformCredentials, QuotaMetric, QuotaSnapshot, SwitchPlatformId,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const CLOUDCODE_BASE: &str = "https://cloudcode-pa.googleapis.com";
const KEYRING_SERVICE: &str = "gemini";
const KEYRING_USER: &str = "antigravity";

fn token_paths(home: &Path) -> [PathBuf; 2] {
    [
        home.join(".gemini/jetski-standalone-oauth-token"),
        home.join(".gemini/antigravity-cli/antigravity-oauth-token"),
    ]
}

fn legacy_state_db_path(home: &Path) -> PathBuf {
    vscdb_path(&platform_app_data_dir(home, "Antigravity"))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_linux_antigravity_desktop_binary(path: &Path) -> bool {
    if !path.is_file() { return false; }
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let Some(parent) = resolved.parent() else { return false };
    let mut roots = vec![parent.to_path_buf()];
    if parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("bin")) {
        if let Some(gp) = parent.parent() { roots.push(gp.to_path_buf()); }
    }
    roots.into_iter().any(|root| {
        let res = root.join("resources");
        res.join("app.asar").is_file()
            || res.join("app-update.yml").is_file()
            || fs::read_to_string(res.join("app/product.json")).ok()
                .and_then(|r| serde_json::from_str::<Value>(&r).ok())
                .and_then(|p| json_str(&p, &["applicationName"]))
                .is_some_and(|n| n.to_ascii_lowercase().contains("antigravity"))
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn find_linux_antigravity_desktop_in_candidates(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| is_linux_antigravity_desktop_binary(p)).cloned()
}

#[cfg(target_os = "linux")]
pub(crate) fn find_linux_antigravity_desktop_executable(home: &Path) -> Option<PathBuf> {
    find_linux_antigravity_desktop_in_candidates(&[
        PathBuf::from("/opt/Antigravity/antigravity"), PathBuf::from("/opt/antigravity/antigravity"),
        PathBuf::from("/usr/bin/antigravity"), PathBuf::from("/usr/local/bin/antigravity"),
        home.join(".local/bin/antigravity"), home.join(".local/share/antigravity/antigravity"),
    ])
}

pub(crate) fn is_installed(home: &Path) -> bool {
    #[cfg(target_os = "linux")]
    if platform_app_data_dir(home, "Antigravity").join("app_storage.json").is_file()
        || find_linux_antigravity_desktop_executable(home).is_some()
    {
        return true;
    }
    token_paths(home).iter().any(|p| p.is_file())
        || legacy_state_db_path(home).is_file()
        || ecpa_core::runtime::agent_bridge::find_agent_executable(ecpa_core::AgentClient::AntigravityCli, home).is_some()
}

fn read_shared_oauth_json(home: &Path) -> Option<Value> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).ok()
        .and_then(|e| e.get_password().ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .or_else(|| token_paths(home).into_iter().find_map(|p| fs::read_to_string(p).ok().and_then(|r| serde_json::from_str(&r).ok())))
}

pub(crate) fn read_local_account(home: &Path) -> Result<Option<AccountRecord>, String> {
    let Some(val) = read_shared_oauth_json(home) else { return Ok(None); };
    let (access, refresh) = (json_str(&val, &["access_token", "accessToken"]), json_str(&val, &["refresh_token", "refreshToken"]));
    if access.is_none() && refresh.is_none() { return Ok(None); }
    let (email, project_id) = (json_str(&val, &["email"]), json_str(&val, &["project_id", "projectId"]));
    let expires_at = val.get("expiry_date").or_else(|| val.get("expires_at")).and_then(Value::as_i64).map(normalize_epoch_secs);
    let label = email.clone().or_else(|| project_id.clone()).unwrap_or_else(|| "Antigravity Account".into());
    let fp = compute_fingerprint(SwitchPlatformId::Antigravity, &[email.as_deref(), token_prefix(refresh.as_deref(), 24)]);
    let mut extra = HashMap::new();
    for (dst, keys) in [("client_id", &["client_id", "clientId"][..]), ("client_secret", &["client_secret", "clientSecret"][..])] {
        if let Some(v) = json_str(&val, keys) { extra.insert(dst.into(), Value::String(v)); }
    }
    Ok(Some(AccountRecord::new(SwitchPlatformId::Antigravity, AccountSource::Local, label, email, project_id.clone(), None, fp, PlatformCredentials {
        access_token: access, refresh_token: refresh, expires_at, project_id, extra, ..Default::default()
    })))
}

pub(crate) fn apply_account(home: &Path, record: &AccountRecord) -> Result<(), String> {
    let access = require_token(record.credentials.access_token.as_deref(), "Antigravity account is missing access_token")?;
    let refresh = record.credentials.refresh_token.as_deref().unwrap_or_default();
    let expiry_secs = record.credentials.expires_at.map(normalize_epoch_secs).unwrap_or_else(|| now_secs() + 3600);
    let mut payload = json!({
        "access_token": access, "refresh_token": refresh, "token_type": "Bearer",
        "expiry_date": expiry_secs * 1000, "email": record.email, "project_id": record.credentials.project_id,
    });
    if let Some(obj) = payload.as_object_mut() {
        for k in ["client_id", "client_secret"] {
            if let Some(v) = record.credentials.extra.get(k).and_then(Value::as_str) { obj.insert(k.into(), json!(v)); }
        }
    }
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| format!("Failed to serialize Antigravity token JSON: {e}"))?;
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER) {
        let _ = entry.set_password(&String::from_utf8_lossy(&bytes));
    }
    for path in token_paths(home) { write_atomic_secure(&path, &bytes)?; }
    let db_path = legacy_state_db_path(home);
    if db_path.is_file() { inject_legacy_state_db(&db_path, access, refresh, expiry_secs)?; }
    Ok(())
}

pub(crate) fn inject_legacy_state_db(db_path: &Path, access: &str, refresh: &str, expiry_secs: i64) -> Result<(), String> {
    let conn = Connection::open(db_path).map_err(|e| format!("Failed to open Antigravity state.vscdb: {e}"))?;
    vscdb_ensure_table(&conn)?;
    let encoded = BASE64.encode(proto::encode_antigravity_oauth_topic(access, refresh, expiry_secs));
    vscdb_set(&conn, "antigravityUnifiedStateSync.oauthToken", &encoded)?;
    vscdb_set(&conn, "antigravityOnboarding", "true")
}

pub(crate) async fn refresh_if_needed(record: &mut AccountRecord, force: bool, proxy: Option<&str>) -> Result<bool, String> {
    let get = |k: &str, env: &str| {
        record.credentials.extra.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
            .or_else(|| std::env::var(env).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
    };
    let (Some(cid), Some(csec)) = (get("client_id", "ECPA_ANTIGRAVITY_CLIENT_ID"), get("client_secret", "ECPA_ANTIGRAVITY_CLIENT_SECRET")) else {
        return Ok(false);
    };
    refresh_oauth_token(record, force, proxy, GOOGLE_TOKEN_URL, "Google OAuth", false, |rt| {
        RefreshBody::Form(vec![
            ("client_id", cid), ("client_secret", csec),
            ("refresh_token", rt.into()), ("grant_type", "refresh_token".into()),
        ])
    }).await
}

pub(crate) async fn fetch_quota(record: &AccountRecord, proxy: Option<&str>) -> Result<QuotaSnapshot, String> {
    let token = require_token(record.credentials.access_token.as_deref(), "Missing Antigravity access_token")?;
    let client = http_client(proxy)?;
    let (mut project_id, mut plan) = (record.credentials.project_id.clone(), record.plan_type.clone());
    if let Ok(val) = send_json(
        client.post(format!("{CLOUDCODE_BASE}/v1internal:loadCodeAssist")).bearer_auth(token)
            .json(&json!({ "metadata": { "ideType": "ANTIGRAVITY" } })),
        "Antigravity loadCodeAssist", false,
    ).await {
        if project_id.is_none() { project_id = json_str(&val, &["cloudaicompanionProject"]); }
        if let Some(t) = val.get("paidTier").or_else(|| val.get("currentTier")).and_then(|t| json_str(t, &["name", "id"])) {
            plan = Some(t);
        }
    }
    let body_req = project_id.as_ref().map_or_else(|| json!({}), |p| json!({ "project": p }));
    let val = send_json(
        client.post(format!("{CLOUDCODE_BASE}/v1internal:fetchAvailableModels")).bearer_auth(token).json(&body_req),
        "Antigravity quota API", false,
    ).await?;
    let mut metrics: Vec<QuotaMetric> = val.get("models").and_then(Value::as_object).into_iter().flatten()
        .filter_map(|(name, info)| {
            let qi = info.get("quotaInfo")?;
            let rem = qi.get("remainingFraction").and_then(Value::as_f64).map(|f| (f * 100.0).clamp(0.0, 100.0))?;
            let reset = qi.get("resetTime").and_then(Value::as_str).and_then(parse_rfc3339_secs);
            let label = json_str(info, &["displayName"]).unwrap_or_else(|| name.clone());
            Some(QuotaMetric::from_remaining(name, label, Some(rem), reset, None))
        }).collect();
    metrics.sort_by(|a, b| a.label.cmp(&b.label));
    metrics.truncate(6);
    Ok(QuotaSnapshot::ok(plan, record.credentials.plan_expires_at, metrics))
}
