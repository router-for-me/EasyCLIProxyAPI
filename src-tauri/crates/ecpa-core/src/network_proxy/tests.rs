use super::*;

fn proxy_cfg(proxy_url: &str, proxy_override: bool) -> GuiConfigFile {
    GuiConfigFile { proxy_url: proxy_url.into(), proxy_override, ..Default::default() }
}

#[test]
fn failed_gui_write_rolls_back_core() {
    let mut current = proxy_cfg("http://localhost:1000", false);
    let next = proxy_cfg("http://localhost:2000", false);
    let mut writes = Vec::new();
    let result = commit(&mut current, next, |url| { writes.push(url.to_string()); Ok(()) }, |_| Err("disk full".into()));
    assert!(result.is_err());
    assert_eq!(writes, ["http://localhost:2000", "http://localhost:1000"]);
    assert_eq!(current.proxy_url, "http://localhost:1000");
}

#[test]
fn failed_core_write_never_persists() {
    let mut current = GuiConfigFile::default();
    let next = proxy_cfg("http://localhost:7890", false);
    assert!(commit(&mut current, next, |_| Err("read only".into()), |_| panic!("must not persist")).is_err());
    assert!(current.proxy_url.is_empty());
}

#[test]
fn unchanged_refresh_does_not_rewrite_gui_config() {
    let mut current = GuiConfigFile::default();
    let mut reconciled = false;
    let next = current.clone();
    commit(&mut current, next, |_| { reconciled = true; Ok(()) }, |_| panic!("no changes")).unwrap();
    assert!(reconciled);
}

#[tokio::test]
async fn configured_proxy_routes_upstream_but_bypasses_local_management() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn spawn_once(body: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 4096];
            let count = socket.read(&mut bytes).await.unwrap();
            assert!(count > 0);
            let res = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            socket.write_all(res.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&bytes[..count]).to_string()
        });
        (url, task)
    }
    let (proxy_url, proxy_req) = spawn_once("via").await;
    let client = build_http_client_with_proxy(reqwest::Client::builder().timeout(Duration::from_secs(2)), &proxy_url, "test").unwrap();
    assert_eq!(client.get("http://proxy-target.invalid/test").send().await.unwrap().text().await.unwrap(), "via");
    assert!(proxy_req.await.unwrap().starts_with("GET http://proxy-target.invalid/test HTTP/1.1"));

    let (local_url, local_req) = spawn_once("local").await;
    assert_eq!(client.get(local_url).send().await.unwrap().text().await.unwrap(), "local");
    local_req.await.unwrap();
    assert!(client.get("http://proxy-target.invalid/test").send().await.is_err());
}

#[test]
fn windows_fixed_and_protocol_specific_proxies() {
    for (input, expected) in [
        ("127.0.0.1:7890", "http://127.0.0.1:7890"),
        ("http=localhost:1;https=localhost:2;socks=localhost:3", "http://localhost:2"),
        ("socks=[::1]:1080", "socks5://[::1]:1080"),
    ] {
        assert_eq!(parse_windows_proxy(input).unwrap(), expected);
    }
    assert!(parse_windows_proxy("ftp=localhost:21").is_err());
    assert_eq!(select_windows_proxy("127.0.0.1:7890", "http://wpad/proxy.pac", true).unwrap(), "http://127.0.0.1:7890");
    assert!(select_windows_proxy("", "http://wpad/proxy.pac", false).is_err());
    assert_eq!(select_windows_proxy("", "", false).unwrap(), "");
}

#[test]
fn rejects_pac_paths_invalid_ports_and_schemes() {
    for url in [
        "", "localhost:7890", "file:///proxy.pac", "http://localhost/proxy.pac",
        "http://localhost:0", "http://localhost:99999", "http://localhost:8?x=1",
        "socks5://localhost", "http://local host:8",
    ] {
        assert!(normalize_proxy_url(url).is_err(), "{url}");
    }
    for (input, expected) in [
        (" http://localhost:7890/ ", "http://localhost:7890"),
        ("http://localhost:7890", "http://localhost:7890"),
        ("https://proxy.example", "https://proxy.example"),
        ("socks5://[::1]:1080", "socks5://[::1]:1080"),
        ("socks5h://user:pass@localhost:1080", "socks5h://user:pass@localhost:1080"),
        ("socks://127.0.0.1:1080", "socks5://127.0.0.1:1080"),
        ("SOCKS://127.0.0.1:1080", "socks5://127.0.0.1:1080"),
        ("SoCkS5://User:Pass@localhost:1080", "socks5://User:Pass@localhost:1080"),
        ("SOCKS5H://localhost:1080", "socks5h://localhost:1080"),
        ("HTTP://localhost:7890", "http://localhost:7890"),
    ] {
        assert_eq!(normalize_proxy_url(input).unwrap(), expected, "{input}");
    }
    assert!(normalize_optional_proxy_url("not a proxy").is_err());
    assert!(normalize_optional_proxy_url("http://127.0.0.1:7890/path").is_err());
    assert_eq!(parse_detected_proxy("  '127.0.0.1:7890'  ").unwrap(), "http://127.0.0.1:7890");
    assert!(parse_detected_proxy("").is_err());
}

#[test]
fn user_override_keeps_manual_proxy() {
    let mut config = proxy_cfg("socks5://127.0.0.1:1080", true);
    assert_eq!(resolve(&config), "socks5://127.0.0.1:1080");
    config = proxy_cfg("http://localhost:1", false);
    assert_eq!(resolve(&config), detect());
    assert!(!initialize_override(&mut config, true));

    let mut leftover = proxy_cfg("http://127.0.0.1:7890", true);
    assert!(!initialize_override(&mut leftover, true) && leftover.proxy_override);
    let mut legacy = proxy_cfg("http://127.0.0.1:7890", false);
    assert!(initialize_override(&mut legacy, false) && legacy.proxy_override);
    assert_eq!(resolve(&legacy), "http://127.0.0.1:7890");
    let mut auto = proxy_cfg("http://127.0.0.1:7890", false);
    assert!(!initialize_override(&mut auto, true) && !auto.proxy_override);
    assert_eq!(resolve(&auto), detect());
    assert_eq!(normalize_optional_proxy_url("").unwrap(), "");
    assert_eq!(normalize_optional_proxy_url(" socks5://127.0.0.1:7890/ ").unwrap(), "socks5://127.0.0.1:7890");
}

#[test]
fn macos_fixed_and_pac() {
    for (input, expected) in [
        ("  HTTPEnable : 1\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 7890", "http://127.0.0.1:7890"),
        ("HTTPEnable : 0", ""),
        ("ProxyAutoConfigEnable : 1\nHTTPEnable : 1\nHTTPProxy : 127.0.0.1\nHTTPPort : 7890", "http://127.0.0.1:7890"),
        ("ProxyAutoConfigEnable : 1", ""),
        ("HTTPSEnable : 1\nHTTPSProxy : ::1\nHTTPSPort : 7890", "http://[::1]:7890"),
    ] {
        assert_eq!(parse_macos_proxy(input).unwrap(), expected);
    }
    assert_eq!(macos_network_service_name("*Wi-Fi"), None);
    assert_eq!(macos_network_service_name("Wi-Fi"), Some("Wi-Fi"));
}

#[test]
fn macos_networksetup_and_unix_env_style_proxies() {
    assert_eq!(parse_networksetup_proxy("Enabled: Yes\nServer: 127.0.0.1\nPort: 7890", "http").unwrap(), "http://127.0.0.1:7890");
    assert_eq!(parse_networksetup_proxy("Enabled: No\nServer: 127.0.0.1\nPort: 7890", "http").unwrap(), "");
    for (input, expected) in [("127.0.0.1:7890", "http://127.0.0.1:7890"), ("socks://127.0.0.1:1080", "socks5://127.0.0.1:1080")] {
        assert_eq!(parse_detected_proxy(input).unwrap(), expected);
    }
    for (var, val, expected) in [("socks_proxy", "127.0.0.1:1080", "socks5://127.0.0.1:1080"), ("https_proxy", "127.0.0.1:7890", "http://127.0.0.1:7890")] {
        assert_eq!(parse_env_proxy(var, val).unwrap(), expected);
    }
    for (args, expected) in [
        (("'manual'", "'127.0.0.1'", "uint32 7890", "", "uint32 0", "", "uint32 0", "false"), "http://127.0.0.1:7890"),
        (("none", "", "", "", "", "", "", "false"), ""),
        (("manual", "", "0", "127.0.0.1", "7890", "127.0.0.1", "1080", "true"), "socks5://127.0.0.1:1080"),
        (("auto", "127.0.0.1", "7890", "", "", "", "", "false"), ""),
    ] {
        assert_eq!(gnome_manual_proxy(args.0, args.1, args.2, args.3, args.4, args.5, args.6, args.7).unwrap(), expected);
    }
    for (t, https, http, socks, expected) in [
        ("1", "http://127.0.0.1:7890", "", "", Some("http://127.0.0.1:7890")),
        ("0", "http://127.0.0.1:7890", "", "", Some("")),
        ("2", "", "", "", Some("")),
        ("4", "http://127.0.0.1:7890", "", "", None),
        ("1", "http://localhost:0", "socks://127.0.0.1:1080", "", Some("socks5://127.0.0.1:1080")),
        ("1", "", "", "127.0.0.1:1080", Some("socks5://127.0.0.1:1080")),
        ("1", "", "", "[::1]:1080", Some("socks5://[::1]:1080")),
        ("1", "", "", "socks5h://127.0.0.1:1080", Some("socks5h://127.0.0.1:1080")),
        ("1", "", "127.0.0.1:7890", "127.0.0.1:1080", Some("http://127.0.0.1:7890")),
    ] {
        assert_eq!(parse_kde_proxy(t, https, http, socks).unwrap().as_deref(), expected);
    }
    let mut current = proxy_cfg("http://localhost:1000", false);
    let next = proxy_cfg("http://localhost:1000", true);
    let mut persisted = false;
    commit(&mut current, next, |_| Ok(()), |_| { persisted = true; Ok(()) }).unwrap();
    assert!(persisted && current.proxy_override);
}

#[test]
fn set_proxy_normalizes_manual_direct_and_system_modes() {
    assert_eq!(normalize_optional_proxy_url(" socks5://127.0.0.1:9180/ ").unwrap(), "socks5://127.0.0.1:9180");
    assert_eq!(normalize_optional_proxy_url("   ").unwrap(), "");
    assert!(normalize_optional_proxy_url("127.0.0.1:9180").is_err());

    // Explicit direct mode must persist proxy_override = true so periodic sync does not overwrite it.
    let mut current = proxy_cfg("http://127.0.0.1:7890", false);
    let mut patched = None;
    commit(&mut current, proxy_cfg("", true), |url| { patched = Some(url.to_string()); Ok(()) }, |_| Ok(())).unwrap();
    assert!(current.proxy_override && current.proxy_url.is_empty());
    assert_eq!((patched.as_deref(), resolve(&current).as_str()), (Some(""), ""));
}
