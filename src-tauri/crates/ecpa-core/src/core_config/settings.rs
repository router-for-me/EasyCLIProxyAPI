use super::*;
use serde_norway::Value;
use std::sync::atomic::{AtomicU64, Ordering};

pub fn validate_core_api_key(api_key: &str) -> Result<(), String> {
    if api_key.is_empty() {
        return Err("Authentication key cannot be empty".to_string());
    }
    if !api_key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err("Authentication key may contain only visible ASCII characters and cannot contain spaces".to_string());
    }
    if is_example_core_api_key(api_key) {
        return Err("The example authentication key from the kernel template cannot be used".to_string());
    }
    Ok(())
}

pub fn validate_api_key_remark(remark: &str) -> Result<(), String> {
    if remark.chars().count() > 80 {
        return Err("Key note cannot exceed 80 characters".to_string());
    }
    if remark.chars().any(char::is_control) {
        return Err("Key note cannot contain line breaks or control characters".to_string());
    }
    Ok(())
}

pub fn validate_api_access_provider_section(section: &str) -> Result<(), String> {
    if matches!(
        section,
        "gemini-api-key" | "interactions-api-key" | "vertex-api-key" | "codex-api-key"
            | "claude-api-key" | "xai-api-key" | "meta-api-key" | "openai-compatibility"
    ) {
        Ok(())
    } else {
        Err("Invalid API access type".to_string())
    }
}

pub fn api_access_key_hash(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| sha256_bytes(value.as_bytes()))
}

pub fn usage_provider_section(provider: &str) -> Option<&'static str> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "codex" => Some("codex-api-key"),
        "claude" => Some("claude-api-key"),
        "gemini" | "aistudio" => Some("gemini-api-key"),
        "interactions" => Some("interactions-api-key"),
        "vertex" | "vertex-ai" => Some("vertex-api-key"),
        "xai" | "grok" => Some("xai-api-key"),
        "meta" => Some("meta-api-key"),
        "openai" | "openai-compatibility" => Some("openai-compatibility"),
        _ => None,
    }
}

impl GuiConfigFile {
    pub fn api_access_remark_for_source(&self, provider: &str, source: &str) -> Option<&str> {
        let hash = api_access_key_hash(source)?;
        let resolve = |section: Option<&str>| {
            let mut resolved: Option<Option<&str>> = None;
            for entry in self.api_access_remarks.iter().filter(|e| {
                section.is_none_or(|s| e.provider_section == s) && e.api_key_hash == hash
            }) {
                let candidate = (!entry.remark.is_empty()).then_some(entry.remark.as_str());
                match resolved {
                    None => resolved = Some(candidate),
                    Some(current) if current == candidate => {}
                    Some(_) => return Some(None),
                }
            }
            resolved
        };
        if let Some(section) = usage_provider_section(provider) {
            if let Some(remark) = resolve(Some(section)) {
                return remark;
            }
        }
        resolve(None).flatten()
    }
}

const DEFAULT_API_KEY_PREFIX: &str = "sk-";
const DEFAULT_API_KEY_RANDOM_LEN: usize = 48;
const DEFAULT_API_KEY_CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const DEFAULT_MANAGEMENT_SECRET_PREFIX: &str = "webui-";
const DEFAULT_MANAGEMENT_SECRET_RANDOM_BYTES: usize = 24;

pub fn is_legacy_default_secret(value: &str) -> bool {
    value.trim() == LEGACY_DEFAULT_MANAGEMENT_SECRET_KEY
}

pub fn generate_default_api_key() -> Result<String, String> {
    let mut chars = String::with_capacity(DEFAULT_API_KEY_PREFIX.len() + DEFAULT_API_KEY_RANDOM_LEN);
    chars.push_str(DEFAULT_API_KEY_PREFIX);
    let max_unbiased = (256usize / DEFAULT_API_KEY_CHARSET.len()) * DEFAULT_API_KEY_CHARSET.len();
    let mut remaining = DEFAULT_API_KEY_RANDOM_LEN;
    while remaining > 0 {
        let mut buf = [0u8; 64];
        getrandom::fill(&mut buf).map_err(|e| format!("Failed to generate secure API key: {e}"))?;
        for byte in buf {
            let value = usize::from(byte);
            if value >= max_unbiased { continue; }
            chars.push(DEFAULT_API_KEY_CHARSET[value % DEFAULT_API_KEY_CHARSET.len()] as char);
            remaining -= 1;
            if remaining == 0 { break; }
        }
    }
    Ok(chars)
}

pub fn generate_management_secret_key() -> Result<String, String> {
    let mut bytes = [0u8; DEFAULT_MANAGEMENT_SECRET_RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| format!("Failed to generate secure management key: {e}"))?;
    let mut out = String::with_capacity(DEFAULT_MANAGEMENT_SECRET_PREFIX.len() + DEFAULT_MANAGEMENT_SECRET_RANDOM_BYTES * 2);
    out.push_str(DEFAULT_MANAGEMENT_SECRET_PREFIX);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

pub fn mask_management_secret_key(secret_key: &str) -> Option<String> {
    let value = secret_key.trim();
    if value.is_empty() || is_hashed_management_secret_key(value) {
        return None;
    }
    let chars: Vec<char> = value.chars().collect();
    if chars.len() < 4 {
        return Some("••••••••".to_string());
    }
    let prefix: String = chars[..2].iter().collect();
    let suffix: String = chars[chars.len() - 2..].iter().collect();
    Some(format!("{prefix}••••••{suffix}"))
}

pub fn validate_management_secret_key(secret_key: &str) -> Result<(), String> {
    if secret_key.chars().count() > 512 {
        return Err("Management key cannot exceed 512 characters".to_string());
    }
    if secret_key.chars().any(char::is_control) {
        return Err("Management key cannot contain control characters".to_string());
    }
    Ok(())
}

pub fn validate_strong_management_secret_key(secret_key: &str) -> Result<(), String> {
    validate_management_secret_key(secret_key)?;
    if secret_key.trim().is_empty() {
        return Err("WebUI key cannot be empty".to_string());
    }
    if is_hashed_management_secret_key(secret_key) {
        return Err("GUI configuration must save a plaintext WebUI key that can authenticate with the management interface".to_string());
    }
    Ok(())
}

// Recover a usable plaintext credential when possible; keep explicit disabled state;
// otherwise generate a fresh strong random key rather than falling back to `123456`.
pub fn recover_management_secret(
    imported: &str,
    saved: Option<&str>,
    kernel_key: Option<&str>,
) -> Result<(String, bool), String> {
    if validate_strong_management_secret_key(imported).is_ok() {
        return Ok((imported.trim().to_string(), false));
    }
    if let Some(saved) = saved {
        if validate_strong_management_secret_key(saved).is_ok() {
            return Ok((saved.trim().to_string(), false));
        }
        if saved.is_empty() {
            if let Some(kernel_key) = kernel_key {
                if validate_strong_management_secret_key(kernel_key).is_ok() {
                    return Ok((kernel_key.trim().to_string(), false));
                }
                if is_hashed_management_secret_key(kernel_key) {
                    return Ok((generate_management_secret_key()?, true));
                }
            }
            return Ok((String::new(), false));
        }
    }
    Ok((generate_management_secret_key()?, true))
}

pub fn normalize_management_secret_key(secret_key: String) -> Result<String, String> {
    let secret_key = secret_key.trim().to_string();
    validate_strong_management_secret_key(&secret_key)?;
    Ok(secret_key)
}

pub fn is_example_core_api_key(api_key: &str) -> bool {
    let value = api_key.trim();
    value == "your-api-key" || value.starts_with("your-api-key-")
}

pub fn is_hashed_management_secret_key(secret_key: &str) -> bool {
    let value = secret_key.trim();
    ["$2a$", "$2b$", "$2y$", "$argon2", "$scrypt$", "bcrypt:", "argon2:", "argon2id:", "sha256:", "sha512:"]
        .iter()
        .any(|p| value.starts_with(p))
}

pub fn validate_routing_strategy(strategy: &str) -> Result<(), String> {
    if matches!(strategy, "round-robin" | "weighted-round-robin" | "fill-first") {
        Ok(())
    } else {
        Err("Routing strategy supports round-robin, weighted-round-robin, or fill-first".to_string())
    }
}

pub fn normalize_optional_config_string(value: String, field_name: &str) -> Result<String, String> {
    let value = value.trim().to_string();
    if value.chars().any(char::is_control) {
        return Err(format!("{field_name} cannot contain control characters"));
    }
    Ok(value)
}

pub(crate) fn parse_go_duration_nanos(value: &str) -> Option<i64> {
    if matches!(value, "0" | "+0" | "-0") {
        return Some(0);
    }
    static PART: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"([0-9]+(?:\.[0-9]*)?|\.[0-9]+)(ns|us|µs|μs|ms|s|m|h)").unwrap()
    });
    let text = value.strip_prefix(['+', '-']).unwrap_or(value);
    if text.is_empty() { return None; }
    let (mut end, mut nanos) = (0, 0.0_f64);
    for part in PART.captures_iter(text) {
        let m = part.get(0).unwrap();
        if m.start() != end { return None; }
        let scale = match &part[2] {
            "ns" => 1.0,
            "us" | "µs" | "μs" => 1e3,
            "ms" => 1e6,
            "s" => 1e9,
            "m" => 60e9,
            "h" => 3600e9,
            _ => unreachable!(),
        };
        nanos += (part[1].parse::<f64>().unwrap_or(f64::INFINITY) * scale).trunc();
        end = m.end();
    }
    (end == text.len() && nanos < i64::MAX as f64)
        .then(|| (nanos as i64) * if value.starts_with('-') { -1 } else { 1 })
}

pub fn normalize_session_affinity_ttl(value: String) -> Result<String, String> {
    let value = normalize_optional_config_string(value, "Session affinity TTL")?;
    if value.is_empty() { return Ok(value); }
    let Some(nanos) = parse_go_duration_nanos(&value).filter(|&n| n > 0) else {
        return Err("Session affinity TTL must be a positive duration such as 30m or 1h30m; leave it blank to use the core default".to_string());
    };
    Ok(if nanos < 1_000_000_000 { "1s".to_string() } else { value })
}

pub fn normalize_core_tls_settings(settings: CoreTlsSettings) -> Result<CoreTlsSettings, String> {
    let cert = normalize_optional_config_string(settings.cert, "TLS certificate path")?;
    let key = normalize_optional_config_string(settings.key, "TLS private key path")?;
    if settings.enabled && (cert.is_empty() || key.is_empty()) {
        return Err("TLS is enabled, so both the certificate and private key paths are required".to_string());
    }
    Ok(CoreTlsSettings { enabled: settings.enabled, cert, key })
}

#[cfg(test)]
pub fn core_loopback_origin(port: u16, tls_enabled: bool) -> String {
    core_origin("127.0.0.1", port, tls_enabled)
}

fn unwrap_brackets(host: &str) -> &str {
    let h = host.trim();
    h.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(h)
}

pub fn core_connect_host(listen_host: &str) -> String {
    match unwrap_brackets(listen_host) {
        "" | "0.0.0.0" => "127.0.0.1".to_string(),
        "::" => "::1".to_string(),
        host => host.to_string(),
    }
}

pub fn core_origin(listen_host: &str, port: u16, tls_enabled: bool) -> String {
    let scheme = if tls_enabled { "https" } else { "http" };
    let host = core_connect_host(listen_host);
    let url_host = if host.contains(':') { format!("[{host}]") } else { host };
    format!("{scheme}://{url_host}:{port}")
}

pub fn managed_core_tls_enabled() -> bool {
    #[cfg(test)]
    { false }
    #[cfg(not(test))]
    { current_core_tls_settings().map(|s| s.enabled).unwrap_or(false) }
}

pub fn managed_core_loopback_origin(port: u16) -> String {
    if let Ok(origin) = crate::remote_cpa::AGENT_ORIGIN.try_with(Clone::clone) { return origin; }
    #[cfg(test)]
    { core_loopback_origin(port, false) }
    #[cfg(not(test))]
    {
        match cached_core_config_meta() {
            Ok(meta) => core_origin(&meta.host, port, meta.tls.enabled),
            Err(_) => core_origin("127.0.0.1", port, false),
        }
    }
}

pub fn config_update_error_with_rollback(error: String, rollback_error: Option<String>) -> String {
    match rollback_error {
        Some(rb) => format!("{error}; failed to roll back kernel configuration: {rb}"),
        None => error,
    }
}

pub fn merge_core_config_yaml(template: &str, current: Option<&str>, config: &GuiConfigFile) -> Result<String, String> {
    let base = match current {
        Some(current) => {
            let tpl_doc: Value = serde_norway::from_str(template)
                .map_err(|e| format!("Failed to parse kernel configuration template: {e}"))?;
            if core_config_uses_v8(&tpl_doc) { migrate_legacy_core_config_to_v8(template, current)? } else { current.to_string() }
        }
        None => {
            // Only new configurations omit template plugin instances.
            let file = template.parse::<yaml_edit::YamlFile>()
                .map_err(|e| format!("Failed to parse kernel configuration template: {e}"))?;
            let root = file.document().and_then(|d| d.as_mapping())
                .ok_or("Kernel configuration template root must be a YAML mapping")?;
            if let Some(plugins) = root.get("plugins").and_then(|v| v.as_mapping().cloned()) {
                plugins.remove("configs");
            }
            merge_core_config_fields(&file.to_string(), None)?
        }
    };
    let mut startup_config = config.clone();
    let current_doc = current.map(parse_settings_document).transpose()?;
    if let Some(doc) = current_doc.as_ref() {
        startup_config.disable_cooling = core_config_settings_from_value(doc)?.disable_cooling;
        if let Some(val) = doc.as_mapping().and_then(|r| {
            nested_yaml_value(r, &["routing", "cooldown", "transient-error-cooldown-seconds"])
                .or_else(|| nested_yaml_value(r, &["transient-error-cooldown-seconds"]))
        }) {
            startup_config.transient_error_cooldown_seconds = val.as_i64().ok_or("transient-error-cooldown-seconds must be an integer")?;
        }
    }
    startup_config.usage_statistics_enabled = config.usage_statistics_disabled != Some(true);
    let managed = apply_gui_managed_settings(&base, &startup_config)?;
    let managed = patch_core_yaml_document(&managed, |doc| {
        let mut changed = false;
        let allow_remote_explicit = current_doc.as_ref().and_then(Value::as_mapping).is_some_and(|r| {
            nested_yaml_value(r, &["management", "allow-remote"]).is_some()
                || nested_yaml_value(r, &["remote-management", "allow-remote"]).is_some()
        });
        if !allow_remote_explicit {
            changed |= set_core_yaml_schema_value(
                doc,
                &["remote-management", "allow-remote"],
                &["management", "allow-remote"],
                Value::Bool(true),
            )?;
        }
        for field in ["enable-apply-patch", "optimize-multi-agent-v2"] {
            let explicit = current_doc.as_ref().and_then(Value::as_mapping).is_some_and(|r| {
                [
                    ["client", "codex", field].as_slice(),
                    &["oauth", "providers", "codex", field],
                    &["providers", "codex", field],
                    &["codex", field],
                ]
                .iter()
                .any(|p| nested_yaml_value(r, p).is_some())
            });
            if !explicit {
                changed |= set_core_yaml_schema_value(doc, &["client", "codex", field], &["client", "codex", field], Value::Bool(true))?;
            }
        }
        if config.image_generation_user_selected { return Ok(changed); }
        let Some(root) = doc.as_mapping() else { return Ok(changed); };
        let has_codex_keys = nested_yaml_value(root, &["api-keys", "codex"])
            .and_then(Value::as_sequence)
            .is_some_and(|gs| gs.iter().any(|g| g.get("keys").and_then(Value::as_sequence).is_some_and(|k| !k.is_empty())))
            || yaml_mapping_value(root, "codex-api-key").and_then(Value::as_sequence).is_some_and(|k| !k.is_empty());
        let img_mode = nested_yaml_value(root, &["multimedia", "disable-image-generation"])
            .or_else(|| yaml_mapping_value(root, "disable-image-generation"));
        let auto_injects = img_mode.is_none_or(|v| {
            v.is_null()
                || v.as_bool() == Some(false)
                || v.as_str().is_some_and(|m| matches!(m.trim().to_ascii_lowercase().as_str(), "" | "false" | "0" | "off" | "no"))
        });
        if !has_codex_keys || !auto_injects { return Ok(changed); }
        changed |= set_core_yaml_schema_value(doc, &["disable-image-generation"], &["multimedia", "disable-image-generation"], Value::String("chat".into()))?;
        Ok(changed)
    })?
    .unwrap_or(managed);
    sanitize_unsupported_provider_disabled_yaml(&managed)
}

pub fn merge_core_config_fields(template: &str, current: Option<&str>) -> Result<String, String> {
    let current_value = current
        .map(|c| {
            let v: Value = serde_norway::from_str(c)
                .map_err(|e| format!("Failed to parse existing kernel configuration; writing stopped to prevent configuration loss: {e}"))?;
            if !v.is_mapping() {
                return Err("Existing kernel configuration root must be a YAML mapping; writing stopped".to_string());
            }
            Ok(v)
        })
        .transpose()?;
    merge_core_config_value(template, current_value)
}

pub fn merge_core_config_value(template: &str, current: Option<Value>) -> Result<String, String> {
    let template_value: Value = serde_norway::from_str(template)
        .map_err(|e| format!("Failed to parse kernel configuration template: {e}"))?;
    if !template_value.is_mapping() {
        return Err("Kernel configuration template root must be a YAML mapping".to_string());
    }
    let mut merged = template_value.clone();
    if let Some(current) = current {
        merge_yaml_values(&mut merged, current);
    }
    let rendered = render_yaml_value_changes(template, &template_value, &merged)?;
    let rendered_value: Value = serde_norway::from_str(&rendered)
        .map_err(|e| format!("Failed to validate migrated kernel configuration: {e}"))?;
    if !rendered_value.is_mapping() {
        return Err("Migrated kernel configuration root must be a YAML mapping".to_string());
    }
    Ok(rendered)
}

fn apply_session_routing_settings(doc: &mut Value, config: &GuiConfigFile) -> Result<bool, String> {
    let mut changed = set_core_yaml_nested_value(doc, "routing", "session-affinity", Value::Bool(config.routing_session_affinity))?;
    changed |= set_core_yaml_nested_value(doc, "routing", "session-affinity-ttl", Value::String(config.routing_session_affinity_ttl.clone()))?;
    Ok(changed)
}

fn apply_retry_settings(doc: &mut Value, config: &GuiConfigFile) -> Result<bool, String> {
    let mut changed = false;
    for (legacy, v8, value) in [
        (&["disable-cooling"][..], &["routing", "cooldown", "disable-cooling"][..], Value::Bool(config.disable_cooling)),
        (&["transient-error-cooldown-seconds"], &["routing", "cooldown", "transient-error-cooldown-seconds"], Value::Number(config.transient_error_cooldown_seconds.into())),
        (&["request-retry"], &["routing", "retry", "request-retry"], Value::Number(config.request_retry.into())),
        (&["max-retry-credentials"], &["routing", "retry", "max-retry-credentials"], Value::Number(config.max_retry_credentials.into())),
        (&["max-retry-interval"], &["routing", "retry", "max-retry-interval"], Value::Number(config.max_retry_interval.into())),
        (&["streaming", "bootstrap-retries"], &["requests", "streaming", "bootstrap-retries"], Value::Number(config.streaming_bootstrap_retries.into())),
    ] {
        changed |= set_core_yaml_schema_value(doc, legacy, v8, value)?;
    }
    Ok(changed)
}

fn apply_proxy_url_setting(doc: &mut Value, proxy_url: &str) -> Result<bool, String> {
    set_core_yaml_schema_value(doc, &["proxy-url"], &["requests", "proxy-url"], Value::String(proxy_url.to_string()))
}

pub fn patch_core_network_yaml(content: &str, config: &GuiConfigFile) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |d| apply_network_settings(d, config))
}

pub fn patch_core_network_routing_yaml(content: &str, config: &GuiConfigFile) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |d| {
        Ok(apply_network_settings(d, config)?
            | apply_proxy_url_setting(d, &config.proxy_url)?
            | apply_session_routing_settings(d, config)?
            | apply_retry_settings(d, config)?)
    })
}

pub fn patch_core_network_endpoint_yaml(content: &str, config: &GuiConfigFile) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |d| Ok(apply_network_settings(d, config)? | apply_proxy_url_setting(d, &config.proxy_url)?))
}

pub fn patch_core_retry_yaml(content: &str, config: &GuiConfigFile) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |d| apply_retry_settings(d, config))
}

pub fn patch_core_session_routing_yaml(content: &str, config: &GuiConfigFile) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |d| apply_session_routing_settings(d, config))
}

pub fn merge_yaml_values(base: &mut Value, current: Value) {
    match (base, current) {
        (Value::Mapping(base_map), Value::Mapping(curr_map)) => {
            for (k, v) in curr_map {
                if let Some(existing) = base_map.get_mut(&k) {
                    merge_yaml_values(existing, v);
                } else {
                    base_map.insert(k, v);
                }
            }
        }
        (base, current) => *base = current,
    }
}

pub fn apply_network_settings(doc: &mut Value, config: &GuiConfigFile) -> Result<bool, String> {
    Ok(set_core_yaml_schema_value(doc, &["host"], &["server", "host"], Value::String(config.host.trim().to_string()))?
        | set_core_yaml_schema_value(doc, &["port"], &["server", "port"], Value::Number(config.port.into()))?)
}

pub fn apply_gui_managed_settings(content: &str, config: &GuiConfigFile) -> Result<String, String> {
    let updated = patch_core_yaml_document(content, |doc| {
        let mut changed = apply_network_settings(doc, config)?
            | set_core_yaml_auth_dir(doc, &config.auth_dir)?
            | apply_core_logging_settings(doc, &CoreConfigSettings::from(config))?
            | set_core_yaml_schema_value(doc, &["request-log"], &["observability", "logs", "request-log"], Value::Bool(config.request_log))?;
        let stored_key = doc.as_mapping().and_then(|r| {
            nested_yaml_value(r, &["management", "secret-key"])
                .or_else(|| nested_yaml_value(r, &["remote-management", "secret-key"]))
        });
        if !stored_key.and_then(Value::as_str).is_some_and(is_hashed_management_secret_key) {
            changed |= set_core_yaml_schema_value(
                doc,
                &["remote-management", "secret-key"],
                &["management", "secret-key"],
                Value::String(config.management_secret_key.clone()),
            )?;
        }
        changed |= set_core_yaml_nested_value(doc, "plugins", "enabled", Value::Bool(config.plugins_enabled))?;
        changed |= set_core_yaml_nested_value(doc, "routing", "strategy", Value::String(config.routing_strategy.clone()))?;
        changed |= apply_proxy_url_setting(doc, &config.proxy_url)?;
        changed |= apply_session_routing_settings(doc, config)?;
        changed |= apply_retry_settings(doc, config)?;
        Ok(changed)
    })?
    .unwrap_or_else(|| content.to_string());

    let updated = patch_core_api_keys_yaml(&updated, &gui_api_key_values(&config.api_keys))?;
    serde_norway::from_str::<Value>(&updated).map_err(|e| format!("Failed to validate kernel startup configuration: {e}"))?;
    Ok(updated)
}

pub fn write_bytes_directly(path: &Path, content: &[u8]) -> Result<(), String> {
    write_bytes_directly_inner(path, content, true)
}

fn write_bytes_directly_inner(path: &Path, content: &[u8], record_software_write: bool) -> Result<(), String> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory)
        .map_err(|e| format!("Failed to create configuration directory {}: {e}", path_to_string(directory)))?;
    (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new().create(true).write(true).truncate(false).open(path)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(content)?;
        file.set_len(content.len() as u64)?;
        file.sync_all()
    })()
    .map_err(|e| format!("Failed to write configuration directly {}: {e}", path_to_string(path)))?;
    if record_software_write {
        remember_software_write(path, content);
    }
    invalidate_core_config_meta_cache_if_matches(path);
    Ok(())
}

pub use ecpa_runtime::{
    consume_software_write, is_wsl_path, normalized_config_path, remember_software_write,
    replace_file_atomically, write_bytes_atomically,
};
#[cfg(windows)]
pub use ecpa_runtime::retry_windows_file_replace;

#[doc(hidden)]
pub fn write_yaml_if_changed(path: &Path, content: &str) -> Result<bool, String> {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(false);
    }
    write_bytes_atomically(path, content.as_bytes())?;
    invalidate_core_config_meta_cache_if_matches(path);
    Ok(true)
}

pub fn write_core_config_if_changed(path: &Path, content: &str) -> Result<bool, String> {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(false);
    }
    write_bytes_directly(path, content.as_bytes())?;
    update_core_config_meta_cache(path, content);
    Ok(true)
}

pub fn fixed_oauth_dir() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join(OAUTH_DIR_NAME))
}

pub fn auth_dir_path_for_core(auth_dir: &str, install_dir: &Path) -> Result<PathBuf, String> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from);
    auth_dir_path_for_core_with_home(auth_dir, install_dir, home.as_deref())
}

pub fn auth_dir_path_for_core_with_home(auth_dir: &str, install_dir: &Path, user_home: Option<&Path>) -> Result<PathBuf, String> {
    let auth_dir = if auth_dir.is_empty() { "~/.cli-proxy-api" } else { auth_dir };
    let path = if let Some(rem) = auth_dir.strip_prefix('~') {
        let home = user_home.ok_or("Unable to determine user home for credentials directory")?;
        home.join(rem.trim_start_matches(['/', '\\']).replace('\\', "/"))
    } else {
        PathBuf::from(auth_dir)
    };
    Ok(resolve_core_relative_path(&path, install_dir))
}

fn resolve_core_relative_path(path: &Path, install_dir: &Path) -> PathBuf {
    normalize_path_lexically(&if path.is_absolute() { path.to_path_buf() } else { install_dir.join(path) })
}

pub fn core_logs_dir_path(auth_dir: &str, install_dir: &Path) -> Result<PathBuf, String> {
    let base = ["WRITABLE_PATH", "writable_path"].into_iter().find_map(|k| env::var(k).ok().filter(|v| !v.trim().is_empty()));
    core_logs_dir_path_with_base(auth_dir, install_dir, base.as_deref())
}

pub fn core_logs_dir_path_with_base(auth_dir: &str, install_dir: &Path, writable_base: Option<&str>) -> Result<PathBuf, String> {
    if let Some(base) = writable_base.map(str::trim).filter(|b| !b.is_empty()) {
        return Ok(resolve_core_relative_path(&Path::new(base).join("logs"), install_dir));
    }
    let local_logs = install_dir.join("logs");
    if directory_is_writable(&local_logs) {
        return Ok(normalize_path_lexically(&local_logs));
    }
    Ok(auth_dir_path_for_core(auth_dir, install_dir)?.join("logs"))
}

fn directory_is_writable(path: &Path) -> bool {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if !path.is_dir() { return false; }
    let probe = path.join(format!(
        ".cpa-gui-log-probe-{}-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let Ok(file) = File::options().write(true).create_new(true).open(&probe) else { return false; };
    drop(file);
    let _ = fs::remove_file(probe);
    true
}

fn normalize_path_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(normalized.components().next_back(), Some(Component::Normal(_))) {
                    normalized.pop();
                } else if !normalized.has_root() {
                    normalized.push(component.as_os_str());
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

#[cfg(any(target_os = "macos", test))]
fn symlink_meta_opt(path: &Path, label: &str) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Failed to check {label} {}: {e}", path_to_string(path))),
    }
}

#[cfg(any(target_os = "macos", test))]
pub fn auth_dir_is_inside_macos_app_bundle(path: &Path) -> bool {
    let mut prev_app = false;
    for comp in normalize_path_lexically(path).components() {
        let Component::Normal(name) = comp else { prev_app = false; continue; };
        if prev_app && name == std::ffi::OsStr::new("Contents") { return true; }
        prev_app = Path::new(name).extension().is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("app"));
    }
    false
}

#[cfg(any(target_os = "macos", test))]
fn copy_auth_file_atomically(source: &Path, destination: &Path) -> Result<(), String> {
    if let Some(meta) = symlink_meta_opt(destination, "OAuth migration target")? {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!("OAuth migration target is not a regular file: {}", path_to_string(destination)));
        }
        let src = fs::read(source).map_err(|e| format!("Failed to read old OAuth file {}: {e}", path_to_string(source)))?;
        let dst = fs::read(destination).map_err(|e| format!("Failed to read existing OAuth file {}: {e}", path_to_string(destination)))?;
        return if src == dst {
            Ok(())
        } else {
            Err(format!("OAuth migration target already contains different content and was not overwritten: {}", path_to_string(destination)))
        };
    }
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = destination.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create OAuth migration directory {}: {e}", path_to_string(dir)))?;
    let name = destination.file_name().map(|n| n.to_string_lossy()).unwrap_or_else(|| "oauth".into());
    let temp = dir.join(format!(".{name}.migration.{}.{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let res = (|| -> io::Result<()> {
        fs::copy(source, &temp)?;
        fs::OpenOptions::new().write(true).open(&temp)?.sync_all()?;
        fs::rename(&temp, destination)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&temp);
        return Err(format!("Failed to copy OAuth file {} -> {}: {e}", path_to_string(source), path_to_string(destination)));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn copy_auth_directory(source: &Path, destination: &Path) -> Result<(), String> {
    let Some(src_meta) = symlink_meta_opt(source, "old OAuth directory")? else {
        return fs::create_dir_all(destination)
            .map_err(|e| format!("Failed to create OAuth directory {}: {e}", path_to_string(destination)));
    };
    if src_meta.file_type().is_symlink() || !src_meta.is_dir() {
        return Err(format!("Old OAuth path is not a regular directory: {}", path_to_string(source)));
    }
    match symlink_meta_opt(destination, "OAuth migration directory")? {
        Some(m) if m.file_type().is_symlink() || !m.is_dir() => {
            return Err(format!("OAuth migration target is not a regular directory: {}", path_to_string(destination)));
        }
        Some(_) => {}
        None => fs::create_dir_all(destination)
            .map_err(|e| format!("Failed to create OAuth migration directory {}: {e}", path_to_string(destination)))?,
    }
    for entry in fs::read_dir(source).map_err(|e| format!("Failed to read old OAuth directory {}: {e}", path_to_string(source)))? {
        let entry = entry.map_err(|e| format!("Failed to read old OAuth directory entry {}: {e}", path_to_string(source)))?;
        let path = entry.path();
        let ft = entry.file_type().map_err(|e| format!("Failed to check old OAuth directory entry {}: {e}", path_to_string(&path)))?;
        if ft.is_symlink() {
            return Err(format!("OAuth migration does not accept symbolic links: {}", path_to_string(&path)));
        }
        let target = destination.join(entry.file_name());
        if ft.is_dir() {
            copy_auth_directory(&path, &target)?;
        } else if ft.is_file() {
            copy_auth_file_atomically(&path, &target)?;
        } else {
            return Err(format!("OAuth migration does not support this file type: {}", path_to_string(&path)));
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub fn migrate_auth_dir_from_macos_app_bundle(
    config: &mut GuiConfigFile,
    install_dir: &Path,
    persistent_auth_dir: &Path,
) -> Result<bool, String> {
    let source = auth_dir_path_for_core(&config.auth_dir, install_dir)?;
    if !auth_dir_is_inside_macos_app_bundle(&source) { return Ok(false); }
    let destination = normalize_path_lexically(persistent_auth_dir);
    if auth_dir_is_inside_macos_app_bundle(&destination) {
        return Err(format!("OAuth persistence directory cannot be inside a macOS application bundle: {}", path_to_string(&destination)));
    }
    let source_empty = match symlink_meta_opt(&source, "old OAuth directory")? {
        Some(m) if m.is_dir() && !m.file_type().is_symlink() => fs::read_dir(&source)
            .and_then(|mut e| e.next().transpose())
            .map_err(|e| format!("Failed to inspect OAuth directory {}: {e}", path_to_string(&source)))?
            .is_none(),
        Some(_) => false,
        None => true,
    };
    let migration_source = if source_empty {
        source.ancestors().find_map(|dir| {
            (dir.file_name()? == std::ffi::OsStr::new("Contents")).then_some(())?;
            let app = dir.parent()?;
            app.extension()?.to_string_lossy().eq_ignore_ascii_case("app").then_some(())?;
            Some(app.parent()?.join(".EasyCLIProxyAPI.app.update-backup").join(source.strip_prefix(app).ok()?))
        })
        .unwrap_or_else(|| source.clone())
    } else {
        source.clone()
    };
    copy_auth_directory(&migration_source, &destination)?;
    config.auth_dir = DEFAULT_AUTH_DIR.to_string();
    Ok(true)
}

fn auth_directory_has_json_files(path: &Path) -> Result<bool, String> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Failed to inspect OAuth directory {}: {e}", path_to_string(path))),
    };
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed to inspect OAuth directory entry: {e}"))?;
        let ft = entry.file_type().map_err(|e| format!("Failed to inspect OAuth file type: {e}"))?;
        if (ft.is_file() || ft.is_symlink()) && entry.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn recover_relative_oauth_dir(
    config: &mut GuiConfigFile,
    install_dir: &Path,
    persistent_auth_dir: &Path,
) -> Result<bool, String> {
    let current = auth_dir_path_for_core(&config.auth_dir, install_dir)?;
    if current != normalize_path_lexically(&install_dir.join(OAUTH_DIR_NAME))
        || auth_directory_has_json_files(&current)?
        || !auth_directory_has_json_files(persistent_auth_dir)?
    {
        return Ok(false);
    }
    config.auth_dir = DEFAULT_AUTH_DIR.to_string();
    Ok(true)
}

pub fn migrate_auth_dir_at(
    config: &mut GuiConfigFile,
    install_dir: &Path,
    persistent_auth_dir: &Path,
) -> Result<bool, String> {
    let mut candidate = config.clone();
    #[cfg(target_os = "macos")]
    let migrated = migrate_auth_dir_from_macos_app_bundle(&mut candidate, install_dir, persistent_auth_dir)?;
    #[cfg(not(target_os = "macos"))]
    let migrated = false;
    let recovered = recover_relative_oauth_dir(&mut candidate, install_dir, persistent_auth_dir)?;
    if migrated || recovered {
        patch_core_auth_dir_at(&install_dir.join(CORE_CONFIG_FILE), &candidate.auth_dir)
            .map_err(|e| format!("Failed to update kernel OAuth directory: {e}"))?;
        *config = candidate;
    }
    Ok(migrated || recovered)
}

pub fn should_import_core_api_keys(had_existing_gui_config: bool, core_api_keys: &[String]) -> bool {
    had_existing_gui_config || !core_api_keys.is_empty()
}

pub fn file_modified_time(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

pub fn strip_utf8_bom(content: &str) -> &str {
    content.strip_prefix('\u{feff}').unwrap_or(content)
}

pub fn patch_core_yaml_from_gui_config(content: &str, config: &GuiConfigFile) -> Result<String, String> {
    let updated = apply_gui_managed_settings(content, config)?;
    Ok(patch_core_yaml_document(&updated, |doc| {
        crate::reverse_proxy::prepare_core_start(doc, config.reverse_proxy.as_ref())
    })?
    .unwrap_or(updated))
}

pub fn sync_gui_config_to_core_config_at(
    core_config_path: &Path,
    config: &GuiConfigFile,
) -> Result<Option<((String, u16), (String, u16))>, String> {
    let _guard = lock_core_config_file()?;
    if !core_config_path.is_file() { return Ok(None); }
    let content = fs::read_to_string(core_config_path)
        .map_err(|e| format!("Failed to read kernel configuration {}: {e}", path_to_string(core_config_path)))?;
    let before = core_config_settings_from_value(&parse_settings_document(&content)?)?;
    let updated = patch_core_yaml_from_gui_config(&content, config)?;
    let after = core_config_settings_from_value(&parse_settings_document(&updated)?)?;
    write_core_config_if_changed(core_config_path, &updated)?;
    Ok(Some(((before.host, before.port), (after.host, after.port))))
}

// A manual YAML edit can precede the file watcher and the first settings read.
pub fn newer_core_api_keys_at(gui_path: &Path, core_path: &Path) -> Result<Option<Vec<String>>, String> {
    let Some(modified) = file_modified_time(core_path) else { return Ok(None); };
    if file_modified_time(gui_path).is_some_and(|gui| gui >= modified) {
        return Ok(None);
    }
    let settings = read_core_config_settings_at(core_path)?;
    Ok(settings.api_keys_configured.then_some(settings.api_keys))
}

pub fn existing_usage_retention(core_path: &Path, previous: &GuiConfigFile) -> u32 {
    read_core_config_meta_at(core_path).ok()
        .filter(|meta| meta.usage_retention_configured)
        .and_then(|meta| meta.settings.as_ref().ok().map(|s| s.redis_usage_queue_retention_seconds))
        .unwrap_or(previous.redis_usage_queue_retention_seconds)
}

pub fn sync_newer_gui_config_to_core_at(
    base_dir: &Path,
    core_config_path: &Path,
    gui_config_state: &GuiConfigState,
) -> Result<(), String> {
    if !core_config_path.is_file() { return Ok(()); }
    let gui_path = base_dir.join(GUI_CONFIG_FILE);
    if !file_modified_time(&gui_path).zip(file_modified_time(core_config_path)).is_some_and(|(g, c)| g > c) {
        return Ok(());
    }
    let Ok(raw) = fs::read_to_string(&gui_path) else { return Ok(()); };
    let content = strip_utf8_bom(&raw);
    let (Ok(mut config), Ok(presence)) = (toml::from_str::<GuiConfigFile>(content), toml::from_str::<GuiConfigPresence>(content)) else {
        return Ok(());
    };
    let previous = gui_config_state.snapshot()?;
    if presence.redis_usage_queue_retention_seconds.is_none() {
        config.redis_usage_queue_retention_seconds = existing_usage_retention(core_config_path, &previous);
    }
    let reconciled = reconcile_gui_host_and_allow_lan(&mut config, presence.host.is_some(), presence.allow_lan.is_some(), Some(&previous.host));
    config.proxy_url = if !config.proxy_override && config.proxy_url == previous.proxy_url {
        previous.proxy_url.clone()
    } else {
        network_proxy::resolve(&config)
    };
    if validate_gui_config(&config).is_err() { return Ok(()); }
    sync_gui_config_to_core_config_at(core_config_path, &config)?;
    gui_config_state.replace_external(config.clone())?;
    if reconciled {
        let _ = write_gui_config_to_path_inner(&config, &gui_path, false);
    }
    Ok(())
}

pub fn load_or_create_gui_config_with_bootstrap() -> Result<(GuiConfigFile, Option<String>), String> {
    load_or_create_gui_config_with_bootstrap_at(&core_base_dir()?, &core_install_dir()?)
}

#[cfg(test)]
pub fn load_or_create_gui_config_at(base_dir: &Path, install_dir: &Path) -> Result<GuiConfigFile, String> {
    load_or_create_gui_config_with_bootstrap_at(base_dir, install_dir).map(|(c, _)| c)
}

pub fn load_or_create_gui_config_with_bootstrap_at(
    base_dir: &Path,
    install_dir: &Path,
) -> Result<(GuiConfigFile, Option<String>), String> {
    let config_path = base_dir.join(GUI_CONFIG_FILE);
    let legacy_path = base_dir.join(LEGACY_GUI_CONFIG_FILE);
    let persistent_auth_dir = base_dir.join(OAUTH_DIR_NAME);
    let (gui_exists, legacy_exists) = (config_path.is_file(), legacy_path.is_file());
    let had_existing = gui_exists || legacy_exists;

    let (mut config, presence, mut changed, parse_failed, mut fresh_secret) = if gui_exists {
        let raw = fs::read_to_string(&config_path)
            .map_err(|e| format!("Failed to read GUI configuration {}: {e}", path_to_string(&config_path)))?;
        let content = strip_utf8_bom(&raw);
        let removed_key = ["codex-session-repair-on-launch", "claude-code-working-directory", "claude-code-working-directory-prompt-disabled"]
            .iter()
            .any(|k| content.lines().any(|l| l.trim_start().starts_with(k)));
        match (toml::from_str::<GuiConfigFile>(content), toml::from_str::<GuiConfigPresence>(content)) {
            (Ok(mut c), Ok(p)) => {
                if p.management_secret_key.is_none() { c.management_secret_key.clear(); }
                (c, p, content.len() != raw.len() || removed_key, false, false)
            }
            _ => (GuiConfigFile::fresh_with_random_secrets()?, GuiConfigPresence::default(), true, true, true),
        }
    } else if legacy_exists {
        let content = fs::read_to_string(&legacy_path)
            .map_err(|e| format!("Failed to read old GUI configuration {}: {e}", path_to_string(&legacy_path)))?;
        let mut c: GuiConfigFile = serde_norway::from_str(&content).map_err(|e| format!("Failed to parse old GUI configuration: {e}"))?;
        let p: GuiConfigPresence = serde_norway::from_str(&content).map_err(|e| format!("Failed to parse old GUI configuration field: {e}"))?;
        if p.management_secret_key.is_none() { c.management_secret_key.clear(); }
        (c, p, true, false, false)
    } else {
        (GuiConfigFile::fresh_with_random_secrets()?, GuiConfigPresence::default(), true, false, true)
    };

    let saved_secret = presence.management_secret_key.as_deref();
    let core_config_path = install_dir.join(CORE_CONFIG_FILE);
    let core_is_newer = file_modified_time(&core_config_path).zip(file_modified_time(&config_path)).is_some_and(|(c, g)| c > g);
    let existing_meta = read_core_config_meta_at(&core_config_path).ok();
    let existing_core = existing_meta.as_ref().and_then(|meta| meta.settings.clone().ok());
    if core_is_newer && !parse_failed {
        if let Some(core) = existing_core.as_ref() {
            apply_core_settings_to_gui_config(&mut config, core);
            if existing_meta.as_ref().is_some_and(|meta| !meta.usage_retention_configured) {
                if let Some(saved) = presence.redis_usage_queue_retention_seconds {
                    config.redis_usage_queue_retention_seconds = saved;
                }
            }
            apply_external_core_proxy_override(&mut config, core)?;
            changed = true;
        }
    }

    let mut imported_api_keys = false;
    macro_rules! any_missing { ($($f:ident),+ $(,)?) => { $(presence.$f.is_none())||+ }; }
    let missing_core = any_missing!(
        host, port, auth_dir, api_keys, management_secret_key, debug, commercial_mode, logging_to_file,
        logs_max_total_size_mb, error_logs_max_files, usage_statistics_enabled, redis_usage_queue_retention_seconds,
        request_log, plugins_enabled, routing_strategy, proxy_url, routing_session_affinity,
        routing_session_affinity_ttl, disable_cooling, request_retry, max_retry_credentials,
        max_retry_interval, transient_error_cooldown_seconds, streaming_bootstrap_retries,
    );
    if missing_core && !parse_failed {
        if let Some(core) = existing_core.as_ref() {
            macro_rules! copy_if_missing {
                (copy: [$($c:ident),* $(,)?]; clone: [$($l:ident),* $(,)?]) => {
                    $(if presence.$c.is_none() { config.$c = core.$c; })*
                    $(if presence.$l.is_none() { config.$l = core.$l.clone(); })*
                };
            }
            copy_if_missing!(
                copy: [port, plugins_enabled, usage_statistics_enabled, debug, commercial_mode, logging_to_file,
                    logs_max_total_size_mb, error_logs_max_files, redis_usage_queue_retention_seconds, request_log,
                    routing_session_affinity, disable_cooling, request_retry, max_retry_credentials,
                    max_retry_interval, transient_error_cooldown_seconds, streaming_bootstrap_retries];
                clone: [auth_dir, routing_strategy, routing_session_affinity_ttl]
            );
            if presence.host.is_none() {
                config.host = core.host.clone();
                if presence.allow_lan.is_none() { config.allow_lan = !is_loopback_host(&config.host); }
            }
            if presence.api_keys.is_none() && core.api_keys_configured && should_import_core_api_keys(had_existing, &core.api_keys) {
                config.api_keys = merge_core_api_keys_with_gui_metadata(&config.api_keys, &core.api_keys, None);
                imported_api_keys = true;
            }
            if presence.management_secret_key.is_none() {
                if let Some(k) = core.management_secret_key.as_deref() {
                    if validate_strong_management_secret_key(k).is_ok() { fresh_secret = false; }
                    config.management_secret_key = k.to_string();
                }
            }
            if presence.proxy_url.is_none() {
                config.proxy_url = core.proxy_url.clone();
                config.proxy_override = !config.proxy_url.trim().is_empty();
            }
        }
        changed = true;
    }
    if had_existing && !parse_failed && presence.api_keys.is_none() && !imported_api_keys {
        config.api_keys = vec![random_default_api_key_entry()?];
        changed = true;
    }
    if !core_is_newer && !parse_failed {
        changed |= reconcile_gui_host_and_allow_lan(&mut config, presence.host.is_some(), presence.allow_lan.is_some(), existing_core.as_ref().map(|s| s.host.as_str()));
    }
    if presence.management_secret_key.is_none() && (had_existing || core_config_path.is_file()) {
        if let Some(k) = existing_core.as_ref().and_then(|s| s.management_secret_key.clone()) {
            if validate_strong_management_secret_key(&k).is_ok() { fresh_secret = false; }
            config.management_secret_key = k;
        }
        changed = true;
    }
    if presence.download_source.is_none() {
        config.download_source = if config.prefer_gitcode_downloads { VersionDownloadSource::Gitcode } else { VersionDownloadSource::Github };
        changed = true;
    }
    changed |= any_missing!(host, auth_dir, locale, close_behavior, start_core_on_launch, silent_start, default_terminal, custom_download_mirrors, active_custom_download_mirror, prefer_gitcode_downloads);
    changed |= network_proxy::initialize_override(&mut config, presence.proxy_override.is_some());
    config.prefer_gitcode_downloads = config.download_source == VersionDownloadSource::Gitcode;

    let installed_secret = (saved_secret == Some("")).then(|| existing_core.as_ref().and_then(|s| s.management_secret_key.clone())).flatten();
    let (recovered_secret, generated_on_recovery) = if config.management_secret_key_unmanaged
        && saved_secret == Some("")
        && installed_secret.as_deref().is_some_and(is_hashed_management_secret_key)
    {
        (String::new(), false)
    } else {
        recover_management_secret(&config.management_secret_key, saved_secret, installed_secret.as_deref())?
    };
    let secret_rotated = recovered_secret != config.management_secret_key;
    config.management_secret_key = recovered_secret;
    changed |= secret_rotated;
    changed |= sanitize_gui_config_at(&mut config, install_dir, &persistent_auth_dir)?;
    validate_gui_config(&config)?;
    if changed { write_gui_config_to_path(&config, &config_path)?; }
    if had_existing && !parse_failed && !core_is_newer && core_config_path.is_file() {
        if let Err(e) = sync_gui_config_to_core_config_at(&core_config_path, &config) {
            eprintln!("Failed to sync GUI configuration into kernel configuration: {e}");
        }
    }
    if secret_rotated {
        if let Err(e) = patch_core_management_secret_key_at(&core_config_path, &config.management_secret_key) {
            eprintln!("Failed to update legacy CPA WebUI key; will retry the next time the kernel starts: {e}");
        }
    }
    if !config.auth_dir.trim().is_empty() {
        let auth_dir = auth_dir_path_for_core(&config.auth_dir, install_dir)?;
        fs::create_dir_all(&auth_dir).map_err(|e| format!("Failed to create credentials directory {}: {e}", path_to_string(&auth_dir)))?;
    }
    let generated = ((fresh_secret || generated_on_recovery) && !config.management_secret_key.is_empty())
        .then(|| config.management_secret_key.clone());
    Ok((config, generated))
}

pub fn apply_core_settings_to_gui_config(config: &mut GuiConfigFile, core: &CoreConfigSettings) {
    config.host = core.host.clone();
    config.port = core.port;
    config.allow_lan = !is_loopback_host(&core.host);
    if core.auth_dir_configured { config.auth_dir = core.auth_dir.clone(); }
    if core.api_keys_configured {
        config.api_keys = merge_core_api_keys_with_gui_metadata(&config.api_keys, &core.api_keys, None);
    }
    if let Some(key) = core.management_secret_key.as_deref().filter(|k| !is_hashed_management_secret_key(k)) {
        config.management_secret_key = key.to_string();
        config.management_secret_key_unmanaged = false;
    }
    crate::copy_shared_core_fields!(config, core);
}

pub fn apply_external_core_proxy_override(config: &mut GuiConfigFile, core: &CoreConfigSettings) -> Result<(), String> {
    if core.proxy_url == config.proxy_url { return Ok(()); }
    config.proxy_url = network_proxy::normalize_optional_proxy_url(&core.proxy_url)?;
    config.proxy_override = true;
    Ok(())
}

pub fn default_api_key_entry() -> GuiApiKeyEntry {
    GuiApiKeyEntry { key: DEFAULT_API_KEY.to_string(), remark: DEFAULT_API_KEY_INITIAL_REMARK.to_string() }
}

pub fn random_default_api_key_entry() -> Result<GuiApiKeyEntry, String> {
    Ok(GuiApiKeyEntry { key: generate_default_api_key()?, remark: DEFAULT_API_KEY_INITIAL_REMARK.to_string() })
}

pub fn gui_api_key_values(entries: &[GuiApiKeyEntry]) -> Vec<String> {
    entries.iter().map(|e| e.key.clone()).collect()
}

pub fn effective_agent_api_key(config: &GuiConfigFile) -> &str {
    config.api_keys.iter().map(|e| e.key.trim()).find(|k| !k.is_empty()).unwrap_or(DEFAULT_API_KEY)
}

pub fn resolve_agent_api_key<'a>(config: &'a GuiConfigFile, requested_key: Option<&'a str>) -> &'a str {
    if let Some(req) = requested_key.map(str::trim).filter(|k| !k.is_empty()) {
        if config.api_keys.iter().any(|e| e.key.trim() == req) {
            return req;
        }
    }
    effective_agent_api_key(config)
}

pub fn merge_core_api_keys_with_gui_metadata(
    existing: &[GuiApiKeyEntry],
    core_api_keys: &[String],
    added: Option<&GuiApiKeyEntry>,
) -> Vec<GuiApiKeyEntry> {
    let mut merged: Vec<GuiApiKeyEntry> = Vec::new();
    for api_key in core_api_keys {
        let key = api_key.trim();
        if key.is_empty() || is_example_core_api_key(key) || merged.iter().any(|e| e.key == key) {
            continue;
        }
        let remark = added
            .filter(|e| e.key == key)
            .or_else(|| existing.iter().find(|e| e.key == key))
            .map(|e| e.remark.clone())
            .unwrap_or_default();
        merged.push(GuiApiKeyEntry { key: key.to_string(), remark });
    }
    merged
}

pub fn normalized_saved_window_size(width: u32, height: u32) -> SavedWindowSize {
    SavedWindowSize {
        width: width.clamp(MIN_MAIN_WINDOW_WIDTH, MAX_SAVED_WINDOW_DIMENSION),
        height: height.clamp(MIN_MAIN_WINDOW_HEIGHT, MAX_SAVED_WINDOW_DIMENSION),
    }
}

pub fn configured_window_size(config: &GuiConfigFile) -> Option<SavedWindowSize> {
    config.window_width.zip(config.window_height).map(|(w, h)| normalized_saved_window_size(w, h))
}

pub fn is_loopback_host(host: &str) -> bool {
    let h = host.trim();
    h.eq_ignore_ascii_case("localhost")
        || h.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().is_ok_and(|a| a.is_loopback())
}

pub fn is_valid_listen_host(host: &str) -> bool {
    let h = unwrap_brackets(host);
    h.is_empty() || h.eq_ignore_ascii_case("localhost") || h.parse::<IpAddr>().is_ok()
}

pub fn reconcile_gui_host_and_allow_lan(
    config: &mut GuiConfigFile,
    host_present: bool,
    allow_lan_present: bool,
    previous_host: Option<&str>,
) -> bool {
    let mut changed = map_if_changed(&mut config.host, |h| h.trim().to_string());
    if !host_present && allow_lan_present {
        if config.allow_lan && is_loopback_host(&config.host) {
            changed |= set_if_changed(&mut config.host, "0.0.0.0".to_string());
        } else if !config.allow_lan && !is_loopback_host(&config.host) {
            changed |= set_if_changed(&mut config.host, "127.0.0.1".to_string());
        }
    } else if host_present && allow_lan_present && config.allow_lan != !is_loopback_host(&config.host) {
        if config.host == previous_host.map(str::trim).unwrap_or("127.0.0.1") {
            changed |= set_if_changed(&mut config.host, if config.allow_lan { "0.0.0.0" } else { "127.0.0.1" }.to_string());
        }
    }
    changed | set_if_changed(&mut config.allow_lan, !is_loopback_host(&config.host))
}

fn set_if_changed<T: PartialEq>(slot: &mut T, next: T) -> bool {
    if *slot != next {
        *slot = next;
        true
    } else {
        false
    }
}

fn map_if_changed<T: PartialEq>(slot: &mut T, f: impl FnOnce(&T) -> T) -> bool {
    let next = f(slot);
    set_if_changed(slot, next)
}

pub fn sanitize_gui_config(config: &mut GuiConfigFile) -> Result<bool, String> {
    sanitize_gui_config_at(config, &core_install_dir()?, &fixed_oauth_dir()?)
}

pub fn sanitize_gui_config_at(
    config: &mut GuiConfigFile,
    install_dir: &Path,
    persistent_auth_dir: &Path,
) -> Result<bool, String> {
    let mut changed = false;
    if let Some(disarmed) = config.auto_update.without_unreachable_target() {
        config.auto_update = disarmed;
        changed = true;
    }
    changed |= map_if_changed(&mut config.locale, |l| normalize_app_locale(l).to_string());
    changed |= map_if_changed(&mut config.default_terminal, |t| normalize_agent_terminal(t));
    changed |= map_if_changed(&mut config.host, |h| h.trim().to_string());
    changed |= set_if_changed(&mut config.allow_lan, !is_loopback_host(&config.host));
    if !config.auth_dir_user_selected {
        match migrate_auth_dir_at(config, install_dir, persistent_auth_dir) {
            Ok(m) => changed |= m,
            Err(e) => eprintln!("Failed to recover OAuth directory; keeping existing configuration: {e}"),
        }
    }
    if config.auth_dir.trim().is_empty()
        || (!config.auth_dir_user_selected && Path::new(config.auth_dir.trim()) == persistent_auth_dir)
    {
        config.auth_dir = DEFAULT_AUTH_DIR.to_string();
        changed = true;
    }
    let configured_keys: Vec<String> = config.api_keys.iter().map(|e| e.key.trim().to_string()).collect();
    let mut next_keys = merge_core_api_keys_with_gui_metadata(&config.api_keys, &configured_keys, None);
    for entry in &mut next_keys {
        entry.key = entry.key.trim().to_string();
        entry.remark = entry.remark.trim().to_string();
    }
    changed |= set_if_changed(&mut config.api_keys, next_keys);
    let next_proxy = if config.proxy_override {
        network_proxy::normalize_optional_proxy_url(&config.proxy_url)?
    } else {
        let p = config.proxy_url.trim().to_string();
        if p.is_empty() || network_proxy::normalize_proxy_url(&p).is_ok() { p } else { String::new() }
    };
    changed |= set_if_changed(&mut config.proxy_url, next_proxy);
    let next_mirrors = config.custom_download_mirrors.iter().filter_map(|u| normalize_custom_download_mirror_url(u).ok()).fold(
        Vec::new(),
        |mut acc, u| { if !acc.contains(&u) { acc.push(u); } acc },
    );
    changed |= set_if_changed(&mut config.custom_download_mirrors, next_mirrors);
    if !config.active_custom_download_mirror.is_empty() {
        let next_active = normalize_custom_download_mirror_url(&config.active_custom_download_mirror).unwrap_or_default();
        changed |= set_if_changed(&mut config.active_custom_download_mirror, next_active);
    }
    if config.download_source == VersionDownloadSource::Custom
        && !config.custom_download_mirrors.contains(&config.active_custom_download_mirror)
    {
        config.download_source = VersionDownloadSource::Github;
        config.active_custom_download_mirror.clear();
        changed = true;
    }
    changed |= map_if_changed(&mut config.routing_session_affinity_ttl, |t| t.trim().to_string());
    let win = configured_window_size(config).map(|s| {
        if s.width == LEGACY_DEFAULT_MAIN_WINDOW_WIDTH && s.height == LEGACY_DEFAULT_MAIN_WINDOW_HEIGHT {
            SavedWindowSize { width: DEFAULT_MAIN_WINDOW_WIDTH, height: DEFAULT_MAIN_WINDOW_HEIGHT }
        } else { s }
    });
    changed |= set_if_changed(&mut config.window_width, win.map(|s| s.width));
    changed |= set_if_changed(&mut config.window_height, win.map(|s| s.height));
    if config.window_x.is_some() != config.window_y.is_some() {
        config.window_x = None;
        config.window_y = None;
        changed = true;
    }
    Ok(changed)
}

static GUI_CONFIG_FILE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn lock_gui_config_file() -> std::sync::MutexGuard<'static, ()> {
    GUI_CONFIG_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_private_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn set_toml_opt<V: Into<toml_edit::Value>>(table: &mut toml_edit::Table, key: &str, alias: Option<&str>, val: Option<V>) {
    if let Some(a) = alias { table.remove(a); }
    match val {
        Some(v) => { table.insert(key, toml_edit::value(v)); }
        None => { table.remove(key); }
    }
}

/// Persistent `[webui]` table stored inside `<data_dir>/config.toml` for the
/// standalone headless WebUI server (`ecpa-web`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct WebUiFileConfig {
    pub host: Option<String>,
    pub port: Option<u16>,
    #[serde(alias = "trust_proxy")]
    pub trust_proxy: Option<bool>,
    #[serde(alias = "trusted_proxy_cidrs")]
    pub trusted_proxy_cidrs: Option<String>,
    #[serde(alias = "tls_cert")]
    pub tls_cert: Option<String>,
    #[serde(alias = "tls_key")]
    pub tls_key: Option<String>,
    #[serde(alias = "static_dir")]
    pub static_dir: Option<String>,
    #[serde(alias = "password_hash")]
    pub password_hash: Option<String>,
    #[serde(alias = "session_secret")]
    pub session_secret: Option<String>,
    #[serde(alias = "session_version")]
    pub session_version: Option<u64>,
    #[serde(alias = "session_ttl_hours")]
    pub session_ttl_hours: Option<u64>,
}

#[derive(Default, Deserialize)]
struct ConfigTomlWebUiEnvelope {
    #[serde(default)]
    webui: Option<WebUiFileConfig>,
}

pub fn read_webui_config_from_path(config_path: &Path) -> Result<WebUiFileConfig, String> {
    match fs::read_to_string(config_path) {
        Ok(raw) => {
            let content = strip_utf8_bom(&raw);
            if content.trim().is_empty() { return Ok(WebUiFileConfig::default()); }
            let env: ConfigTomlWebUiEnvelope = toml::from_str(content)
                .map_err(|e| format!("Failed to parse {}: {e}", config_path.display()))?;
            Ok(env.webui.unwrap_or_default())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(WebUiFileConfig::default()),
        Err(e) => Err(format!("Failed to read {}: {e}", config_path.display())),
    }
}

pub fn write_webui_config_to_path(config_path: &Path, webui: &WebUiFileConfig) -> Result<(), String> {
    use toml_edit::{DocumentMut as Document, Item, Table};
    let _guard = lock_gui_config_file();
    let existing = match fs::read_to_string(config_path) {
        Ok(c) => Some(c),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Failed to read {}: {e}", config_path.display())),
    };
    let mut document = match existing.as_deref().map(strip_utf8_bom).filter(|c| !c.trim().is_empty()) {
        Some(c) => c.parse::<Document>().map_err(|e| format!("Failed to parse {}: {e}", config_path.display()))?,
        None => Document::new(),
    };
    let root = document.as_table_mut();
    let mut table = match root.get("webui") {
        Some(Item::Table(t)) => t.clone(),
        _ => Table::new(),
    };
    set_toml_opt(&mut table, "host", None, webui.host.as_deref());
    set_toml_opt(&mut table, "port", None, webui.port.map(i64::from));
    set_toml_opt(&mut table, "trust-proxy", Some("trust_proxy"), webui.trust_proxy);
    for (k, alias, v) in [
        ("trusted-proxy-cidrs", "trusted_proxy_cidrs", webui.trusted_proxy_cidrs.as_deref()),
        ("tls-cert", "tls_cert", webui.tls_cert.as_deref()),
        ("tls-key", "tls_key", webui.tls_key.as_deref()),
        ("static-dir", "static_dir", webui.static_dir.as_deref()),
        ("password-hash", "password_hash", webui.password_hash.as_deref()),
        ("session-secret", "session_secret", webui.session_secret.as_deref()),
    ] {
        set_toml_opt(&mut table, k, Some(alias), v);
    }
    for (k, alias, v) in [
        ("session-version", "session_version", webui.session_version),
        ("session-ttl-hours", "session_ttl_hours", webui.session_ttl_hours),
    ] {
        let converted = v.map(|n| i64::try_from(n).map_err(|_| format!("WebUI {k} exceeds maximum TOML integer"))).transpose()?;
        set_toml_opt(&mut table, k, Some(alias), converted);
    }
    if table.is_empty() { root.remove("webui"); } else { root.insert("webui", Item::Table(table)); }

    let content = document.to_string();
    toml::from_str::<ConfigTomlWebUiEnvelope>(&content).map_err(|e| format!("Failed to validate [webui] configuration: {e}"))?;
    if existing.as_deref() != Some(content.as_str()) {
        write_bytes_directly_inner(config_path, content.as_bytes(), true)?;
    }
    set_private_permissions(config_path);
    Ok(())
}

pub fn write_gui_config(config: &GuiConfigFile) -> Result<(), String> {
    write_gui_config_to_path(config, &gui_config_path()?)
}

pub fn patch_gui_config_fields_on_disk<F: FnOnce(&mut toml_edit::Table)>(config: &GuiConfigFile, patch: F) -> Result<(), String> {
    patch_gui_config_fields_at(config, &gui_config_path()?, patch)
}

pub fn patch_gui_config_fields_at<F: FnOnce(&mut toml_edit::Table)>(
    config: &GuiConfigFile,
    config_path: &Path,
    patch: F,
) -> Result<(), String> {
    let _guard = lock_gui_config_file();
    let Some(existing) = fs::read_to_string(config_path).ok() else {
        return write_gui_config_to_path_unlocked(config, config_path, true);
    };
    let trimmed = strip_utf8_bom(&existing);
    if trimmed.trim().is_empty() {
        return write_gui_config_to_path_unlocked(config, config_path, true);
    }
    let Ok(mut document) = trimmed.parse::<toml_edit::DocumentMut>() else { return Ok(()); };
    let had_ext_net_diff = toml::from_str::<GuiConfigFile>(trimmed).ok().is_some_and(|d| {
        d.host.trim() != config.host.trim() || d.allow_lan != config.allow_lan || d.port != config.port
    });
    patch(document.as_table_mut());
    let content = document.to_string();
    if existing == content { return Ok(()); }
    write_bytes_directly_inner(config_path, content.as_bytes(), !had_ext_net_diff)
}

pub fn write_gui_config_to_path(config: &GuiConfigFile, config_path: &Path) -> Result<(), String> {
    write_gui_config_to_path_inner(config, config_path, true)
}

fn write_gui_config_to_path_inner(config: &GuiConfigFile, config_path: &Path, record_software_write: bool) -> Result<(), String> {
    let _guard = lock_gui_config_file();
    write_gui_config_to_path_unlocked(config, config_path, record_software_write)
}

pub(crate) fn patch_gui_api_keys(config: &GuiConfigFile, root: &mut toml_edit::Table) {
    use toml_edit::{Array, InlineTable, Item, Value as TVal};
    let mut api_keys = Array::new();
    for e in &config.api_keys {
        let mut t = InlineTable::new();
        t.insert("key", TVal::from(e.key.as_str()));
        t.insert("remark", TVal::from(e.remark.as_str()));
        api_keys.push(TVal::InlineTable(t));
    }
    set_codex_table_item(root, "api-keys", Item::Value(TVal::Array(api_keys)));
}

fn write_gui_config_to_path_unlocked(config: &GuiConfigFile, config_path: &Path, record_software_write: bool) -> Result<(), String> {
    use toml_edit::{value, Array, DocumentMut as Document, InlineTable, Item, Value as TVal};
    validate_gui_config(config)?;
    let existing = fs::read_to_string(config_path).ok();
    let mut document = existing
        .as_deref()
        .map(strip_utf8_bom)
        .filter(|c| !c.trim().is_empty())
        .and_then(|c| c.parse::<Document>().ok())
        .unwrap_or_default();
    let root = document.as_table_mut();
    set_toml_opt(root, "management-secret-key-unmanaged", None, config.management_secret_key_unmanaged.then_some(true));
    crate::write_auto_update_settings(root, &config.auto_update)?;
    for (k, cond) in [
        ("usage_statistics_disabled", config.usage_statistics_disabled == Some(true)),
        ("image-generation-user-selected", config.image_generation_user_selected),
    ] {
        if cond { set_codex_table_item(root, k, value(true)); } else { root.remove(k); }
    }
    for (k, item) in [
        ("locale", value(config.locale.as_str())),
        ("port", value(i64::from(config.port))),
        ("allow-lan", value(config.allow_lan)),
        ("host", value(config.host.as_str())),
        ("run-on-startup", value(config.run_on_startup)),
        ("start-core-on-launch", value(config.start_core_on_launch)),
        ("silent-start", value(config.silent_start)),
        ("close-behavior", value(config.close_behavior.as_str())),
        ("default-terminal", value(config.default_terminal.as_str())),
        ("auth-dir", value(config.auth_dir.as_str())),
        ("auth-dir-user-selected", value(config.auth_dir_user_selected)),
        ("management-secret-key", value(config.management_secret_key.as_str())),
        ("debug", value(config.debug)),
        ("commercial-mode", value(config.commercial_mode)),
        ("logging-to-file", value(config.logging_to_file)),
        ("logs-max-total-size-mb", value(i64::from(config.logs_max_total_size_mb))),
        ("error-logs-max-files", value(i64::from(config.error_logs_max_files))),
        ("usage-statistics-enabled", value(config.usage_statistics_enabled)),
        ("redis-usage-queue-retention-seconds", value(i64::from(config.redis_usage_queue_retention_seconds))),
        ("request-log", value(config.request_log)),
        ("plugins-enabled", value(config.plugins_enabled)),
        ("routing-strategy", value(config.routing_strategy.as_str())),
        ("proxy-url", value(config.proxy_url.as_str())),
        ("proxy-override", value(config.proxy_override)),
        ("download-source", value(config.download_source.as_str())),
        ("prefer-gitcode-downloads", value(config.prefer_gitcode_downloads)),
        ("routing-session-affinity", value(config.routing_session_affinity)),
        ("routing-session-affinity-ttl", value(config.routing_session_affinity_ttl.as_str())),
        ("disable-cooling", value(config.disable_cooling)),
        ("request-retry", value(i64::from(config.request_retry))),
        ("max-retry-credentials", value(i64::from(config.max_retry_credentials))),
        ("max-retry-interval", value(config.max_retry_interval)),
        ("transient-error-cooldown-seconds", value(config.transient_error_cooldown_seconds)),
        ("streaming-bootstrap-retries", value(i64::from(config.streaming_bootstrap_retries))),
    ] {
        set_codex_table_item(root, k, item);
    }
    if let Some(rp) = config.reverse_proxy.as_ref() {
        let mut table = match root.get("reverse-proxy") { Some(Item::Table(t)) => t.clone(), _ => toml_edit::Table::new() };
        for (k, v) in [
            ("enabled", value(rp.enabled)),
            ("listen-host", value(rp.listen_host.as_str())),
            ("listen-port", value(i64::from(rp.listen_port))),
            ("target-port", value(i64::from(rp.target_port))),
            ("cert-path", value(rp.cert_path.as_str())),
            ("key-path", value(rp.key_path.as_str())),
        ] {
            table.insert(k, v);
        }
        root.insert("reverse-proxy", Item::Table(table));
    } else {
        root.remove("reverse-proxy");
    }
    for k in ["proxy-mode", "proxy-manual-url", "codex-session-repair-on-launch", "claude-code-working-directory", "claude-code-working-directory-prompt-disabled"] {
        root.remove(k);
    }
    for (k, opt) in [
        ("window-width", config.window_width.map(i64::from)),
        ("window-height", config.window_height.map(i64::from)),
        ("window-x", config.window_x.map(i64::from)),
        ("window-y", config.window_y.map(i64::from)),
    ] {
        if let Some(v) = opt { set_codex_table_item(root, k, value(v)); } else { root.remove(k); }
    }
    patch_gui_api_keys(config, root);
    let mirrors: Array = config.custom_download_mirrors.iter().map(String::as_str).collect();
    set_codex_table_item(root, "custom-download-mirrors", Item::Value(TVal::Array(mirrors)));
    set_codex_table_item(root, "active-custom-download-mirror", value(config.active_custom_download_mirror.as_str()));
    let mut remarks = Array::new();
    for e in &config.api_access_remarks {
        let mut t = InlineTable::new();
        t.insert("provider-section", TVal::from(e.provider_section.as_str()));
        t.insert("api-key-hash", TVal::from(e.api_key_hash.as_str()));
        if !e.record_hash.is_empty() { t.insert("record-hash", TVal::from(e.record_hash.as_str())); }
        t.insert("remark", TVal::from(e.remark.as_str()));
        remarks.push(TVal::InlineTable(t));
    }
    set_codex_table_item(root, "api-access-remarks", Item::Value(TVal::Array(remarks)));

    let content = document.to_string();
    toml::from_str::<GuiConfigFile>(&content).map_err(|e| format!("Failed to validate GUI configuration: {e}"))?;
    if existing.as_deref() == Some(content.as_str()) { return Ok(()); }
    write_bytes_directly_inner(config_path, content.as_bytes(), record_software_write)?;
    set_private_permissions(config_path);
    Ok(())
}

pub fn validate_gui_config(config: &GuiConfigFile) -> Result<(), String> {
    if config.port == 0 {
        return Err("GUI configuration port must be between 1 and 65535".to_string());
    }
    if config.host.chars().any(char::is_control) || !is_valid_listen_host(&config.host) {
        return Err("Invalid GUI configuration host".to_string());
    }
    if config.auth_dir.trim().is_empty() || config.auth_dir.chars().any(char::is_control) {
        return Err("Credentials directory cannot be empty or contain control characters".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        let auth_dir = auth_dir_path_for_core(&config.auth_dir, &core_install_dir()?)?;
        if auth_dir_is_inside_macos_app_bundle(&auth_dir) {
            return Err("OAuth credentials directory cannot be inside a macOS application bundle".to_string());
        }
    }
    for e in &config.api_keys {
        validate_core_api_key(&e.key)?;
        validate_api_key_remark(&e.remark)?;
    }
    let is_hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    for e in &config.api_access_remarks {
        validate_api_access_provider_section(&e.provider_section)?;
        if !is_hex64(&e.api_key_hash) { return Err("Invalid key fingerprint in API access note".to_string()); }
        if !e.record_hash.is_empty() && !is_hex64(&e.record_hash) {
            return Err("Invalid entry fingerprint in API access note".to_string());
        }
        validate_api_key_remark(&e.remark)?;
    }
    if config.management_secret_key.is_empty() {
        validate_management_secret_key(&config.management_secret_key)?;
    } else {
        validate_strong_management_secret_key(&config.management_secret_key)?;
    }
    validate_routing_strategy(config.routing_strategy.trim())?;
    config.auto_update.validate()?;
    if config.proxy_override {
        network_proxy::normalize_optional_proxy_url(&config.proxy_url)?;
    } else if config.proxy_url.chars().any(char::is_control) {
        return Err("Proxy URL cannot contain control characters".to_string());
    }
    for url in &config.custom_download_mirrors {
        if normalize_custom_download_mirror_url(url).as_deref() != Ok(url.as_str()) {
            return Err(format!("Invalid custom download mirror URL: {url}"));
        }
    }
    if config.download_source == VersionDownloadSource::Custom
        && !config.custom_download_mirrors.contains(&config.active_custom_download_mirror)
    {
        return Err("The selected custom download mirror does not exist".to_string());
    }
    if config.routing_session_affinity_ttl.chars().any(char::is_control) {
        return Err("Session affinity TTL cannot contain control characters".to_string());
    }
    if !(1..=3600).contains(&config.redis_usage_queue_retention_seconds) {
        return Err("Redis usage queue retention must be between 1 and 3600 seconds".to_string());
    }
    Ok(())
}

pub fn gui_config_path() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join(GUI_CONFIG_FILE))
}

pub fn legacy_gui_config_path() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join(LEGACY_GUI_CONFIG_FILE))
}
