use super::common::platform_app_data_dir;
use crate::account_switch::crypto::{read_json_map, write_json_pretty_secure};
use crate::account_switch::types::{
    compute_fingerprint, AccountRecord, AccountSource, PlatformCredentials, SwitchPlatformId,
};
use crate::account_switch::vault::AccountVault;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

const SNAPSHOT_ITEMS: &[&str] = &["Cookies", "Cookies-journal", "Local Storage", "IndexedDB", "Session Storage", "Network"];
const CONFIG_AUTH_KEYS: &[&str] = &["oauth:tokenCache", "oauth:tokenCacheV2", "lastKnownAccountUuid"];

pub(crate) fn claude_desktop_dir(home: &Path) -> PathBuf { platform_app_data_dir(home, "Claude") }

pub(crate) fn is_installed(home: &Path) -> bool {
    claude_desktop_dir(home).is_dir()
        || ecpa_core::runtime::agent_bridge::find_agent_executable(ecpa_core::AgentClient::ClaudeDesktop, home).is_some()
}

fn is_login_config_key(key: &str) -> bool {
    CONFIG_AUTH_KEYS.contains(&key) || key.starts_with("coworkTrustedDeviceToken")
}

fn copy_entry_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    if src.is_file() {
        if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(|e| e.to_string())?; }
        fs::copy(src, dst).map_err(|e| format!("Failed to copy {} -> {}: {e}", src.display(), dst.display()))?;
    } else if src.is_dir() {
        fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for entry in fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_entry_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn remove_entry(path: &Path) -> Result<(), String> {
    if path.is_file() { fs::remove_file(path).map_err(|e| e.to_string())?; }
    else if path.is_dir() { fs::remove_dir_all(path).map_err(|e| e.to_string())?; }
    Ok(())
}

fn extract_login_config(config_path: &Path) -> Map<String, Value> {
    read_json_map(config_path).into_iter().filter(|(k, _)| is_login_config_key(k)).collect()
}

pub(crate) fn read_local_preview(home: &Path) -> Result<Option<AccountRecord>, String> {
    let dir = claude_desktop_dir(home);
    if !dir.is_dir() { return Ok(None); }
    let config_auth = extract_login_config(&dir.join("config.json"));
    if config_auth.is_empty() && !SNAPSHOT_ITEMS.iter().any(|n| dir.join(n).exists()) { return Ok(None); }
    let uuid = config_auth.get("lastKnownAccountUuid").and_then(Value::as_str).map(str::to_string);
    let label = uuid.as_deref()
        .map(|id| format!("Claude Desktop ({})", &id[..id.len().min(8)]))
        .unwrap_or_else(|| "Claude Desktop Local Session".into());
    let fp = compute_fingerprint(SwitchPlatformId::ClaudeDesktop, &[uuid.as_deref(), Some("local-snapshot")]);
    Ok(Some(AccountRecord::new(SwitchPlatformId::ClaudeDesktop, AccountSource::Local, label, None, uuid.clone(), Some("Desktop Snapshot".into()), fp, PlatformCredentials {
        account_id: uuid, ..Default::default()
    })))
}

pub(crate) fn capture_local_snapshot(home: &Path, vault: &AccountVault) -> Result<AccountRecord, String> {
    let source_dir = claude_desktop_dir(home);
    if !source_dir.is_dir() {
        return Err(format!("Claude Desktop profile directory not found: {}", source_dir.display()));
    }
    let mut record = read_local_preview(home)?.ok_or("No active Claude Desktop login session found to capture")?;
    let snapshot_id = record.id.clone();
    let snap_dir = vault.snapshots_dir(SwitchPlatformId::ClaudeDesktop, &snapshot_id)?;
    if snap_dir.exists() { let _ = fs::remove_dir_all(&snap_dir); }
    fs::create_dir_all(&snap_dir).map_err(|e| format!("Failed to create snapshot directory: {e}"))?;
    for item in SNAPSHOT_ITEMS {
        let src = source_dir.join(item);
        if src.exists() { copy_entry_recursive(&src, &snap_dir.join(item))?; }
    }
    write_json_pretty_secure(&snap_dir.join("login_config.json"), &Value::Object(extract_login_config(&source_dir.join("config.json"))), "Claude Desktop login keys")?;
    record.credentials.snapshot_id = Some(snapshot_id);
    Ok(record)
}

pub(crate) fn apply_snapshot_to_dir(target_dir: &Path, snap_dir: &Path) -> Result<(), String> {
    if !snap_dir.is_dir() { return Err(format!("Claude Desktop snapshot directory is missing: {}", snap_dir.display())); }
    fs::create_dir_all(target_dir).map_err(|e| format!("Failed to ensure Claude Desktop profile dir: {e}"))?;
    let backup_dir = target_dir.join(format!(".ecpa-rollback-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&backup_dir).map_err(|e| format!("Failed to create rollback backup dir: {e}"))?;

    for item in SNAPSHOT_ITEMS.iter().copied().chain(std::iter::once("config.json")) {
        let live = target_dir.join(item);
        if live.exists() { copy_entry_recursive(&live, &backup_dir.join(item))?; }
    }
    let live_config = target_dir.join("config.json");
    let res: Result<(), String> = (|| {
        for item in SNAPSHOT_ITEMS {
            let live = target_dir.join(item);
            if live.exists() { remove_entry(&live)?; }
            let src = snap_dir.join(item);
            if src.exists() { copy_entry_recursive(&src, &live)?; }
        }
        let mut live_root = read_json_map(&live_config);
        live_root.retain(|k, _| !is_login_config_key(k));
        live_root.extend(read_json_map(&snap_dir.join("login_config.json")));
        write_json_pretty_secure(&live_config, &Value::Object(live_root), "Claude Desktop config.json")
    })();

    if let Err(err) = res {
        for item in SNAPSHOT_ITEMS.iter().copied().chain(std::iter::once("config.json")) {
            let live = target_dir.join(item);
            let _ = remove_entry(&live);
            let bkp = backup_dir.join(item);
            if bkp.exists() { let _ = copy_entry_recursive(&bkp, &live); }
        }
        let _ = fs::remove_dir_all(&backup_dir);
        return Err(format!("Claude Desktop switch failed and was rolled back: {err}"));
    }
    let _ = fs::remove_dir_all(&backup_dir);
    Ok(())
}

pub(crate) fn apply_account(home: &Path, vault: &AccountVault, record: &AccountRecord) -> Result<(), String> {
    let snap_id = record.credentials.snapshot_id.as_deref().unwrap_or(record.id.as_str());
    let snap_dir = vault.snapshots_dir(SwitchPlatformId::ClaudeDesktop, snap_id)?;
    apply_snapshot_to_dir(&claude_desktop_dir(home), &snap_dir)
}
