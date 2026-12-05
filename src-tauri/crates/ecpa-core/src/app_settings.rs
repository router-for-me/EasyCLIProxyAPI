use super::*;

pub type UsageViewPreferences = std::collections::BTreeMap<String, String>;

#[ecpa_macros::ecpa_command]
pub fn get_usage_view_preferences() -> Result<UsageViewPreferences, String> {
    let path = core_base_dir()?.join("usage-view-preferences.json");
    match fs::read(&path) {
        Ok(content) => serde_json::from_slice(&content)
            .map_err(|error| format!("Failed to parse usage preferences: {error}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Default::default()),
        Err(error) => Err(format!("Failed to read usage preferences: {error}")),
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_usage_view_preferences(values: UsageViewPreferences) -> Result<(), String> {
    if values.iter().any(|(key, value)| {
        !(key.starts_with("cpa-gui.usage-") || key == "cpa-gui.pricing-sync-source.v1")
            || key.len() > 128 || value.len() > 16_384
    }) || values.len() > 100 {
        return Err("Invalid usage preferences".into());
    }
    let content = serde_json::to_vec_pretty(&values).map_err(|error| error.to_string())?;
    write_bytes_atomically(&core_base_dir()?.join("usage-view-preferences.json"), &content)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn health_check() -> &'static str {
    "EasyCLIProxyAPI Rust backend is ready"
}

#[ecpa_macros::ecpa_command]
pub(crate) fn detect_core_platform() -> Result<CorePlatform, String> {
    current_core_platform()
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_core_status(app: crate::runtime::AppHandle) -> Result<CoreStatus, String> {
    crate::runtime::async_runtime::spawn_blocking(move || {
        let config = app.state::<GuiConfigState>().snapshot()?;
        current_core_status(
            Some(app.state::<CoreProcessState>().inner()),
            Some(config.port),
        )
    })
    .await
    .map_err(|error| format!("Kernel status background task failed: {error}"))?
}

pub fn emit_core_status(app: &crate::runtime::AppHandle, status: &CoreStatus) {
    app.host().on_core_status_changed(status);
    let _ = app.emit(CORE_STATUS_EVENT, status);
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_gui_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<GuiSettings, String> {
    let config = gui_config_state.snapshot()?;
    Ok(GuiSettings::from(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn resolve_api_access_remarks(
    queries: Vec<ApiAccessRemarkQuery>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<Vec<String>, String> {
    let config = gui_config_state.snapshot()?;
    queries
        .into_iter()
        .map(|query| resolve_api_access_remark(&config, &query))
        .collect()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_api_access_remark(
    update: ApiAccessRemarkUpdate,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<(), String> {
    gui_config_state.update(|config| apply_api_access_remark_update(config, update))?;
    Ok(())
}

fn api_access_locator_identity(
    provider_section: &str,
    locator: &ApiAccessRemarkLocator,
) -> Option<(String, Vec<String>)> {
    let mut api_key_hashes = locator
        .api_keys
        .iter()
        .filter_map(|key| api_access_key_hash(key))
        .collect::<Vec<_>>();
    api_key_hashes.sort();
    api_key_hashes.dedup();
    if api_key_hashes.is_empty() {
        return None;
    }

    let mut identity = Vec::new();
    for component in [
        provider_section.trim(),
        locator.provider_name.trim(),
        locator.base_url.trim(),
    ] {
        identity.extend_from_slice(&(component.len() as u64).to_be_bytes());
        identity.extend_from_slice(component.as_bytes());
    }
    identity.extend_from_slice(&(api_key_hashes.len() as u64).to_be_bytes());
    for hash in &api_key_hashes {
        identity.extend_from_slice(&(hash.len() as u64).to_be_bytes());
        identity.extend_from_slice(hash.as_bytes());
    }
    if !locator.config_identity.is_empty() {
        identity.extend_from_slice(&(locator.config_identity.len() as u64).to_be_bytes());
        identity.extend_from_slice(locator.config_identity.as_bytes());
    }
    Some((sha256_bytes(&identity), api_key_hashes))
}

fn find_api_access_record_remark(
    config: &GuiConfigFile,
    provider_section: &str,
    locator: &ApiAccessRemarkLocator,
) -> Option<String> {
    let (record_hash, api_key_hashes) = api_access_locator_identity(provider_section, locator)?;
    let exact_entries = config.api_access_remarks.iter().filter(|entry| {
        entry.provider_section == provider_section
            && entry.record_hash == record_hash
            && api_key_hashes.contains(&entry.api_key_hash)
    });
    let mut exact_remark = None;
    for entry in exact_entries {
        exact_remark = Some(entry.remark.clone());
        if !entry.remark.is_empty() {
            break;
        }
    }
    exact_remark
}

pub fn resolve_api_access_remark(
    config: &GuiConfigFile,
    query: &ApiAccessRemarkQuery,
) -> Result<String, String> {
    validate_api_access_provider_section(&query.provider_section)?;
    let mut locators = vec![query.locator.clone()];
    if matches!(
        query.provider_section.as_str(),
        "gemini-api-key" | "codex-api-key" | "claude-api-key"
    ) && !query.locator.provider_name.trim().is_empty()
    {
        let mut unnamed = query.locator.clone();
        unnamed.provider_name.clear();
        locators.push(unnamed);
    }

    for mut locator in locators {
        if let Some(remark) =
            find_api_access_record_remark(config, &query.provider_section, &locator)
        {
            return Ok(remark);
        }
        if !locator.config_identity.is_empty() {
            locator.config_identity.clear();
            if let Some(remark) =
                find_api_access_record_remark(config, &query.provider_section, &locator)
            {
                return Ok(remark);
            }
        }
    }

    let api_key_hashes = query
        .locator
        .api_keys
        .iter()
        .filter_map(|key| api_access_key_hash(key))
        .collect::<Vec<_>>();
    if api_key_hashes.is_empty() {
        return Ok(String::new());
    }

    if let Some(remark) = api_key_hashes.iter().find_map(|hash| {
        config
            .api_access_remarks
            .iter()
            .find(|entry| {
                entry.provider_section == query.provider_section
                    && entry.api_key_hash == *hash
                    && !entry.remark.trim().is_empty()
            })
            .map(|entry| entry.remark.clone())
    }) {
        return Ok(remark);
    }

    if let Some(remark) = api_key_hashes.iter().find_map(|hash| {
        config
            .api_access_remarks
            .iter()
            .find(|entry| entry.api_key_hash == *hash && !entry.remark.trim().is_empty())
            .map(|entry| entry.remark.clone())
    }) {
        return Ok(remark);
    }

    Ok(String::new())
}

pub(crate) fn apply_api_access_remark_update(
    config: &mut GuiConfigFile,
    update: ApiAccessRemarkUpdate,
) -> Result<(), String> {
    validate_api_access_provider_section(&update.provider_section)?;
    let remark = update.remark.trim().to_string();
    validate_api_key_remark(&remark)?;
    let previous_records = update
        .previous_records
        .iter()
        .filter_map(|locator| api_access_locator_identity(&update.provider_section, locator))
        .collect::<Vec<_>>();
    let next_records = update
        .records
        .iter()
        .filter_map(|locator| api_access_locator_identity(&update.provider_section, locator))
        .collect::<Vec<_>>();
    let all_records = update
        .all_records
        .iter()
        .filter_map(|locator| api_access_locator_identity(&update.provider_section, locator))
        .collect::<Vec<_>>();
    let record_hashes_to_replace = previous_records
        .iter()
        .chain(next_records.iter())
        .map(|(record_hash, _)| record_hash.clone())
        .collect::<HashSet<_>>();
    let provider_section = update.provider_section;
    let legacy_migrations = update
        .all_records
        .iter()
        .filter_map(|locator| {
            let (record_hash, api_key_hashes) =
                api_access_locator_identity(&provider_section, locator)?;
            let remark = resolve_api_access_remark(
                config,
                &ApiAccessRemarkQuery {
                    provider_section: provider_section.clone(),
                    locator: locator.clone(),
                },
            )
            .ok()?;
            Some((record_hash, api_key_hashes, remark))
        })
        .collect::<Vec<_>>();

    config.api_access_remarks.retain(|entry| {
        entry.provider_section != provider_section
            || (!entry.record_hash.is_empty()
                && all_records
                    .iter()
                    .any(|(hash, _)| *hash == entry.record_hash)
                && !record_hashes_to_replace.contains(&entry.record_hash))
    });
    let mut inserted_record_hashes = config
        .api_access_remarks
        .iter()
        .filter(|entry| entry.provider_section == provider_section && !entry.record_hash.is_empty())
        .map(|entry| entry.record_hash.clone())
        .collect::<HashSet<_>>();
    for (record_hash, api_key_hashes) in next_records {
        if !inserted_record_hashes.insert(record_hash.clone()) {
            continue;
        }
        config
            .api_access_remarks
            .extend(
                api_key_hashes
                    .into_iter()
                    .map(|api_key_hash| GuiApiAccessRemark {
                        provider_section: provider_section.clone(),
                        api_key_hash,
                        record_hash: record_hash.clone(),
                        remark: remark.clone(),
                    }),
            );
    }
    for (record_hash, api_key_hashes, legacy_remark) in legacy_migrations {
        if !inserted_record_hashes.insert(record_hash.clone()) {
            continue;
        }
        config
            .api_access_remarks
            .extend(
                api_key_hashes
                    .into_iter()
                    .map(|api_key_hash| GuiApiAccessRemark {
                        provider_section: provider_section.clone(),
                        api_key_hash,
                        record_hash: record_hash.clone(),
                        remark: legacy_remark.clone(),
                    }),
            );
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[ecpa_macros::ecpa_command]
pub(crate) fn set_app_locale(
    app: crate::runtime::AppHandle,
    process_state: crate::runtime::State<'_, CoreProcessState>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    locale: String,
) -> Result<String, String> {
    let config = gui_config_state.set_locale(locale)?;
    if let Ok(status) = current_core_status(Some(process_state.inner()), Some(config.port)) {
        app.host().on_locale_changed(&config.locale, &status);
    }
    Ok(config.locale)
}

pub(crate) fn app_autostart_enabled(app: &crate::runtime::AppHandle) -> Result<bool, String> {
    app.host().autostart_enabled()
}

pub(crate) fn set_app_autostart_enabled(
    app: &crate::runtime::AppHandle,
    enabled: bool,
) -> Result<(), String> {
    app.host().set_autostart_enabled(enabled)
}

pub(crate) fn software_settings(
    app: &crate::runtime::AppHandle,
    config: &GuiConfigFile,
) -> Result<SoftwareSettings, String> {
    Ok(SoftwareSettings {
        close_behavior: config.close_behavior,
        autostart_enabled: app_autostart_enabled(app)?,
        start_core_on_launch: config.start_core_on_launch,
        silent_start_enabled: config.silent_start,
        default_terminal: normalize_agent_terminal(&config.default_terminal),
        available_terminals: available_agent_terminals(),
    })
}

pub(crate) fn desktop_preferences_only() -> Result<GuiConfigFile, String> {
    let path = gui_config_path()?;
    let legacy = legacy_gui_config_path()?;
    let saved: GuiConfigFile = if path.is_file() {
        toml::from_str(&fs::read_to_string(path).map_err(|e| e.to_string())?).map_err(|_| "Invalid desktop settings")?
    } else if legacy.is_file() {
        serde_norway::from_str(&fs::read_to_string(legacy).map_err(|e| e.to_string())?).map_err(|_| "Invalid legacy desktop settings")?
    } else { GuiConfigFile::default() };
    Ok(GuiConfigFile { close_behavior: saved.close_behavior, start_core_on_launch: saved.start_core_on_launch, silent_start: saved.silent_start, default_terminal: saved.default_terminal, ..Default::default() })
}

fn write_desktop_preferences(state: &GuiConfigState, settings: &SoftwareSettingsInput, terminal: &str) -> Result<GuiConfigFile, String> {
    let path = gui_config_path()?;
    let legacy = legacy_gui_config_path()?;
    let mut current = state.inner.lock().map_err(|_| "Desktop settings lock unavailable")?;
    if !path.is_file() && legacy.is_file() {
        let mut document: serde_norway::Value = serde_norway::from_str(&fs::read_to_string(&legacy).map_err(|e| e.to_string())?).map_err(|_| "Invalid legacy desktop settings")?;
        document["close-behavior"] = settings.close_behavior.as_str().into();
        document["start-core-on-launch"] = settings.start_core_on_launch.into();
        document["silent-start"] = settings.silent_start_enabled.into();
        document["default-terminal"] = terminal.into();
        write_bytes_atomically(&legacy, serde_norway::to_string(&document).map_err(|e| e.to_string())?.as_bytes())?;
    } else {
        let mut document = if path.is_file() { fs::read_to_string(&path).map_err(|e| e.to_string())?.parse::<toml_edit::DocumentMut>().map_err(|_| "Invalid desktop settings")? } else { toml_edit::DocumentMut::new() };
        document["close-behavior"] = toml_edit::value(settings.close_behavior.as_str());
        document["start-core-on-launch"] = toml_edit::value(settings.start_core_on_launch);
        document["silent-start"] = toml_edit::value(settings.silent_start_enabled);
        document["default-terminal"] = toml_edit::value(terminal);
        write_bytes_atomically(&path, document.to_string().as_bytes())?;
    }
    current.close_behavior = settings.close_behavior;
    current.start_core_on_launch = settings.start_core_on_launch;
    current.silent_start = settings.silent_start_enabled;
    current.default_terminal = terminal.to_owned();
    Ok(current.clone())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_software_settings(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<SoftwareSettings, String> {
    let config = gui_config_state.snapshot()?;
    software_settings(&app, &config)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_software_settings(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    settings: SoftwareSettingsInput,
) -> Result<SoftwareSettings, String> {
    let previous_config = gui_config_state.snapshot()?;
    let previous_autostart_enabled = app_autostart_enabled(&app)?;
    let autostart_changed = previous_autostart_enabled != settings.autostart_enabled;
    let default_terminal = normalize_agent_terminal(&settings.default_terminal);

    if autostart_changed {
        set_app_autostart_enabled(&app, settings.autostart_enabled)?;
    }

    let config = if previous_config.close_behavior == settings.close_behavior
        && previous_config.start_core_on_launch == settings.start_core_on_launch
        && previous_config.silent_start == settings.silent_start_enabled
        && previous_config.default_terminal == default_terminal
    {
        previous_config
    } else {
        let result = if app.state::<remote_cpa::RemoteCpaState>().external_dispatch.load(Ordering::Acquire) {
            write_desktop_preferences(gui_config_state.inner(), &settings, &default_terminal)
        } else { gui_config_state.set_software_preferences(
            settings.close_behavior,
            settings.start_core_on_launch,
            settings.silent_start_enabled,
            default_terminal.clone(),
        ) };
        match result {
            Ok(config) => config,
            Err(error) => {
                let rollback_error = autostart_changed
                    .then(|| set_app_autostart_enabled(&app, previous_autostart_enabled).err())
                    .flatten();
                return Err(match rollback_error {
                    Some(rollback_error) => {
                        format!("{error}; failed to roll back startup settings: {rollback_error}")
                    }
                    None => error,
                });
            }
        }
    };

    software_settings(&app, &config)
}
