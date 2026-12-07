use ecpa_core::plugins::resolve_plugin_entry_url;
use ecpa_core::{management_plaintext_key, GuiConfigState};
use std::sync::Mutex;
use tauri::webview::{NewWindowResponse, WebviewBuilder};
use tauri::{AppHandle, Manager, Rect, State, Url, Webview, WebviewUrl};
use tauri_plugin_opener::OpenerExt;

const MAIN_WINDOW: &str = "main";
const PLUGIN_WEBVIEW: &str = "plugin-page";
const SUPERSEDED: &str = "Plugin page request was superseded";
const PAGE_SCRIPT: &str = include_str!("plugin_webview_script.js");

#[derive(Default)]
pub(crate) struct PluginWebviewState {
    inner: Mutex<Inner>,
    op_lock: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Inner {
    latest: u64,
    owner: Option<u64>,
    placed: Option<PlacedBounds>,
    session: Option<Session>,
    #[cfg(any(windows, test))]
    browser_pid: Option<u32>,
}

impl Inner {
    fn begin(&mut self, token: u64, placed: Option<PlacedBounds>) -> bool {
        if token <= self.latest { return false; }
        self.latest = token;
        self.owner = Some(token);
        self.placed = placed;
        true
    }
    fn place(&mut self, token: u64, placed: Option<PlacedBounds>) -> bool {
        let owned = self.owns(token);
        if owned { self.placed = placed; }
        owned
    }
    fn owns(&self, token: u64) -> bool { self.owner == Some(token) }
    fn release(&mut self, token: u64) -> bool {
        if token < self.latest { return false; }
        self.latest = token;
        self.owner = None;
        true
    }
    fn clear(&mut self) {
        self.owner = None;
        self.placed = None;
        self.session = None;
        #[cfg(any(windows, test))]
        { self.browser_pid = None; }
    }
    #[cfg(any(windows, test))]
    fn frontend_lost(&mut self, exited_pid: u32) -> bool {
        self.owner = None;
        self.placed = None;
        let dead = self.browser_pid == Some(exited_pid);
        if dead {
            self.session = None;
            self.browser_pid = None;
        }
        dead
    }
}

impl PluginWebviewState {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, String> {
        self.inner.lock().map_err(|_| "Plugin page state is unavailable".into())
    }
}

#[derive(Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Labels {
    back: String,
    reload: String,
    open_external: String,
    #[serde(rename = "move")]
    grip: String,
}

struct Session {
    origin: String,
    key: String,
    labels: Labels,
    url: String,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    viewport_height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PlacedBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Debug, PartialEq)]
enum EntryAction { Keep, Navigate, Reload }

fn place_bounds(bounds: Bounds, main: PlacedBounds) -> Result<Option<PlacedBounds>, String> {
    let vals = [bounds.x, bounds.y, bounds.width, bounds.height, bounds.viewport_height, main.x, main.y, main.width, main.height];
    if vals.iter().any(|v| !v.is_finite()) {
        return Err("Plugin page bounds must be finite numbers".into());
    }
    if bounds.width <= 0.0 || bounds.height <= 0.0 || bounds.viewport_height <= 0.0 || main.width <= 0.0 || main.height <= 0.0 {
        return Ok(None);
    }
    let scale = main.height / bounds.viewport_height;
    let left = (bounds.x.max(0.0) * scale).round().min(main.width);
    let top = (bounds.y.max(0.0) * scale).round().min(main.height);
    let right = ((bounds.x.max(0.0) + bounds.width) * scale).round().min(main.width);
    let bottom = ((bounds.y.max(0.0) + bounds.height) * scale).round().min(main.height);
    Ok((right > left && bottom > top).then_some(PlacedBounds {
        x: main.x + left, y: main.y + top, width: right - left, height: bottom - top,
    }))
}

fn main_webview_bounds(app: &AppHandle) -> Result<PlacedBounds, String> {
    let webview = app.get_webview(MAIN_WINDOW).ok_or("Main webview is unavailable")?;
    let scale = webview.window().scale_factor().map_err(|e| e.to_string())?;
    let rect = webview.bounds().map_err(|e| e.to_string())?;
    let pos = rect.position.to_physical::<i32>(scale);
    let size = rect.size.to_physical::<u32>(scale);
    Ok(PlacedBounds { x: pos.x as f64, y: pos.y as f64, width: size.width as f64, height: size.height as f64 })
}

fn url_origin(url: &str) -> Result<String, String> {
    let url = Url::parse(url).map_err(|_| "Invalid plugin page URL".to_string())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Plugin pages must use http or https".into());
    }
    Ok(url.origin().ascii_serialization())
}

fn js_string(value: &str) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "\"\"".into())
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn plugin_page_script(origin: &str, key: &str, labels: &Labels) -> String {
    format!(
        "(function(){{var O={},K={},L={{back:{},reload:{},open:{},move:{}}};{PAGE_SCRIPT}}})();",
        js_string(origin), js_string(key), js_string(&labels.back),
        js_string(&labels.reload), js_string(&labels.open_external), js_string(&labels.grip),
    )
}

fn entry_action(url_changed: bool, reload: bool, current_origin: Option<&str>, core_origin: &str) -> EntryAction {
    if url_changed { EntryAction::Navigate }
    else if !reload { EntryAction::Keep }
    else if current_origin == Some(core_origin) { EntryAction::Reload }
    else { EntryAction::Navigate }
}

fn main_window_browser_args(windows: &[tauri::utils::config::WindowConfig]) -> Option<&str> {
    windows.iter().find(|w| w.label == MAIN_WINDOW).and_then(|w| w.additional_browser_args.as_deref())
}

fn plugin_webview(app: &AppHandle) -> Option<Webview> { app.get_webview(PLUGIN_WEBVIEW) }

#[cfg(windows)]
async fn browser_pid(webview: &Webview) -> Result<u32, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    webview
        .with_webview(move |native| {
            let result = (|| -> windows::core::Result<u32> {
                let mut pid = 0;
                unsafe { native.controller().CoreWebView2()?.BrowserProcessId(&mut pid)?; }
                Ok(pid)
            })();
            let _ = tx.send(result.map_err(|e| e.to_string()));
        })
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?
}

#[cfg(windows)]
pub(crate) fn recover_main_frontend(app: &AppHandle, exited_pid: u32) -> Result<bool, String> {
    let state = app.state::<PluginWebviewState>();
    let should_close = {
        let mut inner = match state.inner.try_lock() {
            Ok(inner) => inner,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(false),
            Err(error) => return Err(error.to_string()),
        };
        inner.frontend_lost(exited_pid) || inner.session.is_none()
    };
    if let Some(webview) = plugin_webview(app) {
        if should_close { webview.close().map_err(|e| e.to_string())?; }
        else { webview.hide().map_err(|e| e.to_string())?; }
    }
    Ok(true)
}

pub(crate) async fn sync_window_activity(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<PluginWebviewState>();
    let _op = state.op_lock.lock().await;
    let placed = {
        let inner = state.lock()?;
        inner.owner.and(inner.placed)
    };
    if let Some(webview) = plugin_webview(app) {
        apply_bounds(&webview, placed)?;
    }
    Ok(())
}

fn apply_bounds(webview: &Webview, placed: Option<PlacedBounds>) -> Result<(), String> {
    let window = webview.window();
    let visible = window.is_visible().unwrap_or(false);
    match placed.filter(|_| visible) {
        Some(p) => {
            if !window.is_minimized().unwrap_or(false) {
                let rect = Rect {
                    position: tauri::PhysicalPosition::new(p.x as i32, p.y as i32).into(),
                    size: tauri::PhysicalSize::new(p.width as u32, p.height as u32).into(),
                };
                webview.set_bounds(rect).map_err(|e| e.to_string())?;
            }
            webview.show().map_err(|e| e.to_string())
        }
        None => webview.hide().map_err(|e| e.to_string()),
    }
}

fn build_webview(app: &AppHandle, url: &str, script: String, placed: Option<PlacedBounds>) -> Result<Webview, String> {
    let window = app.get_window(MAIN_WINDOW).ok_or("Main window is unavailable")?;
    let parsed = Url::parse(url).map_err(|_| "Invalid plugin page URL".to_string())?;
    let new_window_app = app.clone();
    let mut builder = WebviewBuilder::new(PLUGIN_WEBVIEW, WebviewUrl::External(parsed))
        .initialization_script(script)
        .on_new_window(move |target, _| {
            if matches!(target.scheme(), "http" | "https") {
                let _ = new_window_app.opener().open_url(target.as_str(), None::<&str>);
            }
            NewWindowResponse::Deny
        });
    if let Some(args) = main_window_browser_args(&app.config().app.windows) {
        builder = builder.additional_browser_args(args);
    }
    let init = placed.unwrap_or(PlacedBounds { x: 0.0, y: 0.0, width: 1.0, height: 1.0 });
    let webview = window
        .add_child(
            builder,
            tauri::PhysicalPosition::new(init.x as i32, init.y as i32),
            tauri::PhysicalSize::new(init.width as u32, init.height as u32),
        )
        .map_err(|e| e.to_string())?;
    apply_bounds(&webview, placed)?;
    Ok(webview)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn show_plugin_webview(
    app: AppHandle,
    core_app: State<'_, ecpa_core::AppHandle>,
    state: State<'_, PluginWebviewState>,
    plugin_id: String,
    menu_index: usize,
    bounds: Bounds,
    labels: Labels,
    reload: bool,
    token: u64,
) -> Result<String, String> {
    if !state.lock()?.begin(token, None) { return Err(SUPERSEDED.into()); }
    let placed = main_webview_bounds(&app).and_then(|main| place_bounds(bounds, main));
    if !state.lock()?.place(token, placed.clone().unwrap_or(None)) { return Err(SUPERSEDED.into()); }
    let result = match placed {
        Ok(_) => open_plugin_page(&app, core_app.state::<GuiConfigState>().inner(), &state, plugin_id, menu_index, labels, reload, token).await,
        Err(error) => Err(error),
    };
    if result.is_err() && state.lock()?.release(token) {
        if let Some(webview) = plugin_webview(&app) { let _ = webview.hide(); }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn open_plugin_page(
    app: &AppHandle,
    gui_config_state: &GuiConfigState,
    state: &PluginWebviewState,
    plugin_id: String,
    menu_index: usize,
    labels: Labels,
    reload: bool,
    token: u64,
) -> Result<String, String> {
    let config = gui_config_state.snapshot()?;
    let url = resolve_plugin_entry_url(&config, &plugin_id, menu_index).await?;
    let key = management_plaintext_key(&config)?.to_string();
    let origin = url_origin(&url)?;

    let _op = state.op_lock.lock().await;
    let existing = plugin_webview(app);
    let (placed, reuse_info) = {
        let mut inner = state.lock()?;
        if !inner.owns(token) { return Err(SUPERSEDED.into()); }
        let reusable = existing.as_ref().and_then(|wv| {
            inner.session.as_ref()
                .filter(|s| s.origin == origin && s.key == key && s.labels == labels)
                .map(|s| (wv.clone(), s.url != url))
        });
        if reusable.is_none() {
            inner.session = None;
            #[cfg(windows)]
            { inner.browser_pid = None; }
        }
        (inner.placed, reusable)
    };

    #[cfg(windows)]
    let mut new_pid: Option<u32> = None;

    match reuse_info {
        Some((webview, url_changed)) => {
            let current_origin = webview.url().ok().map(|u| u.origin().ascii_serialization());
            match entry_action(url_changed, reload, current_origin.as_deref(), &origin) {
                EntryAction::Keep => {}
                EntryAction::Reload => webview.reload().map_err(|e| e.to_string())?,
                EntryAction::Navigate => {
                    let parsed = Url::parse(&url).map_err(|_| "Invalid plugin page URL".to_string())?;
                    webview.navigate(parsed).map_err(|e| e.to_string())?;
                }
            }
            apply_bounds(&webview, placed)?;
        }
        None => {
            if let Some(webview) = existing {
                webview.close().map_err(|e| e.to_string())?;
            }
            let script = plugin_page_script(&origin, &key, &labels);
            let (app_bg, url_bg) = (app.clone(), url.clone());
            let webview = tauri::async_runtime::spawn_blocking(move || build_webview(&app_bg, &url_bg, script, placed))
                .await
                .map_err(|e| e.to_string())??;
            #[cfg(windows)]
            { new_pid = Some(browser_pid(&webview).await?); }
            #[cfg(not(windows))]
            let _ = webview;
        }
    }

    let mut inner = state.lock()?;
    if !inner.owns(token) {
        drop(inner);
        if let Some(wv) = plugin_webview(app) { let _ = wv.hide(); }
        return Err(SUPERSEDED.into());
    }
    #[cfg(windows)]
    if let Some(pid) = new_pid { inner.browser_pid = Some(pid); }
    inner.session = Some(Session { origin, key, labels, url: url.clone() });
    Ok(url)
}

#[tauri::command]
pub(crate) async fn set_plugin_webview_bounds(
    app: AppHandle,
    state: State<'_, PluginWebviewState>,
    bounds: Bounds,
    token: u64,
) -> Result<(), String> {
    let placed = place_bounds(bounds, main_webview_bounds(&app)?)?;
    let _op = state.op_lock.lock().await;
    if !state.lock()?.place(token, placed) { return Ok(()); }
    if let Some(webview) = plugin_webview(&app) { apply_bounds(&webview, placed)?; }
    Ok(())
}

#[tauri::command]
pub(crate) async fn hide_plugin_webview(
    app: AppHandle,
    state: State<'_, PluginWebviewState>,
    token: u64,
) -> Result<(), String> {
    let _op = state.op_lock.lock().await;
    if !state.lock()?.release(token) { return Ok(()); }
    if let Some(webview) = plugin_webview(&app) { webview.hide().map_err(|e| e.to_string())?; }
    Ok(())
}

#[tauri::command]
pub(crate) async fn close_plugin_webview(
    app: AppHandle,
    state: State<'_, PluginWebviewState>,
) -> Result<(), String> {
    let _op = state.op_lock.lock().await;
    state.lock()?.clear();
    if let Some(webview) = plugin_webview(&app) { webview.close().map_err(|e| e.to_string())?; }
    Ok(())
}

#[cfg(test)]
mod tests;
