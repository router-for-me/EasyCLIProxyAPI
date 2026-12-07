use super::common::{
    http_client, json_insert_opts, json_str, parse_rfc3339_secs, refresh_oauth_token,
    require_token, send_json, RefreshBody,
};
use crate::account_switch::crypto::{read_json_map, write_atomic_secure, write_json_pretty_secure};
use crate::account_switch::oauth_server::{start_pkce_oauth_flow, PkceOAuthSpec};
use crate::account_switch::types::{
    compute_fingerprint, normalize_epoch_ms, normalize_epoch_secs, now_millis, now_secs,
    token_prefix, AccountRecord, AccountSource, OAuthSessionView, PlatformCredentials, QuotaMetric,
    QuotaSnapshot, SwitchPlatformId,
};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const CLAUDE_AUTH_URL: &str = "https://claude.com/cai/oauth/authorize";
const CLAUDE_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CLAUDE_SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code";

pub(crate) fn claude_dir(home: &Path) -> PathBuf {
    ecpa_core::runtime::agent_bridge::agent_config_paths(ecpa_core::AgentClient::ClaudeCode, home)
        .into_iter().next().and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| home.join(".claude"))
}

pub(crate) fn is_installed(home: &Path) -> bool {
    claude_dir(home).is_dir()
        || home.join(".claude.json").is_file()
        || ecpa_core::runtime::agent_bridge::find_agent_executable(ecpa_core::AgentClient::ClaudeCode, home).is_some()
}

fn read_raw_credentials_json(home: &Path) -> Option<String> {
    let path = claude_dir(home).join(".credentials.json");
    if path.is_file() {
        if let Some(c) = fs::read_to_string(&path).ok().filter(|s| !s.trim().is_empty()) { return Some(c); }
    }
    #[cfg(target_os = "macos")]
    if let Some(out) = std::process::Command::new("security")
        .args(["find-generic-password", "-w", "-s", "Claude Code-credentials"])
        .output().ok().filter(|o| o.status.success())
    {
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !v.is_empty() { return Some(v); }
    }
    None
}

pub(crate) fn read_local_account(home: &Path) -> Result<Option<AccountRecord>, String> {
    let Some(raw) = read_raw_credentials_json(home) else { return Ok(None); };
    let root: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid Claude Code credentials JSON: {e}"))?;
    let Some(oauth) = root.get("claudeAiOauth").filter(|v| v.is_object()) else { return Ok(None); };
    let (access, refresh) = (json_str(oauth, &["accessToken"]), json_str(oauth, &["refreshToken"]));
    if access.is_none() && refresh.is_none() { return Ok(None); }
    let expires_at = oauth.get("expiresAt").and_then(Value::as_i64).map(normalize_epoch_secs);
    let plan_type = json_str(oauth, &["subscriptionType"]);
    let scopes = oauth.get("scopes").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "));

    let state = read_json_map(&home.join(".claude.json"));
    let acct = state.get("oauthAccount");
    let email = acct.and_then(|a| json_str(a, &["emailAddress"]));
    let account_id = acct.and_then(|a| json_str(a, &["accountUuid"]));
    let org_id = acct.and_then(|a| json_str(a, &["organizationUuid"]));
    let label = email.clone().or_else(|| account_id.clone()).unwrap_or_else(|| "Claude Code Account".into());
    let fp = compute_fingerprint(SwitchPlatformId::ClaudeCode, &[email.as_deref(), account_id.as_deref(), token_prefix(refresh.as_deref(), 24)]);
    Ok(Some(AccountRecord::new(SwitchPlatformId::ClaudeCode, AccountSource::Local, label, email, account_id.clone(), plan_type, fp, PlatformCredentials {
        access_token: access, refresh_token: refresh, scope: scopes, expires_at, account_id, organization_id: org_id, ..Default::default()
    })))
}

pub(crate) fn apply_account(home: &Path, record: &AccountRecord) -> Result<(), String> {
    let access = require_token(record.credentials.access_token.as_deref(), "Claude Code account is missing access_token")?;
    let expires_ms = record.credentials.expires_at.map(normalize_epoch_ms).unwrap_or_else(|| now_millis() + 3_600_000);
    let scopes: Vec<&str> = record.credentials.scope.as_deref().unwrap_or(CLAUDE_SCOPES).split_whitespace().collect();

    let cred_path = claude_dir(home).join(".credentials.json");
    let mut root = read_json_map(&cred_path);
    let mut oauth_obj = Map::from_iter([
        ("accessToken".into(), json!(access)),
        ("refreshToken".into(), json!(record.credentials.refresh_token.as_deref().unwrap_or_default())),
        ("expiresAt".into(), json!(expires_ms)),
        ("scopes".into(), json!(scopes)),
    ]);
    json_insert_opts(&mut oauth_obj, &[("subscriptionType", record.plan_type.as_deref())]);
    root.insert("claudeAiOauth".into(), Value::Object(oauth_obj));
    let payload = serde_json::to_vec_pretty(&Value::Object(root)).map_err(|e| format!("Failed to serialize Claude Code credentials: {e}"))?;
    write_atomic_secure(&cred_path, &payload)?;

    #[cfg(target_os = "macos")]
    {
        let user = std::env::var("USER").unwrap_or_else(|_| "claude".into());
        let _ = std::process::Command::new("security").args([
            "add-generic-password", "-U", "-a", &user, "-s", "Claude Code-credentials", "-w", &String::from_utf8_lossy(&payload),
        ]).output();
    }

    let state_path = home.join(".claude.json");
    let mut state_root = read_json_map(&state_path);
    let mut oauth_acct = state_root.get("oauthAccount").and_then(Value::as_object).cloned().unwrap_or_default();
    json_insert_opts(&mut oauth_acct, &[
        ("emailAddress", record.email.as_deref()),
        ("accountUuid", record.effective_account_id()),
        ("organizationUuid", record.credentials.organization_id.as_deref()),
    ]);
    if !oauth_acct.is_empty() { state_root.insert("oauthAccount".into(), Value::Object(oauth_acct)); }
    state_root.insert("hasCompletedOnboarding".into(), json!(true));
    write_json_pretty_secure(&state_path, &Value::Object(state_root), "~/.claude.json")
}

pub(crate) async fn refresh_if_needed(record: &mut AccountRecord, force: bool, proxy: Option<&str>) -> Result<bool, String> {
    let scope = record.credentials.scope.as_deref().unwrap_or(CLAUDE_SCOPES).to_string();
    refresh_oauth_token(record, force, proxy, CLAUDE_TOKEN_URL, "Claude Code", false, |rt| {
        RefreshBody::Json(json!({ "grant_type": "refresh_token", "refresh_token": rt, "client_id": CLAUDE_CLIENT_ID, "scope": scope }))
    }).await
}

pub(crate) async fn fetch_quota(record: &AccountRecord, proxy: Option<&str>) -> Result<QuotaSnapshot, String> {
    let token = require_token(record.credentials.access_token.as_deref(), "Missing Claude Code access_token")?;
    let json = send_json(
        http_client(proxy)?.get(CLAUDE_USAGE_URL).bearer_auth(token)
            .header("anthropic-beta", "oauth-2025-04-20").header("Accept", "application/json"),
        "Claude usage API", false,
    ).await?;
    let metrics = [
        ("five_hour", "5h", "5h Session"), ("seven_day", "7d", "7d All Models"),
        ("seven_day_sonnet", "7d_sonnet", "7d Sonnet"), ("seven_day_opus", "7d_opus", "7d Opus"),
    ].into_iter().filter_map(|(f, id, label)| {
        let w = json.get(f).filter(|v| v.is_object())?;
        let reset = w.get("resets_at").and_then(Value::as_str).and_then(parse_rfc3339_secs);
        Some(QuotaMetric::from_used(id, label, w.get("utilization").and_then(Value::as_f64), reset, None))
    }).collect();
    Ok(QuotaSnapshot::ok(record.plan_type.clone(), record.credentials.plan_expires_at, metrics))
}

pub(crate) async fn start_oauth_login(vault_root: PathBuf, proxy: Option<String>) -> Result<OAuthSessionView, String> {
    start_pkce_oauth_flow(PkceOAuthSpec {
        platform: SwitchPlatformId::ClaudeCode, preferred_port: 0, callback_path: "/callback",
        auth_url: CLAUDE_AUTH_URL, token_url: CLAUDE_TOKEN_URL, client_id: CLAUDE_CLIENT_ID,
        scope: CLAUDE_SCOPES, extra_auth_params: &[("code", "true")],
        exchange_as_json: true, label: "Claude",
        build_record: |j| {
            let (access, refresh) = (json_str(j, &["access_token"]), json_str(j, &["refresh_token"]));
            let email = j.get("account").and_then(|a| json_str(a, &["email_address"]));
            let aid = j.get("account").and_then(|a| json_str(a, &["uuid"]));
            let org = j.get("organization").and_then(|o| json_str(o, &["uuid"]));
            let label = email.clone().or_else(|| aid.clone()).unwrap_or_else(|| "Claude Code Account".into());
            let fp = compute_fingerprint(SwitchPlatformId::ClaudeCode, &[email.as_deref(), aid.as_deref(), token_prefix(refresh.as_deref(), 24)]);
            AccountRecord::new(SwitchPlatformId::ClaudeCode, AccountSource::Oauth, label, email, aid.clone(), None, fp, PlatformCredentials {
                access_token: access, refresh_token: refresh, scope: Some(CLAUDE_SCOPES.into()),
                expires_at: j.get("expires_in").and_then(Value::as_i64).map(|s| now_secs() + s),
                account_id: aid, organization_id: org, ..Default::default()
            })
        },
    }, vault_root, proxy).await
}
