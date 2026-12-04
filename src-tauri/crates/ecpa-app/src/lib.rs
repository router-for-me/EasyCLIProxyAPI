//! Unified application facade coordinating `ecpa-core` and domain feature
//! crates for both desktop (`cpa-gui`) and headless WebUI (`ecpa-web`) shells.

pub mod rpc;

pub use ecpa_acp as acp;
pub use ecpa_agents as agents;
pub use ecpa_ranking as ranking;
pub use ecpa_updater as updater;
pub use ecpa_usage as usage;
pub use ecpa_core::{
    AppHandle, AppInstanceGuard, CoreBootstrap,
};
use std::path::PathBuf;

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
    if let Some(code) = ecpa_agents::try_run_helper_subcommand() {
        return Some(code);
    }
    ecpa_core::try_run_helper_subcommand()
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
    app.manage(ecpa_agents::DeepSeekHarnessProcessState::default());
    ecpa_agents::register_lifecycle_hooks(app);
    app.manage(ecpa_updater::AppUpdateState::default());
    let op_lock = app.state::<ecpa_core::AutoUpdateOperationLock>().inner().clone();
    app.manage(ecpa_updater::AutoUpdateState::with_operation_lock(op_lock));
    ecpa_updater::register_lifecycle_hooks(app);
    app.manage(ecpa_ranking::RankingState::default());
    ecpa_ranking::register_lifecycle_hooks(app);
    app.manage(ecpa_acp::AcpState::default());
    ecpa_acp::register_lifecycle_hooks(app);
    app.manage(ecpa_agent_usage::AgentUsageState::default());
    Ok(bootstrap)
}

/// Starts all background services for local mode across `ecpa-core` and
/// optional domain crates.
pub fn start_local_background_services(
    app: &AppHandle,
    switch_start: bool,
    portable_update_ack: Option<PathBuf>,
) {
    if let Err(error) = ecpa_usage::codex_catalog::validate_embedded_catalog() {
        eprintln!("Invalid bundled Codex model catalog: {error}");
    }
    ecpa_agents::start_local_agent_services(app);
    ecpa_agent_usage::start_background_sync(app.clone());
    let ranking_app = app.clone();
    ecpa_core::runtime::async_runtime::spawn_blocking(move || {
        ecpa_ranking::start_ranking_sync(ranking_app);
    });
    ecpa_core::start_local_background_services(app, switch_start, portable_update_ack);
}

/// Gracefully shuts down all managed core and bridge services and releases
/// the application instance lock.
pub fn shutdown_core_services(app: &AppHandle, remote_launch: bool) {
    ecpa_ranking::stop_ranking_sync(app);
    ecpa_core::shutdown_core_services(app, remote_launch);
}
