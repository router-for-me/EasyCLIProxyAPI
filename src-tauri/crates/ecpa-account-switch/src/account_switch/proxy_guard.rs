use super::crypto::{write_atomic_secure, write_json_pretty_secure};
use super::types::{ProxyInspection, ProxyMode, SwitchPlatformId};
use ecpa_core::runtime::agent_bridge::{
    agent_config_paths, clear_agent_managed_configuration, close_codex_configuration,
    codex_configuration_directory, codex_uses_openai_proxy, inspect_agent_managed_config,
};
use ecpa_core::AgentClient;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn is_loopback_proxy_url(url: &str, cpa_port: u16) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    (lower.contains("127.0.0.1") || lower.contains("localhost") || lower.contains("host.docker.internal"))
        && (lower.contains(&format!(":{cpa_port}")) || lower.contains("/v1"))
}

fn claude_settings_path(home: &Path) -> PathBuf {
    agent_config_paths(AgentClient::ClaudeCode, home).into_iter().next()
        .unwrap_or_else(|| home.join(".claude/settings.json"))
}

fn kimi_config_path(home: &Path) -> PathBuf {
    std::env::var_os("KIMI_CODE_HOME").map(PathBuf::from)
        .unwrap_or_else(|| home.join(".kimi-code")).join("config.toml")
}

fn patch_toml_file(path: &Path, f: impl FnOnce(&mut toml_edit::DocumentMut) -> bool) -> Result<bool, String> {
    let Some(mut doc) = fs::read_to_string(path).ok().and_then(|r| r.parse::<toml_edit::DocumentMut>().ok()) else {
        return Ok(false);
    };
    if f(&mut doc) {
        write_atomic_secure(path, doc.to_string().as_bytes())?;
        return Ok(true);
    }
    Ok(false)
}

pub(crate) fn inspect_platform_proxy(
    platform: SwitchPlatformId, home: &Path, cpa_port: u16, cpa_api_key: &str,
) -> ProxyInspection {
    let mut config_paths = Vec::new();
    for &client in platform.agent_clients() {
        for path in agent_config_paths(client, home) {
            let s = path.to_string_lossy().into_owned();
            if !config_paths.contains(&s) { config_paths.push(s); }
        }
    }
    let managed_prefix = format!("{}/", ecpa_core::MANAGED_AGENT_PROVIDER_ID);
    match platform {
        SwitchPlatformId::Codex => {
            if let Ok(raw) = fs::read_to_string(codex_configuration_directory(home).join("config.toml")) {
                if let Ok(doc) = raw.parse::<toml_edit::DocumentMut>() {
                    let provider = doc.get("model_provider").and_then(toml_edit::Item::as_str).unwrap_or_default();
                    let base = doc.get("openai_base_url").and_then(toml_edit::Item::as_str).unwrap_or_default();
                    if provider == ecpa_core::MANAGED_AGENT_PROVIDER_ID || codex_uses_openai_proxy(&raw) || is_loopback_proxy_url(base, cpa_port) {
                        let target = if !base.is_empty() { base } else { provider };
                        return ProxyInspection::found(ProxyMode::CpaProxy, format!("Codex config.toml routes through CPA reverse proxy ({target})"), config_paths);
                    }
                    if !base.is_empty() && !base.contains("api.openai.com") && !base.contains("chatgpt.com") {
                        return ProxyInspection::found(ProxyMode::CustomProxy, format!("Custom openai_base_url: {base}"), config_paths);
                    }
                }
            }
        }
        SwitchPlatformId::ClaudeCode => {
            if let Some(base_url) = fs::read_to_string(claude_settings_path(home)).ok()
                .and_then(|r| serde_json::from_str::<Value>(&r).ok())
                .and_then(|j| j.get("env")?.get("ANTHROPIC_BASE_URL")?.as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string))
            {
                if is_loopback_proxy_url(&base_url, cpa_port) {
                    return ProxyInspection::found(ProxyMode::CpaProxy, format!("Claude Code ANTHROPIC_BASE_URL points to CPA ({base_url})"), config_paths);
                }
                if !base_url.contains("api.anthropic.com") {
                    return ProxyInspection::found(ProxyMode::CustomProxy, format!("Custom ANTHROPIC_BASE_URL: {base_url}"), config_paths);
                }
            }
        }
        SwitchPlatformId::Grok => {
            if let Some(m) = fs::read_to_string(home.join(".grok/config.toml")).ok()
                .and_then(|r| toml::from_str::<toml::Value>(&r).ok())
                .and_then(|v| v.get("models")?.as_table()?.get("default")?.as_str().map(str::to_string))
                .filter(|m| m.starts_with(&managed_prefix))
            {
                return ProxyInspection::found(ProxyMode::CpaProxy, format!("Grok config.toml default model points to CPA ({m})"), config_paths);
            }
        }
        SwitchPlatformId::Kimi => {
            if let Some(m) = fs::read_to_string(kimi_config_path(home)).ok()
                .and_then(|r| toml::from_str::<toml::Value>(&r).ok())
                .and_then(|v| v.get("default_model")?.as_str().map(str::to_string))
                .filter(|m| m.starts_with(&managed_prefix))
            {
                return ProxyInspection::found(ProxyMode::CpaProxy, format!("Kimi Code config.toml default_model points to CPA ({m})"), config_paths);
            }
        }
        _ => {}
    }

    for &client in platform.agent_clients() {
        if inspect_agent_managed_config(client, &agent_config_paths(client, home), cpa_port, cpa_api_key).unwrap_or(false) {
            return ProxyInspection::found(ProxyMode::CpaProxy, format!("{} is currently configured to route through CPA reverse proxy", client.name()), config_paths);
        }
    }
    ProxyInspection { mode: ProxyMode::Direct, detail: None, can_decouple: false, config_paths }
}

pub(crate) fn decouple_platform_proxy(platform: SwitchPlatformId, home: &Path, cpa_port: u16) -> Result<(bool, String), String> {
    let _guard = ecpa_core::AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Agent configuration lock poisoned")?;
    let mut changed = if platform == SwitchPlatformId::Codex {
        close_codex_configuration(home).is_ok_and(|f| !f.is_empty())
    } else {
        platform.agent_clients().iter().any(|&c| clear_agent_managed_configuration(c, home, cpa_port).is_ok_and(|f| !f.is_empty()))
    };

    let managed_id = ecpa_core::MANAGED_AGENT_PROVIDER_ID;
    let managed_prefix = format!("{managed_id}/");
    match platform {
        SwitchPlatformId::Codex => {
            changed |= patch_toml_file(&codex_configuration_directory(home).join("config.toml"), |doc| {
                let mut dirty = false;
                if doc.get("model_provider").and_then(toml_edit::Item::as_str) == Some(managed_id) {
                    doc.remove("model_provider"); dirty = true;
                }
                if doc.get("openai_base_url").and_then(toml_edit::Item::as_str).is_some_and(|u| is_loopback_proxy_url(u, cpa_port)) {
                    doc.remove("openai_base_url"); dirty = true;
                }
                if let Some(t) = doc.get_mut("model_providers").and_then(toml_edit::Item::as_table_like_mut) {
                    if t.remove(managed_id).is_some() { dirty = true; }
                    if t.is_empty() { doc.remove("model_providers"); }
                }
                dirty
            })?;
        }
        SwitchPlatformId::ClaudeCode => {
            let path = claude_settings_path(home);
            if let Some(mut root) = fs::read_to_string(&path).ok().and_then(|r| serde_json::from_str::<Value>(&r).ok()) {
                if let Some(env) = root.get_mut("env").and_then(Value::as_object_mut) {
                    if env.get("ANTHROPIC_BASE_URL").and_then(Value::as_str).is_some_and(|u| !u.contains("api.anthropic.com")) {
                        for k in ["ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"] { env.remove(k); }
                        write_json_pretty_secure(&path, &root, "Claude settings.json")?;
                        changed = true;
                    }
                }
            }
        }
        SwitchPlatformId::Grok => {
            changed |= patch_toml_file(&home.join(".grok/config.toml"), |doc| {
                doc.get_mut("models").and_then(toml_edit::Item::as_table_like_mut)
                    .filter(|m| m.get("default").and_then(toml_edit::Item::as_str).is_some_and(|v| v.starts_with(&managed_prefix)))
                    .is_some_and(|m| { m.remove("default"); true })
            })?;
        }
        SwitchPlatformId::Kimi => {
            changed |= patch_toml_file(&kimi_config_path(home), |doc| {
                let mut dirty = false;
                if doc.get("default_model").and_then(toml_edit::Item::as_str).is_some_and(|v| v.starts_with(&managed_prefix)) {
                    doc.remove("default_model"); dirty = true;
                }
                if let Some(p) = doc.get_mut("providers").and_then(toml_edit::Item::as_table_like_mut) {
                    if p.remove(managed_id).is_some() { dirty = true; }
                }
                dirty
            })?;
        }
        _ => {}
    }

    let msg = if changed {
        format!("{} has been switched back to official direct mode", platform.display_name())
    } else {
        format!("{} is already in official direct mode", platform.display_name())
    };
    Ok((changed, msg))
}
