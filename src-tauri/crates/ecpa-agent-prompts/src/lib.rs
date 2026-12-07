pub mod system_prompts;

pub use system_prompts::*;

use ecpa_agents::{
    agent_config_paths, agent_has_managed_marker, commit_config, config_images, config_paths,
    fetch_agent_models, fetch_prepared_agent_models, find_zcode_desktop_executable,
    parse_json_or_json5, sync_stepcode_managed_origin, workbuddy_managed_model,
    zcode_editor_snapshot,
};
use ecpa_core::{
    agent_shared::{
        validate_agent_config_directories, AgentConfigDirectories, AGENT_CONFIG_DIRECTORIES,
    },
    core_config::{self, effective_agent_api_key, managed_core_loopback_origin},
    core_runtime, remote_cpa, runtime, AgentClient, AgentConfigStatusCache,
    AgentModelOption, GuiConfigFile, GuiConfigState, AGENT_CONFIG_FILE_LOCK, CORE_CONFIG_FILE,
    MANAGED_AGENT_PROVIDER_ID, PI_AGENT_ID,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

struct PromptHooksImpl;

impl runtime::AgentPromptHooks for PromptHooksImpl {
    fn effective_loopback_origin(&self, client_id: &str, core_port: u16) -> String {
        system_prompts::agent_effective_loopback_origin(client_id, core_port)
    }

    fn zcode_model_system_prompts_for_editor(
        &self,
        home: &Path,
    ) -> (String, BTreeMap<String, String>) {
        system_prompts::zcode_model_system_prompts_for_editor(home)
    }

    fn sync_zcode_catalog_model_prompts(
        &self,
        app: runtime::AppHandle,
        home: PathBuf,
        core_port: u16,
        model_prompts: Vec<(String, Option<String>)>,
    ) -> runtime::PromptSyncFuture {
        Box::pin(async move {
            system_prompts::sync_zcode_catalog_model_prompts(&app, &home, core_port, model_prompts)
                .await
        })
    }
}

pub fn register_lifecycle_hooks() {
    runtime::register_agent_prompt_hooks(Arc::new(PromptHooksImpl));
}

pub fn start_local_prompt_services(app: &runtime::AppHandle) {
    if let Err(error) = system_prompts::load_agent_system_prompts(app) {
        eprintln!("Failed to load agent system prompt configuration: {error}");
    }
    system_prompts::restore_agent_prompt_proxies(app.clone());
}
