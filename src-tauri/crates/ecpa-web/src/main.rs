mod auth;
mod config;
mod proxy;
mod server;
mod upload;

use auth::{AuthManager, AuthMode, WebServerRuntimeInfo};
use config::{parse_cli_args, resolve_config, usage_text};
use ecpa_app::{
    bootstrap_core_states, shutdown_core_services, start_local_background_services,
    try_run_helper_subcommand,
};
use ecpa_core::{
    acquire_app_instance_guard, set_data_dir_override, AppHandle as CoreAppHandle,
};
use server::{build_router, serve, AppState, WebHostPlatform};
use std::{
    env,
    sync::{atomic::AtomicUsize, Arc},
};
use tokio_util::sync::CancellationToken;

fn main() {
    ecpa_core::init_build_info(ecpa_core::AppBuildInfo {
        app_version: env!("CARGO_PKG_VERSION"),
        release_family: option_env!("ECPA_RELEASE_FAMILY"),
        stable_series_version: option_env!("ECPA_STABLE_SERIES_VERSION"),
        preview_series_version: option_env!("ECPA_PREVIEW_SERIES_VERSION"),
        gitcode_gui_repository: option_env!("GITCODE_GUI_REPOSITORY"),
        gitcode_core_repository: option_env!("GITCODE_CORE_REPOSITORY"),
    });

    if let Some(code) = try_run_helper_subcommand() {
        std::process::exit(code);
    }

    let cli = match parse_cli_args(env::args().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };

    if cli.show_help {
        println!("{}", usage_text());
        return;
    }
    if cli.show_version {
        println!("ecpa-web {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let web_config = match resolve_config(&cli) {
        Ok(cfg) => cfg,
        Err(error) => {
            eprintln!("Configuration error: {error}");
            std::process::exit(2);
        }
    };

    set_data_dir_override(web_config.data_dir.clone());
    upload::cleanup_stale_uploads(&web_config.data_dir);

    let instance_guard = match acquire_app_instance_guard() {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(error) => {
            eprintln!("Failed to initialize async runtime: {error}");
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
    let core_app = CoreAppHandle::new(host);

    let bootstrap = match bootstrap_core_states(&core_app, instance_guard) {
        Ok(bootstrap) => bootstrap,
        Err(error) => {
            eprintln!("Failed to bootstrap core runtime: {error}");
            std::process::exit(1);
        }
    };

    let remote_launch = bootstrap.remote_launch;
    let auth_bootstrap = match AuthManager::initialize(&web_config) {
        Ok(bootstrap) => bootstrap,
        Err(error) => {
            eprintln!("Failed to initialize WebUI authentication: {error}");
            shutdown_core_services(&core_app, remote_launch);
            std::process::exit(1);
        }
    };

    if remote_launch {
        ecpa_app::usage::start_usage_collector(core_app.clone());
        ecpa_app::ranking::start_ranking_sync(core_app.clone());
        if let Some(ack_path) = bootstrap.portable_update_ack.as_ref() {
            if let Err(error) =
                ecpa_app::updater::acknowledge_update_runtime_with_probe(ack_path, false, || Ok((0, 0)))
            {
                eprintln!("Application update runtime acceptance failed: {error}");
            }
        }
    } else {
        start_local_background_services(
            &core_app,
            bootstrap.switch_start,
            bootstrap.portable_update_ack,
        );
    }

    let app_state = AppState {
        core_app: core_app.clone(),
        auth: Arc::new(auth_bootstrap.auth),
        runtime: WebServerRuntimeInfo::from(&web_config),
        data_dir: web_config.data_dir.clone(),
        static_dir: web_config.static_dir.clone(),
        active_sse_clients,
        shutdown: shutdown.clone(),
    };
    let auth_mode = app_state.auth.mode();
    let router = build_router(app_state);

    println!("============================================================");
    println!(
        "  EasyCLIProxyAPI Headless WebUI v{}",
        env!("CARGO_PKG_VERSION")
    );
    println!("  Listening : {}", web_config.display_url());
    println!("  Data dir  : {}", web_config.data_dir.display());
    match auth_mode {
        AuthMode::None => {
            println!("  Auth      : DISABLED (--no-auth, loopback only)");
        }
        AuthMode::PasswordHash => {
            if let Some(generated) = auth_bootstrap.generated_password.as_deref() {
                println!("  Auth      : Standalone WebUI password (generated & saved)");
                println!("  Password  : {generated}");
                println!("  Note      : Use this password to sign in (independent of CPA management key). You can change it in Quick Configuration or reset via --password / ECPA_WEB_PASSWORD.");
            } else {
                println!("  Auth      : Standalone WebUI password (config.toml [webui], cookie session)");
            }
        }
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
        serve(&web_config, router, shutdown).await
    });

    eprintln!("Shutting down EasyCLIProxyAPI Headless WebUI...");
    shutdown_core_services(&core_app, remote_launch);

    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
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
