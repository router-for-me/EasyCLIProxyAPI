extern crate self as ecpa_runtime;

pub mod build_info;
pub mod fs_utils;
pub mod model_capabilities;
pub mod runtime;

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

pub use build_info::{
    app_user_agent, app_version, build_info, cpa_user_agent, init_build_info, AppBuildInfo,
};
pub use fs_utils::{
    consume_software_write, core_base_dir, executable_dir, is_wsl_path, macos_app_resources_dir,
    normalized_config_path, path_to_string, remember_software_write, replace_file_atomically,
    set_data_dir_override, sha256_bytes, unique_test_temp_path, write_bytes_atomically,
};
#[cfg(windows)]
pub use fs_utils::retry_windows_file_replace;
pub use ecpa_macros::rpc_routes;
pub use runtime::{
    async_runtime, default_app_data_dir, get_runtime_capabilities, resolve_home_dir, AppEvent,
    AppHandle, AppPaths, HostPlatform, NullHostPlatform, OpenUrlOutcome, ReexecRequest, RpcFuture,
    RuntimeCapabilities, State, __ecpa_rpc_get_runtime_capabilities,
};

pub const MAX_CODEX_MODEL_CATALOG_BYTES: usize = 4 * 1024 * 1024;
pub const MODEL_ALIAS_CONFIG_SECTIONS: &[&str] = &[
    "codex-api-key",
    "openai-compatibility",
    "claude-api-key",
    "gemini-api-key",
];

pub static AGENT_CONFIG_FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryStatus {
    pub phase: &'static str,
    pub attempt: usize,
    pub delay_seconds: u64,
    pub detail: String,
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
    pub recovery: Option<RecoveryStatus>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModelOption {
    pub name: String,
    pub alias: Option<String>,
    #[serde(default)]
    pub is_alias: bool,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_modalities: Option<Vec<String>>,
    #[serde(skip)]
    pub harness_metadata: Option<serde_json::Value>,
    #[serde(skip)]
    pub reasoning_levels: Vec<String>,
}
