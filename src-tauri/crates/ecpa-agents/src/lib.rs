pub mod backups;
pub mod commands;
mod configuration;
pub mod deepseek_harness;
mod deepseek_desktop;
mod discovery;
mod linux_discovery;
pub mod native_oauth;
pub(crate) mod state;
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
    agent_config_paths, agent_has_managed_marker, codex_configuration_directory,
    find_agent_executable, find_zcode_desktop_executable, inspect_agent_managed_config,
};
pub(crate) use discovery::{agent_configuration_environment, is_managed_agent_base_url};
pub(crate) use discovery::*;
pub use ecpa_core::agent_shared::{
    ensure_json_object_entry, validate_agent_config_directories, write_codex_private_file,
    AgentConfigDirectories, AGENT_CONFIG_DIRECTORIES,
};
#[cfg(windows)]
pub use ecpa_core::agent_shared::windows_literal_cli_command;
pub use linux_discovery::sanitize_host_command_environment;
pub(crate) use linux_discovery::*;
pub use native_oauth::{close_codex_configuration, codex_uses_openai_proxy};
pub(crate) use native_oauth::*;
pub(crate) use state::*;
pub(crate) use templates::*;
pub use transactions::{commit_config, config_images, config_paths, parse_json_or_json5, Images};
pub(crate) use transactions::*;
pub use workbuddy::{find_workbuddy_desktop_executable, workbuddy_managed_model};
pub(crate) use workbuddy::*;
pub use stepcode::sync_stepcode_managed_origin;
pub(crate) use stepcode::*;
pub use antigravity::find_antigravity_cli;
pub(crate) use antigravity::*;
pub(crate) use copilot::*;
pub use commands::{fetch_agent_models, fetch_prepared_agent_models};
pub use zcode::zcode_editor_snapshot;
#[cfg(target_os = "windows")]
pub(crate) use windows_probe::*;

use ecpa_core::{
    agent_shared::*,
    app_user_agent,
    build_info::cpa_user_agent,
    default_claude_auto_compact_pct, default_claude_code_max_context_tokens,
    github_https_redirect_policy, remote_cpa, runtime, AgentClient, AgentConfigStatus,
    AgentConfigStatusCache, AgentLaunchTarget, AgentModelOption, AppHandle,
    ClaudeDesktopModelMapping, ClaudeDesktopModelMappings, ConfigFilesChangedPayload,
    GuiConfigFile, GuiConfigState, SpeedAliasEntry, ThinkingAliasEntry, ThinkingAliasSource,
    AGENT_CONFIG_FILE_LOCK, CLAUDE_DESKTOP_EXTENDED_CONTEXT_WINDOW, CLAUDE_DESKTOP_HAIKU_MODEL_ID,
    CLAUDE_DESKTOP_OPUS_MODEL_ID, CLAUDE_DESKTOP_SONNET_MODEL_ID, CODEX_MODEL_CATALOG_OVERRIDE_DIR,
    CODEX_MODEL_CATALOG_SOURCE_FILE, CODEX_MODEL_CATALOG_URL, CONFIG_FILES_CHANGED_EVENT,
    DEFAULT_CLAUDE_CONTEXT_WINDOW, LEGACY_CLAUDE_DESKTOP_MODEL_IDS, MANAGED_AGENT_PROVIDER_ID,
    MAX_CODEX_MODEL_CATALOG_BYTES, PI_AGENT_ID,
};
use ecpa_model_catalog::{claude_catalog, codex_catalog};
use ecpa_core::core_config::*;
use ecpa_core::core_runtime::*;
#[cfg(test)]
use ecpa_core::{
    normalize_app_locale, unique_test_temp_path, CodexModelDefinition, GuiApiKeyEntry,
    ResolvedThinkingAliasSource, ThinkingAliasSourceLocation, DEFAULT_API_KEY, MANAGED_CLAUDE_HAIKU_ALIAS_DISPLAY_NAME,
    MANAGED_CLAUDE_OPUS_ALIAS_DISPLAY_NAME, MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::fs::File;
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
mod test_state;
#[cfg(test)]
use test_state::*;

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

#[derive(Clone, Debug)]
pub enum DesktopAppTarget {
    Application(PathBuf),
    #[cfg(target_os = "windows")]
    WindowsAppId(String),
}

#[doc(hidden)]
pub mod launch_support {
    pub use crate::antigravity::{
        antigravity_cli_helper_arguments, antigravity_has_marker,
        validate_managed_antigravity_arguments,
    };
    pub use crate::copilot::copilot_has_marker;
    pub use crate::deepseek_desktop::find_deepseek_harness_desktop_application;
    #[cfg(target_os = "windows")]
    pub use crate::discovery::windows_command_for_executable;
    pub use crate::discovery::{
        agent_command_path, agent_config_paths, agent_executable_directories_from_environment,
        agent_launch_targets, command_output_with_timeout, configure_agent_command_environment,
        deepseek_harness_home, find_agent_executable, find_claude_desktop_executable,
        find_codex_app_installation, find_named_agent_executable_in_directories,
        find_opencode_desktop_application, find_pi_executable, find_zcode_desktop_executable,
        inspect_agent_config_and_executable, inspect_agent_config_with_executables,
        inspect_pi_provider_status_with_executable, manual_desktop_path, pi_agent_directory,
        read_agent_version, resolve_codex_cli, resolve_codex_cli_in_directories,
        windows_batch_command_arguments, windows_batch_executable_argument,
    };
    #[cfg(any(target_os = "linux", test))]
    pub use crate::linux_discovery::{is_safe_linux_package_id, resolve_linux_wrapper_targets};
    pub use crate::linux_discovery::sanitize_host_command_environment;
    pub use crate::stepcode::find_stepcode_desktop_executable;
    #[cfg(target_os = "windows")]
    pub use crate::windows_probe::{
        find_windows_claude_app_id, stop_windows_matching_processes, windows_desktop_stop_target,
        windows_process_matches_stop_target,
    };
    pub use crate::workbuddy::find_workbuddy_desktop_executable;
    pub use crate::DesktopAppTarget;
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

pub struct PreparedAgentModels {
    pub models: Vec<AgentModelOption>,
    pub codex_catalog: Option<String>,
}

pub(crate) fn agent_effective_loopback_origin(client_id: &str, core_port: u16) -> String {
    runtime::agent_prompt_hooks::effective_loopback_origin(client_id, core_port)
}

pub(crate) fn zcode_model_system_prompts_for_editor(
    home: &Path,
) -> (String, std::collections::BTreeMap<String, String>) {
    runtime::agent_prompt_hooks::zcode_model_system_prompts_for_editor(home)
}

pub(crate) async fn sync_zcode_catalog_model_prompts(
    app: &AppHandle,
    home: &Path,
    core_port: u16,
    model_prompts: Vec<(String, Option<String>)>,
) -> Result<(), String> {
    runtime::agent_prompt_hooks::sync_zcode_catalog_model_prompts(app, home, core_port, model_prompts)
        .await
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

    fn shutdown(&self, _app: &AppHandle) {}
}

struct AgentsBridge;

impl runtime::AgentBridge for AgentsBridge {
    fn agent_config_paths(&self, client: AgentClient, home: &Path) -> Vec<PathBuf> {
        discovery::agent_config_paths(client, home)
    }

    fn codex_configuration_directory(&self, home: &Path) -> PathBuf {
        discovery::codex_configuration_directory(home)
    }

    fn find_agent_executable(&self, client: AgentClient, home: &Path) -> Option<PathBuf> {
        discovery::find_agent_executable(client, home)
    }

    fn find_codex_desktop_executable(&self, home: &Path) -> Option<PathBuf> {
        discovery::find_codex_app_installation(home).and_then(|target| match target {
            DesktopAppTarget::Application(path) => Some(path),
            #[cfg(target_os = "windows")]
            DesktopAppTarget::WindowsAppId(app_id) => {
                windows_probe::find_windows_codex_store_executable(&app_id)
            }
        })
    }

    fn find_workbuddy_desktop_executable(&self, home: &Path) -> Option<PathBuf> {
        workbuddy::find_workbuddy_desktop_executable(home)
    }

    fn find_zcode_desktop_executable(&self, home: &Path) -> Option<PathBuf> {
        discovery::find_zcode_desktop_executable(home)
    }

    fn sanitize_host_command_environment(&self, command: &mut Command) {
        linux_discovery::sanitize_host_command_environment(command);
    }

    fn inspect_agent_managed_config(
        &self,
        client: AgentClient,
        paths: &[PathBuf],
        port: u16,
        api_key: &str,
    ) -> Result<bool, String> {
        discovery::inspect_agent_managed_config(client, paths, port, api_key)
            .map(|(configured, _, _)| configured)
    }

    fn clear_agent_managed_configuration(
        &self,
        client: AgentClient,
        home: &Path,
        port: u16,
    ) -> Result<Vec<String>, String> {
        configuration::clear_agent_managed_configuration(client, home, port)
            .map(|result| result.changed_files)
    }

    fn close_codex_configuration(&self, home: &Path) -> Result<Vec<String>, String> {
        native_oauth::close_codex_configuration(home).map(|result| result.changed_files)
    }

    fn codex_uses_openai_proxy(&self, raw_toml: &str) -> bool {
        raw_toml
            .parse::<toml_edit::DocumentMut>()
            .ok()
            .is_some_and(|doc| native_oauth::codex_uses_openai_proxy(&doc))
    }
}

pub fn register_lifecycle_hooks(app: &AppHandle) {
    runtime::register_agent_bridge(Arc::new(AgentsBridge));
    app.manage(runtime::RegisteredAgentHooks(Arc::new(
        AgentsLifecycleHooks,
    )));
}

#[cfg(test)]
mod tests;
