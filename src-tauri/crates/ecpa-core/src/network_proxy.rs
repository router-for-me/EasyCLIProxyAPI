use super::*;

pub(crate) fn normalize_proxy_url(value: &str) -> Result<String, String> {
    let value = value.trim();
    let invalid = || "Invalid proxy address. Use http://host:port, https://host:port, or socks5://host:port (not a PAC address)".to_string();
    if value.is_empty() || value.chars().any(|c| c.is_control() || c.is_whitespace()) { return Err(invalid()); }
    let value = match value.split_once("://") {
        Some((scheme, rest)) => format!("{}://{rest}", if scheme.eq_ignore_ascii_case("socks") { "socks5".into() } else { scheme.to_ascii_lowercase() }),
        None => value.to_string(),
    };
    let url = reqwest::Url::parse(&value).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h") || url.host_str().is_none()
        || url.port() == Some(0) || (url.port_or_known_default().is_none() && url.port().is_none())
        || !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(value.trim_end_matches('/').to_string())
}

fn fixed_proxy(value: &str, default_scheme: &str) -> Result<String, String> {
    let value = value.trim().trim_matches(['\'', '"']);
    if value.is_empty() { return Err("System proxy address is empty".to_string()); }
    if value.contains("://") { normalize_proxy_url(value) } else { normalize_proxy_url(&format!("{default_scheme}://{value}")) }
}

#[cfg(test)]
fn parse_detected_proxy(value: &str) -> Result<String, String> { fixed_proxy(value, "http") }

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn parse_env_proxy(name: &str, value: &str) -> Result<String, String> {
    fixed_proxy(value, if name.eq_ignore_ascii_case("socks_proxy") { "socks5" } else { "http" })
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn host_port_proxy(host: &str, port: &str, scheme: &str) -> Option<String> {
    if host.is_empty() || port.is_empty() || port == "0" { return None; }
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    fixed_proxy(&format!("{host}:{port}"), scheme).ok()
}

#[cfg(any(target_os = "linux", test))]
fn desktop_scalar(value: &str) -> String {
    let value = value.trim().trim_matches(['\'', '"']);
    value.strip_prefix("uint32 ").unwrap_or(value).trim().to_string()
}

#[cfg(any(target_os = "windows", test))]
fn parse_windows_proxy(value: &str) -> Result<String, String> {
    if !value.contains('=') { return fixed_proxy(value, "http"); }
    for (protocol, scheme) in [("https", "http"), ("http", "http"), ("socks", "socks5")] {
        if let Some((_, addr)) = value.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| k.trim().eq_ignore_ascii_case(protocol)) {
            return fixed_proxy(addr, scheme);
        }
    }
    Err("System proxy has no available HTTP / HTTPS / SOCKS address".to_string())
}

#[cfg(any(target_os = "windows", test))]
fn select_windows_proxy(proxy: &str, pac: &str, auto_detect: bool) -> Result<String, String> {
    if !proxy.trim().is_empty() { return parse_windows_proxy(proxy); }
    if !pac.trim().is_empty() || auto_detect {
        return Err("PAC / auto-discovery proxy detected; conversion to a fixed kernel proxy is not supported yet".to_string());
    }
    Ok(String::new())
}

#[cfg(target_os = "windows")]
fn detect_system_proxy() -> Result<String, String> {
    use windows_sys::Win32::{
        Foundation::GlobalFree,
        Networking::WinHttp::{WinHttpGetIEProxyConfigForCurrentUser, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG},
    };
    unsafe fn read_wide(ptr: *mut u16) -> String {
        if ptr.is_null() { return String::new(); }
        let mut len = 0;
        while *ptr.add(len) != 0 { len += 1; }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
    unsafe {
        let mut config: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = std::mem::zeroed();
        if WinHttpGetIEProxyConfigForCurrentUser(&mut config) == 0 {
            return Err("Unable to read Windows system proxy for the current user".to_string());
        }
        let (proxy, pac, auto_detect) = (read_wide(config.lpszProxy), read_wide(config.lpszAutoConfigUrl), config.fAutoDetect != 0);
        for ptr in [config.lpszProxy, config.lpszProxyBypass, config.lpszAutoConfigUrl] {
            if !ptr.is_null() { GlobalFree(ptr.cast()); }
        }
        select_windows_proxy(&proxy, &pac, auto_detect)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn env_proxy() -> Option<String> {
    ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY", "http_proxy", "HTTP_PROXY", "socks_proxy", "SOCKS_PROXY"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()).and_then(|v| parse_env_proxy(name, &v).ok()))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn desktop_setting(program: &str, args: &[&str]) -> Result<String, String> {
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(|_| format!("Unable to run {program} to read system proxy"))?;
    let deadline = std::time::Instant::now() + Duration::from_millis(400);
    let mut poll_ms = 2_u64;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let out = child.wait_with_output().map_err(|_| "Failed to read system proxy")?;
                return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
            }
            Ok(Some(_)) => return Err(format!("{program} failed to read system proxy")),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(poll_ms));
                poll_ms = (poll_ms * 2).min(20);
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Timed out while reading system proxy".to_string());
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn detect_system_proxy() -> Result<String, String> {
    if let Ok(url) = desktop_setting("/usr/sbin/scutil", &["--proxy"]).and_then(|o| parse_macos_proxy(&o)) {
        return Ok(if url.is_empty() { env_proxy().unwrap_or_default() } else { url });
    }
    if let Some(url) = macos_networksetup_proxy().ok().filter(|u| !u.is_empty()) { return Ok(url); }
    Ok(env_proxy().unwrap_or_default())
}

#[cfg(target_os = "macos")]
fn macos_networksetup_proxy() -> Result<String, String> {
    let list = desktop_setting("/usr/sbin/networksetup", &["-listallnetworkservices"])?;
    for service in list.lines().skip(1).filter_map(macos_network_service_name) {
        for (flag, scheme) in [("-getsecurewebproxy", "http"), ("-getwebproxy", "http"), ("-getsocksfirewallproxy", "socks5")] {
            if let Ok(url) = desktop_setting("/usr/sbin/networksetup", &[flag, service]).and_then(|o| parse_networksetup_proxy(&o, scheme)) {
                if !url.is_empty() { return Ok(url); }
            }
        }
    }
    Ok(String::new())
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_proxy(output: &str) -> Result<String, String> {
    let fields: std::collections::HashMap<_, _> = output.lines().filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim(), v.trim()))).collect();
    for (prefix, scheme) in [("HTTPS", "http"), ("HTTP", "http"), ("SOCKS", "socks5")] {
        if fields.get(format!("{prefix}Enable").as_str()) == Some(&"1") {
            if let (Some(&host), Some(&port)) = (fields.get(format!("{prefix}Proxy").as_str()), fields.get(format!("{prefix}Port").as_str())) {
                if let Some(url) = host_port_proxy(host, port, scheme) { return Ok(url); }
            }
        }
    }
    Ok(String::new())
}

#[cfg(any(target_os = "macos", test))]
fn macos_network_service_name(line: &str) -> Option<&str> {
    let line = line.trim();
    (!line.is_empty() && !line.starts_with('*')).then_some(line)
}

#[cfg(any(target_os = "macos", test))]
fn parse_networksetup_proxy(output: &str, scheme: &str) -> Result<String, String> {
    let (mut enabled, mut host, mut port) = (false, "", "");
    for (k, v) in output.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim(), v.trim())) {
        if k.eq_ignore_ascii_case("Enabled") { enabled = v.eq_ignore_ascii_case("Yes"); }
        else if k.eq_ignore_ascii_case("Server") { host = v; }
        else if k.eq_ignore_ascii_case("Port") { port = v; }
    }
    Ok(if enabled { host_port_proxy(host, port, scheme).unwrap_or_default() } else { String::new() })
}

#[cfg(any(target_os = "linux", test))]
fn gnome_manual_proxy(
    mode: &str, https_host: &str, https_port: &str, http_host: &str,
    http_port: &str, socks_host: &str, socks_port: &str, http_auth: &str,
) -> Result<String, String> {
    if desktop_scalar(mode) != "manual" { return Ok(String::new()); }
    let http_auth = desktop_scalar(http_auth).eq_ignore_ascii_case("true");
    for (host, port, scheme, auth) in [
        (https_host, https_port, "http", false), (http_host, http_port, "http", http_auth), (socks_host, socks_port, "socks5", false),
    ] {
        if !auth {
            if let Some(url) = host_port_proxy(&desktop_scalar(host), &desktop_scalar(port), scheme) { return Ok(url); }
        }
    }
    Ok(String::new())
}

#[cfg(any(target_os = "linux", test))]
fn parse_kde_proxy(proxy_type: &str, https: &str, http: &str, socks: &str) -> Result<Option<String>, String> {
    match desktop_scalar(proxy_type).as_str() {
        "0" | "" | "2" | "3" => Ok(Some(String::new())),
        "4" => Ok(None),
        _ => Ok(Some(
            [(https, "http"), (http, "http"), (socks, "socks5")]
                .into_iter()
                .filter_map(|(raw, scheme)| {
                    let v = desktop_scalar(raw);
                    (!v.is_empty()).then(|| fixed_proxy(&v, scheme).ok()).flatten()
                })
                .next()
                .unwrap_or_default(),
        )),
    }
}

#[cfg(target_os = "linux")]
fn gnome_system_proxy() -> Result<Option<String>, String> {
    let get = |schema: &str, key: &str| desktop_setting("gsettings", &["get", schema, key]);
    let Ok(mode) = get("org.gnome.system.proxy", "mode") else { return Ok(None) };
    if desktop_scalar(&mode) != "manual" { return Ok(Some(String::new())); }
    let opt = |schema: &str, key: &str| get(schema, key).unwrap_or_default();
    gnome_manual_proxy(
        &mode, &opt("org.gnome.system.proxy.https", "host"), &opt("org.gnome.system.proxy.https", "port"),
        &opt("org.gnome.system.proxy.http", "host"), &opt("org.gnome.system.proxy.http", "port"),
        &opt("org.gnome.system.proxy.socks", "host"), &opt("org.gnome.system.proxy.socks", "port"),
        &opt("org.gnome.system.proxy.http", "use-authentication"),
    ).map(Some)
}

#[cfg(target_os = "linux")]
fn kde_config(key: &str) -> Result<String, String> {
    ["kreadconfig6", "kreadconfig5"].into_iter()
        .find_map(|p| desktop_setting(p, &["--file", "kioslaverc", "--group", "Proxy Settings", "--key", key]).ok())
        .ok_or_else(|| "Unable to read KDE system proxy".to_string())
}

#[cfg(target_os = "linux")]
fn kde_system_proxy() -> Result<Option<String>, String> {
    let proxy_type = kde_config("ProxyType")?;
    match desktop_scalar(&proxy_type).as_str() {
        "0" | "" | "2" | "3" => return Ok(Some(String::new())),
        "4" => return Ok(None),
        _ => {}
    }
    parse_kde_proxy(&proxy_type, &kde_config("httpsProxy").unwrap_or_default(), &kde_config("httpProxy").unwrap_or_default(), &kde_config("socksProxy").unwrap_or_default())
}

#[cfg(target_os = "linux")]
fn detect_system_proxy() -> Result<String, String> {
    if let Some(url) = env_proxy() { return Ok(url); }
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase();
    let gnome = ["gnome", "unity", "cinnamon", "budgie", "pantheon"].iter().any(|n| desktop.contains(n));
    let kde = desktop.contains("kde") || desktop.contains("plasma");
    if gnome { if let Some(url) = gnome_system_proxy()? { return Ok(url); } }
    if kde || !gnome { if let Ok(Some(url)) = kde_system_proxy() { return Ok(url); } }
    if !gnome { if let Ok(Some(url)) = gnome_system_proxy() { return Ok(url); } }
    Ok(String::new())
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn detect_system_proxy() -> Result<String, String> { Ok(String::new()) }

pub(crate) fn detect() -> String { detect_system_proxy().unwrap_or_default() }
pub fn resolve(config: &GuiConfigFile) -> String { if config.proxy_override { config.proxy_url.clone() } else { detect() } }

pub(crate) fn initialize_override(config: &mut GuiConfigFile, had_override: bool) -> bool {
    if had_override { return false; }
    config.proxy_override = !config.proxy_url.trim().is_empty();
    true
}

pub(crate) fn normalize_optional_proxy_url(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() { Ok(String::new()) } else { normalize_proxy_url(value) }
}

fn lock_proxy_config(state: &GuiConfigState) -> Result<std::sync::MutexGuard<'_, GuiConfigFile>, String> {
    state.inner.lock().map_err(|_| "Proxy configuration lock is poisoned".to_string())
}

fn commit(
    current: &mut GuiConfigFile, next: GuiConfigFile,
    mut patch: impl FnMut(&str) -> Result<(), String>, persist: impl FnOnce(&GuiConfigFile) -> Result<(), String>,
) -> Result<(), String> {
    let changed = next.proxy_url != current.proxy_url || next.proxy_override != current.proxy_override;
    patch(&next.proxy_url)?;
    if changed {
        if let Err(err) = persist(&next) { return Err(config_update_error_with_rollback(err, patch(&current.proxy_url).err())); }
        *current = next;
    }
    Ok(())
}

fn apply_detected(state: &GuiConfigState, detected: Option<String>) -> Result<GuiConfigFile, String> {
    let mut current = lock_proxy_config(state)?;
    let mut next = current.clone();
    if !next.proxy_override { next.proxy_url = detected.unwrap_or_else(detect); }
    commit(&mut current, next, patch_core_proxy_url, write_gui_config)?;
    Ok(current.clone())
}

pub(crate) fn refresh(state: &GuiConfigState) -> Result<(), String> {
    clear_last_verified_sync();
    let detected = (!lock_proxy_config(state)?.proxy_override).then(detect);
    apply_detected(state, detected).map(|_| ())
}

pub(crate) fn set_proxy(state: &GuiConfigState, proxy_url: String, proxy_override: Option<bool>) -> Result<GuiConfigFile, String> {
    clear_last_verified_sync();
    let proxy_override = proxy_override.unwrap_or_else(|| !proxy_url.trim().is_empty());
    let proxy_url = if proxy_override { normalize_optional_proxy_url(&proxy_url)? } else { detect() };
    let mut current = lock_proxy_config(state)?;
    let mut next = current.clone();
    (next.proxy_override, next.proxy_url) = (proxy_override, proxy_url);
    commit(&mut current, next, patch_core_proxy_url, write_gui_config)?;
    Ok(current.clone())
}

pub(crate) async fn verify_core_proxy(config: &GuiConfigFile) -> Result<(), String> {
    const ROUTE: &str = "config/requests/proxy-url";
    let mut updated = false;
    for attempt in 0..10 {
        let res = management_api::local_management_request(config, reqwest::Method::GET, ROUTE)?.timeout(Duration::from_secs(2)).send().await;
        if let Some(res) = res.ok().filter(|r| r.status().is_success()) {
            if let Ok(value) = res.json::<serde_json::Value>().await {
                if let Some(actual) = value.as_str() {
                    if actual == config.proxy_url { return Ok(()); }
                    if attempt >= 2 && !updated {
                        let put = management_api::local_management_request(config, reqwest::Method::PUT, ROUTE)?
                            .json(&config.proxy_url).timeout(Duration::from_secs(3)).send().await
                            .map_err(|_| "Unable to update kernel proxy. Restart the kernel and try again")?;
                        if !put.status().is_success() { return Err("Kernel rejected the proxy update. Restart or upgrade the kernel and try again".into()); }
                        updated = true;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err("Proxy configuration was saved, but the kernel has not confirmed applying it. Make sure the kernel is running and restart it if necessary.".into())
}

static SYNC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static LAST_VERIFIED_SYNC: std::sync::Mutex<Option<(Option<u32>, String)>> = std::sync::Mutex::new(None);

fn clear_last_verified_sync() { if let Ok(mut g) = LAST_VERIFIED_SYNC.lock() { *g = None; } }

async fn synchronize(app: &crate::runtime::AppHandle, require_core: bool) -> Result<(), String> {
    let _guard = SYNC_LOCK.lock().await;
    let managed_pid = app.state::<CoreProcessState>().managed_pid();
    let core_running = require_core || managed_pid.is_some();
    let work_app = app.clone();
    let (config, skipped) = crate::runtime::async_runtime::spawn_blocking(move || {
        let state = work_app.state::<GuiConfigState>();
        let snapshot = lock_proxy_config(&state)?.clone();
        let next_proxy = if snapshot.proxy_override { snapshot.proxy_url.clone() } else { detect() };
        if !require_core && next_proxy == snapshot.proxy_url
            && LAST_VERIFIED_SYNC.lock().ok().is_some_and(|g| g.as_ref().is_some_and(|(p, u)| *p == managed_pid && *u == next_proxy))
        {
            return Ok((snapshot, true));
        }
        Ok::<_, String>((apply_detected(&state, Some(next_proxy))?, false))
    }).await.map_err(|e| e.to_string())??;
    if skipped { return Ok(()); }
    if core_running { verify_core_proxy(&config).await?; }
    if let Ok(mut g) = LAST_VERIFIED_SYNC.lock() { *g = Some((managed_pid, config.proxy_url)); }
    Ok(())
}

pub(crate) async fn prepare_oauth(app: &crate::runtime::AppHandle) { let _ = synchronize(app, true).await; }

pub(crate) fn start_monitor(app: crate::runtime::AppHandle) {
    crate::runtime::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            if app.state::<CoreProcessState>().shutting_down.load(Ordering::Acquire) { return; }
            let _ = synchronize(&app, false).await;
        }
    });
}

#[cfg(test)]
mod tests;
