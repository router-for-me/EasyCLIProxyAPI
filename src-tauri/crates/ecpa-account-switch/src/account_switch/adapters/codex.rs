use super::common::{
    extract_openai_jwt_claims, http_client, json_insert_opts, json_str, parse_expiry_timestamp,
    refresh_oauth_token, require_token, send_json, RefreshBody,
};
use crate::account_switch::crypto::{read_json_map, write_atomic_secure};
use crate::account_switch::oauth_server::{start_pkce_oauth_flow, PkceOAuthSpec};
use crate::account_switch::types::{
    compute_fingerprint, now_secs, token_prefix, AccountRecord, AccountSource, OAuthSessionView,
    PlatformCredentials, QuotaMetric, QuotaSnapshot, SwitchPlatformId,
};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CODEX_AUTH_URL: &str = "https://auth.openai.com/oauth/authorize";
const CODEX_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const CODEX_CALLBACK_PORT: u16 = 1455;

pub(crate) fn codex_dir(home: &Path) -> PathBuf {
    ecpa_core::runtime::agent_bridge::codex_configuration_directory(home)
}

pub(crate) fn is_installed(home: &Path) -> bool {
    codex_dir(home).is_dir()
        || ecpa_core::runtime::agent_bridge::find_agent_executable(ecpa_core::AgentClient::Codex, home).is_some()
        || ecpa_core::runtime::agent_bridge::find_codex_desktop_executable(home).is_some()
}

fn build_codex_record(
    access: Option<String>, refresh: Option<String>, id_token: Option<String>,
    explicit_aid: Option<String>, explicit_exp: Option<i64>, source: AccountSource, fallback_label: &str,
) -> AccountRecord {
    let claims = extract_openai_jwt_claims(id_token.as_deref(), access.as_deref());
    let aid = explicit_aid.or(claims.account_id);
    let label = claims.email.clone().or_else(|| aid.clone()).unwrap_or_else(|| fallback_label.into());
    let fp = compute_fingerprint(SwitchPlatformId::Codex, &[claims.email.as_deref(), aid.as_deref(), token_prefix(refresh.as_deref(), 24)]);
    AccountRecord::new(SwitchPlatformId::Codex, source, label, claims.email, aid.clone(), claims.plan_type, fp, PlatformCredentials {
        access_token: access, refresh_token: refresh, id_token,
        expires_at: explicit_exp.or(claims.expires_at), plan_expires_at: claims.plan_expires_at,
        account_id: aid, ..Default::default()
    })
}

pub(crate) fn read_local_account(home: &Path) -> Result<Option<AccountRecord>, String> {
    let dir = codex_dir(home);
    let auth_path = dir.join("auth.json");
    let raw = if auth_path.is_file() {
        fs::read_to_string(&auth_path).map_err(|e| format!("Failed to read Codex auth.json: {e}"))?
    } else {
        #[cfg(target_os = "windows")]
        if let Some(dec) = read_windows_codex_secret_store(&dir) { dec } else { return Ok(None); }
        #[cfg(not(target_os = "windows"))]
        return Ok(None);
    };
    let root: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid Codex auth.json: {e}"))?;
    let Some(tokens) = root.get("tokens").filter(|v| v.is_object()) else { return Ok(None); };
    let (access, refresh) = (json_str(tokens, &["access_token"]), json_str(tokens, &["refresh_token"]));
    if access.is_none() && refresh.is_none() { return Ok(None); }
    Ok(Some(build_codex_record(
        access, refresh, json_str(tokens, &["id_token"]), json_str(tokens, &["account_id"]),
        None, AccountSource::Local, "Codex Local Account",
    )))
}

pub(crate) fn write_codex_auth_json(dir: &Path, record: &AccountRecord, require_access: bool) -> Result<Vec<u8>, String> {
    if require_access {
        require_token(record.credentials.access_token.as_deref(), "Codex account is missing access_token")?;
    }
    let auth_path = dir.join("auth.json");
    let mut root = read_json_map(&auth_path);
    let mut tokens = Map::new();
    json_insert_opts(&mut tokens, &[
        ("id_token", record.credentials.id_token.as_deref()),
        ("access_token", record.credentials.access_token.as_deref()),
        ("refresh_token", record.credentials.refresh_token.as_deref()),
        ("account_id", record.effective_account_id()),
    ]);
    root.remove("OPENAI_API_KEY");
    root.insert("auth_mode".into(), json!("chatgpt"));
    root.insert("tokens".into(), Value::Object(tokens));
    root.insert("last_refresh".into(), json!(chrono::Utc::now().to_rfc3339()));
    let bytes = serde_json::to_vec_pretty(&Value::Object(root)).map_err(|e| format!("Failed to serialize Codex auth.json: {e}"))?;
    write_atomic_secure(&auth_path, &bytes)?;
    Ok(bytes)
}

pub(crate) fn apply_account_to_dir(dir: &Path, record: &AccountRecord) -> Result<(), String> {
    let bytes = write_codex_auth_json(dir, record, true)?;
    #[cfg(target_os = "windows")]
    let _ = sync_windows_codex_secret_store(dir, &bytes);
    #[cfg(not(target_os = "windows"))]
    let _ = bytes;
    Ok(())
}

pub(crate) fn apply_account(home: &Path, record: &AccountRecord) -> Result<(), String> {
    apply_account_to_dir(&codex_dir(home), record)
}

#[cfg(target_os = "windows")]
fn codex_dir_hash_prefix(dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    Sha256::digest(canonical.to_string_lossy().as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

#[cfg(target_os = "windows")]
fn read_windows_codex_secret_store(dir: &Path) -> Option<String> {
    let hash = codex_dir_hash_prefix(dir);
    if let Ok(s) = keyring::Entry::new("Codex Auth", &format!("cli|{hash}")).and_then(|e| e.get_password()) {
        if s.trim().starts_with('{') { return Some(s); }
    }
    let age_path = dir.join("secrets/codex_auth.age");
    if !age_path.is_file() { return None; }
    let key_str = keyring::Entry::new("codex", &format!("secrets|{hash}")).ok()?.get_password().ok()?;
    let identity = key_str.trim().parse::<age::x25519::Identity>().ok()?;
    let ciphertext = fs::read(&age_path).ok()?;
    let mut reader = age::Decryptor::new(&ciphertext[..]).ok()?.decrypt(std::iter::once(&identity as &dyn age::Identity)).ok()?;
    let mut plaintext = String::new();
    std::io::Read::read_to_string(&mut reader, &mut plaintext).ok()?;
    Some(plaintext)
}

#[cfg(target_os = "windows")]
fn sync_windows_codex_secret_store(dir: &Path, auth_json_bytes: &[u8]) -> Result<(), String> {
    let hash = codex_dir_hash_prefix(dir);
    if let Ok(entry) = keyring::Entry::new("Codex Auth", &format!("cli|{hash}")) {
        if entry.get_password().is_ok() { let _ = entry.set_password(&String::from_utf8_lossy(auth_json_bytes)); }
    }
    let age_path = dir.join("secrets/codex_auth.age");
    if let Some(identity) = age_path.is_file().then(|| {
        keyring::Entry::new("codex", &format!("secrets|{hash}")).ok()?.get_password().ok()?.trim().parse::<age::x25519::Identity>().ok()
    }).flatten() {
        let recipient = identity.to_public();
        let recipients: [&dyn age::Recipient; 1] = [&recipient];
        if let Ok(enc) = age::Encryptor::with_recipients(recipients.into_iter()) {
            let mut out = Vec::new();
            if let Ok(mut w) = enc.wrap_output(&mut out) {
                use std::io::Write;
                if w.write_all(auth_json_bytes).is_ok() && w.finish().is_ok() { let _ = write_atomic_secure(&age_path, &out); }
            }
        }
    }
    Ok(())
}

pub(crate) async fn refresh_if_needed(record: &mut AccountRecord, force: bool, proxy: Option<&str>) -> Result<bool, String> {
    refresh_oauth_token(record, force, proxy, CODEX_TOKEN_URL, "Codex", true, |rt| {
        RefreshBody::Form(vec![
            ("grant_type", "refresh_token".into()), ("client_id", CODEX_CLIENT_ID.into()),
            ("refresh_token", rt.into()), ("scope", "openid profile email".into()),
        ])
    }).await
}

pub(crate) async fn fetch_quota(record: &AccountRecord, proxy: Option<&str>) -> Result<QuotaSnapshot, String> {
    let token = require_token(record.credentials.access_token.as_deref(), "Missing Codex access_token")?;
    let mut req = http_client(proxy)?.get(CODEX_USAGE_URL).bearer_auth(token).header("Accept", "application/json");
    if let Some(aid) = record.effective_account_id() { req = req.header("ChatGPT-Account-Id", aid); }
    let json = send_json(req, "Codex quota API", false).await?;
    let plan = json_str(&json, &["plan_type"]).or_else(|| record.plan_type.clone());
    let mut metrics = Vec::new();
    let push_win = |m: &mut Vec<QuotaMetric>, w: &Value, id: &str, label: &str| {
        if w.is_object() {
            m.push(QuotaMetric::from_used(id, label, w.get("used_percent").and_then(Value::as_f64), w.get("reset_at").and_then(Value::as_i64), None));
        }
    };
    if let Some(rl) = json.get("rate_limit") {
        for (k, id, label) in [("primary_window", "5h", "5h Window"), ("secondary_window", "weekly", "Weekly Window")] {
            if let Some(w) = rl.get(k) { push_win(&mut metrics, w, id, label); }
        }
    }
    if let Some(cr) = json.get("code_review_rate_limit").and_then(|v| v.get("primary_window")) {
        push_win(&mut metrics, cr, "code_review", "Code Review");
    }
    let plan_exp = parse_expiry_timestamp(
        json.get("subscription_active_until").or_else(|| json.get("plan_expires_at")).or_else(|| json.get("active_until")),
    ).or(record.credentials.plan_expires_at);
    Ok(QuotaSnapshot::ok(plan, plan_exp, metrics))
}

pub(crate) async fn start_oauth_login(vault_root: PathBuf, proxy: Option<String>) -> Result<OAuthSessionView, String> {
    start_pkce_oauth_flow(PkceOAuthSpec {
        platform: SwitchPlatformId::Codex, preferred_port: CODEX_CALLBACK_PORT, callback_path: "/auth/callback",
        auth_url: CODEX_AUTH_URL, token_url: CODEX_TOKEN_URL, client_id: CODEX_CLIENT_ID,
        scope: "openid profile email offline_access",
        extra_auth_params: &[("id_token_add_organizations", "true"), ("codex_cli_simplified_flow", "true")],
        exchange_as_json: false, label: "Codex",
        build_record: |j| build_codex_record(
            json_str(j, &["access_token"]), json_str(j, &["refresh_token"]), json_str(j, &["id_token"]),
            None, j.get("expires_in").and_then(Value::as_i64).map(|s| now_secs() + s),
            AccountSource::Oauth, "Codex Account",
        ),
    }, vault_root, proxy).await
}
