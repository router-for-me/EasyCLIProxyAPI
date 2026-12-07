use super::common::{
    http_client, json_f64, json_str, parse_rfc3339_secs, refresh_oauth_token, require_token,
    send_json, RefreshBody,
};
use crate::account_switch::crypto::{read_json_file, write_json_pretty_secure};
use crate::account_switch::oauth_server::{start_device_oauth_flow, DeviceOAuthSpec};
use crate::account_switch::types::{
    compute_fingerprint, normalize_epoch_secs, now_secs, token_prefix, AccountRecord,
    AccountSource, OAuthSessionView, PlatformCredentials, QuotaMetric, QuotaSnapshot,
    SwitchPlatformId,
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const KIMI_CLIENT_ID: &str = "17e5f671-d194-4dfb-9706-5516cb48c098";

pub(crate) fn kimi_home(home: &Path) -> PathBuf {
    if let Some(d) = std::env::var_os("KIMI_CODE_HOME").filter(|v| !v.is_empty()) { return PathBuf::from(d); }
    let modern = home.join(".kimi-code");
    if modern.is_dir() { return modern; }
    let share = std::env::var_os("KIMI_SHARE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".kimi"));
    if share.is_dir() { share } else { modern }
}

pub(crate) fn credentials_file(home: &Path) -> PathBuf {
    let dir = kimi_home(home).join("credentials");
    let preferred = dir.join("kimi-code.json");
    if preferred.is_file() { return preferred; }
    fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path())
        .find(|p| p.is_file() && p.extension().and_then(|v| v.to_str()) == Some("json"))
        .unwrap_or(preferred)
}

pub(crate) fn is_installed(home: &Path) -> bool {
    kimi_home(home).is_dir()
        || ecpa_core::runtime::agent_bridge::find_agent_executable(ecpa_core::AgentClient::KimiCode, home).is_some()
}

fn kimi_oauth_host(domain: Option<&str>) -> String {
    std::env::var("KIMI_CODE_OAUTH_HOST").or_else(|_| std::env::var("KIMI_OAUTH_HOST")).ok()
        .map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty())
        .unwrap_or_else(|| if domain == Some("ai") { "https://auth.kimi.ai" } else { "https://auth.kimi.com" }.into())
}

pub(crate) fn read_local_account(home: &Path) -> Result<Option<AccountRecord>, String> {
    let Some(val) = read_json_file(&credentials_file(home), "Kimi credentials")? else { return Ok(None); };
    let (access, refresh) = (json_str(&val, &["access_token", "accessToken"]), json_str(&val, &["refresh_token", "refreshToken"]));
    if access.is_none() && refresh.is_none() { return Ok(None); }
    let expires_at = val.get("expires_at").or_else(|| val.get("expiresAt")).and_then(Value::as_i64).map(normalize_epoch_secs);
    let domain = Some(if json_str(&val, &["domain"]).is_some_and(|s| s.contains("ai")) { "ai" } else { "com" }.to_string());
    let (aid, email) = (json_str(&val, &["user_id", "userId"]), json_str(&val, &["email"]));
    let label = email.clone().or_else(|| aid.clone()).unwrap_or_else(|| format!("Kimi Code (.{})", domain.as_deref().unwrap_or("com")));
    let fp = compute_fingerprint(SwitchPlatformId::Kimi, &[email.as_deref(), aid.as_deref(), domain.as_deref(), token_prefix(refresh.as_deref(), 24)]);
    Ok(Some(AccountRecord::new(SwitchPlatformId::Kimi, AccountSource::Local, label, email, aid.clone(), None, fp, PlatformCredentials {
        access_token: access, refresh_token: refresh, expires_at, account_id: aid, domain,
        token_type: json_str(&val, &["token_type"]), scope: json_str(&val, &["scope"]), ..Default::default()
    })))
}

pub(crate) fn apply_account(home: &Path, record: &AccountRecord) -> Result<(), String> {
    let access = require_token(record.credentials.access_token.as_deref(), "Kimi account is missing access_token")?;
    write_json_pretty_secure(&credentials_file(home), &json!({
        "access_token": access,
        "refresh_token": record.credentials.refresh_token.as_deref().unwrap_or_default(),
        "expires_at": record.credentials.expires_at.unwrap_or_else(|| now_secs() + 3600),
        "token_type": record.credentials.token_type.as_deref().unwrap_or("Bearer"),
        "scope": record.credentials.scope.as_deref().unwrap_or("kimi-code"),
        "domain": record.credentials.domain.as_deref().unwrap_or("com"),
        "user_id": record.account_id, "email": record.email,
    }), "Kimi credentials")
}

pub(crate) async fn refresh_if_needed(record: &mut AccountRecord, force: bool, proxy: Option<&str>) -> Result<bool, String> {
    let url = format!("{}/api/oauth/token", kimi_oauth_host(record.credentials.domain.as_deref()));
    refresh_oauth_token(record, force, proxy, &url, "Kimi", false, |rt| {
        RefreshBody::Form(vec![("grant_type", "refresh_token".into()), ("client_id", KIMI_CLIENT_ID.into()), ("refresh_token", rt.into())])
    }).await
}

pub(crate) async fn fetch_quota(record: &AccountRecord, proxy: Option<&str>) -> Result<QuotaSnapshot, String> {
    let token = require_token(record.credentials.access_token.as_deref(), "Missing Kimi access_token")?;
    let host = if record.credentials.domain.as_deref() == Some("ai") { "https://api.kimi.ai" } else { "https://api.kimi.com" };
    let client = http_client(proxy)?;
    let (usage_res, me_res) = tokio::join!(
        send_json(client.get(format!("{host}/coding/v1/usages")).bearer_auth(token).header("Accept", "application/json"), "Kimi usage API", false),
        send_json(client.get(format!("{host}/coding/v1/me")).bearer_auth(token).header("Accept", "application/json"), "Kimi profile", false),
    );
    let val = usage_res?;
    let plan = me_res.ok().and_then(|m| json_str(&m, &["user_level_name"])).or_else(|| record.plan_type.clone());
    let parse_bucket = |obj: &Value, id: &str, label: &str| -> Option<QuotaMetric> {
        let limit = json_f64(obj, "limit")?;
        let rem = json_f64(obj, "remaining").or_else(|| json_f64(obj, "used").map(|u| (limit - u).max(0.0)))?;
        let pct = if limit > 0.0 { (rem / limit * 100.0).clamp(0.0, 100.0) } else { 0.0 };
        let reset = json_str(obj, &["resetTime", "reset_time"]).as_deref().and_then(parse_rfc3339_secs);
        Some(QuotaMetric::from_remaining(id, label, Some(pct), reset, Some(format!("{rem:.0} / {limit:.0}"))))
    };
    let mut metrics: Vec<QuotaMetric> = val.get("usage").and_then(|u| parse_bucket(u, "weekly", "Weekly Quota")).into_iter().collect();
    if let Some(limits) = val.get("limits").and_then(Value::as_array) {
        for (idx, item) in limits.iter().enumerate() {
            let label = item.get("window").and_then(|w| w.get("duration")).and_then(Value::as_i64)
                .map(|d| format!("{d}m Window")).unwrap_or_else(|| format!("Window #{}", idx + 1));
            if let Some(m) = parse_bucket(item.get("detail").unwrap_or(item), &format!("limit_{idx}"), &label) { metrics.push(m); }
        }
    }
    Ok(QuotaSnapshot::ok(plan, record.credentials.plan_expires_at, metrics))
}

pub(crate) async fn start_oauth_login(vault_root: PathBuf, proxy: Option<String>) -> Result<OAuthSessionView, String> {
    let host = kimi_oauth_host(Some("com"));
    start_device_oauth_flow(DeviceOAuthSpec {
        platform: SwitchPlatformId::Kimi, device_code_url: format!("{host}/api/oauth/device_authorization"),
        token_url: format!("{host}/api/oauth/token"), client_id: KIMI_CLIENT_ID,
        scope: None, accept_json: false, min_interval_secs: 3, default_expires_in: 300, label: "Kimi",
    }, vault_root, proxy, |_client, val| async move {
        let (access, refresh) = (json_str(&val, &["access_token"]), json_str(&val, &["refresh_token"]));
        let fp = compute_fingerprint(SwitchPlatformId::Kimi, &[Some("com"), token_prefix(refresh.as_deref().or(access.as_deref()), 24)]);
        Ok(AccountRecord::new(SwitchPlatformId::Kimi, AccountSource::Oauth, "Kimi Code Account".into(), None, None, None, fp, PlatformCredentials {
            access_token: access, refresh_token: refresh,
            expires_at: val.get("expires_in").and_then(Value::as_i64).map(|s| now_secs() + s),
            domain: Some("com".into()), ..Default::default()
        }))
    }).await
}
