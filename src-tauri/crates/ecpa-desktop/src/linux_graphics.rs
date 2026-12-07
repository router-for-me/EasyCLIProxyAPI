//! Linux graphics compatibility defaults applied before GTK/WebKit initialization.

use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::{env, path::Path};

/// Keep Linux's main window opaque to avoid WebKitGTK transparent partial-repaint regressions (#491).
pub(super) fn configure_main_window(config: &mut tauri::utils::config::Config) {
    if let Some(window) = config.app.windows.iter_mut().find(|w| w.label == "main") {
        window.transparent = false;
    }
}

fn defaults(get: impl Fn(&str) -> Option<OsString>, nvidia_driver: bool) -> Vec<(&'static str, &'static str)> {
    let mut values = Vec::new();
    if get("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        values.push(("WEBKIT_DISABLE_DMABUF_RENDERER", "1"));
    }
    let wayland = get("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if get("GDK_BACKEND").is_none() && get("DISPLAY").is_some_and(|v| !v.is_empty()) && !(wayland && nvidia_driver) {
        values.push(("GDK_BACKEND", "x11,wayland"));
    }
    values
}

/// # Safety
/// Must run on the main thread before any other threads or GUI libraries start.
#[cfg(target_os = "linux")]
pub(super) unsafe fn configure() {
    let nvidia = Path::new("/proc/driver/nvidia/version").exists() || Path::new("/sys/module/nvidia_drm").exists();
    for (key, value) in defaults(|k| env::var_os(k), nvidia) {
        // SAFETY: caller guarantees single-threaded startup.
        unsafe { env::set_var(key, value) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_with(env_vars: &[(&str, &str)], nvidia: bool) -> Vec<(&'static str, &'static str)> {
        defaults(|key| env_vars.iter().find(|(n, _)| *n == key).map(|(_, v)| OsString::from(v)), nvidia)
    }

    #[test]
    fn main_window_is_opaque_without_changing_other_window_settings() {
        let mut config: tauri::utils::config::Config = serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
        let mut other = config.app.windows[0].clone();
        other.label = "other".into();
        other.transparent = true;
        config.app.windows.insert(0, other);
        let mut expected = serde_json::to_value(&config).unwrap();
        expected["app"]["windows"][1]["transparent"] = serde_json::json!(false);
        configure_main_window(&mut config);
        assert_eq!(serde_json::to_value(&config).unwrap(), expected);
    }

    #[test]
    fn missing_main_window_is_left_unchanged() {
        let mut config = tauri::utils::config::Config::default();
        config.app.windows.clear();
        configure_main_window(&mut config);
        assert!(config.app.windows.is_empty());
    }

    #[test]
    fn x11_and_xwayland_sessions_get_both_workarounds_without_arguments() {
        for env in [vec![("DISPLAY", ":0")], vec![("DISPLAY", ":1"), ("WAYLAND_DISPLAY", "wayland-0")]] {
            assert_eq!(settings_with(&env, false), vec![("WEBKIT_DISABLE_DMABUF_RENDERER", "1"), ("GDK_BACKEND", "x11,wayland")]);
        }
    }

    #[test]
    fn nvidia_wayland_sessions_keep_the_native_wayland_backend() {
        assert_eq!(settings_with(&[("DISPLAY", ":1"), ("WAYLAND_DISPLAY", "wayland-0")], true), vec![("WEBKIT_DISABLE_DMABUF_RENDERER", "1")]);
    }

    #[test]
    fn nvidia_x11_sessions_still_prefer_x11() {
        for env in [vec![("DISPLAY", ":0")], vec![("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "")]] {
            assert_eq!(settings_with(&env, true), vec![("WEBKIT_DISABLE_DMABUF_RENDERER", "1"), ("GDK_BACKEND", "x11,wayland")]);
        }
    }

    #[test]
    fn pure_wayland_and_headless_sessions_do_not_force_x11() {
        for env in [vec![], vec![("WAYLAND_DISPLAY", "wayland-0")], vec![("DISPLAY", ""), ("WAYLAND_DISPLAY", "wayland-0")]] {
            assert_eq!(settings_with(&env, false), vec![("WEBKIT_DISABLE_DMABUF_RENDERER", "1")]);
        }
    }

    #[test]
    fn explicit_backend_does_not_disable_the_independent_webkit_fix() {
        assert_eq!(settings_with(&[("DISPLAY", ":0"), ("GDK_BACKEND", "wayland")], false), vec![("WEBKIT_DISABLE_DMABUF_RENDERER", "1")]);
    }

    #[test]
    fn explicit_renderer_does_not_disable_the_independent_backend_fix() {
        assert_eq!(settings_with(&[("DISPLAY", ":0"), ("WEBKIT_DISABLE_DMABUF_RENDERER", "0")], false), vec![("GDK_BACKEND", "x11,wayland")]);
    }

    #[test]
    fn explicit_overrides_and_inherited_defaults_are_preserved() {
        for nvidia in [false, true] {
            for (backend, renderer) in [("wayland", "0"), ("x11,wayland", "1"), ("", "")] {
                assert!(settings_with(&[("DISPLAY", ":0"), ("GDK_BACKEND", backend), ("WEBKIT_DISABLE_DMABUF_RENDERER", renderer)], nvidia).is_empty());
            }
        }
    }
}
