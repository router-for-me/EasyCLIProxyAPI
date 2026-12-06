//! Unified application facade coordinating `ecpa-core` and domain feature
//! crates for both desktop (`cpa-gui`) and headless WebUI (`ecpa-web`) shells.

pub mod rpc;

pub use ecpa_acp as acp;
pub use ecpa_agents as agents;
pub use ecpa_ranking as ranking;
pub use ecpa_updater as updater;
pub use ecpa_usage as usage;
pub use ecpa_core::{AppHandle, AppInstanceGuard, AppShellServices, CoreBootstrap};
use std::path::{Path, PathBuf};

/// Concrete application services implementation passed by thin binary shells
/// (`cpa-gui`, `ecpa-web`) into cached shell runtime libraries (`ecpa-desktop`,
/// `ecpa-web-server`).
#[derive(Clone, Copy, Default)]
pub struct AppFacade;

impl AppShellServices for AppFacade {
    fn try_run_helper_subcommand(&self) -> Option<i32> {
        try_run_helper_subcommand()
    }

    fn bootstrap_core_states(
        &self,
        app: &AppHandle,
        instance_guard: AppInstanceGuard,
    ) -> Result<CoreBootstrap, String> {
        bootstrap_core_states(app, instance_guard)
    }

    fn start_local_background_services(
        &self,
        app: &AppHandle,
        switch_start: bool,
        portable_update_ack: Option<PathBuf>,
    ) {
        start_local_background_services(app, switch_start, portable_update_ack)
    }

    fn start_remote_background_services(
        &self,
        app: &AppHandle,
        portable_update_ack: Option<&Path>,
    ) -> Result<(), String> {
        start_remote_background_services(app, portable_update_ack)
    }

    fn shutdown_core_services(&self, app: &AppHandle, remote_launch: bool) {
        shutdown_core_services(app, remote_launch)
    }

    fn finalize_remote_in_place_update(
        &self,
        _app: &AppHandle,
        descriptor_path: &Path,
    ) -> Result<(), String> {
        ecpa_updater::finalize_in_place_update_with_probe(descriptor_path, false, || {
            Err("Unexpected core acceptance in Remote mode".into())
        })
    }

    fn rollback_in_place_update_for_reexec(
        &self,
        descriptor_path: &Path,
        reason: &str,
    ) -> Option<ecpa_core::ReexecRequest> {
        ecpa_updater::rollback_in_place_update_for_reexec(descriptor_path, reason)
    }

    fn dispatch_rpc(
        &self,
        app: AppHandle,
        command: String,
        args: serde_json::Value,
    ) -> ecpa_core::runtime::RpcFuture {
        Box::pin(async move { rpc::dispatch(app, &command, args).await })
    }

    fn add_acp_account_with_callback(
        &self,
        app: AppHandle,
        label: String,
        replace: Option<String>,
        on_link: ecpa_core::AcpLinkCallback,
    ) -> ecpa_core::runtime::RpcFuture {
        Box::pin(async move {
            let status = ecpa_acp::add_acp_account_with_callback(app, label, replace, move |link| {
                let value = serde_json::to_value(&link).map_err(|error| error.to_string())?;
                on_link(value)
            })
            .await
            .map_err(serde_json::Value::String)?;
            serde_json::to_value(status).map_err(|error| serde_json::Value::String(error.to_string()))
        })
    }
}

/// Executes internal helper CLI subcommands (`--cpa-acp-tools`, `--cpa-copilot-cli`,
/// Antigravity helper, `--portable-update-helper`). Returns `Some(exit_code)` if the
/// process handled a helper invocation and should exit immediately.
pub fn try_run_helper_subcommand() -> Option<i32> {
    let helper_args = std::env::args_os().collect::<Vec<_>>();
    if helper_args.get(1).is_some_and(|arg| arg == "--cpa-acp-tools") {
        let result = ecpa_acp::run_mcp_helper();
        return Some(match result {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        });
    }
    let mut args = std::env::args_os();
    while let Some(argument) = args.next() {
        if argument == "--portable-update-helper" {
            let result = args
                .next()
                .map(PathBuf::from)
                .ok_or_else(|| "Application update helper is missing its descriptor file".to_string())
                .and_then(|path| ecpa_updater::run_portable_update_helper(&path));
            if let Err(error) = result {
                eprintln!("{error}");
            }
            return Some(0);
        }
    }
    ecpa_agents::try_run_helper_subcommand()
}

/// Loads configuration, registers all shared and domain crate states (plus
/// lifecycle hooks) into `app`, and returns bootstrap metadata.
pub fn bootstrap_core_states(
    app: &AppHandle,
    instance_guard: AppInstanceGuard,
) -> Result<CoreBootstrap, String> {
    let bootstrap = ecpa_core::bootstrap_core_states(app, instance_guard)?;
    app.manage(ecpa_usage::UsageCollectorState::default());
    ecpa_usage::register_lifecycle_hooks(app);
    app.manage(ecpa_agent_launch::DeepSeekHarnessProcessState::default());
    ecpa_agents::register_lifecycle_hooks(app);
    ecpa_agent_prompts::register_lifecycle_hooks();
    app.manage(ecpa_updater::AppUpdateState::default());
    let op_lock = app.state::<ecpa_core::AutoUpdateOperationLock>().inner().clone();
    app.manage(ecpa_updater::AutoUpdateState::with_operation_lock(op_lock));
    ecpa_updater::register_lifecycle_hooks(app);
    app.manage(ecpa_ranking::RankingState::default());
    ecpa_ranking::register_lifecycle_hooks(app);
    app.manage(ecpa_acp::AcpState::default());
    ecpa_acp::register_lifecycle_hooks(app);
    app.manage(ecpa_agent_usage::AgentUsageState::default());
    ecpa_reverse_proxy::register_lifecycle_hooks(app);
    Ok(bootstrap)
}

/// Starts background services for remote-only launch mode (usage collector,
/// ranking sync, and portable update runtime acknowledgement).
pub fn start_remote_background_services(
    app: &AppHandle,
    portable_update_ack: Option<&Path>,
) -> Result<(), String> {
    ecpa_usage::start_usage_collector(app.clone());
    ecpa_ranking::start_ranking_sync(app.clone());
    if let Some(ack_path) = portable_update_ack {
        ecpa_updater::acknowledge_update_runtime_with_probe(ack_path, false, || {
            Err("Unexpected core acceptance in Remote mode".into())
        })?;
    }
    Ok(())
}

/// Starts all background services for local mode across `ecpa-core` and
/// optional domain crates.
pub fn start_local_background_services(
    app: &AppHandle,
    switch_start: bool,
    portable_update_ack: Option<PathBuf>,
) {
    if let Err(error) = ecpa_model_catalog::codex_catalog::validate_embedded_catalog() {
        eprintln!("Invalid bundled Codex model catalog: {error}");
    }
    ecpa_agents::start_local_agent_services(app);
    ecpa_agent_prompts::start_local_prompt_services(app);
    ecpa_agent_usage::start_background_sync(app.clone());
    let ranking_app = app.clone();
    ecpa_core::runtime::async_runtime::spawn_blocking(move || {
        ecpa_ranking::start_ranking_sync(ranking_app);
    });
    if let Err(error) = ecpa_watcher::start_configuration_file_watcher(app.clone()) {
        eprintln!("Failed to start configuration file watcher: {error}");
    }
    ecpa_core::start_local_background_services(app, switch_start, portable_update_ack);
}

/// Gracefully shuts down all managed core and bridge services and releases
/// the application instance lock.
pub fn shutdown_core_services(app: &AppHandle, remote_launch: bool) {
    ecpa_agent_launch::shutdown(app);
    ecpa_ranking::stop_ranking_sync(app);
    ecpa_core::shutdown_core_services(app, remote_launch);
}
