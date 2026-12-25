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
    tray::TrayIconBuilder,
    Manager,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use tauri::tray::{MouseButton, TrayIconEvent};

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
    _menu: Menu<tauri::Wry>,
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

#[cfg(target_os = "windows")]
mod windows_tray_fallback {
    use super::show_windows_main_window;
    use std::{
        cell::{Cell, RefCell},
        panic::{catch_unwind, AssertUnwindSafe},
        rc::Rc,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GetCursorPos, PostMessageW, SetForegroundWindow, TrackPopupMenu, HMENU,
                TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONUP,
                WM_NCDESTROY, WM_NULL, WM_RBUTTONUP,
            },
        },
    };

    /// Matches `tray-icon`'s internal `WM_USER_TRAYICON` callback message.
    const WM_USER_TRAYICON: u32 = 6002;
    const SUBCLASS_ID: usize = 0x4543_5054;
    const CONTEXT_MENU_DEDUP_WINDOW: Duration = Duration::from_millis(150);

    #[link(name = "user32")]
    extern "system" {
        fn GetDoubleClickTime() -> u32;
    }

    fn system_double_click_interval() -> Duration {
        let ms = unsafe { GetDoubleClickTime() };
        Duration::from_millis(u64::from(ms.clamp(200, 1500)))
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum TrayAction {
        None,
        OpenMainWindow,
        LeftUp,
        ShowContextMenu,
    }

    pub(super) fn classify_tray_message(msg: u32, lparam: LPARAM) -> TrayAction {
        if msg == WM_CONTEXTMENU {
            return TrayAction::ShowContextMenu;
        }
        if msg == WM_USER_TRAYICON {
            // Mask to LOWORD so both legacy and NOTIFYICON_VERSION_4 encodings match.
            return match (lparam as u32) & 0xFFFF {
                WM_LBUTTONDBLCLK => TrayAction::OpenMainWindow,
                WM_LBUTTONUP => TrayAction::LeftUp,
                WM_RBUTTONUP | WM_CONTEXTMENU => TrayAction::ShowContextMenu,
                _ => TrayAction::None,
            };
        }
        TrayAction::None
    }

    /// Detects left double-clicks whether the tray host emits native
    /// `WM_LBUTTONDBLCLK` or two rapid `WM_LBUTTONUP` messages (common in
    /// custom Windows tray flyouts).
    struct LeftClickTracker {
        last_up: Option<Instant>,
        last_open: Option<Instant>,
        interval: Duration,
    }

    impl LeftClickTracker {
        fn new(interval: Duration) -> Self {
            Self { last_up: None, last_open: None, interval }
        }

        fn on_double_click(&mut self, now: Instant) -> bool {
            self.last_up = None;
            if self.last_open.is_some_and(|at| now.duration_since(at) < self.interval) {
                return false;
            }
            self.last_open = Some(now);
            true
        }

        fn on_left_up(&mut self, now: Instant) -> bool {
            // Ignore the trailing WM_LBUTTONUP that follows a native WM_LBUTTONDBLCLK.
            if self.last_open.is_some_and(|at| now.duration_since(at) < self.interval) {
                self.last_up = None;
                return false;
            }
            if self.last_up.is_some_and(|at| now.duration_since(at) <= self.interval) {
                self.last_up = None;
                self.last_open = Some(now);
                return true;
            }
            self.last_up = Some(now);
            false
        }
    }

    struct SubclassData {
        app_handle: tauri::AppHandle,
        hpopupmenu: isize,
        showing_menu: Cell<bool>,
        last_menu_closed_at: Cell<Option<Instant>>,
        left_clicks: RefCell<LeftClickTracker>,
    }

    impl SubclassData {
        fn can_open_menu(&self) -> bool {
            if self.showing_menu.get() {
                return false;
            }
            !self
                .last_menu_closed_at
                .get()
                .is_some_and(|at| at.elapsed() < CONTEXT_MENU_DEDUP_WINDOW)
        }
    }

    unsafe fn show_popup_menu(hwnd: HWND, data: &SubclassData) {
        if data.hpopupmenu == 0 || !data.can_open_menu() {
            return;
        }
        let mut cursor = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut cursor) == 0 {
            return;
        }
        data.showing_menu.set(true);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            data.hpopupmenu as HMENU,
            TPM_BOTTOMALIGN | TPM_LEFTALIGN,
            cursor.x,
            cursor.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        // Finalize task switching after notification area context menus per Win32 docs.
        PostMessageW(hwnd, WM_NULL, 0, 0);
        data.showing_menu.set(false);
        data.last_menu_closed_at.set(Some(Instant::now()));
    }

    unsafe extern "system" fn tray_event_guard(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        ref_data: usize,
    ) -> LRESULT {
        let handled = catch_unwind(AssertUnwindSafe(|| -> Option<LRESULT> {
            if msg == WM_NCDESTROY {
                RemoveWindowSubclass(hwnd, Some(tray_event_guard), SUBCLASS_ID);
                drop(Rc::from_raw(ref_data as *const SubclassData));
                return None;
            }
            let action = classify_tray_message(msg, lparam);
            if action == TrayAction::None {
                return None;
            }
            // Keep an extra Rc alive across modal TrackPopupMenu / window activation in case
            // the tray window is destroyed re-entrantly before this callback returns.
            let ptr = ref_data as *const SubclassData;
            Rc::increment_strong_count(ptr);
            let data = Rc::from_raw(ptr);
            match action {
                TrayAction::OpenMainWindow => {
                    if data.left_clicks.borrow_mut().on_double_click(Instant::now()) {
                        show_windows_main_window(&data.app_handle);
                    }
                    Some(0)
                }
                TrayAction::LeftUp => {
                    if data.left_clicks.borrow_mut().on_left_up(Instant::now()) {
                        show_windows_main_window(&data.app_handle);
                        Some(0)
                    } else {
                        None
                    }
                }
                TrayAction::ShowContextMenu => {
                    show_popup_menu(hwnd, &data);
                    Some(0)
                }
                TrayAction::None => None,
            }
        }))
        .ok()
        .flatten();
        handled.unwrap_or_else(|| DefSubclassProc(hwnd, msg, wparam, lparam))
    }

    /// Bypasses `tray-icon`'s `Shell_NotifyIconGetRect` early return on Windows so
    /// double-click and right-click menus keep working with custom tray hosts and
    /// Windows shell quirks, and also responds to `WM_CONTEXTMENU`.
    pub(super) fn install(tray: &tauri::tray::TrayIcon<tauri::Wry>, app_handle: tauri::AppHandle, hpopupmenu: isize) {
        let res = tray.with_inner_tray_icon(move |icon| {
            // Disable tray-icon's own right-click menu so the subclass never pops it twice.
            icon.set_show_menu_on_right_click(false);
            let hwnd = icon.window_handle() as isize as HWND;
            if hwnd.is_null() {
                return;
            }
            let data = Rc::into_raw(Rc::new(SubclassData {
                app_handle,
                hpopupmenu,
                showing_menu: Cell::new(false),
                last_menu_closed_at: Cell::new(None),
                left_clicks: RefCell::new(LeftClickTracker::new(system_double_click_interval())),
            }));
            unsafe {
                if SetWindowSubclass(hwnd, Some(tray_event_guard), SUBCLASS_ID, data as usize) == 0 {
                    drop(Rc::from_raw(data));
                    icon.set_show_menu_on_right_click(true);
                    eprintln!("Failed to install Windows tray event fallback subclass");
                }
            }
        });
        crate::log_err("install Windows tray event fallback", res);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn classifies_double_click_right_click_and_context_menu_messages() {
            assert_eq!(classify_tray_message(WM_USER_TRAYICON, WM_LBUTTONDBLCLK as LPARAM), TrayAction::OpenMainWindow);
            assert_eq!(classify_tray_message(WM_USER_TRAYICON, WM_LBUTTONUP as LPARAM), TrayAction::LeftUp);
            assert_eq!(classify_tray_message(WM_USER_TRAYICON, WM_RBUTTONUP as LPARAM), TrayAction::ShowContextMenu);
            assert_eq!(classify_tray_message(WM_USER_TRAYICON, WM_CONTEXTMENU as LPARAM), TrayAction::ShowContextMenu);
            // NOTIFYICON_VERSION_4 packs icon coordinates into HIWORD(lParam).
            let v4_dblclk = ((1234isize) << 16) | (WM_LBUTTONDBLCLK as isize);
            assert_eq!(classify_tray_message(WM_USER_TRAYICON, v4_dblclk), TrayAction::OpenMainWindow);
            assert_eq!(classify_tray_message(WM_CONTEXTMENU, 0), TrayAction::ShowContextMenu);
            assert_eq!(classify_tray_message(WM_USER_TRAYICON, 0x0201), TrayAction::None);
        }

        #[test]
        fn detects_double_click_from_native_or_paired_left_up_events() {
            let start = Instant::now();
            let mut tracker = LeftClickTracker::new(Duration::from_millis(500));
            // Paired WM_LBUTTONUP from custom tray flyouts opens on the second release.
            assert!(!tracker.on_left_up(start));
            assert!(tracker.on_left_up(start + Duration::from_millis(200)));
            // A duplicate WM_LBUTTONDBLCLK right after is ignored.
            assert!(!tracker.on_double_click(start + Duration::from_millis(220)));

            // Native WM_LBUTTONDBLCLK opens once and suppresses its trailing WM_LBUTTONUP.
            let t2 = start + Duration::from_secs(2);
            assert!(!tracker.on_left_up(t2));
            assert!(tracker.on_double_click(t2 + Duration::from_millis(180)));
            assert!(!tracker.on_left_up(t2 + Duration::from_millis(210)));

            // Slow single clicks do not trigger open.
            let t3 = start + Duration::from_secs(5);
            assert!(!tracker.on_left_up(t3));
            assert!(!tracker.on_left_up(t3 + Duration::from_millis(700)));
        }
    }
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

    #[cfg(target_os = "windows")]
    let hpopupmenu = {
        use tauri::menu::ContextMenu;
        menu.hpopupmenu()?
    };

    let tray = TrayIconBuilder::with_id(WINDOWS_TRAY_ID)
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
        .on_tray_icon_event(|_tray, _event| {
            #[cfg(target_os = "linux")]
            if matches!(_event, TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }) {
                show_windows_main_window(_tray.app_handle());
            }
        })
        .build(app)?;

    #[cfg(target_os = "windows")]
    windows_tray_fallback::install(&tray, app.handle().clone(), hpopupmenu);
    #[cfg(not(target_os = "windows"))]
    let _ = tray;

    let _ = app.manage(WindowsTrayState {
        _menu: menu,
        open_main_window: open, status_item: status, toggle_core_item: toggle,
        restart_core_item: restart, quit_item: quit, locale: Mutex::new(locale), busy: AtomicBool::new(false),
    });
    Ok(())
}
