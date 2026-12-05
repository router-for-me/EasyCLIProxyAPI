use ecpa_core::{
    consume_software_write, core_config_settings_from_value, core_install_dir, emit_core_status,
    gui_config_path, normalized_config_path, parse_gui_config_host_presence, path_to_string,
    reconcile_gui_host_and_allow_lan, strip_utf8_bom, sync_gui_config_to_core_config_at,
    validate_gui_config, write_gui_config_to_path, AgentConfigStatusCache,
    ConfigFilesChangedPayload, CoreConfigSettings, CoreProcessState, GuiConfigFile,
    GuiConfigState, CONFIG_FILES_CHANGED_EVENT, CORE_CONFIG_FILE,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

fn paths_refer_to_same_file(left: &Path, right: &Path) -> bool {
    left == right || normalized_config_path(left) == normalized_config_path(right)
}

fn wait_for_config_file_stability(path: &Path) {
    if !path.is_file() {
        return;
    }
    let mut previous = None;
    let mut stable_samples = 0;
    for _ in 0..10 {
        let current = fs::metadata(path)
            .ok()
            .map(|metadata| (metadata.len(), metadata.modified().ok()));
        if current == previous {
            stable_samples += 1;
            if stable_samples >= 2 {
                return;
            }
        } else {
            stable_samples = 0;
            previous = current;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn patch_core_from_gui_config_if_valid(
    config: &GuiConfigFile,
) -> Result<Option<((String, u16), (String, u16))>, String> {
    let path = core_install_dir()?.join(CORE_CONFIG_FILE);
    sync_gui_config_to_core_config_at(&path, config)
}

fn should_restart_core_for_endpoint_change(
    running_endpoint: Option<&(String, u16)>,
    before_endpoint: &(String, u16),
    after_endpoint: &(String, u16),
) -> bool {
    let effective_before = running_endpoint.unwrap_or(before_endpoint);
    effective_before.0.trim() != after_endpoint.0.trim()
        || effective_before.1 != after_endpoint.1
}

fn restart_running_core_after_endpoint_change(app: &ecpa_core::runtime::AppHandle) {
    let Some(process_state) = app.try_state::<CoreProcessState>() else {
        return;
    };
    if process_state.ensure_active().is_err() || process_state.managed_pid().is_none() {
        return;
    }
    let restart_app = app.clone();
    ecpa_core::runtime::async_runtime::spawn(async move {
        match ecpa_core::core_runtime::run_core_command(
            restart_app.clone(),
            ecpa_core::core_runtime::restart_core_process_with_state,
        )
        .await
        {
            Ok(status) => emit_core_status(&restart_app, &status),
            Err(error) => {
                eprintln!(
                    "Failed to automatically restart CPA kernel after GUI configuration bind address change: {error}"
                );
            }
        }
    });
}

fn tracked_configuration_paths(app: &ecpa_core::runtime::AppHandle) -> Result<Vec<PathBuf>, String> {
    let home = app
        .path()
        .home_dir()
        .map_err(|error| format!("Failed to get user directory: {error}"))?;
    let mut paths = vec![
        gui_config_path()?,
        core_install_dir()?.join(CORE_CONFIG_FILE),
    ];
    if let Some(hooks) = app.try_state::<ecpa_core::runtime::RegisteredAgentHooks>() {
        paths.extend(hooks.0.managed_paths(&home));
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn handle_configuration_file_changes(
    app: &ecpa_core::runtime::AppHandle,
    changed_paths: Vec<PathBuf>,
    tracked_paths: &[PathBuf],
) {
    let gui_path = gui_config_path().ok();
    let core_path = core_install_dir()
        .ok()
        .map(|path| path.join(CORE_CONFIG_FILE));
    let gui_state = app.state::<GuiConfigState>();
    let cache = app.state::<AgentConfigStatusCache>();
    let mut payload_paths = Vec::new();
    let mut errors = Vec::new();
    let mut refresh_agents = false;
    let mut tracked_changes: Vec<PathBuf> = Vec::new();

    for path in changed_paths {
        let Some(tracked_path) = tracked_paths
            .iter()
            .find(|tracked| paths_refer_to_same_file(&path, tracked))
            .cloned()
        else {
            continue;
        };
        if consume_software_write(&tracked_path) {
            continue;
        }
        wait_for_config_file_stability(&tracked_path);
        tracked_changes.retain(|existing| !paths_refer_to_same_file(existing, &tracked_path));
        tracked_changes.push(tracked_path);
    }

    payload_paths.extend(tracked_changes.iter().map(|path| path_to_string(path)));
    let is_gui_path = |path: &Path| {
        gui_path
            .as_deref()
            .is_some_and(|gui_path| paths_refer_to_same_file(path, gui_path))
    };
    let is_core_path = |path: &Path| {
        core_path
            .as_deref()
            .is_some_and(|core_path| paths_refer_to_same_file(path, core_path))
    };

    let core_or_gui_changed = tracked_changes
        .iter()
        .any(|path| is_gui_path(path) || is_core_path(path));

    if core_or_gui_changed {
        refresh_agents = true;
        let mut preserve_invalid_gui_file = false;
        let mut preserve_invalid_core_file = false;
        for tracked_path in tracked_changes.iter().rev() {
            if is_gui_path(tracked_path) {
                let previous = gui_state.snapshot().ok();
                let parsed = (|| -> Result<(GuiConfigFile, bool), String> {
                    let raw_content = fs::read_to_string(tracked_path).map_err(|error| {
                        format!(
                            "Failed to read GUI configuration {}: {error}",
                            path_to_string(tracked_path)
                        )
                    })?;
                    let content = strip_utf8_bom(&raw_content);
                    let mut config = toml::from_str::<GuiConfigFile>(content)
                        .map_err(|error| format!("Failed to parse GUI configuration: {error}"))?;
                    let (has_host, has_allow_lan) = parse_gui_config_host_presence(content)?;
                    let reconciled = reconcile_gui_host_and_allow_lan(
                        &mut config,
                        has_host,
                        has_allow_lan,
                        previous.as_ref().map(|item| item.host.as_str()),
                    );
                    config.proxy_url = ecpa_core::network_proxy::resolve(&config);
                    validate_gui_config(&config)?;
                    Ok((config, reconciled))
                })();
                let (config, reconciled) = match parsed {
                    Ok(parsed) => parsed,
                    Err(error) => {
                        errors.push(error);
                        preserve_invalid_gui_file = true;
                        continue;
                    }
                };
                let mut restart_for_endpoint_change = false;
                let result = (|| -> Result<(), String> {
                    gui_state.replace_external(config.clone())?;
                    if reconciled {
                        write_gui_config_to_path(&config, tracked_path)?;
                    }
                    if !preserve_invalid_core_file {
                        if let Some((before_endpoint, after_endpoint)) =
                            patch_core_from_gui_config_if_valid(&config)?
                        {
                            let running_endpoint = app
                                .try_state::<CoreProcessState>()
                                .and_then(|state| state.active_endpoint());
                            restart_for_endpoint_change = should_restart_core_for_endpoint_change(
                                running_endpoint.as_ref(),
                                &before_endpoint,
                                &after_endpoint,
                            );
                        }
                    }
                    cache.clear()?;
                    Ok(())
                })();
                if let Err(error) = result {
                    errors.push(error);
                } else if restart_for_endpoint_change {
                    restart_running_core_after_endpoint_change(app);
                }
                break;
            }

            if is_core_path(tracked_path) {
                let parsed = (|| -> Result<CoreConfigSettings, String> {
                    let content = fs::read_to_string(tracked_path).map_err(|error| {
                        format!("Failed to read kernel configuration {}: {error}", path_to_string(tracked_path))
                    })?;
                    let document = serde_norway::from_str::<serde_norway::Value>(&content)
                        .map_err(|error| format!("Failed to parse kernel configuration: {error}"))?;
                    core_config_settings_from_value(&document)
                })();
                let settings = match parsed {
                    Ok(settings) => settings,
                    Err(error) => {
                        errors.push(error);
                        preserve_invalid_core_file = true;
                        continue;
                    }
                };
                let result = (|| -> Result<(), String> {
                    if preserve_invalid_gui_file {
                        gui_state.replace_core_settings_external(&settings)?;
                    } else {
                        gui_state.sync_core_settings_external(&settings)?;
                    }
                    cache.clear()?;
                    Ok(())
                })();
                if let Err(error) = result {
                    errors.push(error);
                }
                break;
            }
        }
    }

    refresh_agents |= tracked_changes
        .iter()
        .any(|path| !is_gui_path(path) && !is_core_path(path));

    if refresh_agents {
        if let Some(hooks) = app.try_state::<ecpa_core::runtime::RegisteredAgentHooks>() {
            if let Err(error) = hooks
                .0
                .refresh_config_status_cache(app, gui_state.inner(), cache.inner())
            {
                errors.push(error);
            }
        }
    }
    if !payload_paths.is_empty() || !errors.is_empty() {
        let _ = app.emit(
            CONFIG_FILES_CHANGED_EVENT,
            ConfigFilesChangedPayload {
                paths: payload_paths,
                errors,
                affects_core_config: core_or_gui_changed,
            },
        );
    }
}

pub(crate) fn nearest_existing_watch_directory(path: &Path) -> Option<PathBuf> {
    let mut directory = path.parent();
    while let Some(candidate) = directory {
        if candidate.is_dir() {
            return Some(candidate.to_path_buf());
        }
        directory = candidate.parent();
    }
    None
}

fn ensure_configuration_watch_directories(
    watcher: &mut RecommendedWatcher,
    tracked_paths: &[PathBuf],
    watched_directories: &mut Vec<PathBuf>,
) -> Result<Vec<PathBuf>, String> {
    let mut newly_watched = Vec::new();
    for tracked_path in tracked_paths {
        let Some(directory) = nearest_existing_watch_directory(tracked_path) else {
            continue;
        };
        let directory = normalized_config_path(&directory);
        if watched_directories
            .iter()
            .any(|watched| watched == &directory)
        {
            continue;
        }
        watcher
            .watch(&directory, RecursiveMode::NonRecursive)
            .map_err(|error| format!("Failed to monitor configuration directory {}: {error}", path_to_string(&directory)))?;
        watched_directories.push(directory.clone());
        newly_watched.push(directory);
    }
    Ok(newly_watched)
}

#[derive(Default)]
struct PendingConfigurationChanges {
    paths: Vec<PathBuf>,
    error: Option<String>,
}

fn configuration_watch_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        nearest_existing_watch_directory(path)
            .and_then(|parent| {
                path.strip_prefix(&parent)
                    .ok()
                    .map(|suffix| normalized_config_path(&parent).join(suffix))
            })
            .unwrap_or_else(|| path.to_path_buf())
    })
}

impl PendingConfigurationChanges {
    fn insert(&mut self, path: PathBuf) {
        self.paths.retain(|existing| existing != &path);
        self.paths.push(path);
    }

    fn record(&mut self, event: notify::Event, tracked_paths: &[(PathBuf, PathBuf)]) -> bool {
        if event.kind.is_access() {
            return false;
        }
        if event.need_rescan() {
            for (tracked, _) in tracked_paths {
                self.insert(tracked.clone());
            }
            return true;
        }
        let allow_ancestor_match = match event.kind {
            notify::EventKind::Modify(notify::event::ModifyKind::Metadata(_)) => false,
            #[cfg(target_os = "windows")]
            notify::EventKind::Modify(notify::event::ModifyKind::Any) => false,
            _ => true,
        };
        let mut relevant = false;
        for path in &event.paths {
            let normalized = configuration_watch_path(path);
            for (tracked, canonical) in tracked_paths {
                let exact_match = path == tracked || normalized == *canonical;
                if exact_match
                    || (allow_ancestor_match
                        && (tracked.starts_with(path) || canonical.starts_with(&normalized)))
                {
                    self.insert(tracked.clone());
                    relevant = true;
                }
            }
        }
        relevant
    }
}

pub fn start_configuration_file_watcher(app: ecpa_core::runtime::AppHandle) -> Result<(), String> {
    let tracked_paths = tracked_configuration_paths(&app)?;
    let callback_paths: Vec<_> = tracked_paths
        .iter()
        .map(|path| (path.clone(), configuration_watch_path(path)))
        .collect();
    let pending = Arc::new(Mutex::new(PendingConfigurationChanges::default()));
    let callback_pending = pending.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let mut watcher: RecommendedWatcher =
        notify::recommended_watcher(move |event: Result<notify::Event, notify::Error>| {
            let Ok(mut pending) = callback_pending.lock() else {
                return;
            };
            let relevant = match event {
                Ok(event) => pending.record(event, &callback_paths),
                Err(error) => {
                    pending.error = Some(error.to_string());
                    for (path, _) in &callback_paths {
                        pending.insert(path.clone());
                    }
                    true
                }
            };
            if relevant {
                let _ = sender.try_send(());
            }
        })
        .map_err(|error| format!("Failed to create configuration file watcher: {error}"))?;
    let mut watched_directories = Vec::new();
    ensure_configuration_watch_directories(&mut watcher, &tracked_paths, &mut watched_directories)?;

    thread::spawn(move || {
        let mut watcher = watcher;
        loop {
            if receiver.recv().is_err() {
                return;
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                if receiver
                    .recv_timeout(remaining.min(Duration::from_millis(500)))
                    .is_err()
                {
                    break;
                }
            }
            let mut changes = match pending.lock() {
                Ok(mut pending) => std::mem::take(&mut *pending),
                Err(_) => return,
            };
            if let Some(error) = changes.error.take() {
                eprintln!("Configuration file watcher error: {error}");
            }
            match ensure_configuration_watch_directories(
                &mut watcher,
                &tracked_paths,
                &mut watched_directories,
            ) {
                Ok(new_directories) => {
                    for tracked_path in &tracked_paths {
                        let parent = tracked_path.parent().map(normalized_config_path);
                        if tracked_path.is_file()
                            && parent.as_ref().is_some_and(|parent| {
                                new_directories.iter().any(|directory| directory == parent)
                            })
                        {
                            changes.insert(tracked_path.clone());
                        }
                    }
                }
                Err(error) => eprintln!("Failed to update configuration directory watcher: {error}"),
            }
            handle_configuration_file_changes(&app, changes.paths, &tracked_paths);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests;
