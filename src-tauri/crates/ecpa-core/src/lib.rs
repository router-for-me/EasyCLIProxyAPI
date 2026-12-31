extern crate self as ecpa_core;

pub mod agent_shared;
pub mod app_settings;
pub mod auto_update_settings;
pub mod build_info {
    pub use ecpa_runtime::build_info::*;
}
pub mod core_config;
pub mod core_recovery;
pub mod core_runtime;
pub mod filesystem;
pub mod http_client;
pub mod instance_lock;
pub mod management_api;
pub use http_client::*;
pub use ecpa_runtime::model_capabilities;
pub mod network_proxy;
pub mod oauth_browser;
pub mod plugins;
pub mod privacy_mode;
pub mod progress;
pub mod remote_cpa;
pub mod reverse_proxy;
pub mod runtime;
pub mod sensitive_words;

use management_api::{
    format_management_request_error, management_authorization, management_endpoint,
    management_http_client, read_management_text, read_management_value,
};
pub use management_api::{management_plaintext_key, open_directory_in_file_manager};
use oauth_browser::*;

pub use agent_shared::*;
pub use app_settings::*;
pub use auto_update_settings::*;
pub use ecpa_runtime::build_info::{
    app_user_agent, app_version, build_info, init_build_info, AppBuildInfo,
};
use ecpa_runtime::build_info::cpa_user_agent;
pub use ecpa_runtime::{
    AgentModelOption, CoreStatus, AGENT_CONFIG_FILE_LOCK, MAX_CODEX_MODEL_CATALOG_BYTES,
    MODEL_ALIAS_CONFIG_SECTIONS,
};
pub use core_config::*;
pub use core_runtime::*;
use flate2::read::GzDecoder;
use futures_util::StreamExt;
pub use instance_lock::*;
pub use runtime::{
    AcpLinkCallback, AppEvent, AppHandle, AppShellServices, HostPlatform, OpenUrlOutcome,
    ReexecRequest, RuntimeCapabilities, State,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::HashSet,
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
const RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/router-for-me/CLIProxyAPI/releases/download/";
const CORE_RELEASES_API_URL: &str = "https://api.github.com/repos/router-for-me/CLIProxyAPI/releases?per_page=100";
pub const CODEX_MODEL_CATALOG_URL: &str = "https://raw.githubusercontent.com/router-for-me/EasyCLIProxyAPI/main/src-tauri/resources/codex_models/model-catalog.json";
pub const CODEX_MODEL_CATALOG_API_URL: &str = "https://api.github.com/repos/router-for-me/EasyCLIProxyAPI/contents/src-tauri/resources/codex_models/model-catalog.json?ref=main";
pub const CODEX_MODEL_CATALOG_OVERRIDE_DIR: &str = "codex_models";
pub const CODEX_MODEL_CATALOG_SOURCE_FILE: &str = "model-catalog.json";
const CORE_INSTALL_PROGRESS_EVENT: &str = "core-install-progress";
const CORE_STATUS_EVENT: &str = "core-status-changed";
pub const CONFIG_FILES_CHANGED_EVENT: &str = "config-files-changed";
pub static VERSION_SOURCE_DETECTION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
#[cfg(any(target_os = "linux", target_os = "windows"))]
#[allow(dead_code)]
const WINDOWS_CLOSE_REQUEST_EVENT: &str = "windows-close-requested";
const CORE_METADATA_FILE: &str = "cpa-gui-meta.json";
pub const CORE_CONFIG_FILE: &str = "config.yaml";
pub const CORE_EXAMPLE_CONFIG_FILE: &str = "config.example.yaml";
pub const CORE_VERSION_FILE: &str = "core-version.txt";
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
pub const OAUTH_DIR_NAME: &str = "oauth";
const DEFAULT_AUTH_DIR: &str = "../oauth";
pub const DEFAULT_API_KEY: &str = "123456";
pub const DEFAULT_AGENT_TERMINAL: &str = "auto";
const DEFAULT_API_KEY_INITIAL_REMARK: &str = "Default key";
pub const DEFAULT_REQUEST_RETRY: u32 = 3;
pub const DEFAULT_MAX_RETRY_CREDENTIALS: u32 = 0;
pub const DEFAULT_MAX_RETRY_INTERVAL: i64 = 30;
pub const DEFAULT_STREAMING_BOOTSTRAP_RETRIES: u32 = 0;
pub const DEFAULT_DISABLE_COOLING: bool = true;
pub const DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS: i64 = -1;
pub const DEFAULT_LOGS_MAX_TOTAL_SIZE_MB: u32 = 0;
pub const DEFAULT_ERROR_LOGS_MAX_FILES: u32 = 10;
pub const DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS: u32 = 3600;
const LEGACY_DEFAULT_MANAGEMENT_SECRET_KEY: &str = "123456";
pub const MANAGED_AGENT_PROVIDER_ID: &str = "cpa-gui";
pub const PI_AGENT_ID: &str = "pi";
pub const CLAUDE_DESKTOP_OPUS_MODEL_ID: &str = "claude-opus-5";
pub const CLAUDE_DESKTOP_SONNET_MODEL_ID: &str = "claude-sonnet-5";
pub const CLAUDE_DESKTOP_HAIKU_MODEL_ID: &str = "claude-haiku-4-5";
pub const LEGACY_CLAUDE_DESKTOP_MODEL_IDS: [&str; 3] =
    ["claude-opus-5-cpa", "claude-sonnet-5-cpa", "claude-haiku-4-5-cpa"];
pub const MANAGED_CLAUDE_OPUS_ALIAS_DISPLAY_NAME: &str = "EasyCLIProxyAPI managed Claude Opus mapping";
pub const MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME: &str = "EasyCLIProxyAPI managed Claude Sonnet mapping";
pub const MANAGED_CLAUDE_HAIKU_ALIAS_DISPLAY_NAME: &str = "EasyCLIProxyAPI managed Claude Haiku mapping";
pub const DEFAULT_CLAUDE_CONTEXT_WINDOW: u64 = 200_000;
pub const CLAUDE_DESKTOP_EXTENDED_CONTEXT_WINDOW: u64 = 1_000_000;
pub const DEFAULT_CLAUDE_AUTO_COMPACT_PCT: u8 = 90;
pub static CORE_CONFIG_FILE_LOCK: Mutex<()> = Mutex::new(());

#[macro_export]
#[doc(hidden)]
macro_rules! copy_shared_core_fields {
    ($dst:expr, $src:expr) => {{
        $dst.debug = $src.debug;
        $dst.commercial_mode = $src.commercial_mode;
        $dst.logging_to_file = $src.logging_to_file;
        $dst.logs_max_total_size_mb = $src.logs_max_total_size_mb;
        $dst.error_logs_max_files = $src.error_logs_max_files;
        $dst.usage_statistics_enabled = $src.usage_statistics_enabled;
        $dst.redis_usage_queue_retention_seconds = $src.redis_usage_queue_retention_seconds;
        $dst.request_log = $src.request_log;
        $dst.plugins_enabled = $src.plugins_enabled;
        $dst.routing_strategy = $src.routing_strategy.clone();
        $dst.routing_session_affinity = $src.routing_session_affinity;
        $dst.routing_session_affinity_ttl = $src.routing_session_affinity_ttl.clone();
        $dst.disable_cooling = $src.disable_cooling;
        $dst.request_retry = $src.request_retry;
        $dst.max_retry_credentials = $src.max_retry_credentials;
        $dst.max_retry_interval = $src.max_retry_interval;
        $dst.transient_error_cooldown_seconds = $src.transient_error_cooldown_seconds;
        $dst.streaming_bootstrap_retries = $src.streaming_bootstrap_retries;
    }};
}

fn lock_mutex<'a, T>(mutex: &'a Mutex<T>, label: &str) -> Result<std::sync::MutexGuard<'a, T>, String> {
    mutex.lock().map_err(|_| format!("{label} lock is poisoned"))
}

pub fn normalize_app_locale(locale: &str) -> &'static str {
    let norm = locale.trim().to_ascii_lowercase();
    if norm.starts_with("ja") {
        "ja"
    } else if norm.starts_with("ru") {
        "ru"
    } else if norm == "tr" || norm.starts_with("tr-") || norm.starts_with("tr_") {
        "tr"
    } else if matches!(norm.as_str(), "pt" | "pt-br" | "pt_br") {
        "pt-BR"
    } else if matches!(norm.as_str(), "zh-tw" | "zh-hk" | "zh-mo") || norm.starts_with("zh-hant") {
        "zh-TW"
    } else if norm.starts_with("zh") {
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
    pub refresh_lock: Mutex<()>,
    entry: Mutex<Option<AgentConfigStatusCacheEntry>>,
}

struct AgentConfigStatusCacheEntry {
    port: u16,
    api_key_sha256: String,
    statuses: Vec<AgentConfigStatus>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigFilesChangedPayload {
    pub paths: Vec<String>,
    pub errors: Vec<String>,
    pub affects_core_config: bool,
}

impl AgentConfigStatusCache {
    // Windows CLI wrappers may open a console even when their parent is hidden.
    pub fn defer_background_probes(app: &AppHandle) -> bool {
        cfg!(windows) && app.capabilities().mode == "desktop"
    }

    pub fn get(&self, port: u16, api_key: &str) -> Result<Option<Vec<AgentConfigStatus>>, String> {
        let hash = sha256_bytes(api_key.as_bytes());
        Ok(lock_mutex(&self.entry, "Agent configuration status cache")?
            .as_ref()
            .filter(|e| e.port == port && e.api_key_sha256 == hash)
            .map(|e| e.statuses.clone()))
    }

    pub fn replace(&self, port: u16, api_key: &str, statuses: Vec<AgentConfigStatus>) -> Result<(), String> {
        *lock_mutex(&self.entry, "Agent configuration status cache")? = Some(AgentConfigStatusCacheEntry {
            port,
            api_key_sha256: sha256_bytes(api_key.as_bytes()),
            statuses,
        });
        Ok(())
    }

    pub fn clear(&self) -> Result<(), String> {
        *lock_mutex(&self.entry, "Agent configuration status cache")? = None;
        Ok(())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CorePlatform {
    pub os: String,
    pub arch: String,
    pub asset_os: String,
    pub asset_arch: String,
    pub archive_kind: String,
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

#[derive(Debug, Deserialize)]
pub struct GitcodeRelease {
    pub tag_name: String,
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
    pub auth_dir_user_selected: bool,
    pub image_generation_user_selected: bool,
    #[serde(deserialize_with = "deserialize_gui_api_keys")]
    pub api_keys: Vec<GuiApiKeyEntry>,
    pub api_access_remarks: Vec<GuiApiAccessRemark>,
    pub management_secret_key: String,
    pub management_secret_key_unmanaged: bool,
    pub debug: bool,
    pub commercial_mode: bool,
    pub auto_update: AutoUpdateSettings,
    pub logging_to_file: bool,
    pub logs_max_total_size_mb: u32,
    pub error_logs_max_files: u32,
    pub usage_statistics_enabled: bool,
    #[serde(rename = "usage_statistics_disabled", skip_serializing_if = "Option::is_none")]
    pub usage_statistics_disabled: Option<bool>,
    pub redis_usage_queue_retention_seconds: u32,
    pub request_log: bool,
    pub plugins_enabled: bool,
    pub routing_strategy: String,
    pub proxy_url: String,
    pub proxy_override: bool,
    pub download_source: VersionDownloadSource,
    pub custom_download_mirrors: Vec<String>,
    pub active_custom_download_mirror: String,
    pub prefer_gitcode_downloads: bool,
    pub routing_session_affinity: bool,
    pub routing_session_affinity_ttl: String,
    pub disable_cooling: bool,
    pub request_retry: u32,
    pub max_retry_credentials: u32,
    pub max_retry_interval: i64,
    pub transient_error_cooldown_seconds: i64,
    pub streaming_bootstrap_retries: u32,
    #[serde(default, rename = "reverse-proxy", skip_serializing_if = "Option::is_none")]
    pub reverse_proxy: Option<crate::reverse_proxy::ReverseProxyConfig>,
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

const DOWNLOAD_SOURCE_SPECS: [(VersionDownloadSource, &str, &str, Option<&str>); 5] = [
    (VersionDownloadSource::Github, "github", "GitHub", None),
    (VersionDownloadSource::Gitcode, "gitcode", "GitCode", None),
    (VersionDownloadSource::GhProxy, "gh-proxy", "gh-proxy.com", Some("https://gh-proxy.com/")),
    (VersionDownloadSource::GhFast, "gh-fast", "ghfast.top", Some("https://ghfast.top/")),
    (VersionDownloadSource::Custom, "custom", "Custom mirror", None),
];

impl VersionDownloadSource {
    fn spec(self) -> &'static (Self, &'static str, &'static str, Option<&'static str>) {
        DOWNLOAD_SOURCE_SPECS.iter().find(|(s, ..)| *s == self).expect("all VersionDownloadSource variants listed")
    }
    pub fn as_str(self) -> &'static str { self.spec().1 }
    pub fn from_str(value: &str) -> Option<Self> {
        let v = value.trim();
        DOWNLOAD_SOURCE_SPECS.iter().find(|(_, id, ..)| *id == v).map(|(s, ..)| *s)
    }
    fn display_name(self) -> &'static str { self.spec().2 }
    pub fn github_proxy_prefix(self) -> Option<&'static str> { self.spec().3 }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionDownloadCandidate {
    pub source: VersionDownloadSource,
    pub custom_url: Option<String>,
}

impl VersionDownloadCandidate {
    pub fn builtin(source: VersionDownloadSource) -> Self { Self { source, custom_url: None } }
    pub fn custom(url: &str) -> Self { Self { source: VersionDownloadSource::Custom, custom_url: Some(url.to_string()) } }
    pub fn key(&self) -> String {
        self.custom_url.as_ref().map(|u| format!("custom:{u}")).unwrap_or_else(|| self.source.as_str().to_string())
    }
    pub fn display_name(&self) -> String {
        self.custom_url
            .as_ref()
            .and_then(|u| reqwest::Url::parse(u).ok())
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| self.source.display_name().to_string())
    }
    pub fn proxy_prefix(&self) -> Option<&str> {
        self.custom_url.as_deref().or_else(|| self.source.github_proxy_prefix())
    }
}

pub fn version_source_url(source: &VersionDownloadCandidate, github_url: &str) -> String {
    source.proxy_prefix().map(|p| format!("{p}{github_url}")).unwrap_or_else(|| github_url.to_string())
}

pub fn validate_version_download_source(source: &VersionDownloadCandidate, gitcode_available: bool) -> Result<(), String> {
    if source.source == VersionDownloadSource::Gitcode && !gitcode_available {
        return Err("The selected GitCode source is not available for this operation".to_string());
    }
    if source.source == VersionDownloadSource::Custom {
        normalize_custom_download_mirror_url(source.custom_url.as_deref().ok_or("No custom mirror is selected")?)?;
    }
    Ok(())
}

pub fn normalize_custom_download_mirror_url(value: &str) -> Result<String, String> {
    let mut url = reqwest::Url::parse(value.trim()).map_err(|e| format!("Invalid mirror URL: {e}"))?;
    if url.scheme() != "https" || url.host_str().is_none() || url.port().is_some()
        || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some()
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
    pub fn selected_download_candidate(&self) -> VersionDownloadCandidate {
        if self.download_source == VersionDownloadSource::Custom && self.custom_download_mirrors.contains(&self.active_custom_download_mirror) {
            VersionDownloadCandidate::custom(&self.active_custom_download_mirror)
        } else {
            VersionDownloadCandidate::builtin(self.download_source)
        }
    }

    pub(crate) fn fresh_with_random_secrets() -> Result<Self, String> {
        let mut config = Self::default();
        config.api_keys = vec![random_default_api_key_entry()?];
        config.management_secret_key = generate_management_secret_key()?;
        Ok(config)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowsCloseAction { Exit, MinimizeToTray }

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
        match self { Self::Ask => "ask", Self::Exit => "exit", Self::MinimizeToTray => "minimize-to-tray" }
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
pub struct GuiApiAccessRemark {
    pub provider_section: String,
    pub api_key_hash: String,
    #[serde(default)]
    pub record_hash: String,
    pub remark: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiAccessRemarkLocator {
    pub provider_name: String,
    pub base_url: String,
    pub api_keys: Vec<String>,
    #[serde(default)]
    pub config_identity: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiAccessRemarkQuery {
    pub provider_section: String,
    #[serde(flatten)]
    pub locator: ApiAccessRemarkLocator,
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

fn deserialize_gui_api_keys<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<GuiApiKeyEntry>, D::Error> {
    Ok(Vec::<GuiApiKeyInput>::deserialize(deserializer)?
        .into_iter()
        .map(|entry| match entry {
            GuiApiKeyInput::Legacy(key) => GuiApiKeyEntry { remark: String::new(), key },
            GuiApiKeyInput::Entry(entry) => entry,
        })
        .collect())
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
            commercial_mode: false,
            auto_update: AutoUpdateSettings::default(),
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

pub fn parse_gui_config_presence(content: &str) -> Result<(bool, bool, bool), String> {
    let p: GuiConfigPresence = toml::from_str(content).map_err(|e| format!("Failed to parse GUI configuration field: {e}"))?;
    Ok((p.host.is_some(), p.allow_lan.is_some(), p.redis_usage_queue_retention_seconds.is_some()))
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
pub struct VersionSourceSettings {
    pub source: String,
    pub gitcode_available: bool,
    pub custom_mirrors: Vec<String>,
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
pub struct AgentConfigStatus {
    pub id: String,
    pub name: String,
    pub supported_platform: bool,
    pub installed: bool,
    pub plugin_installed: bool,
    pub launch_targets: Vec<AgentLaunchTarget>,
    pub version: Option<String>,
    pub cli_version: Option<String>,
    pub app_version: Option<String>,
    pub plugin_version: Option<String>,
    pub config_paths: Vec<String>,
    pub config_exists: bool,
    pub config_valid: bool,
    pub configured: bool,
    pub configuration_synchronized: bool,
    pub connection_state: String,
    pub current_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_base_url: Option<String>,
    pub oauth_configuration: bool,
    pub codex_native_oauth: bool,
    pub codex_openai_provider: bool,
    pub codex_remote_compaction: bool,
    pub modification_enabled: bool,
    pub modification_state: String,
    pub backup_available: bool,
    pub applied_model: Option<String>,
    pub claude_code_model_mappings: Option<ClaudeDesktopModelMappings>,
    pub claude_desktop_model_mappings: Option<ClaudeDesktopModelMappings>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentLaunchTarget {
    pub id: String,
    pub label: String,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeDesktopModelMappings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_models: Option<Vec<ClaudeDesktopModelMapping>>,
    #[serde(default)]
    pub opus: String,
    #[serde(default)]
    pub sonnet: String,
    #[serde(default)]
    pub haiku: String,
    #[serde(default)]
    pub fable: String,
    #[serde(default)]
    pub fable_1m: bool,
    #[serde(default)]
    pub opus_1m: bool,
    #[serde(default)]
    pub sonnet_1m: bool,
    #[serde(default)]
    pub haiku_1m: bool,
    #[serde(default = "default_claude_code_max_context_tokens")]
    pub max_context_tokens: u64,
    #[serde(default = "default_claude_auto_compact_pct")]
    pub auto_compact_pct: u8,
    #[serde(default)]
    pub disable_auto_compact: bool,
    #[serde(default = "default_true")]
    pub manage_default_model: bool,
    #[serde(default = "default_true")]
    pub manage_subagent_model: bool,
    #[serde(default)]
    pub startup_model: Option<String>,
    #[serde(default)]
    pub subagent_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_language: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeDesktopModelMapping {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub context_1m: bool,
}

impl ClaudeDesktopModelMapping {
    pub fn model_id(&self) -> &str {
        if self.alias.trim().is_empty() { self.model.trim() } else { self.alias.trim() }
    }
    pub fn source_or_alias(&self) -> &str {
        if self.model.trim().is_empty() { self.alias.trim() } else { self.model.trim() }
    }
    pub fn has_mapping(&self) -> bool {
        let (m, a) = (self.model.trim(), self.alias.trim());
        !m.is_empty() && !a.is_empty() && !m.eq_ignore_ascii_case(a)
    }
}

pub fn default_claude_code_max_context_tokens() -> u64 { DEFAULT_CLAUDE_CONTEXT_WINDOW }
pub fn default_claude_auto_compact_pct() -> u8 { DEFAULT_CLAUDE_AUTO_COMPACT_PCT }
pub fn default_true() -> bool { true }

impl ClaudeDesktopModelMappings {
    pub fn all(model: &str) -> Self {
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
pub struct CodexModelDefinition {
    pub id: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub context_window: Option<u64>,
    pub reasoning_levels: Vec<String>,
    pub supports_tools: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelAliasPosition {
    pub section: String,
    pub provider_index: Option<usize>,
    pub model_index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingAliasEntry {
    pub position: ModelAliasPosition,
    pub source_model: String,
    pub alias: String,
    pub effort: Option<String>,
    pub provider: String,
    pub kind: String,
    pub oauth_channel: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedAliasEntry {
    pub position: ModelAliasPosition,
    pub source_model: String,
    pub alias: String,
    pub service_tier: String,
    pub provider: String,
    pub kind: String,
    pub oauth_channel: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingAliasSource {
    pub id: String,
    pub model: String,
    pub display_name: Option<String>,
    pub provider: String,
    pub kind: String,
    pub protocol: String,
    pub reasoning_levels: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThinkingAliasSourceLocation {
    Oauth { channel: String, force_mapping: bool },
    ConfigModel { section: &'static str, provider_index: usize, model_index: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedThinkingAliasSource {
    pub source: ThinkingAliasSource,
    pub location: ThinkingAliasSourceLocation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentClient {
    ClaudeCode, ClaudeDesktop, Codex, OpenCode, OpenClaw, Hermes, DeepSeekHarness, ZCode,
    WorkBuddy, StepCode, AntigravityCli, CopilotCli, VscodeCopilot, KimiCode, GrokBuild, Omp,
}

const AGENT_CLIENT_SPECS: [(AgentClient, &str, &str, &[&str]); 16] = [
    (AgentClient::ClaudeCode, "claude-code", "Claude Code", &["claude"]),
    (AgentClient::ClaudeDesktop, "claude-desktop", "Claude Desktop", &[]),
    (AgentClient::Codex, "codex", "Codex", &["codex"]),
    (AgentClient::OpenCode, "opencode", "OpenCode", &["opencode"]),
    (AgentClient::OpenClaw, "openclaw", "OpenClaw", &["openclaw"]),
    (AgentClient::Hermes, "hermes", "Hermes Agent", &["hermes"]),
    (AgentClient::DeepSeekHarness, "deepseek-harness", "DeepSeek Harness", &["dsh"]),
    (AgentClient::ZCode, "zcode", "ZCode", &["zcode"]),
    (AgentClient::WorkBuddy, "workbuddy", "WorkBuddy", &[]),
    (AgentClient::StepCode, "stepcode", "StepCode", &[]),
    (AgentClient::AntigravityCli, "antigravity-cli", "Antigravity CLI", &["agy"]),
    (AgentClient::CopilotCli, "copilot-cli", "Copilot CLI", &["copilot"]),
    (AgentClient::VscodeCopilot, "vscode-copilot", "VSCode Copilot", &["code"]),
    (AgentClient::KimiCode, "kimi-code", "Kimi Code", &["kimi"]),
    (AgentClient::GrokBuild, "grok-build", "Grok Build", &["grok"]),
    (AgentClient::Omp, "omp", "Oh My Pi", &["omp"]),
];

impl AgentClient {
    fn spec(self) -> &'static (AgentClient, &'static str, &'static str, &'static [&'static str]) {
        AGENT_CLIENT_SPECS.iter().find(|(c, ..)| *c == self).expect("all AgentClient variants listed")
    }
    pub fn parse(value: &str) -> Result<Self, String> {
        let key = value.trim().to_ascii_lowercase();
        AGENT_CLIENT_SPECS.iter().find(|(_, id, ..)| *id == key).map(|(c, ..)| *c)
            .ok_or_else(|| format!("Unsupported agent client: {value}"))
    }
    pub fn id(self) -> &'static str { self.spec().1 }
    pub fn name(self) -> &'static str { self.spec().2 }
    pub fn supported_platform(self) -> bool {
        self != Self::ClaudeDesktop || cfg!(any(target_os = "windows", target_os = "macos", target_os = "linux"))
    }
    pub fn executable_names(self) -> &'static [&'static str] { self.spec().3 }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuiNetworkSettings { port: u16, allow_lan: bool }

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

fn default_transient_error_cooldown_seconds() -> i64 { DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuiSessionRoutingSettings {
    routing_session_affinity: bool,
    routing_session_affinity_ttl: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreTlsSettings {
    pub enabled: bool,
    pub cert: String,
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreSensitiveWordsSettings {
    pub antigravity_sensitive_words: Vec<String>,
    pub devin_sensitive_words: Vec<String>,
    #[serde(default)]
    pub antigravity_sensitive_words_replace: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub devin_sensitive_words_replace: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub antigravity_sensitive_patterns_replace: Vec<SensitivePatternRule>,
    #[serde(default)]
    pub devin_sensitive_patterns_replace: Vec<SensitivePatternRule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SensitivePatternRule {
    pub pattern: String,
    #[serde(default)]
    pub replacement: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreLoggingSettingsInput {
    pub debug: bool,
    pub commercial_mode: bool,
    pub logging_to_file: bool,
    pub logs_max_total_size_mb: u32,
    pub error_logs_max_files: u32,
    pub usage_statistics_enabled: bool,
    pub redis_usage_queue_retention_seconds: u32,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreConfigSettings {
    #[serde(skip_serializing)]
    pub host: String,
    #[serde(skip_serializing)]
    pub port: u16,
    #[serde(skip_serializing)]
    auth_dir: String,
    api_keys: Vec<String>,
    #[serde(skip_serializing)]
    auth_dir_configured: bool,
    #[serde(skip_serializing)]
    api_keys_configured: bool,
    management_secret_configured: bool,
    debug: bool,
    commercial_mode: bool,
    logging_to_file: bool,
    logs_max_total_size_mb: u32,
    error_logs_max_files: u32,
    pub usage_statistics_enabled: bool,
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
    pub usage_statistics_enabled: bool,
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
        Self { running: false, cancellable: false, phase: "Idle".to_string(), downloaded: 0, total: None, percent: None, message: None, result: None }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreMetadata {
    pub version: String,
    pub asset_name: String,
    pub installed_at_unix: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_install_id: Option<String>,
}

struct DownloadedArchive {
    size: u64,
    sha256: String,
}

impl CoreDownloadState {
    fn silent() -> Self { Self { silent: true, ..Self::default() } }

    fn start(&self, token: CancellationToken, version: Option<String>) -> Result<(), String> {
        let mut inner = lock_mutex(&self.inner, "Kernel installation status")?;
        if inner.running {
            return Err("A kernel installation task is already running".to_string());
        }
        inner.running = true;
        inner.token = Some(token);
        inner.task = CoreInstallTask {
            running: true,
            cancellable: true,
            phase: version.map_or_else(|| "Preparing to install the latest version".to_string(), |v| format!("Preparing to install {v}")),
            ..CoreInstallTask::default()
        };
        Ok(())
    }

    pub fn cancel(&self) {
        if let Ok(inner) = self.inner.lock() {
            if let Some(token) = &inner.token { token.cancel(); }
        }
    }

    fn snapshot(&self) -> CoreInstallTask {
        self.inner.lock().map(|i| i.task.clone()).unwrap_or_default()
    }

    fn progress(&self, app: &AppHandle, phase: &str, downloaded: u64, total: Option<u64>, cancellable: bool) {
        if self.silent { return; }
        let percent = total.filter(|&t| t > 0).map(|t| downloaded as f64 * 100.0 / t as f64);
        let task = {
            let Ok(mut inner) = self.inner.lock() else { return; };
            inner.task = CoreInstallTask {
                running: inner.running,
                cancellable,
                phase: phase.to_string(),
                downloaded,
                total,
                percent,
                message: inner.task.message.clone(),
                result: inner.task.result.clone(),
            };
            inner.task.clone()
        };
        let _ = app.emit(CORE_INSTALL_PROGRESS_EVENT, task);
    }

    fn finish(&self, app: &AppHandle, result: Result<CoreInstallResult, String>) {
        let task = {
            let Ok(mut inner) = self.inner.lock() else { return; };
            inner.running = false;
            inner.token = None;
            inner.task.running = false;
            inner.task.cancellable = false;
            match result {
                Ok(res) => {
                    inner.task.phase = "Installation complete".to_string();
                    inner.task.downloaded = 1;
                    inner.task.total = Some(1);
                    inner.task.percent = Some(100.0);
                    inner.task.message = Some(format!("{} installation complete", res.version));
                    inner.task.result = Some(res);
                }
                Err(error) => {
                    inner.task.phase = if error.to_ascii_lowercase().contains("cancel") { "Canceled" } else { "Installation failed" }.to_string();
                    inner.task.message = Some(error);
                    inner.task.result = None;
                }
            }
            inner.task.clone()
        };
        let _ = app.emit(CORE_INSTALL_PROGRESS_EVENT, task);
    }
}

impl CoreProcessState {
    pub fn new(starting: bool) -> Self {
        Self { starting: AtomicBool::new(starting), ..Self::default() }
    }

    fn set_active_endpoint(&self, host: String, port: u16) {
        if let Ok(mut ep) = self.active_endpoint.lock() { *ep = Some((host, port)); }
    }
    pub fn active_endpoint(&self) -> Option<(String, u16)> {
        self.active_endpoint.lock().ok().and_then(|ep| ep.clone())
    }
    fn clear_active_endpoint(&self) {
        if let Ok(mut ep) = self.active_endpoint.lock() { *ep = None; }
    }
    pub fn is_shutting_down(&self) -> bool { self.shutting_down.load(Ordering::Acquire) }

    pub fn ensure_active(&self) -> Result<(), String> {
        if self.remote_selected.load(Ordering::Acquire) { return Err("Remote CPA selected".into()); }
        if self.is_shutting_down() || self.preserve_on_exit.load(Ordering::Acquire) {
            Err("Application is exiting; kernel operation canceled".to_string())
        } else {
            Ok(())
        }
    }

    fn is_starting(&self) -> bool { self.starting.load(Ordering::Acquire) }
    fn set_starting(&self, starting: bool) { self.starting.store(starting, Ordering::Release); }

    pub fn managed_pid(&self) -> Option<u32> {
        if let Ok(mut child) = self.child.lock() {
            if let Some(process) = child.as_mut() {
                match process.try_wait() {
                    Ok(None) | Err(_) => return Some(process.id()),
                    Ok(Some(exit)) => {
                        self.recovery.exited(format!("PID {}: {exit}", process.id()));
                        *child = None;
                        self.clear_active_endpoint();
                    }
                }
            }
        }
        self.adopted_processes.lock().ok().and_then(|mut processes| {
            let had = !processes.is_empty();
            processes.retain(|p| process_executable_path(p.process_id).as_deref().is_some_and(|path| executable_paths_match(&p.binary_path, path)));
            if had && processes.is_empty() {
                self.recovery.exited("Adopted kernel process exited".into());
                self.clear_active_endpoint();
            }
            processes.first().map(|p| p.process_id)
        })
    }

    fn take_child(&self) -> Option<CoreChild> { self.child.lock().ok().and_then(|mut c| c.take()) }

    fn adopt_process_ids(&self, binary_path: &Path, process_ids: Vec<u32>) -> Result<(), String> {
        let mut adopted = lock_mutex(&self.adopted_processes, "Adopted kernel process status")?;
        *adopted = process_ids
            .into_iter()
            .filter(|pid| is_process_alive(*pid))
            .map(|process_id| AdoptedCoreProcess { process_id, binary_path: binary_path.to_path_buf() })
            .collect();
        adopted.sort_unstable_by_key(|p| p.process_id);
        adopted.dedup_by_key(|p| p.process_id);
        if !adopted.is_empty() { self.recovery.running(); }
        Ok(())
    }

    fn clear_adopted_processes(&self) -> Result<(), String> {
        lock_mutex(&self.adopted_processes, "Adopted kernel process status")?.clear();
        Ok(())
    }

    fn take_adopted_processes(&self) -> Vec<AdoptedCoreProcess> {
        self.adopted_processes.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default()
    }

    fn store_child(&self, child: CoreChild) -> Result<u32, String> {
        self.ensure_active()?;
        let pid = child.id();
        self.clear_adopted_processes()?;
        *lock_mutex(&self.child, "Kernel process status")? = Some(child);
        self.recovery.running();
        Ok(pid)
    }
}

impl GuiConfigState {
    pub fn new(config: GuiConfigFile) -> Self { Self { inner: Mutex::new(config) } }

    pub fn snapshot(&self) -> Result<GuiConfigFile, String> {
        if let Ok(config) = remote_cpa::AGENT_CONFIG.try_with(Clone::clone) { return Ok(config); }
        Ok(lock_mutex(&self.inner, "GUI configuration status")?.clone())
    }

    pub fn replace_external(&self, config: GuiConfigFile) -> Result<(), String> {
        *lock_mutex(&self.inner, "GUI configuration status")? = config;
        Ok(())
    }

    pub fn replace_core_settings_external(&self, settings: &CoreConfigSettings) -> Result<GuiConfigFile, String> {
        let mut current = lock_mutex(&self.inner, "GUI configuration status")?;
        let mut config = current.clone();
        apply_core_settings_to_gui_config(&mut config, settings);
        apply_external_core_proxy_override(&mut config, settings)?;
        sanitize_gui_config(&mut config)?;
        validate_gui_config(&config)?;
        *current = config.clone();
        Ok(config)
    }

    fn update_network(&self, port: u16, allow_lan: bool) -> Result<GuiConfigFile, String> {
        self.update(|c| {
            c.port = port;
            c.allow_lan = allow_lan;
            c.host = if allow_lan { "0.0.0.0" } else { "127.0.0.1" }.to_string();
            Ok(())
        })
    }

    fn update_network_routing(&self, s: &GuiConfigFile) -> Result<GuiConfigFile, String> {
        self.update(|c| {
            c.port = s.port;
            c.allow_lan = s.allow_lan;
            c.host = s.host.clone();
            c.proxy_url = s.proxy_url.clone();
            c.routing_session_affinity = s.routing_session_affinity;
            c.routing_session_affinity_ttl = s.routing_session_affinity_ttl.clone();
            c.disable_cooling = s.disable_cooling;
            c.request_retry = s.request_retry;
            c.max_retry_credentials = s.max_retry_credentials;
            c.max_retry_interval = s.max_retry_interval;
            c.transient_error_cooldown_seconds = s.transient_error_cooldown_seconds;
            c.streaming_bootstrap_retries = s.streaming_bootstrap_retries;
            Ok(())
        })
    }

    fn update_network_endpoint(&self, s: &GuiConfigFile) -> Result<GuiConfigFile, String> {
        self.update(|c| {
            c.host = s.host.clone();
            c.allow_lan = s.allow_lan;
            c.port = s.port;
            c.proxy_url = s.proxy_url.clone();
            c.proxy_override = s.proxy_override;
            Ok(())
        })
    }

    fn update_retry_settings(&self, s: &GuiConfigFile) -> Result<GuiConfigFile, String> {
        self.update(|c| {
            c.disable_cooling = s.disable_cooling;
            c.request_retry = s.request_retry;
            c.max_retry_credentials = s.max_retry_credentials;
            c.max_retry_interval = s.max_retry_interval;
            c.transient_error_cooldown_seconds = s.transient_error_cooldown_seconds;
            c.streaming_bootstrap_retries = s.streaming_bootstrap_retries;
            Ok(())
        })
    }

    fn update_session_routing(&self, s: &GuiConfigFile) -> Result<GuiConfigFile, String> {
        self.update(|c| {
            c.routing_session_affinity = s.routing_session_affinity;
            c.routing_session_affinity_ttl = s.routing_session_affinity_ttl.clone();
            Ok(())
        })
    }

    fn patch_disk_fields(
        &self,
        mutate: impl FnOnce(&mut GuiConfigFile) -> bool,
        patch_disk: impl FnOnce(&GuiConfigFile, &mut toml_edit::Table),
    ) -> Result<GuiConfigFile, String> {
        let mut current = lock_mutex(&self.inner, "GUI configuration status")?;
        let mut config = current.clone();
        if !mutate(&mut config) {
            return Ok(current.clone());
        }
        sanitize_gui_config(&mut config)?;
        patch_gui_config_fields_on_disk(&config, |root| patch_disk(&config, root))?;
        *current = config.clone();
        Ok(config)
    }

    pub fn set_run_on_startup(&self, run_on_startup: bool) -> Result<GuiConfigFile, String> {
        self.patch_disk_fields(
            |c| if c.run_on_startup == run_on_startup { false } else { c.run_on_startup = run_on_startup; true },
            |c, root| set_codex_table_item(root, "run-on-startup", toml_edit::value(c.run_on_startup)),
        )
    }

    pub fn set_close_behavior(&self, close_behavior: WindowsCloseBehavior) -> Result<GuiConfigFile, String> {
        self.update(|c| { c.close_behavior = close_behavior; Ok(()) })
    }

    fn set_software_preferences(
        &self,
        close_behavior: WindowsCloseBehavior,
        start_core_on_launch: bool,
        silent_start: bool,
        default_terminal: String,
    ) -> Result<GuiConfigFile, String> {
        self.update(|c| {
            c.close_behavior = close_behavior;
            c.start_core_on_launch = start_core_on_launch;
            c.silent_start = silent_start;
            c.default_terminal = normalize_agent_terminal(&default_terminal);
            Ok(())
        })
    }

    fn set_locale(&self, locale: String) -> Result<GuiConfigFile, String> {
        self.update(|c| { c.locale = normalize_app_locale(&locale).to_string(); Ok(()) })
    }

    pub fn set_download_source(&self, source: VersionDownloadSource) -> Result<GuiConfigFile, String> {
        self.set_download_candidate(VersionDownloadCandidate::builtin(source))
    }

    pub fn set_download_candidate(&self, candidate: VersionDownloadCandidate) -> Result<GuiConfigFile, String> {
        self.update(|c| {
            if let Some(url) = &candidate.custom_url {
                if !c.custom_download_mirrors.contains(url) { return Err("Custom mirror does not exist".to_string()); }
                c.active_custom_download_mirror = url.clone();
            }
            c.download_source = candidate.source;
            c.prefer_gitcode_downloads = candidate.source == VersionDownloadSource::Gitcode;
            Ok(())
        })
    }

    pub fn set_window_geometry(&self, size: SavedWindowSize, position: Option<(i32, i32)>) -> Result<GuiConfigFile, String> {
        let (nw, nh) = (Some(size.width), Some(size.height));
        let (nx, ny) = (position.map(|(x, _)| x), position.map(|(_, y)| y));
        self.patch_disk_fields(
            |c| {
                if (c.window_width, c.window_height, c.window_x, c.window_y) == (nw, nh, nx, ny) { return false; }
                (c.window_width, c.window_height, c.window_x, c.window_y) = (nw, nh, nx, ny);
                true
            },
            |c, root| {
                for (k, val) in [
                    ("window-width", c.window_width.map(i64::from)),
                    ("window-height", c.window_height.map(i64::from)),
                    ("window-x", c.window_x.map(i64::from)),
                    ("window-y", c.window_y.map(i64::from)),
                ] {
                    match val {
                        Some(v) => set_codex_table_item(root, k, toml_edit::value(v)),
                        None => { root.remove(k); }
                    }
                }
            },
        )
    }

    fn set_management_secret_key(&self, secret_key: String) -> Result<GuiConfigFile, String> {
        self.update(|c| { c.management_secret_key = secret_key; c.management_secret_key_unmanaged = false; Ok(()) })
    }

    fn sync_core_settings(&self, s: &CoreConfigSettings) -> Result<GuiConfigFile, String> {
        self.sync_core_settings_internal(s, None, false, false, None)
    }
    fn sync_core_logging_settings(&self, s: &CoreConfigSettings) -> Result<GuiConfigFile, String> {
        self.sync_core_settings_internal(s, None, false, true, None)
    }
    pub fn sync_core_settings_external(&self, s: &CoreConfigSettings) -> Result<GuiConfigFile, String> {
        self.sync_core_settings_internal(s, None, true, false, None)
    }
    fn sync_core_settings_with_api_key(&self, s: &CoreConfigSettings, added: Option<GuiApiKeyEntry>) -> Result<GuiConfigFile, String> {
        self.sync_core_settings_internal(s, added, false, false, None)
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
            apply_core_settings_to_gui_config(config, settings);
            if let Some(entry) = added_api_key.as_ref() {
                config.api_keys = merge_core_api_keys_with_gui_metadata(&config.api_keys, &settings.api_keys, Some(entry));
            }
            config.auth_dir = settings.auth_dir.clone();
            if save_usage_preference {
                config.usage_statistics_disabled = (!settings.usage_statistics_enabled).then_some(true);
            }
            if let Some(key) = management_key_override {
                config.management_secret_key = key.to_string();
                config.management_secret_key_unmanaged = key.is_empty();
            }
            if apply_external_proxy {
                apply_external_core_proxy_override(config, settings)?;
            }
            Ok(())
        })
    }

    pub fn update<F: FnOnce(&mut GuiConfigFile) -> Result<(), String>>(&self, update: F) -> Result<GuiConfigFile, String> {
        let mut current = lock_mutex(&self.inner, "GUI configuration status")?;
        let mut config = current.clone();
        update(&mut config)?;
        sanitize_gui_config(&mut config)?;
        write_gui_config(&config)?;
        *current = config.clone();
        Ok(config)
    }
}

impl From<&GuiConfigFile> for GuiSettings {
    fn from(c: &GuiConfigFile) -> Self {
        Self { host: c.host.clone(), port: c.port, allow_lan: c.allow_lan, run_on_startup: c.run_on_startup, close_behavior: c.close_behavior }
    }
}

impl From<&GuiConfigFile> for CoreConfigSettings {
    fn from(c: &GuiConfigFile) -> Self {
        Self {
            host: c.host.clone(),
            port: c.port,
            auth_dir: c.auth_dir.clone(),
            api_keys: gui_api_key_values(&c.api_keys),
            auth_dir_configured: true,
            api_keys_configured: true,
            management_secret_configured: !c.management_secret_key.is_empty(),
            debug: c.debug,
            commercial_mode: c.commercial_mode,
            logging_to_file: c.logging_to_file,
            logs_max_total_size_mb: c.logs_max_total_size_mb,
            error_logs_max_files: c.error_logs_max_files,
            usage_statistics_enabled: c.usage_statistics_enabled,
            redis_usage_queue_retention_seconds: c.redis_usage_queue_retention_seconds,
            request_log: c.request_log,
            plugins_enabled: c.plugins_enabled,
            routing_strategy: c.routing_strategy.clone(),
            proxy_url: c.proxy_url.clone(),
            routing_session_affinity: c.routing_session_affinity,
            routing_session_affinity_ttl: c.routing_session_affinity_ttl.clone(),
            disable_cooling: c.disable_cooling,
            request_retry: c.request_retry,
            max_retry_credentials: c.max_retry_credentials,
            max_retry_interval: c.max_retry_interval,
            transient_error_cooldown_seconds: c.transient_error_cooldown_seconds,
            streaming_bootstrap_retries: c.streaming_bootstrap_retries,
            management_secret_key: Some(c.management_secret_key.clone()),
        }
    }
}

impl From<&GuiConfigFile> for CoreConfigView {
    fn from(c: &GuiConfigFile) -> Self {
        Self {
            host: c.host.clone(),
            api_keys: c.api_keys.iter().map(|e| CoreApiKeyView { api_key: e.key.clone(), remark: e.remark.clone() }).collect(),
            management_secret_configured: !c.management_secret_key.is_empty(),
            management_secret_is_legacy_default: is_legacy_default_secret(&c.management_secret_key),
            management_secret_readable: !c.management_secret_key.trim().is_empty() && !is_hashed_management_secret_key(&c.management_secret_key),
            management_secret_masked: mask_management_secret_key(&c.management_secret_key),
            port: c.port,
            allow_lan: c.allow_lan,
            debug: c.debug,
            commercial_mode: c.commercial_mode,
            logging_to_file: c.logging_to_file,
            logs_max_total_size_mb: c.logs_max_total_size_mb,
            error_logs_max_files: c.error_logs_max_files,
            usage_statistics_enabled: c.usage_statistics_enabled,
            redis_usage_queue_retention_seconds: c.redis_usage_queue_retention_seconds,
            request_log: c.request_log,
            plugins_enabled: c.plugins_enabled,
            routing_strategy: c.routing_strategy.clone(),
            proxy_url: c.proxy_url.clone(),
            proxy_override: c.proxy_override,
            routing_session_affinity: c.routing_session_affinity,
            routing_session_affinity_ttl: c.routing_session_affinity_ttl.clone(),
            disable_cooling: c.disable_cooling,
            request_retry: c.request_retry,
            max_retry_credentials: c.max_retry_credentials,
            max_retry_interval: c.max_retry_interval,
            streaming_bootstrap_retries: c.streaming_bootstrap_retries,
        }
    }
}

#[derive(Deserialize)]
pub struct GithubRelease {
    pub tag_name: String,
    pub assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
pub struct GithubAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: Option<u64>,
    pub digest: Option<String>,
}

pub struct CoreBootstrap {
    pub remote_launch: bool,
    pub switch_start: bool,
    pub portable_update_ack: Option<PathBuf>,
    pub in_place_update_finalize: Option<PathBuf>,
    pub gui_config: GuiConfigFile,
    pub generated_management_secret: Option<String>,
}

pub fn bootstrap_core_states(app: &AppHandle, instance_guard: AppInstanceGuard) -> Result<CoreBootstrap, String> {
    let portable_update_ack = portable_update_ack_argument();
    let in_place_update_finalize = in_place_update_finalize_argument();
    let mut remote_cpa = remote_cpa::RemoteCpaState::load();
    let switch_start = remote_cpa.take_builtin_start().unwrap_or_else(|e| {
        eprintln!("Failed to clear built-in CPA start request: {e:?}");
        true
    });
    let remote_launch = remote_cpa.remote_launch;
    let (gui_config, generated_management_secret) = if remote_launch {
        (app_settings::desktop_preferences_only().unwrap_or_default(), None)
    } else {
        match load_or_create_gui_config_with_bootstrap() {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("{error}");
                if portable_update_ack.is_some() || in_place_update_finalize.is_some() {
                    return Err(error);
                }
                let (mut config, generated) = GuiConfigFile::fresh_with_random_secrets()
                    .map(|f| { let s = f.management_secret_key.clone(); (f, Some(s)) })
                    .unwrap_or_else(|_| (GuiConfigFile::default(), None));
                if let Err(e) = sanitize_gui_config(&mut config) {
                    eprintln!("Failed to initialize fixed credentials directory: {e}");
                }
                (config, generated)
            }
        }
    };

    app.manage(AppInstanceGuardState::new(instance_guard));
    app.manage(remote_cpa);
    app.manage(CoreDownloadState::default());
    app.manage(AutoUpdateOperationLock::default());
    app.manage(CoreProcessState::new(!remote_launch && (switch_start || should_start_core_on_launch(&gui_config))));
    app.manage(GuiConfigState::new(gui_config.clone()));
    app.manage(AgentConfigStatusCache::default());

    Ok(CoreBootstrap { remote_launch, switch_start, portable_update_ack, in_place_update_finalize, gui_config, generated_management_secret })
}

pub fn start_local_background_services(app: &AppHandle, switch_start: bool, portable_update_ack: Option<PathBuf>) {
    if let Err(e) = network_proxy::refresh(app.state::<GuiConfigState>().inner()) {
        eprintln!("Failed to read startup proxy settings: {e}");
    }
    network_proxy::start_monitor(app.clone());
    core_recovery::start(app.clone());

    let usage_app = app.clone();
    runtime::async_runtime::spawn_blocking(move || {
        if let Some(h) = usage_app.try_state::<runtime::RegisteredUsageHooks>() { h.0.start_collector(usage_app.clone()); }
    });

    if !AgentConfigStatusCache::defer_background_probes(app) {
        let agent_app = app.clone();
        runtime::async_runtime::spawn_blocking(move || {
            if let Some(h) = agent_app.try_state::<runtime::RegisteredAgentHooks>() {
                let gui = agent_app.state::<GuiConfigState>();
                let cache = agent_app.state::<AgentConfigStatusCache>();
                if let Err(e) = h.0.refresh_config_status_cache(&agent_app, gui.inner(), cache.inner()) {
                    eprintln!("Failed to refresh agent configuration status in the background: {e}");
                }
            }
        });
    }

    let core_app = app.clone();
    let runtime_update_ack = portable_update_ack;
    let in_place_finalize = in_place_update_finalize_argument();
    let can_self_update = app.capabilities().can_self_update;
    runtime::async_runtime::spawn_blocking(move || {
        let Ok(_guard) = CORE_OPERATION_LOCK.lock() else { return; };
        let gui_state = core_app.state::<GuiConfigState>();
        let proc_state = core_app.state::<CoreProcessState>();
        if proc_state.ensure_active().is_err() { proc_state.set_starting(false); return; }
        let Ok(config) = gui_state.snapshot() else { proc_state.set_starting(false); return; };

        let abort_for_update = |error: &str| -> bool {
            if runtime_update_ack.is_some() { proc_state.set_starting(false); return true; }
            if let Some(fin) = in_place_finalize.as_ref() {
                proc_state.set_starting(false);
                if let Some(h) = core_app.try_state::<runtime::RegisteredUpdaterHooks>() {
                    h.0.rollback_in_place_update(&core_app, fin, error);
                }
                return true;
            }
            false
        };

        if switch_start || should_start_core_on_launch(&config) {
            if let Ok(s) = current_core_status(Some(proc_state.inner()), Some(config.port)) {
                emit_core_status(&core_app, &s);
            }
        }
        let preserve_core = env::args_os().any(|a| a == "--preserve-core");
        match auto_install_bundled_core_if_needed(&core_app, preserve_core) {
            Ok(true) => eprintln!("Automatically installed or upgraded to the CPA kernel version bundled with the application"),
            Ok(false) => {}
            Err(e) => {
                eprintln!("Failed to automatically install CPA offline kernel: {e}");
                if abort_for_update(&e) { return; }
            }
        }
        let adopted_pids = adopt_existing_core_processes(proc_state.inner(), &config, preserve_core).unwrap_or_else(|e| {
            eprintln!("Failed to scan for and adopt the CPA kernel in the current directory: {e}");
            Vec::new()
        });
        if !adopted_pids.is_empty() {
            eprintln!("Adopted running CPA kernel in the current directory: PID {}", adopted_pids.iter().map(u32::to_string).collect::<Vec<_>>().join(", "));
        }
        drop(_guard);

        if can_self_update && runtime_update_ack.is_none() && in_place_finalize.is_none()
            && core_app.try_state::<runtime::RegisteredUpdaterHooks>().is_some_and(|h| h.0.startup(&core_app))
        {
            return;
        }
        let Ok(_guard) = CORE_OPERATION_LOCK.lock() else { return; };
        let Ok(config) = gui_state.snapshot() else { proc_state.set_starting(false); return; };
        if proc_state.managed_pid().is_none() && (switch_start || should_start_core_on_launch(&config)) {
            let start_res = retry_core_operation(3, Duration::from_millis(400), || {
                proc_state.ensure_active()?;
                start_core_process_inner(proc_state.inner(), &config)
            });
            match start_res {
                Err(e) => {
                    eprintln!("Failed to automatically start CPA kernel: {e}");
                    if switch_start || core_install_dir().is_ok_and(|dir| find_core_binary(&dir).is_some()) {
                        proc_state.recovery.halt(e.clone());
                    }
                    if abort_for_update(&e) { return; }
                }
                Ok(_) => if let Err(e) = gui_state.set_run_on_startup(true) {
                    eprintln!("Failed to save automatically started kernel state: {e}");
                },
            }
        }
        proc_state.set_starting(false);
        if let Some(h) = core_app.try_state::<runtime::RegisteredLocalBridgeHooks>() { h.0.restore(core_app.clone()); }
        if let Some(h) = core_app.try_state::<runtime::RegisteredReverseProxyHooks>() { h.0.restore(core_app.clone()); }
        if let Ok(s) = current_core_status(Some(proc_state.inner()), Some(config.port)) {
            emit_core_status(&core_app, &s);
        }
        let core_expected = !adopted_pids.is_empty() || should_start_core_on_launch(&config);
        if let Some(h) = core_app.try_state::<runtime::RegisteredUpdaterHooks>() {
            if let Some(ack) = runtime_update_ack.as_ref() {
                if let Err(e) = h.0.acknowledge_runtime(ack, proc_state.inner(), &config, core_expected) {
                    eprintln!("Application update runtime acceptance failed: {e}");
                    return;
                }
            }
            if let Some(fin) = in_place_finalize.as_ref() {
                if let Err(e) = h.0.finalize_in_place_update(&core_app, fin, proc_state.inner(), &config, core_expected) {
                    eprintln!("Application update runtime acceptance failed: {e}");
                    h.0.rollback_in_place_update(&core_app, fin, &e);
                    return;
                }
            }
            if can_self_update { h.0.spawn_background(core_app.clone()); }
        }
    });
}

pub fn shutdown_core_services(app: &AppHandle, remote_launch: bool) {
    if remote_launch {
        if let Some(h) = app.try_state::<runtime::RegisteredUsageHooks>() { h.0.stop_collector(app); }
        app.state::<AppInstanceGuardState>().release();
        return;
    }
    let process_state = app.state::<CoreProcessState>();
    process_state.shutting_down.store(true, Ordering::Release);
    process_state.recovery.cancel();
    if let Some(h) = app.try_state::<runtime::RegisteredLocalBridgeHooks>() { h.0.shutdown(app); }
    app.state::<CoreDownloadState>().cancel();
    if let Some(h) = app.try_state::<runtime::RegisteredUpdaterHooks>() { h.0.shutdown(app); }
    if let Some(h) = app.try_state::<runtime::RegisteredUsageHooks>() { h.0.stop_collector(app); }
    if let Some(h) = app.try_state::<runtime::RegisteredAgentHooks>() { h.0.shutdown(app); }
    if !process_state.shutdown_complete.load(Ordering::Acquire) {
        let _guard = CORE_OPERATION_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if !process_state.remote_selected.load(Ordering::Acquire) {
            shutdown_managed_core(process_state.inner(), app.state::<GuiConfigState>().inner());
        }
        process_state.shutdown_complete.store(true, Ordering::Release);
    }
    app.state::<AppInstanceGuardState>().release();
}

pub fn local_core_proxy_target(app: &AppHandle) -> Result<(String, Option<String>, bool), String> {
    let config = app.state::<GuiConfigState>().snapshot()?;
    let tls_enabled = current_core_tls_settings()?.enabled;
    Ok((core_origin(&config.host, config.port, tls_enabled), management_authorization(&config).ok(), tls_enabled))
}

pub use ecpa_runtime::unique_test_temp_path;

#[cfg(test)]
mod tests;
