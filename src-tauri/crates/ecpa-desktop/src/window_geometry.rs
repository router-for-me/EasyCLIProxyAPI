use crate::tray::*;
use ecpa_core::{
    normalized_saved_window_size, GuiConfigFile, GuiConfigState, SavedWindowSize,
    MIN_MAIN_WINDOW_HEIGHT, MIN_MAIN_WINDOW_WIDTH,
};
use std::sync::{atomic::AtomicBool, Mutex};
use tauri::{LogicalSize, Manager};

struct WindowGeometry {
    size: Option<SavedWindowSize>,
    position: Option<tauri::PhysicalPosition<i32>>,
}

pub(crate) struct MainWindowState {
    geom: Mutex<WindowGeometry>,
    pub(crate) position_tracking: AtomicBool,
}

impl MainWindowState {
    pub(crate) fn new(size: Option<SavedWindowSize>, position: Option<tauri::PhysicalPosition<i32>>) -> Self {
        Self { geom: Mutex::new(WindowGeometry { size, position }), position_tracking: AtomicBool::new(false) }
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, WindowGeometry>, String> {
        self.geom.lock().map_err(|_| "Main window geometry status lock is poisoned".into())
    }
    pub(crate) fn position(&self) -> Result<Option<tauri::PhysicalPosition<i32>>, String> { Ok(self.lock()?.position) }
    pub(crate) fn replace_position(&self, pos: tauri::PhysicalPosition<i32>) -> Result<(), String> {
        self.lock()?.position = Some(pos);
        Ok(())
    }
    pub(crate) fn snapshot(&self) -> Result<Option<SavedWindowSize>, String> { Ok(self.lock()?.size) }
    pub(crate) fn replace(&self, size: SavedWindowSize) -> Result<(), String> {
        self.lock()?.size = Some(size);
        Ok(())
    }
}

pub(crate) fn configured_window_position(config: &GuiConfigFile) -> Option<tauri::PhysicalPosition<i32>> {
    config.window_x.zip(config.window_y).map(|(x, y)| tauri::PhysicalPosition::new(x, y))
}

pub(crate) fn fit_window_position_to_work_area(
    position: tauri::PhysicalPosition<i32>,
    size: tauri::PhysicalSize<u32>,
    work_area: &tauri::PhysicalRect<i32, u32>,
) -> tauri::PhysicalPosition<i32> {
    let clamp = |coord: i32, origin: i32, avail: u32, len: u32| {
        let min = i64::from(origin);
        let max = (min + i64::from(avail) - i64::from(len)).max(min);
        i64::from(coord).clamp(min, max) as i32
    };
    tauri::PhysicalPosition::new(
        clamp(position.x, work_area.position.x, work_area.size.width, size.width),
        clamp(position.y, work_area.position.y, work_area.size.height, size.height),
    )
}

pub(crate) fn restore_window_position_for_monitor(
    saved_position: tauri::PhysicalPosition<i32>,
    window_size: tauri::PhysicalSize<u32>,
    work_area: &tauri::PhysicalRect<i32, u32>,
    _scale_factor: f64,
) -> (tauri::PhysicalPosition<i32>, tauri::Position) {
    let fitted = fit_window_position_to_work_area(saved_position, window_size, work_area);
    #[cfg(target_os = "macos")]
    let target = if _scale_factor.is_finite() && _scale_factor > 0.0 {
        tauri::Position::Logical(tauri::LogicalPosition::new(
            f64::from(fitted.x) / _scale_factor, f64::from(fitted.y) / _scale_factor,
        ))
    } else {
        tauri::Position::Physical(fitted)
    };
    #[cfg(not(target_os = "macos"))]
    let target = tauri::Position::Physical(fitted);
    (fitted, target)
}

fn window_outer_size_for_monitor<R: tauri::Runtime>(
    window: &tauri::Window<R>,
    _monitor: &tauri::Monitor,
    _expected_logical_size: Option<SavedWindowSize>,
) -> tauri::PhysicalSize<u32> {
    #[cfg(target_os = "macos")]
    {
        let target_scale = _monitor.scale_factor();
        if let (Ok(outer), Ok(win_scale)) = (window.outer_size(), window.scale_factor()) {
            if win_scale.is_finite() && win_scale > 0.0 && target_scale.is_finite() && target_scale > 0.0 {
                return tauri::PhysicalSize::new(
                    ((f64::from(outer.width) / win_scale) * target_scale).round() as u32,
                    ((f64::from(outer.height) / win_scale) * target_scale).round() as u32,
                );
            }
        }
        return _expected_logical_size
            .map(|s| tauri::PhysicalSize::new((f64::from(s.width) * target_scale).round() as u32, (f64::from(s.height) * target_scale).round() as u32))
            .unwrap_or_else(|| window.outer_size().unwrap_or_default());
    }
    #[cfg(not(target_os = "macos"))]
    window.outer_size().unwrap_or_default()
}

pub(crate) fn sync_main_webview_bounds(app: &tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if let (Some(window), Some(webview)) = (main_window(app), app.get_webview("main")) {
        let inner_size = window.inner_size().map_err(|e| format!("Failed to read main window inner size: {e}"))?;
        let scale = window.scale_factor().map_err(|e| format!("Failed to read main window scale factor: {e}"))?;
        if scale.is_finite() && scale > 0.0 {
            let logical = inner_size.to_logical::<f64>(scale);
            let bounds = tauri::Rect {
                position: tauri::LogicalPosition::new(0.0, 0.0).into(),
                size: tauri::LogicalSize::new(logical.width, logical.height).into(),
            };
            webview.set_bounds(bounds).map_err(|e| format!("Failed to update main webview bounds: {e}"))?;
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    Ok(())
}

pub(crate) fn logical_window_size_from_physical(
    physical_size: &tauri::PhysicalSize<u32>,
    scale_factor: f64,
) -> Option<SavedWindowSize> {
    if !scale_factor.is_finite() || scale_factor <= 0.0 { return None; }
    let w = (f64::from(physical_size.width) / scale_factor).round() as u32;
    let h = (f64::from(physical_size.height) / scale_factor).round() as u32;
    (w >= MIN_MAIN_WINDOW_WIDTH && h >= MIN_MAIN_WINDOW_HEIGHT).then(|| normalized_saved_window_size(w, h))
}

fn fit_window_size_to_monitor<R: tauri::Runtime>(
    window: &tauri::Window<R>,
    saved_size: SavedWindowSize,
    monitor: Option<&tauri::Monitor>,
) -> SavedWindowSize {
    let Some(monitor) = monitor else { return saved_size; };
    let scale = monitor.scale_factor();
    if !scale.is_finite() || scale <= 0.0 { return saved_size; }
    let (fw, fh) = window.outer_size().ok().zip(window.inner_size().ok())
        .map(|(o, i)| (o.width.saturating_sub(i.width), o.height.saturating_sub(i.height)))
        .unwrap_or_default();
    let wa = monitor.work_area();
    let max_w = (f64::from(wa.size.width.saturating_sub(fw)) / scale).floor() as u32;
    let max_h = (f64::from(wa.size.height.saturating_sub(fh)) / scale).floor() as u32;
    SavedWindowSize {
        width: saved_size.width.min(max_w.max(MIN_MAIN_WINDOW_WIDTH)),
        height: saved_size.height.min(max_h.max(MIN_MAIN_WINDOW_HEIGHT)),
    }
}

pub(crate) fn restore_main_window_geometry(app: &tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<MainWindowState>();
    let (saved_size, saved_pos) = { let g = state.lock()?; (g.size, g.position) };
    let window = main_window(app).ok_or("Main window does not exist; cannot restore window geometry")?;
    let monitor = saved_pos
        .and_then(|p| window.monitor_from_point(f64::from(p.x), f64::from(p.y)).ok().flatten())
        .or_else(|| if saved_pos.is_some() { window.primary_monitor().ok().flatten() } else { window.current_monitor().ok().flatten() })
        .or_else(|| window.primary_monitor().ok().flatten());

    let restored_size = saved_size.map(|s| fit_window_size_to_monitor(&window, s, monitor.as_ref()));
    if let Some(size) = restored_size { state.replace(size)?; }

    let apply_pos = || -> Result<(), String> {
        if let (Some(pos), Some(mon)) = (saved_pos, monitor.as_ref()) {
            let outer = window_outer_size_for_monitor(&window, mon, restored_size);
            let (fitted, target) = restore_window_position_for_monitor(pos, outer, mon.work_area(), mon.scale_factor());
            window.set_position(target).map_err(|e| format!("Failed to restore main window position: {e}"))?;
            state.replace_position(fitted)?;
        }
        Ok(())
    };
    apply_pos()?;
    if let Some(size) = restored_size {
        window.set_size(LogicalSize::new(f64::from(size.width), f64::from(size.height)))
            .map_err(|e| format!("Failed to restore main window size: {e}"))?;
        apply_pos()?;
    }
    if let Ok(pos) = window.outer_position() { state.replace_position(pos)?; }
    sync_main_webview_bounds(app)
}

pub(crate) fn persist_main_window_geometry(app: &tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<MainWindowState>();
    let window = main_window(app);
    let position = match window.as_ref() {
        Some(w) if !w.is_minimized().unwrap_or(true) && !w.is_maximized().unwrap_or(true) => {
            match w.outer_position() {
                Ok(pos) => Some(pos),
                Err(_) => state.position()?,
            }
        }
        _ => state.position()?,
    };
    let saved_size = match state.snapshot()? {
        Some(size) => size,
        None => {
            let w = window.ok_or("Main window does not exist; cannot save window size")?;
            let phys = w.inner_size().map_err(|e| format!("Failed to read main window size: {e}"))?;
            let scale = w.scale_factor().map_err(|e| format!("Failed to read main window scale factor: {e}"))?;
            logical_window_size_from_physical(&phys, scale).ok_or("Invalid main window size; save skipped")?
        }
    };
    app.state::<ecpa_core::AppHandle>().state::<GuiConfigState>()
        .set_window_geometry(saved_size, position.map(|p| (p.x, p.y)))
        .map(|_| ())
}

pub(crate) fn configure_initial_main_window(app_handle: &tauri::AppHandle, start_hidden: bool) -> Result<(), String> {
    let window = main_window(app_handle).ok_or("Main window does not exist")?;
    #[cfg(target_os = "macos")]
    set_macos_dock_visible(app_handle, !start_hidden);
    #[cfg(target_os = "linux")]
    let start_hidden = if start_hidden && !linux_tray_available_blocking(app_handle) {
        eprintln!("System tray is unavailable; showing the main window instead of starting hidden");
        false
    } else {
        start_hidden
    };
    if start_hidden {
        return crate::window_activity::hide(&window)
            .map_err(|e| format!("Failed to hide main window during silent startup: {e}"));
    }
    reveal_main_window(app_handle, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_window_position_preserves_negative_monitor_coordinates_and_uses_work_area() {
        let wa = tauri::PhysicalRect { position: tauri::PhysicalPosition::new(-2560, -200), size: tauri::PhysicalSize::new(2560, 1400) };
        let sz = tauri::PhysicalSize::new(1600, 1000);
        for (saved, expected) in [((-2400, -100), (-2400, -100)), ((-500, 800), (-1600, 200)), ((-3000, -400), (-2560, -200))] {
            assert_eq!(fit_window_position_to_work_area(tauri::PhysicalPosition::new(saved.0, saved.1), sz, &wa), tauri::PhysicalPosition::new(expected.0, expected.1));
        }
    }

    #[test]
    fn saved_window_position_recovers_from_disconnected_displays_and_oversized_windows() {
        let wa = tauri::PhysicalRect { position: tauri::PhysicalPosition::new(0, 40), size: tauri::PhysicalSize::new(1920, 1040) };
        assert_eq!(fit_window_position_to_work_area(tauri::PhysicalPosition::new(4000, 3000), tauri::PhysicalSize::new(1280, 800), &wa), tauri::PhysicalPosition::new(640, 280));
        assert_eq!(fit_window_position_to_work_area(tauri::PhysicalPosition::new(i32::MIN, i32::MAX), tauri::PhysicalSize::new(u32::MAX, u32::MAX), &wa), wa.position);
    }

    #[test]
    fn restore_window_position_uses_target_display_scale_factor_on_mixed_dpi_displays() {
        let wa = tauri::PhysicalRect { position: tauri::PhysicalPosition::new(1512, -458), size: tauri::PhysicalSize::new(2560, 1440) };
        let (fitted, target) = restore_window_position_for_monitor(tauri::PhysicalPosition::new(1688, -330), tauri::PhysicalSize::new(2081, 1170), &wa, 1.0);
        assert_eq!(fitted, tauri::PhysicalPosition::new(1688, -330));
        #[cfg(target_os = "macos")]
        assert_eq!(target, tauri::Position::Logical(tauri::LogicalPosition::new(1688.0, -330.0)));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(target, tauri::Position::Physical(tauri::PhysicalPosition::new(1688, -330)));
    }

    #[test]
    fn physical_window_size_uses_display_scale_and_ignores_minimized_sizes() {
        let phys = tauri::PhysicalSize::new(1500, 1000);
        assert_eq!(logical_window_size_from_physical(&phys, 1.25), Some(SavedWindowSize { width: 1200, height: 800 }));
        assert!(logical_window_size_from_physical(&tauri::PhysicalSize::new(0, 0), 1.0).is_none());
        assert!(logical_window_size_from_physical(&phys, 0.0).is_none());
    }

    #[test]
    fn main_window_is_found_after_a_child_webview_is_added() {
        let app = tauri::test::mock_app();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
        window.as_ref().window().add_child(
            tauri::webview::WebviewBuilder::new("plugin", Default::default()),
            tauri::LogicalPosition::new(0.0, 0.0), tauri::LogicalSize::new(1.0, 1.0),
        ).unwrap();
        assert!(app.get_webview_window("main").is_none());
        assert_eq!(main_window(&app).unwrap().label(), "main");
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn windows_tray_presentation_tracks_core_state_and_busy_actions() {
        let mut status = ecpa_core::CoreStatus {
            installed: false, running: false, ready: false, starting: false, managed: false,
            process_id: None, current_version: None, install_dir: String::new(),
            binary_path: None, message: String::new(), recovery: None,
        };
        let missing = windows_tray_presentation(&status, false, "zh-CN");
        assert_eq!(missing.status_text, "内核状态：未安装");
        assert!(!missing.toggle_enabled && !missing.restart_enabled);
        status.installed = true;
        status.running = true;
        let running = windows_tray_presentation(&status, false, "en-US");
        assert_eq!((running.status_text.as_str(), running.toggle_text.as_str()), ("Core status: Running", "Stop Core"));
    }
}
