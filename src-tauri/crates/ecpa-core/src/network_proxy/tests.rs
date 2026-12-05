use super::*;

#[test]
fn failed_gui_write_rolls_back_core() {
    let mut current = GuiConfigFile {
        proxy_url: "http://localhost:1000".into(),
        ..GuiConfigFile::default()
    };
    let mut next = current.clone();
    next.proxy_url = "http://localhost:2000".into();
    let mut writes = Vec::new();
    let result = commit(
        &mut current,
        next,
        |url| {
            writes.push(url.to_string());
            Ok(())
        },
        |_| Err("disk full".into()),
    );
    assert!(result.is_err());
    assert_eq!(writes, ["http://localhost:2000", "http://localhost:1000"]);
    assert_eq!(current.proxy_url, "http://localhost:1000");
}

#[test]
fn failed_core_write_never_persists() {
    let mut current = GuiConfigFile::default();
    let mut next = current.clone();
    next.proxy_url = "http://localhost:7890".into();
    assert!(commit(
        &mut current,
        next,
        |_| Err("read only".into()),
        |_| panic!("must not persist")
    )
    .is_err());
    assert!(current.proxy_url.is_empty());
}

#[test]
fn unchanged_refresh_does_not_rewrite_gui_config() {
    let mut current = GuiConfigFile::default();
    let next = current.clone();
    let mut reconciled = false;
    commit(
        &mut current,
        next,
        |_| {
            reconciled = true;
            Ok(())
        },
        |_| panic!("no changes"),
    )
    .unwrap();
    assert!(reconciled);
}

#[tokio::test]
async fn configured_proxy_routes_upstream_but_bypasses_local_management() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
    let proxy_request = tokio::spawn(async move {
        let (mut socket, _) = proxy.accept().await.unwrap();
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).await.unwrap();
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nvia")
            .await
            .unwrap();
        String::from_utf8_lossy(&bytes[..count]).to_string()
    });
    let client = build_http_client_with_proxy(
        reqwest::Client::builder().timeout(Duration::from_secs(2)),
        &proxy_url,
        "test",
    )
    .unwrap();
    assert_eq!(
        client
            .get("http://proxy-target.invalid/test")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "via"
    );
    assert!(proxy_request
        .await
        .unwrap()
        .starts_with("GET http://proxy-target.invalid/test HTTP/1.1"));
    let local = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_url = format!("http://{}", local.local_addr().unwrap());
    let response = tokio::spawn(async move {
        let (mut socket, _) = local.accept().await.unwrap();
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).await.unwrap();
        assert!(count > 0);
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nlocal",
            )
            .await
            .unwrap();
    });
    assert_eq!(
        client
            .get(local_url)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "local"
    );
    response.await.unwrap();
    assert!(client
        .get("http://proxy-target.invalid/test")
        .send()
        .await
        .is_err());
}

#[test]
fn windows_fixed_and_protocol_specific_proxies() {
    assert_eq!(
        parse_windows_proxy("127.0.0.1:7890").unwrap(),
        "http://127.0.0.1:7890"
    );
    assert_eq!(
        parse_windows_proxy("http=localhost:1;https=localhost:2;socks=localhost:3").unwrap(),
        "http://localhost:2"
    );
    assert_eq!(
        parse_windows_proxy("socks=[::1]:1080").unwrap(),
        "socks5://[::1]:1080"
    );
    assert!(parse_windows_proxy("ftp=localhost:21").is_err());
    assert_eq!(
        select_windows_proxy("127.0.0.1:7890", "http://wpad/proxy.pac", true).unwrap(),
        "http://127.0.0.1:7890"
    );
    assert!(select_windows_proxy("", "http://wpad/proxy.pac", false).is_err());
    assert_eq!(select_windows_proxy("", "", false).unwrap(), "");
}

#[test]
fn rejects_pac_paths_invalid_ports_and_schemes() {
    for url in [
        "",
        "localhost:7890",
        "file:///proxy.pac",
        "http://localhost/proxy.pac",
        "http://localhost:0",
        "http://localhost:99999",
        "http://localhost:8?x=1",
        "socks5://localhost",
        "http://local host:8",
    ] {
        assert!(normalize_proxy_url(url).is_err(), "{url}");
    }
    assert_eq!(
        normalize_proxy_url(" http://localhost:7890/ ").unwrap(),
        "http://localhost:7890"
    );
    for url in [
        "http://localhost:7890",
        "https://proxy.example",
        "socks5://[::1]:1080",
        "socks5h://user:pass@localhost:1080",
        "socks://127.0.0.1:1080",
    ] {
        assert!(normalize_proxy_url(url).is_ok(), "{url}");
    }
    assert_eq!(
        normalize_proxy_url("socks://127.0.0.1:1080").unwrap(),
        "socks5://127.0.0.1:1080"
    );
    assert!(normalize_optional_proxy_url("not a proxy").is_err());
    for (input, expected) in [
        ("SOCKS://127.0.0.1:1080", "socks5://127.0.0.1:1080"),
        ("SoCkS5://User:Pass@localhost:1080", "socks5://User:Pass@localhost:1080"),
        ("SOCKS5H://localhost:1080", "socks5h://localhost:1080"),
        ("HTTP://localhost:7890", "http://localhost:7890"),
    ] {
        assert_eq!(normalize_proxy_url(input).unwrap(), expected);
    }
    assert!(normalize_optional_proxy_url("http://127.0.0.1:7890/path").is_err());
    assert_eq!(
        parse_detected_proxy("  '127.0.0.1:7890'  ").unwrap(),
        "http://127.0.0.1:7890"
    );
    assert!(parse_detected_proxy("").is_err());
}

#[test]
fn user_override_keeps_manual_proxy() {
    let mut config = GuiConfigFile {
        proxy_url: "socks5://127.0.0.1:1080".into(),
        proxy_override: true,
        ..GuiConfigFile::default()
    };
    assert_eq!(resolve(&config), "socks5://127.0.0.1:1080");
    config.proxy_override = false;
    config.proxy_url = "http://localhost:1".into();
    assert_eq!(resolve(&config), detect());
    assert!(!initialize_override(&mut config, true));
    let mut leftover = GuiConfigFile {
        proxy_url: "http://127.0.0.1:7890".into(),
        proxy_override: true,
        ..GuiConfigFile::default()
    };
    assert!(!initialize_override(&mut leftover, true));
    assert!(leftover.proxy_override);
    let mut legacy = GuiConfigFile {
        proxy_url: "http://127.0.0.1:7890".into(),
        ..GuiConfigFile::default()
    };
    assert!(initialize_override(&mut legacy, false));
    assert!(legacy.proxy_override);
    assert_eq!(resolve(&legacy), "http://127.0.0.1:7890");
    let mut auto = GuiConfigFile {
        proxy_url: "http://127.0.0.1:7890".into(),
        ..GuiConfigFile::default()
    };
    assert!(!initialize_override(&mut auto, true));
    assert!(!auto.proxy_override);
    assert_eq!(resolve(&auto), detect());
    assert_eq!(normalize_optional_proxy_url("").unwrap(), "");
    assert_eq!(
        normalize_optional_proxy_url(" socks5://127.0.0.1:7890/ ").unwrap(),
        "socks5://127.0.0.1:7890"
    );
}

#[test]
fn macos_fixed_and_pac() {
    assert_eq!(
        parse_macos_proxy("  HTTPEnable : 1\n  HTTPProxy : 127.0.0.1\n  HTTPPort : 7890")
            .unwrap(),
        "http://127.0.0.1:7890"
    );
    assert_eq!(parse_macos_proxy("HTTPEnable : 0").unwrap(), "");
    assert_eq!(
        parse_macos_proxy("ProxyAutoConfigEnable : 1\nHTTPEnable : 1\nHTTPProxy : 127.0.0.1\nHTTPPort : 7890")
            .unwrap(),
        "http://127.0.0.1:7890"
    );
    assert_eq!(parse_macos_proxy("ProxyAutoConfigEnable : 1").unwrap(), "");
    assert_eq!(
        parse_macos_proxy("HTTPSEnable : 1\nHTTPSProxy : ::1\nHTTPSPort : 7890").unwrap(),
        "http://[::1]:7890"
    );
    assert_eq!(macos_network_service_name("*Wi-Fi"), None);
    assert_eq!(macos_network_service_name("Wi-Fi"), Some("Wi-Fi"));
}

#[test]
fn macos_networksetup_and_unix_env_style_proxies() {
    assert_eq!(
        parse_networksetup_proxy(
            "Enabled: Yes\nServer: 127.0.0.1\nPort: 7890",
            "http",
        )
        .unwrap(),
        "http://127.0.0.1:7890"
    );
    assert_eq!(
        parse_networksetup_proxy("Enabled: No\nServer: 127.0.0.1\nPort: 7890", "http")
            .unwrap(),
        ""
    );
    assert_eq!(
        parse_detected_proxy("127.0.0.1:7890").unwrap(),
        "http://127.0.0.1:7890"
    );
    assert_eq!(
        parse_detected_proxy("socks://127.0.0.1:1080").unwrap(),
        "socks5://127.0.0.1:1080"
    );
    assert_eq!(
        parse_env_proxy("socks_proxy", "127.0.0.1:1080").unwrap(),
        "socks5://127.0.0.1:1080"
    );
    assert_eq!(
        parse_env_proxy("https_proxy", "127.0.0.1:7890").unwrap(),
        "http://127.0.0.1:7890"
    );
    assert_eq!(
        gnome_manual_proxy(
            "'manual'",
            "'127.0.0.1'",
            "uint32 7890",
            "",
            "uint32 0",
            "",
            "uint32 0",
            "false",
        )
        .unwrap(),
        "http://127.0.0.1:7890"
    );
    assert_eq!(
        gnome_manual_proxy("none", "", "", "", "", "", "", "false").unwrap(),
        ""
    );
    assert_eq!(
        gnome_manual_proxy(
            "manual",
            "",
            "0",
            "127.0.0.1",
            "7890",
            "127.0.0.1",
            "1080",
            "true",
        )
        .unwrap(),
        "socks5://127.0.0.1:1080"
    );
    assert_eq!(
        gnome_manual_proxy("auto", "127.0.0.1", "7890", "", "", "", "", "false").unwrap(),
        ""
    );
    assert_eq!(
        parse_kde_proxy("1", "http://127.0.0.1:7890", "", "").unwrap(),
        Some("http://127.0.0.1:7890".to_string())
    );
    assert_eq!(
        parse_kde_proxy("0", "http://127.0.0.1:7890", "", "").unwrap(),
        Some(String::new())
    );
    assert_eq!(parse_kde_proxy("2", "", "", "").unwrap(), Some(String::new()));
    assert_eq!(parse_kde_proxy("4", "http://127.0.0.1:7890", "", "").unwrap(), None);
    assert_eq!(
        parse_kde_proxy("1", "http://localhost:0", "socks://127.0.0.1:1080", "").unwrap(),
        Some("socks5://127.0.0.1:1080".to_string())
    );
    let mut current = GuiConfigFile {
        proxy_url: "http://localhost:1000".into(),
        ..GuiConfigFile::default()
    };
    let mut next = current.clone();
    next.proxy_override = true;
    let mut persisted = false;
    commit(
        &mut current,
        next,
        |_| Ok(()),
        |_| {
            persisted = true;
            Ok(())
        },
    )
    .unwrap();
    assert!(persisted);
    assert!(current.proxy_override);
}

#[test]
fn set_proxy_normalizes_manual_direct_and_system_modes() {
    assert_eq!(
        normalize_optional_proxy_url(" socks5://127.0.0.1:9180/ ").unwrap(),
        "socks5://127.0.0.1:9180"
    );
    assert_eq!(normalize_optional_proxy_url("   ").unwrap(), "");
    assert!(normalize_optional_proxy_url("127.0.0.1:9180").is_err());

    // Explicit direct mode (proxy_override = true, proxy_url = "") must persist
    // proxy_override = true so periodic system-proxy sync does not overwrite it.
    let mut current = GuiConfigFile {
        proxy_url: "http://127.0.0.1:7890".into(),
        proxy_override: false,
        ..GuiConfigFile::default()
    };
    let mut direct = current.clone();
    direct.proxy_override = true;
    direct.proxy_url = String::new();
    let mut patched = None;
    commit(
        &mut current,
        direct,
        |url| {
            patched = Some(url.to_string());
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert!(current.proxy_override);
    assert_eq!(current.proxy_url, "");
    assert_eq!(patched.as_deref(), Some(""));
    assert_eq!(resolve(&current), "");
}
