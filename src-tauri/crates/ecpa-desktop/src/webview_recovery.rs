use std::time::Duration;

#[derive(Default)]
struct Decision {
    generation: u64,
    dead: bool,
    queued: bool,
    stopped: bool,
    bounds_dirty: bool,
    plugin_exit_pid: Option<u32>,
    attempts: Vec<Duration>,
}

impl Decision {
    fn queue(&mut self, force_bounds: bool) -> bool {
        if self.stopped { return false; }
        self.bounds_dirty |= force_bounds;
        if self.queued { return false; }
        self.queued = true;
        true
    }

    fn exited(&mut self, generation: u64, pid: u32) -> bool {
        if self.stopped || self.dead || generation != self.generation { return false; }
        self.dead = true;
        self.bounds_dirty = true;
        self.plugin_exit_pid = Some(pid);
        true
    }

    fn begin(&mut self, now: Duration) -> bool {
        if self.stopped || !self.dead { return false; }
        self.attempts.retain(|t| now.saturating_sub(*t) < Duration::from_secs(60));
        if self.attempts.len() >= 3 || self.attempts.last().is_some_and(|t| now.saturating_sub(*t) < Duration::from_secs(5)) {
            return false;
        }
        self.attempts.push(now);
        self.generation += 1;
        true
    }

    fn can_resize(&self) -> bool { !self.dead && !self.stopped }
}

fn main_bounds(size: tauri::PhysicalSize<u32>) -> tauri::Rect {
    tauri::Rect { position: tauri::PhysicalPosition::new(0, 0).into(), size: size.into() }
}

fn bounds_match(actual: Option<tauri::Rect>, target: tauri::Rect) -> bool {
    actual.is_some_and(|r| r.position == target.position && r.size == target.size)
}

fn client_size(width: i32, height: i32, minimized: bool) -> Option<tauri::PhysicalSize<u32>> {
    (width > 0 && height > 0 && !minimized).then(|| tauri::PhysicalSize::new(width as u32, height as u32))
}

#[cfg(windows)]
fn is_minimized_resize_message(message: u32, wparam: usize) -> bool {
    is_minimized_resize_codes(
        message, wparam,
        windows_sys::Win32::UI::WindowsAndMessaging::WM_SIZE,
        windows_sys::Win32::UI::WindowsAndMessaging::SIZE_MINIMIZED,
    )
}

fn is_minimized_resize_codes(message: u32, wparam: usize, size: u32, minimized: u32) -> bool {
    message == size && wparam == minimized as usize
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{io, panic::{catch_unwind, AssertUnwindSafe}, sync::Mutex, time::Instant};
    use tauri::Manager;
    use webview2_com::{BrowserProcessExitedEventHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2Environment5};
    use windows::core::Interface;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION},
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                DestroyWindow, GetClientRect, GetParent, IsWindow, SetWindowPos, HWND_BOTTOM,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WM_DISPLAYCHANGE, WM_DPICHANGED,
                WM_EXITSIZEMOVE, WM_NCDESTROY, WM_SETTINGCHANGE, WM_WTSSESSION_CHANGE,
            },
        },
    };

    const ID: usize = 0x557;

    macro_rules! diagnostic { ($($arg:tt)*) => { write_diagnostic(format_args!($($arg)*)) }; }

    fn write_diagnostic(message: std::fmt::Arguments<'_>) {
        eprintln!("{message}");
        let wide: Vec<u16> = format!("[WebView recovery] {message}\n\0").encode_utf16().collect();
        unsafe { windows_sys::Win32::System::Diagnostics::Debug::OutputDebugStringW(wide.as_ptr()); }
    }

    #[derive(Default)]
    struct Inner {
        decision: Decision,
        token: Option<i64>,
        initial_host: Option<usize>,
    }

    struct State {
        inner: Mutex<Inner>,
        started: Instant,
    }

    impl State {
        fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
            self.inner.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    pub(crate) fn install(window: &tauri::WebviewWindow) -> io::Result<()> {
        let app = window.app_handle();
        // Use one physical client rectangle for both axes, even while the parent
        // and child report different scale factors during a display transition.
        window.as_ref().set_auto_resize(false).map_err(io::Error::other)?;
        app.manage(State { inner: Mutex::new(Inner::default()), started: Instant::now() });
        let hwnd = window.hwnd().map_err(io::Error::other)?.0 as HWND;
        let data = Box::into_raw(Box::new(app.clone()));
        unsafe {
            if SetWindowSubclass(hwnd, Some(events), ID, data as usize) == 0 {
                drop(Box::from_raw(data));
                return Err(io::Error::other("Failed to install main WebView session observer"));
            }
            if WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) == 0 {
                diagnostic!("Main WebView session registration failed: {}", io::Error::last_os_error());
            }
        }
        observe(app);
        resize(&window.as_ref().window(), true);
        Ok(())
    }

    unsafe extern "system" fn events(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, data: usize) -> LRESULT {
        let handled = catch_unwind(AssertUnwindSafe(|| -> Option<LRESULT> {
            let app = &*(data as *const tauri::AppHandle);
            if msg == WM_NCDESTROY {
                stop(app);
                WTSUnRegisterSessionNotification(hwnd);
                RemoveWindowSubclass(hwnd, Some(events), ID);
                drop(Box::from_raw(data as *mut tauri::AppHandle));
            } else if is_minimized_resize_message(msg, wp) {
                crate::window_activity::sync(app);
                return Some(0);
            } else if matches!(msg, WM_EXITSIZEMOVE | WM_WTSSESSION_CHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE) {
                request_bounds_refresh(app);
            }
            None
        })).ok().flatten();
        handled.unwrap_or_else(|| DefSubclassProc(hwnd, msg, wp, lp))
    }

    pub(crate) fn stop(app: &tauri::AppHandle) {
        if let Some(state) = app.try_state::<State>() { state.lock().decision.stopped = true; }
    }

    fn observe(app: &tauri::AppHandle) {
        let Some(view) = app.get_webview("main") else { return; };
        let generation = app.state::<State>().lock().decision.generation;
        let handle = app.clone();
        if let Err(error) = view.with_webview(move |native| {
            let result = (|| -> windows::core::Result<()> {
                let env = native.environment().cast::<ICoreWebView2Environment5>()?;
                let mut pid = 0;
                unsafe { native.controller().CoreWebView2()?.BrowserProcessId(&mut pid)?; }
                if generation == 0 {
                    let mut host = windows::Win32::Foundation::HWND::default();
                    unsafe { native.controller().ParentWindow(&mut host)?; }
                    handle.state::<State>().lock().initial_host = Some(host.0 as usize);
                }
                let cb_app = handle.clone();
                let cb = BrowserProcessExitedEventHandler::create(Box::new(move |_, args| {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        let Some(args) = args else { return; };
                        let mut exited_pid = 0;
                        if unsafe { args.BrowserProcessId(&mut exited_pid) }.is_err() || exited_pid != pid { return; }
                        let accepted = cb_app.state::<State>().lock().decision.exited(generation, pid);
                        if accepted {
                            let mut kind = Default::default();
                            let exit_kind = unsafe { args.BrowserProcessExitKind(&mut kind) }.map(|_| kind);
                            diagnostic!("Main WebView browser exited: pid={pid}, generation={generation}, kind={exit_kind:?}; scheduling controller replacement");
                            request_bounds_refresh(&cb_app);
                        }
                    }));
                    Ok(())
                }));
                let mut token = 0;
                unsafe { env.add_BrowserProcessExited(&cb, &mut token)?; }
                handle.state::<State>().lock().token = Some(token);
                Ok(())
            })();
            if let Err(error) = result { diagnostic!("Main WebView browser-exit observer installation failed (generation={generation}): {error}"); }
        }) { diagnostic!("Main WebView observer dispatch failed: {error}"); }
    }

    fn current_client_size(window: &tauri::Window) -> Result<Option<tauri::PhysicalSize<u32>>, Box<dyn std::error::Error>> {
        let mut rect = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if unsafe { GetClientRect(window.hwnd()?.0 as HWND, &mut rect) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(client_size(rect.right - rect.left, rect.bottom - rect.top, window.is_minimized()?))
    }

    fn resize_main_view(window: &tauri::Window) -> Result<(), Box<dyn std::error::Error>> {
        let Some(size) = current_client_size(window)? else { return Ok(()); };
        let view = window.get_webview("main").ok_or("Main WebView unavailable")?;
        view.set_bounds(main_bounds(size))?;
        Ok(())
    }

    pub(crate) fn resize(window: &tauri::Window, force_refresh: bool) {
        let app = window.app_handle();
        let Some(state) = app.try_state::<State>() else { return; };
        // A resize can arrive during controller replacement. Release the lock
        // before any window or controller call.
        let can_resize = state.lock().decision.can_resize();
        if can_resize {
            if let Err(error) = resize_main_view(window) {
                diagnostic!("Main WebView resize failed: {error}");
                return request_bounds_refresh(app);
            }
        }
        request_inner(app, force_refresh);
    }

    pub(crate) fn request(app: &tauri::AppHandle) { request_inner(app, false); }
    fn request_bounds_refresh(app: &tauri::AppHandle) { request_inner(app, true); }

    fn request_inner(app: &tauri::AppHandle, dirty: bool) {
        let Some(state) = app.try_state::<State>() else { return; };
        if !state.lock().decision.queue(dirty) { return; }
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let app = handle.clone();
            if let Err(error) = handle.run_on_main_thread(move || refresh(&app)) {
                handle.state::<State>().lock().decision.queued = false;
                diagnostic!("Main WebView recovery dispatch failed: {error}");
            }
        });
    }

    fn refresh(app: &tauri::AppHandle) {
        let state = app.state::<State>();
        let (stopped, exited_pid) = {
            let mut inner = state.lock();
            inner.decision.queued = false;
            (inner.decision.stopped, inner.decision.plugin_exit_pid)
        };
        if stopped { return; }
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            if let Some(pid) = exited_pid {
                if !crate::plugin_webview::recover_main_frontend(app, pid)? {
                    request(app);
                    return Ok(());
                }
                state.lock().decision.plugin_exit_pid = None;
            }
            let window = app.get_window("main").ok_or("Main native window unavailable")?;
            let Some(size) = current_client_size(&window)? else { return Ok(()); };
            let (replace, dead_rate_limited, token, initial_host, generation) = {
                let mut inner = state.lock();
                let replace = inner.decision.begin(state.started.elapsed());
                let dead_rate_limited = !replace && inner.decision.dead;
                let token = if replace { inner.token.take() } else { None };
                let initial_host = if replace { inner.initial_host } else { None };
                (replace, dead_rate_limited, token, initial_host, inner.decision.generation)
            };
            if replace {
                if let Some(view) = app.get_webview("main") {
                    if let Some(token) = token {
                        view.with_webview(move |native| {
                            if let Err(error) = native.environment().cast::<ICoreWebView2Environment5>()
                                .and_then(|env| unsafe { env.remove_BrowserProcessExited(token) })
                            {
                                diagnostic!("Main WebView observer removal failed: {error}");
                            }
                        })?;
                    }
                    if state.lock().decision.stopped { return Ok(()); }
                    view.close()?;
                }
                if let Some(host) = initial_host {
                    let (host, parent) = (host as HWND, window.hwnd()?.0 as HWND);
                    unsafe {
                        if IsWindow(host) != 0 {
                            if host == parent || GetParent(host) != parent {
                                return Err("Refusing to remove main WebView host with unexpected parent".into());
                            }
                            if DestroyWindow(host) == 0 { return Err(io::Error::last_os_error().into()); }
                        }
                    }
                    state.lock().initial_host = None;
                }
                if state.lock().decision.stopped { return Ok(()); }
                let config = app.config().app.windows.iter().find(|c| c.label == "main")
                    .ok_or("Main WebView configuration unavailable")?;
                let view = window.add_child(
                    tauri::webview::WebviewBuilder::from_config(config).focused(false),
                    tauri::PhysicalPosition::new(0, 0), size,
                )?;
                let stopped_now = {
                    let mut inner = state.lock();
                    inner.decision.dead = false;
                    inner.decision.stopped
                };
                if stopped_now { return Ok(()); }
                observe(app);
                if !window.is_visible()? { view.hide()?; }
                diagnostic!("Main WebView replaced: generation={generation}, client={}x{}", size.width, size.height);
            } else if dead_rate_limited {
                diagnostic!("Main WebView recovery rate-limited; retry via restore/session change after cooldown (maximum 3 attempts/minute)");
                return Ok(());
            }
            if let Some(view) = app.get_webview("main") {
                // Creation can pump resize or minimize messages. Restore stacking
                // even if sizing the new controller must wait for the next restore.
                let current = if replace { current_client_size(&window)? } else { Some(size) };
                if let Some(size) = current {
                    let target = main_bounds(size);
                    let dirty = std::mem::take(&mut state.lock().decision.bounds_dirty);
                    if !replace && !dirty && bounds_match(view.bounds().ok(), target) { return Ok(()); }
                    view.set_bounds(target)?;
                }
                view.with_webview(move |native| {
                    let result = (|| -> windows::core::Result<()> {
                        let controller = native.controller();
                        unsafe {
                            controller.NotifyParentWindowPositionChanged()?;
                            if replace {
                                let mut host = windows::Win32::Foundation::HWND::default();
                                controller.ParentWindow(&mut host)?;
                                if SetWindowPos(host.0 as HWND, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE) == 0 {
                                    diagnostic!("Main WebView stacking refresh failed: {}", io::Error::last_os_error());
                                }
                            }
                        }
                        Ok(())
                    })();
                    if let Err(error) = result { diagnostic!("Main WebView monitor notification failed: {error}"); }
                })?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            state.lock().decision.bounds_dirty = true;
            diagnostic!("Main WebView recovery/bounds refresh failed: {error}; restore window to retry (rate limited)");
        }
    }
}

#[cfg(windows)]
pub(crate) use native::{install, request, resize, stop};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_requires_teardown_and_rejects_stale_callbacks() {
        let mut s = Decision::default();
        assert!(!s.begin(Duration::ZERO));
        assert!(s.exited(0, 42) && !s.exited(0, 99) && s.plugin_exit_pid == Some(42));
        assert!(s.begin(Duration::ZERO));
        s.dead = false;
        s.plugin_exit_pid = None;
        assert!(!s.exited(0, 42) && s.plugin_exit_pid.is_none() && !s.begin(Duration::from_secs(10)));
    }

    #[test]
    fn recovery_coalesces_requests_and_shutdown_blocks_queued_work() {
        let mut s = Decision::default();
        assert!(s.queue(false) && !s.queue(false));
        s.exited(0, 42);
        s.stopped = true;
        s.plugin_exit_pid = None;
        assert!(!s.exited(s.generation, 99) && s.plugin_exit_pid.is_none());
        s.queued = false;
        assert!(!s.queue(false) && !s.begin(Duration::ZERO));
    }

    #[test]
    fn geometry_uses_current_physical_client_without_stale_rdp_scaling() {
        assert_eq!(client_size(2400, 1290, false), Some(tauri::PhysicalSize::new(2400, 1290)));
        assert_eq!(client_size(1920, 1032, false), Some(tauri::PhysicalSize::new(1920, 1032)));
        assert_eq!(client_size(0, 1032, false), None);
        assert_eq!(client_size(1920, -1, false), None);
        assert_eq!(client_size(1920, 1032, true), None);
    }

    #[test]
    fn iconic_minimized_client_rect_is_rejected() {
        assert_eq!(client_size(175, 19, true), None);
        assert_eq!(client_size(175, 19, false), Some(tauri::PhysicalSize::new(175, 19)));
    }

    #[test]
    fn minimized_resize_is_handled_without_forwarding() {
        const WM_SIZE: u32 = 0x0005;
        const WM_DPICHANGED: u32 = 0x02E0;
        assert!(is_minimized_resize_codes(WM_SIZE, 1, WM_SIZE, 1));
        assert!(!is_minimized_resize_codes(WM_SIZE, 0, WM_SIZE, 1));
        assert!(!is_minimized_resize_codes(WM_DPICHANGED, 0, WM_SIZE, 1));
    }

    #[test]
    fn minimized_resize_filter_matches_only_size_minimized_messages() {
        const WM_SIZE: u32 = 0x0005;
        const WM_DPICHANGED: u32 = 0x02E0;
        let matches = |msg, wp| is_minimized_resize_codes(msg, wp, WM_SIZE, 1);
        assert!(matches(WM_SIZE, 1) && !matches(WM_SIZE, 0) && !matches(WM_SIZE, 2) && !matches(WM_DPICHANGED, 1));
    }

    #[test]
    fn recovery_limits_retries_and_respects_shutdown() {
        let mut s = Decision::default();
        s.exited(0, 42);
        assert!(s.begin(Duration::ZERO) && !s.begin(Duration::from_secs(1)));
        for secs in [5, 10] { assert!(s.begin(Duration::from_secs(secs))); }
        assert!(!s.begin(Duration::from_secs(11)) && !s.begin(Duration::from_secs(59)) && s.begin(Duration::from_secs(60)));
        s.stopped = true;
        assert!(!s.exited(s.generation, 42) && !s.begin(Duration::from_secs(120)));
    }

    #[test]
    fn width_only_drag_keeps_physical_pixels_across_mixed_display_scales() {
        for width in [1449, 1407, 1408, 1449] {
            let size = client_size(width, 865, false).unwrap();
            let rect = main_bounds(size);
            assert_eq!(rect.position, tauri::Position::Physical(tauri::PhysicalPosition::new(0, 0)));
            for scale in [1.0, 1.25, 1.5] {
                assert_eq!(rect.size.to_physical::<u32>(scale), size);
            }
        }
    }

    #[test]
    fn settled_resize_checks_the_actual_host_even_after_returning_to_the_original_size() {
        let target = main_bounds(tauri::PhysicalSize::new(1407, 865));
        assert!(bounds_match(Some(target), target));
        assert!(!bounds_match(Some(main_bounds(tauri::PhysicalSize::new(1449, 865))), target));
        assert!(!bounds_match(Some(main_bounds(tauri::PhysicalSize::new(1759, 1081))), target));
        let offset = tauri::Rect { position: tauri::PhysicalPosition::new(1, 0).into(), ..target };
        assert!(!bounds_match(Some(offset), target));
        assert!(!bounds_match(None, target));
    }

    #[test]
    fn drag_end_forces_a_sync_even_when_a_resize_check_is_already_pending() {
        let mut s = Decision::default();
        assert!(s.queue(false) && !s.bounds_dirty);
        assert!(!s.queue(true) && s.bounds_dirty);
        assert!(!s.queue(false) && s.bounds_dirty);
    }

    #[test]
    fn live_resize_runs_while_a_refresh_is_queued_but_skips_dead_or_stopped_views() {
        let mut s = Decision::default();
        assert!(s.queue(false) && s.can_resize());
        assert!(s.exited(0, 42) && !s.can_resize());
        assert!(s.begin(Duration::ZERO) && !s.can_resize());
        s.dead = false;
        assert!(s.can_resize());
        s.stopped = true;
        assert!(!s.can_resize());
    }
}
