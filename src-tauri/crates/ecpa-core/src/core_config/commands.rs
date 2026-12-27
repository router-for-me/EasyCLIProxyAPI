use super::*;

fn clear_cache_best_effort(cache: &AgentConfigStatusCache) {
    if let Err(error) = cache.clear() {
        eprintln!("Failed to clear agent configuration status cache: {error}");
    }
}

fn patch_with_rollback<T, R>(
    previous: &T,
    next: &T,
    patch: impl Fn(&T) -> Result<(), String>,
    commit: impl FnOnce(&T) -> Result<R, String>,
) -> Result<R, String> {
    patch(next)?;
    commit(next).map_err(|error| config_update_error_with_rollback(error, patch(previous).err()))
}

fn update_gui_and_patch(
    gui_config_state: &GuiConfigState,
    mutate: impl FnOnce(&mut GuiConfigFile) -> Result<(), String>,
    validate: bool,
    patch: impl Fn(&GuiConfigFile) -> Result<(), String>,
    commit: impl FnOnce(&GuiConfigFile) -> Result<GuiConfigFile, String>,
) -> Result<(GuiConfigFile, GuiConfigFile), String> {
    let previous = gui_config_state.snapshot()?;
    let mut next = previous.clone();
    mutate(&mut next)?;
    if validate {
        validate_gui_config(&next)?;
    }
    let config = patch_with_rollback(&previous, &next, patch, commit)?;
    Ok((previous, config))
}

fn update_core_setting<V: Clone>(
    gui_config_state: &GuiConfigState,
    extract_and_set: impl FnOnce(&mut CoreConfigSettings) -> (V, V),
    patch: impl Fn(&V) -> Result<(), String>,
    rollback_on_err: bool,
) -> Result<CoreConfigView, String> {
    let mut settings = current_core_config_settings(gui_config_state)?;
    let (previous, next) = extract_and_set(&mut settings);
    patch(&next)?;
    let config = match gui_config_state.sync_core_settings(&settings) {
        Ok(config) => config,
        Err(error) if rollback_on_err => return Err(config_update_error_with_rollback(error, patch(&previous).err())),
        Err(error) => return Err(error),
    };
    Ok(CoreConfigView::from(&config))
}

fn mutate_core_api_keys(
    gui_config_state: &GuiConfigState,
    mutate: impl FnOnce(&mut Vec<String>) -> Result<Option<GuiApiKeyEntry>, String>,
) -> Result<CoreConfigView, String> {
    let mut settings = current_core_config_settings(gui_config_state)?;
    if !settings.api_keys_configured {
        settings.api_keys = gui_api_key_values(&gui_config_state.snapshot()?.api_keys);
    }
    let added = mutate(&mut settings.api_keys)?;
    settings.api_keys_configured = true;
    patch_core_api_keys(&settings.api_keys)?;
    let config = match added {
        Some(entry) => gui_config_state.sync_core_settings_with_api_key(&settings, Some(entry))?,
        None => gui_config_state.sync_core_settings(&settings)?,
    };
    Ok(CoreConfigView::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_lan_ipv4() -> Option<String> {
    detect_lan_ipv4().map(|addr| addr.to_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_core_tls_settings() -> Result<CoreTlsSettings, String> {
    current_core_tls_settings()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_core_tls_settings(
    cache: crate::runtime::State<'_, AgentConfigStatusCache>,
    settings: CoreTlsSettings,
) -> Result<CoreTlsSettings, String> {
    let settings = normalize_core_tls_settings(settings)?;
    patch_core_tls_settings(&settings)?;
    cache.clear()?;
    Ok(settings)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_core_sensitive_words_settings() -> Result<CoreSensitiveWordsSettings, String> {
    read_core_sensitive_words_settings()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_core_sensitive_words_settings(
    settings: CoreSensitiveWordsSettings, expected: Option<CoreSensitiveWordsSettings>,
) -> Result<CoreSensitiveWordsSettings, String> {
    let normalized = normalize_core_sensitive_words_settings(settings);
    patch_core_sensitive_words_settings(normalized, expected.as_ref())
}

pub(crate) fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    for target in ["192.0.2.1:80", "8.8.8.8:80"] {
        let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else { continue; };
        if socket.connect(target).is_err() { continue; }
        if let Ok(local) = socket.local_addr() {
            if let IpAddr::V4(addr) = local.ip() {
                if !addr.is_unspecified() && !addr.is_loopback() {
                    return Some(addr);
                }
            }
        }
    }
    None
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_gui_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    cache: crate::runtime::State<'_, AgentConfigStatusCache>,
    settings: GuiNetworkSettings,
) -> Result<GuiSettings, String> {
    if settings.port == 0 {
        return Err("Port must be between 1 and 65535".to_string());
    }
    let _guard = cache.refresh_lock.lock().map_err(|_| "Agent configuration status refresh lock is poisoned".to_string())?;
    let previous = gui_config_state.snapshot()?;
    let mut next = previous.clone();
    next.port = settings.port;
    next.allow_lan = settings.allow_lan;
    next.host = if settings.allow_lan { "0.0.0.0" } else { "127.0.0.1" }.to_string();
    patch_core_network_settings(&next)?;
    let config = gui_config_state.update_network(settings.port, settings.allow_lan).map_err(|error| {
        match patch_core_network_settings(&previous).err() {
            Some(rb) => format!("{error}; failed to roll back kernel network configuration: {rb}"),
            None => error,
        }
    })?;
    if config.port != previous.port {
        clear_cache_best_effort(cache.inner());
    }
    Ok(GuiSettings::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_network_routing_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    cache: crate::runtime::State<'_, AgentConfigStatusCache>,
    settings: GuiNetworkRoutingSettings,
) -> Result<CoreConfigView, String> {
    if settings.port == 0 {
        return Err("Port must be between 1 and 65535".to_string());
    }
    let ttl = normalize_session_affinity_ttl(settings.routing_session_affinity_ttl)?;
    let _guard = cache.refresh_lock.lock().map_err(|_| "Agent configuration status refresh lock is poisoned".to_string())?;
    let (previous, config) = update_gui_and_patch(
        gui_config_state.inner(),
        |next| {
            next.port = settings.port;
            next.allow_lan = settings.allow_lan;
            next.host = if settings.allow_lan { "0.0.0.0" } else { "127.0.0.1" }.to_string();
            next.routing_session_affinity = settings.routing_session_affinity;
            next.routing_session_affinity_ttl = ttl;
            next.disable_cooling = settings.disable_cooling;
            next.request_retry = settings.request_retry;
            next.max_retry_credentials = settings.max_retry_credentials;
            next.max_retry_interval = settings.max_retry_interval;
            next.streaming_bootstrap_retries = settings.streaming_bootstrap_retries;
            Ok(())
        },
        true,
        patch_core_network_routing_settings,
        |c| gui_config_state.update_network_routing(c),
    )?;
    if config.port != previous.port {
        clear_cache_best_effort(cache.inner());
    }
    Ok(CoreConfigView::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_network_endpoint_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    cache: crate::runtime::State<'_, AgentConfigStatusCache>,
    settings: GuiNetworkEndpointSettings,
) -> Result<CoreConfigView, String> {
    if settings.port == 0 {
        return Err("Port must be between 1 and 65535".to_string());
    }
    let host = normalize_optional_config_string(settings.host, "Listen IP")?;
    if !is_valid_listen_host(&host) {
        return Err("Listen address must be empty, localhost, or a valid IPv4 or IPv6 address".to_string());
    }
    let (previous, config) = update_gui_and_patch(
        gui_config_state.inner(),
        |next| {
            next.host = host;
            next.allow_lan = !is_loopback_host(&next.host);
            next.port = settings.port;
            if settings.proxy_url.is_some() || settings.proxy_override.is_some() {
                let proxy_url = network_proxy::normalize_optional_proxy_url(settings.proxy_url.as_deref().unwrap_or(&next.proxy_url))?;
                next.proxy_override = settings.proxy_override.unwrap_or_else(|| !proxy_url.is_empty());
                next.proxy_url = if next.proxy_override { proxy_url } else { network_proxy::detect() };
            }
            Ok(())
        },
        true,
        patch_core_network_endpoint_settings,
        |c| gui_config_state.update_network_endpoint(c),
    )?;
    if config.host != previous.host || config.port != previous.port {
        clear_cache_best_effort(cache.inner());
    }
    Ok(CoreConfigView::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_retry_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    settings: GuiRetrySettings,
) -> Result<CoreConfigView, String> {
    let (_, config) = update_gui_and_patch(
        gui_config_state.inner(),
        |next| {
            next.disable_cooling = settings.disable_cooling;
            next.request_retry = settings.request_retry;
            next.max_retry_credentials = settings.max_retry_credentials;
            next.max_retry_interval = settings.max_retry_interval;
            next.streaming_bootstrap_retries = settings.streaming_bootstrap_retries;
            Ok(())
        },
        false,
        patch_core_retry_settings,
        |c| gui_config_state.update_retry_settings(c),
    )?;
    Ok(CoreConfigView::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_session_routing_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    settings: GuiSessionRoutingSettings,
) -> Result<CoreConfigView, String> {
    let ttl = normalize_session_affinity_ttl(settings.routing_session_affinity_ttl)?;
    let (_, config) = update_gui_and_patch(
        gui_config_state.inner(),
        |next| {
            next.routing_session_affinity = settings.routing_session_affinity;
            next.routing_session_affinity_ttl = ttl;
            Ok(())
        },
        false,
        patch_core_session_routing_settings,
        |c| gui_config_state.update_session_routing(c),
    )?;
    Ok(CoreConfigView::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_core_config_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<CoreConfigView, String> {
    let settings = current_core_config_settings(gui_config_state.inner())?;
    let config = gui_config_state.sync_core_settings(&settings)?;
    let api_keys = gui_api_key_values(&config.api_keys);
    if api_keys != settings.api_keys {
        patch_core_api_keys(&api_keys)?;
    }
    Ok(CoreConfigView::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_core_logging_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    settings: CoreLoggingSettingsInput,
) -> Result<CoreConfigView, String> {
    if !(1..=3600).contains(&settings.redis_usage_queue_retention_seconds) {
        return Err("Redis usage queue retention must be between 1 and 3600 seconds".to_string());
    }
    let previous = current_core_config_settings(gui_config_state.inner())?;
    let mut next = previous.clone();
    next.debug = settings.debug;
    next.commercial_mode = settings.commercial_mode;
    next.logging_to_file = settings.logging_to_file;
    next.logs_max_total_size_mb = settings.logs_max_total_size_mb;
    next.error_logs_max_files = settings.error_logs_max_files;
    next.usage_statistics_enabled = settings.usage_statistics_enabled;
    next.redis_usage_queue_retention_seconds = settings.redis_usage_queue_retention_seconds;
    let config = patch_with_rollback(&previous, &next, patch_core_logging_settings, |c| {
        gui_config_state.sync_core_logging_settings(c)
    })?;
    Ok(CoreConfigView::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn add_core_api_key(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    api_key: String,
    remark: String,
) -> Result<CoreConfigView, String> {
    let (api_key, remark) = (api_key.trim().to_string(), remark.trim().to_string());
    validate_core_api_key(&api_key)?;
    validate_api_key_remark(&remark)?;
    mutate_core_api_keys(gui_config_state.inner(), |keys| {
        if keys.iter().any(|k| k == &api_key) {
            return Err("This authentication key already exists".to_string());
        }
        keys.push(api_key.clone());
        Ok(Some(GuiApiKeyEntry { key: api_key, remark }))
    })
}

pub(crate) fn replace_core_api_key_value(api_keys: &mut [String], original: &str, replacement: String) -> Result<(), String> {
    let index = api_keys
        .iter()
        .position(|k| k == original)
        .ok_or("The authentication key to edit does not exist. Refresh and try again")?;
    if replacement != original && api_keys.iter().any(|k| k == &replacement) {
        return Err("This authentication key already exists".to_string());
    }
    api_keys[index] = replacement;
    Ok(())
}

pub(crate) fn remove_core_api_key_value(api_keys: &mut Vec<String>, api_key: &str) -> Result<(), String> {
    let index = api_keys
        .iter()
        .position(|k| k == api_key)
        .ok_or("The authentication key to delete does not exist. Refresh and try again")?;
    api_keys.remove(index);
    Ok(())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn update_core_api_key(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    original_api_key: String,
    api_key: String,
    remark: String,
) -> Result<CoreConfigView, String> {
    let (original, api_key, remark) = (original_api_key.trim(), api_key.trim().to_string(), remark.trim().to_string());
    if original.is_empty() {
        return Err("The authentication key to edit cannot be empty".to_string());
    }
    validate_core_api_key(&api_key)?;
    validate_api_key_remark(&remark)?;
    mutate_core_api_keys(gui_config_state.inner(), |keys| {
        replace_core_api_key_value(keys, original, api_key.clone())?;
        Ok(Some(GuiApiKeyEntry { key: api_key, remark }))
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn delete_core_api_key(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    api_key: String,
) -> Result<CoreConfigView, String> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err("The authentication key to delete cannot be empty".to_string());
    }
    mutate_core_api_keys(gui_config_state.inner(), |keys| {
        remove_core_api_key_value(keys, api_key)?;
        Ok(None)
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_core_management_secret_key(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<Option<String>, String> {
    let config = gui_config_state.snapshot()?;
    let key = config.management_secret_key.trim();
    Ok((!key.is_empty() && !is_hashed_management_secret_key(key)).then(|| key.to_string()))
}

fn update_management_secret_key(gui_config_state: &GuiConfigState, secret_key: String) -> Result<CoreConfigView, String> {
    let previous = gui_config_state.snapshot()?;
    let config = patch_with_rollback(
        &previous.management_secret_key,
        &secret_key,
        |k| patch_core_management_secret_key(k),
        |k| gui_config_state.set_management_secret_key(k.clone()),
    )?;
    Ok(CoreConfigView::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_core_management_secret_key(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    secret_key: String,
) -> Result<CoreConfigView, String> {
    update_management_secret_key(gui_config_state.inner(), normalize_management_secret_key(secret_key)?)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn clear_core_management_secret_key(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<CoreConfigView, String> {
    update_management_secret_key(gui_config_state.inner(), String::new())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_core_plugins_enabled(gui_config_state: crate::runtime::State<'_, GuiConfigState>, enabled: bool) -> Result<CoreConfigView, String> {
    update_core_setting(gui_config_state.inner(), |s| (std::mem::replace(&mut s.plugins_enabled, enabled), enabled), |&v| patch_core_plugins_enabled(v), false)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_core_request_log(gui_config_state: crate::runtime::State<'_, GuiConfigState>, enabled: bool) -> Result<CoreConfigView, String> {
    update_core_setting(gui_config_state.inner(), |s| (std::mem::replace(&mut s.request_log, enabled), enabled), |&v| patch_core_request_log(v), true)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_core_routing_strategy(gui_config_state: crate::runtime::State<'_, GuiConfigState>, strategy: String) -> Result<CoreConfigView, String> {
    validate_routing_strategy(&strategy)?;
    update_core_setting(gui_config_state.inner(), |s| (std::mem::replace(&mut s.routing_strategy, strategy.clone()), strategy), |v| patch_core_routing_strategy(v), false)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_core_proxy_url(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    proxy_url: String,
    proxy_override: Option<bool>,
) -> Result<CoreConfigView, String> {
    Ok(CoreConfigView::from(&network_proxy::set_proxy(gui_config_state.inner(), proxy_url, proxy_override)?))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_core_session_affinity(gui_config_state: crate::runtime::State<'_, GuiConfigState>, enabled: bool) -> Result<CoreConfigView, String> {
    update_core_setting(gui_config_state.inner(), |s| (std::mem::replace(&mut s.routing_session_affinity, enabled), enabled), |&v| patch_core_session_affinity(v), true)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_core_session_affinity_ttl(gui_config_state: crate::runtime::State<'_, GuiConfigState>, ttl: String) -> Result<CoreConfigView, String> {
    let ttl = normalize_session_affinity_ttl(ttl)?;
    update_core_setting(gui_config_state.inner(), |s| (std::mem::replace(&mut s.routing_session_affinity_ttl, ttl.clone()), ttl), |v| patch_core_session_affinity_ttl(v), true)
}
