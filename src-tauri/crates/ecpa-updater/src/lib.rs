pub mod app_update;
pub mod auto_update;

pub use app_update::{
    acknowledge_update_runtime_with_probe, finalize_in_place_update_with_probe,
    rollback_in_place_update, rollback_in_place_update_for_reexec, run_portable_update_helper,
};
pub(crate) use app_update::*;
pub use auto_update::AutoUpdateState;

#[cfg(target_os = "macos")]
use ecpa_core::core_runtime::macos_app_resources_dir;
use ecpa_core::{
    app_user_agent, app_version, configured_gitcode_core_repository,
    configured_gitcode_gui_repository,
    core_config::{aliases::open_external_url_inner, effective_agent_api_key, write_bytes_atomically},
    core_runtime::{
        self, configure_background_command, core_base_dir, core_download_source_name,
        core_install_dir, current_core_status, executable_dir, executable_paths_match,
        find_core_binary, is_process_alive, normalize_version, path_to_string,
        prepare_core_for_app_update, process_executable_path, read_core_metadata,
        retry_core_operation, sha256_file, update_request_error,
    },
    gitcode_release_attachment_url, is_semver_newer, normalize_custom_download_mirror_url,
    progress,
    runtime::{self, AppHandle},
    shared_http_client, validate_release_tag, validate_version_download_source, version_source_url,
    AutoUpdateOperationLock, CoreProcessState, GitcodeRelease, GuiConfigFile, GuiConfigState,
    VersionDownloadCandidate, VersionDownloadSource, VersionSourceSettings, CORE_CONFIG_FILE,
    CORE_VERSION_FILE,
};
#[cfg(test)]
use ecpa_core::{
    core_config::{sanitize_gui_config_at, write_gui_config_to_path},
    core_runtime::{
        build_http_client_with_proxy, core_binary_name, core_download_url, core_release_asset_name,
        current_core_platform, fetch_core_versions_from_source, fetch_release, http_client,
        release_from_gitcode_tag, release_from_tag, release_from_tag_for_repositories,
        release_tag_from_atom, select_release_asset,
    },
    unique_test_temp_path, CorePlatform, CORE_EXAMPLE_CONFIG_FILE, GUI_CONFIG_FILE, OAUTH_DIR_NAME,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use flate2::read::GzDecoder;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    env, fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, LazyLock, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use tar::Archive;
use tokio_util::sync::CancellationToken;
#[cfg(windows)]
use zip::ZipArchive;

#[cfg(windows)]
const PLATFORM_MANIFEST: (&str, &str) = (
    "portable-update-windows.json",
    "https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest/download/portable-update-windows.json",
);
#[cfg(target_os = "linux")]
const PLATFORM_MANIFEST: (&str, &str) = (
    "portable-update-linux.json",
    "https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest/download/portable-update-linux.json",
);
#[cfg(target_os = "macos")]
const PLATFORM_MANIFEST: (&str, &str) = (
    "portable-update-darwin-v2.json",
    "https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest/download/portable-update-darwin-v2.json",
);
const APP_UPDATE_MANIFEST_FILE: &str = PLATFORM_MANIFEST.0;
const APP_UPDATE_MANIFEST_URL: &str = PLATFORM_MANIFEST.1;
const APP_RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/";
const APP_RELEASE_TAG_PREFIX: &str =
    "https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/";
const APP_UPDATE_PROGRESS_EVENT: &str = "app-update-progress";
const PORTABLE_APP_MANIFEST_FILE: &str = "portable-app.json";

// (application, binary, backup, replacement, helper)
#[cfg(windows)]
const VARIANT_SPECS: [(&str, &str, &str, &str, &str); 2] = [
    ("EasyCLIProxyAPI", "EasyCLIProxyAPI.exe", ".EasyCLIProxyAPI.exe.update-backup", ".EasyCLIProxyAPI.exe.update-new", "EasyCLIProxyAPI-updater.exe"),
    ("EasyCLIProxyAPI-web", "EasyCLIProxyAPI-web.exe", ".EasyCLIProxyAPI-web.exe.update-backup", ".EasyCLIProxyAPI-web.exe.update-new", "EasyCLIProxyAPI-web-updater.exe"),
];
#[cfg(not(windows))]
const VARIANT_SPECS: [(&str, &str, &str, &str, &str); 2] = [
    ("EasyCLIProxyAPI", "EasyCLIProxyAPI", ".EasyCLIProxyAPI.update-backup", ".EasyCLIProxyAPI.update-new", "EasyCLIProxyAPI-updater"),
    ("EasyCLIProxyAPI-web", "EasyCLIProxyAPI-web", ".EasyCLIProxyAPI-web.update-backup", ".EasyCLIProxyAPI-web.update-new", "EasyCLIProxyAPI-web-updater"),
];

#[cfg_attr(not(test), allow(dead_code))]
const PORTABLE_APP_BINARY: &str = VARIANT_SPECS[0].1;
#[cfg_attr(not(test), allow(dead_code))]
const PORTABLE_WEB_BINARY: &str = VARIANT_SPECS[1].1;

macro_rules! ensure {
    ($cond:expr, $msg:expr) => {
        if !($cond) {
            return Err(($msg).into());
        }
    };
}
pub(crate) use ensure;

pub(crate) trait ResultCtx<T> {
    fn ctx(self, msg: &str) -> Result<T, String>;
}
impl<T, E: std::fmt::Display> ResultCtx<T> for Result<T, E> {
    fn ctx(self, msg: &str) -> Result<T, String> {
        self.map_err(|e| format!("{msg}: {e}"))
    }
}

#[derive(Default)]
pub struct AppUpdateState {
    inner: Mutex<AppUpdateInner>,
}

#[derive(Default)]
struct AppUpdateInner {
    task: AppUpdateTask,
    token: Option<CancellationToken>,
}

impl AppUpdateState {
    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, AppUpdateInner>, String> {
        self.inner.lock().map_err(|_| "Application update status lock is poisoned".into())
    }

    fn snapshot(&self) -> AppUpdateTask {
        self.inner.lock().map(|i| i.task.clone()).unwrap_or_default()
    }

    fn set_available(&self, task: AppUpdateTask) {
        if let Ok(mut inner) = self.inner.lock() {
            if !inner.task.running { inner.task = task; }
        }
    }

    fn start(&self, token: CancellationToken, automatic: bool, preserve_core: bool) -> Result<(), String> {
        let mut inner = self.lock_inner()?;
        ensure!(!inner.task.running, "An application update task is already running");
        inner.token = Some(token);
        inner.task = AppUpdateTask {
            running: true, cancellable: true, phase: "checking".into(), automatic, preserve_core, ..Default::default()
        };
        Ok(())
    }

    fn start_download(&self, pending: &PendingAppUpdate) -> Result<(), String> {
        let mut inner = self.lock_inner()?;
        ensure!(inner.task.running && inner.task.phase == "checking", "Application update is not in the checking stage");
        ensure!(inner.token.as_ref().is_some_and(|t| !t.is_cancelled()), "Application update download canceled");
        inner.task = AppUpdateTask {
            running: true,
            cancellable: true,
            phase: "downloading".into(),
            preserve_core: inner.task.preserve_core,
            automatic: inner.task.automatic,
            target_version: Some(pending.version.clone()),
            downloaded_bytes: 0,
            total_bytes: Some(pending.asset.size_bytes),
            percent: Some(0.0),
            message: None,
        };
        Ok(())
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    fn update_task(&self, update: impl FnOnce(&mut AppUpdateTask)) -> AppUpdateTask {
        let Ok(mut inner) = self.inner.lock() else { return AppUpdateTask::default(); };
        update(&mut inner.task);
        inner.task.clone()
    }

    fn finish(&self, phase: &str, message: Option<String>) -> AppUpdateTask {
        let Ok(mut inner) = self.inner.lock() else { return AppUpdateTask::default(); };
        inner.task.running = false;
        inner.task.cancellable = false;
        inner.task.phase = phase.to_string();
        inner.task.message = message;
        inner.token = None;
        inner.task.clone()
    }

    fn cancel(&self) -> Result<(), String> {
        let inner = self.lock_inner()?;
        ensure!(inner.task.running && !inner.task.automatic && inner.task.cancellable,
            "The current application update stage cannot be canceled");
        if let Some(token) = &inner.token { token.cancel(); }
        Ok(())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    current_version: String,
    latest_version: String,
    update_available: bool,
    release_url: String,
    release_notes: HashMap<String, String>,
    skipped_release_notes: Vec<SkippedReleaseNotes>,
    published_at: String,
    auto_update_supported: bool,
    preserve_core_supported: bool,
    download_url: Option<String>,
    download_file_name: Option<String>,
    download_size_bytes: Option<u64>,
    unsupported_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    directory_issue: Option<UpdateDirectoryIssue>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SkippedReleaseNotes {
    version: String,
    release_notes: HashMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PortableUpdateManifest {
    schema_version: u32,
    version: String,
    published_at: String,
    release_url: String,
    #[serde(default, deserialize_with = "app_update::deserialize_release_notes")]
    release_notes: HashMap<String, String>,
    #[serde(default)]
    release_notes_history: serde_json::Value,
    assets: HashMap<String, PortableUpdateAsset>,
    #[serde(default)]
    full_assets: Option<HashMap<String, PortableUpdateAsset>>,
    #[serde(default)]
    web_assets: Option<HashMap<String, PortableUpdateAsset>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PortableUpdateAsset {
    url: String,
    #[serde(default)]
    fallback_urls: Vec<String>,
    sha256: String,
    size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PortableAppManifest {
    schema_version: u32,
    application: String,
    version: String,
    #[serde(default)]
    built_at: Option<String>,
    platform: String,
    arch: String,
    #[serde(default)]
    auto_update: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppUpdateVariant { Desktop = 0, WebUi = 1 }

impl AppUpdateVariant {
    pub(crate) fn from_app(app: &AppHandle) -> Self {
        if app.capabilities().mode == "webui" { Self::WebUi } else { Self::Desktop }
    }
    pub(crate) fn from_application_name(name: Option<&str>) -> Self {
        if name == Some("EasyCLIProxyAPI-web") { Self::WebUi } else { Self::Desktop }
    }
    pub(crate) fn application_name(self) -> &'static str { VARIANT_SPECS[self as usize].0 }
    pub(crate) fn package_prefix(self) -> &'static str { VARIANT_SPECS[self as usize].0 }
    pub(crate) fn binary_name(self) -> &'static str { VARIANT_SPECS[self as usize].1 }
    pub(crate) fn backup_binary_name(self) -> &'static str { VARIANT_SPECS[self as usize].2 }
    pub(crate) fn replacement_binary_name(self) -> &'static str { VARIANT_SPECS[self as usize].3 }
    pub(crate) fn updater_helper_name(self) -> &'static str { VARIANT_SPECS[self as usize].4 }
}

#[derive(Clone)]
struct PendingAppUpdate {
    version: String,
    asset: PortableUpdateAsset,
    #[cfg_attr(not(windows), allow(dead_code))]
    arch: String,
    variant: AppUpdateVariant,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateTask {
    running: bool,
    #[serde(skip)]
    automatic: bool,
    preserve_core: bool,
    cancellable: bool,
    phase: String,
    target_version: Option<String>,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    percent: Option<f64>,
    message: Option<String>,
}

impl Default for AppUpdateTask {
    fn default() -> Self {
        Self {
            running: false, cancellable: false, phase: "idle".into(), preserve_core: false,
            automatic: false, target_version: None, downloaded_bytes: 0, total_bytes: None,
            percent: None, message: None,
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
struct PortablePackagePayload {
    manifest: PortableAppManifest,
    core_archive_name: Option<String>,
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PortableUpdateDescriptor {
    parent_pid: u32,
    current_exe: PathBuf,
    staged_exe: PathBuf,
    current_manifest: PathBuf,
    staged_manifest: PathBuf,
    backup_exe: PathBuf,
    backup_manifest: PathBuf,
    current_core_version: PathBuf,
    staged_core_version: PathBuf,
    backup_core_version: PathBuf,
    staged_core_archive: PathBuf,
    target_core_archive: PathBuf,
    install_core_archive: bool,
    ack_path: PathBuf,
    work_dir: PathBuf,
    target_version: String,
    #[serde(default)]
    preserve_core: bool,
    #[serde(default)]
    application: Option<String>,
    #[serde(default)]
    relaunch_args: Vec<String>,
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
impl PortableUpdateDescriptor {
    pub(crate) fn variant(&self) -> AppUpdateVariant {
        AppUpdateVariant::from_application_name(self.application.as_deref())
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MacosUpdateDescriptor {
    parent_pid: u32,
    current_app: PathBuf,
    staged_app: PathBuf,
    backup_app: PathBuf,
    executable_relative_path: PathBuf,
    ack_path: PathBuf,
    work_dir: PathBuf,
    target_version: String,
    #[serde(default)]
    preserve_core: bool,
}

struct UpdaterLifecycleHooks;

impl runtime::UpdaterHooks for UpdaterLifecycleHooks {
    fn manual_core_installed(&self, app: &AppHandle) -> Result<(), String> {
        app.state::<AutoUpdateState>().manual_core_installed(&core_base_dir()?)
    }
    fn startup(&self, app: &AppHandle) -> bool {
        runtime::async_runtime::block_on(auto_update::startup(app))
    }
    fn acknowledge_runtime(&self, ack_path: &Path, process_state: &CoreProcessState, config: &GuiConfigFile, core_expected: bool) -> Result<(), String> {
        app_update::acknowledge_update_runtime(ack_path, process_state, config, core_expected)
    }
    fn finalize_in_place_update(&self, _app: &AppHandle, descriptor_path: &Path, process_state: &CoreProcessState, config: &GuiConfigFile, core_expected: bool) -> Result<(), String> {
        app_update::finalize_in_place_update(descriptor_path, process_state, config, core_expected)
    }
    fn rollback_in_place_update(&self, app: &AppHandle, descriptor_path: &Path, reason: &str) {
        app_update::rollback_in_place_update(app, descriptor_path, reason);
    }
    fn spawn_background(&self, app: AppHandle) {
        runtime::async_runtime::spawn(auto_update::run(app));
    }
    fn shutdown(&self, app: &AppHandle) {
        if let Some(state) = app.try_state::<AutoUpdateState>() { state.shutdown(); }
    }
}

pub fn register_lifecycle_hooks(app: &AppHandle) {
    app.manage(runtime::RegisteredUpdaterHooks(Arc::new(UpdaterLifecycleHooks)));
}

#[cfg(test)]
mod tests {
    use super::*;
    mod app_update;
}
