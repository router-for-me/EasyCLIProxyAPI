pub mod app_update;
pub mod auto_update;
use ecpa_core::app_version_series;

pub use app_update::{
    acknowledge_update_runtime_with_probe, finalize_in_place_update_with_probe,
    rollback_in_place_update, rollback_in_place_update_for_reexec, run_portable_update_helper,
};
pub(crate) use app_update::*;
pub use auto_update::AutoUpdateState;

use ecpa_core::{
    app_user_agent, app_version, build_info,
    core_config::{aliases::open_external_url_inner, effective_agent_api_key, write_bytes_atomically},
    core_runtime::{
        self, build_http_client_with_proxy, configure_background_command, core_base_dir,
        core_install_dir, current_core_status, executable_dir, executable_paths_match,
        find_core_binary, is_process_alive, normalize_version, path_to_string,
        prepare_core_for_app_update, process_executable_path, read_core_metadata,
        retry_core_operation, sha256_file, update_request_error,
    },
    management_api::{management_authorization, management_endpoint, management_http_client},
    normalize_custom_download_mirror_url,
    plugins::{plugin_github_token, read_plugin_github_settings},
    progress,
    runtime::{self, AppHandle},
    validate_version_download_source, version_source_url,
    configured_gitcode_core_repository, configured_gitcode_gui_repository,
    gitcode_release_attachment_url, release_https_redirect_policy_with_mirrors,
    validate_release_tag, AutoUpdateOperationLock, CoreProcessState, GitcodeRelease,
    GuiConfigFile, GuiConfigState, VersionDownloadCandidate, VersionDownloadSource,
    VersionSourceSettings, CORE_CONFIG_FILE, CORE_VERSION_FILE, VERSION_SOURCE_DETECTION_LOCK,
};
#[cfg(target_os = "macos")]
use ecpa_core::core_runtime::macos_app_resources_dir;
#[cfg(test)]
use ecpa_core::{
    core_config::{sanitize_gui_config_at, write_gui_config_to_path},
    core_runtime::{
        core_binary_name, core_download_source_name, core_download_url, core_release_asset_name,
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
    env, fs,
    fs::File,
    io::{self, Write},
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use tar::Archive;
use tokio_util::sync::CancellationToken;
#[cfg(windows)]
use zip::ZipArchive;

#[cfg(windows)]
const APP_UPDATE_MANIFEST_URL: &str = "https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest/download/portable-update-windows.json";
#[cfg(target_os = "linux")]
const APP_UPDATE_MANIFEST_URL: &str = "https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest/download/portable-update-linux.json";
#[cfg(target_os = "macos")]
const APP_UPDATE_MANIFEST_URL: &str = "https://github.com/router-for-me/EasyCLIProxyAPI/releases/latest/download/portable-update-darwin-v2.json";
#[cfg(windows)]
const APP_UPDATE_MANIFEST_FILE: &str = "portable-update-windows.json";
#[cfg(target_os = "linux")]
const APP_UPDATE_MANIFEST_FILE: &str = "portable-update-linux.json";
#[cfg(target_os = "macos")]
const APP_UPDATE_MANIFEST_FILE: &str = "portable-update-darwin-v2.json";
const APP_RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/";
#[cfg(windows)]
const APP_UPDATE_MANIFEST_NAME: &str = "portable-update-windows.json";
#[cfg(target_os = "linux")]
const APP_UPDATE_MANIFEST_NAME: &str = "portable-update-linux.json";
#[cfg(target_os = "macos")]
const APP_UPDATE_MANIFEST_NAME: &str = "portable-update-darwin-v2.json";
const APP_UPDATE_PROGRESS_EVENT: &str = "app-update-progress";
const PORTABLE_APP_MANIFEST_FILE: &str = "portable-app.json";
#[cfg(windows)]
const PORTABLE_APP_BINARY: &str = "EasyCLIProxyAPI.exe";
#[cfg(not(windows))]
const PORTABLE_APP_BINARY: &str = "EasyCLIProxyAPI";
#[cfg(windows)]
const PORTABLE_WEB_BINARY: &str = "EasyCLIProxyAPI-web.exe";
#[cfg(not(windows))]
const PORTABLE_WEB_BINARY: &str = "EasyCLIProxyAPI-web";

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
    fn snapshot(&self) -> AppUpdateTask {
        self.inner
            .lock()
            .map(|inner| inner.task.clone())
            .unwrap_or_default()
    }

    fn set_available(&self, task: AppUpdateTask) {
        if let Ok(mut inner) = self.inner.lock() {
            if !inner.task.running {
                inner.task = task;
            }
        }
    }

    fn start(&self, token: CancellationToken) -> Result<(), String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Application update status lock is poisoned".to_string())?;
        if inner.task.running {
            return Err("An application update task is already running".to_string());
        }
        inner.token = Some(token);
        inner.task = AppUpdateTask {
            running: true,
            cancellable: true,
            phase: "checking".to_string(),
            ..AppUpdateTask::default()
        };
        Ok(())
    }

    fn start_download(&self, pending: &PendingAppUpdate) -> Result<(), String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Application update status lock is poisoned".to_string())?;
        if !inner.task.running || inner.task.phase != "checking" {
            return Err("Application update is not in the checking stage".to_string());
        }
        if inner
            .token
            .as_ref()
            .is_none_or(CancellationToken::is_cancelled)
        {
            return Err("Application update download canceled".to_string());
        }
        inner.task = AppUpdateTask {
            running: true,
            cancellable: true,
            phase: "downloading".to_string(),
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
    fn update_task<F>(&self, update: F) -> AppUpdateTask
    where
        F: FnOnce(&mut AppUpdateTask),
    {
        let Ok(mut inner) = self.inner.lock() else {
            return AppUpdateTask::default();
        };
        update(&mut inner.task);
        inner.task.clone()
    }

    fn finish(&self, phase: &str, message: Option<String>) -> AppUpdateTask {
        let Ok(mut inner) = self.inner.lock() else {
            return AppUpdateTask::default();
        };
        inner.task.running = false;
        inner.task.cancellable = false;
        inner.task.phase = phase.to_string();
        inner.task.message = message;
        inner.token = None;
        inner.task.clone()
    }

    fn cancel(&self) {
        if let Ok(inner) = self.inner.lock() {
            if let Some(token) = &inner.token {
                token.cancel();
            }
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    current_version: Option<String>,
    latest_series_version: Option<String>,
    latest_version: String,
    installed_series: Option<app_version_series::AppVersionSeries>,
    comparison_newer: bool,
    update_available: bool,
    install_available: bool,
    release_url: String,
    release_notes: HashMap<String, String>,
    skipped_release_notes: Vec<SkippedReleaseNotes>,
    published_at: String,
    current_build_at: Option<String>,
    latest_build_at: Option<String>,
    auto_update_supported: bool,
    preserve_core_supported: bool,
    download_url: Option<String>,
    download_file_name: Option<String>,
    download_size_bytes: Option<u64>,
    unsupported_reason: Option<String>,
    update_channel: String,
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
pub(crate) enum AppUpdateVariant {
    Desktop,
    WebUi,
}

impl AppUpdateVariant {
    pub(crate) fn from_app(app: &AppHandle) -> Self {
        if app.capabilities().mode == "webui" {
            Self::WebUi
        } else {
            Self::Desktop
        }
    }

    pub(crate) fn from_application_name(name: Option<&str>) -> Self {
        if name == Some("EasyCLIProxyAPI-web") {
            Self::WebUi
        } else {
            Self::Desktop
        }
    }

    pub(crate) fn application_name(self) -> &'static str {
        match self {
            Self::Desktop => "EasyCLIProxyAPI",
            Self::WebUi => "EasyCLIProxyAPI-web",
        }
    }

    pub(crate) fn package_prefix(self) -> &'static str {
        self.application_name()
    }

    pub(crate) fn binary_name(self) -> &'static str {
        match self {
            Self::Desktop => PORTABLE_APP_BINARY,
            Self::WebUi => PORTABLE_WEB_BINARY,
        }
    }

    pub(crate) fn backup_binary_name(self) -> &'static str {
        match self {
            Self::Desktop => {
                if cfg!(windows) {
                    ".EasyCLIProxyAPI.exe.update-backup"
                } else {
                    ".EasyCLIProxyAPI.update-backup"
                }
            }
            Self::WebUi => {
                if cfg!(windows) {
                    ".EasyCLIProxyAPI-web.exe.update-backup"
                } else {
                    ".EasyCLIProxyAPI-web.update-backup"
                }
            }
        }
    }

    pub(crate) fn replacement_binary_name(self) -> &'static str {
        match self {
            Self::Desktop => {
                if cfg!(windows) {
                    ".EasyCLIProxyAPI.exe.update-new"
                } else {
                    ".EasyCLIProxyAPI.update-new"
                }
            }
            Self::WebUi => {
                if cfg!(windows) {
                    ".EasyCLIProxyAPI-web.exe.update-new"
                } else {
                    ".EasyCLIProxyAPI-web.update-new"
                }
            }
        }
    }

    pub(crate) fn updater_helper_name(self) -> &'static str {
        match self {
            Self::Desktop => {
                if cfg!(windows) {
                    "EasyCLIProxyAPI-updater.exe"
                } else {
                    "EasyCLIProxyAPI-updater"
                }
            }
            Self::WebUi => {
                if cfg!(windows) {
                    "EasyCLIProxyAPI-web-updater.exe"
                } else {
                    "EasyCLIProxyAPI-web-updater"
                }
            }
        }
    }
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
            running: false,
            cancellable: false,
            phase: "idle".to_string(),
            preserve_core: false,
            automatic: false,
            target_version: None,
            downloaded_bytes: 0,
            total_bytes: None,
            percent: None,
            message: None,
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
    fn startup(&self, app: &AppHandle) -> bool {
        runtime::async_runtime::block_on(auto_update::startup(app))
    }

    fn acknowledge_runtime(
        &self,
        ack_path: &Path,
        process_state: &CoreProcessState,
        config: &GuiConfigFile,
        core_expected: bool,
    ) -> Result<(), String> {
        app_update::acknowledge_update_runtime(ack_path, process_state, config, core_expected)
    }

    fn finalize_in_place_update(
        &self,
        _app: &AppHandle,
        descriptor_path: &Path,
        process_state: &CoreProcessState,
        config: &GuiConfigFile,
        core_expected: bool,
    ) -> Result<(), String> {
        app_update::finalize_in_place_update(descriptor_path, process_state, config, core_expected)
    }

    fn rollback_in_place_update(&self, app: &AppHandle, descriptor_path: &Path, reason: &str) {
        app_update::rollback_in_place_update(app, descriptor_path, reason);
    }

    fn spawn_background(&self, app: AppHandle) {
        runtime::async_runtime::spawn(auto_update::run(app));
    }

    fn shutdown(&self, app: &AppHandle) {
        if let Some(state) = app.try_state::<AutoUpdateState>() {
            state.shutdown();
        }
    }
}

pub fn register_lifecycle_hooks(app: &AppHandle) {
    app.manage(runtime::RegisteredUpdaterHooks(Arc::new(
        UpdaterLifecycleHooks,
    )));
}

#[cfg(test)]
mod tests {
    use super::*;

    mod app_update;
}
