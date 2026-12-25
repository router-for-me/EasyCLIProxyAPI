#[cfg(any(target_os = "linux", test))]
mod linux_graphics;
mod linux_theme;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod native_i18n;
mod plugin_webview;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod tray;
#[cfg(any(windows, test))]
mod webview_recovery;
mod window_activity;
mod window_geometry;
mod window_material;
#[cfg(target_os = "windows")]
mod windows_frame;

use ecpa_core::{
    acquire_app_instance_guard, configured_window_size, core_base_dir,
    open_directory_in_file_manager, path_to_string, should_start_hidden,
    AppHandle as CoreAppHandle, AppShellServices, CoreProcessState, CoreStatus, GuiConfigState,
    HostPlatform, OpenUrlOutcome, RuntimeCapabilities, WindowsCloseAction, WindowsCloseBehavior,
};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Arc, OnceLock},
};
use tauri::{Emitter, Manager};
use tauri_plugin_autostart::ManagerExt as AutostartManagerExt;
use tauri_plugin_opener::OpenerExt;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use tray::*;
use window_geometry::*;

#[cfg(any(target_os = "linux", target_os = "windows"))]
const WINDOWS_CLOSE_REQUEST_EVENT: &str = "windows-close-requested";
const AUTOSTART_ARGUMENT: &str = "--autostart";

pub(crate) fn log_err<T, E: std::fmt::Display>(action: &str, result: Result<T, E>) {
    if let Err(error) = result {
        eprintln!("Failed to {action}: {error}");
    }
}

struct DesktopHostPlatform {
    tauri_app: OnceLock<tauri::AppHandle>,
    data_dir: String,
}

impl DesktopHostPlatform {
    fn new(data_dir: String) -> Self { Self { tauri_app: OnceLock::new(), data_dir } }
    fn attach(&self, app: tauri::AppHandle) { let _ = self.tauri_app.set(app); }
    fn tauri_handle(&self) -> Result<&tauri::AppHandle, String> {
        self.tauri_app.get().ok_or_else(|| "Desktop host is unavailable".into())
    }
}

impl HostPlatform for DesktopHostPlatform {
    fn capabilities(&self) -> RuntimeCapabilities { RuntimeCapabilities::desktop(self.data_dir.clone()) }
    fn exit(&self, code: i32) { if let Ok(app) = self.tauri_handle() { app.exit(code); } }
    fn request_restart(&self) { if let Ok(app) = self.tauri_handle() { app.request_restart(); } }
    fn app_data_dir(&self) -> Result<PathBuf, String> {
        match self.tauri_handle() {
            Ok(app) => app.path().app_data_dir().map_err(|e| e.to_string()),
            Err(_) => ecpa_core::runtime::default_app_data_dir(),
        }
    }
    fn is_ui_active(&self) -> bool { self.tauri_app.get().is_some_and(window_activity::is_active) }
    fn on_core_status_changed(&self, status: &CoreStatus) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if let Ok(app) = self.tauri_handle() { update_windows_tray_status(app, status); }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let _ = status;
    }
    fn on_locale_changed(&self, locale: &str, status: &CoreStatus) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if let Ok(app) = self.tauri_handle() { update_windows_tray_locale(app, locale, status); }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let _ = (locale, status);
    }
    fn autostart_enabled(&self) -> Result<bool, String> {
        self.tauri_handle()?.autolaunch().is_enabled().map_err(|e| format!("Failed to read system startup status: {e}"))
    }
    fn set_autostart_enabled(&self, enabled: bool) -> Result<(), String> {
        let mgr = self.tauri_handle()?.autolaunch();
        if enabled { mgr.enable().map_err(|e| format!("Failed to enable launch at startup: {e}")) }
        else { mgr.disable().map_err(|e| format!("Failed to disable launch at startup: {e}")) }
    }
    fn open_url(&self, url: &str, program: Option<&str>) -> Result<OpenUrlOutcome, String> {
        self.tauri_handle()?.opener().open_url(url, program).map_err(|e| format!("Failed to open browser: {e}"))?;
        Ok(OpenUrlOutcome::Opened)
    }
    fn open_path(&self, path: &Path) -> Result<(), String> {
        if path.is_dir() { open_directory_in_file_manager(path) }
        else { tauri_plugin_opener::open_path(path, None::<&str>).map_err(|e| e.to_string()) }
    }
}

#[tauri::command]
async fn resolve_windows_close_request(
    app: tauri::AppHandle,
    core_app: tauri::State<'_, CoreAppHandle>,
    action: WindowsCloseAction,
    remember: Option<bool>,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if action == WindowsCloseAction::MinimizeToTray && !linux_tray_available_async(&app).await {
        return Err("System tray is unavailable; keep the main window open or exit the app".into());
    }
    if remember.unwrap_or(false) {
        let behavior = match action {
            WindowsCloseAction::Exit => WindowsCloseBehavior::Exit,
            WindowsCloseAction::MinimizeToTray => WindowsCloseBehavior::MinimizeToTray,
        };
        core_app.state::<GuiConfigState>().set_close_behavior(behavior)?;
    }
    match action {
        WindowsCloseAction::Exit => app.exit(0),
        WindowsCloseAction::MinimizeToTray => {
            let window = main_window(&app).ok_or("Main window does not exist")?;
            window_activity::hide(&window).map_err(|e| format!("Failed to hide main window: {e}"))?;
        }
    }
    Ok(())
}

#[tauri::command]
async fn add_acp_account(
    core_app: tauri::State<'_, CoreAppHandle>,
    services: tauri::State<'_, Arc<dyn AppShellServices>>,
    label: String,
    replace: Option<String>,
    on_link: tauri::ipc::Channel<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    services
        .add_acp_account_with_callback(
            core_app.inner().clone(), label, replace,
            Box::new(move |link| on_link.send(link).map_err(|_| "Antigravity terminal sign-in did not complete".into())),
        )
        .await
        .map_err(|e| match e { serde_json::Value::String(s) => s, other => other.to_string() })
}

macro_rules! define_desktop_commands {
    (
        remote_allowed { $($remote_name:literal => $remote_fn:path,)* }
        local_only { $($local_name:literal => $local_fn:path,)* }
    ) => {
        fn desktop_local_handler() -> fn(tauri::ipc::Invoke<tauri::Wry>) -> bool {
            tauri::generate_handler![$($local_fn,)* $($remote_fn,)*]
        }
        fn desktop_remote_handler() -> fn(tauri::ipc::Invoke<tauri::Wry>) -> bool {
            tauri::generate_handler![$($remote_fn,)*]
        }
        fn is_desktop_command(command: &str) -> bool { matches!(command, $($local_name |)* $($remote_name)|*) }
        fn is_remote_desktop_command(command: &str) -> bool { matches!(command, $($remote_name)|*) }
    };
}

define_desktop_commands! {
    remote_allowed {
        "close_plugin_webview" => plugin_webview::close_plugin_webview,
        "hide_plugin_webview" => plugin_webview::hide_plugin_webview,
        "detect_window_material" => window_material::detect_window_material,
        "set_window_material" => window_material::set_window_material,
        "main_window_active" => window_activity::main_window_active,
        "get_linux_system_theme" => linux_theme::get_linux_system_theme,
    }
    local_only {
        "add_acp_account" => add_acp_account,
        "resolve_windows_close_request" => resolve_windows_close_request,
        "show_plugin_webview" => plugin_webview::show_plugin_webview,
        "set_plugin_webview_bounds" => plugin_webview::set_plugin_webview_bounds,
    }
}

fn start_app_activation_for_main_window(_app: &tauri::AppHandle) {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        let activation_app = _app.clone();
        if let Err(error) = ecpa_core::start_app_activation_listener(move || {
            let handle = activation_app.clone();
            log_err("schedule showing the main window", activation_app.run_on_main_thread(move || show_windows_main_window(&handle)));
        }) {
            eprintln!("{error}");
        }
    }
}

fn spawn_event_bridge(core_app: &CoreAppHandle, tauri_app: tauri::AppHandle) {
    let mut rx = core_app.subscribe_events();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let _ = match ev.target.as_deref() {
                        Some(target) => tauri_app.emit_to(target, &ev.event, ev.payload),
                        None => tauri_app.emit(&ev.event, ev.payload),
                    };
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

pub fn run(
    build_info: ecpa_core::AppBuildInfo,
    services: Arc<dyn AppShellServices>,
    build_context: fn() -> tauri::Context<tauri::Wry>,
) {
    ecpa_core::init_build_info(build_info);
    if let Some(code) = services.try_run_helper_subcommand() {
        if code != 0 { std::process::exit(code); }
        return;
    }
    #[cfg(target_os = "linux")]
    unsafe { linux_graphics::configure(); }

    let instance_guard = match acquire_app_instance_guard() {
        Ok(guard) => guard,
        Err(error) => {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if ecpa_core::portable_update_ack_argument().is_none() && ecpa_core::request_running_app_activation() {
                return;
            }
            eprintln!("{error}");
            return;
        }
    };

    let data_dir = core_base_dir().map(|p| path_to_string(&p)).unwrap_or_default();
    let host = Arc::new(DesktopHostPlatform::new(data_dir));
    let core_app = CoreAppHandle::new(host.clone());
    let bootstrap = match services.bootstrap_core_states(&core_app, instance_guard) {
        Ok(b) => b,
        Err(error) => { eprintln!("{error}"); return; }
    };

    let (remote_launch, switch_start, portable_update_ack) =
        (bootstrap.remote_launch, bootstrap.switch_start, bootstrap.portable_update_ack);
    let initial_window_size = configured_window_size(&bootstrap.gui_config);
    let initial_window_position = configured_window_position(&bootstrap.gui_config);
    let start_hidden = !switch_start && !remote_launch && should_start_hidden(&bootstrap.gui_config);

    #[allow(unused_mut)]
    let mut context = build_context();
    #[cfg(target_os = "linux")]
    linux_graphics::configure_main_window(context.config_mut());

    let (setup_core, setup_host, setup_services) = (core_app.clone(), host.clone(), services.clone());
    let (desktop_local, desktop_remote, invoke_services) = (desktop_local_handler(), desktop_remote_handler(), services.clone());

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![AUTOSTART_ARGUMENT]),
        ))
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .manage(core_app)
        .manage(services.clone())
        .manage(window_activity::WindowActivity::default())
        .manage(plugin_webview::PluginWebviewState::default())
        .manage(MainWindowState::new(initial_window_size, initial_window_position))
        .on_window_event(move |window, event| {
            if window.label() != "main" { return; }
            #[cfg(windows)]
            match event {
                tauri::WindowEvent::ScaleFactorChanged { .. } => webview_recovery::request_bounds_refresh(window.app_handle()),
                tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Focused(true) => webview_recovery::request(window.app_handle()),
                _ => {}
            }
            if matches!(event, tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Focused(_)) {
                window_activity::sync(window.app_handle());
            }
            match event {
                tauri::WindowEvent::Moved(pos) => {
                    let state = window.state::<MainWindowState>();
                    if state.position_tracking.load(Ordering::Acquire)
                        && !window.is_minimized().unwrap_or(true)
                        && !window.is_maximized().unwrap_or(true)
                    {
                        log_err("record main window position", state.replace_position(*pos));
                    }
                }
                tauri::WindowEvent::Resized(phys) => {
                    if let Some(sz) = window.scale_factor().ok().and_then(|s| logical_window_size_from_physical(phys, s)) {
                        log_err("record main window size", window.state::<MainWindowState>().replace(sz));
                    }
                }
                tauri::WindowEvent::ScaleFactorChanged { scale_factor, new_inner_size, .. } => {
                    if let Some(sz) = logical_window_size_from_physical(new_inner_size, *scale_factor) {
                        log_err("record main window size", window.state::<MainWindowState>().replace(sz));
                    }
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    let remote_selected = window.state::<CoreAppHandle>().state::<CoreProcessState>().remote_selected.load(Ordering::Acquire);
                    if !remote_launch && !remote_selected {
                        api.prevent_close();
                        #[cfg(target_os = "macos")]
                        {
                            set_macos_dock_visible(window.app_handle(), false);
                            if let Err(err) = window_activity::hide(window) {
                                eprintln!("Failed to hide main window: {err}");
                                set_macos_dock_visible(window.app_handle(), true);
                            }
                        }
                        #[cfg(any(target_os = "linux", target_os = "windows"))]
                        log_err("show desktop close confirmation", window.emit(WINDOWS_CLOSE_REQUEST_EVENT, ()));
                    }
                }
                _ => {}
            }
        })
        .setup(move |app| {
            setup_host.attach(app.handle().clone());
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                ecpa_core::runtime::async_runtime::set_handle(rt);
            }
            spawn_event_bridge(&setup_core, app.handle().clone());
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    windows_frame::install(&window)?;
                    window.set_decorations(false)?;
                    webview_recovery::install(&window)?;
                }
                window.set_background_color(Some(tauri::window::Color(255, 255, 255, 255)))?;
            }
            if remote_launch {
                start_app_activation_for_main_window(app.handle());
                configure_initial_main_window(app.handle(), false)?;
                setup_services.start_remote_background_services(&setup_core, portable_update_ack.as_deref())?;
                return Ok(());
            }
            if let Err(error) = restore_main_window_geometry(app.handle()) { eprintln!("{error}"); }
            app.state::<MainWindowState>().position_tracking.store(true, Ordering::Release);
            #[cfg(target_os = "macos")]
            setup_macos_tray(app)?;
            #[cfg(target_os = "linux")]
            if let Err(error) = setup_windows_tray(app) {
                eprintln!("Failed to set up Linux tray; keeping the main window available: {error}");
            }
            #[cfg(target_os = "windows")]
            setup_windows_tray(app)?;
            log_err("configure startup window state", configure_initial_main_window(app.handle(), start_hidden));
            start_app_activation_for_main_window(app.handle());
            setup_services.start_local_background_services(&setup_core, switch_start, portable_update_ack);
            Ok(())
        })
        .invoke_handler(move |invoke| {
            let command = invoke.message.command().to_string();
            let core_app = invoke.message.webview().state::<CoreAppHandle>().inner().clone();
            let remote = core_app.state::<ecpa_core::remote_cpa::RemoteCpaState>().uses_external_dispatch();
            if is_desktop_command(&command) {
                if remote {
                    if is_remote_desktop_command(&command) { return desktop_remote(invoke); }
                    invoke.resolver.reject(format!("Built-in CPA operation unavailable for the selected external instance: {command}"));
                    return true;
                }
                return desktop_local(invoke);
            }
            let payload = match invoke.message.payload() {
                tauri::ipc::InvokeBody::Json(value) => value.clone(),
                tauri::ipc::InvokeBody::Raw(_) => serde_json::Value::Null,
            };
            let (resolver, dispatch_services) = (invoke.resolver, invoke_services.clone());
            tauri::async_runtime::spawn(async move {
                match dispatch_services.dispatch_rpc(core_app, command, payload).await {
                    Ok(value) => resolver.resolve(value),
                    Err(error) => resolver.reject(error),
                }
            });
            true
        })
        .build(context)
        .expect("failed to build app");

    app.run(move |app_handle, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { has_visible_windows: false, .. } => show_main_window(app_handle),
        tauri::RunEvent::ExitRequested { api, code, .. } => {
            #[cfg(windows)]
            webview_recovery::stop(app_handle);
            if remote_launch { return; }
            let core_app = app_handle.state::<CoreAppHandle>().inner().clone();
            let process_state = core_app.state::<CoreProcessState>();
            if process_state.shutdown_complete.load(Ordering::Acquire) { return; }
            api.prevent_exit();
            if process_state.shutting_down.swap(true, Ordering::AcqRel) { return; }
            log_err("save main window geometry", persist_main_window_geometry(app_handle));
            let (handle, shutdown_services) = (app_handle.clone(), services.clone());
            tauri::async_runtime::spawn_blocking(move || {
                shutdown_services.shutdown_core_services(&core_app, false);
                handle.exit(code.unwrap_or(0));
            });
        }
        tauri::RunEvent::Exit => {
            #[cfg(windows)]
            webview_recovery::stop(app_handle);
            services.shutdown_core_services(app_handle.state::<CoreAppHandle>().inner(), remote_launch);
        }
        _ => {}
    });
}
