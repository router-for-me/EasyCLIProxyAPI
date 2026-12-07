use crate::log_err;
use crate::native_i18n::{native_text, NativeText};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use crate::native_i18n::native_operation_failed;
use ecpa_core::GuiConfigState;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use ecpa_core::{
    current_core_status, emit_core_status, lock_core_operation, normalize_app_locale,
    restart_core_process_with_state, start_core_process_with_state, stop_core_process_with_state,
    CoreProcessState, CoreStatus,
};
#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSEvent, NSStatusItemBehavior};
#[cfg(target_os = "macos")]
use objc2_foundation::NSString;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use std::sync::Arc;
use std::sync::Mutex;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::{Duration, Instant};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use tauri::menu::PredefinedMenuItem;
#[cfg(target_os = "macos")]
use tauri::tray::{MouseButtonState, TrayIcon};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
    Manager,
};

pub(crate) fn main_window<R: tauri::Runtime, M: Manager<R>>(manager: &M) -> Option<tauri::Window<R>> {
    manager.get_window("main")
}

pub(crate) fn reveal_main_window(app_handle: &tauri::AppHandle, sync_bounds: bool) -> Result<(), String> {
    #[cfg(windows)]
    crate::webview_recovery::request(app_handle);
    let window = main_window(app_handle).ok_or("Main window does not exist")?;
    #[cfg(target_os = "macos")]
    set_macos_dock_visible(app_handle, true);
    if let Err(error) = crate::window_activity::show(&window) {
        #[cfg(target_os = "macos")]
        set_macos_dock_visible(app_handle, false);
        return Err(format!("Failed to show main window: {error}"));
    }
    if window.is_minimized().unwrap_or(false) {
        window.unminimize().map_err(|e| format!("Failed to restore main window: {e}"))?;
        crate::window_activity::sync(app_handle);
    }
    if sync_bounds {
        log_err("synchronize the main webview bounds", crate::window_geometry::sync_main_webview_bounds(app_handle));
    }
    window.set_focus().map_err(|e| format!("Failed to focus main window: {e}"))
}

#[cfg(target_os = "macos")]
const MACOS_TRAY_ID: &str = "macos-tray";

#[cfg(target_os = "macos")]
#[derive(Default)]
struct MacosTrayClickState {
    last_click: Option<Instant>,
    sequence: u64,
}

#[cfg(target_os = "macos")]
pub(crate) fn set_macos_dock_visible(app_handle: &tauri::AppHandle, visible: bool) {
    log_err("update Dock icon visibility", app_handle.set_dock_visibility(visible));
}

#[cfg(target_os = "macos")]
pub(crate) fn show_main_window(app_handle: &tauri::AppHandle) {
    if MainThreadMarker::new().is_some() {
        log_err("reveal the main window", reveal_main_window(app_handle, false));
        return;
    }
    let handle = app_handle.clone();
    log_err("schedule showing the main window", app_handle.run_on_main_thread(move || {
        log_err("reveal the main window", reveal_main_window(&handle, false));
    }));
}

#[cfg(target_os = "macos")]
fn show_macos_tray_menu<R: tauri::Runtime>(tray: &TrayIcon<R>) {
    log_err("show the tray menu", tray.with_inner_tray_icon(|icon| {
        let Some(status_item) = icon.ns_status_item() else { return; };
        let mtm = MainThreadMarker::new().expect("tray menu must be shown on the main thread");
        if let Some(menu) = status_item.menu(mtm) {
            #[allow(deprecated)]
            status_item.popUpStatusItemMenu(&menu);
        }
    }));
}

#[cfg(target_os = "macos")]
pub(crate) fn setup_macos_tray(app: &mut tauri::App<tauri::Wry>) -> tauri::Result<()> {
    let locale = app.state::<ecpa_core::AppHandle>().state::<GuiConfigState>()
        .snapshot().map(|c| c.locale).unwrap_or_else(|_| "en".into());
    let open = MenuItem::with_id(app, "open-main-window", native_text(&locale, NativeText::OpenMainWindow), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", native_text(&locale, NativeText::Quit), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let click_state = Arc::new(Mutex::new(MacosTrayClickState::default()));
    let interval = Duration::from_secs_f64(NSEvent::doubleClickInterval());

    let tray = TrayIconBuilder::with_id(MACOS_TRAY_ID)
        .icon(app.default_window_icon().cloned().expect("application icon is required for the tray"))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app_handle, event| match event.id().as_ref() {
            "open-main-window" => show_main_window(app_handle),
            "quit" => app_handle.exit(0),
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            if !matches!(event, TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) {
                return;
            }
            let now = Instant::now();
            let Ok(mut state) = click_state.lock() else { return; };
            state.sequence += 1;
            let seq = state.sequence;
            if state.last_click.is_some_and(|t| now.duration_since(t) <= interval) {
                state.last_click = None;
                drop(state);
                show_main_window(tray.app_handle());
                return;
            }
            state.last_click = Some(now);
            drop(state);
            let (app_handle, click_state, tray_id) = (tray.app_handle().clone(), Arc::clone(&click_state), tray.id().clone());
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(interval).await;
                let show = click_state.lock().ok().is_some_and(|mut s| {
                    let matched = s.sequence == seq;
                    if matched { s.last_click = None; }
                    matched
                });
                if show {
                    if let Some(tray) = app_handle.tray_by_id(&tray_id) { show_macos_tray_menu(&tray); }
                }
            });
        })
        .build(app)?;

    tray.with_inner_tray_icon(|icon| {
        if let Some(status_item) = icon.ns_status_item() {
            status_item.setBehavior(NSStatusItemBehavior::RemovalAllowed);
            status_item.setAutosaveName(Some(&NSString::from_str(MACOS_TRAY_ID)));
        }
    })?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
const WINDOWS_TRAY_ID: &str = "windows-tray";
#[cfg(any(target_os = "linux", target_os = "windows"))]
const WINDOWS_TRAY_OPEN_MENU_ID: &str = "windows-tray-open-main-window";
#[cfg(any(target_os = "linux", target_os = "windows"))]
const WINDOWS_TRAY_STATUS_MENU_ID: &str = "windows-tray-core-status";
#[cfg(any(target_os = "linux", target_os = "windows"))]
const WINDOWS_TRAY_TOGGLE_CORE_MENU_ID: &str = "windows-tray-toggle-core";
#[cfg(any(target_os = "linux", target_os = "windows"))]
const WINDOWS_TRAY_RESTART_CORE_MENU_ID: &str = "windows-tray-restart-core";
#[cfg(any(target_os = "linux", target_os = "windows"))]
const WINDOWS_TRAY_QUIT_MENU_ID: &str = "windows-tray-quit";

#[cfg(target_os = "linux")]
static LINUX_TRAY_AVAIL_CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

#[cfg(target_os = "linux")]
pub(crate) async fn linux_tray_available_async(app_handle: &tauri::AppHandle) -> bool {
    if app_handle.tray_by_id(WINDOWS_TRAY_ID).is_none() { return false; }
    if let Ok(cache) = LINUX_TRAY_AVAIL_CACHE.lock() {
        if let Some((at, avail)) = *cache {
            if at.elapsed() < Duration::from_secs(5) { return avail; }
        }
    }
    let avail = async {
        let conn = crate::linux_theme::session_dbus().await?;
        let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(&conn)
            .destination("org.kde.StatusNotifierWatcher").ok()?
            .path("/StatusNotifierWatcher").ok()?
            .interface("org.freedesktop.DBus.Properties").ok()?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build().await.ok()?;
        let val: zbus::zvariant::OwnedValue = proxy
            .call("Get", &("org.kde.StatusNotifierWatcher", "IsStatusNotifierHostRegistered"))
            .await.ok()?;
        bool::try_from(val).ok()
    }.await.unwrap_or(false);
    if let Ok(mut cache) = LINUX_TRAY_AVAIL_CACHE.lock() {
        *cache = Some((Instant::now(), avail));
    }
    avail
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_tray_available_blocking(app_handle: &tauri::AppHandle) -> bool {
    let app = app_handle.clone();
    tauri::async_runtime::block_on(async move {
        tokio::time::timeout(Duration::from_millis(800), linux_tray_available_async(&app))
            .await
            .unwrap_or(false)
    })
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[derive(Clone, Copy)]
pub(crate) enum WindowsTrayCoreAction { Toggle, Restart }

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) struct WindowsTrayPresentation {
    pub(crate) status_text: String,
    pub(crate) toggle_text: String,
    pub(crate) toggle_enabled: bool,
    pub(crate) restart_enabled: bool,
    pub(crate) tooltip: String,
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn windows_tray_presentation(status: &CoreStatus, busy: bool, locale: &str) -> WindowsTrayPresentation {
    let (status_key, tooltip_key) = if busy {
        (NativeText::CoreStatusWorking, NativeText::TooltipCoreWorking)
    } else if !status.installed {
        (NativeText::CoreStatusNotInstalled, NativeText::TooltipCoreNotInstalled)
    } else if status.running {
        (NativeText::CoreStatusRunning, NativeText::TooltipCoreRunning)
    } else {
        (NativeText::CoreStatusStopped, NativeText::TooltipCoreStopped)
    };
    let toggle_key = if busy { NativeText::Working } else if status.running { NativeText::StopCore } else { NativeText::StartCore };
    WindowsTrayPresentation {
        status_text: native_text(locale, status_key).into(),
        toggle_text: native_text(locale, toggle_key).into(),
        toggle_enabled: status.installed && !busy,
        restart_enabled: status.installed && status.running && !busy,
        tooltip: native_text(locale, tooltip_key).into(),
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) struct WindowsTrayState {
    open_main_window: MenuItem<tauri::Wry>,
    status_item: MenuItem<tauri::Wry>,
    toggle_core_item: MenuItem<tauri::Wry>,
    restart_core_item: MenuItem<tauri::Wry>,
    quit_item: MenuItem<tauri::Wry>,
    locale: Mutex<String>,
    busy: AtomicBool,
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
impl WindowsTrayState {
    fn locale(&self) -> String {
        self.locale.lock().map(|l| l.clone()).unwrap_or_else(|_| "en".into())
    }

    fn set_locale(&self, locale: &str) {
        let norm = normalize_app_locale(locale);
        if let Ok(mut cur) = self.locale.lock() { *cur = norm.into(); }
        for (item, key) in [
            (&self.open_main_window, NativeText::OpenMainWindow),
            (&self.restart_core_item, NativeText::RestartCore),
            (&self.quit_item, NativeText::Quit),
        ] {
            log_err("update desktop tray language", item.set_text(native_text(norm, key)));
        }
    }

    fn apply_presentation(&self, p: &WindowsTrayPresentation) {
        log_err("update desktop tray core status", self.status_item.set_text(&p.status_text));
        log_err("update desktop tray action text", self.toggle_core_item.set_text(&p.toggle_text));
        log_err("update desktop tray action state", self.toggle_core_item.set_enabled(p.toggle_enabled));
        log_err("update desktop tray restart state", self.restart_core_item.set_enabled(p.restart_enabled));
    }

    fn begin_action(&self) -> bool {
        if self.busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() { return false; }
        let locale = self.locale();
        self.apply_presentation(&WindowsTrayPresentation {
            status_text: native_text(&locale, NativeText::CoreStatusWorking).into(),
            toggle_text: native_text(&locale, NativeText::Working).into(),
            toggle_enabled: false,
            restart_enabled: false,
            tooltip: String::new(),
        });
        true
    }

    fn finish_action(&self) { self.busy.store(false, Ordering::Release); }

    fn update(&self, status: &CoreStatus) -> String {
        let p = windows_tray_presentation(status, self.busy.load(Ordering::Acquire), &self.locale());
        self.apply_presentation(&p);
        p.tooltip
    }

    fn show_error(&self, error: &str) {
        let mut summary: String = error.chars().take(48).collect();
        if error.chars().count() > 48 { summary.push('…'); }
        log_err("update desktop tray error state", self.status_item.set_text(native_operation_failed(&self.locale(), &summary)));
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn show_windows_main_window(app_handle: &tauri::AppHandle) {
    log_err("reveal the main window", reveal_main_window(app_handle, false));
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn update_windows_tray_status(app_handle: &tauri::AppHandle, status: &CoreStatus) {
    let tooltip = app_handle.try_state::<WindowsTrayState>()
        .map(|s| s.update(status))
        .unwrap_or_else(|| windows_tray_presentation(status, false, "en").tooltip);
    if let Some(tray) = app_handle.tray_by_id(WINDOWS_TRAY_ID) {
        log_err("update desktop tray tooltip", tray.set_tooltip(Some(&tooltip)));
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn update_windows_tray_locale(app_handle: &tauri::AppHandle, locale: &str, status: &CoreStatus) {
    if let Some(s) = app_handle.try_state::<WindowsTrayState>() { s.set_locale(locale); }
    update_windows_tray_status(app_handle, status);
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn show_windows_tray_action_error(app_handle: &tauri::AppHandle, error: &str) {
    eprintln!("Desktop tray core operation failed: {error}");
    let locale = app_handle.try_state::<WindowsTrayState>()
        .map(|s| { s.show_error(error); s.locale() })
        .unwrap_or_else(|| "en".into());
    if let Some(tray) = app_handle.tray_by_id(WINDOWS_TRAY_ID) {
        log_err("update desktop tray error tooltip", tray.set_tooltip(Some(native_text(&locale, NativeText::TooltipCoreOperationFailed))));
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn run_windows_tray_core_action(app_handle: &tauri::AppHandle, action: WindowsTrayCoreAction) {
    let Some(tray_state) = app_handle.try_state::<WindowsTrayState>() else { return; };
    if !tray_state.begin_action() { return; }
    if let Some(tray) = app_handle.tray_by_id(WINDOWS_TRAY_ID) {
        log_err("update desktop tray busy tooltip", tray.set_tooltip(Some(native_text(&tray_state.locale(), NativeText::TooltipCoreWorking))));
    }
    let app_handle = app_handle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let core_app = app_handle.state::<ecpa_core::AppHandle>();
        let (ps, gcs) = (core_app.state::<CoreProcessState>(), core_app.state::<GuiConfigState>());
        let result = (|| -> Result<CoreStatus, String> {
            let _guard = lock_core_operation(ps.inner())?;
            match action {
                WindowsTrayCoreAction::Toggle => {
                    let config = gcs.snapshot()?;
                    if current_core_status(Some(ps.inner()), Some(config.port))?.running {
                        stop_core_process_with_state(ps.inner(), gcs.inner())
                    } else {
                        start_core_process_with_state(ps.inner(), gcs.inner())
                    }
                }
                WindowsTrayCoreAction::Restart => restart_core_process_with_state(ps.inner(), gcs.inner()),
            }
        })();
        if let Some(s) = app_handle.try_state::<WindowsTrayState>() { s.finish_action(); }
        match result {
            Ok(status) => emit_core_status(core_app.inner(), &status),
            Err(error) => {
                if let Ok(cfg) = gcs.snapshot() {
                    if let Ok(st) = current_core_status(Some(ps.inner()), Some(cfg.port)) {
                        emit_core_status(core_app.inner(), &st);
                    }
                }
                show_windows_tray_action_error(&app_handle, &error);
            }
        }
    });
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn setup_windows_tray(app: &mut tauri::App<tauri::Wry>) -> tauri::Result<()> {
    let locale = app.state::<ecpa_core::AppHandle>().state::<GuiConfigState>()
        .snapshot().map(|c| c.locale).unwrap_or_else(|_| "en".into());
    let open = MenuItem::with_id(app, WINDOWS_TRAY_OPEN_MENU_ID, native_text(&locale, NativeText::OpenMainWindow), true, None::<&str>)?;
    let status = MenuItem::with_id(app, WINDOWS_TRAY_STATUS_MENU_ID, native_text(&locale, NativeText::CoreStatusChecking), false, None::<&str>)?;
    let toggle = MenuItem::with_id(app, WINDOWS_TRAY_TOGGLE_CORE_MENU_ID, native_text(&locale, NativeText::StartCore), false, None::<&str>)?;
    let restart = MenuItem::with_id(app, WINDOWS_TRAY_RESTART_CORE_MENU_ID, native_text(&locale, NativeText::RestartCore), false, None::<&str>)?;
    let quit = MenuItem::with_id(app, WINDOWS_TRAY_QUIT_MENU_ID, native_text(&locale, NativeText::Quit), true, None::<&str>)?;
    let (sep1, sep2) = (PredefinedMenuItem::separator(app)?, PredefinedMenuItem::separator(app)?);
    let menu = Menu::with_items(app, &[&open, &sep1, &status, &toggle, &restart, &sep2, &quit])?;

    TrayIconBuilder::with_id(WINDOWS_TRAY_ID)
        .icon(app.default_window_icon().cloned().expect("application icon is required for the tray"))
        .tooltip("EasyCLIProxyAPI")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app_handle, event| match event.id().as_ref() {
            WINDOWS_TRAY_OPEN_MENU_ID => show_windows_main_window(app_handle),
            WINDOWS_TRAY_TOGGLE_CORE_MENU_ID => run_windows_tray_core_action(app_handle, WindowsTrayCoreAction::Toggle),
            WINDOWS_TRAY_RESTART_CORE_MENU_ID => run_windows_tray_core_action(app_handle, WindowsTrayCoreAction::Restart),
            WINDOWS_TRAY_QUIT_MENU_ID => app_handle.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(event, TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }) {
                show_windows_main_window(tray.app_handle());
            }
        })
        .build(app)?;

    let _ = app.manage(WindowsTrayState {
        open_main_window: open, status_item: status, toggle_core_item: toggle,
        restart_core_item: restart, quit_item: quit, locale: Mutex::new(locale), busy: AtomicBool::new(false),
    });
    Ok(())
}
