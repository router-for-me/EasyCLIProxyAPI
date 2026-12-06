//! Runtime host abstractions shared by the desktop (`cpa-gui`) and headless
//! WebUI (`ecpa-web`) shells without depending on Tauri, GTK, WebKit, or DBus.

pub use ecpa_runtime::runtime::*;

use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, OnceLock},
};

pub type RpcResult = Result<serde_json::Value, serde_json::Value>;
pub type AcpLinkCallback = Box<dyn Fn(serde_json::Value) -> Result<(), String> + Send + Sync>;

/// Application-layer lifecycle and RPC callbacks supplied by the thin top-level
/// binary shell (`cpa-gui` or `ecpa-web`) so cached UI/server library crates
/// (`ecpa-desktop`, `ecpa-web-server`) depend only on `ecpa-core` rather than
/// `ecpa-app` and all domain crates.
pub trait AppShellServices: Send + Sync + 'static {
    fn try_run_helper_subcommand(&self) -> Option<i32>;

    fn bootstrap_core_states(
        &self,
        app: &AppHandle,
        instance_guard: crate::AppInstanceGuard,
    ) -> Result<crate::CoreBootstrap, String>;

    fn start_local_background_services(
        &self,
        app: &AppHandle,
        switch_start: bool,
        portable_update_ack: Option<PathBuf>,
    );

    fn start_remote_background_services(
        &self,
        app: &AppHandle,
        portable_update_ack: Option<&Path>,
    ) -> Result<(), String>;

    fn shutdown_core_services(&self, app: &AppHandle, remote_launch: bool);

    fn finalize_remote_in_place_update(
        &self,
        _app: &AppHandle,
        _descriptor_path: &Path,
    ) -> Result<(), String> {
        Ok(())
    }

    fn rollback_in_place_update_for_reexec(
        &self,
        _descriptor_path: &Path,
        _reason: &str,
    ) -> Option<ReexecRequest> {
        None
    }

    fn dispatch_rpc(&self, app: AppHandle, command: String, args: serde_json::Value) -> RpcFuture;

    fn add_acp_account_with_callback(
        &self,
        _app: AppHandle,
        _label: String,
        _replace: Option<String>,
        _on_link: AcpLinkCallback,
    ) -> RpcFuture {
        Box::pin(async {
            Err(serde_json::Value::String(
                "ACP terminal sign-in callback is unavailable".to_string(),
            ))
        })
    }
}

/// Lifecycle callbacks registered by optional feature crates (such as the ACP
/// bridge) so `ecpa-core` can coordinate startup, local/remote switches, and
/// shutdown without depending on those crates.
pub trait LocalBridgeHooks: Send + Sync + 'static {
    fn prepare_for_local(&self, _app: &AppHandle) {}
    fn restore(&self, _app: AppHandle) {}
    fn suspend_for_remote(&self, _app: &AppHandle) {}
    fn shutdown(&self, _app: &AppHandle) {}
}

pub struct RegisteredLocalBridgeHooks(pub Arc<dyn LocalBridgeHooks>);

/// Lifecycle callback registered by `ecpa-ranking` so `ecpa-core` / `ecpa-usage`
/// can wake ranking synchronization on collector switches without depending on
/// the ranking crate.
pub trait RankingHooks: Send + Sync + 'static {
    fn wake_sync(&self, _app: &AppHandle) {}
}

pub struct RegisteredRankingHooks(pub Arc<dyn RankingHooks>);

/// Lifecycle callbacks registered by `ecpa-updater` so `ecpa-core` can
/// coordinate startup self-update checks, runtime update acknowledgement,
/// background polling, and shutdown without depending on `ecpa-updater`.
pub trait UpdaterHooks: Send + Sync + 'static {
    fn startup(&self, _app: &AppHandle) -> bool {
        false
    }

    fn acknowledge_runtime(
        &self,
        _ack_path: &Path,
        _process_state: &crate::CoreProcessState,
        _config: &crate::GuiConfigFile,
        _core_expected: bool,
    ) -> Result<(), String> {
        Ok(())
    }

    fn finalize_in_place_update(
        &self,
        _app: &AppHandle,
        _descriptor_path: &Path,
        _process_state: &crate::CoreProcessState,
        _config: &crate::GuiConfigFile,
        _core_expected: bool,
    ) -> Result<(), String> {
        Ok(())
    }

    fn rollback_in_place_update(
        &self,
        _app: &AppHandle,
        _descriptor_path: &Path,
        _reason: &str,
    ) {}

    fn spawn_background(&self, _app: AppHandle) {}

    fn shutdown(&self, _app: &AppHandle) {}
}

pub struct RegisteredUpdaterHooks(pub Arc<dyn UpdaterHooks>);

/// Lifecycle and lookup callbacks registered by `ecpa-agents` so `ecpa-core`
/// (configuration watcher, startup/shutdown) and `ecpa-acp` (Antigravity CLI
/// discovery) do not depend on `ecpa-agents`.
pub trait AgentHooks: Send + Sync + 'static {
    fn managed_paths(&self, _home: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    fn refresh_config_status_cache(
        &self,
        _app: &AppHandle,
        _gui_config_state: &crate::GuiConfigState,
        _cache: &crate::AgentConfigStatusCache,
    ) -> Result<(), String> {
        Ok(())
    }

    fn find_antigravity_cli(&self, _home: &Path) -> Option<PathBuf> {
        None
    }

    fn shutdown(&self, _app: &AppHandle) {}
}

pub struct RegisteredAgentHooks(pub Arc<dyn AgentHooks>);

/// Process-wide agent discovery and managed-configuration callbacks registered
/// by `ecpa-agents` so `ecpa-account-switch` can locate local clients and
/// decouple managed proxy configs without depending on `ecpa-agents`.
pub trait AgentBridge: Send + Sync + 'static {
    fn agent_config_paths(&self, client: crate::AgentClient, home: &Path) -> Vec<PathBuf>;
    fn codex_configuration_directory(&self, home: &Path) -> PathBuf;
    fn find_agent_executable(&self, client: crate::AgentClient, home: &Path) -> Option<PathBuf>;
    fn find_codex_desktop_executable(&self, home: &Path) -> Option<PathBuf>;
    fn find_workbuddy_desktop_executable(&self, home: &Path) -> Option<PathBuf>;
    fn find_zcode_desktop_executable(&self, home: &Path) -> Option<PathBuf>;
    fn sanitize_host_command_environment(&self, command: &mut std::process::Command);
    fn inspect_agent_managed_config(
        &self,
        client: crate::AgentClient,
        paths: &[PathBuf],
        port: u16,
        api_key: &str,
    ) -> Result<bool, String>;
    fn clear_agent_managed_configuration(
        &self,
        client: crate::AgentClient,
        home: &Path,
        port: u16,
    ) -> Result<Vec<String>, String>;
    fn close_codex_configuration(&self, home: &Path) -> Result<Vec<String>, String>;
    fn codex_uses_openai_proxy(&self, raw_toml: &str) -> bool;
}

static AGENT_BRIDGE: OnceLock<Arc<dyn AgentBridge>> = OnceLock::new();

pub fn register_agent_bridge(bridge: Arc<dyn AgentBridge>) {
    let _ = AGENT_BRIDGE.set(bridge);
}

pub mod agent_bridge {
    use super::AGENT_BRIDGE;
    use std::path::{Path, PathBuf};

    pub fn agent_config_paths(client: crate::AgentClient, home: &Path) -> Vec<PathBuf> {
        if let Some(bridge) = AGENT_BRIDGE.get() {
            return bridge.agent_config_paths(client, home);
        }
        match client {
            crate::AgentClient::ClaudeCode => vec![home.join(".claude").join("settings.json")],
            crate::AgentClient::Codex => vec![codex_configuration_directory(home).join("config.toml")],
            crate::AgentClient::GrokBuild => vec![home.join(".grok").join("config.toml")],
            crate::AgentClient::KimiCode => vec![home.join(".kimi-code").join("config.toml")],
            crate::AgentClient::ZCode => vec![home.join(".zcode").join("provider_config.json")],
            _ => Vec::new(),
        }
    }

    pub fn codex_configuration_directory(home: &Path) -> PathBuf {
        if let Some(bridge) = AGENT_BRIDGE.get() {
            return bridge.codex_configuration_directory(home);
        }
        std::env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"))
    }

    pub fn find_agent_executable(client: crate::AgentClient, home: &Path) -> Option<PathBuf> {
        AGENT_BRIDGE
            .get()
            .and_then(|bridge| bridge.find_agent_executable(client, home))
    }

    pub fn find_codex_desktop_executable(home: &Path) -> Option<PathBuf> {
        AGENT_BRIDGE
            .get()
            .and_then(|bridge| bridge.find_codex_desktop_executable(home))
    }

    pub fn find_workbuddy_desktop_executable(home: &Path) -> Option<PathBuf> {
        AGENT_BRIDGE
            .get()
            .and_then(|bridge| bridge.find_workbuddy_desktop_executable(home))
    }

    pub fn find_zcode_desktop_executable(home: &Path) -> Option<PathBuf> {
        AGENT_BRIDGE
            .get()
            .and_then(|bridge| bridge.find_zcode_desktop_executable(home))
    }

    pub fn sanitize_host_command_environment(command: &mut std::process::Command) {
        if let Some(bridge) = AGENT_BRIDGE.get() {
            bridge.sanitize_host_command_environment(command);
        }
    }

    pub fn inspect_agent_managed_config(
        client: crate::AgentClient,
        paths: &[PathBuf],
        port: u16,
        api_key: &str,
    ) -> Result<bool, String> {
        if let Some(bridge) = AGENT_BRIDGE.get() {
            bridge.inspect_agent_managed_config(client, paths, port, api_key)
        } else {
            Ok(false)
        }
    }

    pub fn clear_agent_managed_configuration(
        client: crate::AgentClient,
        home: &Path,
        port: u16,
    ) -> Result<Vec<String>, String> {
        if let Some(bridge) = AGENT_BRIDGE.get() {
            bridge.clear_agent_managed_configuration(client, home, port)
        } else {
            Ok(Vec::new())
        }
    }

    pub fn close_codex_configuration(home: &Path) -> Result<Vec<String>, String> {
        if let Some(bridge) = AGENT_BRIDGE.get() {
            bridge.close_codex_configuration(home)
        } else {
            Ok(Vec::new())
        }
    }

    pub fn codex_uses_openai_proxy(raw_toml: &str) -> bool {
        AGENT_BRIDGE
            .get()
            .is_some_and(|bridge| bridge.codex_uses_openai_proxy(raw_toml))
    }
}

pub type PromptSyncFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// Callbacks registered by `ecpa-agent-prompts` so `ecpa-agents` can resolve
/// loopback prompt-proxy origins and sync ZCode model prompts without depending
/// on `hyper`/`rustls`/`flate2` or `ecpa-agent-prompts`.
pub trait AgentPromptHooks: Send + Sync + 'static {
    fn effective_loopback_origin(&self, client_id: &str, core_port: u16) -> String;

    fn zcode_model_system_prompts_for_editor(
        &self,
        home: &Path,
    ) -> (String, std::collections::BTreeMap<String, String>);

    fn sync_zcode_catalog_model_prompts(
        &self,
        app: AppHandle,
        home: PathBuf,
        core_port: u16,
        model_prompts: Vec<(String, Option<String>)>,
    ) -> PromptSyncFuture;
}

static AGENT_PROMPT_HOOKS: OnceLock<Arc<dyn AgentPromptHooks>> = OnceLock::new();

pub fn register_agent_prompt_hooks(hooks: Arc<dyn AgentPromptHooks>) {
    let _ = AGENT_PROMPT_HOOKS.set(hooks);
}

pub mod agent_prompt_hooks {
    use super::{AppHandle, AGENT_PROMPT_HOOKS};
    use std::{collections::BTreeMap, path::Path};

    pub fn effective_loopback_origin(client_id: &str, core_port: u16) -> String {
        if let Ok(origin) = crate::remote_cpa::AGENT_ORIGIN.try_with(Clone::clone) {
            return origin;
        }
        if let Some(hooks) = AGENT_PROMPT_HOOKS.get() {
            return hooks.effective_loopback_origin(client_id, core_port);
        }
        format!("http://127.0.0.1:{core_port}")
    }

    pub fn zcode_model_system_prompts_for_editor(
        home: &Path,
    ) -> (String, BTreeMap<String, String>) {
        if let Some(hooks) = AGENT_PROMPT_HOOKS.get() {
            hooks.zcode_model_system_prompts_for_editor(home)
        } else {
            (String::new(), BTreeMap::new())
        }
    }

    pub async fn sync_zcode_catalog_model_prompts(
        app: &AppHandle,
        home: &Path,
        core_port: u16,
        model_prompts: Vec<(String, Option<String>)>,
    ) -> Result<(), String> {
        if let Some(hooks) = AGENT_PROMPT_HOOKS.get() {
            hooks
                .sync_zcode_catalog_model_prompts(
                    app.clone(),
                    home.to_path_buf(),
                    core_port,
                    model_prompts,
                )
                .await
        } else {
            Ok(())
        }
    }
}

/// Lifecycle and persistence callbacks registered by `ecpa-usage` so
/// `ecpa-core` (`provider_health`, `remote_cpa`, startup/shutdown) does not
/// depend on `ecpa-usage` or `rusqlite`.
pub trait UsageHooks: Send + Sync + 'static {
    fn persist_local_usage_event(
        &self,
        _app: &AppHandle,
        _source: &str,
        _event: serde_json::Value,
    ) -> Result<(), String> {
        Ok(())
    }

    fn switch_collector(&self, _app: &AppHandle) {}

    fn start_collector(&self, _app: AppHandle) {}

    fn stop_collector(&self, _app: &AppHandle) {}
}

pub struct RegisteredUsageHooks(pub Arc<dyn UsageHooks>);

pub type ReverseProxyFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

/// Lifecycle callbacks registered by `ecpa-reverse-proxy` so `ecpa-core` does
/// not depend on `hyper-rustls`, `tokio-rustls`, `rustls`, or `rustls-pemfile`.
pub trait ReverseProxyHooks: Send + Sync + 'static {
    fn restore(&self, _app: AppHandle) {}

    fn restore_after_core_start(&self, _app: AppHandle) -> ReverseProxyFuture {
        Box::pin(async { Ok(()) })
    }
}

pub struct RegisteredReverseProxyHooks(pub Arc<dyn ReverseProxyHooks>);
