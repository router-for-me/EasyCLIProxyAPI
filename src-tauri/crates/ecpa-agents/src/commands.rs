use super::*;
use crate::remote_cpa::RemoteCpaState;
use crate::runtime::State;
use std::collections::HashMap;

const AGENT_STATUS_DETECTION_CONCURRENCY: usize = 8;

pub(crate) fn home_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().home_dir().map_err(|e| format!("Failed to get user directory: {e}"))
}

pub(crate) fn lock_agent_config_files() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Agent configuration file lock is poisoned".into())
}

pub(crate) async fn with_agent_dirs<T, F: std::future::Future<Output = Result<T, String>>>(
    dirs: Option<AgentConfigDirectories>,
    fut: F,
) -> Result<T, String> {
    AGENT_CONFIG_DIRECTORIES.scope(validate_agent_config_directories(dirs)?, fut).await
}

pub(crate) fn with_agent_dirs_sync<T>(
    dirs: Option<AgentConfigDirectories>,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    AGENT_CONFIG_DIRECTORIES.sync_scope(validate_agent_config_directories(dirs)?, f)
}

pub(crate) fn sync_with_agent_scope<T>(
    directories: Option<AgentConfigDirectories>,
    origin: Option<String>,
    f: impl FnOnce() -> T,
) -> T {
    let run = || match directories {
        Some(dirs) => AGENT_CONFIG_DIRECTORIES.sync_scope(dirs, f),
        None => f(),
    };
    match origin {
        Some(origin) => remote_cpa::AGENT_ORIGIN.sync_scope(origin, run),
        None => run(),
    }
}

pub(crate) async fn spawn_blocking_in_agent_scope<T: Send + 'static>(
    task_error: &'static str,
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let directories = AGENT_CONFIG_DIRECTORIES.try_with(Clone::clone).ok();
    let origin = remote_cpa::AGENT_ORIGIN.try_with(Clone::clone).ok();
    runtime::async_runtime::spawn_blocking(move || sync_with_agent_scope(directories, origin, f))
        .await
        .map_err(|e| format!("{task_error}: {e}"))?
}

pub(crate) fn agent_executable_overrides(
    overrides: &HashMap<String, String>,
    client: AgentClient,
) -> (Option<&Path>, Option<&Path>) {
    (overrides.get(client.id()).map(Path::new), overrides.get(&format!("{}:app", client.id())).map(Path::new))
}

pub(crate) fn pi_executable_override(overrides: Option<&HashMap<String, String>>) -> Option<&Path> {
    overrides.and_then(|map| map.get(PI_AGENT_ID)).map(Path::new)
}

pub(crate) fn resolve_pi_executable(home: &Path, overrides: Option<&HashMap<String, String>>) -> Option<PathBuf> {
    pi_executable_override(overrides)
        .filter(|path| path.is_file())
        .map(Path::to_path_buf)
        .or_else(|| find_pi_executable(home))
}

static CODEX_CATALOG_SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CODEX_CATALOG_UPDATE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CODEX_CATALOG_FILE_SIGNATURES: std::sync::Mutex<
    Option<HashMap<PathBuf, Option<(u64, Option<SystemTime>)>>>,
> = std::sync::Mutex::new(None);

const STATUS_CLIENTS: [AgentClient; 16] = [
    AgentClient::ClaudeCode, AgentClient::ClaudeDesktop, AgentClient::Codex, AgentClient::OpenCode,
    AgentClient::OpenClaw, AgentClient::Hermes, AgentClient::DeepSeekHarness, AgentClient::ZCode,
    AgentClient::WorkBuddy, AgentClient::StepCode, AgentClient::AntigravityCli,
    AgentClient::CopilotCli, AgentClient::VscodeCopilot, AgentClient::KimiCode,
    AgentClient::GrokBuild, AgentClient::Omp,
];

fn inspect_agent_config_statuses_with_overrides(
    app: &AppHandle,
    config: &GuiConfigFile,
    overrides: &HashMap<String, String>,
    config_directories: &AgentConfigDirectories,
) -> Result<Vec<AgentConfigStatus>, String> {
    let home = home_dir(app)?;
    let api_key = effective_agent_api_key(config);
    let candidate_keys: Vec<&str> = config
        .api_keys
        .iter()
        .map(|entry| entry.key.trim())
        .filter(|key| !key.is_empty())
        .collect();
    let total = STATUS_CLIENTS.len() + 1;
    let queue = Mutex::new(0..total);
    let results = Mutex::new(vec![None; total]);
    let discovery_ctx = DiscoveryContext::new(home.clone());
    let origin = remote_cpa::AGENT_ORIGIN.try_with(Clone::clone).ok();
    thread::scope(|scope| {
        let mut workers = Vec::with_capacity(AGENT_STATUS_DETECTION_CONCURRENCY);
        for _ in 0..AGENT_STATUS_DETECTION_CONCURRENCY {
            let (queue, results, home, keys, ctx, origin) =
                (&queue, &results, &home, candidate_keys.as_slice(), Arc::clone(&discovery_ctx), origin.clone());
            workers.push(scope.spawn(move || {
                sync_with_agent_scope(Some(config_directories.clone()), origin, || {
                    with_discovery_context(ctx, || -> Result<(), String> {
                        while let Some(index) = queue
                            .lock()
                            .map_err(|_| "Agent detection task queue lock is poisoned".to_string())?
                            .next()
                        {
                            let status = match STATUS_CLIENTS.get(index).copied() {
                                Some(client) => {
                                    let (exe, desktop) = agent_executable_overrides(overrides, client);
                                    inspect_agent_config_and_executable_for_keys(
                                        client, home, config.port, api_key, keys, exe, desktop,
                                    ).0
                                }
                                None => inspect_pi_provider_status_for_keys(
                                    home, config.port, api_key, keys, overrides.get(PI_AGENT_ID).map(Path::new),
                                ),
                            };
                            results.lock().map_err(|_| "Agent detection result lock is poisoned".to_string())?[index] =
                                Some(status);
                        }
                        Ok(())
                    })
                })
            }));
        }
        for worker in workers {
            worker.join().map_err(|_| "Agent detection worker thread exited unexpectedly".to_string())??;
        }
        Ok::<(), String>(())
    })?;
    results
        .into_inner()
        .map_err(|_| "Agent detection result lock is poisoned".to_string())?
        .into_iter()
        .map(|s| s.ok_or_else(|| "Agent detection result is incomplete".to_string()))
        .collect()
}

pub(crate) fn refresh_agent_config_status_cache(
    app: &AppHandle,
    gui_config_state: &GuiConfigState,
    cache: &AgentConfigStatusCache,
) -> Result<Vec<AgentConfigStatus>, String> {
    let _guard = cache.refresh_lock.lock().map_err(|_| "Agent configuration status refresh lock is poisoned")?;
    let config = gui_config_state.snapshot()?;
    let statuses = inspect_agent_config_statuses_with_overrides(app, &config, &HashMap::new(), &HashMap::new())?;
    cache.replace(config.port, effective_agent_api_key(&config), statuses.clone())?;
    Ok(statuses)
}

async fn load_agent_config_statuses(
    remote: State<'_, RemoteCpaState>,
    target_revision: Option<u32>,
    app: AppHandle,
    executable_overrides: Option<HashMap<String, String>>,
    config_directories: Option<AgentConfigDirectories>,
    force_refresh: bool,
) -> Result<Vec<AgentConfigStatus>, String> {
    let invalidate_shell = move || {
        #[cfg(all(not(target_os = "windows"), not(test)))]
        if force_refresh { invalidate_login_shell_cache_on_miss(); }
    };
    if target_revision.is_some() || remote.is_remote().await {
        return remote
            .agent_operation(target_revision, None, async move {
                let config = remote_cpa::AGENT_CONFIG.with(Clone::clone);
                let directories = validate_agent_config_directories(config_directories)?;
                let overrides = executable_overrides.unwrap_or_default();
                spawn_blocking_in_agent_scope("Agent detection background task failed", move || {
                    invalidate_shell();
                    inspect_agent_config_statuses_with_overrides(&app, &config, &overrides, &directories)
                }).await
            }).await;
    }
    let config_directories = validate_agent_config_directories(config_directories)?;
    let custom_paths = !config_directories.is_empty()
        || executable_overrides.as_ref().is_some_and(|paths| !paths.is_empty());
    spawn_blocking_in_agent_scope("Agent detection background task failed", move || {
        invalidate_shell();
        let gui_config_state = app.state::<GuiConfigState>();
        let cache = app.state::<AgentConfigStatusCache>();
        if !force_refresh && !custom_paths {
            let _guard = cache.refresh_lock.lock()
                .map_err(|_| "Agent configuration status refresh lock is poisoned")?;
            let config = gui_config_state.snapshot()?;
            if let Some(statuses) = cache.get(config.port, effective_agent_api_key(&config))? {
                return Ok(statuses);
            }
        }
        let config = gui_config_state.snapshot()?;
        let statuses = inspect_agent_config_statuses_with_overrides(
            &app, &config, &executable_overrides.unwrap_or_default(), &config_directories,
        )?;
        if !custom_paths {
            cache.replace(config.port, effective_agent_api_key(&config), statuses.clone())?;
        }
        Ok(statuses)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_agent_config_statuses(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, app: AppHandle,
    executable_overrides: Option<HashMap<String, String>>, config_directories: Option<AgentConfigDirectories>,
) -> Result<Vec<AgentConfigStatus>, String> {
    load_agent_config_statuses(remote, target_revision, app, executable_overrides, config_directories, false).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn refresh_agent_config_statuses(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, app: AppHandle,
    executable_overrides: Option<HashMap<String, String>>, config_directories: Option<AgentConfigDirectories>,
) -> Result<Vec<AgentConfigStatus>, String> {
    load_agent_config_statuses(remote, target_revision, app, executable_overrides, config_directories, true).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_agent_models(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, _app: AppHandle,
    gui_config_state: State<'_, GuiConfigState>, client: String,
) -> Result<Vec<AgentModelOption>, String> {
    remote.agent_operation(target_revision, None, async move {
        if client.trim().eq_ignore_ascii_case(PI_AGENT_ID) {
            let config = gui_config_state.snapshot()?;
            return fetch_pi_agent_models(config.port, effective_agent_api_key(&config)).await;
        }
        let client = AgentClient::parse(&client)?;
        let _sync_guard = if client == AgentClient::Codex { Some(CODEX_CATALOG_SYNC_LOCK.lock().await) } else { None };
        let config = gui_config_state.snapshot()?;
        Ok(fetch_prepared_agent_models(client, &config).await?.models)
    }).await
}

pub(crate) async fn resolve_pi_default_model(config: &GuiConfigFile, model: &str) -> Result<String, String> {
    let models = fetch_pi_agent_models(config.port, effective_agent_api_key(config)).await?;
    resolve_available_agent_model(&models, &validate_agent_model(model)?)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn check_pi_provider_update(
    app: AppHandle,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<PiProviderUpdateStatus, String> {
    let home = home_dir(&app)?;
    let installed_version = with_agent_dirs_sync(config_directories, || read_pi_provider_version(&home))?;
    let Some(installed) = installed_version.as_deref() else {
        return Ok(PiProviderUpdateStatus { installed_version: None, latest_version: None, update_available: false });
    };
    let proxy_url = app.state::<GuiConfigState>().snapshot()?.proxy_url;
    let latest_version = fetch_pi_provider_latest_version(&proxy_url).await?;
    let update_available = pi_provider_update_available(installed, &latest_version)?;
    Ok(PiProviderUpdateStatus { installed_version, latest_version: Some(latest_version), update_available })
}

enum PiAction {
    Install(String, Option<HashMap<String, String>>, Option<String>),
    Update(String, Option<HashMap<String, String>>, Option<String>),
    Repair(String, Option<String>),
    Uninstall(Option<HashMap<String, String>>),
}

async fn run_pi_provider_action(
    remote: Option<State<'_, RemoteCpaState>>,
    target_revision: Option<u32>,
    app: AppHandle,
    gui_config_state: Option<State<'_, GuiConfigState>>,
    cache: State<'_, AgentConfigStatusCache>,
    config_directories: Option<AgentConfigDirectories>,
    action: PiAction,
) -> Result<AgentConfigActionResult, String> {
    if let PiAction::Uninstall(overrides) = action {
        return with_agent_dirs(config_directories, async move {
            let home = home_dir(&app)?;
            let exe = resolve_pi_executable(&home, overrides.as_ref())
                .ok_or("Pi CLI was not detected. Install Pi first")?;
            let result = spawn_blocking_in_agent_scope("Pi plugin uninstall task failed", move || {
                uninstall_pi_provider_inner(&home, &exe)
            }).await?;
            cache.clear()?;
            Ok(result)
        }).await;
    }

    let remote = remote.ok_or("Missing CPA connection state")?;
    let gui_config_state = gui_config_state.ok_or("Missing GUI configuration state")?;
    let local_proxy = gui_config_state.snapshot()?.proxy_url;
    let requested_key = match &action {
        PiAction::Install(_, _, api_key) | PiAction::Update(_, _, api_key) | PiAction::Repair(_, api_key) => api_key.clone(),
        PiAction::Uninstall(_) => None,
    };

    remote.agent_operation(target_revision, requested_key, async move {
        with_agent_dirs(config_directories, async move {
            let home = home_dir(&app)?;
            let result = match action {
                PiAction::Install(model, overrides, api_key) => {
                    let config = gui_config_state.snapshot()?;
                    let key = resolve_agent_api_key(&config, api_key.as_deref()).to_string();
                    let exe = resolve_pi_executable(&home, overrides.as_ref());
                    if exe.is_none()
                        && !inspect_pi_provider_status_with_executable(
                            &home, config.port, &key, pi_executable_override(overrides.as_ref()),
                        ).config_exists
                    {
                        return Err("Pi CLI and Pi configuration file were not detected".into());
                    }
                    let model = resolve_pi_default_model(&config, &model).await?;
                    let port = config.port;
                    let proxy = local_proxy;
                    spawn_blocking_in_agent_scope("Pi CLIProxyAPI provider installation task failed", move || match exe {
                        Some(exe) => install_pi_provider_inner(&home, &exe, port, &key, &model, &proxy),
                        None => configure_pi_provider_without_cli_inner(&home, port, &key, &model),
                    }).await?
                }
                PiAction::Update(model, overrides, api_key) => {
                    let config = gui_config_state.snapshot()?;
                    let exe = resolve_pi_executable(&home, overrides.as_ref())
                        .ok_or("Pi CLI was not detected. Install Pi and ensure the pi command is in PATH")?;
                    let model = resolve_pi_default_model(&config, &model).await?;
                    let key = resolve_agent_api_key(&config, api_key.as_deref()).to_string();
                    let port = config.port;
                    let proxy = local_proxy;
                    spawn_blocking_in_agent_scope("Pi plugin update task failed", move || {
                        update_pi_provider_inner(&home, &exe, port, &key, &model, &proxy)
                    }).await?
                }
                PiAction::Repair(model, api_key) => {
                    let config = gui_config_state.snapshot()?;
                    let model = resolve_pi_default_model(&config, &model).await?;
                    let key = resolve_agent_api_key(&config, api_key.as_deref()).to_string();
                    let port = config.port;
                    spawn_blocking_in_agent_scope("Pi configuration repair task failed", move || {
                        repair_pi_provider_inner(&home, port, &key, &model)
                    }).await?
                }
                PiAction::Uninstall(_) => unreachable!(),
            };
            cache.clear()?;
            Ok(result)
        }).await
    }).await
}

#[ecpa_macros::ecpa_command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn install_pi_provider(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>,
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>, cache: State<'_, AgentConfigStatusCache>,
    model: String, executable_overrides: Option<HashMap<String, String>>, api_key: Option<String>,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    run_pi_provider_action(Some(remote), target_revision, app, Some(gui_config_state), cache, config_directories, PiAction::Install(model, executable_overrides, api_key)).await
}

#[ecpa_macros::ecpa_command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn update_pi_provider(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>,
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>, cache: State<'_, AgentConfigStatusCache>,
    model: String, executable_overrides: Option<HashMap<String, String>>, api_key: Option<String>,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    run_pi_provider_action(Some(remote), target_revision, app, Some(gui_config_state), cache, config_directories, PiAction::Update(model, executable_overrides, api_key)).await
}

#[ecpa_macros::ecpa_command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn repair_pi_provider(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>,
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>, cache: State<'_, AgentConfigStatusCache>,
    model: String, api_key: Option<String>, config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    run_pi_provider_action(Some(remote), target_revision, app, Some(gui_config_state), cache, config_directories, PiAction::Repair(model, api_key)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn uninstall_pi_provider(
    app: AppHandle, cache: State<'_, AgentConfigStatusCache>,
    executable_overrides: Option<HashMap<String, String>>, config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    run_pi_provider_action(None, None, app, None, cache, config_directories, PiAction::Uninstall(executable_overrides)).await
}

#[ecpa_macros::ecpa_command]
pub(crate) fn check_codex_oauth_login(app: AppHandle, config_directories: Option<AgentConfigDirectories>) -> Result<(), String> {
    with_agent_dirs_sync(config_directories, || validate_codex_oauth_login(&home_dir(&app)?))
}

fn codex_catalog_request(client: &reqwest::Client, api: bool, token: Option<&str>) -> reqwest::RequestBuilder {
    let url = if api { CODEX_MODEL_CATALOG_API_URL } else { CODEX_MODEL_CATALOG_URL };
    let mut req = client.get(url)
        .header(reqwest::header::USER_AGENT, app_user_agent())
        .header(reqwest::header::CACHE_CONTROL, "no-cache");
    if api {
        req = req
            .header(reqwest::header::ACCEPT, "application/vnd.github.raw+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        ecpa_core::plugins::apply_github_api_auth(req, url, token)
    } else {
        req.header(reqwest::header::ACCEPT, "application/json")
    }
}

async fn read_codex_catalog_response(response: reqwest::Response) -> Result<String, String> {
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Failed to read Codex model catalog from GitHub: HTTP {}", status.as_u16()));
    }
    let too_large = || format!("GitHub Codex model catalog exceeds the {} MiB limit", MAX_CODEX_MODEL_CATALOG_BYTES / 1024 / 1024);
    if response.content_length().is_some_and(|size| size > MAX_CODEX_MODEL_CATALOG_BYTES as u64) {
        return Err(too_large());
    }
    let (mut bytes, mut stream) = (Vec::new(), response.bytes_stream());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("Failed to read GitHub Codex model catalog: {e}"))?;
        if bytes.len().saturating_add(chunk.len()) > MAX_CODEX_MODEL_CATALOG_BYTES { return Err(too_large()); }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| "GitHub Codex model catalog is not a valid UTF-8 file".into())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn update_codex_model_catalog(app: AppHandle) -> Result<CodexModelCatalogUpdateResult, String> {
    let _update_guard = CODEX_CATALOG_UPDATE_LOCK.lock().await;
    let gui_config = app.state::<GuiConfigState>().snapshot()?;
    let github_token = ecpa_core::plugins::resolve_github_token(&gui_config).await;
    let client = build_http_client_with_proxy(
        reqwest::Client::builder()
            .redirect(github_https_redirect_policy())
            .connect_timeout(Duration::from_secs(8))
            .read_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(25)),
        &gui_config.proxy_url,
        "Failed to create Codex model catalog update client",
    )?;
    let catalog_json = if github_token.is_some() {
        let api_result = async {
            let res = codex_catalog_request(&client, true, github_token.as_deref())
                .send().await
                .map_err(|e| format!("Failed to read Codex model catalog from GitHub API: {e}"))?;
            read_codex_catalog_response(res).await
        }
        .await;
        match api_result {
            Ok(json) => json,
            Err(_) => {
                let raw = codex_catalog_request(&client, false, None)
                    .send().await
                    .map_err(|e| format!("Failed to read Codex model catalog from GitHub: {e}"))?;
                read_codex_catalog_response(raw).await?
            }
        }
    } else {
        let raw = codex_catalog_request(&client, false, None)
            .send().await
            .map_err(|e| format!("Failed to read Codex model catalog from GitHub: {e}"))?;
        read_codex_catalog_response(raw).await?
    };
    let revision = codex_catalog::validate_catalog_json(&catalog_json)
        .map_err(|e| format!("GitHub Codex model catalog verification failed: {e}"))?;
    let _sync_guard = CODEX_CATALOG_SYNC_LOCK.lock().await;
    reload_changed_codex_catalog_files(&app);
    if revision < codex_catalog::current_catalog_revision()? || codex_catalog::current_catalog_json()? == catalog_json {
        return Ok(CodexModelCatalogUpdateResult { outcome: "unchanged".into() });
    }
    let path = codex_model_catalog_override_path(&app)?;
    write_bytes_atomically(&path, catalog_json.as_bytes())?;
    record_codex_catalog_file_signature(&path);
    let changed = codex_catalog::activate_catalog_json(&catalog_json)?;
    Ok(CodexModelCatalogUpdateResult { outcome: if changed { "updated" } else { "unchanged" }.into() })
}

fn codex_model_catalog_override_path(app: &AppHandle) -> Result<PathBuf, String> {
    let app_data = app.path().app_data_dir().map_err(|e| format!("Failed to get application data directory: {e}"))?;
    Ok(app_data.join(CODEX_MODEL_CATALOG_OVERRIDE_DIR).join(CODEX_MODEL_CATALOG_SOURCE_FILE))
}

fn codex_model_customizations_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(codex_model_catalog_override_path(app)?.with_file_name("model-customizations.json"))
}

pub(crate) fn load_codex_model_catalog_override(app: &AppHandle) -> Result<(), String> {
    let path = codex_model_catalog_override_path(app)?;
    let signature = codex_catalog_file_signature(&path);
    match fs::read_to_string(&path) {
        Ok(json) => { codex_catalog::activate_catalog_json(&json).map_err(|e| format!("Invalid local Codex model catalog update file: {e}"))?; }
        Err(e) if e.kind() == io::ErrorKind::NotFound => { codex_catalog::reset_to_embedded_catalog()?; }
        Err(e) => return Err(format!("Failed to read local Codex model catalog update file: {e}")),
    }
    store_codex_catalog_file_signature(&path, signature);
    Ok(())
}

pub(crate) fn load_codex_model_customizations(app: &AppHandle) -> Result<(), String> {
    load_codex_model_customizations_from_path(&codex_model_customizations_path(app)?)
}

fn load_codex_model_customizations_from_path(path: &Path) -> Result<(), String> {
    let signature = codex_catalog_file_signature(path);
    codex_catalog::load_customizations(path)?;
    store_codex_catalog_file_signature(path, signature);
    Ok(())
}

fn codex_catalog_file_signature(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()))
}

fn store_codex_catalog_file_signature(path: &Path, sig: Option<(u64, Option<SystemTime>)>) -> bool {
    let mut guard = CODEX_CATALOG_FILE_SIGNATURES.lock().unwrap_or_else(|p| p.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if map.get(path) == Some(&sig) { return false; }
    map.insert(path.to_path_buf(), sig);
    true
}

fn record_codex_catalog_file_signature(path: &Path) -> bool {
    store_codex_catalog_file_signature(path, codex_catalog_file_signature(path))
}

fn codex_catalog_file_changed(path: &Path) -> bool {
    let sig = codex_catalog_file_signature(path);
    CODEX_CATALOG_FILE_SIGNATURES.lock().unwrap_or_else(|p| p.into_inner())
        .as_ref().and_then(|map| map.get(path)) != Some(&sig)
}

fn reload_changed_codex_catalog_files(app: &AppHandle) {
    let sources: [(Result<PathBuf, String>, fn(&AppHandle) -> Result<(), String>, &str); 2] = [
        (codex_model_catalog_override_path(app), load_codex_model_catalog_override,
            "Failed to reload Codex model catalog update file; keeping the loaded catalog"),
        (codex_model_customizations_path(app), load_codex_model_customizations,
            "Failed to reload Codex custom model configuration; keeping the loaded configuration"),
    ];
    for (path, reload, msg) in sources {
        match path {
            Ok(p) if codex_catalog_file_changed(&p) => if let Err(e) = reload(app) { eprintln!("{msg}: {e}"); },
            Ok(_) => {}
            Err(e) => eprintln!("{e}"),
        }
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_codex_model_catalog_editor(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>, config_directories: Option<AgentConfigDirectories>,
) -> Result<codex_catalog::CatalogEditorSnapshot, String> {
    with_agent_dirs(config_directories, async move {
        let _guard = CODEX_CATALOG_SYNC_LOCK.lock().await;
        let runtime_models = fetch_codex_catalog_runtime_models(&gui_config_state.snapshot()?, CatalogUse::List).await?;
        reload_changed_codex_catalog_files(&app);
        codex_catalog::editor_snapshot(&runtime_models)
    }).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexCatalogEditorSaveResult {
    snapshot: codex_catalog::CatalogEditorSnapshot,
    synchronization_error: Option<String>,
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_codex_model_catalog_editor(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
    request: codex_catalog::CatalogEditorRequest, config_directories: Option<AgentConfigDirectories>,
) -> Result<CodexCatalogEditorSaveResult, String> {
    with_agent_dirs(config_directories, async move {
        let _guard = CODEX_CATALOG_SYNC_LOCK.lock().await;
        let config = gui_config_state.snapshot()?;
        let runtime_models = fetch_codex_catalog_runtime_models(&config, CatalogUse::Configure).await?;
        reload_changed_codex_catalog_files(&app);
        let path = codex_model_customizations_path(&app)?;
        let snapshot = codex_catalog::save_customizations(&path, &runtime_models, request)?;
        record_codex_catalog_file_signature(&path);
        let synchronization_error = prepare_codex_agent_models(&runtime_models)
            .and_then(|prepared| sync_prepared_codex_model_catalog(&app, &config, &prepared))
            .err();
        Ok(CodexCatalogEditorSaveResult { snapshot, synchronization_error })
    }).await
}

async fn load_aliases<T>(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>,
    gui_config_state: State<'_, GuiConfigState>, parse: fn(&str) -> Result<Vec<T>, String>,
) -> Result<Vec<T>, String> {
    remote.management_operation(target_revision, async move {
        parse(&fetch_management_config_yaml(&gui_config_state.snapshot()?).await?)
    }).await
}

async fn load_alias_sources(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>,
    gui_config_state: State<'_, GuiConfigState>, capability: AliasSourceCapability,
) -> Result<Vec<ThinkingAliasSource>, String> {
    remote.agent_operation(target_revision, None, async move {
        let config = gui_config_state.snapshot()?;
        let (content, models, defs) = tokio::join!(
            fetch_management_config_yaml(&config),
            fetch_agent_models(config.port, effective_agent_api_key(&config)),
            fetch_oauth_model_definitions(&config),
        );
        Ok(resolved_oauth_alias_sources(&content?, &defs, &models?, capability)?
            .into_iter().map(|r| r.source).collect())
    }).await
}

async fn resolve_alias_source_for_write(
    config: &GuiConfigFile, source_id: &str, capability: AliasSourceCapability,
    original_alias: Option<&str>, original_entry: Option<&ThinkingAliasEntry>, missing_msg: &'static str,
) -> Result<(String, ecpa_core::ResolvedThinkingAliasSource), String> {
    if let Some(original) = original_alias.filter(|o| source_id == model_alias_edit_source_id(o)) {
        let (content, defs) = tokio::join!(fetch_management_config_yaml(config), fetch_oauth_model_definitions(config));
        let content = content?;
        let source = resolve_model_alias_edit_source_for_mapping(&content, original, &defs, original_entry)?;
        return Ok((content, source));
    }
    let (content, models, defs) = tokio::join!(
        fetch_management_config_yaml(config),
        fetch_agent_models(config.port, effective_agent_api_key(config)),
        fetch_oauth_model_definitions(config),
    );
    let content = content?;
    let source = resolved_oauth_alias_sources(&content, &defs, &models?, capability)?
        .into_iter().find(|s| s.source.id == source_id).ok_or_else(|| missing_msg.to_string())?;
    Ok((content, source))
}

async fn delete_alias_entry<T>(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
    alias: String, oauth_channel: Option<String>, entry: Option<ThinkingAliasEntry>,
    remove_channel: fn(&str, &str, Option<&str>) -> Result<String, String>,
    parse: fn(&str) -> Result<Vec<T>, String>,
) -> Result<Vec<T>, String> {
    remote.management_operation(target_revision, async move {
        let config = gui_config_state.snapshot()?;
        let alias = existing_thinking_alias_model_id(&alias, "Alias model")?;
        let content = fetch_management_config_yaml(&config).await?;
        let updated = match entry.as_ref() {
            Some(entry) => remove_model_alias_mapping_from_yaml(&content, &alias, entry)?,
            None => remove_channel(&content, &alias, oauth_channel.as_deref())?,
        };
        put_management_alias_config_changes(&config, &content, &updated).await?;
        parse(&updated)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_thinking_aliases(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
) -> Result<Vec<ThinkingAliasEntry>, String> {
    load_aliases(remote, target_revision, gui_config_state, thinking_aliases_from_yaml).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_model_alias_sources(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
) -> Result<Vec<ThinkingAliasSource>, String> {
    load_alias_sources(remote, target_revision, gui_config_state, AliasSourceCapability::Base).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_thinking_alias_sources(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
) -> Result<Vec<ThinkingAliasSource>, String> {
    load_alias_sources(remote, target_revision, gui_config_state, AliasSourceCapability::Reasoning).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_model_alias_edit_source(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
    alias: String, entry: Option<ThinkingAliasEntry>,
) -> Result<ModelAliasEditContext, String> {
    remote.management_operation(target_revision, async move {
        let config = gui_config_state.snapshot()?;
        let alias = existing_thinking_alias_model_id(&alias, "Alias model")?;
        let (content, defs) = tokio::join!(fetch_management_config_yaml(&config), fetch_oauth_model_definitions(&config));
        model_alias_edit_context_for_mapping(&content?, &alias, &defs, entry.as_ref())
    }).await
}

#[ecpa_macros::ecpa_command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_thinking_alias(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
    source_id: String, alias: String, effort: String, fast: Option<bool>, service_tier: Option<String>,
    original_alias: Option<String>, original_entry: Option<ThinkingAliasEntry>,
) -> Result<Vec<ThinkingAliasEntry>, String> {
    remote.agent_operation(target_revision, None, async move {
        let config = gui_config_state.snapshot()?;
        let source_id = source_id.trim();
        if source_id.is_empty() { return Err("Select the source model first".into()); }
        let original_alias = original_alias.as_deref()
            .map(|o| existing_thinking_alias_model_id(o, "Alias model")).transpose()?;
        let alias = match original_alias.as_deref() {
            Some(o) if o.eq_ignore_ascii_case(alias.trim()) => existing_thinking_alias_model_id(&alias, "Alias model")?,
            _ => validate_thinking_alias_model_id(&alias, "Alias model")?,
        };
        let effort = if effort.trim().is_empty() { String::new() } else { validate_thinking_alias_effort(&effort)? };
        let tier = service_tier.as_deref().or_else(|| fast.unwrap_or(false).then_some("priority"));
        validate_alias_service_tier(tier)?;
        let fast = tier.is_some();
        let capability = if !effort.is_empty() { AliasSourceCapability::Reasoning }
            else if fast { AliasSourceCapability::Fast } else { AliasSourceCapability::Base };
        let (content, source) = resolve_alias_source_for_write(
            &config, source_id, capability, original_alias.as_deref(), original_entry.as_ref(),
            "The source model is no longer available in the kernel, or its configuration source has changed. Refresh and select it again",
        ).await?;
        if fast && !alias_source_supports_fast(&source) {
            return Err("Fast supports only OpenAI-compatible API, Codex API, or Codex OAuth model sources".into());
        }
        if !effort.is_empty() && !source.source.reasoning_levels.iter().any(|l| l.eq_ignore_ascii_case(&effort)) {
            return Err(format!("Reasoning effort {effort} is not among the levels currently supported by model {}", source.source.model));
        }
        if source.source.model.eq_ignore_ascii_case(&alias) {
            return Err("Alias model cannot be the same as the source model".into());
        }
        let updated = match original_alias.as_deref() {
            Some(orig) => edit_model_alias_with_tier_in_yaml_for_mapping(&content, orig, &source, &alias, &effort, tier, original_entry.as_ref())?,
            None => add_model_alias_with_tier_to_yaml(&content, &source, &alias, &effort, tier)?,
        };
        put_management_alias_config_changes(&config, &content, &updated).await?;
        thinking_aliases_from_yaml(&updated)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn delete_thinking_alias(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
    alias: String, oauth_channel: Option<String>, entry: Option<ThinkingAliasEntry>,
) -> Result<Vec<ThinkingAliasEntry>, String> {
    delete_alias_entry(remote, target_revision, gui_config_state, alias, oauth_channel, entry,
        remove_thinking_alias_from_yaml_for_channel, thinking_aliases_from_yaml).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_speed_aliases(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
) -> Result<Vec<SpeedAliasEntry>, String> {
    load_aliases(remote, target_revision, gui_config_state, speed_aliases_from_yaml).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_speed_alias_sources(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
) -> Result<Vec<ThinkingAliasSource>, String> {
    load_alias_sources(remote, target_revision, gui_config_state, AliasSourceCapability::Fast).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn create_speed_alias(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
    source_id: String, alias: String, service_tier: Option<String>,
) -> Result<Vec<SpeedAliasEntry>, String> {
    remote.agent_operation(target_revision, None, async move {
        let config = gui_config_state.snapshot()?;
        let source_id = source_id.trim();
        if source_id.is_empty() { return Err("Select the source model first".into()); }
        let alias = validate_thinking_alias_model_id(&alias, "Alias model")?;
        let (content, source) = resolve_alias_source_for_write(
            &config, source_id, AliasSourceCapability::Fast, None, None,
            "The source model is no longer available in the kernel, or its configuration source has changed. Refresh and try again",
        ).await?;
        if source.source.model.eq_ignore_ascii_case(&alias) {
            return Err("Alias model cannot be the same as the source model".into());
        }
        let tier = service_tier.as_deref().unwrap_or("priority");
        validate_alias_service_tier(Some(tier))?;
        let updated = if tier == "priority" {
            add_speed_alias_to_yaml(&content, &source, &alias)?
        } else {
            add_model_alias_with_tier_to_yaml(&content, &source, &alias, "", Some(tier))?
        };
        put_management_alias_config_changes(&config, &content, &updated).await?;
        speed_aliases_from_yaml(&updated)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn delete_speed_alias(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, gui_config_state: State<'_, GuiConfigState>,
    alias: String, oauth_channel: Option<String>, entry: Option<ThinkingAliasEntry>,
) -> Result<Vec<SpeedAliasEntry>, String> {
    delete_alias_entry(remote, target_revision, gui_config_state, alias, oauth_channel, entry,
        remove_speed_alias_from_yaml_for_channel, speed_aliases_from_yaml).await
}

pub async fn fetch_agent_models(port: u16, api_key: &str) -> Result<Vec<AgentModelOption>, String> {
    parse_agent_model_options(&fetch_agent_model_payload(port, api_key).await?)
}

pub(crate) async fn fetch_pi_agent_models(port: u16, api_key: &str) -> Result<Vec<AgentModelOption>, String> {
    Ok(codex_catalog::visible_agent_model_options(&fetch_client_runtime_models(port, api_key, PI_AGENT_ID).await?))
}

pub(crate) async fn fetch_codex_runtime_models(port: u16, api_key: &str) -> Result<Vec<codex_catalog::CodexRuntimeModel>, String> {
    // Keep this compatibility version independent of the GUI version to preserve extended reasoning levels.
    fetch_client_runtime_models(port, api_key, "0.162.1").await
}

async fn fetch_client_runtime_models(
    port: u16, api_key: &str, client_version: &str,
) -> Result<Vec<codex_catalog::CodexRuntimeModel>, String> {
    if port == 0 { return Err("Invalid kernel port".into()); }
    let tls = remote_cpa::AGENT_ORIGIN.try_with(|_| ()).is_err() && managed_core_tls_enabled();
    let client = ecpa_core::shared_http_client("", tls, false)
        .map_err(|e| format!("Failed to create Codex model list client: {e}"))?;
    let base_url = managed_core_loopback_origin(port);
    for (index, endpoint) in [format!("{base_url}/v1/models"), format!("{base_url}/models")].iter().enumerate() {
        let response = client
            .get(endpoint)
            .timeout(Duration::from_secs(15))
            .query(&[("client_version", client_version)])
            .bearer_auth(api_key)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, cpa_user_agent())
            .send().await
            .map_err(|e| format!("Failed to request local Codex model list: {e}"))?;
        let status = response.status();
        let body = response.text().await.map_err(|e| format!("Failed to read local Codex model list: {e}"))?;
        if status.is_success() {
            let payload: serde_json::Value = serde_json::from_str(&body)
                .map_err(|e| format!("Failed to parse local Codex model list: {e}; body={}", truncate_for_error(&body)))?;
            return codex_catalog::parse_runtime_models(&payload);
        }
        if !(index == 0 && matches!(status.as_u16(), 404 | 405)) {
            return Err(format_agent_models_error(status.as_u16(), &body));
        }
    }
    Err("Local kernel does not support the Codex model list endpoint".into())
}

enum CatalogUse { List, Configure }

async fn fetch_codex_catalog_runtime_models(
    config: &GuiConfigFile, usage: CatalogUse,
) -> Result<Vec<codex_catalog::CodexRuntimeModel>, String> {
    let api_key = effective_agent_api_key(config);
    let (runtime, client_models, content) = tokio::join!(
        fetch_agent_model_payload(config.port, api_key),
        fetch_codex_runtime_models(config.port, api_key),
        fetch_management_config_yaml(config),
    );
    let mut runtime = codex_catalog::parse_public_models(&runtime?)?;
    let content = content?;
    if matches!(usage, CatalogUse::Configure) {
        codex_speeds::enrich(config, &mut runtime, client_models.as_deref().unwrap_or_default()).await;
    }
    match client_models {
        Ok(models) => codex_catalog::merge_codex_client_metadata(&mut runtime, &models),
        Err(e) => eprintln!("Codex client model metadata unavailable, using catalog defaults: {e}"),
    }
    codex_catalog::apply_configured_context_limits(&mut runtime, &content)?;
    Ok(runtime)
}

pub(crate) async fn fetch_agent_models_for_configuration(client: AgentClient, config: &GuiConfigFile) -> Result<PreparedAgentModels, String> {
    if client == AgentClient::Codex {
        return prepare_codex_agent_models(&fetch_codex_catalog_runtime_models(config, CatalogUse::Configure).await?);
    }
    fetch_prepared_agent_models(client, config).await
}

pub async fn fetch_prepared_agent_models(client: AgentClient, config: &GuiConfigFile) -> Result<PreparedAgentModels, String> {
    let api_key = effective_agent_api_key(config);
    if client == AgentClient::Codex {
        return prepare_codex_agent_models(&fetch_codex_catalog_runtime_models(config, CatalogUse::List).await?);
    }
    let models = match client {
        AgentClient::DeepSeekHarness => fetch_deepseek_harness_models(config).await?,
        AgentClient::VscodeCopilot => {
            let (models, runtime_models, content) = tokio::join!(
                fetch_agent_models(config.port, api_key),
                fetch_codex_runtime_models(config.port, api_key),
                fetch_management_config_yaml(config),
            );
            let (mut models, mut runtime_models) = (models?, runtime_models?);
            codex_catalog::apply_configured_context_limits(&mut runtime_models, &content?)?;
            copilot::enrich_vscode_context_windows(&mut models, &runtime_models)?;
            models
        }
        c if agent_uses_cpa_runtime_context_windows(c) => {
            let (models, runtime_models) = tokio::join!(
                fetch_agent_models(config.port, api_key),
                fetch_codex_runtime_models(config.port, api_key),
            );
            let mut models = models?;
            match runtime_models {
                Ok(rm) => {
                    codex_catalog::merge_runtime_context_windows(&mut models, &rm);
                    codex_catalog::merge_runtime_reasoning_levels(&mut models, &rm);
                }
                Err(e) if client == AgentClient::OpenCode => {
                    eprintln!("OpenCode runtime model metadata unavailable, using model defaults: {e}");
                }
                Err(e) => return Err(e),
            }
            if models.iter().any(|m| m.context_window.is_none_or(|cw| cw == codex_catalog::CPA_RUNTIME_CONTEXT_PLACEHOLDER)) {
                let _ = ecpa_model_catalog::ensure_model_capabilities_catalog().await;
                codex_catalog::merge_external_model_capabilities(&mut models);
            }
            models
        }
        AgentClient::ClaudeCode | AgentClient::ClaudeDesktop => {
            let (models, content) = tokio::join!(
                fetch_agent_models(config.port, api_key),
                fetch_management_config_yaml(config),
            );
            let mut models = models?;
            mark_configured_agent_model_aliases(&mut models, &content?)?;
            for model in &mut models {
                model.context_window = Some(claude_catalog::context_window_for(&model.name, model.context_window)?);
                if !model.is_alias {
                    if let Some(name) = claude_catalog::display_name_for(&model.name)? {
                        model.alias = Some(name);
                    }
                }
            }
            models
        }
        _ => fetch_agent_models(config.port, api_key).await?,
    };
    Ok(PreparedAgentModels { models, codex_catalog: None })
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn refresh_managed_codex_model_catalog(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
) -> Result<bool, String> {
    let _guard = CODEX_CATALOG_SYNC_LOCK.lock().await;
    let config = gui_config_state.snapshot()?;
    let home = home_dir(&app)?;
    if codex_native_oauth_enabled(&home)? { return Ok(false); }
    let paths = agent_config_paths(AgentClient::Codex, &home);
    if !inspect_agent_managed_config(AgentClient::Codex, &paths, config.port, effective_agent_api_key(&config))?.0 {
        return Ok(false);
    }
    let runtime_models = fetch_codex_catalog_runtime_models(&config, CatalogUse::Configure).await?;
    reload_changed_codex_catalog_files(&app);
    sync_prepared_codex_model_catalog(&app, &config, &prepare_codex_agent_models(&runtime_models)?)
}

fn sync_prepared_codex_model_catalog(app: &AppHandle, config: &GuiConfigFile, prepared: &PreparedAgentModels) -> Result<bool, String> {
    let Some(catalog) = prepared.codex_catalog.as_deref() else { return Ok(false); };
    let home = home_dir(app)?;
    let changed = sync_codex_model_catalog_if_configured(&home, config.port, effective_agent_api_key(config), &prepared.models, catalog)?;
    if changed {
        app.state::<AgentConfigStatusCache>().clear()?;
        let _ = app.emit(CONFIG_FILES_CHANGED_EVENT, ConfigFilesChangedPayload {
            paths: agent_managed_paths(AgentClient::Codex, &home).iter().map(|p| path_to_string(p)).collect(),
            errors: Vec::new(),
            affects_core_config: false,
        });
    }
    Ok(changed)
}

pub(crate) fn agent_uses_cpa_runtime_context_windows(client: AgentClient) -> bool {
    matches!(client, AgentClient::OpenCode | AgentClient::ZCode | AgentClient::WorkBuddy | AgentClient::KimiCode | AgentClient::GrokBuild)
}

fn resolve_claude_desktop_source_model(models: &[AgentModelOption], value: &str) -> Result<String, String> {
    let model = validate_agent_model(value)?;
    Ok(models.iter().find(|e| e.name.eq_ignore_ascii_case(&model)).map(|e| e.name.clone()).unwrap_or(model))
}

pub(crate) fn resolve_agent_configuration_model(
    client: AgentClient, models: &[AgentModelOption], model: &str, desktop_mappings: Option<&ClaudeDesktopModelMappings>,
) -> Result<String, String> {
    if client == AgentClient::ClaudeDesktop {
        if let Some(entries) = desktop_mappings.and_then(|m| m.desktop_models.as_ref()) {
            validate_claude_desktop_entries(entries)?;
            return resolve_claude_desktop_source_model(models, entries[0].source_or_alias());
        }
    }
    resolve_available_agent_model(models, &validate_agent_model(model)?)
}

fn resolve_claude_slot_mappings(
    models: &[AgentModelOption], requested: ClaudeDesktopModelMappings, inherit_sonnet_1m_for_fable: bool,
    startup_model: Option<String>, subagent_model: Option<String>, response_language: Option<String>,
) -> Result<ClaudeDesktopModelMappings, String> {
    let resolve = |m: &str| resolve_available_agent_model(models, &validate_agent_model(m)?);
    let fable_empty = requested.fable.trim().is_empty();
    Ok(ClaudeDesktopModelMappings {
        desktop_models: None,
        opus: resolve(&requested.opus)?,
        sonnet: resolve(&requested.sonnet)?,
        haiku: resolve(&requested.haiku)?,
        fable: resolve(if fable_empty { &requested.sonnet } else { &requested.fable })?,
        fable_1m: if inherit_sonnet_1m_for_fable && fable_empty { requested.sonnet_1m } else { requested.fable_1m },
        startup_model, subagent_model, response_language, ..requested
    })
}

pub(crate) fn resolve_claude_desktop_model_mappings(
    client: AgentClient, models: &[AgentModelOption], _selected_model: &str, requested: Option<ClaudeDesktopModelMappings>,
) -> Result<Option<ClaudeDesktopModelMappings>, String> {
    if client != AgentClient::ClaudeDesktop { return Ok(None); }
    let mut requested = requested.ok_or("Reconfigure the Claude Desktop model and alias")?;
    requested.response_language = None;
    if let Some(entries) = requested.desktop_models.as_mut() {
        validate_claude_desktop_entries(entries)?;
        for entry in entries.iter_mut() {
            entry.model = resolve_claude_desktop_source_model(models, entry.source_or_alias())?;
            entry.alias = if entry.alias.trim().eq_ignore_ascii_case(&entry.model) { String::new() } else { entry.alias.trim().to_string() };
        }
        requested.sonnet = entries[0].source_or_alias().to_string();
        requested.opus.clear();
        requested.haiku.clear();
        return Ok(Some(requested));
    }
    let startup = requested.startup_model.as_deref().map(|v| v.trim().to_string());
    let subagent = requested.subagent_model.as_deref().map(|v| v.trim().to_string());
    resolve_claude_slot_mappings(models, requested, false, startup, subagent, None).map(Some)
}

pub(crate) fn resolve_claude_code_model_mappings(
    client: AgentClient, models: &[AgentModelOption], selected_model: &str, requested: Option<ClaudeDesktopModelMappings>,
) -> Result<Option<ClaudeDesktopModelMappings>, String> {
    if client != AgentClient::ClaudeCode { return Ok(None); }
    let requested = requested.unwrap_or_else(|| ClaudeDesktopModelMappings::all(selected_model));
    if !(100_000..=1_000_000).contains(&requested.max_context_tokens) {
        return Err("Claude Code maximum context window must be between 100000 and 1000000".into());
    }
    if !(1..=100).contains(&requested.auto_compact_pct) {
        return Err("Claude Code compaction trigger percentage must be between 1 and 100".into());
    }
    let normalize = |v: Option<String>| -> Result<Option<String>, String> {
        v.map(|s| if s.trim().is_empty() { Ok(String::new()) } else { validate_agent_model(&s) }).transpose()
    };
    let (startup, subagent, lang) = (
        normalize(requested.startup_model.clone())?,
        normalize(requested.subagent_model.clone())?,
        requested.response_language.clone(),
    );
    resolve_claude_slot_mappings(models, requested, true, startup, subagent, lang).map(Some)
}

pub(crate) fn prepare_codex_agent_models(runtime_models: &[codex_catalog::CodexRuntimeModel]) -> Result<PreparedAgentModels, String> {
    match codex_catalog::prepare_catalog(runtime_models) {
        Ok(catalog) => Ok(PreparedAgentModels { models: catalog.models, codex_catalog: Some(catalog.json) }),
        Err(e) if e.contains("CPA currently has no models that can be written to Codex") => {
            Ok(PreparedAgentModels { models: Vec::new(), codex_catalog: Some("{\n  \"models\": []\n}\n".into()) })
        }
        Err(e) => Err(e),
    }
}

struct ApplyAgentArgs {
    client: String,
    model: String,
    oauth_override: Option<bool>,
    claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    executable_overrides: Option<HashMap<String, String>>,
    api_key: Option<String>,
    config_directories: Option<AgentConfigDirectories>,
}

async fn apply_agent_config_core(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, app: AppHandle,
    gui_config_state: State<'_, GuiConfigState>, args: ApplyAgentArgs,
) -> Result<AgentConfigActionResult, String> {
    remote.agent_operation(target_revision, args.api_key.clone(), async move {
        with_agent_dirs(args.config_directories, async move {
            let client = AgentClient::parse(&args.client)?;
            let home = home_dir(&app)?;
            let config = gui_config_state.snapshot()?;
            let api_key = resolve_agent_api_key(&config, args.api_key.as_deref()).to_string();
            let (port, oauth_override) = (config.port, args.oauth_override);
            let (h, k, ov) = (home.clone(), api_key.clone(), args.executable_overrides.clone());
            spawn_blocking_in_agent_scope("Agent preflight validation task failed", move || {
                if client == AgentClient::Codex && oauth_override == Some(true) {
                    validate_codex_oauth_login(&h)?;
                }
                validate_agent_can_enable(client, &h, port, &k, ov.as_ref())
            }).await?;
            let prepared = fetch_agent_models_for_configuration(client, &config).await?;
            let model = resolve_agent_configuration_model(client, &prepared.models, &args.model, args.claude_desktop_model_mappings.as_ref())?;
            let code_mappings = resolve_claude_code_model_mappings(client, &prepared.models, &model, args.claude_code_model_mappings)?;
            let desktop_mappings = resolve_claude_desktop_model_mappings(client, &prepared.models, &model, args.claude_desktop_model_mappings)?;
            prepare_vscode_copilot_connection(client, &home, &api_key, args.executable_overrides.as_ref()).await?;
            let write = move |dm: Option<&ClaudeDesktopModelMappings>, home: &Path, key: &str, model: &str,
                              prep: &PreparedAgentModels, cm: Option<&ClaudeDesktopModelMappings>| {
                let _guard = lock_agent_config_files()?;
                let oauth_configuration = match oauth_override {
                    Some(v) => v,
                    None if client == AgentClient::Codex => current_codex_oauth_configuration(home)?,
                    None => false,
                };
                apply_agent_configuration_with_oauth(client, home, port, key, model, AgentConfigurationOptions {
                    models: &prep.models, codex_catalog: prep.codex_catalog.as_deref(),
                    oauth_configuration, claude_code_model_mappings: cm, claude_desktop_model_mappings: dm,
                })
            };
            if desktop_mappings.is_none() {
                spawn_blocking_in_agent_scope("Agent configuration write task failed", move || {
                    write(None, &home, &api_key, &model, &prepared, code_mappings.as_ref())
                }).await
            } else {
                commit_agent_with_core(&config, desktop_mappings, &prepared.models, |dm| {
                    write(dm, &home, &api_key, &model, &prepared, code_mappings.as_ref())
                }).await
            }
        }).await
    }).await
}

#[ecpa_macros::ecpa_command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn apply_agent_config(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, app: AppHandle,
    gui_config_state: State<'_, GuiConfigState>, client: String, model: String, oauth_configuration: bool,
    claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    executable_overrides: Option<HashMap<String, String>>, api_key: Option<String>,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    apply_agent_config_core(remote, target_revision, app, gui_config_state, ApplyAgentArgs {
        client, model, oauth_override: Some(oauth_configuration), claude_code_model_mappings,
        claude_desktop_model_mappings, executable_overrides, api_key, config_directories,
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) fn clear_codex_config(app: AppHandle, config_directories: Option<AgentConfigDirectories>) -> Result<Vec<String>, String> {
    with_agent_dirs_sync(config_directories, || {
        let home = home_dir(&app)?;
        let _guard = lock_agent_config_files()?;
        clear_codex_config_files(&home)
    })
}

#[ecpa_macros::ecpa_command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn set_agent_config_enabled(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, app: AppHandle,
    gui_config_state: State<'_, GuiConfigState>, client: String, model: String, enabled: bool,
    force_restore: bool, claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    executable_overrides: Option<HashMap<String, String>>, api_key: Option<String>,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    let _ = force_restore;
    if enabled {
        return apply_agent_config_core(remote, target_revision, app, gui_config_state, ApplyAgentArgs {
            client, model, oauth_override: None, claude_code_model_mappings,
            claude_desktop_model_mappings, executable_overrides, api_key, config_directories,
        }).await;
    }
    remote.agent_operation(target_revision, api_key, async move {
        with_agent_dirs(config_directories, async move {
            let client = AgentClient::parse(&client)?;
            let home = home_dir(&app)?;
            let port = gui_config_state.snapshot()?.port;
            spawn_blocking_in_agent_scope("Agent configuration disable task failed", move || {
                let _guard = lock_agent_config_files()?;
                let result = clear_agent_managed_configuration(client, &home, port)?;
                app.state::<AgentConfigStatusCache>().clear()?;
                Ok(result)
            }).await
        }).await
    }).await
}

#[ecpa_macros::ecpa_command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn update_agent_config(
    remote: State<'_, RemoteCpaState>, target_revision: Option<u32>, app: AppHandle,
    gui_config_state: State<'_, GuiConfigState>, client: String, model: String, oauth_configuration: bool,
    claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    executable_overrides: Option<HashMap<String, String>>, api_key: Option<String>,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigActionResult, String> {
    apply_agent_config_core(remote, target_revision, app, gui_config_state, ApplyAgentArgs {
        client, model, oauth_override: Some(oauth_configuration), claude_code_model_mappings,
        claude_desktop_model_mappings, executable_overrides, api_key, config_directories,
    }).await
}

pub(crate) fn validate_agent_can_enable(
    client: AgentClient, home: &Path, port: u16, api_key: &str, overrides: Option<&HashMap<String, String>>,
) -> Result<(), String> {
    if !client.supported_platform() {
        return Err(format!("{} is not supported on the current platform", client.name()));
    }
    let (exe, desktop) = overrides.map(|o| agent_executable_overrides(o, client)).unwrap_or((None, None));
    let detection = inspect_agent_config_with_executables(client, home, port, api_key, exe, desktop);
    if !detection.installed && !detection.config_exists {
        return Err(format!("{} is not installed", client.name()));
    }
    Ok(())
}

pub(crate) fn parse_agent_model_options(payload: &serde_json::Value) -> Result<Vec<AgentModelOption>, String> {
    ecpa_core::agent_shared::parse_agent_model_options_with_metadata(payload, harness_api_metadata)
}

#[cfg(test)]
mod codex_catalog_file_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temporary_path(name: &str) -> PathBuf {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "cpa-codex-catalog-file-{name}-{}-{}.json",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn catalog_source_file_changes_are_detected_after_loading() {
        let path = temporary_path("signature");
        let _ = fs::remove_file(&path);
        assert!(record_codex_catalog_file_signature(&path));
        assert!(!codex_catalog_file_changed(&path));
        fs::write(&path, b"{\"version\":1,\"models\":{}}").unwrap();
        assert!(codex_catalog_file_changed(&path));
        assert!(record_codex_catalog_file_signature(&path));
        assert!(!codex_catalog_file_changed(&path));
        assert!(!record_codex_catalog_file_signature(&path));
        fs::write(&path, b"{\"version\":1,\"models\":{\"a\":{}}}").unwrap();
        assert!(codex_catalog_file_changed(&path));
        fs::remove_file(&path).unwrap();
        assert!(codex_catalog_file_changed(&path));
    }

    #[test]
    fn invalid_customizations_file_does_not_record_signature_or_drop_loaded_state() {
        let path = temporary_path("customizations");
        let _ = fs::remove_file(&path);
        fs::write(
            &path,
            r#"{"version":1,"models":{"cpa-test-reload-only-model":{"effective_context_window_percent":100}}}"#,
        ).unwrap();
        load_codex_model_customizations_from_path(&path).unwrap();
        assert!(!codex_catalog_file_changed(&path));
        fs::write(&path, b"{invalid-json").unwrap();
        assert!(codex_catalog_file_changed(&path));
        assert!(load_codex_model_customizations_from_path(&path).is_err());
        assert!(codex_catalog_file_changed(&path));
        let runtime = codex_catalog::parse_public_models(&serde_json::json!({
            "data": [{"id": "cpa-test-reload-only-model"}]
        })).unwrap();
        let prepared = codex_catalog::prepare_catalog(&runtime).unwrap();
        let catalog: serde_json::Value = serde_json::from_str(&prepared.json).unwrap();
        assert_eq!(catalog["models"][0]["effective_context_window_percent"], serde_json::json!(100));
        fs::remove_file(&path).unwrap();
        load_codex_model_customizations_from_path(&path).unwrap();
        assert!(!codex_catalog_file_changed(&path));
    }
}
