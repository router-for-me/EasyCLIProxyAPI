use super::common::{
    http_client, json_str, parse_expiry_timestamp, parse_rfc3339_secs, platform_app_data_dir,
    require_token, send_json, vscdb_get, vscdb_path, vscdb_set,
};
use crate::account_switch::crypto::{os_crypt, read_json_file, read_json_map, write_json_pretty_secure};
use crate::account_switch::oauth_server::{start_device_oauth_flow, DeviceOAuthSpec};
use crate::account_switch::types::{
    compute_fingerprint, token_prefix, AccountRecord, AccountSource, OAuthSessionView,
    PlatformCredentials, QuotaMetric, QuotaSnapshot, SwitchPlatformId,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const GITHUB_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
const GITHUB_DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const GITHUB_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const GITHUB_USER_URL: &str = "https://api.github.com/user";
const COPILOT_USER_URL: &str = "https://api.github.com/copilot_internal/user";
const VSCODE_GITHUB_AUTH_KEY: &str =
    r#"secret://{"extensionId":"vscode.github-authentication","key":"github.auth"}"#;

#[cfg(target_os = "macos")]
const MACOS_VSCODE_KEYCHAIN: &[(&str, Option<&str>)] = &[
    ("Code Safe Storage", Some("Code")), ("Code Safe Storage", Some("Code Key")), ("Code Safe Storage", None),
];
#[cfg(not(target_os = "macos"))]
const MACOS_VSCODE_KEYCHAIN: &[(&str, Option<&str>)] = &[];
const LINUX_VSCODE_APPS: &[&str] = &["code", "Code", "vscode"];

pub(crate) fn vscode_data_root(home: &Path) -> PathBuf { platform_app_data_dir(home, "Code") }

fn copilot_hosts_path(home: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Local"));
    #[cfg(target_os = "linux")]
    let base = super::common::linux_config_dir(home);
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let base = home.join(".config");
    base.join("github-copilot/hosts.json")
}

pub(crate) fn is_installed(home: &Path) -> bool {
    vscdb_path(&vscode_data_root(home)).is_file()
        || copilot_hosts_path(home).is_file()
        || ecpa_core::runtime::agent_bridge::find_agent_executable(ecpa_core::AgentClient::VscodeCopilot, home).is_some()
        || ecpa_core::runtime::agent_bridge::find_agent_executable(ecpa_core::AgentClient::CopilotCli, home).is_some()
}

fn build_copilot_record(
    token: String, login: Option<String>, account_id: Option<String>, email: Option<String>, source: AccountSource,
) -> AccountRecord {
    let label = login.clone().or_else(|| email.clone()).or_else(|| account_id.clone()).unwrap_or_else(|| "GitHub Copilot".into());
    let fp = compute_fingerprint(SwitchPlatformId::GithubCopilot, &[
        login.as_deref(), account_id.as_deref(), email.as_deref(), token_prefix(Some(&token), 20),
    ]);
    AccountRecord::new(SwitchPlatformId::GithubCopilot, source, label, email, account_id.or(login), None, fp, PlatformCredentials {
        access_token: Some(token), ..Default::default()
    })
}

pub(crate) fn read_local_account(home: &Path) -> Result<Option<AccountRecord>, String> {
    let data_root = vscode_data_root(home);
    let db_path = vscdb_path(&data_root);
    if db_path.is_file() {
        let session = Connection::open(&db_path).ok()
            .and_then(|c| vscdb_get(&c, VSCODE_GITHUB_AUTH_KEY))
            .and_then(|raw| os_crypt::decode_buffer_json(&raw))
            .and_then(|enc| os_crypt::decrypt_electron_secret(&data_root, &enc, MACOS_VSCODE_KEYCHAIN, LINUX_VSCODE_APPS).ok())
            .and_then(|plain| serde_json::from_slice::<Value>(&plain).ok());
        if let Some(first) = session.as_ref().and_then(Value::as_array).and_then(|a| a.first()) {
            if let Some(token) = json_str(first, &["accessToken"]) {
                let acct = first.get("account");
                return Ok(Some(build_copilot_record(
                    token, acct.and_then(|a| json_str(a, &["label"])), acct.and_then(|a| json_str(a, &["id"])),
                    None, AccountSource::Local,
                )));
            }
        }
    }
    if let Ok(Some(val)) = read_json_file(&copilot_hosts_path(home), "hosts.json") {
        if let Some(entry) = val.as_object().and_then(|o| o.get("github.com").or_else(|| o.values().next())) {
            if let Some(token) = json_str(entry, &["oauth_token"]) {
                return Ok(Some(build_copilot_record(token, json_str(entry, &["user"]), None, None, AccountSource::Local)));
            }
        }
    }
    Ok(None)
}

pub(crate) fn apply_account(home: &Path, record: &AccountRecord) -> Result<(), String> {
    let token = require_token(
        record.credentials.access_token.as_deref().or(record.credentials.session_token.as_deref()),
        "GitHub Copilot account is missing OAuth access token",
    )?;
    let label = record.account_id.as_deref().unwrap_or(record.label.as_str());
    let hosts_path = copilot_hosts_path(home);
    let mut hosts = read_json_map(&hosts_path);
    hosts.insert("github.com".into(), json!({ "user": label, "oauth_token": token, "githubAppId": GITHUB_CLIENT_ID }));
    write_json_pretty_secure(&hosts_path, &Value::Object(hosts), "hosts.json")?;

    let data_root = vscode_data_root(home);
    let db_path = vscdb_path(&data_root);
    if db_path.is_file() {
        let plain = serde_json::to_vec(&json!([{
            "id": uuid::Uuid::new_v4().to_string(), "accessToken": token,
            "account": { "label": label, "id": record.account_id.as_deref().unwrap_or(label) },
            "scopes": ["read:user", "user:email"]
        }])).map_err(|e| e.to_string())?;
        if let Ok(enc) = os_crypt::encrypt_electron_secret(&data_root, &plain, MACOS_VSCODE_KEYCHAIN, LINUX_VSCODE_APPS, None) {
            let conn = Connection::open(&db_path).map_err(|e| format!("Failed to open VS Code state.vscdb: {e}"))?;
            vscdb_set(&conn, VSCODE_GITHUB_AUTH_KEY, &os_crypt::encode_buffer_json(&enc)?)?;
        }
    }
    Ok(())
}

pub(crate) async fn fetch_quota(record: &AccountRecord, proxy: Option<&str>) -> Result<QuotaSnapshot, String> {
    let token = require_token(record.credentials.access_token.as_deref(), "Missing GitHub Copilot token")?;
    let val = send_json(
        http_client(proxy)?.get(COPILOT_USER_URL)
            .header("Authorization", format!("token {token}"))
            .header("Accept", "application/json").header("Editor-Version", "vscode/1.99.0"),
        "GitHub Copilot API", false,
    ).await?;
    let plan = json_str(&val, &["copilot_plan"]).or_else(|| record.plan_type.clone());
    let reset_at = val.get("quota_reset_date").and_then(Value::as_str).and_then(|s| {
        parse_rfc3339_secs(s).or_else(|| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0).map(|d| d.and_utc().timestamp()))
    });
    let mut metrics = Vec::new();
    if let Some(snaps) = val.get("quota_snapshots").and_then(Value::as_object) {
        for (key, label) in [("premium_interactions", "Premium Requests"), ("chat", "Chat"), ("completions", "Completions")] {
            if let Some(item) = snaps.get(key).filter(|v| v.is_object()) {
                let unlimited = item.get("unlimited").and_then(Value::as_bool).unwrap_or(false);
                let pct = if unlimited { Some(100.0) } else { item.get("percent_remaining").and_then(Value::as_f64) };
                let detail = if unlimited { Some("Unlimited".into()) } else {
                    match (item.get("remaining").and_then(Value::as_i64), item.get("entitlement").and_then(Value::as_i64)) {
                        (Some(r), Some(e)) => Some(format!("{r} / {e}")),
                        _ => None,
                    }
                };
                metrics.push(QuotaMetric::from_remaining(key, label, pct, reset_at, detail));
            }
        }
    }
    let plan_exp = parse_expiry_timestamp(
        val.get("limited_user_reset_date").or_else(|| val.get("plan_expires_at")).or_else(|| val.get("subscription_expires_at")),
    ).or(record.credentials.plan_expires_at);
    Ok(QuotaSnapshot::ok(plan, plan_exp, metrics))
}

pub(crate) async fn start_oauth_login(vault_root: PathBuf, proxy: Option<String>) -> Result<OAuthSessionView, String> {
    start_device_oauth_flow(DeviceOAuthSpec {
        platform: SwitchPlatformId::GithubCopilot, device_code_url: GITHUB_DEVICE_CODE_URL.into(),
        token_url: GITHUB_TOKEN_URL.into(), client_id: GITHUB_CLIENT_ID, scope: Some("read:user user:email"),
        accept_json: true, min_interval_secs: 5, default_expires_in: 900, label: "GitHub",
    }, vault_root, proxy, |client, val| async move {
        let token = require_token(val.get("access_token").and_then(Value::as_str), "Missing GitHub access_token")?.to_string();
        let user = send_json(
            client.get(GITHUB_USER_URL).header("Authorization", format!("token {token}")).header("Accept", "application/json"),
            "GitHub user", false,
        ).await.ok();
        let (login, aid, email) = user.as_ref().map_or((None, None, None), |u| (
            json_str(u, &["login"]), u.get("id").and_then(Value::as_i64).map(|id| id.to_string()), json_str(u, &["email"]),
        ));
        Ok(build_copilot_record(token, login, aid, email, AccountSource::Oauth))
    }).await
}
