use super::common::{
    http_client, json_insert_opts, json_str, refresh_oauth_token, require_token, send_json,
    RefreshBody,
};
use crate::account_switch::crypto::{read_json_file, read_json_map, write_json_pretty_secure};
use crate::account_switch::oauth_server::{start_device_oauth_flow, DeviceOAuthSpec};
use crate::account_switch::types::{
    compute_fingerprint, normalize_epoch_secs, now_secs, token_prefix, AccountRecord,
    AccountSource, OAuthSessionView, PlatformCredentials, QuotaMetric, QuotaSnapshot,
    SwitchPlatformId,
};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

const XAI_DEVICE_CODE_URL: &str = "https://accounts.x.ai/oauth2/device/code";
const XAI_TOKEN_URL: &str = "https://accounts.x.ai/oauth2/token";
const XAI_CLIENT_ID: &str = "grok-cli";
const XAI_ME_URL: &str = "https://api.x.ai/v1/me";

pub(crate) fn grok_dir(home: &Path) -> PathBuf {
    ecpa_core::runtime::agent_bridge::agent_config_paths(ecpa_core::AgentClient::GrokBuild, home)
        .into_iter().next().and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| home.join(".grok"))
}

pub(crate) fn is_installed(home: &Path) -> bool {
    grok_dir(home).is_dir()
        || ecpa_core::runtime::agent_bridge::find_agent_executable(ecpa_core::AgentClient::GrokBuild, home).is_some()
}

pub(crate) fn read_local_account(home: &Path) -> Result<Option<AccountRecord>, String> {
    let Some(root) = read_json_file(&grok_dir(home).join("auth.json"), "Grok auth.json")? else { return Ok(None); };
    let entry = root.get("entries")
        .and_then(|e| e.get("default").or_else(|| e.as_object()?.values().next()))
        .or_else(|| root.get("oauth")).unwrap_or(&root);
    let access = json_str(entry, &["access_token", "accessToken"]);
    let refresh = json_str(entry, &["refresh_token", "refreshToken"]);
    let api_key = json_str(entry, &["api_key", "apiKey"]);
    if access.is_none() && refresh.is_none() && api_key.is_none() { return Ok(None); }
    let (email, aid) = (json_str(entry, &["email"]), json_str(entry, &["user_id", "userId", "sub"]));
    let expires_at = entry.get("expires_at").or_else(|| entry.get("expiresAt")).and_then(Value::as_i64).map(normalize_epoch_secs);
    let label = email.clone().or_else(|| aid.clone()).unwrap_or_else(|| "Grok / xAI Account".into());
    let fp = compute_fingerprint(SwitchPlatformId::Grok, &[
        email.as_deref(), aid.as_deref(), token_prefix(refresh.as_deref(), 24), token_prefix(api_key.as_deref(), 24),
    ]);
    Ok(Some(AccountRecord::new(SwitchPlatformId::Grok, AccountSource::Local, label, email, aid.clone(), None, fp, PlatformCredentials {
        access_token: access, refresh_token: refresh, api_key, expires_at, account_id: aid, ..Default::default()
    })))
}

pub(crate) fn apply_account(home: &Path, record: &AccountRecord) -> Result<(), String> {
    let path = grok_dir(home).join("auth.json");
    let mut root = read_json_map(&path);
    let token = require_token(
        record.credentials.access_token.as_deref().or(record.credentials.api_key.as_deref()),
        "Grok account is missing access_token or api_key",
    )?;
    let mut default_entry = Map::new();
    json_insert_opts(&mut default_entry, &[
        ("access_token", record.credentials.access_token.as_deref()),
        ("refresh_token", record.credentials.refresh_token.as_deref()),
        ("api_key", record.credentials.api_key.as_deref()),
        ("email", record.email.as_deref()),
        ("user_id", record.effective_account_id()),
    ]);
    if let Some(exp) = record.credentials.expires_at { default_entry.insert("expires_at".into(), json!(exp)); }
    default_entry.insert("updated_at".into(), json!(chrono::Utc::now().to_rfc3339()));
    if let Some(entries) = root.entry("entries").or_insert_with(|| json!({})).as_object_mut() {
        entries.insert("default".into(), Value::Object(default_entry));
    }
    json_insert_opts(&mut root, &[
        ("access_token", Some(token)),
        ("refresh_token", record.credentials.refresh_token.as_deref()),
        ("email", record.email.as_deref()),
    ]);
    write_json_pretty_secure(&path, &Value::Object(root), "Grok auth.json")
}

pub(crate) async fn refresh_if_needed(record: &mut AccountRecord, force: bool, proxy: Option<&str>) -> Result<bool, String> {
    refresh_oauth_token(record, force, proxy, XAI_TOKEN_URL, "Grok", false, |rt| {
        RefreshBody::Form(vec![("grant_type", "refresh_token".into()), ("client_id", XAI_CLIENT_ID.into()), ("refresh_token", rt.into())])
    }).await
}

pub(crate) async fn fetch_quota(record: &AccountRecord, proxy: Option<&str>) -> Result<QuotaSnapshot, String> {
    let token = require_token(
        record.credentials.access_token.as_deref().or(record.credentials.api_key.as_deref()),
        "Missing Grok credential token",
    )?;
    let val = send_json(
        http_client(proxy)?.get(XAI_ME_URL).bearer_auth(token).header("Accept", "application/json"),
        "Grok API status", false,
    ).await?;
    let plan = json_str(&val, &["tier", "plan"]).or_else(|| Some("Active".into()));
    let team = json_str(&val, &["team_id", "teamId"]).map(|id| format!("Team: {id}"));
    Ok(QuotaSnapshot::ok(plan, record.credentials.plan_expires_at, vec![
        QuotaMetric::from_remaining("status", "xAI Session", Some(100.0), None, team),
    ]))
}

pub(crate) async fn start_oauth_login(vault_root: PathBuf, proxy: Option<String>) -> Result<OAuthSessionView, String> {
    start_device_oauth_flow(DeviceOAuthSpec {
        platform: SwitchPlatformId::Grok, device_code_url: XAI_DEVICE_CODE_URL.into(),
        token_url: XAI_TOKEN_URL.into(), client_id: XAI_CLIENT_ID,
        scope: Some("openid profile email offline_access"), accept_json: false,
        min_interval_secs: 3, default_expires_in: 300, label: "Grok",
    }, vault_root, proxy, |_client, val| async move {
        let (access, refresh) = (json_str(&val, &["access_token"]), json_str(&val, &["refresh_token"]));
        let fp = compute_fingerprint(SwitchPlatformId::Grok, &[token_prefix(refresh.as_deref().or(access.as_deref()), 24)]);
        Ok(AccountRecord::new(SwitchPlatformId::Grok, AccountSource::Oauth, "Grok / xAI Account".into(), None, None, None, fp, PlatformCredentials {
            access_token: access, refresh_token: refresh,
            expires_at: val.get("expires_in").and_then(Value::as_i64).map(|s| now_secs() + s),
            ..Default::default()
        }))
    }).await
}
