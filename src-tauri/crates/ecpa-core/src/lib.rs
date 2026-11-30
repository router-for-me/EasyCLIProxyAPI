extern crate self as ecpa_core;

pub mod agents;
pub mod app_settings;
pub mod app_update;
mod app_version_series;
pub mod auto_update;
mod claude_catalog;
mod codex_catalog;
pub mod configuration_watcher;
pub mod core_config;
pub mod core_recovery;
pub mod core_runtime;
pub mod filesystem;
pub mod instance_lock;
pub mod management_api;
pub mod network_proxy;
pub mod oauth_browser;
pub mod plugins;
pub mod privacy_mode;
mod progress;
pub mod provider_health;
pub mod remote_cpa;
pub mod reverse_proxy;
pub mod runtime;
pub mod sensitive_words;
pub mod usage;

#[cfg(test)]
use configuration_watcher::nearest_existing_watch_directory;
use management_api::{
    format_management_request_error, management_authorization, management_endpoint,
    management_http_client, read_management_text, read_management_value,
};
pub use management_api::{management_plaintext_key, open_directory_in_file_manager};
use oauth_browser::*;
#[cfg(test)]
use provider_health::{
    provider_health_content_type_is_streaming, provider_health_stream_has_terminal_success,
    provider_health_stream_has_text,
};

use agents::*;
pub use agents::antigravity::find_antigravity_cli;
#[cfg(windows)]
pub use agents::launch::windows_literal_cli_command;
pub use agents::native_oauth::write_codex_private_file;
pub use agents::state::sha256_bytes;
#[cfg(target_os = "windows")]
pub use agents::windows_probe::windows_build_number;
pub use app_settings::*;
pub use app_update::*;
pub use core_config::*;
pub use core_runtime::*;
use flate2::read::GzDecoder;
use futures_util::StreamExt;
pub use instance_lock::*;
pub use runtime::{AppEvent, AppHandle, HostPlatform, OpenUrlOutcome, RuntimeCapabilities, State};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket},
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{LazyLock, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tar::Archive;
use tokio_util::sync::CancellationToken;
use zip::ZipArchive;

const RELEASE_PAGE_URL: &str = "https://github.com/router-for-me/CLIProxyAPI/releases/latest";
const RELEASE_ATOM_URL: &str = "https://github.com/router-for-me/CLIProxyAPI/releases.atom";
const RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/router-for-me/CLIProxyAPI/releases/download/";
const CORE_RELEASES_API_URL: &str =
    "https://api.github.com/repos/router-for-me/CLIProxyAPI/releases?per_page=100";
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
const CODEX_MODEL_CATALOG_URL: &str = "https://raw.githubusercontent.com/router-for-me/EasyCLIProxyAPI/main/src-tauri/resources/codex_models/model-catalog.json";
const CODEX_MODEL_CATALOG_OVERRIDE_DIR: &str = "codex_models";
const CODEX_MODEL_CATALOG_SOURCE_FILE: &str = "model-catalog.json";
const MAX_CODEX_MODEL_CATALOG_BYTES: usize = 4 * 1024 * 1024;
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
const CORE_INSTALL_PROGRESS_EVENT: &str = "core-install-progress";
const CORE_STATUS_EVENT: &str = "core-status-changed";
pub const CONFIG_FILES_CHANGED_EVENT: &str = "config-files-changed";
static VERSION_SOURCE_DETECTION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
#[cfg(any(target_os = "linux", target_os = "windows"))]
#[allow(dead_code)]
const WINDOWS_CLOSE_REQUEST_EVENT: &str = "windows-close-requested";
const CORE_METADATA_FILE: &str = "cpa-gui-meta.json";
pub const CORE_CONFIG_FILE: &str = "config.yaml";
const CORE_EXAMPLE_CONFIG_FILE: &str = "config.example.yaml";
const CORE_VERSION_FILE: &str = "core-version.txt";
const CORE_CHECKSUMS_FILE: &str = "checksums.txt";
pub const GUI_CONFIG_FILE: &str = "config.toml";
const LEGACY_GUI_CONFIG_FILE: &str = "cpa-gui.yaml";
pub const MIN_MAIN_WINDOW_WIDTH: u32 = 640;
pub const MIN_MAIN_WINDOW_HEIGHT: u32 = 600;
pub const MAX_SAVED_WINDOW_DIMENSION: u32 = 16_384;
pub const DEFAULT_MAIN_WINDOW_WIDTH: u32 = 1280;
pub const DEFAULT_MAIN_WINDOW_HEIGHT: u32 = 800;
pub const LEGACY_DEFAULT_MAIN_WINDOW_WIDTH: u32 = 1531;
pub const LEGACY_DEFAULT_MAIN_WINDOW_HEIGHT: u32 = 891;
const OAUTH_DIR_NAME: &str = "oauth";
const DEFAULT_AUTH_DIR: &str = "../oauth";
const DEFAULT_API_KEY: &str = "123456";
const DEFAULT_AGENT_TERMINAL: &str = "auto";
const DEFAULT_API_KEY_INITIAL_REMARK: &str = "Default key";
const DEFAULT_REQUEST_RETRY: u32 = 3;
const DEFAULT_MAX_RETRY_CREDENTIALS: u32 = 0;
const DEFAULT_MAX_RETRY_INTERVAL: i64 = 30;
const DEFAULT_STREAMING_BOOTSTRAP_RETRIES: u32 = 0;
const DEFAULT_DISABLE_COOLING: bool = true;
const DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS: i64 = -1;
const DEFAULT_LOGS_MAX_TOTAL_SIZE_MB: u32 = 0;
const DEFAULT_ERROR_LOGS_MAX_FILES: u32 = 10;
const DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS: u32 = 60;
const LEGACY_DEFAULT_MANAGEMENT_SECRET_KEY: &str = "123456";
pub const MANAGED_AGENT_PROVIDER_ID: &str = "cpa-gui";
const ZCODE_PROVIDER_CONFIG_FILE: &str = "provider_config.json";
const KIMI_CODE_CONFIG_FILE: &str = "config.toml";
const GROK_BUILD_CONFIG_FILE: &str = "config.toml";
const DEEPSEEK_HARNESS_PROVIDER_ID: &str = "easy-cliproxyapi";
const DEEPSEEK_HARNESS_CREDENTIAL: &str = "EASYCLIPROXYAPI_API_KEY";
const DEEPSEEK_HARNESS_CREDENTIALS_VERSION: u64 = 1;
const DEEPSEEK_HARNESS_DEFAULT_WEB_PORT: u16 = 3080;
const DEEPSEEK_HARNESS_SETTINGS_FILE: &str = "settings.yaml";
const DEEPSEEK_HARNESS_CREDENTIALS_FILE: &str = ".credentials.yaml";
const PI_AGENT_ID: &str = "pi";
const PI_AGENT_NAME: &str = "Pi";
const OMP_AGENT_PROVIDER_ID: &str = "easy-cliproxyapi";
const OMP_AGENT_API: &str = "openai-responses";
const OMP_MODELS_FILE: &str = "models.yml";
const OMP_SETTINGS_FILE: &str = "config.yml";
const PI_CLIPROXYAPI_PACKAGE: &str = "npm:@router-for-me/pi-cliproxyapi-provider";
const PI_CLIPROXYAPI_NPM_LATEST_URL: &str =
    "https://registry.npmjs.org/@router-for-me%2Fpi-cliproxyapi-provider/latest";
const PI_CLIPROXYAPI_PROVIDER_ID: &str = "cliproxyapi";
const PI_AGENT_CONFIG_FILE: &str = "cliproxyapi.json";
const PI_AGENT_SETTINGS_FILE: &str = "settings.json";
const PI_AGENT_MODELS_CACHE_FILE: &str = "cliproxyapi-models.json";
const CODEX_MODEL_CATALOG_FILE: &str = "cpa-gui-model-catalog.json";
const CODEX_OAUTH_LOGIN_REQUIRED_ERROR: &str = "CODEX_OAUTH_LOGIN_REQUIRED";
const CLAUDE_DESKTOP_PROFILE_ID: &str = "00000000-0000-4000-8000-000000831700";
const CLAUDE_DESKTOP_OPUS_MODEL_ID: &str = "claude-opus-5";
const CLAUDE_DESKTOP_SONNET_MODEL_ID: &str = "claude-sonnet-5";
const CLAUDE_DESKTOP_HAIKU_MODEL_ID: &str = "claude-haiku-4-5";
const LEGACY_CLAUDE_DESKTOP_MODEL_IDS: [&str; 3] =
    ["claude-opus-5-cpa", "claude-sonnet-5-cpa", "claude-haiku-4-5-cpa"];
const MANAGED_CLAUDE_OPUS_ALIAS_DISPLAY_NAME: &str = "EasyCLIProxyAPI managed Claude Opus mapping";
const MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME: &str =
    "EasyCLIProxyAPI managed Claude Sonnet mapping";
const MANAGED_CLAUDE_HAIKU_ALIAS_DISPLAY_NAME: &str =
    "EasyCLIProxyAPI managed Claude Haiku mapping";
const DEFAULT_CLAUDE_CONTEXT_WINDOW: u64 = 200_000;
const CLAUDE_DESKTOP_EXTENDED_CONTEXT_WINDOW: u64 = 1_000_000;
const CLAUDE_CODE_MAX_CONTEXT_TOKENS_ENV: &str = "CLAUDE_CODE_MAX_CONTEXT_TOKENS";
const CLAUDE_CODE_AUTO_COMPACT_WINDOW_ENV: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";
const CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV: &str =
    "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY";
const CLAUDE_CODE_AUTO_MODE_SERVER_ENV: &str = "CLAUDE_CODE_AUTO_MODE_SERVER";
const CLAUDE_AUTOCOMPACT_PCT_OVERRIDE_ENV: &str = "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE";
const DISABLE_AUTO_COMPACT_ENV: &str = "DISABLE_AUTO_COMPACT";
const CLAUDE_CODE_MANAGED_MODEL_SETTINGS_ENV: &str = "EASYCLIPROXY_CLAUDE_CODE_MODEL_SETTINGS";
const CLAUDE_CODE_MANAGED_STARTUP_MODEL_ENV: &str = "EASYCLIPROXY_CLAUDE_CODE_STARTUP_MODEL";
const DEFAULT_CLAUDE_AUTO_COMPACT_PCT: u8 = 90;
const MODEL_ALIAS_CONFIG_SECTIONS: &[&str] = &[
    "codex-api-key",
    "openai-compatibility",
    "claude-api-key",
    "gemini-api-key",
];
#[cfg(test)]
const LEGACY_AGENT_MODIFICATION_STATE_VERSION: u8 = 1;
#[cfg(test)]
const AGENT_MODIFICATION_STATE_VERSION: u8 = 2;
#[cfg(test)]
const AGENT_APPLIED_STATE_VERSION: u8 = 4;
#[cfg(test)]
const AGENT_CONFIGURATION_REVISION: u8 = 1;
#[cfg(test)]
const AGENT_PHASE_APPLYING: &str = "applying";
#[cfg(test)]
const AGENT_PHASE_ACTIVE: &str = "active";
#[cfg(test)]
const AGENT_PHASE_RESTORING: &str = "restoring";
#[cfg(test)]
const AGENT_PHASE_RECOVERY: &str = "recovery";
#[cfg(test)]
const AGENT_MODIFICATION_STATE_CONFLICT: &str = "conflict";
const USER_AGENT: &str = concat!(
    "CPA-GUI/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/router-for-me/CLIProxyAPI)"
);
pub const APP_USER_AGENT: &str = concat!(
    "EasyCLIProxyAPI/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/router-for-me/EasyCLIProxyAPI)"
);
static CORE_CONFIG_FILE_LOCK: Mutex<()> = Mutex::new(());
pub static AGENT_CONFIG_FILE_LOCK: Mutex<()> = Mutex::new(());
#[cfg(test)]
static CODEX_APPLIED_STATES: LazyLock<
    Mutex<std::collections::HashMap<PathBuf, AgentAppliedState>>,
> = LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
static CONFIG_WRITE_HASHES: LazyLock<Mutex<std::collections::HashMap<PathBuf, String>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

pub fn normalize_app_locale(locale: &str) -> &'static str {
    let normalized = locale.trim().to_ascii_lowercase();
    if normalized.starts_with("ja") {
        "ja"
    } else if normalized.starts_with("ru") {
        "ru"
    } else if matches!(normalized.as_str(), "pt" | "pt-br" | "pt_br") {
        "pt-BR"
    } else if normalized == "zh-tw"
        || normalized == "zh-hk"
        || normalized == "zh-mo"
        || normalized.starts_with("zh-hant")
    {
        "zh-TW"
    } else if normalized.starts_with("zh") {
        "zh-CN"
    } else {
        "en"
    }
}

#[derive(Default)]
pub struct CoreDownloadState {
    inner: Mutex<CoreDownloadInner>,
    silent: bool,
}

#[derive(Default)]
struct CoreDownloadInner {
    running: bool,
    token: Option<CancellationToken>,
    task: CoreInstallTask,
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

#[derive(Default)]
pub struct CoreProcessState {
    pub remote_selected: AtomicBool,
    pub recovery: core_recovery::CoreRecovery,
    child: Mutex<Option<CoreChild>>,
    adopted_processes: Mutex<Vec<AdoptedCoreProcess>>,
    active_endpoint: Mutex<Option<(String, u16)>>,
    starting: AtomicBool,
    pub shutting_down: AtomicBool,
    pub shutdown_complete: AtomicBool,
    preserve_on_exit: AtomicBool,
}

#[derive(Default)]
pub struct DeepSeekHarnessProcessState {
    process: Mutex<Option<ManagedDeepSeekHarnessProcess>>,
}

struct ManagedDeepSeekHarnessProcess {
    child: Child,
    mode: String,
    launch: DeepSeekHarnessLaunchSnapshot,
}

#[derive(Clone)]
struct DeepSeekHarnessLaunchSnapshot {
    executable: PathBuf,
    working_directory: PathBuf,
    arguments: Vec<String>,
    options: Option<DeepSeekHarnessLaunchOptions>,
}

#[derive(Clone)]
struct AdoptedCoreProcess {
    process_id: u32,
    binary_path: PathBuf,
}

pub struct GuiConfigState {
    inner: Mutex<GuiConfigFile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedWindowSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Default)]
pub struct AgentConfigStatusCache {
    refresh_lock: Mutex<()>,
    entry: Mutex<Option<AgentConfigStatusCacheEntry>>,
}

struct AgentConfigStatusCacheEntry {
    port: u16,
    api_key_sha256: String,
    statuses: Vec<AgentConfigStatus>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigFilesChangedPayload {
    paths: Vec<String>,
    errors: Vec<String>,
    affects_core_config: bool,
}

impl AgentConfigStatusCache {
    fn get(&self, port: u16, api_key: &str) -> Result<Option<Vec<AgentConfigStatus>>, String> {
        let api_key_sha256 = sha256_bytes(api_key.as_bytes());
        self.entry
            .lock()
            .map(|entry| {
                entry
                    .as_ref()
                    .filter(|entry| entry.port == port && entry.api_key_sha256 == api_key_sha256)
                    .map(|entry| entry.statuses.clone())
            })
            .map_err(|_| "Agent configuration status cache lock is poisoned".to_string())
    }

    fn replace(
        &self,
        port: u16,
        api_key: &str,
        statuses: Vec<AgentConfigStatus>,
    ) -> Result<(), String> {
        let mut current = self
            .entry
            .lock()
            .map_err(|_| "Agent configuration status cache lock is poisoned".to_string())?;
        *current = Some(AgentConfigStatusCacheEntry {
            port,
            api_key_sha256: sha256_bytes(api_key.as_bytes()),
            statuses,
        });
        Ok(())
    }

    pub fn clear(&self) -> Result<(), String> {
        let mut current = self
            .entry
            .lock()
            .map_err(|_| "Agent configuration status cache lock is poisoned".to_string())?;
        *current = None;
        Ok(())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CorePlatform {
    os: String,
    arch: String,
    asset_os: String,
    asset_arch: String,
    archive_kind: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreStatus {
    pub installed: bool,
    pub running: bool,
    pub ready: bool,
    pub starting: bool,
    pub managed: bool,
    pub process_id: Option<u32>,
    pub current_version: Option<String>,
    pub install_dir: String,
    pub binary_path: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<core_recovery::RecoveryStatus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreLatest {
    version: String,
    asset_name: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreVersionOption {
    version: String,
    asset_name: String,
    prerelease: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppUpdateInfo {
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
    #[serde(default, deserialize_with = "deserialize_release_notes")]
    release_notes: HashMap<String, String>,
    #[serde(default)]
    release_notes_history: serde_json::Value,
    assets: std::collections::HashMap<String, PortableUpdateAsset>,
    #[serde(default)]
    full_assets: Option<std::collections::HashMap<String, PortableUpdateAsset>>,
    #[serde(default)]
    web_assets: Option<std::collections::HashMap<String, PortableUpdateAsset>>,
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

#[derive(Debug, Deserialize)]
struct GitcodeRelease {
    tag_name: String,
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
    pub(crate) fn from_app(app: &crate::runtime::AppHandle) -> Self {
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
struct AppUpdateTask {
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

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BundledCoreInfo {
    version: String,
    asset_name: String,
    size_bytes: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreInstallResult {
    version: String,
    asset_name: String,
    install_dir: String,
    binary_path: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreInstallTask {
    running: bool,
    cancellable: bool,
    phase: String,
    downloaded: u64,
    total: Option<u64>,
    percent: Option<f64>,
    message: Option<String>,
    result: Option<CoreInstallResult>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct GuiConfigFile {
    pub locale: String,
    pub port: u16,
    pub allow_lan: bool,
    pub host: String,
    pub run_on_startup: bool,
    pub start_core_on_launch: bool,
    pub silent_start: bool,
    pub close_behavior: WindowsCloseBehavior,
    pub default_terminal: String,
    pub window_width: Option<u32>,
    pub window_height: Option<u32>,
    pub window_x: Option<i32>,
    pub window_y: Option<i32>,
    pub auth_dir: String,
    auth_dir_user_selected: bool,
    image_generation_user_selected: bool,
    #[serde(deserialize_with = "deserialize_gui_api_keys")]
    pub api_keys: Vec<GuiApiKeyEntry>,
    api_access_remarks: Vec<GuiApiAccessRemark>,
    management_secret_key: String,
    management_secret_key_unmanaged: bool,
    debug: bool,
    #[serde(default = "default_update_channel")]
    update_channel: String,
    commercial_mode: bool,
    auto_update: auto_update::AutoUpdateSettings,
    logging_to_file: bool,
    logs_max_total_size_mb: u32,
    error_logs_max_files: u32,
    usage_statistics_enabled: bool,
    #[serde(rename = "usage_statistics_disabled", skip_serializing_if = "Option::is_none")]
    usage_statistics_disabled: Option<bool>,
    redis_usage_queue_retention_seconds: u32,
    request_log: bool,
    plugins_enabled: bool,
    routing_strategy: String,
    pub proxy_url: String,
    proxy_override: bool,
    pub download_source: VersionDownloadSource,
    custom_download_mirrors: Vec<String>,
    pub active_custom_download_mirror: String,
    prefer_gitcode_downloads: bool,
    routing_session_affinity: bool,
    routing_session_affinity_ttl: String,
    disable_cooling: bool,
    request_retry: u32,
    max_retry_credentials: u32,
    max_retry_interval: i64,
    transient_error_cooldown_seconds: i64,
    streaming_bootstrap_retries: u32,
    #[serde(
        default,
        rename = "reverse-proxy",
        skip_serializing_if = "Option::is_none"
    )]
    reverse_proxy: Option<crate::reverse_proxy::ReverseProxyConfig>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VersionDownloadSource {
    #[default]
    Github,
    Gitcode,
    GhProxy,
    GhFast,
    Custom,
}

impl VersionDownloadSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitcode => "gitcode",
            Self::GhProxy => "gh-proxy",
            Self::GhFast => "gh-fast",
            Self::Custom => "custom",
        }
    }

    fn from_str(value: &str) -> Option<Self> {
        match value.trim() {
            "github" => Some(Self::Github),
            "gitcode" => Some(Self::Gitcode),
            "gh-proxy" => Some(Self::GhProxy),
            "gh-fast" => Some(Self::GhFast),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Github => "GitHub",
            Self::Gitcode => "GitCode",
            Self::GhProxy => "gh-proxy.com",
            Self::GhFast => "ghfast.top",
            Self::Custom => "Custom mirror",
        }
    }

    pub fn github_proxy_prefix(self) -> Option<&'static str> {
        match self {
            Self::GhProxy => Some("https://gh-proxy.com/"),
            Self::GhFast => Some("https://ghfast.top/"),
            Self::Custom => None,
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct VersionDownloadCandidate {
    source: VersionDownloadSource,
    custom_url: Option<String>,
}

impl VersionDownloadCandidate {
    fn builtin(source: VersionDownloadSource) -> Self {
        Self {
            source,
            custom_url: None,
        }
    }

    fn custom(url: &str) -> Self {
        Self {
            source: VersionDownloadSource::Custom,
            custom_url: Some(url.to_string()),
        }
    }

    fn key(&self) -> String {
        self.custom_url
            .as_ref()
            .map(|url| format!("custom:{url}"))
            .unwrap_or_else(|| self.source.as_str().to_string())
    }

    fn display_name(&self) -> String {
        self.custom_url
            .as_ref()
            .and_then(|url| reqwest::Url::parse(url).ok())
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_else(|| self.source.display_name().to_string())
    }

    fn proxy_prefix(&self) -> Option<&str> {
        self.custom_url
            .as_deref()
            .or_else(|| self.source.github_proxy_prefix())
    }
}

fn version_source_url(source: &VersionDownloadCandidate, github_url: &str) -> String {
    source
        .proxy_prefix()
        .map(|prefix| format!("{prefix}{github_url}"))
        .unwrap_or_else(|| github_url.to_string())
}

fn validate_version_download_source(
    source: &VersionDownloadCandidate,
    gitcode_available: bool,
) -> Result<(), String> {
    if source.source == VersionDownloadSource::Gitcode && !gitcode_available {
        return Err("The selected GitCode source is not available for this operation".to_string());
    }
    if source.source == VersionDownloadSource::Custom {
        let url = source
            .custom_url
            .as_deref()
            .ok_or("No custom mirror is selected")?;
        normalize_custom_download_mirror_url(url)?;
    }
    Ok(())
}

fn normalize_custom_download_mirror_url(value: &str) -> Result<String, String> {
    let mut url =
        reqwest::Url::parse(value.trim()).map_err(|error| format!("Invalid mirror URL: {error}"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Mirror URL must be an HTTPS URL without authentication, port, query parameters, or fragment".to_string());
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url.to_string())
}

impl GuiConfigFile {
    fn selected_download_candidate(&self) -> VersionDownloadCandidate {
        if self.download_source == VersionDownloadSource::Custom
            && self
                .custom_download_mirrors
                .contains(&self.active_custom_download_mirror)
        {
            VersionDownloadCandidate::custom(&self.active_custom_download_mirror)
        } else {
            VersionDownloadCandidate::builtin(self.download_source)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowsCloseAction {
    Exit,
    MinimizeToTray,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowsCloseBehavior {
    #[default]
    Ask,
    Exit,
    MinimizeToTray,
}

impl WindowsCloseBehavior {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Exit => "exit",
            Self::MinimizeToTray => "minimize-to-tray",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuiApiKeyEntry {
    pub key: String,
    #[serde(default)]
    pub remark: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct GuiApiAccessRemark {
    provider_section: String,
    api_key_hash: String,
    #[serde(default)]
    record_hash: String,
    remark: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiAccessRemarkLocator {
    provider_name: String,
    base_url: String,
    api_keys: Vec<String>,
    #[serde(default)]
    config_identity: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiAccessRemarkQuery {
    provider_section: String,
    #[serde(flatten)]
    locator: ApiAccessRemarkLocator,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiAccessRemarkUpdate {
    provider_section: String,
    previous_records: Vec<ApiAccessRemarkLocator>,
    records: Vec<ApiAccessRemarkLocator>,
    all_records: Vec<ApiAccessRemarkLocator>,
    remark: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum GuiApiKeyInput {
    Legacy(String),
    Entry(GuiApiKeyEntry),
}

fn deserialize_gui_api_keys<'de, D>(deserializer: D) -> Result<Vec<GuiApiKeyEntry>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let entries = Vec::<GuiApiKeyInput>::deserialize(deserializer)?;
    Ok(entries
        .into_iter()
        .map(|entry| match entry {
            GuiApiKeyInput::Legacy(key) => GuiApiKeyEntry {
                remark: String::new(),
                key,
            },
            GuiApiKeyInput::Entry(entry) => entry,
        })
        .collect())
}

impl GuiConfigFile {
    pub(crate) fn fresh_with_random_secrets() -> Result<Self, String> {
        let mut config = Self::default();
        config.api_keys = vec![random_default_api_key_entry()?];
        config.management_secret_key = generate_management_secret_key()?;
        Ok(config)
    }
}

impl Default for GuiConfigFile {
    fn default() -> Self {
        Self {
            locale: "en".to_string(),
            port: 8317,
            allow_lan: false,
            host: "127.0.0.1".to_string(),
            run_on_startup: false,
            start_core_on_launch: true,
            silent_start: false,
            close_behavior: WindowsCloseBehavior::Ask,
            default_terminal: DEFAULT_AGENT_TERMINAL.to_string(),
            window_width: Some(DEFAULT_MAIN_WINDOW_WIDTH),
            window_height: Some(DEFAULT_MAIN_WINDOW_HEIGHT),
            window_x: None,
            window_y: None,
            auth_dir: DEFAULT_AUTH_DIR.to_string(),
            auth_dir_user_selected: false,
            image_generation_user_selected: false,
            api_keys: vec![default_api_key_entry()],
            api_access_remarks: Vec::new(),
            management_secret_key: LEGACY_DEFAULT_MANAGEMENT_SECRET_KEY.to_string(),
            management_secret_key_unmanaged: false,
            debug: false,
            update_channel: default_update_channel(),
            auto_update: auto_update::AutoUpdateSettings::default(),
            commercial_mode: false,
            logging_to_file: false,
            logs_max_total_size_mb: DEFAULT_LOGS_MAX_TOTAL_SIZE_MB,
            error_logs_max_files: DEFAULT_ERROR_LOGS_MAX_FILES,
            usage_statistics_enabled: true,
            usage_statistics_disabled: None,
            redis_usage_queue_retention_seconds: DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS,
            request_log: false,
            plugins_enabled: true,
            routing_strategy: "round-robin".to_string(),
            proxy_url: String::new(),
            proxy_override: false,
            download_source: VersionDownloadSource::Github,
            custom_download_mirrors: Vec::new(),
            active_custom_download_mirror: String::new(),
            prefer_gitcode_downloads: false,
            routing_session_affinity: false,
            routing_session_affinity_ttl: String::new(),
            disable_cooling: DEFAULT_DISABLE_COOLING,
            request_retry: DEFAULT_REQUEST_RETRY,
            max_retry_credentials: DEFAULT_MAX_RETRY_CREDENTIALS,
            max_retry_interval: DEFAULT_MAX_RETRY_INTERVAL,
            transient_error_cooldown_seconds: DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS,
            streaming_bootstrap_retries: DEFAULT_STREAMING_BOOTSTRAP_RETRIES,
            reverse_proxy: None,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct GuiConfigPresence {
    locale: Option<String>,
    port: Option<u16>,
    allow_lan: Option<bool>,
    host: Option<String>,
    auth_dir: Option<String>,
    api_keys: Option<Vec<GuiApiKeyInput>>,
    api_access_remarks: Option<Vec<GuiApiAccessRemark>>,
    management_secret_key: Option<String>,
    close_behavior: Option<WindowsCloseBehavior>,
    default_terminal: Option<String>,
    start_core_on_launch: Option<bool>,
    silent_start: Option<bool>,
    debug: Option<bool>,
    commercial_mode: Option<bool>,
    logging_to_file: Option<bool>,
    logs_max_total_size_mb: Option<u32>,
    error_logs_max_files: Option<u32>,
    usage_statistics_enabled: Option<bool>,
    redis_usage_queue_retention_seconds: Option<u32>,
    request_log: Option<bool>,
    plugins_enabled: Option<bool>,
    routing_strategy: Option<String>,
    proxy_url: Option<String>,
    proxy_override: Option<bool>,
    download_source: Option<VersionDownloadSource>,
    custom_download_mirrors: Option<Vec<String>>,
    active_custom_download_mirror: Option<String>,
    prefer_gitcode_downloads: Option<bool>,
    routing_session_affinity: Option<bool>,
    routing_session_affinity_ttl: Option<String>,
    disable_cooling: Option<bool>,
    request_retry: Option<u32>,
    max_retry_credentials: Option<u32>,
    max_retry_interval: Option<i64>,
    transient_error_cooldown_seconds: Option<i64>,
    streaming_bootstrap_retries: Option<u32>,
    reverse_proxy: Option<crate::reverse_proxy::ReverseProxyConfig>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct GuiSettings {
    host: String,
    port: u16,
    allow_lan: bool,
    run_on_startup: bool,
    close_behavior: WindowsCloseBehavior,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct VersionSourceSettings {
    source: String,
    gitcode_available: bool,
    custom_mirrors: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SoftwareSettings {
    close_behavior: WindowsCloseBehavior,
    autostart_enabled: bool,
    start_core_on_launch: bool,
    silent_start_enabled: bool,
    default_terminal: String,
    available_terminals: Vec<AgentTerminalOption>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SoftwareSettingsInput {
    close_behavior: WindowsCloseBehavior,
    autostart_enabled: bool,
    start_core_on_launch: bool,
    silent_start_enabled: bool,
    default_terminal: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentConfigStatus {
    id: String,
    name: String,
    supported_platform: bool,
    installed: bool,
    plugin_installed: bool,
    launch_targets: Vec<AgentLaunchTarget>,
    version: Option<String>,
    cli_version: Option<String>,
    app_version: Option<String>,
    plugin_version: Option<String>,
    config_paths: Vec<String>,
    config_exists: bool,
    config_valid: bool,
    configured: bool,
    configuration_synchronized: bool,
    connection_state: String,
    current_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_api_key: Option<String>,
    oauth_configuration: bool,
    codex_native_oauth: bool,
    codex_openai_provider: bool,
    codex_remote_compaction: bool,
    modification_enabled: bool,
    modification_state: String,
    backup_available: bool,
    applied_model: Option<String>,
    claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    warnings: Vec<String>,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentLaunchTarget {
    id: String,
    label: String,
    detail: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeepSeekHarnessLaunchOptions {
    mode: String,
    web_host: Option<String>,
    web_port: Option<u16>,
    open_browser: Option<bool>,
    #[serde(default)]
    trusted_hosts: Vec<String>,
    task: Option<String>,
    profile: Option<String>,
    #[serde(default)]
    patches: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeepSeekHarnessProcessStatus {
    running: bool,
    pid: Option<u32>,
    mode: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfigActionResult {
    outcome: String,
    enabled: bool,
    model: Option<String>,
    pub changed_files: Vec<String>,
    conflict_files: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PiProviderUpdateStatus {
    installed_version: Option<String>,
    latest_version: Option<String>,
    update_available: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CodexModelCatalogUpdateResult {
    outcome: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentModelOption {
    name: String,
    alias: Option<String>,
    #[serde(default)]
    is_alias: bool,
    #[serde(default)]
    context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_modalities: Option<Vec<String>>,
    #[serde(skip)]
    harness_metadata: Option<serde_json::Value>,
    #[serde(skip)]
    reasoning_levels: Vec<String>,
}


#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeDesktopModelMappings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desktop_models: Option<Vec<ClaudeDesktopModelMapping>>,
    #[serde(default)]
    opus: String,
    #[serde(default)]
    sonnet: String,
    #[serde(default)]
    haiku: String,
    #[serde(default)]
    fable: String,
    #[serde(default)]
    fable_1m: bool,
    #[serde(default)]
    opus_1m: bool,
    #[serde(default)]
    sonnet_1m: bool,
    #[serde(default)]
    haiku_1m: bool,
    #[serde(default = "default_claude_code_max_context_tokens")]
    max_context_tokens: u64,
    #[serde(default = "default_claude_auto_compact_pct")]
    auto_compact_pct: u8,
    #[serde(default)]
    disable_auto_compact: bool,
    /// Keep Claude Code's session/default model selection under CPA control.
    /// Defaults to true for backwards compatibility with existing profiles.
    #[serde(default = "default_true")]
    manage_default_model: bool,
    /// Set CLAUDE_CODE_SUBAGENT_MODEL when enabled; otherwise allow inheritance.
    /// Defaults to true for backwards compatibility with existing profiles.
    #[serde(default = "default_true")]
    manage_subagent_model: bool,
    /// Optional explicit model written to the root Claude Code `model` setting.
    #[serde(default)]
    startup_model: Option<String>,
    /// Optional explicit model written to CLAUDE_CODE_SUBAGENT_MODEL.
    #[serde(default)]
    subagent_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_language: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeDesktopModelMapping {
    #[serde(default)]
    model: String,
    #[serde(default)]
    alias: String,
    #[serde(default)]
    context_1m: bool,
}

impl ClaudeDesktopModelMapping {
    fn model_id(&self) -> &str {
        if self.alias.trim().is_empty() {
            self.model.trim()
        } else {
            self.alias.trim()
        }
    }

    fn source_or_alias(&self) -> &str {
        if self.model.trim().is_empty() {
            self.alias.trim()
        } else {
            self.model.trim()
        }
    }

    fn has_mapping(&self) -> bool {
        !self.model.trim().is_empty()
            && !self.alias.trim().is_empty()
            && !self.model.trim().eq_ignore_ascii_case(self.alias.trim())
    }
}

fn default_claude_code_max_context_tokens() -> u64 {
    DEFAULT_CLAUDE_CONTEXT_WINDOW
}

fn default_claude_auto_compact_pct() -> u8 {
    DEFAULT_CLAUDE_AUTO_COMPACT_PCT
}

pub fn default_true() -> bool {
    true
}

fn default_update_channel() -> String {
    // Official packages use their explicit family; retain the historic default for older builds.
    let preview = match option_env!("ECPA_RELEASE_FAMILY") {
        Some(family) => family == "preview",
        None => app_version_series::is_preview_package(env!("CARGO_PKG_VERSION")),
    };
    if preview {
        "preview".to_string()
    } else {
        "stable".to_string()
    }
}

impl ClaudeDesktopModelMappings {
    fn all(model: &str) -> Self {
        Self {
            desktop_models: None,
            opus: model.to_string(),
            sonnet: model.to_string(),
            haiku: model.to_string(),
            fable: model.to_string(),
            fable_1m: false,
            opus_1m: false,
            sonnet_1m: false,
            haiku_1m: false,
            max_context_tokens: default_claude_code_max_context_tokens(),
            auto_compact_pct: default_claude_auto_compact_pct(),
            disable_auto_compact: false,
            manage_default_model: true,
            manage_subagent_model: true,
            startup_model: None,
            subagent_model: None,
            response_language: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CodexModelDefinition {
    id: String,
    display_name: Option<String>,
    description: Option<String>,
    context_window: Option<u64>,
    reasoning_levels: Vec<String>,
    supports_tools: Option<bool>,
}

// Coordinates in the configuration arrays; never persisted into CPA configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelAliasPosition {
    section: String,
    provider_index: Option<usize>,
    model_index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThinkingAliasEntry {
    position: ModelAliasPosition,
    source_model: String,
    alias: String,
    effort: Option<String>,
    provider: String,
    kind: String,
    oauth_channel: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SpeedAliasEntry {
    position: ModelAliasPosition,
    source_model: String,
    alias: String,
    service_tier: String,
    provider: String,
    kind: String,
    oauth_channel: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ThinkingAliasSource {
    id: String,
    model: String,
    display_name: Option<String>,
    provider: String,
    kind: String,
    protocol: String,
    reasoning_levels: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ThinkingAliasSourceLocation {
    Oauth {
        channel: String,
        force_mapping: bool,
    },
    ConfigModel {
        section: &'static str,
        provider_index: usize,
        model_index: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedThinkingAliasSource {
    source: ThinkingAliasSource,
    location: ThinkingAliasSourceLocation,
}

#[cfg(test)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentModificationRecord {
    version: u8,
    client: String,
    phase: String,
    model: String,
    files: Vec<AgentModificationFile>,
}

#[cfg(test)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentModificationFile {
    path: PathBuf,
    backup_path: PathBuf,
    existed_before: bool,
    original_sha256: Option<String>,
    managed_sha256: String,
}

#[cfg(test)]
struct AgentModificationInspection {
    enabled: bool,
    state: String,
    backup_available: bool,
    warnings: Vec<String>,
}

#[cfg(test)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentAppliedState {
    version: u8,
    client: String,
    model: String,
    #[serde(default)]
    configuration_revision: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    backup_files: Vec<AgentAppliedBackupFile>,
    updated_at_unix: u64,
}

#[cfg(test)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentAppliedBackupFile {
    path: PathBuf,
    backup_path: PathBuf,
    existed_before: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentClient {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    OpenCode,
    OpenClaw,
    Hermes,
    DeepSeekHarness,
    ZCode,
    WorkBuddy,
    AntigravityCli,
    CopilotCli,
    VscodeCopilot,
    KimiCode,
    GrokBuild,
    Omp,
}

#[derive(Clone, Debug)]
enum DesktopAppTarget {
    Application(PathBuf),
    #[cfg(target_os = "windows")]
    WindowsAppId(String),
}

impl AgentClient {
    fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "claude-code" => Ok(Self::ClaudeCode),
            "claude-desktop" => Ok(Self::ClaudeDesktop),
            "codex" => Ok(Self::Codex),
            "opencode" => Ok(Self::OpenCode),
            "openclaw" => Ok(Self::OpenClaw),
            "hermes" => Ok(Self::Hermes),
            "deepseek-harness" => Ok(Self::DeepSeekHarness),
            "zcode" => Ok(Self::ZCode),
            "workbuddy" => Ok(Self::WorkBuddy),
            "antigravity-cli" => Ok(Self::AntigravityCli),
            "copilot-cli" => Ok(Self::CopilotCli),
            "vscode-copilot" => Ok(Self::VscodeCopilot),
            "kimi-code" => Ok(Self::KimiCode),
            "grok-build" => Ok(Self::GrokBuild),
            "omp" => Ok(Self::Omp),
            _ => Err(format!("Unsupported agent client: {value}")),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::ClaudeDesktop => "claude-desktop",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::OpenClaw => "openclaw",
            Self::Hermes => "hermes",
            Self::DeepSeekHarness => "deepseek-harness",
            Self::ZCode => "zcode",
            Self::WorkBuddy => "workbuddy",
            Self::AntigravityCli => "antigravity-cli",
            Self::CopilotCli => "copilot-cli",
            Self::VscodeCopilot => "vscode-copilot",
            Self::KimiCode => "kimi-code",
            Self::GrokBuild => "grok-build",
            Self::Omp => "omp",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::ClaudeDesktop => "Claude Desktop",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::OpenClaw => "OpenClaw",
            Self::Hermes => "Hermes Agent",
            Self::DeepSeekHarness => "DeepSeek Harness",
            Self::ZCode => "ZCode",
            Self::WorkBuddy => "WorkBuddy",
            Self::AntigravityCli => "Antigravity CLI",
            Self::CopilotCli => "Copilot CLI",
            Self::VscodeCopilot => "VSCode Copilot",
            Self::KimiCode => "Kimi Code",
            Self::GrokBuild => "Grok Build",
            Self::Omp => "Oh My Pi",
        }
    }

    fn supported_platform(self) -> bool {
        self != Self::ClaudeDesktop
            || cfg!(any(
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))
    }

    fn executable_names(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => &["claude"],
            Self::ClaudeDesktop => &[],
            Self::Codex => &["codex"],
            Self::OpenCode => &["opencode"],
            Self::OpenClaw => &["openclaw"],
            Self::Hermes => &["hermes"],
            Self::DeepSeekHarness => &["dsh"],
            Self::ZCode => &["zcode"],
            Self::WorkBuddy => &[],
            Self::AntigravityCli => &["agy"],
            Self::CopilotCli => &["copilot"],
            Self::VscodeCopilot => &["code"],
            Self::KimiCode => &["kimi"],
            Self::GrokBuild => &["grok"],
            Self::Omp => &["omp"],
        }
    }
}

struct AgentFileUpdate {
    path: PathBuf,
    after: String,
}

struct AgentConfigurationOptions<'a> {
    models: &'a [AgentModelOption],
    codex_catalog: Option<&'a str>,
    oauth_configuration: bool,
    claude_code_model_mappings: Option<&'a ClaudeDesktopModelMappings>,
    claude_desktop_model_mappings: Option<&'a ClaudeDesktopModelMappings>,
}

struct PreparedAgentModels {
    models: Vec<AgentModelOption>,
    codex_catalog: Option<String>,
}

type FileSnapshot = (PathBuf, Option<Vec<u8>>);
#[cfg(test)]
type AgentRecordExtension = (AgentModificationRecord, Vec<FileSnapshot>);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuiNetworkSettings {
    port: u16,
    allow_lan: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuiNetworkRoutingSettings {
    port: u16,
    allow_lan: bool,
    routing_session_affinity: bool,
    routing_session_affinity_ttl: String,
    #[serde(default)]
    disable_cooling: bool,
    request_retry: u32,
    max_retry_credentials: u32,
    max_retry_interval: i64,
    streaming_bootstrap_retries: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuiNetworkEndpointSettings {
    host: String,
    port: u16,
    #[serde(default)]
    proxy_url: Option<String>,
    #[serde(default)]
    proxy_override: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuiRetrySettings {
    #[serde(default)]
    disable_cooling: bool,
    request_retry: u32,
    max_retry_credentials: u32,
    max_retry_interval: i64,
    #[allow(dead_code)]
    #[serde(default = "default_transient_error_cooldown_seconds")]
    transient_error_cooldown_seconds: i64,
    streaming_bootstrap_retries: u32,
}

fn default_transient_error_cooldown_seconds() -> i64 {
    DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuiSessionRoutingSettings {
    routing_session_affinity: bool,
    routing_session_affinity_ttl: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreTlsSettings {
    enabled: bool,
    cert: String,
    key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreSensitiveWordsSettings {
    antigravity_sensitive_words: Vec<String>,
    devin_sensitive_words: Vec<String>,
    #[serde(default)]
    antigravity_sensitive_words_replace: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    devin_sensitive_words_replace: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoreLoggingSettingsInput {
    debug: bool,
    commercial_mode: bool,
    logging_to_file: bool,
    logs_max_total_size_mb: u32,
    error_logs_max_files: u32,
    usage_statistics_enabled: bool,
    redis_usage_queue_retention_seconds: u32,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreConfigSettings {
    #[serde(skip_serializing)]
    host: String,
    #[serde(skip_serializing)]
    port: u16,
    #[serde(skip_serializing)]
    auth_dir: String,
    api_keys: Vec<String>,
    /// Whether the kernel configuration sets `auth-dir`; otherwise `auth_dir` is the kernel default.
    #[serde(skip_serializing)]
    auth_dir_configured: bool,
    /// Whether the kernel configuration declares API keys other than the example placeholders.
    #[serde(skip_serializing)]
    api_keys_configured: bool,
    management_secret_configured: bool,
    debug: bool,
    commercial_mode: bool,
    logging_to_file: bool,
    logs_max_total_size_mb: u32,
    error_logs_max_files: u32,
    usage_statistics_enabled: bool,
    redis_usage_queue_retention_seconds: u32,
    request_log: bool,
    plugins_enabled: bool,
    routing_strategy: String,
    proxy_url: String,
    routing_session_affinity: bool,
    routing_session_affinity_ttl: String,
    disable_cooling: bool,
    request_retry: u32,
    max_retry_credentials: u32,
    max_retry_interval: i64,
    transient_error_cooldown_seconds: i64,
    streaming_bootstrap_retries: u32,
    #[allow(dead_code)]
    #[serde(skip_serializing)]
    management_secret_key: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreApiKeyView {
    api_key: String,
    remark: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CoreConfigView {
    host: String,
    api_keys: Vec<CoreApiKeyView>,
    management_secret_configured: bool,
    management_secret_is_legacy_default: bool,
    management_secret_readable: bool,
    management_secret_masked: Option<String>,
    port: u16,
    allow_lan: bool,
    debug: bool,
    commercial_mode: bool,
    logging_to_file: bool,
    logs_max_total_size_mb: u32,
    error_logs_max_files: u32,
    usage_statistics_enabled: bool,
    redis_usage_queue_retention_seconds: u32,
    request_log: bool,
    plugins_enabled: bool,
    routing_strategy: String,
    proxy_url: String,
    proxy_override: bool,
    routing_session_affinity: bool,
    routing_session_affinity_ttl: String,
    disable_cooling: bool,
    request_retry: u32,
    max_retry_credentials: u32,
    max_retry_interval: i64,
    streaming_bootstrap_retries: u32,
}

impl Default for CoreInstallTask {
    fn default() -> Self {
        Self {
            running: false,
            cancellable: false,
            phase: "Idle".to_string(),
            downloaded: 0,
            total: None,
            percent: None,
            message: None,
            result: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoreMetadata {
    version: String,
    asset_name: String,
    installed_at_unix: u64,
}

struct DownloadedArchive {
    size: u64,
    sha256: String,
}

impl CoreDownloadState {
    fn silent() -> Self {
        Self { silent: true, ..Self::default() }
    }
    fn start(&self, token: CancellationToken, version: Option<String>) -> Result<(), String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Kernel installation status lock is poisoned".to_string())?;

        if inner.running {
            return Err("A kernel installation task is already running".to_string());
        }

        inner.running = true;
        inner.token = Some(token);
        inner.task = CoreInstallTask {
            running: true,
            cancellable: true,
            phase: version
                .map(|version| format!("Preparing to install {version}"))
                .unwrap_or_else(|| "Preparing to install the latest version".to_string()),
            downloaded: 0,
            total: None,
            percent: None,
            message: None,
            result: None,
        };

        Ok(())
    }

    pub fn cancel(&self) {
        if let Ok(inner) = self.inner.lock() {
            if let Some(token) = &inner.token {
                token.cancel();
            }
        }
    }

    fn snapshot(&self) -> CoreInstallTask {
        self.inner
            .lock()
            .map(|inner| inner.task.clone())
            .unwrap_or_default()
    }

    fn progress(
        &self,
        app: &crate::runtime::AppHandle,
        phase: &str,
        downloaded: u64,
        total: Option<u64>,
        cancellable: bool,
    ) {
        if self.silent {
            return;
        }
        let percent = total
            .filter(|total| *total > 0)
            .map(|total| downloaded as f64 * 100.0 / total as f64);

        let task = {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };

            inner.task.running = inner.running;
            inner.task.cancellable = cancellable;
            inner.task.phase = phase.to_string();
            inner.task.downloaded = downloaded;
            inner.task.total = total;
            inner.task.percent = percent;
            inner.task.clone()
        };

        let _ = app.emit(CORE_INSTALL_PROGRESS_EVENT, task);
    }

    fn finish(&self, app: &crate::runtime::AppHandle, result: Result<CoreInstallResult, String>) {
        let task = {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };

            inner.running = false;
            inner.token = None;
            inner.task.running = false;
            inner.task.cancellable = false;

            match result {
                Ok(result) => {
                    inner.task.phase = "Installation complete".to_string();
                    inner.task.downloaded = 1;
                    inner.task.total = Some(1);
                    inner.task.percent = Some(100.0);
                    inner.task.message = Some(format!("{} installation complete", result.version));
                    inner.task.result = Some(result);
                }
                Err(error) => {
                    inner.task.phase = if error.to_ascii_lowercase().contains("cancel") {
                        "Canceled".to_string()
                    } else {
                        "Installation failed".to_string()
                    };
                    inner.task.message = Some(error);
                    inner.task.result = None;
                }
            }

            inner.task.clone()
        };

        let _ = app.emit(CORE_INSTALL_PROGRESS_EVENT, task);
    }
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

impl CoreProcessState {
    pub fn new(starting: bool) -> Self {
        Self {
            remote_selected: AtomicBool::new(false),
            recovery: core_recovery::CoreRecovery::default(),
            child: Mutex::new(None),
            adopted_processes: Mutex::new(Vec::new()),
            active_endpoint: Mutex::new(None),
            starting: AtomicBool::new(starting),
            shutting_down: AtomicBool::new(false),
            shutdown_complete: AtomicBool::new(false),
            preserve_on_exit: AtomicBool::new(false),
        }
    }

    fn set_active_endpoint(&self, host: String, port: u16) {
        if let Ok(mut endpoint) = self.active_endpoint.lock() {
            *endpoint = Some((host, port));
        }
    }

    fn active_endpoint(&self) -> Option<(String, u16)> {
        self.active_endpoint
            .lock()
            .ok()
            .and_then(|endpoint| endpoint.clone())
    }

    fn clear_active_endpoint(&self) {
        if let Ok(mut endpoint) = self.active_endpoint.lock() {
            *endpoint = None;
        }
    }

    fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    fn ensure_active(&self) -> Result<(), String> {
        if self.remote_selected.load(Ordering::Acquire) { return Err("Remote CPA selected".into()); }
        if self.is_shutting_down() || self.preserve_on_exit.load(Ordering::Acquire) {
            Err("Application is exiting; kernel operation canceled".to_string())
        } else {
            Ok(())
        }
    }

    fn is_starting(&self) -> bool {
        self.starting.load(Ordering::Acquire)
    }

    fn set_starting(&self, starting: bool) {
        self.starting.store(starting, Ordering::Release);
    }

    fn managed_pid(&self) -> Option<u32> {
        if let Ok(mut child) = self.child.lock() {
            if let Some(process) = child.as_mut() {
                match process.try_wait() {
                    Ok(None) => return Some(process.id()),
                    Ok(Some(exit)) => {
                        self.recovery.exited(format!("PID {}: {exit}", process.id()));
                        *child = None;
                        self.clear_active_endpoint();
                    }
                    // A status-check error is not proof of exit. Dropping a live
                    // CoreChild would terminate its Windows job and create an outage.
                    Err(_) => return Some(process.id()),
                }
            }
        }

        self.adopted_processes
            .lock()
            .ok()
            .and_then(|mut processes| {
                let had_processes = !processes.is_empty();
                processes.retain(|process| {
                    process_executable_path(process.process_id)
                        .as_deref()
                        .is_some_and(|path| executable_paths_match(&process.binary_path, path))
                });
                if had_processes && processes.is_empty() {
                    self.recovery.exited("Adopted kernel process exited".into());
                    self.clear_active_endpoint();
                }
                processes.first().map(|process| process.process_id)
            })
    }

    fn take_child(&self) -> Option<CoreChild> {
        self.child.lock().ok().and_then(|mut child| child.take())
    }

    fn adopt_process_ids(&self, binary_path: &Path, process_ids: Vec<u32>) -> Result<(), String> {
        let mut adopted = self
            .adopted_processes
            .lock()
            .map_err(|_| "Adopted kernel process status lock is poisoned".to_string())?;
        *adopted = process_ids
            .into_iter()
            .filter(|process_id| is_process_alive(*process_id))
            .map(|process_id| AdoptedCoreProcess {
                process_id,
                binary_path: binary_path.to_path_buf(),
            })
            .collect();
        adopted.sort_unstable_by_key(|process| process.process_id);
        adopted.dedup_by_key(|process| process.process_id);
        if !adopted.is_empty() {
            self.recovery.running();
        }
        Ok(())
    }

    fn clear_adopted_processes(&self) -> Result<(), String> {
        self.adopted_processes
            .lock()
            .map(|mut processes| processes.clear())
            .map_err(|_| "Adopted kernel process status lock is poisoned".to_string())
    }

    fn take_adopted_processes(&self) -> Vec<AdoptedCoreProcess> {
        self.adopted_processes
            .lock()
            .map(|mut processes| std::mem::take(&mut *processes))
            .unwrap_or_default()
    }

    fn store_child(&self, child: CoreChild) -> Result<u32, String> {
        self.ensure_active()?;
        let pid = child.id();
        self.clear_adopted_processes()?;
        let mut managed_child = self
            .child
            .lock()
            .map_err(|_| "Kernel process status lock is poisoned".to_string())?;
        *managed_child = Some(child);
        self.recovery.running();
        Ok(pid)
    }
}

impl GuiConfigState {
    pub fn new(config: GuiConfigFile) -> Self {
        Self {
            inner: Mutex::new(config),
        }
    }

    pub fn snapshot(&self) -> Result<GuiConfigFile, String> {
        if let Ok(config) = remote_cpa::AGENT_CONFIG.try_with(Clone::clone) { return Ok(config); }
        self.inner
            .lock()
            .map(|config| config.clone())
            .map_err(|_| "GUI configuration status lock is poisoned".to_string())
    }

    pub fn replace_external(&self, config: GuiConfigFile) -> Result<(), String> {
        let mut current = self
            .inner
            .lock()
            .map_err(|_| "GUI configuration status lock is poisoned".to_string())?;
        *current = config;
        Ok(())
    }

    fn replace_core_settings_external(
        &self,
        settings: &CoreConfigSettings,
    ) -> Result<GuiConfigFile, String> {
        let mut current = self
            .inner
            .lock()
            .map_err(|_| "GUI configuration status lock is poisoned".to_string())?;
        let mut config = current.clone();
        apply_core_settings_to_gui_config(&mut config, settings);
        apply_external_core_proxy_override(&mut config, settings)?;
        sanitize_gui_config(&mut config)?;
        validate_gui_config(&config)?;
        *current = config.clone();
        Ok(config)
    }

    fn update_network(&self, port: u16, allow_lan: bool) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.port = port;
            config.allow_lan = allow_lan;
            config.host = if allow_lan { "0.0.0.0" } else { "127.0.0.1" }.to_string();
            Ok(())
        })
    }

    fn update_network_routing(&self, settings: &GuiConfigFile) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.port = settings.port;
            config.allow_lan = settings.allow_lan;
            config.host = settings.host.clone();
            config.proxy_url = settings.proxy_url.clone();
            config.routing_session_affinity = settings.routing_session_affinity;
            config.routing_session_affinity_ttl = settings.routing_session_affinity_ttl.clone();
            config.disable_cooling = settings.disable_cooling;
            config.request_retry = settings.request_retry;
            config.max_retry_credentials = settings.max_retry_credentials;
            config.max_retry_interval = settings.max_retry_interval;
            config.transient_error_cooldown_seconds = settings.transient_error_cooldown_seconds;
            config.streaming_bootstrap_retries = settings.streaming_bootstrap_retries;
            Ok(())
        })
    }

    fn update_network_endpoint(&self, settings: &GuiConfigFile) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.host = settings.host.clone();
            config.allow_lan = settings.allow_lan;
            config.port = settings.port;
            config.proxy_url = settings.proxy_url.clone();
            config.proxy_override = settings.proxy_override;
            Ok(())
        })
    }

    fn update_retry_settings(&self, settings: &GuiConfigFile) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.disable_cooling = settings.disable_cooling;
            config.request_retry = settings.request_retry;
            config.max_retry_credentials = settings.max_retry_credentials;
            config.max_retry_interval = settings.max_retry_interval;
            config.transient_error_cooldown_seconds = settings.transient_error_cooldown_seconds;
            config.streaming_bootstrap_retries = settings.streaming_bootstrap_retries;
            Ok(())
        })
    }

    fn update_session_routing(&self, settings: &GuiConfigFile) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.routing_session_affinity = settings.routing_session_affinity;
            config.routing_session_affinity_ttl = settings.routing_session_affinity_ttl.clone();
            Ok(())
        })
    }

    fn set_run_on_startup(&self, run_on_startup: bool) -> Result<GuiConfigFile, String> {
        let mut current = self
            .inner
            .lock()
            .map_err(|_| "GUI configuration status lock is poisoned".to_string())?;
        if current.run_on_startup == run_on_startup {
            return Ok(current.clone());
        }
        let mut config = current.clone();
        config.run_on_startup = run_on_startup;
        sanitize_gui_config(&mut config)?;
        patch_gui_config_fields_on_disk(&config, |root| {
            set_codex_table_item(
                root,
                "run-on-startup",
                toml_edit::value(config.run_on_startup),
            );
        })?;
        *current = config.clone();
        Ok(config)
    }

    pub fn set_close_behavior(
        &self,
        close_behavior: WindowsCloseBehavior,
    ) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.close_behavior = close_behavior;
            Ok(())
        })
    }

    fn set_software_preferences(
        &self,
        close_behavior: WindowsCloseBehavior,
        start_core_on_launch: bool,
        silent_start: bool,
        default_terminal: String,
    ) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.close_behavior = close_behavior;
            config.start_core_on_launch = start_core_on_launch;
            config.silent_start = silent_start;
            config.default_terminal = normalize_agent_terminal(&default_terminal);
            Ok(())
        })
    }

    fn set_locale(&self, locale: String) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.locale = normalize_app_locale(&locale).to_string();
            Ok(())
        })
    }

    fn set_download_source(
        &self,
        download_source: VersionDownloadSource,
    ) -> Result<GuiConfigFile, String> {
        self.set_download_candidate(VersionDownloadCandidate::builtin(download_source))
    }

    fn set_update_channel(&self, update_channel: &str) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.update_channel = update_channel.to_string();
            Ok(())
        })
    }

    fn set_download_candidate(
        &self,
        candidate: VersionDownloadCandidate,
    ) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            if let Some(url) = &candidate.custom_url {
                if !config.custom_download_mirrors.contains(url) {
                    return Err("Custom mirror does not exist".to_string());
                }
                config.active_custom_download_mirror = url.clone();
            }
            config.download_source = candidate.source;
            config.prefer_gitcode_downloads = candidate.source == VersionDownloadSource::Gitcode;
            Ok(())
        })
    }

    pub fn set_window_geometry(
        &self,
        size: SavedWindowSize,
        position: Option<(i32, i32)>,
    ) -> Result<GuiConfigFile, String> {
        let mut current = self
            .inner
            .lock()
            .map_err(|_| "GUI configuration status lock is poisoned".to_string())?;
        let next_width = Some(size.width);
        let next_height = Some(size.height);
        let next_x = position.map(|(x, _)| x);
        let next_y = position.map(|(_, y)| y);
        if current.window_width == next_width
            && current.window_height == next_height
            && current.window_x == next_x
            && current.window_y == next_y
        {
            return Ok(current.clone());
        }
        let mut config = current.clone();
        config.window_width = next_width;
        config.window_height = next_height;
        config.window_x = next_x;
        config.window_y = next_y;
        sanitize_gui_config(&mut config)?;
        patch_gui_config_fields_on_disk(&config, |root| {
            for (key, dimension) in [
                ("window-width", config.window_width),
                ("window-height", config.window_height),
            ] {
                if let Some(dimension) = dimension {
                    set_codex_table_item(root, key, toml_edit::value(i64::from(dimension)));
                } else {
                    root.remove(key);
                }
            }
            for (key, coordinate) in [("window-x", config.window_x), ("window-y", config.window_y)]
            {
                if let Some(coordinate) = coordinate {
                    set_codex_table_item(root, key, toml_edit::value(i64::from(coordinate)));
                } else {
                    root.remove(key);
                }
            }
        })?;
        *current = config.clone();
        Ok(config)
    }

    fn set_management_secret_key(&self, secret_key: String) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.management_secret_key = secret_key;
            config.management_secret_key_unmanaged = false;
            Ok(())
        })
    }

    fn sync_core_settings(&self, settings: &CoreConfigSettings) -> Result<GuiConfigFile, String> {
        self.sync_core_settings_internal(settings, None, false, false, None)
    }

    fn sync_core_logging_settings(&self, settings: &CoreConfigSettings) -> Result<GuiConfigFile, String> {
        self.sync_core_settings_internal(settings, None, false, true, None)
    }

    fn sync_core_settings_external(
        &self,
        settings: &CoreConfigSettings,
    ) -> Result<GuiConfigFile, String> {
        self.sync_core_settings_internal(settings, None, true, false, None)
    }

    fn sync_core_settings_with_api_key(
        &self,
        settings: &CoreConfigSettings,
        added_api_key: Option<GuiApiKeyEntry>,
    ) -> Result<GuiConfigFile, String> {
        self.sync_core_settings_internal(settings, added_api_key, false, false, None)
    }

    fn sync_core_settings_internal(
        &self,
        settings: &CoreConfigSettings,
        added_api_key: Option<GuiApiKeyEntry>,
        apply_external_proxy: bool,
        save_usage_preference: bool,
        management_key_override: Option<&str>,
    ) -> Result<GuiConfigFile, String> {
        self.update(|config| {
            config.api_keys = merge_core_api_keys_with_gui_metadata(
                &config.api_keys,
                &settings.api_keys,
                added_api_key.as_ref(),
            );
            config.host = settings.host.clone();
            config.port = settings.port;
            config.allow_lan = !is_loopback_host(&settings.host);
            config.auth_dir = settings.auth_dir.clone();
            config.debug = settings.debug;
            config.commercial_mode = settings.commercial_mode;
            config.logging_to_file = settings.logging_to_file;
            config.logs_max_total_size_mb = settings.logs_max_total_size_mb;
            config.error_logs_max_files = settings.error_logs_max_files;
            config.usage_statistics_enabled = settings.usage_statistics_enabled;
            if save_usage_preference {
                config.usage_statistics_disabled = (!settings.usage_statistics_enabled).then_some(true);
            }
            config.redis_usage_queue_retention_seconds =
                settings.redis_usage_queue_retention_seconds;
            config.request_log = settings.request_log;
            if let Some(secret_key) = management_key_override.or_else(|| {
                settings.management_secret_key.as_deref()
                    .filter(|secret_key| !is_hashed_management_secret_key(secret_key))
            }) {
                config.management_secret_key = secret_key.to_string();
                config.management_secret_key_unmanaged = management_key_override == Some("");
            }
            config.plugins_enabled = settings.plugins_enabled;
            config.routing_strategy = settings.routing_strategy.clone();
            config.routing_session_affinity = settings.routing_session_affinity;
            config.routing_session_affinity_ttl = settings.routing_session_affinity_ttl.clone();
            config.disable_cooling = settings.disable_cooling;
            config.request_retry = settings.request_retry;
            config.max_retry_credentials = settings.max_retry_credentials;
            config.max_retry_interval = settings.max_retry_interval;
            config.transient_error_cooldown_seconds = settings.transient_error_cooldown_seconds;
            config.streaming_bootstrap_retries = settings.streaming_bootstrap_retries;
            if apply_external_proxy {
                apply_external_core_proxy_override(config, settings)?;
            }
            Ok(())
        })
    }

    fn update<F>(&self, update: F) -> Result<GuiConfigFile, String>
    where
        F: FnOnce(&mut GuiConfigFile) -> Result<(), String>,
    {
        let mut current = self
            .inner
            .lock()
            .map_err(|_| "GUI configuration status lock is poisoned".to_string())?;
        let mut config = current.clone();
        update(&mut config)?;
        sanitize_gui_config(&mut config)?;
        write_gui_config(&config)?;
        *current = config.clone();
        Ok(config)
    }
}

impl From<&GuiConfigFile> for GuiSettings {
    fn from(config: &GuiConfigFile) -> Self {
        Self {
            host: config.host.clone(),
            port: config.port,
            allow_lan: config.allow_lan,
            run_on_startup: config.run_on_startup,
            close_behavior: config.close_behavior,
        }
    }
}

impl From<&GuiConfigFile> for CoreConfigSettings {
    fn from(config: &GuiConfigFile) -> Self {
        Self {
            host: config.host.clone(),
            port: config.port,
            auth_dir: config.auth_dir.clone(),
            api_keys: gui_api_key_values(&config.api_keys),
            auth_dir_configured: true,
            api_keys_configured: true,
            management_secret_configured: !config.management_secret_key.is_empty(),
            debug: config.debug,
            commercial_mode: config.commercial_mode,
            logging_to_file: config.logging_to_file,
            logs_max_total_size_mb: config.logs_max_total_size_mb,
            error_logs_max_files: config.error_logs_max_files,
            usage_statistics_enabled: config.usage_statistics_enabled,
            redis_usage_queue_retention_seconds: config.redis_usage_queue_retention_seconds,
            request_log: config.request_log,
            plugins_enabled: config.plugins_enabled,
            routing_strategy: config.routing_strategy.clone(),
            proxy_url: config.proxy_url.clone(),
            routing_session_affinity: config.routing_session_affinity,
            routing_session_affinity_ttl: config.routing_session_affinity_ttl.clone(),
            disable_cooling: config.disable_cooling,
            request_retry: config.request_retry,
            max_retry_credentials: config.max_retry_credentials,
            max_retry_interval: config.max_retry_interval,
            transient_error_cooldown_seconds: config.transient_error_cooldown_seconds,
            streaming_bootstrap_retries: config.streaming_bootstrap_retries,
            management_secret_key: Some(config.management_secret_key.clone()),
        }
    }
}

impl From<&GuiConfigFile> for CoreConfigView {
    fn from(config: &GuiConfigFile) -> Self {
        Self {
            host: config.host.clone(),
            api_keys: config
                .api_keys
                .iter()
                .map(|entry| CoreApiKeyView {
                    api_key: entry.key.clone(),
                    remark: entry.remark.clone(),
                })
                .collect(),
            management_secret_configured: !config.management_secret_key.is_empty(),
            management_secret_is_legacy_default: is_legacy_default_secret(
                &config.management_secret_key,
            ),
            management_secret_readable: !config.management_secret_key.trim().is_empty()
                && !is_hashed_management_secret_key(&config.management_secret_key),
            management_secret_masked: mask_management_secret_key(&config.management_secret_key),
            port: config.port,
            allow_lan: config.allow_lan,
            debug: config.debug,
            commercial_mode: config.commercial_mode,
            logging_to_file: config.logging_to_file,
            logs_max_total_size_mb: config.logs_max_total_size_mb,
            error_logs_max_files: config.error_logs_max_files,
            usage_statistics_enabled: config.usage_statistics_enabled,
            redis_usage_queue_retention_seconds: config.redis_usage_queue_retention_seconds,
            request_log: config.request_log,
            plugins_enabled: config.plugins_enabled,
            routing_strategy: config.routing_strategy.clone(),
            proxy_url: config.proxy_url.clone(),
            proxy_override: config.proxy_override,
            routing_session_affinity: config.routing_session_affinity,
            routing_session_affinity_ttl: config.routing_session_affinity_ttl.clone(),
            disable_cooling: config.disable_cooling,
            request_retry: config.request_retry,
            max_retry_credentials: config.max_retry_credentials,
            max_retry_interval: config.max_retry_interval,
            streaming_bootstrap_retries: config.streaming_bootstrap_retries,
        }
    }
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    size: Option<u64>,
    digest: Option<String>,
}

/// Executes internal helper CLI subcommands (`--cpa-acp-tools`, `--cpa-copilot-cli`,
/// Antigravity helper, `--portable-update-helper`). Returns `Some(exit_code)` if the
/// process handled a helper invocation and should exit immediately.
pub fn try_run_helper_subcommand() -> Option<i32> {
    let helper_args = env::args_os().collect::<Vec<_>>();
    if helper_args.get(1).is_some_and(|a| a == "--cpa-copilot-cli") {
        let code = run_copilot_helper(&helper_args).unwrap_or_else(|error| {
            eprintln!("{error}");
            1
        });
        return Some(code);
    }
    if antigravity_helper_requested(&helper_args) {
        let code = run_antigravity_helper(&helper_args).unwrap_or_else(|error| {
            eprintln!("{error}");
            1
        });
        return Some(code);
    }
    let mut args = env::args_os();
    while let Some(argument) = args.next() {
        if argument == "--portable-update-helper" {
            let result = args
                .next()
                .map(PathBuf::from)
                .ok_or_else(|| "Application update helper is missing its descriptor file".to_string())
                .and_then(|path| run_portable_update_helper(&path));
            if let Err(error) = result {
                eprintln!("{error}");
            }
            return Some(0);
        }
    }
    None
}

pub struct CoreBootstrap {
    pub remote_launch: bool,
    pub switch_start: bool,
    pub portable_update_ack: Option<PathBuf>,
    pub gui_config: GuiConfigFile,
    pub generated_management_secret: Option<String>,
}

/// Loads `RemoteCpaState` + `GuiConfigFile`, registers all core states into `app`,
/// and returns bootstrap metadata for either desktop or headless startup.
pub fn bootstrap_core_states(
    app: &AppHandle,
    instance_guard: AppInstanceGuard,
) -> Result<CoreBootstrap, String> {
    let portable_update_ack = portable_update_ack_argument();
    let mut remote_cpa = remote_cpa::RemoteCpaState::load();
    let switch_start = remote_cpa.take_builtin_start().unwrap_or_else(|error| {
        eprintln!("Failed to clear built-in CPA start request: {error:?}");
        true
    });
    let remote_launch = remote_cpa.remote_launch;
    let (gui_config, generated_management_secret) = if remote_launch {
        (
            app_settings::desktop_preferences_only().unwrap_or_default(),
            None,
        )
    } else {
        match load_or_create_gui_config_with_bootstrap() {
            Ok((config, generated)) => (config, generated),
            Err(error) => {
                eprintln!("{error}");
                if portable_update_ack.is_some() {
                    return Err(error);
                }
                let (mut config, generated) = match GuiConfigFile::fresh_with_random_secrets() {
                    Ok(fresh) => {
                        let secret = fresh.management_secret_key.clone();
                        (fresh, Some(secret))
                    }
                    Err(_) => (GuiConfigFile::default(), None),
                };
                if let Err(sanitize_error) = sanitize_gui_config(&mut config) {
                    eprintln!("Failed to initialize fixed credentials directory: {sanitize_error}");
                }
                (config, generated)
            }
        }
    };

    app.manage(AppInstanceGuardState::new(instance_guard));
    app.manage(remote_cpa);
    app.manage(CoreDownloadState::default());
    app.manage(AppUpdateState::default());
    app.manage(auto_update::AutoUpdateState::default());
    app.manage(CoreProcessState::new(
        !remote_launch && (switch_start || should_start_core_on_launch(&gui_config)),
    ));
    app.manage(DeepSeekHarnessProcessState::default());
    app.manage(usage::UsageCollectorState::default());
    app.manage(GuiConfigState::new(gui_config.clone()));
    app.manage(AgentConfigStatusCache::default());
    app.manage(reverse_proxy::ReverseProxyManagerState::default());

    Ok(CoreBootstrap {
        remote_launch,
        switch_start,
        portable_update_ack,
        gui_config,
        generated_management_secret,
    })
}

/// Starts background services for local mode (proxy monitor, config watcher,
/// core recovery, usage collectors, bundled core auto-install & core start,
/// ACP & reverse proxy restore, auto-update scheduler).
pub fn start_local_background_services(
    app: &AppHandle,
    switch_start: bool,
    portable_update_ack: Option<PathBuf>,
) {
    if let Err(error) = network_proxy::refresh(app.state::<GuiConfigState>().inner()) {
        eprintln!("Failed to read startup proxy settings: {error}");
    }
    if let Err(error) = codex_catalog::validate_embedded_catalog() {
        eprintln!("Invalid bundled Codex model catalog: {error}");
    }
    if let Err(error) = load_codex_model_catalog_override(app) {
        eprintln!("Failed to load Codex model catalog update file; using bundled catalog: {error}");
    }
    if let Err(error) = load_codex_model_customizations(app) {
        eprintln!("Failed to load Codex custom model configuration: {error}");
    }
    if let Err(error) = load_agent_system_prompts(app) {
        eprintln!("Failed to load agent system prompt configuration: {error}");
    }
    restore_agent_prompt_proxies(app.clone());

    if let Err(error) = configuration_watcher::start_configuration_file_watcher(app.clone()) {
        eprintln!("Failed to start configuration file watcher: {error}");
    }

    network_proxy::start_monitor(app.clone());
    core_recovery::start(app.clone());

    let usage_app = app.clone();
    runtime::async_runtime::spawn_blocking(move || {
        usage::start_usage_collector(usage_app);
    });

    let agent_status_app = app.clone();
    runtime::async_runtime::spawn_blocking(move || {
        let gui_config_state = agent_status_app.state::<GuiConfigState>();
        let cache = agent_status_app.state::<AgentConfigStatusCache>();
        if let Err(error) = refresh_agent_config_status_cache(
            &agent_status_app,
            gui_config_state.inner(),
            cache.inner(),
        ) {
            eprintln!("Failed to refresh agent configuration status in the background: {error}");
        }
    });

    let core_app = app.clone();
    let runtime_update_ack = portable_update_ack;
    let can_self_update = app.capabilities().can_self_update;
    runtime::async_runtime::spawn_blocking(move || {
        let Ok(_guard) = CORE_OPERATION_LOCK.lock() else {
            return;
        };
        let gui_config_state = core_app.state::<GuiConfigState>();
        let process_state = core_app.state::<CoreProcessState>();
        if process_state.ensure_active().is_err() {
            process_state.set_starting(false);
            return;
        }
        let Ok(config) = gui_config_state.snapshot() else {
            process_state.set_starting(false);
            return;
        };

        if switch_start || should_start_core_on_launch(&config) {
            if let Ok(status) =
                current_core_status(Some(process_state.inner()), Some(config.port))
            {
                emit_core_status(&core_app, &status);
            }
        }

        let preserve_core = env::args_os().any(|arg| arg == "--preserve-core");
        match auto_install_bundled_core_if_needed(&core_app, preserve_core) {
            Ok(true) => eprintln!("Automatically installed or upgraded to the CPA kernel version bundled with the application"),
            Ok(false) => {}
            Err(error) => {
                eprintln!("Failed to automatically install CPA offline kernel: {error}");
                if runtime_update_ack.is_some() {
                    process_state.set_starting(false);
                    return;
                }
            }
        }

        let adopted_process_ids = match adopt_existing_core_processes(
            process_state.inner(),
            &config,
            preserve_core,
        ) {
            Ok(process_ids) => process_ids,
            Err(error) => {
                eprintln!("Failed to scan for and adopt the CPA kernel in the current directory: {error}");
                Vec::new()
            }
        };
        if !adopted_process_ids.is_empty() {
            eprintln!(
                "Adopted running CPA kernel in the current directory: PID {}",
                adopted_process_ids
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        drop(_guard);
        if can_self_update
            && runtime_update_ack.is_none()
            && runtime::async_runtime::block_on(auto_update::startup(&core_app))
        {
            return;
        }
        let Ok(_guard) = CORE_OPERATION_LOCK.lock() else {
            return;
        };
        let Ok(config) = gui_config_state.snapshot() else {
            process_state.set_starting(false);
            return;
        };
        if process_state.managed_pid().is_none() && (switch_start || should_start_core_on_launch(&config)) {
            let start_result = retry_core_operation(3, Duration::from_millis(400), || {
                process_state.ensure_active()?;
                start_core_process_inner(process_state.inner(), &config)
            });
            if let Err(error) = start_result {
                eprintln!("Failed to automatically start CPA kernel: {error}");
                if switch_start {
                    process_state.recovery.halt(error);
                }
                if runtime_update_ack.is_some() {
                    process_state.set_starting(false);
                    return;
                }
            } else if let Err(error) = gui_config_state.set_run_on_startup(true) {
                eprintln!("Failed to save automatically started kernel state: {error}");
            }
        }

        process_state.set_starting(false);

        if let Some(hooks) = core_app.try_state::<runtime::RegisteredLocalBridgeHooks>() {
            hooks.0.restore(core_app.clone());
        }

        let proxy_app = core_app.clone();
        runtime::async_runtime::spawn(async move {
            let manager = proxy_app.state::<reverse_proxy::ReverseProxyManagerState>();
            if let Err(error) = manager.restore(proxy_app.clone()).await {
                eprintln!("Failed to restore reverse proxy listener: {error}");
            }
        });

        if let Ok(status) =
            current_core_status(Some(process_state.inner()), Some(config.port))
        {
            emit_core_status(&core_app, &status);
        }
        if let Some(ack_path) = runtime_update_ack.as_ref() {
            let core_expected =
                !adopted_process_ids.is_empty() || should_start_core_on_launch(&config);
            if let Err(error) = acknowledge_update_runtime(
                ack_path,
                process_state.inner(),
                &config,
                core_expected,
            ) {
                eprintln!("Application update runtime acceptance failed: {error}");
                return;
            }
        }
        if can_self_update {
            runtime::async_runtime::spawn(auto_update::run(core_app.clone()));
        }
    });
}

/// Gracefully shuts down all managed core background services and releases the instance lock.
pub fn shutdown_core_services(app: &AppHandle, remote_launch: bool) {
    if remote_launch {
        usage::stop_usage_collector(app);
        app.state::<AppInstanceGuardState>().release();
        return;
    }
    let process_state = app.state::<CoreProcessState>();
    process_state.shutting_down.store(true, Ordering::Release);
    process_state.recovery.cancel();
    if let Some(hooks) = app.try_state::<runtime::RegisteredLocalBridgeHooks>() {
        hooks.0.shutdown(app);
    }
    app.state::<CoreDownloadState>().cancel();
    app.state::<auto_update::AutoUpdateState>().shutdown();
    usage::stop_usage_collector(app);
    let deepseek_process_state = app.state::<DeepSeekHarnessProcessState>();
    if let Err(error) = stop_managed_deepseek_harness(deepseek_process_state.inner()) {
        eprintln!("Failed to stop DeepSeek Harness: {error}");
    }
    if !process_state.shutdown_complete.load(Ordering::Acquire) {
        let _guard = CORE_OPERATION_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let gui_config_state = app.state::<GuiConfigState>();
        if !process_state.remote_selected.load(Ordering::Acquire) {
            shutdown_managed_core(process_state.inner(), gui_config_state.inner());
        }
        process_state.shutdown_complete.store(true, Ordering::Release);
    }
    app.state::<AppInstanceGuardState>().release();
}

/// Returns the local CPA core origin and authorization header for same-origin
/// WebUI plugin reverse proxying.
pub fn local_core_proxy_target(app: &AppHandle) -> Result<(String, Option<String>, bool), String> {
    let config = app.state::<GuiConfigState>().snapshot()?;
    let tls_enabled = current_core_tls_settings()?.enabled;
    let origin = core_origin(&config.host, config.port, tls_enabled);
    let auth = management_authorization(&config).ok();
    Ok((origin, auth, tls_enabled))
}

/// Returns the current local plaintext CPA management secret key (or empty string
/// if disabled / hashed).
pub fn current_local_management_secret_key(app: &AppHandle) -> Result<String, String> {
    let config = app.state::<GuiConfigState>().snapshot()?;
    let key = config.management_secret_key.trim();
    if key.is_empty() || is_hashed_management_secret_key(key) {
        return Ok(String::new());
    }
    Ok(key.to_string())
}

/// Validates and updates the local CPA management secret key across both the
/// kernel `config.yaml` (if installed) and `config.toml`.
pub fn update_local_management_secret_key(
    app: &AppHandle,
    secret_key: String,
) -> Result<String, String> {
    let secret_key = normalize_management_secret_key(secret_key)?;
    let gui_config_state = app.state::<GuiConfigState>();
    let previous = gui_config_state.snapshot()?;
    patch_core_management_secret_key(&secret_key)?;
    match gui_config_state.set_management_secret_key(secret_key.clone()) {
        Ok(_) => {
            let _ = app.emit(CONFIG_FILES_CHANGED_EVENT, ());
            Ok(secret_key)
        }
        Err(error) => {
            let rollback_error =
                patch_core_management_secret_key(&previous.management_secret_key).err();
            Err(config_update_error_with_rollback(error, rollback_error))
        }
    }
}

/// Ensures a usable plaintext local CPA management secret key exists. If the
/// current key is empty or hashed, generates a fresh strong random key, persists
/// it to both kernel and GUI config, and returns `(key, true)`.
pub fn ensure_local_management_secret_key(app: &AppHandle) -> Result<(String, bool), String> {
    let existing = current_local_management_secret_key(app)?;
    if !existing.is_empty() {
        return Ok((existing, false));
    }
    let generated = generate_management_secret_key()?;
    let saved = update_local_management_secret_key(app, generated)?;
    Ok((saved, true))
}

/// Returns a path under the system temporary directory that is unique for the
/// lifetime of the test process.
#[doc(hidden)]
pub fn unique_test_temp_path(prefix: &str) -> PathBuf {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}

#[cfg(test)]
mod tests;