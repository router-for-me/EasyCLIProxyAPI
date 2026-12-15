use super::adapters::codex::write_codex_auth_json;
use super::adapters::common::{json_insert_opts, require_token};
use super::crypto::{read_json_map, write_atomic_secure, write_json_pretty_secure};
use super::types::{
    normalize_epoch_ms, AccountRecord, SwitchPlatformId, SyncTargetInfo, SyncTargetResult,
};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn target_info(id: &str, label: &str, installed: bool, path: Option<PathBuf>) -> SyncTargetInfo {
    SyncTargetInfo {
        id: id.into(), label: label.into(), installed,
        target_path: path.map(|p| p.to_string_lossy().into_owned()),
    }
}

pub(crate) mod opencode {
    use super::*;
    pub(crate) fn auth_path(home: &Path) -> PathBuf {
        std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share")).join("opencode/auth.json")
    }
    pub(crate) fn inspect(home: &Path) -> SyncTargetInfo {
        let p = auth_path(home);
        let ok = p.is_file() || p.parent().is_some_and(Path::is_dir) || home.join(".config/opencode").is_dir();
        target_info("opencode", "OpenCode", ok, Some(p))
    }
    pub(crate) fn sync_account(rec: &AccountRecord, home: &Path) -> Result<String, String> {
        sync_account_to_path(rec, &auth_path(home))
    }
    pub(crate) fn sync_account_to_path(rec: &AccountRecord, path: &Path) -> Result<String, String> {
        let mut root = read_json_map(path);
        let (key, entry) = match rec.platform {
            SwitchPlatformId::Codex => {
                let access = require_token(rec.credentials.access_token.as_deref(), "Codex account is missing access_token for OpenCode sync")?;
                let mut obj = Map::from_iter([
                    ("type".into(), json!("oauth")), ("access".into(), json!(access)),
                    ("refresh".into(), json!(rec.credentials.refresh_token.as_deref().unwrap_or_default())),
                    ("expires".into(), json!(rec.credentials.expires_at.map(normalize_epoch_ms).unwrap_or(0))),
                ]);
                json_insert_opts(&mut obj, &[("accountId", rec.effective_account_id())]);
                ("openai", Value::Object(obj))
            }
            SwitchPlatformId::Grok => {
                let tok = require_token(rec.credentials.access_token.as_deref().or(rec.credentials.api_key.as_deref()), "Grok account is missing token for OpenCode sync")?;
                let mut obj = Map::from_iter([("type".into(), json!("oauth")), ("access".into(), json!(tok))]);
                json_insert_opts(&mut obj, &[("refresh", rec.credentials.refresh_token.as_deref())]);
                if let Some(exp) = rec.credentials.expires_at { obj.insert("expires".into(), json!(normalize_epoch_ms(exp))); }
                ("xai", Value::Object(obj))
            }
            SwitchPlatformId::GithubCopilot => {
                let tok = require_token(rec.credentials.access_token.as_deref().or(rec.credentials.session_token.as_deref()), "GitHub Copilot account is missing OAuth token for OpenCode sync")?;
                ("github-copilot", json!({ "type": "oauth", "refresh": tok, "access": tok, "expires": 0 }))
            }
            other => return Err(format!("OpenCode sync is not supported for {}", other.display_name())),
        };
        root.insert(key.into(), entry);
        write_json_pretty_secure(path, &Value::Object(root), "OpenCode auth.json")?;
        Ok(format!("Synced `{key}` to {}", path.display()))
    }
}

pub(crate) mod openclaw {
    use super::*;
    pub(crate) fn profiles_path(home: &Path) -> PathBuf {
        home.join(".openclaw/agents/main/agent/auth-profiles.json")
    }
    pub(crate) fn inspect(home: &Path) -> SyncTargetInfo {
        let p = profiles_path(home);
        target_info("openclaw", "OpenClaw", p.is_file() || home.join(".openclaw").is_dir(), Some(p))
    }
    pub(crate) fn sync_account(rec: &AccountRecord, home: &Path) -> Result<String, String> {
        sync_account_to_path(rec, &profiles_path(home))
    }
    pub(crate) fn sync_account_to_path(rec: &AccountRecord, path: &Path) -> Result<String, String> {
        if rec.platform != SwitchPlatformId::Codex { return Err("OpenClaw sync only supports Codex accounts".into()); }
        let access = require_token(rec.credentials.access_token.as_deref(), "Codex account is missing access_token for OpenClaw sync")?;
        let mut root = read_json_map(path);
        root.entry("version").or_insert_with(|| json!(1));
        let profiles = root.entry("profiles").or_insert_with(|| json!({})).as_object_mut()
            .ok_or("OpenClaw auth-profiles.json `profiles` must be an object")?;
        let mut entry = Map::from_iter([
            ("type".into(), json!("oauth")), ("provider".into(), json!("openai-codex")),
            ("access".into(), json!(access)),
            ("refresh".into(), json!(rec.credentials.refresh_token.as_deref().unwrap_or_default())),
            ("expires".into(), json!(rec.credentials.expires_at.map(normalize_epoch_ms).unwrap_or(0))),
        ]);
        json_insert_opts(&mut entry, &[("accountId", rec.effective_account_id())]);
        profiles.insert("openai-codex:default".into(), Value::Object(entry));
        if let Some(obj) = root.entry("lastGood").or_insert_with(|| json!({})).as_object_mut() {
            obj.insert("openai-codex".into(), json!("openai-codex:default"));
        }
        write_json_pretty_secure(path, &Value::Object(root), "OpenClaw auth-profiles.json")?;
        Ok(format!("Synced openai-codex:default to {}", path.display()))
    }
}

pub(crate) mod hermes {
    use super::*;
    pub(crate) fn auth_path(home: &Path) -> PathBuf {
        std::env::var_os("HERMES_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
            .unwrap_or_else(|| home.join(".hermes")).join("auth.json")
    }
    pub(crate) fn inspect(home: &Path) -> SyncTargetInfo {
        let p = auth_path(home);
        target_info("hermes", "Hermes Agent", p.is_file() || p.parent().is_some_and(Path::is_dir), Some(p))
    }
    pub(crate) fn sync_account(rec: &AccountRecord, home: &Path) -> Result<String, String> {
        sync_account_to_path(rec, &auth_path(home))
    }
    pub(crate) fn sync_account_to_path(rec: &AccountRecord, path: &Path) -> Result<String, String> {
        if rec.platform != SwitchPlatformId::Codex { return Err("Hermes Agent sync only supports Codex accounts".into()); }
        let access = require_token(rec.credentials.access_token.as_deref(), "Codex account is missing access_token for Hermes sync")?;
        let now_iso = chrono::Utc::now().to_rfc3339();
        let mut root = read_json_map(path);
        root.entry("version").or_insert_with(|| json!(1));
        root.insert("active_provider".into(), json!("openai-codex"));
        let mut tokens = Map::from_iter([
            ("access_token".into(), json!(access)),
            ("refresh_token".into(), json!(rec.credentials.refresh_token.as_deref().unwrap_or_default())),
        ]);
        json_insert_opts(&mut tokens, &[("id_token", rec.credentials.id_token.as_deref()), ("account_id", rec.effective_account_id())]);
        let providers = root.entry("providers").or_insert_with(|| json!({})).as_object_mut()
            .ok_or("Hermes auth.json `providers` must be an object")?;
        providers.insert("openai-codex".into(), json!({
            "tokens": Value::Object(tokens), "last_refresh": now_iso, "auth_mode": "chatgpt", "source": "easycliproxyapi"
        }));
        if let Some(pool) = root.get_mut("credential_pool").and_then(Value::as_object_mut)
            .and_then(|p| p.get_mut("openai-codex")).and_then(Value::as_object_mut)
        {
            pool.insert("active_id".into(), json!(rec.id));
            pool.insert("updated_at".into(), json!(now_iso));
        }
        write_json_pretty_secure(path, &Value::Object(root), "Hermes auth.json")?;
        Ok(format!("Synced openai-codex to {}", path.display()))
    }
}

pub(crate) mod wsl {
    use super::*;
    #[cfg(target_os = "windows")]
    fn discover_wsl_codex_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for share in [r"\\wsl.localhost", r"\\wsl$"] {
            for distro in fs::read_dir(share).into_iter().flatten().flatten() {
                let root = distro.path();
                for user in fs::read_dir(root.join("home")).into_iter().flatten().flatten() {
                    let d = user.path().join(".codex");
                    if d.is_dir() && !dirs.contains(&d) { dirs.push(d); }
                }
                let rc = root.join("root/.codex");
                if rc.is_dir() && !dirs.contains(&rc) { dirs.push(rc); }
            }
        }
        dirs
    }
    #[cfg(not(target_os = "windows"))]
    fn discover_wsl_codex_dirs() -> Vec<PathBuf> { Vec::new() }

    pub(crate) fn inspect() -> SyncTargetInfo {
        let dirs = discover_wsl_codex_dirs();
        target_info("wsl", "WSL Codex", !dirs.is_empty(), dirs.into_iter().next())
    }
    pub(crate) fn sync_codex_account(rec: &AccountRecord) -> Result<String, String> {
        if rec.platform != SwitchPlatformId::Codex { return Err("WSL sync only supports Codex accounts".into()); }
        let dirs = discover_wsl_codex_dirs();
        if dirs.is_empty() { return Err("No WSL ~/.codex directory detected".into()); }
        for d in &dirs { sync_codex_to_dir(rec, d)?; }
        Ok(format!("Synced to WSL: {}", dirs.iter().map(|d| d.to_string_lossy()).collect::<Vec<_>>().join(", ")))
    }
    pub(crate) fn sync_codex_to_dir(rec: &AccountRecord, codex_dir: &Path) -> Result<(), String> {
        let cfg = codex_dir.join("config.toml");
        let mut previous = None;
        if cfg.try_exists().map_err(|e| e.to_string())? {
            let raw = fs::read_to_string(&cfg).map_err(|e| e.to_string())?;
            let mut doc = raw.parse::<toml_edit::DocumentMut>().map_err(|_| "Invalid WSL Codex config.toml")?;
            let id = ecpa_core::MANAGED_AGENT_PROVIDER_ID;
            let selected = doc.get("model_provider").and_then(toml_edit::Item::as_str);
            let managed_endpoint = doc.get("model_providers").and_then(|p| p.get(id)).is_some_and(|p| {
                matches!(p.get("name").and_then(toml_edit::Item::as_str), Some("EasyCLIProxyAPI" | "OpenAI"))
                    && p.get("base_url").and_then(toml_edit::Item::as_str).is_some_and(|url| {
                        doc.get("openai_base_url").and_then(toml_edit::Item::as_str) == Some(url)
                    })
            });
            if selected == Some(id) || (selected == Some("openai") && managed_endpoint) {
                doc.remove("model_provider");
                if managed_endpoint { doc.remove("openai_base_url"); }
                write_atomic_secure(&cfg, doc.to_string().as_bytes())?;
                previous = Some(raw);
            }
        }
        if let Err(err) = write_codex_auth_json(codex_dir, rec, false) {
            if let Some(raw) = previous { write_atomic_secure(&cfg, raw.as_bytes())?; }
            return Err(err);
        }
        Ok(())
    }
}

pub(crate) fn inspect_sync_targets(platform: SwitchPlatformId, home: &Path) -> Vec<SyncTargetInfo> {
    platform.supported_sync_targets().iter().map(|&t| match t {
        "opencode" => opencode::inspect(home),
        "openclaw" => openclaw::inspect(home),
        "hermes" => hermes::inspect(home),
        "wsl" => wsl::inspect(),
        other => target_info(other, other, false, None),
    }).collect()
}

pub(crate) fn run_sync_targets(record: &AccountRecord, targets: &[String], home: &Path) -> Vec<SyncTargetResult> {
    let allowed = record.platform.supported_sync_targets();
    targets.iter().map(|target| {
        let norm = target.trim().to_ascii_lowercase();
        if !allowed.contains(&norm.as_str()) {
            return SyncTargetResult { target: norm, status: "skipped".into(), message: Some("Unsupported sync target for this platform".into()) };
        }
        let outcome = match norm.as_str() {
            "opencode" => opencode::sync_account(record, home),
            "openclaw" => openclaw::sync_account(record, home),
            "hermes" => hermes::sync_account(record, home),
            "wsl" => wsl::sync_codex_account(record),
            _ => Err("Unknown sync target".into()),
        };
        let (status, msg) = match outcome { Ok(m) => ("synced", m), Err(e) => ("error", e) };
        SyncTargetResult { target: norm, status: status.into(), message: Some(msg) }
    }).collect()
}
