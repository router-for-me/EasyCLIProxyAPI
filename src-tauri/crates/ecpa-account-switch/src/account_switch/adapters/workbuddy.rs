use super::common::{json_insert_opts, json_nested_str, platform_app_data_dir};
use crate::account_switch::crypto::{read_json_file, read_json_map, write_json_pretty_secure};
use crate::account_switch::types::{
    compute_fingerprint, token_prefix, AccountRecord, AccountSource, PlatformCredentials,
    SwitchPlatformId,
};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(crate) fn info_file_path(platform: SwitchPlatformId, home: &Path) -> PathBuf {
    let (folder, file) = if platform == SwitchPlatformId::WorkbuddyAi {
        ("WorkBuddy AI", "workbuddy-desktop-ai.info")
    } else {
        ("WorkBuddy", "workbuddy-desktop.info")
    };
    let candidate = platform_app_data_dir(home, folder).join(file);
    if candidate.is_file() { candidate } else { home.join(".workbuddy-ai").join(file) }
}

pub(crate) fn is_installed(platform: SwitchPlatformId, home: &Path) -> bool {
    info_file_path(platform, home).is_file()
        || ecpa_core::runtime::agent_bridge::find_workbuddy_desktop_executable(home).is_some()
}

#[cfg(test)]
pub(crate) fn decrypt_wb_field(key: &[u8; 32], encoded: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    let raw = B64.decode(encoded.trim()).map_err(|e| format!("Invalid WorkBuddy field base64: {e}"))?;
    String::from_utf8(crate::account_switch::crypto::aes256_gcm_decrypt(key, &raw, Some(b"WB-AAD"))?).map_err(|e| e.to_string())
}

#[cfg(test)]
pub(crate) fn encrypt_wb_field(key: &[u8; 32], plaintext: &str) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    Ok(B64.encode(crate::account_switch::crypto::aes256_gcm_encrypt(key, plaintext.as_bytes(), Some(b"WB-AAD"))?))
}

pub(crate) fn read_local_account(platform: SwitchPlatformId, home: &Path) -> Result<Option<AccountRecord>, String> {
    let Some(root) = read_json_file(&info_file_path(platform, home), "WorkBuddy info")? else { return Ok(None); };
    let token = json_nested_str(&root, &["auth"], &["accessToken", "token"]);
    let refresh = json_nested_str(&root, &["auth"], &["refreshToken"]);
    if token.is_none() && refresh.is_none() { return Ok(None); }
    let email = json_nested_str(&root, &["user"], &["email"]);
    let uid = json_nested_str(&root, &["user"], &["uid", "userId"]);
    let label = json_nested_str(&root, &["user"], &["nickname"])
        .or_else(|| email.clone()).or_else(|| uid.clone()).unwrap_or_else(|| platform.display_name().into());
    let fp = compute_fingerprint(platform, &[email.as_deref(), uid.as_deref(), token_prefix(refresh.as_deref().or(token.as_deref()), 20)]);
    Ok(Some(AccountRecord::new(platform, AccountSource::Local, label, email, uid.clone(), None, fp, PlatformCredentials {
        access_token: token, refresh_token: refresh, account_id: uid,
        extra: HashMap::from([("rawInfo".into(), root)]), ..Default::default()
    })))
}

pub(crate) fn apply_account(platform: SwitchPlatformId, home: &Path, record: &AccountRecord) -> Result<(), String> {
    let path = info_file_path(platform, home);
    let mut root = record.credentials.extra.get("rawInfo").and_then(Value::as_object).cloned()
        .unwrap_or_else(|| read_json_map(&path));
    json_insert_opts(&mut root, &[
        ("accessToken", record.credentials.access_token.as_deref()),
        ("refreshToken", record.credentials.refresh_token.as_deref()),
        ("uid", record.effective_account_id()),
        ("email", record.email.as_deref()),
    ]);
    root.remove("loggedOut");
    root.remove("logoutAt");
    write_json_pretty_secure(&path, &Value::Object(root), "WorkBuddy info file")
}
