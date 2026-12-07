use std::sync::Mutex;
use tauri::{Emitter, Manager};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ActivityState {
    active: Option<bool>,
    webview_visible: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActivityTransition {
    previous: ActivityState,
    active: bool,
    active_changed: bool,
    webview_visible: Option<bool>,
}

impl ActivityState {
    fn update(&mut self, visible: bool, minimized: bool) -> Option<ActivityTransition> {
        let active = visible && !minimized;
        let active_changed = self.active != Some(active);
        let webview_changed = self.webview_visible != Some(visible);
        if !active_changed && !webview_changed { return None; }
        let previous = *self;
        self.active = Some(active);
        self.webview_visible = Some(visible);
        Some(ActivityTransition {
            previous, active, active_changed, webview_visible: webview_changed.then_some(visible),
        })
    }
}

#[derive(Default)]
pub(crate) struct WindowActivity(Mutex<ActivityState>);

pub(crate) fn is_active(app: &tauri::AppHandle) -> bool {
    app.try_state::<WindowActivity>().is_some_and(|s| s.0.lock().unwrap().active == Some(true))
}

#[tauri::command]
pub(crate) async fn main_window_active(app: tauri::AppHandle) -> Result<bool, String> {
    let window = app.get_window("main").ok_or("Main window is unavailable")?;
    Ok(window.is_visible().map_err(|e| e.to_string())? && !window.is_minimized().map_err(|e| e.to_string())?)
}

pub(crate) fn sync(app: &tauri::AppHandle) {
    let handle = app.clone();
    crate::log_err("schedule window visibility update", app.run_on_main_thread(move || {
        let Some(window) = handle.get_window("main") else { return; };
        let (Ok(visible), Ok(minimized)) = (window.is_visible(), window.is_minimized()) else { return; };
        let state = handle.state::<WindowActivity>();
        let Some(tr) = state.0.lock().unwrap().update(visible, minimized) else { return; };
        if let (Some(wv_vis), Some(webview)) = (tr.webview_visible, handle.get_webview("main")) {
            let res = if wv_vis { webview.show() } else { webview.hide() };
            if let Err(err) = res {
                *state.0.lock().unwrap() = tr.previous;
                eprintln!("Failed to synchronize main webview visibility: {err}");
                return;
            }
        }
        if tr.active_changed {
            let _ = handle.emit_to("main", "main-window-activity", tr.active);
        }
        tauri::async_runtime::spawn(async move {
            crate::log_err("synchronize plugin visibility", crate::plugin_webview::sync_window_activity(&handle).await);
        });
    }));
}

pub(crate) fn hide(window: &tauri::Window) -> tauri::Result<()> {
    window.hide()?;
    sync(window.app_handle());
    Ok(())
}

pub(crate) fn show(window: &tauri::Window) -> tauri::Result<()> {
    if let Some(webview) = window.app_handle().get_webview("main") { let _ = webview.show(); }
    window.show()?;
    sync(window.app_handle());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimizing_pauses_activity_without_hiding_main_webview() {
        let mut state = ActivityState::default();
        let initial = state.update(true, false).expect("initial shown state");
        assert!(initial.active && initial.active_changed && initial.webview_visible == Some(true));
        let minimized = state.update(true, true).expect("minimized transition");
        assert!(!minimized.active && minimized.active_changed && minimized.webview_visible.is_none());
        let restored = state.update(true, false).expect("restored transition");
        assert!(restored.active && restored.active_changed && restored.webview_visible.is_none());
    }

    #[test]
    fn hiding_to_tray_toggles_webview_visibility_and_activity() {
        let mut state = ActivityState::default();
        state.update(true, false);
        let hidden = state.update(false, false).expect("hidden to tray");
        assert!(!hidden.active && hidden.active_changed && hidden.webview_visible == Some(false));
        assert_eq!(state.update(false, true), None);
        let shown = state.update(true, false).expect("shown from tray");
        assert!(shown.active && shown.active_changed && shown.webview_visible == Some(true));
    }
}
