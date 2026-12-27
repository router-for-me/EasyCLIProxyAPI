use super::*;
use ecpa_core::{CoreProcessState, GuiApiKeyEntry, GuiConfigFile};

struct Fixture {
    app: ecpa_core::runtime::AppHandle,
    directory: PathBuf,
    upstream: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = ecpa_core::core_runtime::stop_core_process_inner(
            self.app.state::<CoreProcessState>().inner(),
        );
        self.upstream.abort();
        if std::thread::panicking() {
            if let Ok(log) = ecpa_core::core_runtime::core_start_log_path(
                &self.directory,
                self.directory.join("auth").to_str().unwrap(),
            ) {
                eprintln!("{}", std::fs::read_to_string(log).unwrap_or_default());
            }
        }
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn message(stream: bool) -> serde_json::Value {
    serde_json::json!({
        "model": "claude-proof", "max_tokens": 64, "stream": stream,
        "messages": [{"role": "user", "content": "ping"}]
    })
}

fn proxy_cfg(listen_port: u16, target_port: u16, cert: &Path, key: &Path) -> ReverseProxyConfig {
    ReverseProxyConfig {
        enabled: true,
        listen_host: "127.0.0.1".into(),
        listen_port,
        target_port,
        cert_path: cert.to_str().unwrap().into(),
        key_path: key.to_str().unwrap().into(),
    }
}

async fn assert_proxy_serves(
    manager: &ReverseProxyManagerState,
    config: &ReverseProxyConfig,
    url: &str,
    error: Option<&str>,
) {
    let state = manager.get_state().unwrap();
    assert!(state.running, "{state:?}");
    assert_eq!(state.config.as_ref(), Some(config));
    assert_eq!(state.error.as_deref(), error);
    let response = reqwest::Client::builder()
        .no_proxy()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .post(url)
        .header("x-api-key", "local-client-key")
        .header("anthropic-version", "2023-06-01")
        .json(&message(false))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(response.text().await.unwrap().contains("pong-proof"));
}

#[test]
fn enabled_proxy_startup_preserves_tls_and_management_while_hardening_both_schemas() {
    for yaml in [
        "host: 0.0.0.0\nport: 12345\ntrusted-proxies: [192.0.2.1]\ntls: {enable: true}\nremote-management: {allow-remote: false}\n",
        "config-version: 8\nserver: {host: 0.0.0.0, port: 12345, trusted-proxies: [192.0.2.1], tls: {enable: true}}\nmanagement: {allow-remote: false}\n",
    ] {
        let mut doc: serde_norway::Value = serde_norway::from_str(yaml).unwrap();
        let config = ReverseProxyConfig { enabled: true, target_port: 54321, ..Default::default() };
        assert!(prepare_core_start(&mut doc, Some(&config)).unwrap());
        let hardening = read_core_hardening(&doc);
        assert!(hardening.loopback_bind && hardening.trusted_proxies);
        assert!(read_proxy_config_document(&doc).unwrap().is_none());
        assert!(ecpa_core::core_config::core_tls_settings_from_value(&doc).unwrap().enabled);
        let v8 = core_config_uses_v8(&doc);
        assert_eq!((if v8 { &doc["server"] } else { &doc })["trusted-proxies"][0], "192.0.2.1");
        assert_eq!((if v8 { &doc["management"] } else { &doc["remote-management"] })["allow-remote"], false);
        assert!(!prepare_core_start(&mut doc, Some(&config)).unwrap());

        let disabled = ReverseProxyConfig { enabled: false, ..config };
        let before = doc.clone();
        assert!(!prepare_core_start(&mut doc, Some(&disabled)).unwrap());
        assert!(!prepare_core_start(&mut doc, None).unwrap());
        assert_eq!(doc, before);
    }
    let original = "https://untrusted.example/v1/messages?q=1".parse().unwrap();
    assert_eq!(
        build_target_uri_with_scheme(12345, &original, "https").unwrap(),
        "https://127.0.0.1:12345/v1/messages?q=1".parse::<hyper::Uri>().unwrap()
    );
}

#[test]
fn enabled_proxy_effective_endpoint_uses_loopback_for_lan_and_ipv6() {
    for host in ["192.168.100.184", "::"] {
        for tls_enabled in [false, true] {
            for yaml in [
                format!("host: '{host}'\nport: 12345\ntls: {{enable: {tls_enabled}}}\n"),
                format!("config-version: 8\nserver: {{host: '{host}', port: 12345, tls: {{enable: {tls_enabled}}}}}\n"),
            ] {
                let mut doc = serde_norway::from_str(&yaml).unwrap();
                prepare_core_start(&mut doc, Some(&ReverseProxyConfig { enabled: true, target_port: 12345, ..Default::default() })).unwrap();
                let settings = ecpa_core::core_config::core_config_settings_from_value(&doc).unwrap();
                let tls = ecpa_core::core_config::core_tls_settings_from_value(&doc).unwrap();
                assert_eq!((settings.host.as_str(), settings.port, tls.enabled), ("127.0.0.1", 12345, tls_enabled));
                assert_eq!(
                    ecpa_core::core_config::core_origin(&settings.host, settings.port, tls.enabled),
                    format!("{}://127.0.0.1:12345", if tls_enabled { "https" } else { "http" }),
                );
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run scripts/prove-reverse-proxy.sh with CPA_V8_TEST_CORE; isolated executable directory required"]
async fn real_kernel_messages_chain() {
    let root = std::fs::canonicalize(std::env::var_os("CPA_RP_ISOLATED_DIR").expect("use proof runner")).unwrap();
    assert_eq!(ecpa_core::core_runtime::executable_dir().unwrap(), root);
    let directory = ecpa_core::core_runtime::core_install_dir().unwrap();
    assert!(!directory.exists(), "refusing to overwrite any installed kernel/config");
    std::fs::create_dir(&directory).unwrap();
    let binary = std::fs::canonicalize(std::env::var_os("CPA_V8_TEST_CORE").expect("set CPA_V8_TEST_CORE")).unwrap();
    std::fs::copy(binary, directory.join("cli-proxy-api")).unwrap();
    let _ = std::process::Command::new(directory.join("cli-proxy-api")).arg("-version").output().unwrap();

    let (cert, key) = (directory.join("cert.pem"), directory.join("key.pem"));
    assert!(std::process::Command::new("openssl")
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost",
            "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1", "-addext", "basicConstraints=critical,CA:FALSE",
            "-keyout",
        ])
        .arg(&key).arg("-out").arg(&cert).output().unwrap().status.success());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = listener.local_addr().unwrap().port();
    let release = Arc::new(tokio::sync::Notify::new());
    let upstream_release = release.clone();
    let upstream = tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let release = upstream_release.clone();
            tokio::spawn(async move {
                let service = hyper::service::service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                    let release = release.clone();
                    async move {
                        assert_eq!((request.method(), request.uri().path()), (&hyper::Method::POST, "/v1/messages"));
                        assert_eq!(request.headers()["authorization"], "Bearer local-upstream-key");
                        assert_eq!(request.headers()["anthropic-version"], "2023-06-01");
                        let body: serde_json::Value = serde_json::from_slice(&request.into_body().collect().await.unwrap().to_bytes()).unwrap();
                        assert!(body["model"] == "claude-proof" && body["messages"].to_string().contains("ping"));
                        let response = if body["stream"] == true {
                            let events = [
                                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_proof\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-proof\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
                                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"pong-proof\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
                            ];
                            let frames = futures_util::stream::unfold((release, 0usize), move |(release, step)| async move {
                                if step >= events.len() { return None; }
                                if step == 1 { release.notified().await; }
                                Some((Ok::<_, std::convert::Infallible>(hyper::body::Frame::data(Bytes::from_static(events[step].as_bytes()))), (release, step + 1)))
                            });
                            hyper::Response::builder()
                                .header("content-type", "text/event-stream")
                                .header("cache-control", "no-cache")
                                .body(http_body_util::StreamBody::new(frames).boxed())
                                .unwrap()
                        } else {
                            let body = serde_json::json!({"id":"msg_proof","type":"message","role":"assistant","model":"claude-proof","content":[{"type":"text","text":"pong-proof"}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}});
                            hyper::Response::builder()
                                .header("content-type", "application/json")
                                .body(Full::new(Bytes::from(body.to_string())).boxed())
                                .unwrap()
                        };
                        Ok::<_, std::convert::Infallible>(response)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(socket), service).await;
            });
        }
    });

    let app = ecpa_core::runtime::AppHandle::mock();
    app.manage(CoreProcessState::new(false));
    app.manage(ReverseProxyManagerState::new());
    crate::register_lifecycle_hooks(&app);
    let fixture = Fixture { app, directory: directory.clone(), upstream };

    let case = std::env::var("CPA_RP_CASE").unwrap_or_else(|_| "http".into());
    let native_tls = case == "tls" || case.starts_with("tls-");
    let port = free_port();
    let config_path = directory.join(ecpa_core::CORE_CONFIG_FILE);
    let initial = format!("config-version: 8\nserver:\n  host: 127.0.0.1\n  port: {port}\n  trusted-proxies: [127.0.0.1]\n  tls: {{enable: {native_tls}, cert: cert.pem, key: key.pem}}\nmanagement: {{secret-key: local-management-key, disable-control-panel: true, disable-auto-update-panel: true, allow-remote: false}}\noauth: {{auth-dir: '{}' }}\napi-keys:\n  claude:\n    - name: local-proof\n      base-url: http://127.0.0.1:{upstream_port}\n      models: [{{name: claude-proof}}]\n      keys: [{{api-key: local-upstream-key}}]\n", directory.join("auth").display());
    std::fs::write(directory.join(ecpa_core::CORE_EXAMPLE_CONFIG_FILE), &initial).unwrap();
    std::fs::write(&config_path, &initial).unwrap();

    let mut gui = GuiConfigFile {
        port,
        host: "127.0.0.1".into(),
        allow_lan: false,
        auth_dir: directory.join("auth").to_str().unwrap().into(),
        management_secret_key: "local-management-key".into(),
        api_keys: vec![GuiApiKeyEntry { key: "local-client-key".into(), remark: String::new() }],
        proxy_override: true,
        proxy_url: String::new(),
        plugins_enabled: false,
        request_retry: 0,
        ..GuiConfigFile::default()
    };
    if case.ends_with("lan") || case.ends_with("ipv6") {
        gui.host = if case.ends_with("lan") { "192.168.100.184" } else { "::" }.into();
        gui.allow_lan = true;
        persist_proxy_config(&proxy_cfg(free_port(), port, &cert, &key), None).unwrap();
    }
    fixture.app.manage(ecpa_core::GuiConfigState::new(gui.clone()));
    if case == "manual" {
        persist_proxy_config(&proxy_cfg(free_port(), port, &cert, &key), None).unwrap();
    }

    let started = ecpa_core::core_runtime::run_core_command(
        fixture.app.handle().clone(),
        ecpa_core::core_runtime::start_core_process_with_state,
    )
    .await
    .unwrap();
    assert!(started.running && started.ready);
    let manager = fixture.app.state::<ReverseProxyManagerState>();
    if case.ends_with("lan") || case.ends_with("ipv6") {
        assert!(manager.get_state().unwrap().running);
        assert!(tokio::net::TcpStream::connect((std::net::Ipv6Addr::LOCALHOST, port)).await.is_err());
    }
    if case == "manual" {
        assert!(manager.get_state().unwrap().running, "manual kernel start did not restore enabled proxy");
        manager.stop().await.unwrap();
    }

    let client = reqwest::Client::builder()
        .no_proxy()
        .add_root_certificate(reqwest::Certificate::from_pem(&std::fs::read(&cert).unwrap()).unwrap())
        .timeout(Duration::from_secs(8))
        .build()
        .unwrap();
    let direct = format!("{}://127.0.0.1:{port}/v1/messages", if native_tls { "https" } else { "http" });
    let resp = client.post(direct).header("x-api-key", "local-client-key").header("anthropic-version", "2023-06-01").json(&message(false)).send().await.unwrap();
    assert_eq!(resp.status(), 200);

    let target_port = if case == "stale" || case.starts_with("restart") { 0 } else { port };
    let config = proxy_cfg(free_port(), target_port, &cert, &key);
    if case == "stale" {
        ecpa_core::core_runtime::stop_core_process_inner(fixture.app.state::<CoreProcessState>().inner()).unwrap();
        gui.port = free_port();
        fixture.app.state::<ecpa_core::GuiConfigState>().replace_external(gui.clone()).unwrap();
        ecpa_core::core_runtime::run_core_command(fixture.app.handle().clone(), ecpa_core::core_runtime::start_core_process_with_state).await.unwrap();
    }
    let state = manager.save_and_apply(config.clone(), None).await.unwrap();
    assert!(state.running, "{state:?}");
    let address: std::net::SocketAddr = state.listening.unwrap().parse().unwrap();

    if case == "stop-race" {
        ecpa_core::core_runtime::run_core_command(fixture.app.handle().clone(), ecpa_core::core_runtime::stop_core_process_with_state).await.unwrap();
        manager.stop().await.unwrap();
        let operation = manager.operation.lock().await;
        let start = ecpa_core::core_runtime::run_core_command(fixture.app.handle().clone(), ecpa_core::core_runtime::start_core_process_with_state);
        tokio::pin!(start);
        assert!(tokio::time::timeout(Duration::from_secs(3), &mut start).await.is_err());
        assert!(fixture.app.state::<CoreProcessState>().managed_pid().is_some());
        drop(ecpa_core::core_runtime::lock_core_operation(fixture.app.state::<CoreProcessState>().inner()).unwrap());
        let stopped = tokio::time::timeout(
            Duration::from_secs(3),
            ecpa_core::core_runtime::run_core_command(fixture.app.handle().clone(), ecpa_core::core_runtime::stop_core_process_with_state),
        ).await.unwrap().unwrap();
        assert!(!stopped.running);
        drop(operation);
        let status = tokio::time::timeout(Duration::from_secs(3), &mut start).await.unwrap().unwrap();
        assert!(!status.running && !status.ready && status.process_id.is_none());
        assert!(!manager.get_state().unwrap().running);
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
        return;
    }

    if case == "restart" || case.starts_with("restart-") {
        gui.port = free_port();
        gui.host = match case.as_str() {
            "restart-lan" => "192.168.100.184",
            "restart-ipv6" => "::",
            _ => "0.0.0.0",
        }.into();
        gui.allow_lan = true;
        fixture.app.state::<ecpa_core::GuiConfigState>().replace_external(gui.clone()).unwrap();
        ecpa_core::core_runtime::run_core_command(fixture.app.handle().clone(), ecpa_core::core_runtime::restart_core_process_with_state).await.unwrap();
        let restored = manager.get_state().unwrap();
        assert_eq!(restored.listening, Some(address.to_string()));
        assert_eq!(restored.target, Some(format!("127.0.0.1:{}", gui.port)));
        assert_eq!(restored.config.as_ref().unwrap().target_port, 0);
        assert_eq!(read_saved_proxy_config_for_test().unwrap().unwrap().target_port, 0);

        let explicit = ReverseProxyConfig { target_port: port, ..config.clone() };
        let applied = manager.save_and_apply(explicit.clone(), None).await.unwrap();
        assert!(applied.running && applied.target == Some(format!("127.0.0.1:{port}")));
        assert_eq!(read_saved_proxy_config_for_test().unwrap(), Some(explicit.clone()));
        ecpa_core::core_runtime::run_core_command(fixture.app.handle().clone(), ecpa_core::core_runtime::restart_core_process_with_state).await.unwrap();
        assert_eq!(manager.get_state().unwrap().target, Some(format!("127.0.0.1:{port}")));
        assert_eq!(read_saved_proxy_config_for_test().unwrap(), Some(explicit));
        let applied = manager.save_and_apply(config.clone(), None).await.unwrap();
        assert_eq!(applied.target, Some(format!("127.0.0.1:{}", gui.port)));
    }

    let saved: serde_norway::Value = serde_norway::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(saved["server"]["host"], "127.0.0.1");
    assert!(saved["server"]["trusted-proxies"].as_sequence().unwrap().iter().any(|v| v.as_str() == Some("127.0.0.1")));
    assert_eq!(saved["management"]["allow-remote"], false);

    let url = format!("https://localhost:{}/v1/messages", address.port());
    let response = client.post(&url).header("x-api-key", "local-client-key").header("anthropic-version", "2023-06-01").json(&message(false)).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert!(response.headers()["content-type"].to_str().unwrap().contains("application/json"));
    let body = response.text().await.unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["content"][0]["text"], "pong-proof");
    assert_eq!(client.post(&url).json(&message(false)).send().await.unwrap().status(), 401);
    assert_eq!(client.get(format!("https://localhost:{}/v8/management/config", address.port())).bearer_auth("local-client-key").send().await.unwrap().status(), 401);

    let mut response = client.post(&url).bearer_auth("local-client-key").header("anthropic-version", "2023-06-01").json(&message(true)).send().await.unwrap();
    assert!(response.status() == 200 && response.headers()["content-type"].to_str().unwrap().contains("text/event-stream"));
    let mut received = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !String::from_utf8_lossy(&received).contains("message_start") {
            received.extend(response.chunk().await.unwrap().expect("premature SSE EOF"));
        }
    }).await.expect("first SSE event was buffered");
    assert!(!String::from_utf8_lossy(&received).contains("message_stop"));
    assert!(tokio::time::timeout(Duration::from_millis(250), response.chunk()).await.is_err());
    release.notify_one();
    while let Some(chunk) = response.chunk().await.unwrap() {
        received.extend(chunk);
    }
    let events = String::from_utf8(received).unwrap();
    assert!(events.contains("pong-proof") && events.contains("message_stop"), "{events}");

    if case == "save" {
        let good_document = std::fs::read_to_string(&config_path).unwrap();
        let bad_pem = directory.join("invalid.pem");
        std::fs::write(&bad_pem, "not a PEM certificate or key").unwrap();
        let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        for invalid in [
            ReverseProxyConfig { cert_path: directory.join("missing.pem").to_str().unwrap().into(), ..config.clone() },
            ReverseProxyConfig { cert_path: bad_pem.to_str().unwrap().into(), ..config.clone() },
            ReverseProxyConfig { key_path: directory.join("missing.key").to_str().unwrap().into(), ..config.clone() },
            ReverseProxyConfig { key_path: bad_pem.to_str().unwrap().into(), ..config.clone() },
            ReverseProxyConfig { listen_port: occupied.local_addr().unwrap().port(), ..config.clone() },
        ] {
            let error = manager.save_and_apply(invalid, None).await.unwrap_err();
            assert_proxy_serves(&manager, &config, &url, Some(&error)).await;
            assert_eq!(std::fs::read_to_string(&config_path).unwrap(), good_document);
            assert_eq!(read_saved_proxy_config_for_test().unwrap(), Some(config.clone()));
        }

        // Some systems only assign 127.0.0.1 to the loopback interface.
        let overlap = match tokio::net::TcpListener::bind(("127.0.0.2", config.listen_port)).await {
            Ok(listener) => listener,
            Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable => {
                let probe = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
                probe.connect("192.0.2.1:80").unwrap();
                tokio::net::TcpListener::bind((probe.local_addr().unwrap().ip(), config.listen_port)).await.unwrap()
            }
            Err(e) => panic!("failed to reserve overlapping address: {e}"),
        };
        let wildcard = ReverseProxyConfig { listen_host: "0.0.0.0".into(), ..config.clone() };
        match manager.save_and_apply(wildcard.clone(), None).await {
            #[cfg(target_os = "macos")]
            Ok(_) => {
                // BSD permits a wildcard listener alongside a more specific address.
                assert_proxy_serves(&manager, &wildcard, &url, None).await;
                manager.save_and_apply(config.clone(), None).await.unwrap();
                assert_proxy_serves(&manager, &config, &url, None).await;
            }
            #[cfg(not(target_os = "macos"))]
            Ok(_) => panic!("expected a bind conflict"),
            Err(error) => {
                assert!(error.contains("Failed to bind listener"));
                assert_proxy_serves(&manager, &config, &url, Some(&error)).await;
            }
        }
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), good_document);
        drop(overlap);

        let mut replacement = proxy_cfg(config.listen_port, config.target_port, &directory.join("replacement-cert.pem"), &directory.join("replacement-key.pem"));
        std::fs::copy(&config.cert_path, &replacement.cert_path).unwrap();
        std::fs::copy(&config.key_path, &replacement.key_path).unwrap();
        #[cfg(unix)]
        for same_port in [false, true] {
            use std::os::unix::fs::PermissionsExt;
            let gui_path = ecpa_core::core_config::gui_config_path().unwrap();
            let perms = std::fs::metadata(&gui_path).unwrap().permissions();
            std::fs::set_permissions(&gui_path, std::fs::Permissions::from_mode(0o400)).unwrap();
            let candidate = if same_port {
                ReverseProxyConfig { listen_host: "0.0.0.0".into(), ..replacement.clone() }
            } else {
                ReverseProxyConfig { listen_port: free_port(), ..replacement.clone() }
            };
            let result = manager.save_and_apply(candidate.clone(), None).await;
            std::fs::set_permissions(&gui_path, perms).unwrap();
            let error = result.unwrap_err();
            assert!(error.contains("write configuration"), "{error}");
            assert_proxy_serves(&manager, &config, &url, Some(&error)).await;
            assert_eq!(std::fs::read_to_string(&config_path).unwrap(), good_document);
            assert_eq!(read_saved_proxy_config_for_test().unwrap(), Some(config.clone()));
            if !same_port {
                assert_eq!(tokio::net::TcpStream::connect(("127.0.0.1", candidate.listen_port)).await.unwrap_err().kind(), std::io::ErrorKind::ConnectionRefused);
            }
        }

        let gui_config_path = ecpa_core::core_config::gui_config_path().unwrap();
        let gui_doc = std::fs::read_to_string(&gui_config_path).unwrap();
        std::fs::remove_file(&gui_config_path).unwrap();
        std::fs::create_dir_all(&gui_config_path).unwrap();
        let error = manager.save_and_apply(replacement.clone(), None).await.unwrap_err();
        assert!(error.contains("write configuration"));
        assert_proxy_serves(&manager, &config, &url, Some(&error)).await;
        std::fs::remove_dir(&gui_config_path).unwrap();
        std::fs::write(&gui_config_path, &gui_doc).unwrap();

        let applied = manager.save_and_apply(replacement.clone(), None).await.unwrap();
        assert!(applied.running && applied.error.is_none() && applied.listening == Some(address.to_string()));
        assert_eq!(read_saved_proxy_config_for_test().unwrap(), Some(replacement.clone()));
        assert_proxy_serves(&manager, &replacement, &url, None).await;
        replacement.listen_host = "0.0.0.0".into();
        manager.save_and_apply(replacement.clone(), None).await.unwrap();
        assert_proxy_serves(&manager, &replacement, &url, None).await;
        assert_eq!(read_saved_proxy_config_for_test().unwrap(), Some(replacement.clone()));
        replacement.listen_host = "127.0.0.1".into();
        replacement.listen_port = free_port();
        let applied = manager.save_and_apply(replacement.clone(), None).await.unwrap();
        assert!(applied.running && applied.error.is_none());
        assert_eq!(read_saved_proxy_config_for_test().unwrap(), Some(replacement.clone()));
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
        let new_address = applied.listening.unwrap();
        assert_proxy_serves(&manager, &replacement, &format!("https://localhost:{}/v1/messages", replacement.listen_port), None).await;
        let stopped = manager.stop_and_save(None).await.unwrap();
        assert!(!stopped.running && stopped.error.is_none());
        assert!(!read_saved_proxy_config_for_test().unwrap().unwrap().enabled);
        assert!(tokio::net::TcpStream::connect(new_address).await.is_err());
    }
    manager.stop().await.unwrap();
}
