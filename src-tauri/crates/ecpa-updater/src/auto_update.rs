//! Download while running; install verified payloads only before startup services.
mod prepared;
use crate::app_version_series::AppVersionSeries;
use crate::*;
pub use ecpa_core::{
    is_semver_newer as newer, write_auto_update_settings as write_settings, AutoUpdateSettings,
};
use prepared::{Payload, PreparedUpdate};
use std::{collections::BTreeMap, future::Future};

const CHECK_INTERVAL: Duration = Duration::from_secs(3600);
const TARGETS: [&str; 2] = ["core", "app"];
const PREVIOUS_INSTALL_INCOMPLETE: &str =
    "The previous installation did not complete. Clear the failure to retry";
type Attempts = BTreeMap<String, String>;

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    settings: AutoUpdateSettings,
    phase: &'static str,
    target: Option<&'static str>,
    version: Option<String>,
    error: Option<String>,
}

#[derive(Default)]
struct Control {
    status: Status,
    download: Option<CancellationToken>,
}

#[derive(Default)]
pub struct AutoUpdateState {
    operation: AutoUpdateOperationLock,
    control: Mutex<Control>,
    wake: tokio::sync::Notify,
}

impl AutoUpdateState {
    pub fn with_operation_lock(operation: AutoUpdateOperationLock) -> Self {
        Self { operation, control: Mutex::new(Control::default()), wake: tokio::sync::Notify::new() }
    }
    pub fn try_operation(&self) -> Result<tokio::sync::OwnedMutexGuard<()>, String> {
        self.operation.try_operation()
    }
    fn control(&self) -> Result<std::sync::MutexGuard<'_, Control>, String> {
        self.control.lock().map_err(|_| "Automatic update state lock is poisoned".into())
    }
    fn report(&self, phase: &'static str, target: &'static str, version: &str, error: Option<String>) {
        if let Ok(mut control) = self.control() {
            control.status = Status {
                phase, target: Some(target), version: (!version.is_empty()).then(|| version.into()),
                error, ..Status::default()
            };
        }
    }
    pub fn shutdown(&self) {
        if let Ok(control) = self.control() {
            if let Some(token) = &control.download { token.cancel(); }
        }
        self.wake.notify_one();
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_auto_update_status(app: crate::runtime::AppHandle) -> Result<Status, String> {
    let settings = app.state::<GuiConfigState>().snapshot()?.auto_update;
    let mut status = app.state::<AutoUpdateState>().control()?.status.clone();
    if !settings.enabled {
        status = Status { phase: "disabled", ..Status::default() };
    } else if status.phase.is_empty() {
        status.phase = "waiting-update";
    }
    status.settings = settings;
    Ok(status)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_auto_update_settings(
    app: crate::runtime::AppHandle,
    settings: AutoUpdateSettings,
) -> Result<Status, String> {
    settings.validate()?;
    let state = app.state::<AutoUpdateState>();
    let mut control = state.control()?;
    ensure!(control.status.phase != "installing", "An update is being installed; settings cannot change yet");
    app.state::<GuiConfigState>().update(|config| { config.auto_update = settings; Ok(()) })?;
    if let Some(token) = &control.download { token.cancel(); }
    control.status = Status::default();
    drop(control);
    state.wake.notify_one();
    get_auto_update_status(app.clone())
}

#[ecpa_macros::ecpa_command]
pub(crate) fn retry_auto_update(app: crate::runtime::AppHandle) -> Result<Status, String> {
    let state = app.state::<AutoUpdateState>();
    let _operation = state.try_operation()?;
    save_attempts(&Attempts::new())?;
    state.control()?.status = Status::default();
    state.wake.notify_one();
    drop(_operation);
    get_auto_update_status(app.clone())
}

fn attempts_path() -> Result<PathBuf, String> {
    Ok(core_base_dir()?.join("automatic-update-attempts.json"))
}

fn blocked(attempts: &Attempts, target: &str, version: &str) -> bool {
    attempts.get(target).is_some_and(|a| normalize_version(a) == normalize_version(version))
}

fn load_attempts() -> Result<Attempts, String> {
    match fs::read(attempts_path()?) {
        Ok(bytes) => serde_json::from_slice(&bytes).ctx("Invalid automatic update history"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Attempts::new()),
        Err(e) => Err(format!("Cannot read automatic update history: {e}")),
    }
}

fn save_attempts(attempts: &Attempts) -> Result<(), String> {
    write_bytes_atomically(&attempts_path()?, &serde_json::to_vec(attempts).map_err(|e| e.to_string())?)
}

fn automatic_app_baseline<'a>(
    baselines: &'a crate::app_version_series::AppVersionBaselines,
    channel: &str,
) -> Option<&'a str> {
    (!channel.starts_with("preview-"))
        .then(|| baselines.installed_baseline(AppVersionSeries::for_channel(channel)))
        .flatten()
}

fn current_version(target: &str, config: &GuiConfigFile) -> Result<Option<String>, String> {
    if target == "app" {
        let ch = normalize_update_channel(&config.update_channel);
        Ok(automatic_app_baseline(&app_update::local_app_version_baselines(), &ch).map(str::to_string))
    } else {
        Ok(read_core_metadata(&core_install_dir()?).map(|meta| meta.version))
    }
}

fn matching_download(
    app: &crate::runtime::AppHandle,
    config: &GuiConfigFile,
    token: &CancellationToken,
    target: &str,
) -> Result<(), String> {
    let current = app.state::<GuiConfigState>().snapshot()?;
    if token.is_cancelled()
        || current.auto_update != config.auto_update
        || prepared::origin(&current, target) != prepared::origin(config, target)
    {
        token.cancel();
        return Err("Automatic update canceled".into());
    }
    Ok(())
}

fn store_prepared(prepared: &PreparedUpdate) -> Result<(), String> {
    let previous = PreparedUpdate::load(prepared.target()).ok().flatten();
    if let Err(error) = prepared.save() {
        prepared.cleanup_payload();
        return Err(error);
    }
    if let Some(previous) = previous { previous.cleanup_payload(); }
    Ok(())
}

pub(crate) fn cache_application(
    app: &crate::runtime::AppHandle,
    descriptor: &app_update::UpdateDescriptor,
    config: &GuiConfigFile,
    token: &CancellationToken,
) -> Result<(), String> {
    matching_download(app, config, token, "app")?;
    store_prepared(&prepared::capture_app(config, descriptor)?)
}

fn target_newer(config: &GuiConfigFile, target: &str, current: &str, candidate: &str) -> bool {
    if target == "app" {
        AppVersionSeries::for_channel(&normalize_update_channel(&config.update_channel))
            .newer(current, candidate)
    } else {
        newer(current, candidate)
    }
}

fn present_cache(target: &str, config: &GuiConfigFile, current: Option<&str>) -> Result<Option<PreparedUpdate>, String> {
    let cached = match PreparedUpdate::load(target) {
        Ok(cached) => cached,
        Err(_) => { PreparedUpdate::remove_record(target)?; return Ok(None); }
    };
    if let Some(cached) = cached {
        if cached.matches(config)
            && current.is_some_and(|v| target_newer(config, target, v, &cached.version))
        {
            return Ok(Some(cached));
        }
        cached.discard()?;
    }
    Ok(None)
}

async fn apply_cached(app: &crate::runtime::AppHandle, prepared: &PreparedUpdate) -> Result<bool, String> {
    match &prepared.payload {
        Payload::Core { staging_dir, binary_relative_path, asset_name, .. } => {
            core_runtime::install_prepared_core(
                app.clone(),
                core_runtime::StagedCoreInstall {
                    version: prepared.version.clone(),
                    asset_name: asset_name.clone(),
                    install_dir: core_install_dir()?,
                    staging_dir: staging_dir.clone(),
                    binary_relative_path: binary_relative_path.clone(),
                },
            )
            .await?;
            Ok(false)
        }
        Payload::App { descriptor, .. } => {
            let mut descriptor = descriptor.as_ref().clone();
            descriptor.refresh();
            app_update::launch_prepared_portable_update(app, &descriptor).await?;
            Ok(true)
        }
    }
}

pub(crate) async fn startup(app: &crate::runtime::AppHandle) -> bool {
    let state = app.state::<AutoUpdateState>();
    let Ok(_operation) = state.try_operation() else { return false; };
    for target in TARGETS {
        let mut version = String::new();
        let result: Result<bool, String> = async {
            let config = app.state::<GuiConfigState>().snapshot()?;
            if !config.auto_update.includes(target) { return Ok(false); }
            let current = current_version(target, &config)?;
            let Some(cached) = present_cache(target, &config, current.as_deref())? else { return Ok(false); };
            version.clone_from(&cached.version);
            let mut attempts = load_attempts()?;
            ensure!(!blocked(&attempts, target, &version), PREVIOUS_INSTALL_INCOMPLETE);
            let check = cached.clone();
            let valid = tokio::task::spawn_blocking(move || check.validate_files())
                .await
                .ctx("Automatic update verification task failed")?;
            if let Err(error) = valid {
                cached.discard()?;
                return Err(error);
            }
            {
                let mut control = state.control()?;
                matching_download(app, &config, &CancellationToken::new(), target)?;
                if app.state::<CoreProcessState>().is_shutting_down() { return Ok(false); }
                attempts.insert(target.into(), version.clone());
                save_attempts(&attempts)?;
                control.status = Status {
                    phase: "installing", target: Some(target), version: Some(version.clone()), ..Status::default()
                };
            }
            let installed = apply_cached(app, &cached).await;
            if installed == Ok(true) { return installed; }
            let cleanup = cached.discard();
            installed?;
            cleanup?;
            state.report("completed", target, &version, None);
            Ok(false)
        }.await;
        match result {
            Ok(true) => return true,
            Ok(false) => {}
            Err(error) => state.report("failed", target, &version, Some(error)),
        }
    }
    false
}

async fn metadata<T>(token: &CancellationToken, req: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::select! {
        _ = token.cancelled() => Err("Automatic update canceled".into()),
        res = tokio::time::timeout(Duration::from_secs(60), req) =>
            res.unwrap_or_else(|_| Err("Automatic update metadata check timed out".into())),
    }
}

async fn download_target(
    app: &crate::runtime::AppHandle,
    config: &GuiConfigFile,
    token: &CancellationToken,
    target: &'static str,
    version: &mut String,
) -> Result<Option<String>, String> {
    let current = current_version(target, config)?;
    let cached_version = present_cache(target, config, current.as_deref())?.map(|p| p.version);
    let Some(current) = current.filter(|_| config.auto_update.includes(target)) else { return Ok(None); };
    let attempts = load_attempts()?;
    let source = config.selected_download_candidate();
    let should_download = |candidate: &str| -> Result<bool, String> {
        if !target_newer(config, target, &current, candidate) { return Ok(false); }
        let check_ver = cached_version.as_deref().filter(|c| !target_newer(config, target, c, candidate)).unwrap_or(candidate);
        ensure!(!blocked(&attempts, target, check_ver), PREVIOUS_INSTALL_INCOMPLETE);
        Ok(cached_version.as_ref().is_none_or(|c| target_newer(config, target, c, candidate)))
    };
    let state = app.state::<AutoUpdateState>();
    if target == "core" {
        let client = core_runtime::http_client(&config.proxy_url, &config.custom_download_mirrors)?;
        let (release, source) = metadata(token, core_runtime::fetch_release(&client, None, source)).await?;
        *version = normalize_version(&release.tag_name);
        if !should_download(version)? { return Ok(cached_version); }
        matching_download(app, config, token, target)?;
        state.report("downloading", target, version, None);
        let result = async {
            let staged = core_runtime::prepare_core_automatically(app.clone(), client, release, source, token.clone()).await?;
            matching_download(app, config, token, target)?;
            let cfg = config.clone();
            tokio::task::spawn_blocking(move || store_prepared(&prepared::capture_core(&cfg, staged)?))
                .await
                .ctx("Failed to cache core update")?
        }.await;
        if result.is_err() { let _ = core_runtime::cleanup_core_work_dirs(); }
        result?;
    } else {
        let (info, pending) = metadata(
            token, app_update::resolve_app_update_for_variant(config, AppUpdateVariant::from_app(app)),
        ).await?;
        *version = info.latest_version;
        let Some(pending) = pending.filter(|_| info.update_available) else { return Ok(cached_version); };
        if !should_download(version)? { return Ok(cached_version); }
        matching_download(app, config, token, target)?;
        state.report("downloading", target, version, None);
        let updates = app.state::<AppUpdateState>();
        let preserve_core = cfg!(any(windows, target_os = "macos"));
        updates.start(token.clone())?;
        updates.update_task(|t| { t.automatic = true; t.preserve_core = preserve_core; });
        let result = async {
            updates.start_download(&pending)?;
            app_update::download_and_stage_portable_app_update(
                app, &pending, token, &config.proxy_url, source, preserve_core, Some(config),
            ).await
        }.await;
        updates.finish(if result.is_ok() { "downloaded" } else { "failed" }, result.as_ref().err().cloned());
        result?;
    }
    Ok(Some(version.clone()))
}

pub(crate) async fn run(app: crate::runtime::AppHandle) {
    let state = app.state::<AutoUpdateState>();
    loop {
        if app.state::<CoreProcessState>().is_shutting_down() { return; }
        let delay = if let Ok(_operation) = state.try_operation() {
            if let Ok(config) = app.state::<GuiConfigState>().snapshot() {
                let token = CancellationToken::new();
                {
                    let Ok(mut control) = state.control() else { return; };
                    control.download = Some(token.clone());
                }
                for target in TARGETS {
                    if token.is_cancelled() { break; }
                    let mut version = String::new();
                    let result = download_target(&app, &config, &token, target, &mut version).await;
                    if token.is_cancelled() { break; }
                    match result {
                        Ok(Some(ver)) => state.report("waiting-startup", target, &ver, None),
                        Ok(None) => {}
                        Err(error) => {
                            let dup = state.control().is_ok_and(|c| {
                                c.status.phase == "failed"
                                    && c.status.target == Some(target)
                                    && c.status.version.as_deref() == Some(&version)
                            });
                            if !dup { state.report("failed", target, &version, Some(error)); }
                        }
                    }
                }
                if let Ok(mut control) = state.control() { control.download = None; }
            }
            CHECK_INTERVAL
        } else {
            Duration::from_secs(15)
        };
        tokio::select! { _ = state.wake.notified() => {}, _ = tokio::time::sleep(delay) => {} }
    }
}

#[cfg(test)]
mod tests;
