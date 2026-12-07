#[cfg(target_os = "linux")]
static SESSION_DBUS: tokio::sync::OnceCell<zbus::Connection> = tokio::sync::OnceCell::const_new();

#[cfg(target_os = "linux")]
pub(crate) async fn session_dbus() -> Option<zbus::Connection> {
    SESSION_DBUS
        .get_or_try_init(zbus::Connection::session)
        .await
        .ok()
        .cloned()
}

#[tauri::command]
pub(crate) async fn get_linux_system_theme() -> Option<tauri::Theme> {
    #[cfg(target_os = "linux")]
    {
        let connection = session_dbus().await?;
        let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(&connection)
            .destination("org.freedesktop.portal.Desktop").ok()?
            .path("/org/freedesktop/portal/desktop").ok()?
            .interface("org.freedesktop.portal.Settings").ok()?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build().await.ok()?;
        let value: zbus::zvariant::OwnedValue =
            proxy.call("Read", &("org.freedesktop.appearance", "color-scheme")).await.ok()?;
        portal_color_scheme(unwrap_portal_u32(&zbus::zvariant::Value::from(value))?)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

#[cfg(target_os = "linux")]
fn unwrap_portal_u32(value: &zbus::zvariant::Value<'_>) -> Option<u32> {
    match value {
        zbus::zvariant::Value::U32(n) => Some(*n),
        zbus::zvariant::Value::Value(inner) => unwrap_portal_u32(inner),
        _ => None,
    }
}

#[cfg(any(target_os = "linux", test))]
fn portal_color_scheme(value: u32) -> Option<tauri::Theme> {
    match value { 1 => Some(tauri::Theme::Dark), 2 => Some(tauri::Theme::Light), _ => None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_freedesktop_color_scheme_values() {
        assert_eq!(portal_color_scheme(1), Some(tauri::Theme::Dark));
        assert_eq!(portal_color_scheme(2), Some(tauri::Theme::Light));
        assert_eq!(portal_color_scheme(0), None);
        assert_eq!(portal_color_scheme(3), None);
    }
}
