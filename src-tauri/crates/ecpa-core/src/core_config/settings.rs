use super::*;

pub(crate) fn validate_core_api_key(api_key: &str) -> Result<(), String> {
    if api_key.is_empty() {
        return Err("Authentication key cannot be empty".to_string());
    }
    if !api_key.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
        return Err("Authentication key may contain only visible ASCII characters and cannot contain spaces".to_string());
    }
    if is_example_core_api_key(api_key) {
        return Err("The example authentication key from the kernel template cannot be used".to_string());
    }
    Ok(())
}

pub(crate) fn validate_api_key_remark(remark: &str) -> Result<(), String> {
    if remark.chars().count() > 80 {
        return Err("Key note cannot exceed 80 characters".to_string());
    }
    if remark.chars().any(char::is_control) {
        return Err("Key note cannot contain line breaks or control characters".to_string());
    }
    Ok(())
}

pub(crate) fn validate_api_access_provider_section(section: &str) -> Result<(), String> {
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

pub(crate) fn api_access_key_hash(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| sha256_bytes(value.as_bytes()))
}

pub(crate) fn usage_provider_section(provider: &str) -> Option<&'static str> {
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
    pub(crate) fn api_access_remark_for_source(
        &self,
        provider: &str,
        source: &str,
    ) -> Option<&str> {
        let hash = api_access_key_hash(source)?;
        let preferred_section = usage_provider_section(provider);
        let resolve = |section: Option<&str>| {
            let mut resolved: Option<Option<&str>> = None;
            for entry in self.api_access_remarks.iter().filter(|entry| {
                section.is_none_or(|section| entry.provider_section == section)
                    && entry.api_key_hash == hash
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

        if let Some(section) = preferred_section {
            if let Some(remark) = resolve(Some(section)) {
                return remark;
            }
        }
        resolve(None).flatten()
    }
}

const DEFAULT_API_KEY_PREFIX: &str = "sk-";
const DEFAULT_API_KEY_RANDOM_LEN: usize = 48;
const DEFAULT_API_KEY_CHARSET: &[u8] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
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
        getrandom::fill(&mut buf)
            .map_err(|error| format!("Failed to generate secure API key: {error}"))?;
        for byte in buf {
            let value = usize::from(byte);
            if value >= max_unbiased {
                continue;
            }
            chars.push(DEFAULT_API_KEY_CHARSET[value % DEFAULT_API_KEY_CHARSET.len()] as char);
            remaining -= 1;
            if remaining == 0 {
                break;
            }
        }
    }
    Ok(chars)
}

pub fn generate_management_secret_key() -> Result<String, String> {
    let mut bytes = [0u8; DEFAULT_MANAGEMENT_SECRET_RANDOM_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|error| format!("Failed to generate secure management key: {error}"))?;
    let mut out = String::with_capacity(
        DEFAULT_MANAGEMENT_SECRET_PREFIX.len() + DEFAULT_MANAGEMENT_SECRET_RANDOM_BYTES * 2,
    );
    out.push_str(DEFAULT_MANAGEMENT_SECRET_PREFIX);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

pub(crate) fn mask_management_secret_key(secret_key: &str) -> Option<String> {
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

pub(crate) fn validate_management_secret_key(secret_key: &str) -> Result<(), String> {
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

// A hashed kernel value cannot supply a request credential. If the GUI saved
// an empty key while the kernel still has an enabled key, recover both sides
// to the same usable credential. A disabled kernel stays disabled.
// When no usable plaintext key exists on either side, generate a fresh strong
// random key rather than falling back to the legacy `123456` literal.
pub(crate) fn recover_management_secret(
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

pub(crate) fn normalize_management_secret_key(secret_key: String) -> Result<String, String> {
    let secret_key = secret_key.trim().to_string();
    validate_strong_management_secret_key(&secret_key)?;
    Ok(secret_key)
}

pub(crate) fn is_example_core_api_key(api_key: &str) -> bool {
    let value = api_key.trim();
    value == "your-api-key" || value.starts_with("your-api-key-")
}

pub(crate) fn is_hashed_management_secret_key(secret_key: &str) -> bool {
    let value = secret_key.trim();
    value.starts_with("$2a$")
        || value.starts_with("$2b$")
        || value.starts_with("$2y$")
        || value.starts_with("$argon2")
        || value.starts_with("$scrypt$")
        || value.starts_with("bcrypt:")
        || value.starts_with("argon2:")
        || value.starts_with("argon2id:")
        || value.starts_with("sha256:")
        || value.starts_with("sha512:")
}

pub(crate) fn validate_routing_strategy(strategy: &str) -> Result<(), String> {
    if matches!(strategy, "round-robin" | "weighted-round-robin" | "fill-first") {
        return Ok(());
    }
    Err("Routing strategy supports round-robin, weighted-round-robin, or fill-first".to_string())
}

pub(crate) fn normalize_optional_config_string(
    value: String,
    field_name: &str,
) -> Result<String, String> {
    let value = value.trim().to_string();
    if value.chars().any(char::is_control) {
        return Err(format!("{field_name} cannot contain control characters"));
    }
    Ok(value)
}

pub(crate) fn normalize_session_affinity_ttl(value: String) -> Result<String, String> {
    let value = normalize_optional_config_string(value, "Session affinity TTL")?;
    if value.is_empty() {
        return Ok(value);
    }
    static PART: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"([0-9]+(?:\.[0-9]*)?|\.[0-9]+)(ns|us|µs|μs|ms|s|m|h)").unwrap()
    });
    let text = value.strip_prefix('+').unwrap_or(&value);
    let mut end = 0;
    let mut nanos = 0.0_f64;
    for part in PART.captures_iter(text) {
        let matched = part.get(0).unwrap();
        if matched.start() != end { break; }
        let multiplier = match &part[2] {
            "ns" => 1.0, "us" | "µs" | "μs" => 1_000.0, "ms" => 1_000_000.0,
            "s" => 1_000_000_000.0, "m" => 60_000_000_000.0, "h" => 3_600_000_000_000.0,
            _ => unreachable!(),
        };
        nanos += (part[1].parse::<f64>().unwrap_or(f64::INFINITY) * multiplier).trunc();
        end = matched.end();
    }
    if end != text.len() || nanos <= 0.0 || nanos >= i64::MAX as f64 {
        return Err("Session affinity TTL must be a positive duration such as 30m or 1h30m; leave it blank to use the core default".to_string());
    }
    Ok(if nanos < 1_000_000_000.0 { "1s".to_string() } else { value })
}

pub(crate) fn normalize_core_tls_settings(
    settings: CoreTlsSettings,
) -> Result<CoreTlsSettings, String> {
    let cert = normalize_optional_config_string(settings.cert, "TLS certificate path")?;
    let key = normalize_optional_config_string(settings.key, "TLS private key path")?;
    if settings.enabled && (cert.is_empty() || key.is_empty()) {
        return Err(
            "TLS is enabled, so both the certificate and private key paths are required"
                .to_string(),
        );
    }
    Ok(CoreTlsSettings {
        enabled: settings.enabled,
        cert,
        key,
    })
}

#[cfg(test)]
pub(crate) fn core_loopback_origin(port: u16, tls_enabled: bool) -> String {
    core_origin("127.0.0.1", port, tls_enabled)
}

pub(crate) fn core_connect_host(listen_host: &str) -> String {
    let host = listen_host
        .trim()
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or_else(|| listen_host.trim());
    match host {
        "" | "0.0.0.0" => "127.0.0.1".to_string(),
        "::" => "::1".to_string(),
        _ => host.to_string(),
    }
}

pub(crate) fn core_origin(listen_host: &str, port: u16, tls_enabled: bool) -> String {
    let scheme = if tls_enabled { "https" } else { "http" };
    let host = core_connect_host(listen_host);
    let url_host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    format!("{scheme}://{url_host}:{port}")
}

pub(crate) fn managed_core_tls_enabled() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        current_core_tls_settings()
            .map(|settings| settings.enabled)
            .unwrap_or(false)
    }
}

pub(crate) fn managed_core_loopback_origin(port: u16) -> String {
    if let Ok(origin) = crate::remote_cpa::AGENT_ORIGIN.try_with(Clone::clone) { return origin; }
    #[cfg(test)]
    {
        core_loopback_origin(port, false)
    }
    #[cfg(not(test))]
    {
        let host = read_installed_core_config_settings()
            .map(|settings| settings.host)
            .unwrap_or_else(|_| "127.0.0.1".to_string());
        core_origin(&host, port, managed_core_tls_enabled())
    }
}

pub(crate) fn config_update_error_with_rollback(
    error: String,
    rollback_error: Option<String>,
) -> String {
    match rollback_error {
        Some(rollback_error) => format!("{error}; failed to roll back kernel configuration: {rollback_error}"),
        None => error,
    }
}

pub(crate) fn merge_core_config_yaml(
    template: &str,
    current: Option<&str>,
    config: &GuiConfigFile,
) -> Result<String, String> {
    let base = match current {
        Some(current) => {
            let template_document: serde_norway::Value = serde_norway::from_str(template)
                .map_err(|error| format!("Failed to parse kernel configuration template: {error}"))?;
            if core_config_uses_v8(&template_document) {
                migrate_legacy_core_config_to_v8(template, current)?
            } else {
                current.to_string()
            }
        }
        None => {
            // Only new configurations omit template plugin instances. No scan or
            // cleanup is performed for existing installations.
            let file = template.parse::<yaml_edit::YamlFile>()
                .map_err(|error| format!("Failed to parse kernel configuration template: {error}"))?;
            let root = file.document().and_then(|document| document.as_mapping())
                .ok_or_else(|| "Kernel configuration template root must be a YAML mapping".to_string())?;
            if let Some(value) = root.get("plugins") {
                if let Some(plugins) = value.as_mapping() {
                    plugins.remove("configs");
                }
            }
            merge_core_config_fields(&file.to_string(), None)?
        },
    };
    // Old mirrored values may be stale after a kernel upgrade. Only an explicit
    // software-side opt-out should disable statistics when starting the kernel.
    let mut startup_config = config.clone();
    // Preserve an explicit kernel choice, including false (cooling enabled).
    // Read the existing file before template migration can inject defaults.
    if let Some(current) = current {
        let document: serde_norway::Value = serde_norway::from_str(current)
            .map_err(|error| format!("Failed to parse kernel configuration: {error}"))?;
        startup_config.disable_cooling = core_config_settings_from_value(&document)?.disable_cooling;
        let transient_error_cooldown_seconds = document.as_mapping().and_then(|root| {
            nested_yaml_value(root, &["routing", "cooldown", "transient-error-cooldown-seconds"])
                .or_else(|| nested_yaml_value(root, &["transient-error-cooldown-seconds"]))
        });
        if let Some(value) = transient_error_cooldown_seconds {
            startup_config.transient_error_cooldown_seconds = value
                .as_i64()
                .ok_or_else(|| "transient-error-cooldown-seconds must be an integer".to_string())?;
        }
    }
    startup_config.usage_statistics_enabled = config.usage_statistics_disabled != Some(true);
    let managed = apply_gui_managed_settings(&base, &startup_config)?;
    let codex_compatibility_config = current
        .and_then(|content| serde_norway::from_str::<serde_norway::Value>(content).ok());
    let managed = patch_core_yaml_document(&managed, |document| {
        for field in ["enable-apply-patch", "optimize-multi-agent-v2"] {
            let explicitly_configured = codex_compatibility_config
                .as_ref()
                .and_then(serde_norway::Value::as_mapping)
                .is_some_and(|root| [
                    vec!["client", "codex", field],
                    vec!["oauth", "providers", "codex", field],
                    vec!["providers", "codex", field],
                    vec!["codex", field],
                ].iter().any(|path| nested_yaml_value(root, path).is_some()));
            if !explicitly_configured {
                set_core_yaml_schema_value(document, &["client", "codex", field], &["client", "codex", field], serde_norway::Value::Bool(true))?;
            }
        }
        if config.image_generation_user_selected { return Ok(false); }
        let Some(root) = document.as_mapping() else { return Ok(false); };
        let has_codex_keys = nested_yaml_value(root, &["api-keys", "codex"])
            .and_then(serde_norway::Value::as_sequence)
            .is_some_and(|groups| groups.iter().any(|group| {
                group.get("keys").and_then(serde_norway::Value::as_sequence)
                    .is_some_and(|keys| !keys.is_empty())
            }))
            || yaml_mapping_value(root, "codex-api-key")
                .and_then(serde_norway::Value::as_sequence)
                .is_some_and(|keys| !keys.is_empty());
        let image_mode = nested_yaml_value(root, &["multimedia", "disable-image-generation"])
            .or_else(|| yaml_mapping_value(root, "disable-image-generation"));
        let auto_injects = image_mode.is_none_or(|value| {
            value.is_null() || value.as_bool() == Some(false)
                || value.as_str().is_some_and(|mode| {
                    matches!(mode.trim().to_ascii_lowercase().as_str(), "" | "false" | "0" | "off" | "no")
                })
        });
        if !has_codex_keys || !auto_injects { return Ok(false); }
        set_core_yaml_schema_value(
            document,
            &["disable-image-generation"],
            &["multimedia", "disable-image-generation"],
            serde_norway::Value::String("chat".into()),
        )
    })?.unwrap_or(managed);
    sanitize_unsupported_provider_disabled_yaml(&managed)
}

pub(crate) fn merge_core_config_fields(
    template: &str,
    current: Option<&str>,
) -> Result<String, String> {
    let current_value = current
        .map(|current| {
            let current = serde_norway::from_str::<serde_norway::Value>(current)
                .map_err(|err| format!("Failed to parse existing kernel configuration; writing stopped to prevent configuration loss: {err}"))?;
            if !current.is_mapping() {
                return Err("Existing kernel configuration root must be a YAML mapping; writing stopped".to_string());
            }
            Ok(current)
        })
        .transpose()?;
    merge_core_config_value(template, current_value)
}

pub(crate) fn merge_core_config_value(
    template: &str,
    current: Option<serde_norway::Value>,
) -> Result<String, String> {
    let template_value = serde_norway::from_str::<serde_norway::Value>(template)
        .map_err(|err| format!("Failed to parse kernel configuration template: {err}"))?;
    if !template_value.is_mapping() {
        return Err("Kernel configuration template root must be a YAML mapping".to_string());
    }
    let mut merged = template_value.clone();

    if let Some(current) = current {
        merge_yaml_values(&mut merged, current);
    }

    let rendered = render_yaml_value_changes(template, &template_value, &merged)?;
    let rendered_value = serde_norway::from_str::<serde_norway::Value>(&rendered)
        .map_err(|err| format!("Failed to validate migrated kernel configuration: {err}"))?;
    if !rendered_value.is_mapping() {
        return Err("Migrated kernel configuration root must be a YAML mapping".to_string());
    }
    Ok(rendered)
}

pub(crate) fn patch_core_network_yaml(
    content: &str,
    config: &GuiConfigFile,
) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |document| {
        let original = document.clone();
        apply_network_settings(document, config)?;
        Ok(*document != original)
    })
}

pub(crate) fn patch_core_network_routing_yaml(
    content: &str,
    config: &GuiConfigFile,
) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |document| {
        let original = document.clone();
        apply_network_settings(document, config)?;
        set_core_yaml_schema_value(
            document,
            &["proxy-url"],
            &["requests", "proxy-url"],
            serde_norway::Value::String(config.proxy_url.clone()),
        )?;
        set_core_yaml_nested_value(
            document,
            "routing",
            "session-affinity",
            serde_norway::Value::Bool(config.routing_session_affinity),
        )?;
        set_core_yaml_nested_value(
            document,
            "routing",
            "session-affinity-ttl",
            serde_norway::Value::String(config.routing_session_affinity_ttl.clone()),
        )?;
        set_core_yaml_schema_value(
            document,
            &["disable-cooling"],
            &["routing", "cooldown", "disable-cooling"],
            serde_norway::Value::Bool(config.disable_cooling),
        )?;
        set_core_yaml_schema_value(
            document,
            &["transient-error-cooldown-seconds"],
            &["routing", "cooldown", "transient-error-cooldown-seconds"],
            serde_norway::to_value(config.transient_error_cooldown_seconds)
                .map_err(|err| format!("Failed to serialize transient error cooldown: {err}"))?,
        )?;
        set_core_yaml_schema_value(
            document,
            &["request-retry"],
            &["routing", "retry", "request-retry"],
            serde_norway::to_value(config.request_retry)
                .map_err(|err| format!("Failed to serialize request retry count: {err}"))?,
        )?;
        set_core_yaml_schema_value(
            document,
            &["max-retry-credentials"],
            &["routing", "retry", "max-retry-credentials"],
            serde_norway::to_value(config.max_retry_credentials)
                .map_err(|err| format!("Failed to serialize maximum retry credentials: {err}"))?,
        )?;
        set_core_yaml_schema_value(
            document,
            &["max-retry-interval"],
            &["routing", "retry", "max-retry-interval"],
            serde_norway::to_value(config.max_retry_interval)
                .map_err(|err| format!("Failed to serialize maximum retry interval: {err}"))?,
        )?;
        set_core_yaml_schema_value(
            document,
            &["streaming", "bootstrap-retries"],
            &["requests", "streaming", "bootstrap-retries"],
            serde_norway::to_value(config.streaming_bootstrap_retries)
                .map_err(|err| format!("Failed to serialize streaming bootstrap retry count: {err}"))?,
        )?;
        Ok(*document != original)
    })
}

pub(crate) fn patch_core_network_endpoint_yaml(
    content: &str,
    config: &GuiConfigFile,
) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |document| {
        let original = document.clone();
        apply_network_settings(document, config)?;
        set_core_yaml_schema_value(
            document,
            &["proxy-url"],
            &["requests", "proxy-url"],
            serde_norway::Value::String(config.proxy_url.clone()),
        )?;
        Ok(*document != original)
    })
}

pub(crate) fn patch_core_retry_yaml(
    content: &str,
    config: &GuiConfigFile,
) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |document| {
        let original = document.clone();
        set_core_yaml_schema_value(
            document,
            &["disable-cooling"],
            &["routing", "cooldown", "disable-cooling"],
            serde_norway::Value::Bool(config.disable_cooling),
        )?;
        set_core_yaml_schema_value(
            document,
            &["transient-error-cooldown-seconds"],
            &["routing", "cooldown", "transient-error-cooldown-seconds"],
            serde_norway::to_value(config.transient_error_cooldown_seconds)
                .map_err(|err| format!("Failed to serialize transient error cooldown: {err}"))?,
        )?;
        set_core_yaml_schema_value(
            document,
            &["request-retry"],
            &["routing", "retry", "request-retry"],
            serde_norway::to_value(config.request_retry).map_err(|err| err.to_string())?,
        )?;
        set_core_yaml_schema_value(
            document,
            &["max-retry-credentials"],
            &["routing", "retry", "max-retry-credentials"],
            serde_norway::to_value(config.max_retry_credentials).map_err(|err| err.to_string())?,
        )?;
        set_core_yaml_schema_value(
            document,
            &["max-retry-interval"],
            &["routing", "retry", "max-retry-interval"],
            serde_norway::to_value(config.max_retry_interval).map_err(|err| err.to_string())?,
        )?;
        set_core_yaml_schema_value(
            document,
            &["streaming", "bootstrap-retries"],
            &["requests", "streaming", "bootstrap-retries"],
            serde_norway::to_value(config.streaming_bootstrap_retries)
                .map_err(|err| err.to_string())?,
        )?;
        Ok(*document != original)
    })
}

pub(crate) fn patch_core_session_routing_yaml(
    content: &str,
    config: &GuiConfigFile,
) -> Result<Option<String>, String> {
    patch_core_yaml_document(content, |document| {
        let original = document.clone();
        set_core_yaml_nested_value(
            document,
            "routing",
            "session-affinity",
            serde_norway::Value::Bool(config.routing_session_affinity),
        )?;
        set_core_yaml_nested_value(
            document,
            "routing",
            "session-affinity-ttl",
            serde_norway::Value::String(config.routing_session_affinity_ttl.clone()),
        )?;
        Ok(*document != original)
    })
}

pub(crate) fn merge_yaml_values(base: &mut serde_norway::Value, current: serde_norway::Value) {
    match (base, current) {
        (
            serde_norway::Value::Mapping(base_mapping),
            serde_norway::Value::Mapping(current_mapping),
        ) => {
            for (key, current_value) in current_mapping {
                if let Some(base_value) = base_mapping.get_mut(&key) {
                    merge_yaml_values(base_value, current_value);
                } else {
                    base_mapping.insert(key, current_value);
                }
            }
        }
        (base, current) => *base = current,
    }
}

pub(crate) fn apply_network_settings(
    document: &mut serde_norway::Value,
    config: &GuiConfigFile,
) -> Result<(), String> {
    let host = config.host.trim();
    set_core_yaml_schema_value(
        document,
        &["host"],
        &["server", "host"],
        serde_norway::Value::String(host.to_string()),
    )?;
    set_core_yaml_schema_value(
        document,
        &["port"],
        &["server", "port"],
        serde_norway::to_value(config.port).map_err(|err| format!("Failed to serialize kernel port: {err}"))?,
    )?;
    Ok(())
}

pub(crate) fn apply_gui_managed_settings(
    content: &str,
    config: &GuiConfigFile,
) -> Result<String, String> {
    let host = config.host.trim();
    let updated = patch_core_yaml_document(content, |document| {
        let mut changed = false;
        changed |= set_core_yaml_schema_value(
            document,
            &["host"],
            &["server", "host"],
            serde_norway::Value::String(host.to_string()),
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["port"],
            &["server", "port"],
            serde_norway::to_value(config.port)
                .map_err(|err| format!("Failed to serialize kernel port: {err}"))?,
        )?;
        changed |= set_core_yaml_auth_dir(document, &config.auth_dir)?;
        changed |= set_core_yaml_schema_value(
            document,
            &["debug"],
            &["observability", "logs", "debug"],
            serde_norway::Value::Bool(config.debug),
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["commercial-mode"],
            &["server", "commercial-mode"],
            serde_norway::Value::Bool(config.commercial_mode),
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["logging-to-file"],
            &["observability", "logs", "logging-to-file"],
            serde_norway::Value::Bool(config.logging_to_file),
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["logs-max-total-size-mb"],
            &["observability", "logs", "logs-max-total-size-mb"],
            serde_norway::to_value(config.logs_max_total_size_mb)
                .map_err(|err| format!("Failed to serialize log size limit: {err}"))?,
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["error-logs-max-files"],
            &["observability", "logs", "error-logs-max-files"],
            serde_norway::to_value(config.error_logs_max_files)
                .map_err(|err| format!("Failed to serialize error log retention count: {err}"))?,
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["usage-statistics-enabled"],
            &["observability", "usage", "usage-statistics-enabled"],
            serde_norway::Value::Bool(config.usage_statistics_enabled),
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["redis-usage-queue-retention-seconds"],
            &["observability", "usage", "redis-usage-queue-retention-seconds"],
            serde_norway::to_value(config.redis_usage_queue_retention_seconds)
                .map_err(|err| format!("Failed to serialize Redis usage queue retention: {err}"))?,
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["request-log"],
            &["observability", "logs", "request-log"],
            serde_norway::Value::Bool(config.request_log),
        )?;
        // v8 kernels persist this credential as a bcrypt/argon2 hash after a
        // successful start. It is already the canonical value the kernel
        // expects; replacing it with the GUI plaintext needlessly enters the
        // format-preserving YAML editor and can produce a duplicate top-level
        // `management` mapping for some valid config layouts.
        let stored_management_key = document
            .as_mapping()
            .and_then(|root| nested_yaml_value(root, &["management", "secret-key"]))
            .or_else(|| {
                document.as_mapping().and_then(|root| {
                    nested_yaml_value(root, &["remote-management", "secret-key"])
                })
            });
        if !stored_management_key
            .and_then(serde_norway::Value::as_str)
            .is_some_and(is_hashed_management_secret_key)
        {
            changed |= set_core_yaml_schema_value(
                document,
                &["remote-management", "secret-key"],
                &["management", "secret-key"],
                serde_norway::Value::String(config.management_secret_key.clone()),
            )?;
        }
        changed |= set_core_yaml_nested_value(
            document,
            "plugins",
            "enabled",
            serde_norway::Value::Bool(config.plugins_enabled),
        )?;
        changed |= set_core_yaml_nested_value(
            document,
            "routing",
            "strategy",
            serde_norway::Value::String(config.routing_strategy.clone()),
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["proxy-url"],
            &["requests", "proxy-url"],
            serde_norway::Value::String(config.proxy_url.clone()),
        )?;
        changed |= set_core_yaml_nested_value(
            document,
            "routing",
            "session-affinity",
            serde_norway::Value::Bool(config.routing_session_affinity),
        )?;
        changed |= set_core_yaml_nested_value(
            document,
            "routing",
            "session-affinity-ttl",
            serde_norway::Value::String(config.routing_session_affinity_ttl.clone()),
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["disable-cooling"],
            &["routing", "cooldown", "disable-cooling"],
            serde_norway::Value::Bool(config.disable_cooling),
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["transient-error-cooldown-seconds"],
            &["routing", "cooldown", "transient-error-cooldown-seconds"],
            serde_norway::to_value(config.transient_error_cooldown_seconds)
                .map_err(|err| format!("Failed to serialize transient error cooldown: {err}"))?,
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["request-retry"],
            &["routing", "retry", "request-retry"],
            serde_norway::to_value(config.request_retry)
                .map_err(|err| format!("Failed to serialize request retry count: {err}"))?,
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["max-retry-credentials"],
            &["routing", "retry", "max-retry-credentials"],
            serde_norway::to_value(config.max_retry_credentials)
                .map_err(|err| format!("Failed to serialize maximum retry credentials: {err}"))?,
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["max-retry-interval"],
            &["routing", "retry", "max-retry-interval"],
            serde_norway::to_value(config.max_retry_interval)
                .map_err(|err| format!("Failed to serialize maximum retry interval: {err}"))?,
        )?;
        changed |= set_core_yaml_schema_value(
            document,
            &["streaming", "bootstrap-retries"],
            &["requests", "streaming", "bootstrap-retries"],
            serde_norway::to_value(config.streaming_bootstrap_retries)
                .map_err(|err| format!("Failed to serialize streaming bootstrap retry count: {err}"))?,
        )?;
        Ok(changed)
    })?
    .unwrap_or_else(|| content.to_string());

    let updated = patch_core_api_keys_yaml(&updated, &gui_api_key_values(&config.api_keys))?;
    serde_norway::from_str::<serde_norway::Value>(&updated)
        .map_err(|err| format!("Failed to validate kernel startup configuration: {err}"))?;
    Ok(updated)
}

pub(crate) fn write_bytes_directly(path: &Path, content: &[u8]) -> Result<(), String> {
    write_bytes_directly_inner(path, content, true)
}

fn write_bytes_directly_inner(
    path: &Path,
    content: &[u8],
    record_software_write: bool,
) -> Result<(), String> {
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory)
        .map_err(|error| format!("Failed to create configuration directory {}: {error}", path_to_string(directory)))?;

    let write_result = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(content)?;
        file.set_len(content.len() as u64)?;
        file.sync_all()
    })();

    write_result.map_err(|error| format!("Failed to write configuration directly {}: {error}", path_to_string(path)))?;
    if record_software_write {
        remember_software_write(path, content);
    }
    Ok(())
}

pub(crate) fn write_bytes_atomically(path: &Path, content: &[u8]) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory)
        .map_err(|error| format!("Failed to create configuration directory {}: {error}", path_to_string(directory)))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.yaml");
    let temporary_path = directory.join(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));

    let write_result = (|| -> io::Result<()> {
        let mut file = File::create(&temporary_path)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        replace_file_atomically(&temporary_path, path)
    })();

    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary_path);
        return Err(format!(
            "Failed to write configuration atomically {}: {error}",
            path_to_string(path)
        ));
    }

    remember_software_write(path, content);

    Ok(())
}

pub(crate) fn normalized_config_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

pub(crate) fn remember_software_write(path: &Path, content: &[u8]) {
    if let Ok(mut hashes) = CONFIG_WRITE_HASHES.lock() {
        hashes.insert(normalized_config_path(path), sha256_bytes(content));
    }
}

pub(crate) fn consume_software_write(path: &Path) -> bool {
    let Ok(content) = fs::read(path) else {
        return false;
    };
    let key = normalized_config_path(path);
    let hash = sha256_bytes(&content);
    let Ok(mut hashes) = CONFIG_WRITE_HASHES.lock() else {
        return false;
    };
    hashes
        .remove(&key)
        .is_some_and(|expected_hash| expected_hash == hash)
}

#[cfg(test)]
pub(crate) fn write_yaml_if_changed(path: &Path, content: &str) -> Result<bool, String> {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(false);
    }

    write_bytes_atomically(path, content.as_bytes())?;

    Ok(true)
}

pub(crate) fn write_core_config_if_changed(path: &Path, content: &str) -> Result<bool, String> {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(false);
    }
    write_bytes_directly(path, content.as_bytes())?;
    Ok(true)
}

#[cfg(not(windows))]
pub(crate) fn replace_file_atomically(
    temporary_path: &Path,
    destination_path: &Path,
) -> io::Result<()> {
    fs::rename(temporary_path, destination_path)
}

#[cfg(windows)]
pub(crate) fn retry_windows_file_replace(
    mut replace: impl FnMut() -> io::Result<()>,
    mut wait: impl FnMut(Duration),
) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
        ERROR_UNABLE_TO_REMOVE_REPLACED,
    };

    let mut delays = [50, 100, 200, 400, 800].into_iter();
    loop {
        match replace() {
            Ok(()) => return Ok(()),
            Err(error) => {
                let retryable = matches!(
                    error.raw_os_error().map(|code| code as u32),
                    Some(
                        ERROR_ACCESS_DENIED
                            | ERROR_LOCK_VIOLATION
                            | ERROR_SHARING_VIOLATION
                            | ERROR_UNABLE_TO_REMOVE_REPLACED
                    )
                );
                if retryable {
                    if let Some(delay) = delays.next() {
                        wait(Duration::from_millis(delay));
                        continue;
                    }
                }
                return Err(error);
            }
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) fn is_wsl_path(path: &Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let unc = normalized
        .strip_prefix("\\\\?\\unc\\")
        .or_else(|| normalized.strip_prefix("\\\\"));
    unc.and_then(|value| value.split_once('\\'))
        .is_some_and(|(server, share)| {
            (server.eq_ignore_ascii_case("wsl$") || server.eq_ignore_ascii_case("wsl.localhost"))
                && !share.split('\\').next().unwrap_or_default().is_empty()
        })
}

#[cfg(windows)]
pub(crate) fn replace_file_atomically(
    temporary_path: &Path,
    destination_path: &Path,
) -> io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{Foundation::ERROR_NOT_SUPPORTED, Storage::FileSystem::ReplaceFileW};

    let destination = destination_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let replacement = temporary_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    retry_windows_file_replace(
        || {
            if is_wsl_path(destination_path) || !destination_path.exists() {
                return fs::rename(temporary_path, destination_path);
            }
            let replaced = unsafe {
                ReplaceFileW(
                    destination.as_ptr(),
                    replacement.as_ptr(),
                    ptr::null(),
                    0,
                    ptr::null(),
                    ptr::null(),
                )
            };
            if replaced == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NOT_SUPPORTED as i32) {
                    return fs::rename(temporary_path, destination_path);
                }
                return Err(error);
            }
            Ok(())
        },
        thread::sleep,
    )
}

pub(crate) fn fixed_oauth_dir() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join(OAUTH_DIR_NAME))
}

pub(crate) fn auth_dir_path_for_core(auth_dir: &str, install_dir: &Path) -> Result<PathBuf, String> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let user_home = env::var_os(variable).filter(|value| !value.is_empty()).map(PathBuf::from);
    auth_dir_path_for_core_with_home(auth_dir, install_dir, user_home.as_deref())
}

pub(crate) fn auth_dir_path_for_core_with_home(
    auth_dir: &str,
    install_dir: &Path,
    user_home: Option<&Path>,
) -> Result<PathBuf, String> {
    let auth_dir = if auth_dir.is_empty() { "~/.cli-proxy-api" } else { auth_dir };
    let path = if let Some(remainder) = auth_dir.strip_prefix('~') {
        let home = user_home.ok_or_else(|| "Unable to determine user home for credentials directory".to_string())?;
        home.join(remainder.trim_start_matches(['/', '\\']).replace('\\', "/"))
    } else {
        PathBuf::from(auth_dir)
    };
    Ok(resolve_core_relative_path(&path, install_dir))
}

fn resolve_core_relative_path(path: &Path, install_dir: &Path) -> PathBuf {
    normalize_path_lexically(&if path.is_absolute() {
        path.to_path_buf()
    } else {
        install_dir.join(path)
    })
}

pub(crate) fn core_logs_dir_path(auth_dir: &str, install_dir: &Path) -> Result<PathBuf, String> {
    let writable_base = ["WRITABLE_PATH", "writable_path"].into_iter().find_map(|key| {
        env::var(key).ok().filter(|value| !value.trim().is_empty())
    });
    core_logs_dir_path_with_base(auth_dir, install_dir, writable_base.as_deref())
}

pub(crate) fn core_logs_dir_path_with_base(
    auth_dir: &str,
    install_dir: &Path,
    writable_base: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(base) = writable_base.map(str::trim).filter(|base| !base.is_empty()) {
        return Ok(resolve_core_relative_path(&Path::new(base).join("logs"), install_dir));
    }
    let local_logs = install_dir.join("logs");
    if directory_is_writable(&local_logs) {
        return Ok(normalize_path_lexically(&local_logs));
    }
    Ok(auth_dir_path_for_core(auth_dir, install_dir)?.join("logs"))
}

fn directory_is_writable(path: &Path) -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    if !path.is_dir() {
        return false;
    }
    let probe = path.join(format!(
        ".cpa-gui-log-probe-{}-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let Ok(file) = File::options().write(true).create_new(true).open(&probe) else {
        return false;
    };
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
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) {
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
pub(crate) fn auth_dir_is_inside_macos_app_bundle(path: &Path) -> bool {
    let normalized = normalize_path_lexically(path);
    let mut previous_component_was_app = false;
    for component in normalized.components() {
        let Component::Normal(name) = component else {
            previous_component_was_app = false;
            continue;
        };
        if previous_component_was_app && name == std::ffi::OsStr::new("Contents") {
            return true;
        }
        previous_component_was_app = Path::new(name)
            .extension()
            .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("app"));
    }
    false
}

#[cfg(any(target_os = "macos", test))]
fn copy_auth_file_atomically(source: &Path, destination: &Path) -> Result<(), String> {
    match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(format!(
                    "OAuth migration target is not a regular file: {}",
                    path_to_string(destination)
                ));
            }
            let source_bytes = fs::read(source).map_err(|error| {
                format!("Failed to read old OAuth file {}: {error}", path_to_string(source))
            })?;
            let destination_bytes = fs::read(destination).map_err(|error| {
                format!(
                    "Failed to read existing OAuth file {}: {error}",
                    path_to_string(destination)
                )
            })?;
            if source_bytes == destination_bytes {
                return Ok(());
            }
            return Err(format!(
                "OAuth migration target already contains different content and was not overwritten: {}",
                path_to_string(destination)
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Failed to check OAuth migration target {}: {error}",
                path_to_string(destination)
            ));
        }
    }

    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let directory = destination.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory).map_err(|error| {
        format!(
            "Failed to create OAuth migration directory {}: {error}",
            path_to_string(directory)
        )
    })?;
    let file_name = destination
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_else(|| "oauth".into());
    let temporary_path = directory.join(format!(
        ".{file_name}.migration.{}.{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));

    let copy_result = (|| -> io::Result<()> {
        fs::copy(source, &temporary_path)?;
        let temporary_file = fs::OpenOptions::new().write(true).open(&temporary_path)?;
        temporary_file.sync_all()?;
        drop(temporary_file);
        fs::rename(&temporary_path, destination)
    })();
    if let Err(error) = copy_result {
        let _ = fs::remove_file(&temporary_path);
        return Err(format!(
            "Failed to copy OAuth file {} -> {}: {error}",
            path_to_string(source),
            path_to_string(destination)
        ));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn copy_auth_directory(source: &Path, destination: &Path) -> Result<(), String> {
    let source_metadata = match fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return fs::create_dir_all(destination).map_err(|create_error| {
                format!(
                    "Failed to create OAuth directory {}: {create_error}",
                    path_to_string(destination)
                )
            });
        }
        Err(error) => {
            return Err(format!(
                "Failed to check old OAuth directory {}: {error}",
                path_to_string(source)
            ));
        }
    };
    if source_metadata.file_type().is_symlink() || !source_metadata.is_dir() {
        return Err(format!(
            "Old OAuth path is not a regular directory: {}",
            path_to_string(source)
        ));
    }

    match fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(format!(
                "OAuth migration target is not a regular directory: {}",
                path_to_string(destination)
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(destination).map_err(|create_error| {
                format!(
                    "Failed to create OAuth migration directory {}: {create_error}",
                    path_to_string(destination)
                )
            })?;
        }
        Err(error) => {
            return Err(format!(
                "Failed to check OAuth migration directory {}: {error}",
                path_to_string(destination)
            ));
        }
    }

    for entry in fs::read_dir(source)
        .map_err(|error| format!("Failed to read old OAuth directory {}: {error}", path_to_string(source)))?
    {
        let entry = entry.map_err(|error| {
            format!(
                "Failed to read old OAuth directory entry {}: {error}",
                path_to_string(source)
            )
        })?;
        let file_type = entry.file_type().map_err(|error| {
            format!(
                "Failed to check old OAuth directory entry {}: {error}",
                path_to_string(&entry.path())
            )
        })?;
        if file_type.is_symlink() {
            return Err(format!(
                "OAuth migration does not accept symbolic links: {}",
                path_to_string(&entry.path())
            ));
        }
        let target = destination.join(entry.file_name());
        if file_type.is_dir() {
            copy_auth_directory(&entry.path(), &target)?;
        } else if file_type.is_file() {
            copy_auth_file_atomically(&entry.path(), &target)?;
        } else {
            return Err(format!(
                "OAuth migration does not support this file type: {}",
                path_to_string(&entry.path())
            ));
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn migrate_auth_dir_from_macos_app_bundle(
    config: &mut GuiConfigFile,
    install_dir: &Path,
    persistent_auth_dir: &Path,
) -> Result<bool, String> {
    let source = auth_dir_path_for_core(&config.auth_dir, install_dir)?;
    if !auth_dir_is_inside_macos_app_bundle(&source) {
        return Ok(false);
    }
    let destination = normalize_path_lexically(persistent_auth_dir);
    if auth_dir_is_inside_macos_app_bundle(&destination) {
        return Err(format!(
            "OAuth persistence directory cannot be inside a macOS application bundle: {}",
            path_to_string(&destination)
        ));
    }

    let source_is_empty = match fs::symlink_metadata(&source) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => fs::read_dir(&source)
            .and_then(|mut entries| entries.next().transpose())
            .map_err(|error| format!("Failed to inspect OAuth directory {}: {error}", path_to_string(&source)))?
            .is_none(),
        Ok(_) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => {
            return Err(format!(
                "Failed to check old OAuth directory {}: {error}",
                path_to_string(&source)
            ));
        }
    };
    let migration_source = if source_is_empty {
        source
            .ancestors()
            .find_map(|directory| {
                if directory.file_name()? != std::ffi::OsStr::new("Contents") {
                    return None;
                }
                let app = directory.parent()?;
                if !app.extension()?.to_string_lossy().eq_ignore_ascii_case("app") {
                    return None;
                }
                Some(
                    app.parent()?
                        .join(".EasyCLIProxyAPI.app.update-backup")
                        .join(source.strip_prefix(app).ok()?),
                )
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
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "Failed to inspect OAuth directory {}: {error}",
                path_to_string(path)
            ));
        }
    };
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("Failed to inspect OAuth directory entry: {error}"))?;
        let file_type = entry
            .file_type()
            .map_err(|error| format!("Failed to inspect OAuth file type: {error}"))?;
        if (file_type.is_file() || file_type.is_symlink())
            && entry
                .path()
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn recover_relative_oauth_dir(
    config: &mut GuiConfigFile,
    install_dir: &Path,
    persistent_auth_dir: &Path,
) -> Result<bool, String> {
    let current_auth_dir = auth_dir_path_for_core(&config.auth_dir, install_dir)?;
    if current_auth_dir != normalize_path_lexically(&install_dir.join(OAUTH_DIR_NAME)) {
        return Ok(false);
    }
    if auth_directory_has_json_files(&current_auth_dir)?
        || !auth_directory_has_json_files(persistent_auth_dir)?
    {
        return Ok(false);
    }
    config.auth_dir = DEFAULT_AUTH_DIR.to_string();
    Ok(true)
}

pub(crate) fn migrate_auth_dir_at(
    config: &mut GuiConfigFile,
    install_dir: &Path,
    persistent_auth_dir: &Path,
) -> Result<bool, String> {
    let mut candidate = config.clone();
    #[cfg(target_os = "macos")]
    let migrated =
        migrate_auth_dir_from_macos_app_bundle(&mut candidate, install_dir, persistent_auth_dir)?;
    #[cfg(not(target_os = "macos"))]
    let migrated = false;
    let recovered = recover_relative_oauth_dir(&mut candidate, install_dir, persistent_auth_dir)?;
    if migrated || recovered {
        patch_core_auth_dir_at(&install_dir.join(CORE_CONFIG_FILE), &candidate.auth_dir)
            .map_err(|error| format!("Failed to update kernel OAuth directory: {error}"))?;
        *config = candidate;
    }
    Ok(migrated || recovered)
}

pub(crate) fn should_import_core_api_keys(
    had_existing_gui_config: bool,
    core_api_keys: &[String],
) -> bool {
    had_existing_gui_config || !core_api_keys.is_empty()
}

pub(crate) fn file_modified_time(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

pub(crate) fn strip_utf8_bom(content: &str) -> &str {
    content.strip_prefix('\u{feff}').unwrap_or(content)
}

pub(crate) fn patch_core_yaml_from_gui_config(
    content: &str,
    config: &GuiConfigFile,
) -> Result<String, String> {
    let updated = apply_gui_managed_settings(content, config)?;
    let updated = patch_core_yaml_document(&updated, |document| {
        crate::reverse_proxy::prepare_core_start(document, config.reverse_proxy.as_ref())
    })?
    .unwrap_or(updated);
    Ok(updated)
}

pub(crate) fn sync_gui_config_to_core_config_at(
    core_config_path: &Path,
    config: &GuiConfigFile,
) -> Result<Option<((String, u16), (String, u16))>, String> {
    let _guard = lock_core_config_file()?;
    if !core_config_path.is_file() {
        return Ok(None);
    }
    let content = fs::read_to_string(core_config_path).map_err(|error| {
        format!(
            "Failed to read kernel configuration {}: {error}",
            path_to_string(core_config_path)
        )
    })?;
    let before_doc = serde_norway::from_str::<serde_norway::Value>(&content)
        .map_err(|error| format!("Failed to parse kernel configuration: {error}"))?;
    let before_settings = core_config_settings_from_value(&before_doc)?;
    let updated = patch_core_yaml_from_gui_config(&content, config)?;
    let after_doc = serde_norway::from_str::<serde_norway::Value>(&updated)
        .map_err(|error| format!("Failed to parse updated kernel configuration: {error}"))?;
    let after_settings = core_config_settings_from_value(&after_doc)?;
    write_core_config_if_changed(core_config_path, &updated)?;
    Ok(Some((
        (before_settings.host, before_settings.port),
        (after_settings.host, after_settings.port),
    )))
}

pub(crate) fn sync_newer_gui_config_to_core_at(
    base_dir: &Path,
    core_config_path: &Path,
    gui_config_state: &GuiConfigState,
) -> Result<(), String> {
    if !core_config_path.is_file() {
        return Ok(());
    }
    let gui_path = base_dir.join(GUI_CONFIG_FILE);
    let gui_is_newer = file_modified_time(&gui_path)
        .zip(file_modified_time(core_config_path))
        .is_some_and(|(gui, core)| gui > core);
    if !gui_is_newer {
        return Ok(());
    }
    let Ok(raw_content) = fs::read_to_string(&gui_path) else {
        return Ok(());
    };
    let content = strip_utf8_bom(&raw_content);
    let (Ok(mut config), Ok(presence)) = (
        toml::from_str::<GuiConfigFile>(content),
        toml::from_str::<GuiConfigPresence>(content),
    ) else {
        return Ok(());
    };
    let previous = gui_config_state.snapshot()?;
    let reconciled = reconcile_gui_host_and_allow_lan(
        &mut config,
        presence.host.is_some(),
        presence.allow_lan.is_some(),
        Some(&previous.host),
    );
    if !config.proxy_override && config.proxy_url == previous.proxy_url {
        config.proxy_url = previous.proxy_url.clone();
    } else {
        config.proxy_url = network_proxy::resolve(&config);
    }
    if validate_gui_config(&config).is_err() {
        return Ok(());
    }
    sync_gui_config_to_core_config_at(core_config_path, &config)?;
    gui_config_state.replace_external(config.clone())?;
    if reconciled {
        let _ = write_gui_config_to_path_inner(&config, &gui_path, false);
    }
    Ok(())
}

pub(crate) fn load_or_create_gui_config_with_bootstrap(
) -> Result<(GuiConfigFile, Option<String>), String> {
    let base_dir = core_base_dir()?;
    let install_dir = core_install_dir()?;
    load_or_create_gui_config_with_bootstrap_at(&base_dir, &install_dir)
}

#[cfg(test)]
pub(crate) fn load_or_create_gui_config_at(
    base_dir: &Path,
    install_dir: &Path,
) -> Result<GuiConfigFile, String> {
    load_or_create_gui_config_with_bootstrap_at(base_dir, install_dir).map(|(config, _)| config)
}

pub(crate) fn load_or_create_gui_config_with_bootstrap_at(
    base_dir: &Path,
    install_dir: &Path,
) -> Result<(GuiConfigFile, Option<String>), String> {
    let config_path = base_dir.join(GUI_CONFIG_FILE);
    let legacy_config_path = base_dir.join(LEGACY_GUI_CONFIG_FILE);
    let persistent_auth_dir = base_dir.join(OAUTH_DIR_NAME);
    let gui_config_exists = config_path.is_file();
    let legacy_config_exists = legacy_config_path.is_file();
    let had_existing_gui_config = gui_config_exists || legacy_config_exists;

    let (mut config, presence, mut changed, gui_parse_failed, mut generated_fresh_management_secret) =
        if gui_config_exists {
            let raw_content = fs::read_to_string(&config_path).map_err(|err| {
                format!(
                    "Failed to read GUI configuration {}: {err}",
                    path_to_string(&config_path)
                )
            })?;
            let content = strip_utf8_bom(&raw_content);
            let had_bom = content.len() != raw_content.len();
            match (
                toml::from_str::<GuiConfigFile>(content),
                toml::from_str::<GuiConfigPresence>(content),
            ) {
                (Ok(mut config), Ok(presence)) => {
                    if presence.management_secret_key.is_none() {
                        config.management_secret_key.clear();
                    }
                    (config, presence, had_bom, false, false)
                }
                _ => (
                    GuiConfigFile::fresh_with_random_secrets()?,
                    GuiConfigPresence::default(),
                    true,
                    true,
                    true,
                ),
            }
        } else if legacy_config_exists {
            let content = fs::read_to_string(&legacy_config_path).map_err(|err| {
                format!(
                    "Failed to read old GUI configuration {}: {err}",
                    path_to_string(&legacy_config_path)
                )
            })?;
            let mut config = serde_yaml::from_str::<GuiConfigFile>(&content)
                .map_err(|err| format!("Failed to parse old GUI configuration: {err}"))?;
            let presence = serde_yaml::from_str::<GuiConfigPresence>(&content)
                .map_err(|err| format!("Failed to parse old GUI configuration field: {err}"))?;
            if presence.management_secret_key.is_none() {
                config.management_secret_key.clear();
            }
            (config, presence, true, false, false)
        } else {
            (
                GuiConfigFile::fresh_with_random_secrets()?,
                GuiConfigPresence::default(),
                true,
                false,
                true,
            )
        };

    let saved_management_secret = presence.management_secret_key.as_deref();

    if gui_config_exists {
        if let Ok(content) = fs::read_to_string(&config_path) {
            changed |= [
                "codex-session-repair-on-launch",
                "claude-code-working-directory",
                "claude-code-working-directory-prompt-disabled",
            ]
            .iter()
            .any(|key| {
                content
                    .lines()
                    .any(|line| line.trim_start().starts_with(key))
            });
        }
    }

    let core_config_path = install_dir.join(CORE_CONFIG_FILE);
    let core_is_newer = file_modified_time(&core_config_path)
        .zip(file_modified_time(&config_path))
        .is_some_and(|(core, gui)| core > gui);
    let existing_core_settings = read_core_config_settings_at(&core_config_path).ok();
    if core_is_newer && !gui_parse_failed {
        if let Some(core_settings) = existing_core_settings.as_ref() {
            apply_core_settings_to_gui_config(&mut config, core_settings);
            apply_external_core_proxy_override(&mut config, core_settings)?;
            changed = true;
        }
    }

    let mut imported_core_api_keys = false;
    let missing_core_settings = presence.host.is_none()
        || presence.port.is_none()
        || presence.auth_dir.is_none()
        || presence.api_keys.is_none()
        || presence.management_secret_key.is_none()
        || presence.debug.is_none()
        || presence.commercial_mode.is_none()
        || presence.logging_to_file.is_none()
        || presence.logs_max_total_size_mb.is_none()
        || presence.error_logs_max_files.is_none()
        || presence.usage_statistics_enabled.is_none()
        || presence.redis_usage_queue_retention_seconds.is_none()
        || presence.request_log.is_none()
        || presence.plugins_enabled.is_none()
        || presence.routing_strategy.is_none()
        || presence.proxy_url.is_none()
        || presence.routing_session_affinity.is_none()
        || presence.routing_session_affinity_ttl.is_none()
        || presence.disable_cooling.is_none()
        || presence.request_retry.is_none()
        || presence.max_retry_credentials.is_none()
        || presence.max_retry_interval.is_none()
        || presence.transient_error_cooldown_seconds.is_none()
        || presence.streaming_bootstrap_retries.is_none();
    if missing_core_settings && !gui_parse_failed {
        if let Some(core_settings) = existing_core_settings.as_ref() {
            if presence.host.is_none() {
                config.host = core_settings.host.clone();
                if presence.allow_lan.is_none() {
                    config.allow_lan = !is_loopback_host(&config.host);
                }
            }
            if presence.port.is_none() {
                config.port = core_settings.port;
            }
            if presence.auth_dir.is_none() {
                config.auth_dir = core_settings.auth_dir.clone();
            }
            if presence.api_keys.is_none()
                && should_import_core_api_keys(had_existing_gui_config, &core_settings.api_keys)
            {
                config.api_keys = merge_core_api_keys_with_gui_metadata(
                    &config.api_keys,
                    &core_settings.api_keys,
                    None,
                );
                imported_core_api_keys = true;
            }
            if presence.plugins_enabled.is_none() {
                config.plugins_enabled = core_settings.plugins_enabled;
            }
            if presence.usage_statistics_enabled.is_none() {
                config.usage_statistics_enabled = core_settings.usage_statistics_enabled;
            }
            if presence.debug.is_none() {
                config.debug = core_settings.debug;
            }
            if presence.commercial_mode.is_none() {
                config.commercial_mode = core_settings.commercial_mode;
            }
            if presence.logging_to_file.is_none() {
                config.logging_to_file = core_settings.logging_to_file;
            }
            if presence.logs_max_total_size_mb.is_none() {
                config.logs_max_total_size_mb = core_settings.logs_max_total_size_mb;
            }
            if presence.error_logs_max_files.is_none() {
                config.error_logs_max_files = core_settings.error_logs_max_files;
            }
            if presence.redis_usage_queue_retention_seconds.is_none() {
                config.redis_usage_queue_retention_seconds =
                    core_settings.redis_usage_queue_retention_seconds;
            }
            if presence.request_log.is_none() {
                config.request_log = core_settings.request_log;
            }
            if presence.management_secret_key.is_none() {
                if let Some(core_key) = core_settings.management_secret_key.as_deref() {
                    if validate_strong_management_secret_key(core_key).is_ok() {
                        generated_fresh_management_secret = false;
                    }
                    config.management_secret_key = core_key.to_string();
                }
            }
            if presence.routing_strategy.is_none() {
                config.routing_strategy = core_settings.routing_strategy.clone();
            }
            if presence.proxy_url.is_none() {
                config.proxy_url = core_settings.proxy_url.clone();
                config.proxy_override = !config.proxy_url.trim().is_empty();
            }
            if presence.routing_session_affinity.is_none() {
                config.routing_session_affinity = core_settings.routing_session_affinity;
            }
            if presence.routing_session_affinity_ttl.is_none() {
                config.routing_session_affinity_ttl =
                    core_settings.routing_session_affinity_ttl.clone();
            }
            if presence.disable_cooling.is_none() {
                config.disable_cooling = core_settings.disable_cooling;
            }
            if presence.request_retry.is_none() {
                config.request_retry = core_settings.request_retry;
            }
            if presence.max_retry_credentials.is_none() {
                config.max_retry_credentials = core_settings.max_retry_credentials;
            }
            if presence.max_retry_interval.is_none() {
                config.max_retry_interval = core_settings.max_retry_interval;
            }
            if presence.transient_error_cooldown_seconds.is_none() {
                config.transient_error_cooldown_seconds =
                    core_settings.transient_error_cooldown_seconds;
            }
            if presence.streaming_bootstrap_retries.is_none() {
                config.streaming_bootstrap_retries = core_settings.streaming_bootstrap_retries;
            }
        }
        changed = true;
    }
    if had_existing_gui_config
        && !gui_parse_failed
        && presence.api_keys.is_none()
        && !imported_core_api_keys
    {
        config.api_keys = vec![random_default_api_key_entry()?];
        changed = true;
    }
    if !core_is_newer && !gui_parse_failed {
        changed |= reconcile_gui_host_and_allow_lan(
            &mut config,
            presence.host.is_some(),
            presence.allow_lan.is_some(),
            existing_core_settings.as_ref().map(|s| s.host.as_str()),
        );
    }
    if presence.management_secret_key.is_none()
        && (had_existing_gui_config || core_config_path.is_file())
    {
        if let Some(core_key) = existing_core_settings
            .as_ref()
            .and_then(|settings| settings.management_secret_key.clone())
        {
            if validate_strong_management_secret_key(&core_key).is_ok() {
                generated_fresh_management_secret = false;
            }
            config.management_secret_key = core_key;
        }
        changed = true;
    }
    if presence.host.is_none() || presence.auth_dir.is_none() {
        changed = true;
    }
    if presence.locale.is_none() {
        changed = true;
    }
    if presence.close_behavior.is_none() {
        changed = true;
    }
    if presence.start_core_on_launch.is_none() {
        changed = true;
    }
    if presence.silent_start.is_none() {
        changed = true;
    }
    if presence.default_terminal.is_none() {
        changed = true;
    }
    if presence.download_source.is_none() {
        config.download_source = if config.prefer_gitcode_downloads {
            VersionDownloadSource::Gitcode
        } else {
            VersionDownloadSource::Github
        };
        changed = true;
    }
    if presence.custom_download_mirrors.is_none()
        || presence.active_custom_download_mirror.is_none()
    {
        changed = true;
    }
    if presence.prefer_gitcode_downloads.is_none() {
        changed = true;
    }
    changed |= network_proxy::initialize_override(
        &mut config,
        presence.proxy_override.is_some(),
    );
    config.prefer_gitcode_downloads = config.download_source == VersionDownloadSource::Gitcode;
    let installed_management_secret = if saved_management_secret == Some("") {
        existing_core_settings
            .as_ref()
            .and_then(|settings| settings.management_secret_key.clone())
    } else {
        None
    };
    let (recovered_secret, generated_on_recovery) = if config.management_secret_key_unmanaged
        && saved_management_secret == Some("")
        && installed_management_secret
            .as_deref()
            .is_some_and(is_hashed_management_secret_key)
    {
        (String::new(), false)
    } else {
        recover_management_secret(
            &config.management_secret_key,
            saved_management_secret,
            installed_management_secret.as_deref(),
        )?
    };
    let management_secret_rotated = recovered_secret != config.management_secret_key;
    config.management_secret_key = recovered_secret;
    changed |= management_secret_rotated;
    changed |= sanitize_gui_config_at(&mut config, install_dir, &persistent_auth_dir)?;
    validate_gui_config(&config)?;
    if changed {
        write_gui_config_to_path(&config, &config_path)?;
    }
    if had_existing_gui_config && !gui_parse_failed && !core_is_newer && core_config_path.is_file()
    {
        if let Err(error) = sync_gui_config_to_core_config_at(&core_config_path, &config) {
            eprintln!("Failed to sync GUI configuration into kernel configuration: {error}");
        }
    }
    if management_secret_rotated {
        if let Err(error) =
            patch_core_management_secret_key_at(&core_config_path, &config.management_secret_key)
        {
            eprintln!("Failed to update legacy CPA WebUI key; will retry the next time the kernel starts: {error}");
        }
    }
    if !config.auth_dir.trim().is_empty() {
        let auth_dir = auth_dir_path_for_core(&config.auth_dir, install_dir)?;
        fs::create_dir_all(&auth_dir).map_err(|error| {
            format!(
                "Failed to create credentials directory {}: {error}",
                path_to_string(&auth_dir)
            )
        })?;
    }
    let generated_management_secret = if (generated_fresh_management_secret || generated_on_recovery)
        && !config.management_secret_key.is_empty()
    {
        Some(config.management_secret_key.clone())
    } else {
        None
    };
    Ok((config, generated_management_secret))
}

pub(crate) fn apply_core_settings_to_gui_config(
    config: &mut GuiConfigFile,
    core_settings: &CoreConfigSettings,
) {
    config.host = core_settings.host.clone();
    config.port = core_settings.port;
    config.allow_lan = !is_loopback_host(&core_settings.host);
    // A kernel configuration without these fields falls back to kernel defaults;
    // keep the GUI selection and key list (with remarks) instead of replacing them.
    if core_settings.auth_dir_configured {
        config.auth_dir = core_settings.auth_dir.clone();
    }
    if core_settings.api_keys_configured {
        config.api_keys =
            merge_core_api_keys_with_gui_metadata(&config.api_keys, &core_settings.api_keys, None);
    }
    if let Some(secret_key) = core_settings
        .management_secret_key
        .as_deref()
        .filter(|secret_key| !is_hashed_management_secret_key(secret_key))
    {
        config.management_secret_key = secret_key.to_string();
        config.management_secret_key_unmanaged = false;
    }
    config.debug = core_settings.debug;
    config.commercial_mode = core_settings.commercial_mode;
    config.logging_to_file = core_settings.logging_to_file;
    config.logs_max_total_size_mb = core_settings.logs_max_total_size_mb;
    config.error_logs_max_files = core_settings.error_logs_max_files;
    config.usage_statistics_enabled = core_settings.usage_statistics_enabled;
    config.redis_usage_queue_retention_seconds = core_settings.redis_usage_queue_retention_seconds;
    config.request_log = core_settings.request_log;
    config.plugins_enabled = core_settings.plugins_enabled;
    config.routing_strategy = core_settings.routing_strategy.clone();
    config.routing_session_affinity = core_settings.routing_session_affinity;
    config.routing_session_affinity_ttl = core_settings.routing_session_affinity_ttl.clone();
    config.disable_cooling = core_settings.disable_cooling;
    config.request_retry = core_settings.request_retry;
    config.max_retry_credentials = core_settings.max_retry_credentials;
    config.max_retry_interval = core_settings.max_retry_interval;
    config.transient_error_cooldown_seconds = core_settings.transient_error_cooldown_seconds;
    config.streaming_bootstrap_retries = core_settings.streaming_bootstrap_retries;
}

pub(crate) fn apply_external_core_proxy_override(
    config: &mut GuiConfigFile,
    core_settings: &CoreConfigSettings,
) -> Result<(), String> {
    if core_settings.proxy_url == config.proxy_url {
        return Ok(());
    }
    config.proxy_url = network_proxy::normalize_optional_proxy_url(&core_settings.proxy_url)?;
    // Changes made directly in the core YAML are user choices. Persist them as
    // manual overrides so the system-proxy monitor does not revert them.
    config.proxy_override = true;
    Ok(())
}

pub(crate) fn default_api_key_entry() -> GuiApiKeyEntry {
    GuiApiKeyEntry {
        key: DEFAULT_API_KEY.to_string(),
        remark: DEFAULT_API_KEY_INITIAL_REMARK.to_string(),
    }
}

pub(crate) fn random_default_api_key_entry() -> Result<GuiApiKeyEntry, String> {
    Ok(GuiApiKeyEntry {
        key: generate_default_api_key()?,
        remark: DEFAULT_API_KEY_INITIAL_REMARK.to_string(),
    })
}

pub(crate) fn gui_api_key_values(entries: &[GuiApiKeyEntry]) -> Vec<String> {
    entries.iter().map(|entry| entry.key.clone()).collect()
}

pub(crate) fn effective_agent_api_key(config: &GuiConfigFile) -> &str {
    config
        .api_keys
        .iter()
        .map(|entry| entry.key.trim())
        .find(|key| !key.is_empty())
        .unwrap_or(DEFAULT_API_KEY)
}

pub(crate) fn resolve_agent_api_key<'a>(
    config: &'a GuiConfigFile,
    requested_key: Option<&'a str>,
) -> &'a str {
    if let Some(requested) = requested_key.map(str::trim).filter(|k| !k.is_empty()) {
        if config.api_keys.iter().any(|entry| entry.key.trim() == requested) {
            return requested;
        }
    }
    effective_agent_api_key(config)
}

pub(crate) fn merge_core_api_keys_with_gui_metadata(
    existing: &[GuiApiKeyEntry],
    core_api_keys: &[String],
    added_api_key: Option<&GuiApiKeyEntry>,
) -> Vec<GuiApiKeyEntry> {
    let mut merged: Vec<GuiApiKeyEntry> = Vec::new();

    for api_key in core_api_keys {
        let api_key = api_key.trim();
        if api_key.is_empty() || is_example_core_api_key(api_key) {
            continue;
        }
        if merged.iter().any(|entry| entry.key == api_key) {
            continue;
        }

        let remark = added_api_key
            .filter(|entry| entry.key == api_key)
            .map(|entry| entry.remark.clone())
            .or_else(|| {
                existing
                    .iter()
                    .find(|entry| entry.key == api_key)
                    .map(|entry| entry.remark.clone())
            })
            .unwrap_or_default();
        merged.push(GuiApiKeyEntry {
            key: api_key.to_string(),
            remark,
        });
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
    match (config.window_width, config.window_height) {
        (Some(width), Some(height)) => Some(normalized_saved_window_size(width, height)),
        _ => None,
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim();
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

pub(crate) fn is_valid_listen_host(host: &str) -> bool {
    let host = host
        .trim()
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or_else(|| host.trim());
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok()
}

pub(crate) fn reconcile_gui_host_and_allow_lan(
    config: &mut GuiConfigFile,
    host_present: bool,
    allow_lan_present: bool,
    previous_host: Option<&str>,
) -> bool {
    let mut changed = false;
    let trimmed = config.host.trim();
    if config.host != trimmed {
        config.host = trimmed.to_string();
        changed = true;
    }
    if !host_present {
        if allow_lan_present && config.allow_lan && is_loopback_host(&config.host) {
            config.host = "0.0.0.0".to_string();
            changed = true;
        } else if allow_lan_present && !config.allow_lan && !is_loopback_host(&config.host) {
            config.host = "127.0.0.1".to_string();
            changed = true;
        }
    } else if allow_lan_present && config.allow_lan != !is_loopback_host(&config.host) {
        let baseline = previous_host.map(str::trim).unwrap_or("127.0.0.1");
        if config.host == baseline {
            config.host = if config.allow_lan {
                "0.0.0.0"
            } else {
                "127.0.0.1"
            }
            .to_string();
            changed = true;
        }
    }
    let allow_lan = !is_loopback_host(&config.host);
    if config.allow_lan != allow_lan {
        config.allow_lan = allow_lan;
        changed = true;
    }
    changed
}

pub(crate) fn sanitize_gui_config(config: &mut GuiConfigFile) -> Result<bool, String> {
    let install_dir = core_install_dir()?;
    let persistent_auth_dir = fixed_oauth_dir()?;
    sanitize_gui_config_at(config, &install_dir, &persistent_auth_dir)
}

pub(crate) fn sanitize_gui_config_at(
    config: &mut GuiConfigFile,
    install_dir: &Path,
    persistent_auth_dir: &Path,
) -> Result<bool, String> {
    let mut changed = false;
    let normalized_locale = normalize_app_locale(&config.locale);
    if let Some(disarmed) = config.auto_update.without_unreachable_target() {
        // Narrow the record to the part that is coherent rather than rewriting
        // the whole section. The loader persists this sanitized config, so a
        // wholesale reset would silently turn the feature off after a
        // half-finished hand edit and leave nothing to explain the change.
        config.auto_update = disarmed;
        changed = true;
    }
    if config.locale != normalized_locale {
        config.locale = normalized_locale.to_string();
        changed = true;
    }
    let default_terminal = normalize_agent_terminal(&config.default_terminal);
    if config.default_terminal != default_terminal {
        config.default_terminal = default_terminal;
        changed = true;
    }
    let host = config.host.trim();
    if config.host != host {
        config.host = host.to_string();
        changed = true;
    }
    let allow_lan = !is_loopback_host(&config.host);
    if config.allow_lan != allow_lan {
        config.allow_lan = allow_lan;
        changed = true;
    }
    if !config.auth_dir_user_selected {
        match migrate_auth_dir_at(config, install_dir, persistent_auth_dir) {
            Ok(migrated) => changed |= migrated,
            Err(error) => {
                eprintln!("Failed to recover OAuth directory; keeping existing configuration: {error}");
            }
        }
    }
    if config.auth_dir.trim().is_empty()
        || (!config.auth_dir_user_selected && Path::new(config.auth_dir.trim()) == persistent_auth_dir)
    {
        config.auth_dir = DEFAULT_AUTH_DIR.to_string();
        changed = true;
    }
    let original_api_keys = config.api_keys.clone();
    let configured_keys = config
        .api_keys
        .iter()
        .map(|entry| entry.key.trim().to_string())
        .collect::<Vec<_>>();
    config.api_keys =
        merge_core_api_keys_with_gui_metadata(&config.api_keys, &configured_keys, None);
    for entry in &mut config.api_keys {
        entry.key = entry.key.trim().to_string();
        entry.remark = entry.remark.trim().to_string();
    }
    if config.api_keys != original_api_keys {
        changed = true;
    }
    let proxy_url = if config.proxy_override {
        network_proxy::normalize_optional_proxy_url(&config.proxy_url)?
    } else {
        let proxy_url = config.proxy_url.trim().to_string();
        if proxy_url.is_empty() || network_proxy::normalize_proxy_url(&proxy_url).is_ok() {
            proxy_url
        } else {
            String::new()
        }
    };
    if config.proxy_url != proxy_url {
        config.proxy_url = proxy_url;
        changed = true;
    }
    let original_custom_mirrors = config.custom_download_mirrors.clone();
    config.custom_download_mirrors = config
        .custom_download_mirrors
        .iter()
        .filter_map(|url| normalize_custom_download_mirror_url(url).ok())
        .fold(Vec::new(), |mut mirrors, url| {
            if !mirrors.contains(&url) {
                mirrors.push(url);
            }
            mirrors
        });
    if config.custom_download_mirrors != original_custom_mirrors {
        changed = true;
    }
    if !config.active_custom_download_mirror.is_empty() {
        match normalize_custom_download_mirror_url(&config.active_custom_download_mirror) {
            Ok(normalized) if normalized != config.active_custom_download_mirror => {
                config.active_custom_download_mirror = normalized;
                changed = true;
            }
            Err(_) => {
                config.active_custom_download_mirror.clear();
                changed = true;
            }
            _ => {}
        }
    }
    if config.download_source == VersionDownloadSource::Custom
        && !config
            .custom_download_mirrors
            .contains(&config.active_custom_download_mirror)
    {
        config.download_source = VersionDownloadSource::Github;
        config.active_custom_download_mirror.clear();
        changed = true;
    }
    let routing_session_affinity_ttl = config.routing_session_affinity_ttl.trim().to_string();
    if config.routing_session_affinity_ttl != routing_session_affinity_ttl {
        config.routing_session_affinity_ttl = routing_session_affinity_ttl;
        changed = true;
    }
    let window_size = configured_window_size(config).map(|size| {
        if size.width == LEGACY_DEFAULT_MAIN_WINDOW_WIDTH
            && size.height == LEGACY_DEFAULT_MAIN_WINDOW_HEIGHT
        {
            SavedWindowSize {
                width: DEFAULT_MAIN_WINDOW_WIDTH,
                height: DEFAULT_MAIN_WINDOW_HEIGHT,
            }
        } else {
            size
        }
    });
    let normalized_width = window_size.map(|size| size.width);
    let normalized_height = window_size.map(|size| size.height);
    if config.window_width != normalized_width || config.window_height != normalized_height {
        config.window_width = normalized_width;
        config.window_height = normalized_height;
        changed = true;
    }
    if config.window_x.is_some() != config.window_y.is_some() {
        config.window_x = None;
        config.window_y = None;
        changed = true;
    }
    Ok(changed)
}

static GUI_CONFIG_FILE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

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
        Ok(raw_content) => {
            let content = strip_utf8_bom(&raw_content);
            if content.trim().is_empty() {
                return Ok(WebUiFileConfig::default());
            }
            let envelope = toml::from_str::<ConfigTomlWebUiEnvelope>(content)
                .map_err(|error| format!("Failed to parse {}: {error}", config_path.display()))?;
            Ok(envelope.webui.unwrap_or_default())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(WebUiFileConfig::default()),
        Err(error) => Err(format!(
            "Failed to read {}: {error}",
            config_path.display()
        )),
    }
}

pub fn write_webui_config_to_path(
    config_path: &Path,
    webui: &WebUiFileConfig,
) -> Result<(), String> {
    use toml_edit::{value, Document, Item, Table};

    let _guard = GUI_CONFIG_FILE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let existing = match fs::read_to_string(config_path) {
        Ok(content) => Some(content),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!(
                "Failed to read {}: {error}",
                config_path.display()
            ));
        }
    };
    let mut document = match existing
        .as_deref()
        .map(strip_utf8_bom)
        .filter(|content| !content.trim().is_empty())
    {
        Some(content) => content
            .parse::<Document>()
            .map_err(|error| format!("Failed to parse {}: {error}", config_path.display()))?,
        None => Document::new(),
    };

    let root = document.as_table_mut();
    let mut table = match root.get("webui") {
        Some(Item::Table(existing_table)) => existing_table.clone(),
        _ => Table::new(),
    };

    fn set_opt_str(table: &mut Table, key: &str, legacy_alias: Option<&str>, val: Option<&str>) {
        if let Some(alias) = legacy_alias {
            table.remove(alias);
        }
        if let Some(val) = val {
            table.insert(key, value(val));
        } else {
            table.remove(key);
        }
    }

    fn set_opt_bool(table: &mut Table, key: &str, legacy_alias: Option<&str>, val: Option<bool>) {
        if let Some(alias) = legacy_alias {
            table.remove(alias);
        }
        if let Some(val) = val {
            table.insert(key, value(val));
        } else {
            table.remove(key);
        }
    }

    fn set_opt_i64(
        table: &mut Table,
        key: &str,
        legacy_alias: Option<&str>,
        val: Option<i64>,
    ) {
        if let Some(alias) = legacy_alias {
            table.remove(alias);
        }
        if let Some(val) = val {
            table.insert(key, value(val));
        } else {
            table.remove(key);
        }
    }

    set_opt_str(&mut table, "host", None, webui.host.as_deref());
    set_opt_i64(&mut table, "port", None, webui.port.map(i64::from));
    set_opt_bool(&mut table, "trust-proxy", Some("trust_proxy"), webui.trust_proxy);
    set_opt_str(
        &mut table,
        "trusted-proxy-cidrs",
        Some("trusted_proxy_cidrs"),
        webui.trusted_proxy_cidrs.as_deref(),
    );
    set_opt_str(
        &mut table,
        "tls-cert",
        Some("tls_cert"),
        webui.tls_cert.as_deref(),
    );
    set_opt_str(
        &mut table,
        "tls-key",
        Some("tls_key"),
        webui.tls_key.as_deref(),
    );
    set_opt_str(
        &mut table,
        "static-dir",
        Some("static_dir"),
        webui.static_dir.as_deref(),
    );
    set_opt_str(
        &mut table,
        "password-hash",
        Some("password_hash"),
        webui.password_hash.as_deref(),
    );
    set_opt_str(
        &mut table,
        "session-secret",
        Some("session_secret"),
        webui.session_secret.as_deref(),
    );
    let session_version = webui
        .session_version
        .map(|v| {
            i64::try_from(v)
                .map_err(|_| "WebUI session-version exceeds maximum TOML integer".to_string())
        })
        .transpose()?;
    set_opt_i64(
        &mut table,
        "session-version",
        Some("session_version"),
        session_version,
    );
    let session_ttl_hours = webui
        .session_ttl_hours
        .map(|v| {
            i64::try_from(v)
                .map_err(|_| "WebUI session-ttl-hours exceeds maximum TOML integer".to_string())
        })
        .transpose()?;
    set_opt_i64(
        &mut table,
        "session-ttl-hours",
        Some("session_ttl_hours"),
        session_ttl_hours,
    );

    if table.is_empty() {
        root.remove("webui");
    } else {
        root.insert("webui", Item::Table(table));
    }

    let content = document.to_string();
    toml::from_str::<ConfigTomlWebUiEnvelope>(&content)
        .map_err(|error| format!("Failed to validate [webui] configuration: {error}"))?;
    if existing.as_deref() != Some(content.as_str()) {
        write_bytes_directly_inner(config_path, content.as_bytes(), true)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(config_path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub(crate) fn write_gui_config(config: &GuiConfigFile) -> Result<(), String> {
    write_gui_config_to_path(config, &gui_config_path()?)
}

pub(crate) fn patch_gui_config_fields_on_disk<F>(
    config: &GuiConfigFile,
    patch: F,
) -> Result<(), String>
where
    F: FnOnce(&mut toml_edit::Table),
{
    patch_gui_config_fields_at(config, &gui_config_path()?, patch)
}

pub(crate) fn patch_gui_config_fields_at<F>(
    config: &GuiConfigFile,
    config_path: &Path,
    patch: F,
) -> Result<(), String>
where
    F: FnOnce(&mut toml_edit::Table),
{
    use toml_edit::Document;

    let _guard = GUI_CONFIG_FILE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let Some(existing) = fs::read_to_string(config_path).ok() else {
        return write_gui_config_to_path_unlocked(config, config_path, true);
    };
    let trimmed = strip_utf8_bom(&existing);
    if trimmed.trim().is_empty() {
        return write_gui_config_to_path_unlocked(config, config_path, true);
    }
    let Ok(mut document) = trimmed.parse::<Document>() else {
        // Keep an unreadable hand-edited file intact instead of overwriting it
        // with stale in-memory settings during shutdown or window moves.
        return Ok(());
    };
    let had_external_network_diff = toml::from_str::<GuiConfigFile>(trimmed)
        .ok()
        .is_some_and(|disk| {
            disk.host.trim() != config.host.trim()
                || disk.allow_lan != config.allow_lan
                || disk.port != config.port
        });
    patch(document.as_table_mut());
    let content = document.to_string();
    if existing == content {
        return Ok(());
    }
    write_bytes_directly_inner(config_path, content.as_bytes(), !had_external_network_diff)
}

pub(crate) fn write_gui_config_to_path(
    config: &GuiConfigFile,
    config_path: &Path,
) -> Result<(), String> {
    write_gui_config_to_path_inner(config, config_path, true)
}

fn write_gui_config_to_path_inner(
    config: &GuiConfigFile,
    config_path: &Path,
    record_software_write: bool,
) -> Result<(), String> {
    let _guard = GUI_CONFIG_FILE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    write_gui_config_to_path_unlocked(config, config_path, record_software_write)
}

fn write_gui_config_to_path_unlocked(
    config: &GuiConfigFile,
    config_path: &Path,
    record_software_write: bool,
) -> Result<(), String> {
    use toml_edit::{value, Array, Document, InlineTable, Item, Value};

    validate_gui_config(config)?;
    let existing = fs::read_to_string(config_path).ok();
    let mut document = existing
        .as_deref()
        .map(strip_utf8_bom)
        .filter(|content| !content.trim().is_empty())
        .and_then(|content| content.parse::<Document>().ok())
        .unwrap_or_default();
    let root = document.as_table_mut();
    if config.management_secret_key_unmanaged {
        root.insert("management-secret-key-unmanaged", value(true));
    } else {
        root.remove("management-secret-key-unmanaged");
    }
    crate::auto_update::write_settings(root, &config.auto_update)?;
    if config.usage_statistics_disabled == Some(true) {
        set_codex_table_item(root, "usage_statistics_disabled", value(true));
    } else {
        root.remove("usage_statistics_disabled");
    }
    if config.image_generation_user_selected {
        set_codex_table_item(root, "image-generation-user-selected", value(true));
    } else {
        root.remove("image-generation-user-selected");
    }
    for (key, item) in [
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
        (
            "management-secret-key",
            value(config.management_secret_key.as_str()),
        ),
        ("debug", value(config.debug)),
        ("commercial-mode", value(config.commercial_mode)),
        ("logging-to-file", value(config.logging_to_file)),
        (
            "logs-max-total-size-mb",
            value(i64::from(config.logs_max_total_size_mb)),
        ),
        (
            "error-logs-max-files",
            value(i64::from(config.error_logs_max_files)),
        ),
        (
            "usage-statistics-enabled",
            value(config.usage_statistics_enabled),
        ),
        (
            "redis-usage-queue-retention-seconds",
            value(i64::from(config.redis_usage_queue_retention_seconds)),
        ),
        ("request-log", value(config.request_log)),
        ("plugins-enabled", value(config.plugins_enabled)),
        ("routing-strategy", value(config.routing_strategy.as_str())),
        ("proxy-url", value(config.proxy_url.as_str())),
        ("proxy-override", value(config.proxy_override)),
        ("download-source", value(config.download_source.as_str())),
        ("update-channel", value(config.update_channel.as_str())),
        (
            "prefer-gitcode-downloads",
            value(config.prefer_gitcode_downloads),
        ),
        (
            "routing-session-affinity",
            value(config.routing_session_affinity),
        ),
        (
            "routing-session-affinity-ttl",
            value(config.routing_session_affinity_ttl.as_str()),
        ),
        ("disable-cooling", value(config.disable_cooling)),
        ("request-retry", value(i64::from(config.request_retry))),
        (
            "max-retry-credentials",
            value(i64::from(config.max_retry_credentials)),
        ),
        (
            "max-retry-interval",
            value(i64::from(config.max_retry_interval)),
        ),
        (
            "transient-error-cooldown-seconds",
            value(config.transient_error_cooldown_seconds),
        ),
        (
            "streaming-bootstrap-retries",
            value(i64::from(config.streaming_bootstrap_retries)),
        ),
    ] {
        set_codex_table_item(root, key, item);
    }
    // The reverse proxy section is GUI-owned but not part of GuiConfigPresence;
    // it must be written and dropped explicitly so it survives unrelated saves.
    if let Some(reverse_proxy) = config.reverse_proxy.as_ref() {
        let mut table = match root.get("reverse-proxy") {
            Some(Item::Table(table)) => table.clone(),
            _ => toml_edit::Table::new(),
        };
        table.insert("enabled", value(reverse_proxy.enabled));
        table.insert("listen-host", value(reverse_proxy.listen_host.as_str()));
        table.insert("listen-port", value(i64::from(reverse_proxy.listen_port)));
        table.insert("target-port", value(i64::from(reverse_proxy.target_port)));
        table.insert("cert-path", value(reverse_proxy.cert_path.as_str()));
        table.insert("key-path", value(reverse_proxy.key_path.as_str()));
        root.insert("reverse-proxy", Item::Table(table));
    } else {
        root.remove("reverse-proxy");
    }
    for key in [
        "proxy-mode",
        "proxy-manual-url",
        "codex-session-repair-on-launch",
        "claude-code-working-directory",
        "claude-code-working-directory-prompt-disabled",
    ] {
        root.remove(key);
    }
    for (key, dimension) in [
        ("window-width", config.window_width),
        ("window-height", config.window_height),
    ] {
        if let Some(dimension) = dimension {
            set_codex_table_item(root, key, value(i64::from(dimension)));
        } else {
            root.remove(key);
        }
    }
    for (key, coordinate) in [("window-x", config.window_x), ("window-y", config.window_y)] {
        if let Some(coordinate) = coordinate {
            set_codex_table_item(root, key, value(i64::from(coordinate)));
        } else {
            root.remove(key);
        }
    }
    let mut api_keys = Array::new();
    for entry in &config.api_keys {
        let mut table = InlineTable::new();
        table.insert("key", Value::from(entry.key.as_str()));
        table.insert("remark", Value::from(entry.remark.as_str()));
        api_keys.push(Value::InlineTable(table));
    }
    set_codex_table_item(root, "api-keys", Item::Value(Value::Array(api_keys)));
    let mut custom_download_mirrors = Array::new();
    for url in &config.custom_download_mirrors {
        custom_download_mirrors.push(url.as_str());
    }
    set_codex_table_item(
        root,
        "custom-download-mirrors",
        Item::Value(Value::Array(custom_download_mirrors)),
    );
    set_codex_table_item(
        root,
        "active-custom-download-mirror",
        value(config.active_custom_download_mirror.as_str()),
    );
    let mut api_access_remarks = Array::new();
    for entry in &config.api_access_remarks {
        let mut table = InlineTable::new();
        table.insert(
            "provider-section",
            Value::from(entry.provider_section.as_str()),
        );
        table.insert("api-key-hash", Value::from(entry.api_key_hash.as_str()));
        if !entry.record_hash.is_empty() {
            table.insert("record-hash", Value::from(entry.record_hash.as_str()));
        }
        table.insert("remark", Value::from(entry.remark.as_str()));
        api_access_remarks.push(Value::InlineTable(table));
    }
    set_codex_table_item(
        root,
        "api-access-remarks",
        Item::Value(Value::Array(api_access_remarks)),
    );

    let content = document.to_string();
    toml::from_str::<GuiConfigFile>(&content)
        .map_err(|error| format!("Failed to validate GUI configuration: {error}"))?;
    if existing.as_deref() == Some(content.as_str()) {
        return Ok(());
    }
    write_bytes_directly_inner(config_path, content.as_bytes(), record_software_write)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(config_path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub(crate) fn validate_gui_config(config: &GuiConfigFile) -> Result<(), String> {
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
    for entry in &config.api_keys {
        validate_core_api_key(&entry.key)?;
        validate_api_key_remark(&entry.remark)?;
    }
    for entry in &config.api_access_remarks {
        validate_api_access_provider_section(&entry.provider_section)?;
        if entry.api_key_hash.len() != 64
            || !entry
                .api_key_hash
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        {
            return Err("Invalid key fingerprint in API access note".to_string());
        }
        if !entry.record_hash.is_empty()
            && (entry.record_hash.len() != 64
                || !entry
                    .record_hash
                    .chars()
                    .all(|character| character.is_ascii_hexdigit()))
        {
            return Err("Invalid entry fingerprint in API access note".to_string());
        }
        validate_api_key_remark(&entry.remark)?;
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
        && !config
            .custom_download_mirrors
            .contains(&config.active_custom_download_mirror)
    {
        return Err("The selected custom download mirror does not exist".to_string());
    }
    if config
        .routing_session_affinity_ttl
        .chars()
        .any(char::is_control)
    {
        return Err("Session affinity TTL cannot contain control characters".to_string());
    }
    if !(1..=3600).contains(&config.redis_usage_queue_retention_seconds) {
        return Err("Redis usage queue retention must be between 1 and 3600 seconds".to_string());
    }
    Ok(())
}

pub(crate) fn gui_config_path() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join(GUI_CONFIG_FILE))
}

pub(crate) fn legacy_gui_config_path() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join(LEGACY_GUI_CONFIG_FILE))
}
