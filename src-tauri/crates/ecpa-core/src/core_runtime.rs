use super::*;
use crate::runtime::{async_runtime, AppHandle, State};

pub(crate) static CORE_OPERATION_LOCK: Mutex<()> = Mutex::new(());
const BUNDLED_CORE_HANDLED_VERSION_FILE: &str = "cpa-gui-bundled-core-handled.txt";
const IO_BUFFER_CAPACITY: usize = 256 * 1024;
const PROXY_ENV_VARS: [&str; 6] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"];
const ATOM_ACCEPT: &str = "application/atom+xml,application/xml,text/xml";

trait ErrCtx<T> {
    fn ctx(self, prefix: &str) -> Result<T, String>;
    fn ctx_path(self, prefix: &str, path: &Path) -> Result<T, String>;
}

impl<T, E: std::fmt::Display> ErrCtx<T> for Result<T, E> {
    fn ctx(self, prefix: &str) -> Result<T, String> { self.map_err(|err| format!("{prefix}: {err}")) }
    fn ctx_path(self, prefix: &str, path: &Path) -> Result<T, String> {
        self.map_err(|err| format!("{prefix} {}: {err}", path_to_string(path)))
    }
}

async fn run_blocking<T: Send + 'static>(
    err_prefix: &str,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    async_runtime::spawn_blocking(work).await.ctx(err_prefix)?
}

async fn run_locked_install(
    app: AppHandle,
    cancel: CancellationToken,
    err_prefix: &str,
    work: impl FnOnce(&AppHandle) -> Result<CoreInstallResult, String> + Send + 'static,
) -> Result<CoreInstallResult, String> {
    let operations = app.state::<AutoUpdateOperationLock>();
    let update_op = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("Download canceled".into()),
        guard = operations.manual_operation() => guard?,
    };
    run_blocking(err_prefix, move || {
        let _update_op = update_op;
        let _guard = lock_core_operation(app.state::<CoreProcessState>().inner())?;
        ensure_not_cancelled(&cancel, None)?;
        work(&app)
    })
    .await
}

fn parse_semver(raw: &str) -> Option<semver::Version> { semver::Version::parse(raw.trim().trim_start_matches('v')).ok() }
fn installed_core_semver(install_dir: &Path) -> Option<semver::Version> { read_core_metadata(install_dir).and_then(|m| parse_semver(&m.version)) }
fn core_work_dir(name: &str) -> Result<PathBuf, String> { Ok(core_base_dir()?.join(name)) }

pub fn lock_core_operation(process_state: &CoreProcessState) -> Result<std::sync::MutexGuard<'static, ()>, String> {
    let guard = CORE_OPERATION_LOCK
        .try_lock()
        .map_err(|_| "The kernel is performing another operation. Try again later".to_string())?;
    process_state.ensure_active()?;
    Ok(guard)
}

pub struct CoreChild {
    child: Child,
    detached: bool,
    #[cfg(windows)]
    job: isize,
}

impl std::ops::Deref for CoreChild {
    type Target = Child;
    fn deref(&self) -> &Child { &self.child }
}

impl std::ops::DerefMut for CoreChild {
    fn deref_mut(&mut self) -> &mut Child { &mut self.child }
}

impl Drop for CoreChild {
    fn drop(&mut self) {
        if self.detached {
            #[cfg(windows)]
            close_windows_handle(self.job);
            return;
        }
        #[cfg(windows)]
        {
            close_windows_handle(self.job);
            let _ = self.child.wait();
        }
        #[cfg(not(windows))]
        if !matches!(self.child.try_wait(), Ok(Some(_))) { let _ = terminate_child(&mut self.child); }
    }
}

#[cfg(any(target_os = "linux", test))]
struct CoreSpawnRequest {
    command: Command,
    reply: std::sync::mpsc::SyncSender<io::Result<Child>>,
}

#[cfg(any(target_os = "linux", test))]
static CORE_PROCESS_SPAWNER: LazyLock<Result<std::sync::mpsc::Sender<CoreSpawnRequest>, String>> = LazyLock::new(|| {
    let (sender, receiver) = std::sync::mpsc::channel::<CoreSpawnRequest>();
    thread::Builder::new()
        .name("cpa-core-spawner".to_string())
        .spawn(move || {
            for mut request in receiver {
                configure_child_lifetime(&mut request.command);
                if let Err(std::sync::mpsc::SendError(Ok(mut child))) = request.reply.send(request.command.spawn()) {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        })
        .ctx("Failed to create CPA kernel startup thread")?;
    Ok(sender)
});

pub fn spawn_core_child(command: Command) -> Result<CoreChild, String> {
    #[cfg(target_os = "linux")]
    let child = spawn_core_child_on_lifetime_thread(command)?;
    #[cfg(not(target_os = "linux"))]
    let child = {
        let mut command = command;
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        command.spawn().ctx("Failed to start CPA kernel")?
    };
    #[cfg(windows)]
    let job = match attach_child_to_windows_job(&child) {
        Ok(job) => job,
        Err(error) => {
            let mut child = child;
            return match terminate_child(&mut child) {
                Ok(()) => Err(error),
                Err(cleanup) => Err(format!("{error}; failed to clean up unmanaged kernel process: {cleanup}")),
            };
        }
    };
    Ok(CoreChild { child, detached: false, #[cfg(windows)] job })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn spawn_core_child_on_lifetime_thread(command: Command) -> Result<Child, String> {
    let sender = CORE_PROCESS_SPAWNER.as_ref().map_err(Clone::clone)?;
    let (reply, result) = std::sync::mpsc::sync_channel(1);
    sender.send(CoreSpawnRequest { command, reply }).map_err(|_| "CPA kernel startup thread exited".to_string())?;
    result
        .recv()
        .map_err(|_| "CPA kernel startup thread did not return a startup result".to_string())?
        .ctx("Failed to start CPA kernel")
}

pub async fn run_core_command(
    app: AppHandle,
    operation: fn(&CoreProcessState, &GuiConfigState) -> Result<CoreStatus, String>,
) -> Result<CoreStatus, String> {
    let status = run_core_command_without_proxy(app.clone(), operation).await?;
    if status.running {
        if let Some(hooks) = app.try_state::<crate::runtime::RegisteredReverseProxyHooks>() {
            if let Err(error) = hooks.0.restore_after_core_start(app.clone()).await {
                eprintln!("Failed to restore reverse proxy after kernel start: {error}");
            }
        }
        return run_blocking("Kernel background task failed", move || {
            let port = app.state::<GuiConfigState>().snapshot()?.port;
            current_core_status(Some(app.state::<CoreProcessState>().inner()), Some(port))
        })
        .await;
    }
    Ok(status)
}

async fn run_core_command_without_proxy(
    app: AppHandle,
    operation: fn(&CoreProcessState, &GuiConfigState) -> Result<CoreStatus, String>,
) -> Result<CoreStatus, String> {
    run_blocking("Kernel background task failed", move || {
        let _guard = lock_core_operation(app.state::<CoreProcessState>().inner())?;
        operation(app.state::<CoreProcessState>().inner(), app.state::<GuiConfigState>().inner())
    })
    .await
}

async fn run_and_emit_core_command(
    app: AppHandle,
    restore_proxy: bool,
    operation: fn(&CoreProcessState, &GuiConfigState) -> Result<CoreStatus, String>,
) -> Result<CoreStatus, String> {
    let status = if restore_proxy {
        match run_core_command(app.clone(), operation).await {
            Ok(status) => status,
            Err(error) => {
                if let Ok(config) = app.state::<GuiConfigState>().snapshot() {
                    emit_current_core_status(&app, app.state::<CoreProcessState>().inner(), config.port);
                }
                return Err(error);
            }
        }
    } else {
        run_core_command_without_proxy(app.clone(), operation).await?
    };
    emit_core_status(&app, &status);
    Ok(status)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn check_latest_core(gui_config_state: State<'_, GuiConfigState>) -> Result<CoreLatest, String> {
    let _detection_guard = VERSION_SOURCE_DETECTION_LOCK.lock().await;
    let platform = current_core_platform()?;
    let config = gui_config_state.snapshot()?;
    let client = http_client(&config.proxy_url, &config.custom_download_mirrors)?;
    let (release, _) = fetch_release(&client, None, config.selected_download_candidate()).await?;
    let asset = select_release_asset(&release, &platform)?;
    Ok(CoreLatest { version: normalize_version(&release.tag_name), asset_name: asset.name.clone() })
}

#[derive(Debug, Deserialize)]
pub struct CoreReleaseVersion {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn list_core_versions(gui_config_state: State<'_, GuiConfigState>) -> Result<Vec<CoreVersionOption>, String> {
    let platform = current_core_platform()?;
    let config = gui_config_state.snapshot()?;
    let client = http_client(&config.proxy_url, &config.custom_download_mirrors)?;
    let repository = configured_gitcode_core_repository();
    let source = config.selected_download_candidate();
    validate_version_download_source(&source, repository.is_some())?;
    let token = plugins::resolve_github_token(&config).await;
    let releases = fetch_core_versions_from_source_with_token(&client, &source, repository, token.as_deref())
        .await
        .map_err(|error| format!("{} kernel version list failed: {error}", source.display_name()))?;
    let versions = core_version_options(releases, &platform);
    if versions.is_empty() {
        return Err(format!("{}: No selectable kernel versions", source.display_name()));
    }
    Ok(versions)
}

pub async fn fetch_core_versions_from_source(
    client: &reqwest::Client,
    source: &VersionDownloadCandidate,
    repository: Option<&str>,
) -> Result<Vec<CoreReleaseVersion>, String> {
    fetch_core_versions_from_source_with_token(client, source, repository, None).await
}

pub async fn fetch_core_versions_from_source_with_token(
    client: &reqwest::Client,
    source: &VersionDownloadCandidate,
    repository: Option<&str>,
    github_token: Option<&str>,
) -> Result<Vec<CoreReleaseVersion>, String> {
    if source.source == VersionDownloadSource::Gitcode {
        let repo = repository.ok_or("GitCode kernel repository is not configured")?;
        return fetch_release_json(client, &format!("https://api.gitcode.com/api/v5/repos/{repo}/releases?per_page=100"), "CPA kernel versions", None).await;
    }
    let api_error = match fetch_release_json::<Vec<CoreReleaseVersion>>(client, &version_source_url(source, CORE_RELEASES_API_URL), "CPA kernel versions", github_token).await {
        Ok(releases) if releases.iter().any(|r| !r.draft && parse_semver(&r.tag_name).is_some()) => return Ok(releases),
        Ok(_) => "No selectable kernel versions".to_string(),
        Err(error) => error,
    };
    let atom_result = async {
        let body = client
            .get(version_source_url(source, RELEASE_ATOM_URL))
            .header(reqwest::header::ACCEPT, ATOM_ACCEPT)
            .header(reqwest::header::USER_AGENT, cpa_user_agent())
            .send().await.map_err(|e| e.to_string())?
            .error_for_status().map_err(|e| e.to_string())?
            .text().await.map_err(|e| e.to_string())?;
        let releases = core_versions_from_atom(&body);
        if releases.is_empty() { return Err("Atom feed did not return version tags".to_string()); }
        Ok(releases)
    }
    .await;
    atom_result.map_err(|error| format!("Release API failed: {api_error}; Atom feed failed: {error}"))
}

async fn send_release_get(client: &reqwest::Client, url: &str, accept: &str, send_error: &str, github_token: Option<&str>) -> Result<reqwest::Response, String> {
    let req = client.get(url)
        .header(reqwest::header::ACCEPT, accept)
        .header(reqwest::header::USER_AGENT, cpa_user_agent());
    plugins::apply_github_api_auth(req, url, github_token)
        .send().await.ctx(send_error)
}

async fn fetch_release_json<T: serde::de::DeserializeOwned>(client: &reqwest::Client, url: &str, label: &str, github_token: Option<&str>) -> Result<T, String> {
    send_release_get(client, url, "application/json", &format!("Failed to query {label}"), github_token)
        .await?
        .error_for_status().ctx(&format!("Failed to read {label}"))?
        .json::<T>().await.ctx(&format!("Failed to parse {label}"))
}

pub(crate) fn core_versions_from_atom(xml: &str) -> Vec<CoreReleaseVersion> {
    xml.split("<entry>").skip(1).filter_map(|entry| {
        let tag_name = release_tag_from_atom(&format!("<entry>{}</entry>", entry.split_once("</entry>")?.0))?;
        let version = parse_semver(&tag_name)?;
        Some(CoreReleaseVersion { tag_name, draft: false, prerelease: !version.pre.is_empty() })
    }).collect()
}

pub(crate) fn core_version_options(releases: Vec<CoreReleaseVersion>, platform: &CorePlatform) -> Vec<CoreVersionOption> {
    let mut versions: Vec<(semver::Version, CoreVersionOption)> = releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let parsed = parse_semver(&r.tag_name)?;
            let version = normalize_version(&parsed.to_string());
            let opt = CoreVersionOption {
                asset_name: core_release_asset_name(&version, platform),
                prerelease: r.prerelease || !parsed.pre.is_empty(),
                version,
            };
            Some((parsed, opt))
        })
        .collect();
    versions.sort_by(|l, r| r.0.cmp(&l.0));
    let mut versions: Vec<CoreVersionOption> = versions.into_iter().map(|(_, opt)| opt).collect();
    versions.dedup_by(|l, r| l.version == r.version);
    versions
}

fn finish_core_download(app: &AppHandle, state: &CoreDownloadState, result: Result<CoreInstallResult, String>) -> Result<CoreInstallResult, String> {
    if result.is_err() { let _ = cleanup_core_work_dirs(); }
    state.finish(app, result.clone());
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoreInstallSource { Manual, Automatic }

impl CoreInstallSource {
    // Both actions must run after a successful swap, even if either one fails.
    pub(crate) fn committed(self, app: &AppHandle, dir: &Path, bundled_version: Option<&str>) -> Result<(), String> {
        let cleanup = if self == Self::Manual {
            app.try_state::<crate::runtime::RegisteredUpdaterHooks>()
                .map_or(Ok(()), |hooks| hooks.0.manual_core_installed(app))
                .ctx("Kernel installed, but failed to clear the queued automatic kernel update")
        } else { Ok(()) };
        let marked = bundled_version.map_or(Ok(()), |version| mark_bundled_core_version_handled(dir, version));
        match (cleanup, marked) {
            (Err(cleanup), Err(mark)) => Err(format!("{cleanup}. {mark}")),
            (cleanup, marked) => cleanup.and(marked),
        }
    }
}

fn run_bundled_core_install(app: &AppHandle, info: &BundledCoreInfo, archive_path: &Path, source: CoreInstallSource) -> Result<CoreInstallResult, String> {
    let (state, process_state, gui_config_state) =
        (app.state::<CoreDownloadState>(), app.state::<CoreProcessState>(), app.state::<GuiConfigState>());
    state.start(CancellationToken::new(), Some(info.version.clone()))?;
    let result = (|| {
        let config = gui_config_state.snapshot()?;
        let was_running = pause_core_for_install(app, process_state.inner(), &config)?;
        let install_result = install_bundled_core_inner(app, state.inner(), info, archive_path, source);
        let restart_result = if should_restore_core_after_install(was_running, &config, process_state.is_shutting_down()) {
            start_core_process_inner(process_state.inner(), &config)
                .and_then(|()| gui_config_state.set_run_on_startup(true).map(|_| ()))
        } else {
            Ok(())
        };
        emit_current_core_status(app, process_state.inner(), config.port);
        combine_install_and_restart_results(install_result, restart_result)
    })();
    finish_core_download(app, state.inner(), result)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn detect_bundled_core() -> Result<Option<BundledCoreInfo>, String> {
    bundled_core_archive().map(|value| value.map(|(info, _)| info))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn install_bundled_core(app: AppHandle) -> Result<CoreInstallResult, String> {
    run_locked_install(app, CancellationToken::new(), "Offline kernel installation background task failed", |app| {
        let (info, archive_path) = bundled_core_archive()?
            .ok_or_else(|| "This distribution has no bundled kernel matching the system architecture".to_string())?;
        run_bundled_core_install(app, &info, &archive_path, CoreInstallSource::Manual)
    })
    .await
}

pub(crate) fn core_needs_bundled_install(install_dir: &Path, bundled_version: &str) -> bool {
    let Some(bundled) = parse_semver(bundled_version) else { return false };
    if find_core_binary(install_dir).is_none() { return true; }
    if bundled_core_version_handled(install_dir, &bundled) { return false; }
    installed_core_semver(install_dir).is_none_or(|installed| bundled > installed)
}

fn bundled_core_version_handled(install_dir: &Path, bundled_version: &semver::Version) -> bool {
    fs::read_to_string(install_dir.join(BUNDLED_CORE_HANDLED_VERSION_FILE))
        .ok()
        .and_then(|v| parse_semver(&v))
        .is_some_and(|v| &v == bundled_version)
}

pub(crate) fn mark_bundled_core_version_handled(install_dir: &Path, bundled_version: &str) -> Result<(), String> {
    write_bytes_atomically(&install_dir.join(BUNDLED_CORE_HANDLED_VERSION_FILE), bundled_version.as_bytes())
        .ctx("Failed to record processed bundled kernel version")
}

pub(crate) fn remember_bundled_core_when_up_to_date(install_dir: &Path, bundled_version: &str) -> Result<(), String> {
    let Some(bundled) = parse_semver(bundled_version) else { return Ok(()) };
    if !bundled_core_version_handled(install_dir, &bundled)
        && find_core_binary(install_dir).is_some()
        && installed_core_semver(install_dir).is_some_and(|v| v >= bundled)
    {
        mark_bundled_core_version_handled(install_dir, bundled_version)?;
    }
    Ok(())
}

pub(crate) fn defer_bundled_core_install(install_dir: &Path, bundled_version: &str, preserve_core: bool) -> Result<bool, String> {
    if !preserve_core || find_core_binary(install_dir).is_none() { return Ok(false); }
    mark_bundled_core_version_handled(install_dir, bundled_version)?;
    Ok(true)
}

pub(crate) fn auto_install_bundled_core_if_needed(app: &AppHandle, preserve_core: bool) -> Result<bool, String> {
    let install_dir = core_install_dir()?;
    let (info, archive_path) = match bundled_core_archive()? {
        Some(bundled) => bundled,
        None if find_core_binary(&install_dir).is_some() => return Ok(false),
        None => return Err("CPA kernel was not detected, and this distribution has no matching offline kernel".to_string()),
    };
    if defer_bundled_core_install(&install_dir, &info.version, preserve_core)? { return Ok(false); }
    if !core_needs_bundled_install(&install_dir, &info.version) {
        remember_bundled_core_when_up_to_date(&install_dir, &info.version)?;
        return Ok(false);
    }
    run_bundled_core_install(app, &info, &archive_path, CoreInstallSource::Automatic)?;
    Ok(true)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn cancel_core_install(state: State<'_, CoreDownloadState>) { state.cancel(); }

#[ecpa_macros::ecpa_command]
pub(crate) fn get_core_install_task(state: State<'_, CoreDownloadState>) -> CoreInstallTask { state.snapshot() }

pub struct StagedCoreInstall {
    pub version: String,
    pub asset_name: String,
    pub install_dir: PathBuf,
    pub staging_dir: PathBuf,
    pub binary_relative_path: PathBuf,
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn install_core_version(app: AppHandle, version: Option<String>) -> Result<CoreInstallResult, String> {
    let token = CancellationToken::new();
    app.state::<CoreDownloadState>().start(token.clone(), version.clone())?;
    // Keep the task and its completion event alive if the requesting WebUI disconnects.
    async_runtime::spawn(async move {
        let state = app.state::<CoreDownloadState>();
        let result = run_locked_install(app.clone(), token.clone(), "Kernel installation background task failed", move |app| {
            let config = app.state::<GuiConfigState>().snapshot()?;
            archive_previous_core_rollback(&core_work_dir("cpa-core.rollback")?)?;
            let staged = async_runtime::block_on(stage_core_version_inner(
                app, app.state::<CoreDownloadState>().inner(), token, version, &config.proxy_url,
                config.selected_download_candidate(), config.custom_download_mirrors.clone(),
            ));
            let result = staged.and_then(|staged| install_staged_core(app, staged, &config, CoreInstallSource::Manual));
            // Never clean shared directories on cancellation before the lock was acquired.
            if result.is_err() { let _ = cleanup_core_work_dirs(); }
            result
        }).await;
        state.finish(&app, result.clone());
        result
    }).await.ctx("Kernel installation task failed")?
}

fn start_and_persist_core(process_state: &CoreProcessState, gui_config_state: &GuiConfigState, config: &GuiConfigFile) -> Result<(), String> {
    start_core_process_inner(process_state, config)?;
    if let Err(error) = gui_config_state.set_run_on_startup(true) {
        let _ = stop_core_process_inner(process_state);
        return Err(error);
    }
    Ok(())
}

fn make_core_install_result(version: String, asset_name: String, install_dir: &Path, binary_rel: &Path) -> CoreInstallResult {
    CoreInstallResult {
        version,
        asset_name,
        install_dir: path_to_string(install_dir),
        binary_path: Some(path_to_string(&install_dir.join(binary_rel))),
    }
}

fn install_staged_core(app: &AppHandle, staged: StagedCoreInstall, config: &GuiConfigFile, source: CoreInstallSource) -> Result<CoreInstallResult, String> {
    let (process_state, gui_config_state) = (app.state::<CoreProcessState>(), app.state::<GuiConfigState>());
    let rollback_dir = core_work_dir("cpa-core.rollback")?;
    // Refresh installed config before pausing so edits made while staged survive.
    migrate_core_config_for_update(&staged.install_dir, &staged.staging_dir)?;
    preserve_bundled_core_assets(&staged.install_dir, &staged.staging_dir)?;
    let was_running = pause_core_for_install(app, process_state.inner(), config)?;
    let restore_needed = || should_restore_core_after_install(was_running, config, process_state.is_shutting_down());
    let swap = apply_staged_core_with_rollback(&staged.install_dir, &staged.staging_dir, &rollback_dir, || {
        if restore_needed() { start_and_persist_core(process_state.inner(), gui_config_state.inner(), config) } else { Ok(()) }
    });
    let swap = match swap {
        Err(error) if restore_needed() => match start_core_process_inner(process_state.inner(), config) {
            Ok(()) => combine_install_and_restart_results(Err(error), gui_config_state.set_run_on_startup(true).map(|_| ())),
            Err(resume) => Err(format!("{error}; failed to start the previous kernel again: {resume}")),
        },
        other => other,
    };
    emit_current_core_status(app, process_state.inner(), config.port);
    swap.and_then(|()| {
        let bundled = detect_bundled_core().ok().flatten();
        source.committed(app, &staged.install_dir, bundled.as_ref().map(|info| info.version.as_str()))?;
        Ok(make_core_install_result(staged.version, staged.asset_name, &staged.install_dir, &staged.binary_relative_path))
    })
}

pub async fn prepare_core_automatically(
    app: AppHandle,
    client: reqwest::Client,
    release: GithubRelease,
    source: VersionDownloadCandidate,
    token: CancellationToken,
) -> Result<StagedCoreInstall, String> {
    run_blocking("Automatic core preparation failed", move || {
        let state = CoreDownloadState::silent();
        async_runtime::block_on(stage_core_release(&app, &state, &client, &release, &source, &token, CoreInstallSource::Automatic))
    })
    .await
}

pub async fn install_prepared_core(app: AppHandle, staged: StagedCoreInstall) -> Result<(), String> {
    run_blocking("Automatic core installation failed", move || {
        let _guard = CORE_OPERATION_LOCK.lock().map_err(|_| "Kernel operation lock is poisoned")?;
        if app.state::<CoreProcessState>().is_shutting_down() { return Err("Automatic update canceled".into()); }
        let current = read_core_metadata(&staged.install_dir).map(|m| m.version).ok_or("The installed core version is unknown")?;
        if !is_semver_newer(&current, &staged.version) { return Err("The prepared core update is no longer newer".into()); }
        archive_previous_core_rollback(&core_work_dir("cpa-core.rollback")?)?;
        let config = app.state::<GuiConfigState>().snapshot()?;
        install_staged_core(&app, staged, &config, CoreInstallSource::Automatic).map(|_| ())
    })
    .await
}

fn pause_core_for_install(app: &AppHandle, process_state: &CoreProcessState, config: &GuiConfigFile) -> Result<bool, String> {
    let was_running = pause_core_process_for_install(process_state)?;
    if was_running { emit_current_core_status(app, process_state, config.port); }
    Ok(was_running)
}

pub(crate) fn pause_core_process_for_install(process_state: &CoreProcessState) -> Result<bool, String> {
    process_state.ensure_active()?;
    let was_running = current_core_status(Some(process_state), None)?.running || process_state.recovery.wants_running();
    // Also cancel a pending recovery when an update finds an already-dead core.
    process_state.recovery.cancel();
    if was_running { stop_core_process_inner(process_state)?; }
    Ok(was_running)
}

pub(crate) fn should_restore_core_after_install(was_running: bool, config: &GuiConfigFile, shutting_down: bool) -> bool {
    !shutting_down && (was_running || should_start_core_on_launch(config))
}

pub(crate) fn combine_install_and_restart_results<T>(install_result: Result<T, String>, restart_result: Result<(), String>) -> Result<T, String> {
    match (install_result, restart_result) {
        (Ok(result), Ok(())) => Ok(result),
        (Ok(_), Err(err)) => Err(format!("Kernel installed, but failed to automatically resume operation: {err}")),
        (Err(err), Ok(())) => Err(err),
        (Err(install), Err(restart)) => {
            Err(format!("{install}; failed to automatically restore the previous kernel running state: {restart}"))
        }
    }
}

fn emit_current_core_status(app: &AppHandle, process_state: &CoreProcessState, port: u16) {
    if let Ok(status) = current_core_status(Some(process_state), Some(port)) { emit_core_status(app, &status); }
}

fn start_or_restart_core_process(process_state: &CoreProcessState, gui_config_state: &GuiConfigState, stop_if_running: bool) -> Result<CoreStatus, String> {
    let gui_path = core_base_dir()?.join(GUI_CONFIG_FILE);
    let core_path = core_install_dir()?.join(CORE_CONFIG_FILE);
    if let Some(keys) = newer_core_api_keys_at(&gui_path, &core_path)? {
        gui_config_state.patch_disk_fields(
            |config| {
                if gui_api_key_values(&config.api_keys) == keys { return false; }
                config.api_keys = merge_core_api_keys_with_gui_metadata(&config.api_keys, &keys, None);
                true
            },
            patch_gui_api_keys,
        )?;
    }
    network_proxy::refresh(gui_config_state)?;
    let config = gui_config_state.snapshot()?;
    process_state.recovery.cancel();
    if stop_if_running && current_core_status(Some(process_state), None)?.running {
        stop_core_process_inner(process_state)?;
    }
    if let Err(error) = start_and_persist_core(process_state, gui_config_state, &config) {
        if process_state.managed_pid().is_none() { process_state.recovery.halt(error.clone()); }
        return Err(error);
    }
    current_core_status(Some(process_state), Some(config.port))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn start_core_process(app: AppHandle) -> Result<CoreStatus, String> {
    run_and_emit_core_command(app, true, start_core_process_with_state).await
}

pub fn start_core_process_with_state(process_state: &CoreProcessState, gui_config_state: &GuiConfigState) -> Result<CoreStatus, String> {
    start_or_restart_core_process(process_state, gui_config_state, false)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn stop_core_process(app: AppHandle) -> Result<CoreStatus, String> {
    run_and_emit_core_command(app, true, stop_core_process_with_state).await
}

pub fn stop_core_process_with_state(process_state: &CoreProcessState, gui_config_state: &GuiConfigState) -> Result<CoreStatus, String> {
    stop_core_process_inner(process_state)?;
    let config = gui_config_state.set_run_on_startup(false)?;
    current_core_status(Some(process_state), Some(config.port))
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_core_process(app: AppHandle) -> Result<CoreStatus, String> {
    run_and_emit_core_command(app, true, restart_core_process_with_state).await
}

pub async fn restart_core_for_proxy(app: AppHandle) -> Result<CoreStatus, String> {
    run_and_emit_core_command(app, false, restart_core_process_with_state).await
}

pub fn restart_core_process_with_state(process_state: &CoreProcessState, gui_config_state: &GuiConfigState) -> Result<CoreStatus, String> {
    start_or_restart_core_process(process_state, gui_config_state, true)
}

pub(crate) async fn stage_core_version_inner(
    window: &AppHandle,
    state: &CoreDownloadState,
    token: CancellationToken,
    version: Option<String>,
    proxy_url: &str,
    download_source: VersionDownloadCandidate,
    custom_mirrors: Vec<String>,
) -> Result<StagedCoreInstall, String> {
    let client = http_client(proxy_url, &custom_mirrors)?;
    state.progress(window, "Check version", 0, None, true);
    let (release, resolved_source) = fetch_release_cancelable(&client, version.as_deref(), &token, download_source).await?;
    stage_core_release(window, state, &client, &release, &resolved_source, &token, CoreInstallSource::Manual).await
}

fn extract_core_archive(archive_kind: &str, archive_path: &Path, staging_dir: &Path) -> Result<(), String> {
    match archive_kind {
        "tar.gz" => extract_tar_gz(archive_path, staging_dir),
        "zip" => extract_zip(archive_path, staging_dir),
        other => Err(format!("Unsupported archive type: {other}")),
    }
}

fn find_non_empty_core_binary(dir: &Path, missing: &str, stat_err: &str, empty: &str) -> Result<PathBuf, String> {
    let binary = find_core_binary(dir).ok_or_else(|| missing.to_string())?;
    if fs::metadata(&binary).ctx(stat_err)?.len() == 0 { return Err(empty.to_string()); }
    Ok(binary)
}

pub(crate) fn write_installed_metadata(dir: &Path, version: String, asset_name: String, source: CoreInstallSource) -> Result<(), String> {
    // This identity rolls back with the binary and invalidates older queues even if deletion fails.
    let manual_install_id = (source == CoreInstallSource::Manual).then(|| {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos().to_string()
    });
    write_core_metadata(dir, &CoreMetadata { version, asset_name, installed_at_unix: unix_now(), manual_install_id })
}

async fn stage_core_release(
    window: &AppHandle,
    state: &CoreDownloadState,
    client: &reqwest::Client,
    release: &GithubRelease,
    source: &VersionDownloadCandidate,
    token: &CancellationToken,
    install_source: CoreInstallSource,
) -> Result<StagedCoreInstall, String> {
    let platform = current_core_platform()?;
    let asset = select_release_asset(release, &platform)?;
    let download_url = core_download_url(&release.tag_name, asset, source, configured_gitcode_core_repository())?;
    let (install_dir, staging_dir, download_dir) =
        (core_install_dir()?, core_work_dir("cpa-core.staging")?, core_work_dir("cpa-core.download")?);
    reset_dir(&staging_dir)?;
    reset_dir(&download_dir)?;

    let archive_name = Path::new(&asset.name).file_name().and_then(|n| n.to_str())
        .ok_or_else(|| format!("Invalid asset filename: {}", asset.name))?;
    let archive_path = download_dir.join(archive_name);
    let downloaded = download_asset(client, asset, &download_url, &archive_path, window, state, token).await?;
    validate_downloaded_asset(asset, &downloaded)?;

    ensure_not_cancelled(token, Some(&archive_path))?;
    state.progress(window, "Extracting", downloaded.size, Some(downloaded.size), false);
    extract_core_archive(&platform.archive_kind, &archive_path, &staging_dir)?;
    ensure_not_cancelled(token, Some(&archive_path))?;

    let binary = find_non_empty_core_binary(
        &staging_dir, "CPA kernel binary was not found after extraction",
        "Failed to inspect extracted kernel binary", "Extracted CPA kernel binary is empty",
    )?;
    let binary_relative_path = binary.strip_prefix(&staging_dir).ctx("Failed to calculate relative path of kernel binary")?.to_path_buf();
    let version = normalize_version(&release.tag_name);
    write_installed_metadata(&staging_dir, version.clone(), asset.name.clone(), install_source)?;
    let _ = fs::remove_dir_all(&download_dir);
    Ok(StagedCoreInstall { version, asset_name: asset.name.clone(), install_dir, staging_dir, binary_relative_path })
}

fn install_bundled_core_inner(window: &AppHandle, state: &CoreDownloadState, info: &BundledCoreInfo, archive_path: &Path, source: CoreInstallSource) -> Result<CoreInstallResult, String> {
    let platform = current_core_platform()?;
    let (install_dir, staging_dir) = (core_install_dir()?, core_work_dir("cpa-core.staging")?);
    if current_core_status(None, None)?.running {
        return Err("CPA kernel is running. Stop it before using the bundled kernel".to_string());
    }
    let archive_size = fs::metadata(archive_path).ctx("Failed to read bundled kernel archive")?.len();
    state.progress(window, "Verify bundled kernel", 0, Some(archive_size), false);
    validate_bundled_core_checksum(archive_path)?;
    reset_dir(&staging_dir)?;
    state.progress(window, "Extract bundled kernel", archive_size, Some(archive_size), false);
    extract_core_archive(&platform.archive_kind, archive_path, &staging_dir)?;

    let binary = find_core_binary(&staging_dir).ok_or_else(|| "Bundled archive does not contain a CPA kernel binary".to_string())?;
    let binary_rel = binary.strip_prefix(&staging_dir).ctx("Failed to calculate bundled kernel binary path")?.to_path_buf();
    migrate_core_config_for_update(&install_dir, &staging_dir)?;
    preserve_bundled_core_assets(&install_dir, &staging_dir)?;
    preserve_selected_bundled_core_asset(archive_path, &staging_dir)?;
    write_installed_metadata(&staging_dir, info.version.clone(), info.asset_name.clone(), source)?;
    overlay_install_dir(&install_dir, &staging_dir)?;
    source.committed(window, &install_dir, Some(&info.version))?;
    Ok(make_core_install_result(info.version.clone(), info.asset_name.clone(), &install_dir, &binary_rel))
}

pub async fn fetch_release(
    client: &reqwest::Client,
    version: Option<&str>,
    source: VersionDownloadCandidate,
) -> Result<(GithubRelease, VersionDownloadCandidate), String> {
    let gitcode_repo = configured_gitcode_core_repository();
    validate_version_download_source(&source, gitcode_repo.is_some())?;
    if let Some(version) = version {
        return Ok((release_from_tag_for_repositories(version, gitcode_repo, &source), source));
    }
    let result = match source.source {
        VersionDownloadSource::Gitcode => {
            fetch_release_from_gitcode(client, gitcode_repo.expect("GitCode candidate requires a configured repository")).await
        }
        _ => fetch_release_from_github(client, &source).await,
    };
    result
        .map(|release| (release, source.clone()))
        .map_err(|error| format!("{} kernel version check failed: {error}", source.display_name()))
}

pub(crate) async fn fetch_release_from_github(client: &reqwest::Client, source: &VersionDownloadCandidate) -> Result<GithubRelease, String> {
    match fetch_release_from_atom(client, source).await {
        Ok(release) => Ok(release),
        Err(atom_error) => fetch_release_from_page(client, source).await.map_err(|page_error| {
            format!("GitHub release source request failed: {atom_error}; release page request failed: {page_error}")
        }),
    }
}

pub(crate) async fn fetch_release_from_gitcode(client: &reqwest::Client, repository: &str) -> Result<GithubRelease, String> {
    let url = format!("https://api.gitcode.com/api/v5/repos/{repository}/releases/latest");
    let release: GitcodeRelease = fetch_release_json(client, &url, "latest GitCode kernel release", None).await?;
    validate_release_tag(&release.tag_name)?;
    Ok(release_from_gitcode_tag(&release.tag_name, repository))
}

async fn fetch_github_release_by(
    client: &reqwest::Client,
    source: &VersionDownloadCandidate,
    url_path: &str,
    accept: &str,
    label: &str,
    from_body: bool,
) -> Result<GithubRelease, String> {
    let response = send_release_get(client, &version_source_url(source, url_path), accept, &format!("{label} request failed"), None).await?;
    let (status, final_url) = (response.status(), response.url().clone());
    let tag = if from_body {
        let body = response.text().await.ctx(&format!("Failed to read {label}"))?;
        if !status.is_success() { return Err(format_github_error(status.as_u16(), &body)); }
        release_tag_from_atom(&body)
    } else {
        if !status.is_success() {
            let body = response.text().await.ctx(&format!("Failed to read {label}"))?;
            return Err(format_github_error(status.as_u16(), &body));
        }
        release_tag_from_url(&final_url)
    }
    .ok_or_else(|| format!("{label} did not return a version tag"))?;
    Ok(release_from_tag_for_repositories(&tag, configured_gitcode_core_repository(), source))
}

pub(crate) async fn fetch_release_from_page(client: &reqwest::Client, source: &VersionDownloadCandidate) -> Result<GithubRelease, String> {
    fetch_github_release_by(client, source, RELEASE_PAGE_URL, "text/html,application/xhtml+xml", "GitHub release page", false).await
}

pub(crate) async fn fetch_release_from_atom(client: &reqwest::Client, source: &VersionDownloadCandidate) -> Result<GithubRelease, String> {
    fetch_github_release_by(client, source, RELEASE_ATOM_URL, ATOM_ACCEPT, "GitHub Atom feed", true).await
}

pub fn release_tag_from_atom(xml: &str) -> Option<String> {
    let entry = xml.split_once("<entry>")?.1;
    if let Some((_, tag_path)) = entry.split_once("/releases/tag/") {
        let tag = tag_path.split(['"', '<', '?', '#']).next().unwrap_or_default().trim_matches('/');
        if !tag.is_empty() { return Some(normalize_version(tag)); }
    }
    let title = entry.split_once("<title>")?.1.split_once("</title>")?.0.trim();
    (!title.is_empty()).then(|| normalize_version(title))
}

#[doc(hidden)]
pub fn release_from_tag(tag: &str) -> GithubRelease {
    release_from_tag_for_repositories(tag, configured_gitcode_core_repository(), &VersionDownloadCandidate::builtin(VersionDownloadSource::Github))
}

pub fn release_from_gitcode_tag(tag: &str, repository: &str) -> GithubRelease {
    release_from_tag_for_repositories(tag, Some(repository), &VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode))
}

pub fn release_from_tag_for_repositories(tag: &str, gitcode_repository: Option<&str>, source: &VersionDownloadCandidate) -> GithubRelease {
    let tag = normalize_version(tag);
    let version = tag.trim_start_matches('v');
    let assets = [
        ("linux", "amd64", "tar.gz"), ("linux", "aarch64", "tar.gz"),
        ("darwin", "amd64", "tar.gz"), ("darwin", "aarch64", "tar.gz"),
        ("windows", "amd64", "zip"), ("windows", "aarch64", "zip"),
    ]
    .into_iter()
    .filter_map(|(os, arch, ext)| {
        let name = format!("CLIProxyAPI_{version}_{os}_{arch}.{ext}");
        let browser_download_url = match source.source {
            VersionDownloadSource::Gitcode => gitcode_release_attachment_url(gitcode_repository?, &tag, &name),
            _ => version_source_url(source, &format!("{RELEASE_DOWNLOAD_PREFIX}{tag}/{name}")),
        };
        Some(GithubAsset { browser_download_url, name, size: None, digest: None })
    })
    .collect();
    GithubRelease { tag_name: tag, assets }
}

pub fn core_download_url(tag: &str, asset: &GithubAsset, source: &VersionDownloadCandidate, gitcode_repository: Option<&str>) -> Result<String, String> {
    validate_version_download_source(source, gitcode_repository.is_some())?;
    let tag = normalize_version(tag);
    if source.source == VersionDownloadSource::Gitcode {
        return Ok(gitcode_release_attachment_url(gitcode_repository.expect("validated GitCode repository"), &tag, &asset.name));
    }
    let github_url = if asset.browser_download_url.starts_with(RELEASE_DOWNLOAD_PREFIX) {
        asset.browser_download_url.clone()
    } else {
        format!("{RELEASE_DOWNLOAD_PREFIX}{tag}/{}", asset.name)
    };
    Ok(version_source_url(source, &github_url))
}

pub(crate) fn release_tag_from_url(url: &reqwest::Url) -> Option<String> {
    let tag = url.path_segments()?.next_back()?.trim();
    (!tag.is_empty() && tag != "latest").then(|| tag.to_string())
}

#[cfg(test)]
pub(crate) fn parse_release_assets(html: &str) -> Vec<GithubAsset> {
    let (mut assets, mut cursor) = (Vec::new(), 0);
    while let Some(rel_start) = html[cursor..].find("releases/download/") {
        let dl_start = cursor + rel_start;
        let Some(href_start) = html[..dl_start].rfind("href=\"") else { cursor = dl_start + 18; continue; };
        let href_start = href_start + 6;
        let Some(rel_end) = html[dl_start..].find('"') else { break };
        let href_end = dl_start + rel_end;
        cursor = href_end + 1;
        let href = &html[href_start..href_end];
        let Some(name) = href.rsplit('/').next().filter(|n| !n.is_empty()) else { continue };
        let item_end = html[href_end..].find("</li>").map_or(html.len(), |o| href_end + o);
        let item = &html[href_start..item_end];
        let digest = item.find("sha256:").and_then(|o| {
            let hash: String = item[o + 7..].chars().take_while(char::is_ascii_hexdigit).collect();
            (hash.len() == 64).then(|| format!("sha256:{hash}"))
        });
        let browser_download_url = if href.starts_with("http://") || href.starts_with("https://") {
            href.to_string()
        } else {
            format!("https://github.com{href}")
        };
        if !assets.iter().any(|a: &GithubAsset| a.name == name) {
            assets.push(GithubAsset { name: name.to_string(), browser_download_url, size: None, digest });
        }
    }
    assets
}

pub(crate) fn format_github_error(status: u16, body: &str) -> String {
    if let Some(msg) = serde_json::from_str::<serde_json::Value>(body).ok().and_then(|v| v.get("message")?.as_str().map(str::to_string)) {
        return format!("GitHub returned an error ({status}): {}", msg.trim());
    }
    let body = body.trim();
    if body.is_empty() { format!("GitHub returned an error ({status})") } else { format!("GitHub returned an error ({status}): {}", truncate_for_error(body)) }
}

pub(crate) async fn fetch_release_cancelable(
    client: &reqwest::Client,
    version: Option<&str>,
    token: &CancellationToken,
    source: VersionDownloadCandidate,
) -> Result<(GithubRelease, VersionDownloadCandidate), String> {
    tokio::select! {
        result = fetch_release(client, version, source) => result,
        _ = token.cancelled() => Err("Download canceled".to_string()),
    }
}

pub fn apply_configured_proxy(builder: reqwest::ClientBuilder, proxy_url: &str) -> Result<reqwest::ClientBuilder, String> {
    let proxy_url = proxy_url.trim();
    let builder = builder.no_proxy();
    if proxy_url.is_empty() { return Ok(builder); }
    let proxy = reqwest::Proxy::all(proxy_url)
        .map_err(|_| "Invalid proxy URL".to_string())?
        .no_proxy(reqwest::NoProxy::from_string("localhost,127.0.0.1,::1"));
    Ok(builder.proxy(proxy))
}

pub fn build_http_client_with_proxy(builder: reqwest::ClientBuilder, proxy_url: &str, error_prefix: &str) -> Result<reqwest::Client, String> {
    apply_configured_proxy(builder, proxy_url).ctx(error_prefix)?.build().ctx(error_prefix)
}

pub fn update_request_error(error: reqwest::Error) -> String {
    const PATTERNS: &[(&[&str], &str)] = &[
        (&["unknownissuer", "unknown issuer"], "TLS certificate issuer is not trusted"),
        (&["notvalidforname", "not valid for name"], "TLS certificate hostname mismatch"),
        (&["certificate"], "TLS certificate validation failed"),
        (&["tunnel", "proxy"], "Proxy connection failed"),
        (&["dns", "resolve"], "DNS resolution failed"),
        (&["refused"], "Connection refused"),
    ];
    let error = error.without_url();
    let mut causes = Vec::new();
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&error);
    while let Some(cause) = source {
        let message = cause.to_string().to_ascii_lowercase();
        if let Some((_, cat)) = PATTERNS.iter().find(|(keys, _)| keys.iter().any(|k| message.contains(k))) {
            if !causes.contains(cat) { causes.push(*cat); }
        }
        source = cause.source();
    }
    if error.is_timeout() { causes.push("Request timed out"); }
    if let Some(status) = error.status() { return format!("HTTP status {status}"); }
    if error.is_decode() { causes.push("Invalid HTTP response body"); }
    else if error.is_body() { causes.push("Failed to read HTTP response body"); }
    else if error.is_connect() && causes.is_empty() { causes.push("Network connection failed"); }
    if causes.is_empty() { "HTTP request failed".to_string() } else { causes.join(": ") }
}

pub fn http_client(proxy_url: &str, custom_mirrors: &[String]) -> Result<reqwest::Client, String> {
    build_http_client_with_proxy(
        reqwest::Client::builder()
            .redirect(release_https_redirect_policy_with_mirrors(custom_mirrors))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(600)),
        proxy_url,
        "Failed to create HTTP client",
    )
}

pub fn select_release_asset<'a>(release: &'a GithubRelease, platform: &CorePlatform) -> Result<&'a GithubAsset, String> {
    let expected = core_release_asset_name(&release.tag_name, platform);
    let mut matches = release.assets.iter().filter(|a| a.name == expected && !a.name.contains("_no-plugin"));
    let asset = matches.next().ok_or_else(|| format!("No release asset matches the current platform: {expected}"))?;
    if matches.next().is_some() { return Err(format!("Multiple release assets match: {expected}")); }
    Ok(asset)
}

pub fn core_release_asset_name(version: &str, platform: &CorePlatform) -> String {
    let version = normalize_version(version);
    format!("CLIProxyAPI_{}_{}_{}.{}", version.trim_start_matches('v'), platform.asset_os, platform.asset_arch, platform.archive_kind)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_asset(
    client: &reqwest::Client, asset: &GithubAsset, url: &str, archive_path: &Path,
    window: &AppHandle, state: &CoreDownloadState, token: &CancellationToken,
) -> Result<DownloadedArchive, String> {
    let result = download_asset_inner(client, url, archive_path, asset.size, asset.digest.as_deref(), window, state, token).await;
    if result.is_err() { let _ = fs::remove_file(archive_path); }
    result.map_err(|error| format!("{} kernel download failed: {error}", core_download_source_name(url)))
}

pub fn core_download_source_name(url: &str) -> String {
    let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string));
    match host.as_deref() {
        Some("gh-proxy.com") => "gh-proxy.com",
        Some("ghfast.top") => "ghfast.top",
        Some(h) if h == "api.gitcode.com" || h.ends_with(".gitcode.com") => "GitCode",
        Some("github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com") | None => "GitHub",
        Some(host) => host,
    }
    .to_string()
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_asset_inner(
    client: &reqwest::Client, url: &str, archive_path: &Path, expected_total: Option<u64>,
    expected_digest: Option<&str>, window: &AppHandle, state: &CoreDownloadState, token: &CancellationToken,
) -> Result<DownloadedArchive, String> {
    state.progress(window, "Preparing download", 0, expected_total, true);
    ensure_not_cancelled(token, Some(archive_path))?;
    let request = client.get(url).header(reqwest::header::USER_AGENT, cpa_user_agent()).send();
    let response = tokio::select! {
        response = request => response.ctx("Failed to download kernel archive")?,
        _ = token.cancelled() => return Err("Download canceled".to_string()),
    }
    .error_for_status().ctx("Download URL returned an error status")?;
    let total = expected_total.or_else(|| response.content_length());
    let mut stream = response.bytes_stream();
    let mut file = io::BufWriter::with_capacity(IO_BUFFER_CAPACITY, File::create(archive_path).ctx("Failed to create kernel archive")?);
    let (mut downloaded, mut hasher, mut progress) = (0_u64, Sha256::new(), crate::progress::ProgressThrottle::default());
    while let Some(chunk) = tokio::select! {
        chunk = stream.next() => chunk,
        _ = token.cancelled() => return Err("Download canceled".to_string()),
    } {
        ensure_not_cancelled(token, Some(archive_path))?;
        let chunk = chunk.ctx("Failed to read download data")?;
        file.write_all(&chunk).ctx("Failed to save download data")?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        if progress.ready(Instant::now(), total == Some(downloaded)) {
            state.progress(window, "Downloading", downloaded, total, true);
        }
    }
    state.progress(window, "Downloading", downloaded, total, true);
    file.flush().ctx("Failed to flush kernel archive")?;
    ensure_not_cancelled(token, Some(archive_path))?;
    let sha256 = format!("{:x}", hasher.finalize());
    validate_download_metadata(downloaded, expected_total, &sha256, expected_digest)?;
    Ok(DownloadedArchive { size: downloaded, sha256 })
}

pub(crate) fn ensure_not_cancelled(token: &CancellationToken, archive_path: Option<&Path>) -> Result<(), String> {
    if token.is_cancelled() {
        if let Some(path) = archive_path { let _ = fs::remove_file(path); }
        return Err("Download canceled".to_string());
    }
    Ok(())
}

pub fn current_core_platform() -> Result<CorePlatform, String> {
    let (os, arch) = (env::consts::OS, env::consts::ARCH);
    let (asset_os, archive_kind) = match os {
        "linux" => ("linux", "tar.gz"),
        "macos" => ("darwin", "tar.gz"),
        "windows" => ("windows", "zip"),
        other => return Err(format!("Unsupported operating system: {other}")),
    };
    let asset_arch = match arch {
        "x86_64" => "amd64",
        "aarch64" => "aarch64",
        other => return Err(format!("Unsupported CPU architecture: {other}")),
    };
    Ok(CorePlatform { os: os.into(), arch: arch.into(), asset_os: asset_os.into(), asset_arch: asset_arch.into(), archive_kind: archive_kind.into() })
}

pub fn current_core_status(process_state: Option<&CoreProcessState>, management_port: Option<u16>) -> Result<CoreStatus, String> {
    let install_dir = core_install_dir()?;
    let binary_path = find_core_binary(&install_dir);
    let installed = binary_path.is_some();
    let starting = process_state.is_some_and(CoreProcessState::is_starting);
    let managed_pid = process_state.and_then(|s| s.managed_pid());
    let port_open = management_port.map(is_management_port_open);
    let process_id = match managed_pid {
        Some(pid) => Some(pid),
        None if port_open.unwrap_or(true) => binary_path.as_ref().and_then(|p| find_core_process_ids(p).first().copied()),
        None => None,
    };
    // Keep tracked PID running even if a single port probe misses; probe only gates untracked discovery.
    let running = process_id.is_some();
    let message = if starting { "CPA kernel is starting" }
        else if !installed { "CPA kernel is not installed. Install the latest version first" }
        else if running { "CPA kernel is running" }
        else { "CPA kernel is installed but not running" };
    Ok(CoreStatus {
        installed,
        running,
        ready: running && port_open.unwrap_or(true),
        starting,
        recovery: process_state.and_then(|s| s.recovery.status()),
        managed: managed_pid.is_some(),
        process_id,
        current_version: read_core_metadata(&install_dir).map(|m| m.version),
        install_dir: path_to_string(&install_dir),
        binary_path: binary_path.map(|p| path_to_string(&p)),
        message: message.to_string(),
    })
}

pub(crate) fn is_management_port_open(port: u16) -> bool {
    let listen_host = cached_core_config_meta().map(|m| m.host.clone()).unwrap_or_else(|_| "127.0.0.1".to_string());
    let Ok(address) = core_management_address(&listen_host, port) else { return false };
    retry_core_operation(3, Duration::from_millis(50), || TcpStream::connect_timeout(&address, Duration::from_millis(150))).is_ok()
}

fn core_management_address(listen_host: &str, port: u16) -> Result<SocketAddr, String> {
    let host = core_connect_host(listen_host);
    let ip = if host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        host.parse::<IpAddr>().map_err(|_| format!("Invalid core listen IP: {listen_host}"))?
    };
    Ok(SocketAddr::new(ip, port))
}

#[derive(Debug)]
pub(crate) enum CoreStartupFailure {
    ShuttingDown,
    Exited(std::process::ExitStatus),
    Spawn(String),
    StatusCheck(io::Error),
}

impl CoreStartupFailure {
    fn child_has_exited(&self) -> bool { matches!(self, Self::Exited(_)) }
    #[cfg(target_os = "macos")]
    fn was_killed_by_sigkill(&self) -> bool {
        use std::os::unix::process::ExitStatusExt;
        matches!(self, Self::Exited(s) if s.code().is_none() && s.signal() == Some(libc::SIGKILL))
    }
}

impl std::fmt::Display for CoreStartupFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ShuttingDown => f.write_str("Application is exiting; kernel startup canceled"),
            Self::Exited(s) => write!(f, "CPA kernel exited immediately after startup: {s}"),
            Self::Spawn(e) => f.write_str(e),
            Self::StatusCheck(e) => write!(f, "Failed to check CPA kernel startup status: {e}"),
        }
    }
}

pub fn core_start_log_path(install_dir: &Path, auth_dir: &str) -> Result<PathBuf, String> {
    Ok(core_logs_dir_path(auth_dir, install_dir)?.join("core-start-output.log"))
}

pub(crate) fn core_start_stdio(log_path: &Path) -> io::Result<(Stdio, Stdio)> {
    if let Some(parent) = log_path.parent() { fs::create_dir_all(parent)?; }
    writeln!(File::options().append(true).create(true).open(log_path)?, "\n===== CPA kernel startup {} =====", unix_now())?;
    Ok((Stdio::from(File::options().append(true).open(log_path)?), Stdio::from(File::options().append(true).create(true).open(log_path)?)))
}

struct CoreStartAttemptFailure {
    failure: CoreStartupFailure,
    log_error: Option<String>,
}

// Read only configuration diagnostics from the latest attempt, never the full startup log.
fn startup_config_diagnostic(log_path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = File::open(log_path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(32768))).ok()?;
    let mut bytes = Vec::new();
    file.take(32768).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let (_, attempt) = text.rsplit_once("===== CPA kernel startup ")?;
    let mut lines = attempt.lines();
    let error = lines.find_map(|line| {
        let start = line.find("failed to load config:").or_else(|| line.find("failed to parse config:"))?;
        Some(&line[start..])
    })?;
    let mut detail = error.trim().to_string();
    for line in lines.take(4).map(str::trim).take_while(|line| line.starts_with("line ")) {
        detail.push('\n');
        detail.push_str(line);
    }
    // YAML type errors can echo credential values between backticks.
    let quoted = regex::Regex::new(r"`[^`\n]*(?:`|$)").ok()?;
    let detail = quoted.replace_all(&detail, "[…]");
    Some(format!("{CORE_CONFIG_FILE}: {}", detail.chars().take(1200).collect::<String>()))
}

impl CoreStartAttemptFailure {
    #[cfg(target_os = "macos")]
    fn was_killed_by_sigkill(&self) -> bool { self.failure.was_killed_by_sigkill() }
    fn message(&self, log_path: &Path) -> String {
        let detail = if self.log_error.is_none() && self.failure.child_has_exited() {
            startup_config_diagnostic(log_path)
        } else { None };
        self.message_with_detail(log_path, detail.as_deref())
    }
    fn message_with_detail(&self, log_path: &Path, detail: Option<&str>) -> String {
        let error = match detail { Some(d) => format!("{}；{d}", self.failure), None => self.failure.to_string() };
        match self.log_error.as_deref() {
            Some(log_err) => format!("{error}; failed to write startup log {}: {log_err}", path_to_string(log_path)),
            None => format!("{error}; startup log: {}", path_to_string(log_path)),
        }
    }
}

fn start_core_process_once(
    process_state: &CoreProcessState, binary_path: &Path, config_path: &str,
    install_dir: &Path, log_path: &Path, management_address: SocketAddr,
) -> Result<CoreChild, CoreStartAttemptFailure> {
    let mut command = Command::new(binary_path);
    command.args(["-config", config_path]).current_dir(install_dir).stdin(Stdio::null());
    let log_error = match core_start_stdio(log_path) {
        Ok((stdout, stderr)) => { command.stdout(stdout).stderr(stderr); None }
        Err(error) => { command.stdout(Stdio::null()).stderr(Stdio::null()); Some(error.to_string()) }
    };
    configure_background_command(&mut command);
    for var in PROXY_ENV_VARS { command.env_remove(var); }
    let mut child = spawn_core_child(command)
        .map_err(|e| CoreStartAttemptFailure { failure: CoreStartupFailure::Spawn(e), log_error: log_error.clone() })?;
    match wait_for_core_management_port(&mut child, management_address, process_state) {
        Ok(()) => Ok(child),
        Err(failure) => {
            if !failure.child_has_exited() { let _ = terminate_child(&mut child); }
            Err(CoreStartAttemptFailure { failure, log_error })
        }
    }
}

pub(crate) fn start_core_process_inner(process_state: &CoreProcessState, gui_config: &GuiConfigFile) -> Result<(), String> {
    process_state.ensure_active()?;
    let mut resolved = gui_config.clone();
    resolved.proxy_url = network_proxy::resolve(gui_config);
    let gui_config = &resolved;
    let install_dir = core_install_dir()?;
    if !gui_config.auth_dir.trim().is_empty() {
        let auth_dir = auth_dir_path_for_core(&gui_config.auth_dir, &install_dir)?;
        fs::create_dir_all(&auth_dir).ctx_path("Failed to create credentials directory", &auth_dir)?;
    }
    let binary_path = find_core_binary(&install_dir)
        .ok_or_else(|| "CPA kernel is not installed. Install the latest version first".to_string())?;
    let existing = find_core_process_ids(&binary_path);
    if process_state.managed_pid().is_some() || !existing.is_empty() {
        if !existing.is_empty() { process_state.adopt_process_ids(&binary_path, existing)?; }
        return Err("CPA kernel is already running".to_string());
    }
    let config_path = path_to_string(&merge_core_config_for_start(&install_dir, gui_config)?);
    let effective = read_installed_core_config_settings()?;
    let management_addr = core_management_address(&effective.host, effective.port)?;
    if !wait_for_core_port_release(management_addr) {
        return Err(format!("Port {} is in use by another program. Change the port and try again", effective.port));
    }
    let log_path = core_start_log_path(&install_dir, &gui_config.auth_dir)?;
    let start_once = || start_core_process_once(process_state, &binary_path, &config_path, &install_dir, &log_path, management_addr);

    #[cfg(target_os = "macos")]
    let child = match start_once() {
        Ok(child) => child,
        Err(failure) if failure.was_killed_by_sigkill() => {
            if let Err(heal) = rematerialize_core_binary(&binary_path) {
                return Err(failure.message_with_detail(&log_path, Some(&format!("Failed to automatically repair CPA kernel files: {heal}"))));
            }
            match start_once() {
                Ok(child) => child,
                Err(f) if f.was_killed_by_sigkill() => return Err(f.message_with_detail(&log_path, Some("The system terminated the CPA kernel again. Reinstall the kernel and try again"))),
                Err(f) => return Err(f.message(&log_path)),
            }
        }
        Err(failure) => return Err(failure.message(&log_path)),
    };
    #[cfg(not(target_os = "macos"))]
    let child = start_once().map_err(|failure| failure.message(&log_path))?;

    process_state.store_child(child)?;
    process_state.set_active_endpoint(effective.host, effective.port);
    Ok(())
}

pub(crate) fn wait_for_core_port_release(address: SocketAddr) -> bool {
    retry_core_operation(3, Duration::from_millis(200), || {
        if TcpStream::connect_timeout(&address, Duration::from_millis(250)).is_ok() { Err(()) } else { Ok(()) }
    }).is_ok()
}

pub fn retry_core_operation<T, E>(attempts: usize, delay: Duration, mut operation: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    for _ in 1..attempts {
        if let Ok(value) = operation() { return Ok(value); }
        thread::sleep(delay);
    }
    operation()
}

pub(crate) fn wait_for_core_management_port(child: &mut Child, address: SocketAddr, process_state: &CoreProcessState) -> Result<(), CoreStartupFailure> {
    loop {
        if process_state.is_shutting_down() { return Err(CoreStartupFailure::ShuttingDown); }
        if let Some(status) = child.try_wait().map_err(CoreStartupFailure::StatusCheck)? { return Err(CoreStartupFailure::Exited(status)); }
        if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_ok() { return Ok(()); }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod core_startup_tests {
    use super::*;

    #[test]
    fn startup_diagnostic_ignores_earlier_attempts_and_unrelated_log_lines() {
        let path = std::env::temp_dir().join(format!("ecpa-start-test-{}.log", std::process::id()));
        let old = "===== CPA kernel startup 1 =====\nfailed to load config: old failure\n===== CPA kernel startup 2 =====\n";
        fs::write(&path, old).unwrap();
        assert_eq!(startup_config_diagnostic(&path), None);
        fs::write(&path, format!("{old}failed to load config: yaml: unmarshal errors:\n  line 18: expected integer\nunrelated output")).unwrap();
        assert_eq!(startup_config_diagnostic(&path).as_deref(), Some("config.yaml: failed to load config: yaml: unmarshal errors:\nline 18: expected integer"));
        fs::write(&path, format!("{old}[error] [main.go:598] failed to load config: yaml: unmarshal errors:\n  line 4: cannot unmarshal !!str `private-value` into int")).unwrap();
        assert_eq!(startup_config_diagnostic(&path).as_deref(), Some("config.yaml: failed to load config: yaml: unmarshal errors:\nline 4: cannot unmarshal !!str […] into int"));
        fs::remove_file(path).unwrap();
    }

    const SLOW_STARTUP_DELAY: Duration = Duration::from_secs(14);

    #[test]
    #[ignore]
    fn core_startup_sleep_helper() { thread::sleep(Duration::from_secs(180)); }

    fn spawn_sleep_child() -> CoreChild {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--ignored", "--exact", "core_runtime::core_startup_tests::core_startup_sleep_helper", "--nocapture"])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        spawn_core_child(command).unwrap()
    }

    #[test]
    fn exiting_during_core_startup_cancels_the_port_wait() {
        let state = std::sync::Arc::new(CoreProcessState::new(true));
        let mut child = spawn_sleep_child();
        let pid = child.id();
        let exiting = state.clone();
        let exit = thread::spawn(move || { thread::sleep(Duration::from_millis(100)); exiting.shutting_down.store(true, Ordering::Release); });
        let started = Instant::now();
        let result = wait_for_core_management_port(&mut child, SocketAddr::from(([127, 0, 0, 1], 0)), &state);
        drop(child);
        exit.join().unwrap();
        assert!(matches!(result, Err(CoreStartupFailure::ShuttingDown)) && started.elapsed() < Duration::from_secs(2) && !is_process_alive(pid));
    }

    #[test]
    fn kernel_exit_during_startup_is_reported_without_waiting() {
        let state = CoreProcessState::new(false);
        let mut child = spawn_sleep_child();
        thread::sleep(Duration::from_millis(200));
        terminate_child(&mut child).unwrap();
        let started = Instant::now();
        let result = wait_for_core_management_port(&mut child, SocketAddr::from(([127, 0, 0, 1], 0)), &state);
        assert!(matches!(result, Err(CoreStartupFailure::Exited(_))) && started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn slow_kernel_startup_keeps_waiting_until_the_kernel_is_ready() {
        let state = std::sync::Arc::new(CoreProcessState::new(false));
        let address = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut child = spawn_sleep_child();
        let wait_state = state.clone();
        let waiter = thread::spawn(move || wait_for_core_management_port(&mut child, address, &wait_state));
        thread::sleep(SLOW_STARTUP_DELAY);
        let bound = std::sync::Arc::new(std::sync::Mutex::new(None));
        let bound_slot = bound.clone();
        let server = thread::spawn(move || {
            let listener = std::net::TcpListener::bind(address).unwrap();
            *bound_slot.lock().unwrap() = Some(listener.local_addr().unwrap());
            let _ = listener.accept();
        });
        let started = Instant::now();
        let result = waiter.join().unwrap();
        assert!(result.is_ok(), "startup wait aborted before readiness: {result:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(server);
        assert!(bound.lock().unwrap().is_some());
    }
}

#[cfg(any(target_os = "linux", test))]
fn configure_child_lifetime(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent_pid = unsafe { libc::getpid() };
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 { return Err(io::Error::last_os_error()); }
                if libc::getppid() != parent_pid {
                    return Err(io::Error::other("EasyCLIProxyAPI exited before the core process started"));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

pub fn configure_background_command(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = command;
}

pub fn configure_networked_command(command: &mut Command, proxy_url: &str) {
    let proxy_url = proxy_url.trim();
    for var in PROXY_ENV_VARS {
        if proxy_url.is_empty() { command.env_remove(var); } else { command.env(var, proxy_url); }
    }
    command.env("NO_PROXY", "localhost,127.0.0.1,::1").env("no_proxy", "localhost,127.0.0.1,::1");
}

pub fn stop_core_process_inner(process_state: &CoreProcessState) -> Result<(), String> { stop_core_processes(process_state, true) }

pub(crate) fn stop_core_processes(process_state: &CoreProcessState, include_untracked: bool) -> Result<(), String> {
    process_state.recovery.cancel();
    process_state.clear_active_endpoint();
    let (mut stopped_any, mut errors) = (false, Vec::new());
    if let Some(mut child) = process_state.take_child() {
        stopped_any = true;
        if let Err(error) = terminate_child(&mut child) { errors.push(error); }
    }
    let mut pids: Vec<u32> = process_state
        .take_adopted_processes()
        .into_iter()
        .filter(|p| process_executable_path(p.process_id).as_deref().is_some_and(|path| executable_paths_match(&p.binary_path, path)))
        .map(|p| p.process_id)
        .collect();
    if let Some(binary) = include_untracked.then(core_install_dir).and_then(Result::ok).and_then(|d| find_core_binary(&d)) {
        pids.extend(find_core_process_ids(&binary));
    }
    pids.sort_unstable();
    pids.dedup();
    for pid in filter_alive(pids) {
        stopped_any = true;
        if let Err(error) = terminate_process_id(pid) { errors.push(error); }
    }
    if !errors.is_empty() { Err(errors.join("；")) }
    else if stopped_any || !include_untracked { Ok(()) }
    else { Err("CPA kernel is not currently running".to_string()) }
}

pub fn core_install_dir() -> Result<PathBuf, String> { core_work_dir("cpa-core") }

pub use ecpa_runtime::{core_base_dir, executable_dir, macos_app_resources_dir, path_to_string, set_data_dir_override};

pub(crate) fn bundled_core_locations(base_dir: &Path, executable_dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut locations = Vec::new();
    let mut push = |dir: &Path| locations.push((dir.join(CORE_VERSION_FILE), dir.join("cpa-core")));
    if let Some(res) = macos_app_resources_dir(executable_dir) { push(&res); }
    push(base_dir);
    if executable_dir != base_dir { push(executable_dir); }
    if let Some(root) = source_project_root(executable_dir).filter(|r| r != base_dir) { push(&root); }
    locations
}

fn bundled_core_entry(version: String, asset_name: String, archive_path: PathBuf) -> Result<(BundledCoreInfo, PathBuf), String> {
    let size_bytes = fs::metadata(&archive_path).ctx("Failed to read bundled kernel information")?.len();
    Ok((BundledCoreInfo { version, asset_name, size_bytes }, archive_path))
}

pub(crate) fn bundled_core_archive() -> Result<Option<(BundledCoreInfo, PathBuf)>, String> {
    let platform = current_core_platform()?;
    let locations = bundled_core_locations(&core_base_dir()?, &executable_dir()?);
    if let Some(version) = locations.iter().find_map(|(vp, _)| {
        fs::read_to_string(vp).ok().map(|v| normalize_version(v.trim())).filter(|v| v != "v")
    }) {
        let asset_name = core_release_asset_name(&version, &platform);
        return locations.iter().map(|(_, dir)| dir.join(&asset_name)).find(|p| p.is_file())
            .map(|p| bundled_core_entry(version, asset_name, p)).transpose();
    }
    let suffix = format!("_{}_{}.{}", platform.asset_os, platform.asset_arch, platform.archive_kind);
    let mut matches = Vec::new();
    for (_, archive_dir) in &locations {
        if !archive_dir.is_dir() { continue; }
        for entry in fs::read_dir(archive_dir).ctx("Failed to read bundled kernel directory")?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.path().is_file() || name.contains("_no-plugin") { continue; }
            let Some(version) = name.strip_prefix("CLIProxyAPI_").and_then(|v| v.strip_suffix(&suffix)) else { continue };
            let version = normalize_version(version);
            if !matches.iter().any(|(existing, _, _)| existing == &version) { matches.push((version, name, entry.path())); }
        }
    }
    matches.sort_by(|l, r| l.0.cmp(&r.0));
    if matches.len() > 1 {
        return Err(format!("Multiple bundled kernels match the current platform. Specify a release version in {CORE_VERSION_FILE}"));
    }
    matches.pop().map(|(v, n, p)| bundled_core_entry(v, n, p)).transpose()
}

pub(crate) fn source_project_root(start: &Path) -> Option<PathBuf> {
    start.ancestors().find_map(|dir| (dir.join("package.json").is_file() && dir.join("src-tauri").is_dir()).then(|| dir.to_path_buf()))
}

pub(crate) fn preserve_bundled_core_assets(source_dir: &Path, target_dir: &Path) -> Result<(), String> {
    if !source_dir.is_dir() { return Ok(()); }
    for entry in fs::read_dir(source_dir).ctx("Failed to read bundled kernel file")?.flatten() {
        let path = entry.path();
        if !path.is_file() { continue; }
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_archive = name.starts_with("CLIProxyAPI_") && (name.ends_with(".tar.gz") || name.ends_with(".zip")) && !name.contains("_no-plugin");
        if is_archive || name == CORE_CHECKSUMS_FILE {
            fs::copy(&path, target_dir.join(&name)).ctx(&format!("Failed to preserve bundled kernel file {name}"))?;
        }
    }
    Ok(())
}

pub(crate) fn preserve_selected_bundled_core_asset(archive_path: &Path, target_dir: &Path) -> Result<(), String> {
    let archive_name = archive_path.file_name().ok_or_else(|| "Invalid bundled kernel archive filename".to_string())?;
    fs::copy(archive_path, target_dir.join(archive_name)).ctx("Failed to preserve selected bundled kernel archive")?;
    if let Some(checksums) = archive_path.parent().map(|d| d.join(CORE_CHECKSUMS_FILE)).filter(|p| p.is_file()) {
        fs::copy(&checksums, target_dir.join(CORE_CHECKSUMS_FILE)).ctx("Failed to preserve bundled kernel checksum file")?;
    }
    Ok(())
}

fn parse_yaml_doc(raw: &str, err: &str) -> Result<serde_norway::Value, String> {
    serde_norway::from_str::<serde_norway::Value>(raw).ctx(err)
}

pub fn migrate_core_config_for_update(source_dir: &Path, target_dir: &Path) -> Result<(), String> {
    if !source_dir.is_dir() { return Ok(()); }
    let old_path = source_dir.join(CORE_CONFIG_FILE);
    let old_config = match fs::read_to_string(&old_path) {
        Ok(content) => content,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).ctx_path("Failed to read legacy kernel configuration; update canceled to prevent configuration loss", &old_path),
    };
    let tpl_path = target_dir.join(CORE_EXAMPLE_CONFIG_FILE);
    if !tpl_path.is_file() {
        return Err(format!("New kernel is missing a configuration template; update canceled: {}", path_to_string(&tpl_path)));
    }
    let template = fs::read_to_string(&tpl_path).ctx_path("Failed to read new kernel configuration template", &tpl_path)?;
    let old_doc = parse_yaml_doc(&old_config, "Failed to parse existing kernel configuration; update canceled to prevent configuration loss")?;
    if !old_doc.is_mapping() {
        return Err("Existing kernel configuration root must be a YAML mapping; update canceled".to_string());
    }
    let tpl_doc = parse_yaml_doc(&template, "Failed to parse new kernel configuration template")?;
    let migrated = if (core_config_declares_v8(&tpl_doc) || core_config_uses_v8(&tpl_doc)) && !core_config_declares_v8(&old_doc) {
        migrate_legacy_core_config_to_v8(&template, &old_config)?
    } else if core_config_uses_v8(&tpl_doc) {
        old_config
    } else {
        merge_core_config_fields(&template, Some(&old_config))?
    };
    let config_path = target_dir.join(CORE_CONFIG_FILE);
    fs::write(&config_path, migrated).ctx_path("Failed to write migrated new kernel configuration", &config_path)
}

pub(crate) fn validate_bundled_core_checksum(archive_path: &Path) -> Result<(), String> {
    let checksums_path = archive_path.parent().ok_or_else(|| "Bundled kernel archive has no parent directory".to_string())?.join(CORE_CHECKSUMS_FILE);
    if !checksums_path.is_file() { return Ok(()); }
    let archive_name = archive_path.file_name().and_then(|v| v.to_str()).ok_or_else(|| "Invalid bundled kernel archive filename".to_string())?;
    let checksums = fs::read_to_string(&checksums_path).ctx("Failed to read bundled kernel checksum file")?;
    if let Some(expected) = checksums.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let (digest, name) = (fields.next()?, fields.next()?.trim_start_matches('*'));
        (name == archive_name && digest.len() == 64).then(|| digest.to_ascii_lowercase())
    }) {
        if sha256_file(archive_path)? != expected {
            return Err("Bundled kernel archive SHA-256 verification failed".to_string());
        }
    }
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).ctx("Failed to open checksum file")?;
    let (mut hasher, mut buf) = (Sha256::new(), [0_u8; 64 * 1024]);
    loop {
        let read = file.read(&mut buf).ctx("Failed to read checksum file")?;
        if read == 0 { break; }
        hasher.update(&buf[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn read_core_metadata(install_dir: &Path) -> Option<CoreMetadata> {
    serde_json::from_str(&fs::read_to_string(install_dir.join(CORE_METADATA_FILE)).ok()?).ok()
}

pub(crate) fn write_core_metadata(install_dir: &Path, metadata: &CoreMetadata) -> Result<(), String> {
    let content = serde_json::to_string_pretty(metadata).ctx("Failed to generate kernel metadata")?;
    fs::write(install_dir.join(CORE_METADATA_FILE), content).ctx("Failed to write kernel metadata")
}

pub(crate) fn validate_downloaded_asset(asset: &GithubAsset, downloaded: &DownloadedArchive) -> Result<(), String> {
    validate_download_metadata(downloaded.size, asset.size, &downloaded.sha256, asset.digest.as_deref())
}

pub(crate) fn validate_download_metadata(downloaded: u64, expected_total: Option<u64>, sha256: &str, expected_digest: Option<&str>) -> Result<(), String> {
    if let Some(exp) = expected_total.filter(|&exp| downloaded != exp) {
        return Err(format!("Download size verification failed: got {downloaded} bytes, expected {exp} bytes"));
    }
    if let Some(exp) = expected_digest.map(|d| d.strip_prefix("sha256:").unwrap_or(d).to_ascii_lowercase()).filter(|d| !d.is_empty()) {
        if sha256 != exp { return Err("Downloaded file SHA-256 verification failed".to_string()); }
    }
    Ok(())
}

pub fn cleanup_core_work_dirs() -> Result<(), String> {
    let base_dir = core_base_dir()?;
    let mut last_error = None;
    for name in ["cpa-core.staging", "cpa-core.download"] {
        let path = base_dir.join(name);
        if path.exists() {
            if let Err(err) = fs::remove_dir_all(&path).ctx_path("Failed to clean up temporary directory", &path) {
                last_error = Some(err);
            }
        }
    }
    last_error.map_or(Ok(()), Err)
}

pub(crate) fn unix_now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

pub fn normalize_version(version: &str) -> String {
    let version = version.trim();
    if version.starts_with('v') { version.to_string() } else { format!("v{version}") }
}

fn filter_alive(pids: Vec<u32>) -> Vec<u32> { pids.into_iter().filter(|&pid| is_process_alive(pid)).collect() }

pub(crate) fn is_core_running(binary_path: &Path) -> bool { !find_core_process_ids(binary_path).is_empty() }

pub(crate) fn find_core_process_ids(binary_path: &Path) -> Vec<u32> {
    find_candidate_core_process_ids()
        .into_iter()
        .filter(|&pid| process_executable_path(pid).as_deref().is_some_and(|p| executable_paths_match(binary_path, p)))
        .collect()
}

pub fn executable_paths_match(expected: &Path, actual: &Path) -> bool {
    let expected = fs::canonicalize(expected).unwrap_or_else(|_| expected.to_path_buf());
    let actual = fs::canonicalize(actual).unwrap_or_else(|_| actual.to_path_buf());
    #[cfg(windows)]
    { path_to_string(&expected).eq_ignore_ascii_case(&path_to_string(&actual)) }
    #[cfg(not(windows))]
    { expected == actual }
}

#[cfg(all(not(target_os = "linux"), target_os = "windows"))]
pub(crate) fn find_candidate_core_process_ids() -> Vec<u32> {
    use std::{ffi::OsString, mem, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
    };
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE { return Vec::new(); }
    let mut entry = unsafe { mem::zeroed::<PROCESSENTRY32W>() };
    entry.dwSize = mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut pids = Vec::new();
    if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
        loop {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            if entry.th32ProcessID != 0 && OsString::from_wide(&entry.szExeFile[..len]).to_string_lossy().eq_ignore_ascii_case(core_binary_name()) {
                pids.push(entry.th32ProcessID);
            }
            if unsafe { Process32NextW(snapshot, &mut entry) } == 0 { break; }
        }
    }
    unsafe { CloseHandle(snapshot) };
    pids
}

#[cfg(target_os = "linux")]
pub(crate) fn find_candidate_core_process_ids() -> Vec<u32> {
    let target = core_binary_name();
    let Ok(entries) = fs::read_dir("/proc") else { return Vec::new() };
    entries.flatten().filter_map(|entry| {
        let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
        fs::read_to_string(entry.path().join("comm")).is_ok_and(|c| c.trim_end() == target).then_some(pid)
    }).collect()
}

#[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
pub(crate) fn find_candidate_core_process_ids() -> Vec<u32> {
    Command::new("pgrep").args(["-x", core_binary_name()]).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.trim().parse::<u32>().ok()).collect())
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
pub fn process_executable_path(process_id: u32) -> Option<PathBuf> { fs::read_link(format!("/proc/{process_id}/exe")).ok() }

#[cfg(target_os = "macos")]
pub fn process_executable_path(process_id: u32) -> Option<PathBuf> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    extern "C" { fn proc_pidpath(pid: i32, buffer: *mut std::ffi::c_void, buffer_size: u32) -> i32; }
    let mut buf = vec![0_u8; 4096];
    let len = unsafe { proc_pidpath(process_id.try_into().ok()?, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len <= 0 { return None; }
    buf.truncate(len as usize);
    Some(PathBuf::from(OsString::from_vec(buf)))
}

#[cfg(windows)]
pub fn process_executable_path(process_id: u32) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if handle.is_null() { return None; }
    let (mut buf, mut len) = (vec![0_u16; 32_768], 32_768_u32);
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
    unsafe { CloseHandle(handle as HANDLE) };
    if ok == 0 { return None; }
    buf.truncate(len as usize);
    Some(PathBuf::from(OsString::from_wide(&buf)))
}

pub(crate) fn core_processes_ready(process_ids: &[u32], address: SocketAddr) -> bool {
    process_ids.iter().any(|&pid| is_process_alive(pid)) && TcpStream::connect_timeout(&address, Duration::from_millis(250)).is_ok()
}

pub(crate) fn adopt_existing_core_processes(process_state: &CoreProcessState, config: &GuiConfigFile, preserve_core: bool) -> Result<Vec<u32>, String> {
    let Some(binary_path) = find_core_binary(&core_install_dir()?) else {
        process_state.clear_adopted_processes()?;
        return Ok(Vec::new());
    };
    let pids = filter_alive(find_core_process_ids(&binary_path));
    if !pids.is_empty() {
        let address = core_management_address(&config.host, config.port)?;
        let ready = retry_core_operation(3, Duration::from_millis(400), || {
            process_state.ensure_active()?;
            if core_processes_ready(&pids, address) { Ok(()) } else { Err("CPA kernel is not ready for adoption".to_string()) }
        });
        if ready.is_err() && !preserve_core {
            process_state.adopt_process_ids(&binary_path, pids)?;
            stop_core_process_inner(process_state)?;
            return Ok(Vec::new());
        }
    }
    process_state.adopt_process_ids(&binary_path, pids.clone())?;
    let alive = filter_alive(pids);
    if alive.is_empty() {
        process_state.clear_active_endpoint();
    } else {
        let (host, port) = read_installed_core_config_settings().map(|s| (s.host, s.port)).unwrap_or_else(|_| (config.host.clone(), config.port));
        process_state.set_active_endpoint(host, port);
    }
    Ok(alive)
}

pub fn prepare_core_for_app_update(process_state: &CoreProcessState) -> Result<(), String> {
    let _guard = lock_core_operation(process_state)?;
    if let Some(child) = process_state.child.lock().map_err(|e| e.to_string())?.as_mut() {
        child.detach_for_update()?;
    }
    process_state.preserve_on_exit.store(true, Ordering::Release);
    Ok(())
}

#[cfg(windows)]
unsafe fn set_windows_job_limit_flags(job: windows_sys::Win32::Foundation::HANDLE, limit_flags: u32) -> io::Result<()> {
    use windows_sys::Win32::System::JobObjects::{
        JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    };
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
    info.BasicLimitInformation.LimitFlags = limit_flags;
    if SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32) == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl CoreChild {
    pub(crate) fn detach_for_update(&mut self) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        return Err("Updating without restarting the kernel is not supported on Linux".to_string());
        #[cfg(windows)]
        unsafe { set_windows_job_limit_flags(self.job as windows_sys::Win32::Foundation::HANDLE, 0).ctx("Failed to preserve the running kernel")?; }
        #[cfg(not(target_os = "linux"))]
        { self.detached = true; Ok(()) }
    }
}

pub(crate) fn shutdown_managed_core(process_state: &CoreProcessState, gui_config_state: &GuiConfigState) {
    let was_running = process_state.managed_pid().is_some()
        || core_install_dir().ok().and_then(|d| find_core_binary(&d)).is_some_and(|b| is_core_running(&b));
    if was_running && !process_state.preserve_on_exit.load(Ordering::Acquire) {
        if let Err(error) = stop_core_process_inner(process_state) { eprintln!("Failed to stop CPA kernel on exit: {error}"); }
    }
    if let Err(error) = gui_config_state.set_run_on_startup(was_running) { eprintln!("Failed to save kernel state before exit: {error}"); }
}

#[cfg(windows)]
pub fn attach_child_to_windows_job(child: &Child) -> Result<isize, String> {
    use std::{os::windows::io::AsRawHandle, ptr};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE},
    };
    unsafe {
        let job = CreateJobObjectW(ptr::null(), ptr::null());
        if job.is_null() { return Err(format!("Failed to create CPA kernel process job: {}", io::Error::last_os_error())); }
        if let Err(error) = set_windows_job_limit_flags(job, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) {
            CloseHandle(job);
            return Err(format!("Failed to configure CPA kernel process job: {error}"));
        }
        if AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
            let error = io::Error::last_os_error();
            CloseHandle(job);
            return Err(format!("Failed to manage CPA kernel child process: {error}"));
        }
        Ok(job as isize)
    }
}

#[cfg(windows)]
pub fn close_windows_handle(handle: isize) {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    unsafe { CloseHandle(handle as HANDLE) };
}

#[cfg(not(windows))]
fn poll_until_exited(mut is_exited: impl FnMut() -> Result<bool, String>) -> Result<bool, String> {
    for _ in 0..20 {
        if is_exited()? { return Ok(true); }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(false)
}

pub fn terminate_child(child: &mut Child) -> Result<(), String> {
    if child.try_wait().ctx("Failed to check CPA kernel process status")?.is_some() { return Ok(()); }
    #[cfg(windows)]
    {
        child.kill().ctx("Failed to stop CPA kernel process")?;
        child.wait().ctx("Failed while waiting for CPA kernel process to exit")?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        send_process_signal(child.id(), "TERM")?;
        if poll_until_exited(|| Ok(child.try_wait().ctx("Failed to check CPA kernel process status")?.is_some()))? { return Ok(()); }
        child.kill().ctx("Failed to force-stop CPA kernel process")?;
        child.wait().ctx("Failed while waiting for CPA kernel process to exit")?;
        Ok(())
    }
}

pub(crate) fn terminate_process_id(process_id: u32) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{
            Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
        };
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, process_id) };
        if handle.is_null() {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) { return Ok(()); }
            return Err(format!("Failed to open CPA kernel process: PID {process_id}: {error}"));
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let raw_handle = handle.as_raw_handle();
        if unsafe { WaitForSingleObject(raw_handle, 0) } == WAIT_OBJECT_0 { return Ok(()); }
        let mut command = Command::new("taskkill");
        command.args(["/PID", &process_id.to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        configure_background_command(&mut command);
        let status = command.status().ctx("Failed to stop CPA kernel process")?;
        match unsafe { WaitForSingleObject(raw_handle, if status.success() { 10_000 } else { 0 }) } {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_TIMEOUT => Err(format!("CPA kernel process did not exit: PID {process_id}")),
            _ => Err(format!("Failed while waiting for CPA kernel process to exit: PID {process_id}: {}", io::Error::last_os_error())),
        }
    }
    #[cfg(not(windows))]
    {
        send_process_signal(process_id, "TERM")?;
        if poll_until_exited(|| Ok(!is_process_alive(process_id)))? { return Ok(()); }
        send_process_signal(process_id, "KILL")
    }
}

#[cfg(unix)]
pub(crate) fn send_process_signal(process_id: u32, signal: &str) -> Result<(), String> {
    let pid = libc::pid_t::try_from(process_id).ok().filter(|&p| p > 0)
        .ok_or_else(|| format!("Failed to send process signal: PID {process_id}"))?;
    let sig = match signal {
        "TERM" | "SIGTERM" => libc::SIGTERM,
        "KILL" | "SIGKILL" => libc::SIGKILL,
        "INT" | "SIGINT" => libc::SIGINT,
        "HUP" | "SIGHUP" => libc::SIGHUP,
        other => other.parse::<libc::c_int>().map_err(|_| format!("Unsupported process signal: {other}"))?,
    };
    if unsafe { libc::kill(pid, sig) } == 0 { Ok(()) } else { Err(format!("Failed to send process signal: PID {process_id}")) }
}

#[cfg(all(not(windows), not(unix)))]
pub(crate) fn send_process_signal(process_id: u32, signal: &str) -> Result<(), String> {
    let status = Command::new("kill").args([format!("-{signal}"), process_id.to_string()]).status().ctx("Failed to send process signal")?;
    if status.success() { Ok(()) } else { Err(format!("Failed to send process signal: PID {process_id}")) }
}

#[cfg(windows)]
pub fn is_process_alive(process_id: u32) -> bool {
    use windows_sys::Win32::{Foundation::{CloseHandle, WAIT_TIMEOUT}, System::Threading::{OpenProcess, WaitForSingleObject}};
    let handle = unsafe { OpenProcess(0x0010_0000, 0, process_id) };
    if handle.is_null() { return false; }
    let result = unsafe { WaitForSingleObject(handle, 0) };
    unsafe { CloseHandle(handle) };
    result == WAIT_TIMEOUT
}

#[cfg(unix)]
pub fn is_process_alive(process_id: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(process_id) else { return false };
    pid > 0 && unsafe { libc::kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

#[cfg(all(not(windows), not(unix)))]
pub fn is_process_alive(process_id: u32) -> bool {
    Command::new("kill").args(["-0", &process_id.to_string()]).status().is_ok_and(|s| s.success())
}

pub(crate) fn reset_dir(path: &Path) -> Result<(), String> {
    if path.exists() { fs::remove_dir_all(path).ctx_path("Failed to clean up directory", path)?; }
    fs::create_dir_all(path).ctx_path("Failed to create directory", path)
}

const ROLLBACK_FILES_DIR: &str = "files";
const ROLLBACK_ADDED_FILES: &str = "added-files.txt";

fn rollback_dir_exists(rollback_dir: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(rollback_dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).ctx_path("Failed to inspect kernel rollback backup", rollback_dir),
        Ok(_) => Ok(true),
    }
}

/// Retain an interrupted update's backup before starting another transaction.
pub(crate) fn archive_previous_core_rollback(rollback_dir: &Path) -> Result<Option<PathBuf>, String> {
    if !rollback_dir_exists(rollback_dir)? { return Ok(None); }
    let history = rollback_dir.with_file_name("cpa-core.rollback-history");
    let archive_err = |e: io::Error| format!(
        "Failed to archive previous kernel rollback backup {}: {e}. The backup has been preserved; move it to a safe location before retrying the update",
        path_to_string(rollback_dir)
    );
    fs::create_dir_all(&history).map_err(&archive_err)?;
    let timestamp = unix_now();
    for seq in 0..10000 {
        let slot = history.join(format!("{timestamp}-{seq}"));
        match fs::create_dir(&slot) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(archive_err(e)),
            Ok(()) => {}
        }
        let archived = slot.join("backup");
        if let Err(e) = fs::rename(rollback_dir, &archived) {
            let _ = fs::remove_dir(&slot);
            return Err(archive_err(e));
        }
        eprintln!("Previous kernel rollback backup preserved at {}", path_to_string(&archived));
        return Ok(Some(archived));
    }
    Err(format!("Could not reserve a unique kernel backup directory in {}", path_to_string(&history)))
}

fn cleanup_completed_core_rollback(rollback_dir: &Path) {
    if let Err(e) = fs::remove_dir_all(rollback_dir) {
        if e.kind() != io::ErrorKind::NotFound {
            eprintln!("Kernel transaction completed, but failed to clean up backup {}: {e}. A subsequent update will archive it before proceeding", path_to_string(rollback_dir));
        }
    }
}

fn collect_relative_files(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).ctx_path("Failed to read directory", dir)? {
        let entry = entry.ctx("Failed to read directory entry")?;
        let path = entry.path();
        if entry.file_type().ctx("Failed to read directory entry type")?.is_dir() {
            collect_relative_files(root, &path, files)?;
        } else {
            files.push(path.strip_prefix(root).ctx("Failed to compute relative path")?.to_path_buf());
        }
    }
    Ok(())
}

/// Backs up installed files that the staged package will overwrite and records added files.
pub(crate) fn backup_core_for_rollback(install_dir: &Path, staging_dir: &Path, rollback_dir: &Path) -> Result<bool, String> {
    if rollback_dir_exists(rollback_dir)? {
        return Err(format!(
            "A previous kernel rollback backup is still present at {}. Restore it or move it to a safe location before retrying the update; it will not be overwritten",
            path_to_string(rollback_dir)
        ));
    }
    let Some(binary_path) = find_core_binary(install_dir) else { return Ok(false) };
    fs::create_dir(rollback_dir).map_err(|e| format!("Failed to create kernel rollback backup {} without overwriting existing files: {e}", path_to_string(rollback_dir)))?;
    let files_dir = rollback_dir.join(ROLLBACK_FILES_DIR);
    let mut staged_files = Vec::new();
    collect_relative_files(staging_dir, staging_dir, &mut staged_files)?;
    let installed_binary = binary_path.strip_prefix(install_dir).ctx("Failed to compute rollback binary relative path")?.to_path_buf();
    if !staged_files.contains(&installed_binary) { staged_files.push(installed_binary); }
    let mut added_files = Vec::new();
    for rel in staged_files {
        let source = install_dir.join(&rel);
        if !source.is_file() {
            added_files.push(path_to_string(&rel));
            continue;
        }
        let target = files_dir.join(&rel);
        if let Some(parent) = target.parent() { fs::create_dir_all(parent).ctx("Failed to create rollback directory")?; }
        copy_core_file_replace(&source, &target)?;
    }
    fs::create_dir_all(&files_dir).ctx("Failed to create rollback directory")?;
    fs::write(rollback_dir.join(ROLLBACK_ADDED_FILES), added_files.join("\n")).ctx("Failed to write rollback file list")?;
    Ok(true)
}

pub(crate) fn restore_core_rollback(install_dir: &Path, rollback_dir: &Path) -> Result<(), String> {
    let files_dir = rollback_dir.join(ROLLBACK_FILES_DIR);
    if !files_dir.is_dir() { return Err(format!("Kernel rollback directory does not exist: {}", path_to_string(rollback_dir))); }
    overlay_directory(&files_dir, install_dir)?;
    for rel in fs::read_to_string(rollback_dir.join(ROLLBACK_ADDED_FILES)).unwrap_or_default().lines().filter(|l| !l.is_empty()) {
        let added = install_dir.join(rel);
        if let Err(err) = fs::remove_file(&added) {
            if err.kind() != io::ErrorKind::NotFound {
                return Err(err).ctx_path("Failed to remove file added by the failed update", &added);
            }
        }
        let mut parent = added.parent();
        while let Some(dir) = parent.filter(|d| *d != install_dir) {
            if fs::remove_dir(dir).is_err() { break; }
            parent = dir.parent();
        }
    }
    cleanup_completed_core_rollback(rollback_dir);
    Ok(())
}

pub(crate) fn apply_staged_core_with_rollback<F: FnOnce() -> Result<(), String>>(
    install_dir: &Path, staging_dir: &Path, rollback_dir: &Path, verify_or_restart: F,
) -> Result<(), String> {
    find_non_empty_core_binary(
        staging_dir, "Staged kernel directory is missing a CPA kernel binary",
        "Failed to read staged kernel binary metadata", "Staged CPA kernel binary is empty",
    )?;
    let had_backup = backup_core_for_rollback(install_dir, staging_dir, rollback_dir)?;
    let rb_fail = |prefix: &str, err: &str| format!(
        "{prefix}; restoring the previous version also failed: {err}. The previous kernel files are kept in {}",
        path_to_string(rollback_dir)
    );
    if let Err(overlay_err) = overlay_install_dir(install_dir, staging_dir) {
        if had_backup {
            if let Err(rb_err) = restore_core_rollback(install_dir, rollback_dir) { return Err(rb_fail(&overlay_err, &rb_err)); }
        }
        return Err(overlay_err);
    }
    match verify_or_restart() {
        Ok(()) => { cleanup_completed_core_rollback(rollback_dir); Ok(()) }
        Err(restart_err) if had_backup => match restore_core_rollback(install_dir, rollback_dir) {
            Ok(()) => Err(format!("Kernel update failed to start and was rolled back to the previous version: {restart_err}")),
            Err(rb_err) => Err(rb_fail(&format!("Kernel update failed to start: {restart_err}"), &rb_err)),
        },
        Err(restart_err) => Err(format!("Kernel installed, but failed to automatically resume operation: {restart_err}")),
    }
}

pub(crate) fn overlay_install_dir(install_dir: &Path, staging_dir: &Path) -> Result<(), String> {
    if !staging_dir.is_dir() { return Err(format!("Kernel staging directory does not exist: {}", path_to_string(staging_dir))); }
    if !install_dir.exists() { return fs::rename(staging_dir, install_dir).ctx("Failed to install new kernel directory"); }
    if !install_dir.is_dir() { return Err(format!("Kernel installation path is not a directory: {}", path_to_string(install_dir))); }
    overlay_directory(staging_dir, install_dir)?;
    fs::remove_dir_all(staging_dir).ctx("Failed to clean up kernel staging directory")
}

fn overlay_directory(source_dir: &Path, target_dir: &Path) -> Result<(), String> {
    for entry in fs::read_dir(source_dir).ctx_path("Failed to read kernel staging directory", source_dir)? {
        let entry = entry.ctx("Failed to read kernel staging entry")?;
        let (src, dst) = (entry.path(), target_dir.join(entry.file_name()));
        let ft = entry.file_type().ctx("Failed to read kernel staging entry type")?;
        if ft.is_dir() {
            if dst.exists() && !dst.is_dir() { return Err(format!("Cannot overwrite a same-named file with a kernel directory: {}", path_to_string(&dst))); }
            fs::create_dir_all(&dst).ctx_path("Failed to create kernel installation subdirectory", &dst)?;
            overlay_directory(&src, &dst)?;
        } else if ft.is_file() {
            if dst.exists() && !dst.is_file() { return Err(format!("Cannot overwrite a same-named directory with a kernel file: {}", path_to_string(&dst))); }
            copy_core_file_replace(&src, &dst)?;
        } else {
            return Err(format!("Kernel staging directory contains an unsupported entry: {}", path_to_string(&src)));
        }
    }
    Ok(())
}

pub(crate) fn copy_core_file_replace(source_path: &Path, target_path: &Path) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = target_path.parent().ok_or_else(|| format!("Failed to overwrite kernel file {}: cannot determine parent directory", path_to_string(target_path)))?;
    fs::create_dir_all(parent).ctx_path("Failed to create kernel file directory", parent)?;
    let name = target_path.file_name().map(|n| n.to_string_lossy()).unwrap_or_else(|| "cpa-core".into());
    let temp = parent.join(format!(".{name}.replace.{}.{}", std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed)));
    let res = (|| -> io::Result<()> {
        fs::copy(source_path, &temp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&temp)?.permissions().mode();
            fs::set_permissions(&temp, fs::Permissions::from_mode(mode | 0o600))?;
        }
        sync_copied_file(&temp)?;
        replace_file_atomically(&temp, target_path)
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&temp);
        return Err(err).ctx_path("Failed to overwrite kernel file", target_path);
    }
    Ok(())
}

#[cfg(not(windows))]
fn sync_copied_file(path: &Path) -> io::Result<()> { File::open(path)?.sync_all() }

#[cfg(windows)]
fn sync_copied_file(path: &Path) -> io::Result<()> { File::options().write(true).open(path)?.sync_all() }

#[cfg(any(target_os = "macos", test))]
pub(crate) fn rematerialize_core_binary(binary_path: &Path) -> Result<(), String> { copy_core_file_replace(binary_path, binary_path) }

fn open_buffered_archive(archive_path: &Path, kind: &str) -> Result<io::BufReader<File>, String> {
    Ok(io::BufReader::with_capacity(IO_BUFFER_CAPACITY, File::open(archive_path).ctx(&format!("Failed to open {kind}"))?))
}

fn ensure_parent_dir(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() { fs::create_dir_all(parent).ctx("Failed to create directory")?; }
    Ok(())
}

pub(crate) fn extract_tar_gz(archive_path: &Path, install_dir: &Path) -> Result<(), String> {
    let mut archive = Archive::new(GzDecoder::new(open_buffered_archive(archive_path, "tar.gz")?));
    for entry in archive.entries().ctx("Failed to read tar.gz entry")? {
        let mut entry = entry.ctx("Failed to read tar.gz entry")?;
        let out_path = checked_archive_path(install_dir, entry.path().ctx("Failed to read tar.gz entry path")?.as_ref())?;
        let et = entry.header().entry_type();
        if et.is_dir() { fs::create_dir_all(&out_path).ctx("Failed to create directory")?; }
        else if et.is_file() { ensure_parent_dir(&out_path)?; entry.unpack(&out_path).ctx("Failed to extract tar.gz file")?; }
        else { return Err(format!("tar.gz contains an unsupported entry type: {}", path_to_string(&out_path))); }
    }
    Ok(())
}

pub(crate) fn extract_zip(archive_path: &Path, install_dir: &Path) -> Result<(), String> {
    let mut archive = ZipArchive::new(open_buffered_archive(archive_path, "zip")?).ctx("Failed to read zip")?;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).ctx("Failed to read zip entry")?;
        let enclosed = file.enclosed_name().ok_or_else(|| format!("Unsafe zip entry path: {}", file.name()))?;
        let out_path = checked_archive_path(install_dir, &enclosed)?;
        if is_zip_symlink(&file) { return Err(format!("zip contains an unsupported symbolic link entry: {}", file.name())); }
        if file.is_dir() { fs::create_dir_all(&out_path).ctx("Failed to create directory")?; continue; }
        ensure_parent_dir(&out_path)?;
        let mut out_file = io::BufWriter::with_capacity(IO_BUFFER_CAPACITY, File::create(&out_path).ctx("Failed to create file")?);
        io::copy(&mut file, &mut out_file).ctx("Failed to write file")?;
        out_file.flush().ctx("Failed to flush file")?;
        #[cfg(unix)]
        if let Some(mode) = file.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&out_path, fs::Permissions::from_mode(mode)).ctx("Failed to set file permissions")?;
        }
    }
    Ok(())
}

pub(crate) fn checked_archive_path(base_dir: &Path, entry_path: &Path) -> Result<PathBuf, String> {
    if entry_path.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_))) {
        return Err(format!("Unsafe archive entry path: {}", path_to_string(entry_path)));
    }
    Ok(base_dir.join(entry_path))
}

pub fn is_zip_symlink(file: &zip::read::ZipFile<'_>) -> bool { file.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) }

pub fn find_core_binary(install_dir: &Path) -> Option<PathBuf> {
    let direct = install_dir.join(core_binary_name());
    if direct.is_file() { return Some(direct); }
    let mut dirs = vec![install_dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() { dirs.push(path); }
            else if path.file_name().and_then(|n| n.to_str()) == Some(core_binary_name()) { return Some(path); }
        }
    }
    None
}

pub fn core_binary_name() -> &'static str { if env::consts::OS == "windows" { "cli-proxy-api.exe" } else { "cli-proxy-api" } }

pub(crate) const AUTOSTART_ARGUMENT: &str = "--autostart";

pub fn should_start_hidden(config: &GuiConfigFile) -> bool { should_start_hidden_for_launch(config, launched_by_autostart()) }

/// On Linux silent start applies to autostart launches only; macOS and Windows keep it for every launch.
pub(crate) fn should_start_hidden_for_launch(config: &GuiConfigFile, autostart: bool) -> bool {
    config.silent_start && cfg!(any(target_os = "linux", target_os = "macos", target_os = "windows")) && (autostart || !cfg!(target_os = "linux"))
}

fn launched_by_autostart() -> bool { std::env::args_os().any(|a| a == AUTOSTART_ARGUMENT) || launched_by_session_autostart() }

#[cfg(target_os = "linux")]
fn launched_by_session_autostart() -> bool {
    std::env::var_os("DESKTOP_AUTOSTART_ID").is_some()
        || fs::read_to_string("/proc/self/cgroup").is_ok_and(|c| c.lines().any(|l| l.ends_with("@autostart.service")))
}

#[cfg(not(target_os = "linux"))]
fn launched_by_session_autostart() -> bool { false }

pub fn should_start_core_on_launch(config: &GuiConfigFile) -> bool { config.start_core_on_launch || config.run_on_startup }
