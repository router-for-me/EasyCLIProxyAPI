pub mod auth;
pub mod config;
pub mod proxy;
pub mod server;
pub mod upload;

use auth::{AuthManager, WebServerRuntimeInfo};
use config::{parse_cli_args, resolve_config, usage_text};
use ecpa_core::{
    acquire_app_instance_guard, in_place_update_finalize_argument, set_data_dir_override,
    AppBuildInfo, AppHandle as CoreAppHandle, AppShellServices, ReexecRequest,
};
use server::{bind_server, build_router, serve_bound, AppState, EmbeddedAssetLookup, WebHostPlatform};
use std::{
    env,
    path::Path,
    sync::{atomic::AtomicUsize, Arc},
    time::Duration,
};
#[cfg(unix)]
use std::process::Command;
use tokio_util::sync::CancellationToken;

/// Runs the headless WebUI server using application services and embedded static
/// assets supplied by the thin `ecpa-web` entry binary.
pub fn run(
    build_info: AppBuildInfo,
    services: Arc<dyn AppShellServices>,
    embedded_asset: EmbeddedAssetLookup,
) {
    ecpa_core::init_build_info(build_info);

    if let Some(code) = services.try_run_helper_subcommand() {
        std::process::exit(code);
    }

    let in_place_finalize = in_place_update_finalize_argument();

    let cli = match parse_cli_args(env::args().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}");
            maybe_rollback_and_reexec(&services, in_place_finalize.as_deref(), &error);
            std::process::exit(2);
        }
    };

    if cli.show_help {
        println!("{}", usage_text());
        return;
    }
    if cli.show_version {
        println!("ecpa-web {}", ecpa_core::app_version());
        return;
    }

    let web_config = match resolve_config(&cli) {
        Ok(cfg) => cfg,
        Err(error) => {
            let message = format!("Configuration error: {error}");
            eprintln!("{message}");
            maybe_rollback_and_reexec(&services, in_place_finalize.as_deref(), &message);
            std::process::exit(2);
        }
    };

    set_data_dir_override(web_config.data_dir.clone());
    upload::cleanup_stale_uploads(&web_config.data_dir);

    let instance_guard = match acquire_app_instance_guard() {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("{error}");
            maybe_rollback_and_reexec(&services, in_place_finalize.as_deref(), &error);
            std::process::exit(1);
        }
    };

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(error) => {
            let message = format!("Failed to initialize async runtime: {error}");
            eprintln!("{message}");
            drop(instance_guard);
            maybe_rollback_and_reexec(&services, in_place_finalize.as_deref(), &message);
            std::process::exit(1);
        }
    };

    ecpa_core::runtime::async_runtime::set_handle(rt.handle().clone());

    let shutdown = CancellationToken::new();
    let active_sse_clients = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(WebHostPlatform::new(
        web_config.data_dir.clone(),
        Arc::clone(&active_sse_clients),
        shutdown.clone(),
    ));
    let core_app = CoreAppHandle::new(Arc::clone(&host) as Arc<dyn ecpa_core::HostPlatform>);

    let bootstrap = match services.bootstrap_core_states(&core_app, instance_guard) {
        Ok(bootstrap) => bootstrap,
        Err(error) => {
            let message = format!("Failed to bootstrap core runtime: {error}");
            eprintln!("{message}");
            drop(core_app);
            rt.shutdown_timeout(Duration::from_secs(2));
            maybe_rollback_and_reexec(&services, in_place_finalize.as_deref(), &message);
            std::process::exit(1);
        }
    };

    let remote_launch = bootstrap.remote_launch;
    let auth_bootstrap = match AuthManager::initialize(&web_config) {
        Ok(bootstrap) => bootstrap,
        Err(error) => {
            let message = format!("Failed to initialize WebUI authentication: {error}");
            eprintln!("{message}");
            services.shutdown_core_services(&core_app, remote_launch);
            drop(core_app);
            rt.shutdown_timeout(Duration::from_secs(2));
            maybe_rollback_and_reexec(&services, in_place_finalize.as_deref(), &message);
            std::process::exit(1);
        }
    };

    let bound_server = match rt.block_on(bind_server(&web_config)) {
        Ok(bound) => bound,
        Err(error) => {
            eprintln!("{error}");
            services.shutdown_core_services(&core_app, remote_launch);
            drop(core_app);
            rt.shutdown_timeout(Duration::from_secs(2));
            maybe_rollback_and_reexec(&services, in_place_finalize.as_deref(), &error);
            std::process::exit(1);
        }
    };

    let in_place_finalize = bootstrap.in_place_update_finalize.or(in_place_finalize);
    if remote_launch {
        if let Err(error) = services
            .start_remote_background_services(&core_app, bootstrap.portable_update_ack.as_deref())
        {
            eprintln!("Application update runtime acceptance failed: {error}");
            if let Some(finalize_path) = in_place_finalize.as_deref() {
                drop(bound_server);
                services.shutdown_core_services(&core_app, remote_launch);
                drop(core_app);
                rt.shutdown_timeout(Duration::from_secs(2));
                maybe_rollback_and_reexec(&services, Some(finalize_path), &error);
                std::process::exit(1);
            }
        } else if let Some(finalize_path) = in_place_finalize.as_deref() {
            if let Err(error) = services.finalize_remote_in_place_update(&core_app, finalize_path) {
                eprintln!("Application update runtime acceptance failed: {error}");
                drop(bound_server);
                services.shutdown_core_services(&core_app, remote_launch);
                drop(core_app);
                rt.shutdown_timeout(Duration::from_secs(2));
                maybe_rollback_and_reexec(&services, Some(finalize_path), &error);
                std::process::exit(1);
            }
        }
    } else {
        services.start_local_background_services(
            &core_app,
            bootstrap.switch_start,
            bootstrap.portable_update_ack,
        );
        if let Some(finalize_path) = in_place_finalize.clone() {
            let watchdog_app = core_app.clone();
            let watchdog_shutdown = shutdown.clone();
            let watchdog_services = Arc::clone(&services);
            rt.spawn(async move {
                tokio::select! {
                    _ = watchdog_shutdown.cancelled() => return,
                    _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                }
                if let Some(rollback) = watchdog_services.rollback_in_place_update_for_reexec(
                    &finalize_path,
                    "Updated WebUI did not confirm startup within 60 seconds; rolling back",
                ) {
                    let _ = watchdog_app.schedule_reexec(rollback);
                }
            });
        }
    }

    let app_state = AppState {
        core_app: core_app.clone(),
        services: Arc::clone(&services),
        embedded_asset,
        auth: Arc::new(auth_bootstrap.auth),
        runtime: WebServerRuntimeInfo::from(&web_config),
        data_dir: web_config.data_dir.clone(),
        static_dir: web_config.static_dir.clone(),
        active_sse_clients,
        shutdown: shutdown.clone(),
    };
    let router = build_router(app_state);

    println!("============================================================");
    println!(
        "  EasyCLIProxyAPI Headless WebUI v{}",
        ecpa_core::app_version()
    );
    println!("  Listening : {}", web_config.display_url());
    println!("  Data dir  : {}", web_config.data_dir.display());
    if let Some(generated) = auth_bootstrap.generated_password.as_deref() {
        println!("  Auth      : Standalone WebUI password (generated & saved)");
        println!("  Password  : {generated}");
        println!("  Note      : Use this password to sign in (independent of CPA management key). You can change it in Quick Configuration or reset anytime via --password / ECPA_WEB_PASSWORD.");
    } else if auth_bootstrap.password_updated {
        println!("  Auth      : Standalone WebUI password (updated via --password / ECPA_WEB_PASSWORD, previous sessions invalidated)");
    } else {
        println!("  Auth      : Standalone WebUI password (config.toml [webui], cookie session; reset anytime via --password / ECPA_WEB_PASSWORD)");
    }
    if web_config.trust_proxy {
        println!(
            "  Proxy     : Trusting forwarded headers from {} CIDR(s)",
            web_config.trusted_proxy_cidrs.len()
        );
    }
    println!("============================================================");

    let signal_shutdown = shutdown.clone();
    let result = rt.block_on(async move {
        tokio::spawn(wait_for_shutdown_signal(signal_shutdown));
        serve_bound(bound_server, router, shutdown).await
    });

    eprintln!("Shutting down EasyCLIProxyAPI Headless WebUI...");
    services.shutdown_core_services(&core_app, remote_launch);
    let pending_reexec = host.take_pending_reexec();
    drop(core_app);
    rt.shutdown_timeout(Duration::from_secs(2));

    if let Some(reexec) = pending_reexec {
        execute_in_place_reexec(&services, reexec);
    }

    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(unix)]
pub(crate) fn build_reexec_command(reexec: &ReexecRequest) -> Command {
    let mut command = Command::new(&reexec.executable);
    command.args(&reexec.args);
    for key in &reexec.env_remove {
        command.env_remove(key);
    }
    for (key, value) in &reexec.env_set {
        command.env(key, value);
    }
    command
}

#[cfg(unix)]
fn exec_reexec_request(reexec: &ReexecRequest) -> std::io::Error {
    use std::os::unix::process::CommandExt;

    build_reexec_command(reexec).exec()
}

#[cfg(unix)]
fn execute_in_place_reexec(services: &Arc<dyn AppShellServices>, reexec: ReexecRequest) -> ! {
    eprintln!(
        "Re-executing EasyCLIProxyAPI Headless WebUI in-place ({})...",
        reexec.executable.display()
    );
    let error = exec_reexec_request(&reexec);
    eprintln!(
        "In-place re-exec failed ({}): {error}",
        reexec.executable.display()
    );
    if let Some(descriptor_path) = reexec.rollback_descriptor.as_deref() {
        if let Some(rollback) = services.rollback_in_place_update_for_reexec(
            descriptor_path,
            &format!("Failed to exec updated binary: {error}"),
        ) {
            eprintln!(
                "Rolling back EasyCLIProxyAPI Headless WebUI in-place ({})...",
                rollback.executable.display()
            );
            let rollback_error = exec_reexec_request(&rollback);
            eprintln!("Rollback re-exec failed: {rollback_error}");
        }
    }
    std::process::exit(1);
}

#[cfg(not(unix))]
fn execute_in_place_reexec(_services: &Arc<dyn AppShellServices>, _reexec: ReexecRequest) {}

fn maybe_rollback_and_reexec(
    services: &Arc<dyn AppShellServices>,
    descriptor_path: Option<&Path>,
    reason: &str,
) {
    let Some(descriptor_path) = descriptor_path else {
        return;
    };
    if let Some(rollback) = services.rollback_in_place_update_for_reexec(descriptor_path, reason) {
        execute_in_place_reexec(services, rollback);
    }
}

async fn wait_for_shutdown_signal(shutdown: CancellationToken) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = shutdown.cancelled() => return,
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = shutdown.cancelled() => return,
        }
    }
    shutdown.cancel();
}
