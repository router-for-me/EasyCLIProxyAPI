pub mod environments;
pub mod launch;

pub use launch::*;

use ecpa_agents::launch_support::*;
#[cfg(windows)]
use ecpa_core::agent_shared::{
    windows_command_processor, windows_explorer_executable, windows_literal_cli_command,
    windows_powershell_executable,
};
#[cfg(any(windows, test))]
use ecpa_core::agent_shared::{
    windows_encoded_script, windows_literal_cli_invocation,
    windows_literal_cli_invocation_with_node, windows_powershell_script_invocation,
    windows_powershell_single_quoted_literal,
};
#[cfg(target_os = "linux")]
use ecpa_core::agent_shared::linux_terminal_definitions;
use ecpa_core::{
    agent_shared::{
        normalize_agent_terminal, program_on_path,
        validate_agent_config_directories, AgentConfigDirectories, AGENT_CONFIG_DIRECTORIES,
    },
    core_config::effective_agent_api_key,
    core_runtime::configure_background_command,
    path_to_string, remote_cpa, runtime, AgentClient, AgentConfigStatus, AppHandle, GuiConfigState,
    PI_AGENT_ID,
};
#[cfg(test)]
use ecpa_core::{unique_test_temp_path, DEFAULT_AGENT_TERMINAL};
use serde::{Deserialize, Serialize};
#[cfg(all(test, unix))]
use std::time::Instant;
#[cfg(test)]
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(any(unix, test))]
use std::thread;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::Duration,
};

const DEEPSEEK_HARNESS_DEFAULT_WEB_PORT: u16 = 3080;
const PI_AGENT_NAME: &str = "Pi";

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

pub fn shutdown(app: &AppHandle) {
    if let Some(deepseek_process_state) = app.try_state::<DeepSeekHarnessProcessState>() {
        if let Err(error) = launch::stop_managed_deepseek_harness(deepseek_process_state.inner()) {
            eprintln!("Failed to stop DeepSeek Harness: {error}");
        }
    }
}

#[cfg(test)]
mod tests;
