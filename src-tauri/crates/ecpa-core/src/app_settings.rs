use super::*;

pub type UsageViewPreferences = std::collections::BTreeMap<String, String>;

pub(crate) fn read_json_file_opt<T: serde::de::DeserializeOwned>(path: &Path, label: &str) -> Result<Option<T>, String> {
    match fs::read(path) {
        Ok(content) => serde_json::from_slice(&content).map(Some).map_err(|e| format!("Failed to parse {label}: {e}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Failed to read {label}: {error}")),
    }
}

pub(crate) fn read_json_file_or_default<T: serde::de::DeserializeOwned + Default>(path: &Path, label: &str) -> Result<T, String> {
    Ok(read_json_file_opt(path, label)?.unwrap_or_default())
}

pub(crate) fn write_json_file<T: Serialize>(path: &Path, value: &T, pretty: bool) -> Result<(), String> {
    let bytes = if pretty { serde_json::to_vec_pretty(value) } else { serde_json::to_vec(value) }.map_err(|e| e.to_string())?;
    write_bytes_atomically(path, &bytes)
}

#[ecpa_macros::ecpa_command]
pub fn get_usage_view_preferences() -> Result<UsageViewPreferences, String> {
    read_json_file_or_default(&core_base_dir()?.join("usage-view-preferences.json"), "usage preferences")
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_usage_view_preferences(values: UsageViewPreferences) -> Result<(), String> {
    if values.len() > 100 || values.iter().any(|(k, v)| {
        !(k.starts_with("cpa-gui.usage-") || k == "cpa-gui.pricing-sync-source.v1") || k.len() > 128 || v.len() > 16_384
    }) {
        return Err("Invalid usage preferences".into());
    }
    write_json_file(&core_base_dir()?.join("usage-view-preferences.json"), &values, true)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn health_check() -> &'static str { "EasyCLIProxyAPI Rust backend is ready" }

#[ecpa_macros::ecpa_command]
pub(crate) fn detect_core_platform() -> Result<CorePlatform, String> { current_core_platform() }

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_core_status(app: crate::runtime::AppHandle) -> Result<CoreStatus, String> {
    crate::runtime::async_runtime::spawn_blocking(move || {
        let config = app.state::<GuiConfigState>().snapshot()?;
        current_core_status(Some(app.state::<CoreProcessState>().inner()), Some(config.port))
    }).await.map_err(|e| format!("Kernel status background task failed: {e}"))?
}

pub fn emit_core_status(app: &crate::runtime::AppHandle, status: &CoreStatus) {
    app.host().on_core_status_changed(status);
    let _ = app.emit(CORE_STATUS_EVENT, status);
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_gui_settings(gui_config_state: crate::runtime::State<'_, GuiConfigState>) -> Result<GuiSettings, String> {
    Ok(GuiSettings::from(&gui_config_state.snapshot()?))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn resolve_api_access_remarks(
    queries: Vec<ApiAccessRemarkQuery>, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<Vec<Option<String>>, String> {
    let config = gui_config_state.snapshot()?;
    queries.into_iter().map(|q| resolve_api_access_remark(&config, &q)).collect()
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum RemarkChange {
    Edit(ApiAccessRemarkUpdate),
    Move {
        #[serde(rename = "providerSection")]
        section: String,
        moves: Vec<(ApiAccessRemarkLocator, ApiAccessRemarkLocator)>,
    },
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_api_access_remark(
    update: RemarkChange, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<(), String> {
    gui_config_state.update(|config| apply_api_access_remark_update(config, update))?;
    Ok(())
}

fn push_len_prefixed(buf: &mut Vec<u8>, text: &str) {
    buf.extend_from_slice(&(text.len() as u64).to_be_bytes());
    buf.extend_from_slice(text.as_bytes());
}

fn api_access_locator_identity(provider_section: &str, locator: &ApiAccessRemarkLocator) -> Option<(String, Vec<String>)> {
    let mut hashes: Vec<_> = locator.api_keys.iter().filter_map(|k| api_access_key_hash(k)).collect();
    hashes.sort();
    hashes.dedup();
    if hashes.is_empty() { return None; }
    let mut id = Vec::new();
    for s in [provider_section.trim(), locator.provider_name.trim(), locator.base_url.trim()] { push_len_prefixed(&mut id, s); }
    id.extend_from_slice(&(hashes.len() as u64).to_be_bytes());
    for h in &hashes { push_len_prefixed(&mut id, h); }
    if !locator.config_identity.is_empty() { push_len_prefixed(&mut id, &locator.config_identity); }
    Some((sha256_bytes(&id), hashes))
}

fn find_api_access_record_remark(config: &GuiConfigFile, section: &str, locator: &ApiAccessRemarkLocator) -> Option<String> {
    let (record_hash, hashes) = api_access_locator_identity(section, locator)?;
    let mut exact = None;
    for e in config.api_access_remarks.iter().filter(|e| e.provider_section == section && e.record_hash == record_hash && hashes.contains(&e.api_key_hash)) {
        exact = Some(e.remark.clone());
        if !e.remark.is_empty() { break; }
    }
    exact
}

pub fn resolve_api_access_remark(config: &GuiConfigFile, query: &ApiAccessRemarkQuery) -> Result<Option<String>, String> {
    validate_api_access_provider_section(&query.provider_section)?;
    let mut locators = vec![query.locator.clone()];
    if matches!(query.provider_section.as_str(), "gemini-api-key" | "codex-api-key" | "claude-api-key") && !query.locator.provider_name.trim().is_empty() {
        let mut unnamed = query.locator.clone();
        unnamed.provider_name.clear();
        locators.push(unnamed);
    }
    for mut locator in locators {
        if let Some(r) = find_api_access_record_remark(config, &query.provider_section, &locator) { return Ok(Some(r)); }
        if !locator.config_identity.is_empty() {
            locator.config_identity.clear();
            if let Some(r) = find_api_access_record_remark(config, &query.provider_section, &locator) { return Ok(Some(r)); }
        }
    }
    // Only legacy entries without a record hash were scoped to a key alone.
    let hashes: Vec<_> = query.locator.api_keys.iter().filter_map(|k| api_access_key_hash(k)).collect();
    let mut legacy = config.api_access_remarks.iter().filter(|e| {
        e.provider_section == query.provider_section && e.record_hash.is_empty() && hashes.contains(&e.api_key_hash)
    });
    let Some(first) = legacy.next() else { return Ok(None); };
    Ok(legacy.all(|e| e.remark == first.remark).then(|| first.remark.clone()))
}

pub(crate) fn apply_api_access_remark_update(config: &mut GuiConfigFile, update: RemarkChange) -> Result<(), String> {
    let update = match update {
        RemarkChange::Edit(update) => update,
        RemarkChange::Move { section, moves } => {
            validate_api_access_provider_section(&section)?;
            // Resolve all source hashes before modifying any of them, including priority swaps.
            let mut replacements = std::collections::HashMap::new();
            let mut destinations = HashSet::new();
            for (before, after) in moves {
                let Some((from, keys)) = api_access_locator_identity(&section, &before) else { continue };
                let Some((to, next_keys)) = api_access_locator_identity(&section, &after) else { continue };
                if keys != next_keys || !destinations.insert(to.clone()) || replacements.insert(from, to).is_some() {
                    return Err("Ambiguous remark migration".into());
                }
            }
            config.api_access_remarks.retain_mut(|entry| {
                if entry.provider_section != section { return true; }
                if let Some(to) = replacements.get(&entry.record_hash) {
                    entry.record_hash.clone_from(to);
                    return true;
                }
                !destinations.contains(&entry.record_hash)
            });
            return Ok(());
        }
    };
    let section = update.provider_section;
    validate_api_access_provider_section(&section)?;
    let remark = update.remark.trim().to_string();
    validate_api_key_remark(&remark)?;
    let collect_ids = |recs: &[ApiAccessRemarkLocator]| -> Vec<_> { recs.iter().filter_map(|l| api_access_locator_identity(&section, l)).collect() };
    let (prev, next) = (collect_ids(&update.previous_records), collect_ids(&update.records));
    let all_hashes: HashSet<_> = collect_ids(&update.all_records).into_iter().map(|(h, _)| h).collect();
    let replace: HashSet<_> = prev.iter().chain(next.iter()).map(|(h, _)| h.clone()).collect();
    let migrations: Vec<_> = update.all_records.iter().filter_map(|locator| {
        let (h, keys) = api_access_locator_identity(&section, locator)?;
        let r = resolve_api_access_remark(config, &ApiAccessRemarkQuery { provider_section: section.clone(), locator: locator.clone() }).ok()?.unwrap_or_default();
        Some((h, keys, r))
    }).collect();

    config.api_access_remarks.retain(|e| {
        e.provider_section != section || (!e.record_hash.is_empty() && all_hashes.contains(&e.record_hash) && !replace.contains(&e.record_hash))
    });
    let mut inserted: HashSet<_> = config.api_access_remarks.iter()
        .filter(|e| e.provider_section == section && !e.record_hash.is_empty()).map(|e| e.record_hash.clone()).collect();
    for (record_hash, keys, entry_remark) in next.into_iter().map(|(h, k)| (h, k, remark.clone())).chain(migrations) {
        if !inserted.insert(record_hash.clone()) { continue; }
        config.api_access_remarks.extend(keys.into_iter().map(|api_key_hash| GuiApiAccessRemark {
            provider_section: section.clone(), api_key_hash, record_hash: record_hash.clone(), remark: entry_remark.clone(),
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[ecpa_macros::ecpa_command]
pub(crate) fn set_app_locale(
    app: crate::runtime::AppHandle, process_state: crate::runtime::State<'_, CoreProcessState>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>, locale: String,
) -> Result<String, String> {
    let config = gui_config_state.set_locale(locale)?;
    if let Ok(status) = current_core_status(Some(process_state.inner()), Some(config.port)) {
        app.host().on_locale_changed(&config.locale, &status);
    }
    Ok(config.locale)
}

pub(crate) fn app_autostart_enabled(app: &crate::runtime::AppHandle) -> Result<bool, String> { app.host().autostart_enabled() }
pub(crate) fn set_app_autostart_enabled(app: &crate::runtime::AppHandle, enabled: bool) -> Result<(), String> { app.host().set_autostart_enabled(enabled) }

pub(crate) fn software_settings(app: &crate::runtime::AppHandle, config: &GuiConfigFile) -> Result<SoftwareSettings, String> {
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
    let (path, legacy) = (gui_config_path()?, legacy_gui_config_path()?);
    let saved: GuiConfigFile = if path.is_file() {
        toml::from_str(&fs::read_to_string(path).map_err(|e| e.to_string())?).map_err(|_| "Invalid desktop settings")?
    } else if legacy.is_file() {
        serde_norway::from_str(&fs::read_to_string(legacy).map_err(|e| e.to_string())?).map_err(|_| "Invalid legacy desktop settings")?
    } else { GuiConfigFile::default() };
    Ok(GuiConfigFile {
        close_behavior: saved.close_behavior, start_core_on_launch: saved.start_core_on_launch,
        silent_start: saved.silent_start, default_terminal: saved.default_terminal, ..Default::default()
    })
}

fn write_desktop_preferences(state: &GuiConfigState, settings: &SoftwareSettingsInput, terminal: &str) -> Result<GuiConfigFile, String> {
    let (path, legacy) = (gui_config_path()?, legacy_gui_config_path()?);
    let mut current = state.inner.lock().map_err(|_| "Desktop settings lock unavailable")?;
    if !path.is_file() && legacy.is_file() {
        let mut doc: serde_norway::Value = serde_norway::from_str(&fs::read_to_string(&legacy).map_err(|e| e.to_string())?).map_err(|_| "Invalid legacy desktop settings")?;
        doc["close-behavior"] = settings.close_behavior.as_str().into();
        doc["start-core-on-launch"] = settings.start_core_on_launch.into();
        doc["silent-start"] = settings.silent_start_enabled.into();
        doc["default-terminal"] = terminal.into();
        write_bytes_atomically(&legacy, serde_norway::to_string(&doc).map_err(|e| e.to_string())?.as_bytes())?;
    } else {
        let mut doc = if path.is_file() {
            fs::read_to_string(&path).map_err(|e| e.to_string())?.parse::<toml_edit::DocumentMut>().map_err(|_| "Invalid desktop settings")?
        } else { toml_edit::DocumentMut::new() };
        doc["close-behavior"] = toml_edit::value(settings.close_behavior.as_str());
        doc["start-core-on-launch"] = toml_edit::value(settings.start_core_on_launch);
        doc["silent-start"] = toml_edit::value(settings.silent_start_enabled);
        doc["default-terminal"] = toml_edit::value(terminal);
        write_bytes_atomically(&path, doc.to_string().as_bytes())?;
    }
    (current.close_behavior, current.start_core_on_launch, current.silent_start, current.default_terminal) =
        (settings.close_behavior, settings.start_core_on_launch, settings.silent_start_enabled, terminal.to_owned());
    Ok(current.clone())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_software_settings(
    app: crate::runtime::AppHandle, gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<SoftwareSettings, String> {
    software_settings(&app, &gui_config_state.snapshot()?)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn save_software_settings(
    app: crate::runtime::AppHandle, gui_config_state: crate::runtime::State<'_, GuiConfigState>, settings: SoftwareSettingsInput,
) -> Result<SoftwareSettings, String> {
    let previous = gui_config_state.snapshot()?;
    let previous_autostart = app_autostart_enabled(&app)?;
    let autostart_changed = previous_autostart != settings.autostart_enabled;
    let default_terminal = normalize_agent_terminal(&settings.default_terminal);
    if autostart_changed { set_app_autostart_enabled(&app, settings.autostart_enabled)?; }
    let unchanged = previous.close_behavior == settings.close_behavior && previous.start_core_on_launch == settings.start_core_on_launch
        && previous.silent_start == settings.silent_start_enabled && previous.default_terminal == default_terminal;
    let config = if unchanged { previous } else {
        let result = if app.state::<remote_cpa::RemoteCpaState>().external_dispatch.load(Ordering::Acquire) {
            write_desktop_preferences(gui_config_state.inner(), &settings, &default_terminal)
        } else {
            gui_config_state.set_software_preferences(settings.close_behavior, settings.start_core_on_launch, settings.silent_start_enabled, default_terminal)
        };
        result.map_err(|error| match autostart_changed.then(|| set_app_autostart_enabled(&app, previous_autostart).err()).flatten() {
            Some(rollback) => format!("{error}; failed to roll back startup settings: {rollback}"),
            None => error,
        })?
    };
    software_settings(&app, &config)
}
