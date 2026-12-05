pub mod backups;
pub mod commands;
mod configuration;
pub mod deepseek_harness;
mod deepseek_desktop;
mod discovery;
pub mod environments;
pub mod launch;
mod linux_discovery;
pub mod native_oauth;
pub(crate) mod state;
pub mod system_prompts;
pub mod templates;
mod transactions;
mod workbuddy;
mod stepcode;
pub(crate) mod antigravity;
mod copilot;
pub mod zcode;
#[cfg(target_os = "windows")]
pub mod windows_probe;

pub(crate) use backups::*;
pub(crate) use commands::*;
pub use configuration::clear_agent_managed_configuration;
pub(crate) use configuration::*;
pub(crate) use deepseek_harness::*;
pub(crate) use deepseek_desktop::*;
pub use discovery::{
    agent_config_paths, codex_configuration_directory, find_agent_executable,
    find_zcode_desktop_executable, inspect_agent_managed_config,
};
pub(crate) use discovery::{agent_configuration_environment, is_managed_agent_base_url};
pub(crate) use discovery::*;
pub use ecpa_core::agent_shared::{
    ensure_json_object_entry, validate_agent_config_directories, write_codex_private_file,
    AgentConfigDirectories, AGENT_CONFIG_DIRECTORIES,
};
#[cfg(windows)]
pub use ecpa_core::agent_shared::windows_literal_cli_command;
pub(crate) use launch::*;
pub use linux_discovery::sanitize_host_command_environment;
pub(crate) use linux_discovery::*;
pub use native_oauth::{close_codex_configuration, codex_uses_openai_proxy};
pub(crate) use native_oauth::*;
pub(crate) use state::*;
pub(crate) use system_prompts::*;
pub(crate) use templates::*;
pub(crate) use transactions::*;
pub use workbuddy::find_workbuddy_desktop_executable;
pub(crate) use workbuddy::*;
pub(crate) use stepcode::*;
pub use antigravity::find_antigravity_cli;
pub(crate) use antigravity::*;
pub(crate) use copilot::*;
pub(crate) use zcode::*;
#[cfg(target_os = "windows")]
pub(crate) use windows_probe::*;

use ecpa_core::{
    agent_shared::*,
    app_user_agent,
    build_info::cpa_user_agent,
    core_config, core_runtime, default_claude_auto_compact_pct,
    default_claude_code_max_context_tokens, github_https_redirect_policy, remote_cpa,
    reverse_proxy, runtime, AgentClient, AgentConfigStatus, AgentConfigStatusCache,
    AgentLaunchTarget, AgentModelOption, AppHandle, ClaudeDesktopModelMapping,
    ClaudeDesktopModelMappings, ConfigFilesChangedPayload, GuiConfigFile, GuiConfigState,
    SpeedAliasEntry, ThinkingAliasEntry, ThinkingAliasSource, AGENT_CONFIG_FILE_LOCK,
    CLAUDE_DESKTOP_EXTENDED_CONTEXT_WINDOW, CLAUDE_DESKTOP_HAIKU_MODEL_ID,
    CLAUDE_DESKTOP_OPUS_MODEL_ID, CLAUDE_DESKTOP_SONNET_MODEL_ID,
    CODEX_MODEL_CATALOG_OVERRIDE_DIR, CODEX_MODEL_CATALOG_SOURCE_FILE, CODEX_MODEL_CATALOG_URL,
    CONFIG_FILES_CHANGED_EVENT, CORE_CONFIG_FILE, DEFAULT_CLAUDE_CONTEXT_WINDOW,
    LEGACY_CLAUDE_DESKTOP_MODEL_IDS, MANAGED_AGENT_PROVIDER_ID, MAX_CODEX_MODEL_CATALOG_BYTES,
    PI_AGENT_ID,
};
use ecpa_usage::{claude_catalog, codex_catalog, usage};
use ecpa_core::core_config::*;
use ecpa_core::core_runtime::*;
#[cfg(test)]
use ecpa_core::{
    normalize_app_locale, unique_test_temp_path, CodexModelDefinition, GuiApiKeyEntry,
    ResolvedThinkingAliasSource, ThinkingAliasSourceLocation, DEFAULT_AGENT_TERMINAL,
    DEFAULT_API_KEY, MANAGED_CLAUDE_HAIKU_ALIAS_DISPLAY_NAME,
    MANAGED_CLAUDE_OPUS_ALIAS_DISPLAY_NAME, MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::{
    collections::HashMap,
    fs::File,
    sync::LazyLock,
};
use std::{
    collections::HashSet,
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ZCODE_PROVIDER_CONFIG_FILE: &str = "provider_config.json";
const KIMI_CODE_CONFIG_FILE: &str = "config.toml";
const GROK_BUILD_CONFIG_FILE: &str = "config.toml";
const DEEPSEEK_HARNESS_PROVIDER_ID: &str = "easy-cliproxyapi";
const DEEPSEEK_HARNESS_CREDENTIAL: &str = "EASYCLIPROXYAPI_API_KEY";
const DEEPSEEK_HARNESS_CREDENTIALS_VERSION: u64 = 1;
const DEEPSEEK_HARNESS_DEFAULT_WEB_PORT: u16 = 3080;
const DEEPSEEK_HARNESS_SETTINGS_FILE: &str = "settings.yaml";
const DEEPSEEK_HARNESS_CREDENTIALS_FILE: &str = ".credentials.yaml";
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
const CLAUDE_CODE_MAX_CONTEXT_TOKENS_ENV: &str = "CLAUDE_CODE_MAX_CONTEXT_TOKENS";
const CLAUDE_CODE_AUTO_COMPACT_WINDOW_ENV: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";
const CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV: &str =
    "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY";
const CLAUDE_CODE_AUTO_MODE_SERVER_ENV: &str = "CLAUDE_CODE_AUTO_MODE_SERVER";
const CLAUDE_AUTOCOMPACT_PCT_OVERRIDE_ENV: &str = "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE";
const DISABLE_AUTO_COMPACT_ENV: &str = "DISABLE_AUTO_COMPACT";
const CLAUDE_CODE_MANAGED_MODEL_SETTINGS_ENV: &str = "EASYCLIPROXY_CLAUDE_CODE_MODEL_SETTINGS";
const CLAUDE_CODE_MANAGED_STARTUP_MODEL_ENV: &str = "EASYCLIPROXY_CLAUDE_CODE_STARTUP_MODEL";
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

#[cfg(test)]
static CODEX_APPLIED_STATES: LazyLock<Mutex<HashMap<PathBuf, AgentAppliedState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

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

#[derive(Clone, Debug)]
enum DesktopAppTarget {
    Application(PathBuf),
    #[cfg(target_os = "windows")]
    WindowsAppId(String),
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

/// Executes agent-owned CLI helper subcommands (`--cpa-copilot-cli` and the
/// Antigravity helper).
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
    None
}

/// Loads persisted agent overrides and restores agent prompt proxies during
/// local startup.
pub fn start_local_agent_services(app: &AppHandle) {
    if let Err(error) = load_codex_model_catalog_override(app) {
        eprintln!(
            "Failed to load Codex model catalog update file; using bundled catalog: {error}"
        );
    }
    if let Err(error) = load_codex_model_customizations(app) {
        eprintln!("Failed to load Codex custom model configuration: {error}");
    }
    if let Err(error) = load_agent_system_prompts(app) {
        eprintln!("Failed to load agent system prompt configuration: {error}");
    }
    restore_agent_prompt_proxies(app.clone());
}

struct AgentsLifecycleHooks;

impl runtime::AgentHooks for AgentsLifecycleHooks {
    fn managed_paths(&self, home: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for client in [
            AgentClient::ClaudeCode,
            AgentClient::ClaudeDesktop,
            AgentClient::Codex,
            AgentClient::OpenCode,
            AgentClient::OpenClaw,
            AgentClient::Hermes,
            AgentClient::DeepSeekHarness,
            AgentClient::ZCode,
            AgentClient::WorkBuddy,
            AgentClient::StepCode,
            AgentClient::AntigravityCli,
            AgentClient::KimiCode,
            AgentClient::GrokBuild,
            AgentClient::Omp,
        ] {
            paths.extend(agent_managed_paths(client, home));
        }
        paths
    }

    fn refresh_config_status_cache(
        &self,
        app: &AppHandle,
        gui_config_state: &GuiConfigState,
        cache: &AgentConfigStatusCache,
    ) -> Result<(), String> {
        refresh_agent_config_status_cache(app, gui_config_state, cache).map(|_| ())
    }

    fn find_antigravity_cli(&self, home: &Path) -> Option<PathBuf> {
        antigravity::find_antigravity_cli(home)
    }

    fn shutdown(&self, app: &AppHandle) {
        if let Some(deepseek_process_state) = app.try_state::<DeepSeekHarnessProcessState>() {
            if let Err(error) = stop_managed_deepseek_harness(deepseek_process_state.inner()) {
                eprintln!("Failed to stop DeepSeek Harness: {error}");
            }
        }
    }
}

pub fn register_lifecycle_hooks(app: &AppHandle) {
    app.manage(runtime::RegisteredAgentHooks(Arc::new(
        AgentsLifecycleHooks,
    )));
}

#[cfg(test)]
mod tests;
