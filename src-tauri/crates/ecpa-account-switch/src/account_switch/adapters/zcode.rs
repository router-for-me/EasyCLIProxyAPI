use super::common::{json_str, require_token};
use crate::account_switch::crypto::{
    aes256_gcm_decrypt, aes256_gcm_encrypt, read_json_file, read_json_map, write_json_pretty_secure,
};
use crate::account_switch::types::{
    compute_fingerprint, token_prefix, AccountRecord, AccountSource, PlatformCredentials,
    SwitchPlatformId,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const ZCODE_KEYRING_SERVICE: &str = "ZCode Credential Encryption";
const ZCODE_KEYRING_USER: &str = "zcode-master-key";
const ENC_V2_PREFIX: &str = "enc:v2:";
const ENC_V1_PREFIX: &str = "enc:v1:";

pub(crate) fn zcode_dir(home: &Path) -> PathBuf {
    ecpa_core::runtime::agent_bridge::agent_config_paths(ecpa_core::AgentClient::ZCode, home)
        .into_iter().next().and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| home.join(".zcode/v2"))
}

pub(crate) fn is_installed(home: &Path) -> bool {
    zcode_dir(home).is_dir() || ecpa_core::runtime::agent_bridge::find_zcode_desktop_executable(home).is_some()
}

fn load_zcode_keyring_key() -> Option<[u8; 32]> {
    let secret = keyring::Entry::new(ZCODE_KEYRING_SERVICE, ZCODE_KEYRING_USER).ok()?.get_password().ok()?;
    let trimmed = secret.trim();
    let decoded = BASE64.decode(trimmed).ok().or_else(|| {
        (trimmed.len() % 2 == 0).then(|| {
            trimmed.as_bytes().chunks_exact(2)
                .map(|c| std::str::from_utf8(c).ok().and_then(|s| u8::from_str_radix(s, 16).ok()))
                .collect::<Option<Vec<u8>>>()
        }).flatten()
    })?;
    decoded.try_into().ok()
}

pub(crate) fn decrypt_zcode_value(value: &str, key: Option<&[u8; 32]>) -> String {
    let (Some(b64), Some(key)) = (value.strip_prefix(ENC_V2_PREFIX).or_else(|| value.strip_prefix(ENC_V1_PREFIX)), key) else {
        return value.to_string();
    };
    BASE64.decode(b64.trim()).ok()
        .and_then(|raw| aes256_gcm_decrypt(key, &raw, None).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| value.to_string())
}

pub(crate) fn encrypt_zcode_value(plaintext: &str, key: Option<&[u8; 32]>) -> Result<String, String> {
    let Some(key) = key else { return Ok(plaintext.to_string()); };
    Ok(format!("{ENC_V2_PREFIX}{}", BASE64.encode(aes256_gcm_encrypt(key, plaintext.as_bytes(), None)?)))
}

pub(crate) fn read_local_account(home: &Path) -> Result<Option<AccountRecord>, String> {
    let Some(root) = read_json_file(&zcode_dir(home).join("credentials.json"), "ZCode credentials.json")? else { return Ok(None); };
    let Some(obj) = root.as_object() else { return Ok(None); };
    let key = load_zcode_keyring_key();
    let get_dec = |k: &str| obj.get(k)?.as_str().map(|v| decrypt_zcode_value(v, key.as_ref())).filter(|s| !s.trim().is_empty());
    let provider = get_dec("oauth:active_provider").unwrap_or_else(|| "zai".into());
    let access = get_dec(&format!("oauth:{provider}:access_token")).or_else(|| get_dec("zcodejwttoken"));
    let refresh = get_dec(&format!("oauth:{provider}:refresh_token"));
    if access.is_none() && refresh.is_none() { return Ok(None); }
    let user_info = get_dec(&format!("oauth:{provider}:user_info")).and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let email = user_info.as_ref().and_then(|u| json_str(u, &["email"]));
    let aid = user_info.as_ref().and_then(|u| {
        u.get("id").or_else(|| u.get("userId"))
            .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
    });
    let label = email.clone().or_else(|| aid.clone()).unwrap_or_else(|| format!("ZCode ({provider})"));
    let fp = compute_fingerprint(SwitchPlatformId::Zcode, &[
        Some(provider.as_str()), email.as_deref(), aid.as_deref(), token_prefix(refresh.as_deref().or(access.as_deref()), 20),
    ]);
    Ok(Some(AccountRecord::new(SwitchPlatformId::Zcode, AccountSource::Local, label, email, aid.clone(), Some(provider.clone()), fp, PlatformCredentials {
        access_token: access, refresh_token: refresh, account_id: aid, provider_region: Some(provider), ..Default::default()
    })))
}

pub(crate) fn apply_account(home: &Path, record: &AccountRecord) -> Result<(), String> {
    let access = require_token(record.credentials.access_token.as_deref(), "ZCode account is missing access_token")?;
    let provider = record.credentials.provider_region.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("zai");
    let dir = zcode_dir(home);
    let path = dir.join("credentials.json");
    let mut root = read_json_map(&path);
    let key = load_zcode_keyring_key();
    let enc_key = root.values().filter_map(Value::as_str)
        .any(|v| v.starts_with(ENC_V2_PREFIX) || v.starts_with(ENC_V1_PREFIX))
        .then_some(key.as_ref()).flatten();

    root.insert("oauth:active_provider".into(), json!(provider));
    root.insert(format!("oauth:{provider}:access_token"), json!(encrypt_zcode_value(access, enc_key)?));
    if let Some(refresh) = record.credentials.refresh_token.as_deref() {
        root.insert(format!("oauth:{provider}:refresh_token"), json!(encrypt_zcode_value(refresh, enc_key)?));
    }
    let user_info = json!({ "email": record.email, "id": record.account_id }).to_string();
    root.insert(format!("oauth:{provider}:user_info"), json!(encrypt_zcode_value(&user_info, enc_key)?));
    root.insert("zcodejwttoken".into(), json!(encrypt_zcode_value(access, enc_key)?));
    write_json_pretty_secure(&path, &Value::Object(root), "ZCode credentials.json")?;

    let setting_path = dir.join("setting.json");
    if setting_path.is_file() {
        let mut setting = read_json_map(&setting_path);
        if !setting.is_empty() {
            setting.insert("authMode".into(), json!("oauth"));
            setting.insert("oauthProvider".into(), json!(provider));
            let _ = write_json_pretty_secure(&setting_path, &Value::Object(setting), "ZCode setting.json");
        }
    }
    Ok(())
}
