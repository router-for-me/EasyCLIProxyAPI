use ecpa_core::{
    consume_software_write, reload_core_config_at, core_install_dir, emit_core_status,
    gui_config_path, normalized_config_path, parse_gui_config_presence, path_to_string,
    reconcile_gui_host_and_allow_lan, strip_utf8_bom, sync_gui_config_to_core_config_at,
    validate_gui_config, write_gui_config_to_path, AgentConfigStatusCache,
    ConfigFilesChangedPayload, CoreProcessState, GuiConfigFile,
    GuiConfigState, CONFIG_FILES_CHANGED_EVENT, CORE_CONFIG_FILE,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{HashMap, HashSet},
    borrow::Cow,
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
    let (mut previous, mut stable) = (None, 0u8);
    for _ in 0..10 {
        let current = fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()));
        if current == previous {
            stable += 1;
            if stable >= 2 {
                return;
            }
        } else {
            stable = 0;
            previous = current;
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn should_restart_core_for_endpoint_change(
    running: Option<&(String, u16)>,
    before: &(String, u16),
    after: &(String, u16),
) -> bool {
    let eff = running.unwrap_or(before);
    eff.0.trim() != after.0.trim() || eff.1 != after.1
}

fn restart_running_core_after_endpoint_change(app: &ecpa_core::runtime::AppHandle) {
    let Some(state) = app.try_state::<CoreProcessState>() else { return };
    if state.ensure_active().is_err() || state.managed_pid().is_none() {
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
            Err(err) => eprintln!("Failed to automatically restart CPA kernel after GUI configuration bind address change: {err}"),
        }
    });
}

fn tracked_configuration_paths(app: &ecpa_core::runtime::AppHandle) -> Result<Vec<PathBuf>, String> {
    let home = app.path().home_dir().map_err(|e| format!("Failed to get user directory: {e}"))?;
    let mut paths = vec![gui_config_path()?, core_install_dir()?.join(CORE_CONFIG_FILE)];
    if let Some(hooks) = app.try_state::<ecpa_core::runtime::RegisteredAgentHooks>() {
        paths.extend(hooks.0.managed_paths(&home));
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn reload_gui_config(path: &Path, prev: Option<&GuiConfigFile>) -> Result<(GuiConfigFile, bool), String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read GUI configuration {}: {e}", path_to_string(path)))?;
    let content = strip_utf8_bom(&raw);
    let mut config = toml::from_str::<GuiConfigFile>(content)
        .map_err(|e| format!("Failed to parse GUI configuration: {e}"))?;
    let (has_host, has_allow_lan, has_retention) = parse_gui_config_presence(content)?;
    if !has_retention {
        if let Some(previous) = prev {
            config.redis_usage_queue_retention_seconds = ecpa_core::existing_usage_retention(
                &core_install_dir()?.join(CORE_CONFIG_FILE), previous);
        }
    }
    let reconciled = reconcile_gui_host_and_allow_lan(
        &mut config,
        has_host,
        has_allow_lan,
        prev.map(|item| item.host.as_str()),
    );
    config.proxy_url = ecpa_core::network_proxy::resolve(&config);
    validate_gui_config(&config)?;
    Ok((config, reconciled))
}

fn handle_configuration_file_changes(
    app: &ecpa_core::runtime::AppHandle,
    changed_paths: Vec<PathBuf>,
    tracked_paths: &[PathBuf],
) {
    let gui_path = gui_config_path().ok();
    let core_path = core_install_dir().ok().map(|p| p.join(CORE_CONFIG_FILE));
    let gui_state = app.state::<GuiConfigState>();
    let cache = app.state::<AgentConfigStatusCache>();
    let mut errors = Vec::new();
    let mut tracked_changes: Vec<PathBuf> = Vec::new();

    for path in changed_paths {
        let Some(tracked) = tracked_paths.iter().find(|t| paths_refer_to_same_file(&path, t)).cloned() else {
            continue;
        };
        if consume_software_write(&tracked) {
            continue;
        }
        if !tracked.ends_with(CORE_CONFIG_FILE) {
            wait_for_config_file_stability(&tracked);
        }
        tracked_changes.retain(|existing| !paths_refer_to_same_file(existing, &tracked));
        tracked_changes.push(tracked);
    }

    let is_same = |target: &Option<PathBuf>, p: &Path| {
        target.as_deref().is_some_and(|t| paths_refer_to_same_file(p, t))
    };
    let core_or_gui_changed = tracked_changes.iter().any(|p| is_same(&gui_path, p) || is_same(&core_path, p));
    let refresh_agents = !tracked_changes.is_empty();

    if core_or_gui_changed {
        let (mut invalid_gui, mut invalid_core) = (false, false);
        for tracked_path in tracked_changes.iter().rev() {
            if is_same(&gui_path, tracked_path) {
                let prev = gui_state.snapshot().ok();
                let (config, reconciled) = match reload_gui_config(tracked_path, prev.as_ref()) {
                    Ok(parsed) => parsed,
                    Err(err) => { errors.push(err); invalid_gui = true; continue; }
                };
                let mut restart = false;
                let res = (|| -> Result<(), String> {
                    gui_state.replace_external(config.clone())?;
                    if reconciled {
                        write_gui_config_to_path(&config, tracked_path)?;
                    }
                    if !invalid_core {
                        let path = core_install_dir()?.join(CORE_CONFIG_FILE);
                        if let Some((before, after)) = sync_gui_config_to_core_config_at(&path, &config)? {
                            let running = app.try_state::<CoreProcessState>().and_then(|s| s.active_endpoint());
                            restart = should_restart_core_for_endpoint_change(running.as_ref(), &before, &after);
                        }
                    }
                    cache.clear()
                })();
                if let Err(err) = res { errors.push(err); } else if restart { restart_running_core_after_endpoint_change(app); }
                break;
            }
            if is_same(&core_path, tracked_path) {
                let settings = match gui_state.snapshot().and_then(|gui| reload_core_config_at(tracked_path, &gui)) {
                    Ok(s) => s,
                    Err(err) => { errors.push(err); invalid_core = true; continue; }
                };
                let res = if invalid_gui {
                    gui_state.replace_core_settings_external(&settings)
                } else {
                    gui_state.sync_core_settings_external(&settings)
                }
                .and_then(|_| cache.clear());
                if let Err(err) = res { errors.push(err); }
                break;
            }
        }
    }

    if refresh_agents {
        // Kernel startup can rewrite tracked files. Invalidate the cache without
        // launching CLI probes; the agents page reloads on the event below.
        if AgentConfigStatusCache::defer_background_probes(app) {
            if let Err(err) = cache.clear() { errors.push(err); }
        } else if let Some(hooks) = app.try_state::<ecpa_core::runtime::RegisteredAgentHooks>() {
            if let Err(err) = hooks.0.refresh_config_status_cache(app, gui_state.inner(), cache.inner()) {
                errors.push(err);
            }
        }
    }
    let payload_paths: Vec<String> = tracked_changes.iter().map(|p| path_to_string(p)).collect();
    if !payload_paths.is_empty() || !errors.is_empty() {
        let _ = app.emit(
            CONFIG_FILES_CHANGED_EVENT,
            ConfigFilesChangedPayload { paths: payload_paths, errors, affects_core_config: core_or_gui_changed },
        );
    }
}

pub(crate) fn nearest_existing_watch_directory(path: &Path) -> Option<PathBuf> {
    path.ancestors().skip(1).find(|p| p.is_dir()).map(Path::to_path_buf)
}

fn ensure_configuration_watch_directories(
    watcher: &mut RecommendedWatcher,
    tracked_paths: &[PathBuf],
    watched: &mut HashSet<PathBuf>,
) -> Result<HashSet<PathBuf>, String> {
    let mut newly_watched = HashSet::new();
    for tracked in tracked_paths {
        let Some(dir) = nearest_existing_watch_directory(tracked) else { continue };
        let dir = normalized_config_path(&dir);
        if watched.contains(&dir) {
            continue;
        }
        watcher
            .watch(&dir, RecursiveMode::NonRecursive)
            .map_err(|e| format!("Failed to monitor configuration directory {}: {e}", path_to_string(&dir)))?;
        watched.insert(dir.clone());
        newly_watched.insert(dir);
    }
    Ok(newly_watched)
}

#[derive(Default)]
struct PendingConfigurationChanges {
    paths: Vec<PathBuf>,
    error: Option<String>,
    #[cfg(test)]
    cached_index: Option<(usize, usize, WatchPathIndex)>,
}

fn configuration_watch_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        nearest_existing_watch_directory(path)
            .and_then(|parent| path.strip_prefix(&parent).ok().map(|s| normalized_config_path(&parent).join(s)))
            .unwrap_or_else(|| path.to_path_buf())
    })
}

fn watch_key(path: &Path) -> Cow<'_, Path> {
    #[cfg(windows)]
    return PathBuf::from(path.as_os_str().to_ascii_lowercase()).into();
    #[cfg(target_os = "macos")]
    {
        // FSEvents may report /var and /tmp without their canonical /private prefix.
        if let Ok(relative) = path.strip_prefix("/private") {
            if ["var", "tmp", "etc"].iter().any(|name| relative.starts_with(name)) {
                return Path::new("/").join(relative).into();
            }
        }
    }
    #[cfg(not(windows))]
    path.into()
}

/// Index complete paths so unrelated events never need a filesystem lookup.
struct WatchPathIndex {
    tracked: Vec<(PathBuf, PathBuf)>,
    files: HashMap<PathBuf, Vec<usize>>,
    ancestors: HashMap<PathBuf, Vec<usize>>,
}

impl WatchPathIndex {
    fn from_paths(paths: &[PathBuf]) -> Self {
        Self::new(paths.iter().map(|p| (p.clone(), configuration_watch_path(p))).collect())
    }

    fn new(tracked: Vec<(PathBuf, PathBuf)>) -> Self {
        let mut index = Self { tracked, files: HashMap::new(), ancestors: HashMap::new() };
        for (id, (path, canonical)) in index.tracked.iter().enumerate() {
            for candidate in [path, canonical] {
                for (depth, part) in candidate.ancestors().enumerate() {
                    let map = if depth == 0 { &mut index.files } else { &mut index.ancestors };
                    let ids = map.entry(watch_key(part).into_owned()).or_default();
                    if ids.last() != Some(&id) { ids.push(id); }
                }
            }
        }
        index
    }

    fn matches(&self, path: &Path, allow_ancestor: bool) -> impl Iterator<Item = &PathBuf> {
        let key = watch_key(path);
        let files = self.files.get(&*key);
        let ancestors = if allow_ancestor { self.ancestors.get(&*key) } else { None };
        files.into_iter().chain(ancestors).flatten().map(|&id| &self.tracked[id].0)
    }
}

impl PendingConfigurationChanges {
    fn insert(&mut self, path: PathBuf) {
        self.paths.retain(|existing| existing != &path);
        self.paths.push(path);
    }

    fn record_indexed(&mut self, event: notify::Event, index: &WatchPathIndex) -> bool {
        if event.kind.is_access() {
            return false;
        }
        if event.need_rescan() {
            for (tracked, _) in &index.tracked {
                self.insert(tracked.clone());
            }
            return true;
        }
        let allow_ancestor = match event.kind {
            notify::EventKind::Modify(notify::event::ModifyKind::Metadata(_)) => false,
            #[cfg(target_os = "windows")]
            notify::EventKind::Modify(notify::event::ModifyKind::Any) => false,
            _ => true,
        };
        let mut relevant = false;
        for path in &event.paths {
            for tracked in index.matches(path, allow_ancestor) {
                self.insert(tracked.clone());
                relevant = true;
            }
        }
        relevant
    }

    #[cfg(test)]
    fn record(&mut self, event: notify::Event, tracked_paths: &[(PathBuf, PathBuf)]) -> bool {
        let ptr = tracked_paths.as_ptr() as usize;
        let len = tracked_paths.len();
        let reuse = self.cached_index.as_ref().is_some_and(|(p, l, idx)| {
            *p == ptr && *l == len && idx.tracked.first() == tracked_paths.first() && idx.tracked.last() == tracked_paths.last()
        });
        if !reuse {
            self.cached_index = Some((ptr, len, WatchPathIndex::new(tracked_paths.to_vec())));
        }
        let (_, _, index) = self.cached_index.take().unwrap();
        let relevant = self.record_indexed(event, &index);
        self.cached_index = Some((ptr, len, index));
        relevant
    }
}

pub fn start_configuration_file_watcher(app: ecpa_core::runtime::AppHandle) -> Result<(), String> {
    let tracked_paths = tracked_configuration_paths(&app)?;
    let pending = Arc::new(Mutex::new((
        PendingConfigurationChanges::default(), WatchPathIndex::from_paths(&tracked_paths),
    )));
    let callback_pending = pending.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let mut watcher: RecommendedWatcher =
        notify::recommended_watcher(move |event: Result<notify::Event, notify::Error>| {
            let Ok(mut state) = callback_pending.lock() else { return };
            let (pending, callback_index) = &mut *state;
            let relevant = match event {
                Ok(event) => pending.record_indexed(event, callback_index),
                Err(error) => {
                    pending.error = Some(error.to_string());
                    for (path, _) in &callback_index.tracked {
                        pending.insert(path.clone());
                    }
                    true
                }
            };
            if relevant {
                let _ = sender.try_send(());
            }
        })
        .map_err(|e| format!("Failed to create configuration file watcher: {e}"))?;
    let mut watched_directories = HashSet::new();
    ensure_configuration_watch_directories(&mut watcher, &tracked_paths, &mut watched_directories)?;

    thread::spawn(move || {
        let mut watcher = watcher;
        while receiver.recv().is_ok() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                // The kernel also watches this file. Check its client keys before
                // the slower batch refresh used for unrelated configuration files.
                let kernel_edit = pending.lock().is_ok_and(|p| p.0.paths.iter().any(|path| path.ends_with(CORE_CONFIG_FILE)));
                if kernel_edit || receiver.recv_timeout(remaining.min(Duration::from_millis(500))).is_err() {
                    break;
                }
            }
            let mut changes = match pending.lock() {
                Ok(mut p) => std::mem::take(&mut p.0),
                Err(_) => return,
            };
            if let Some(error) = changes.error.take() {
                eprintln!("Configuration file watcher error: {error}");
            }
            match ensure_configuration_watch_directories(&mut watcher, &tracked_paths, &mut watched_directories) {
                Ok(new_dirs) => {
                    // A newly created directory can be a symlink to a different watch root.
                    if !new_dirs.is_empty() {
                        let index = WatchPathIndex::from_paths(&tracked_paths);
                        let Ok(mut state) = pending.lock() else { return };
                        state.1 = index;
                    }
                    for tracked in &tracked_paths {
                        let parent = tracked.parent().map(normalized_config_path);
                        if tracked.is_file() && parent.as_ref().is_some_and(|p| new_dirs.contains(p)) {
                            changes.insert(tracked.clone());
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
