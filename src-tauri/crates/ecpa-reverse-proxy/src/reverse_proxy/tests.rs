use super::*;
use hyper::header::{HeaderMap, HeaderName, HeaderValue, CONNECTION};

static INSTALLED_CONFIG_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = ecpa_core::unique_test_temp_path(prefix);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn generate_self_signed_cert(dir: &Path, san: Option<&str>) -> (PathBuf, PathBuf) {
    let (cert_path, key_path) = (dir.join("cert.pem"), dir.join("key.pem"));
    let mut cmd = std::process::Command::new("openssl");
    cmd.args([
        "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost",
    ]);
    if let Some(ext) = san {
        cmd.args(["-addext", ext]);
    }
    let out = cmd
        .arg("-keyout")
        .arg(&key_path)
        .arg("-out")
        .arg(&cert_path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    (cert_path, key_path)
}

async fn run_curl(args: Vec<String>) -> std::process::Output {
    tokio::task::spawn_blocking(move || {
        std::process::Command::new("curl").args(&args).output().unwrap()
    })
    .await
    .unwrap()
}

fn split_http_response(output: &[u8]) -> (String, Vec<u8>) {
    let split = output
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("missing header/body separator");
    (
        String::from_utf8_lossy(&output[..split]).to_string(),
        output[split + 4..].to_vec(),
    )
}

fn test_saved_proxy_config() -> ReverseProxyConfig {
    ReverseProxyConfig {
        enabled: true,
        listen_host: "0.0.0.0".to_string(),
        listen_port: 443,
        target_port: 8258,
        cert_path: "/tls/cert.pem".to_string(),
        key_path: "/tls/key.pem".to_string(),
    }
}

fn setup_migration_fixture(prefix: &str, listen_port: u16, extra_header: &str) -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let home = TempDir::new(prefix);
    let gui_config_path = home.0.join("config.toml");
    let kernel_dir = home.0.join("cpa-core");
    std::fs::create_dir_all(&kernel_dir).unwrap();
    let kernel_path = kernel_dir.join(ecpa_core::CORE_CONFIG_FILE);
    let kernel = format!(
        "{extra_header}config-version: 8\nserver:\n  port: 8317\nreverse-proxy:\n  enabled: true\n  listen-host: 0.0.0.0\n  listen-port: {listen_port}\n  target-port: 8258\n  cert-path: /tls/cert.pem\n  key-path: /tls/key.pem\n"
    );
    std::fs::write(&kernel_path, kernel).unwrap();
    (home, gui_config_path, kernel_dir, kernel_path)
}

#[test]
fn test_accept_errors_have_bounded_backoff() {
    use std::io::{Error, ErrorKind};

    for kind in [ErrorKind::WouldBlock, ErrorKind::Interrupted, ErrorKind::ConnectionAborted] {
        let error = Error::from(kind);
        for (attempt, expected) in [(1, Some(50)), (2, Some(100)), (3, Some(200)), (9, Some(200)), (10, None)] {
            assert_eq!(accept_retry_delay(&error, attempt), expected.map(Duration::from_millis));
        }
    }
    assert_eq!(accept_retry_delay(&Error::from(ErrorKind::InvalidInput), 1), None);
    #[cfg(unix)]
    for code in [libc::EMFILE, libc::ENFILE] {
        assert!(accept_retry_delay(&Error::from_raw_os_error(code), 1).is_some());
        assert!(accept_retry_delay(&Error::from_raw_os_error(code), 10).is_none());
    }
    #[cfg(windows)]
    assert!(accept_retry_delay(&Error::from_raw_os_error(10024), 1).is_some());
}

#[tokio::test]
#[ignore = "requires openssl and curl; run explicitly on loopback"]
async fn test_tls_forwarding_and_shutdown_with_config_errors() {
    struct ConfigFixture(PathBuf);
    impl Drop for ConfigFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_dir(self.0.parent().unwrap());
        }
    }

    let _test_guard = INSTALLED_CONFIG_TEST_LOCK.lock().await;
    let gui_config_path = ecpa_core::core_config::gui_config_path().unwrap();
    assert!(!gui_config_path.exists(), "run with an isolated Cargo target directory");
    let config_path = ecpa_core::core_runtime::core_install_dir()
        .unwrap()
        .join(ecpa_core::CORE_CONFIG_FILE);
    assert!(!config_path.exists(), "run with an isolated Cargo target directory");
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let _fixture = ConfigFixture(config_path.clone());
    let core_config = "host: 127.0.0.1\ntrusted-proxies: [127.0.0.1]\n";
    std::fs::write(&config_path, core_config).unwrap();

    let cert_dir = TempDir::new("rp-test");
    let (cert_path, key_path) = generate_self_signed_cert(&cert_dir.0, None);

    let backend = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = backend.local_addr().unwrap().port();
    let backend_task = tokio::spawn(async move {
        for _ in 0..4 {
            let (stream, _) = backend.accept().await.unwrap();
            let service = hyper::service::service_fn(
                |request: hyper::Request<hyper::body::Incoming>| async move {
                    assert_eq!(request.uri().path_and_query().unwrap().as_str(), "/rp-check?forwarded=yes");
                    assert_eq!(request.headers()["x-forwarded-proto"], "https");
                    assert_eq!(request.headers()["x-forwarded-for"], "127.0.0.1");
                    let body = request.into_body().collect().await.unwrap().to_bytes();
                    assert_eq!(body, "ping through TLS");
                    Ok::<_, std::convert::Infallible>(
                        hyper::Response::builder()
                            .header(hyper::header::CONNECTION, "close")
                            .body(Full::new(Bytes::from_static(b"pong from loopback target")))
                            .unwrap(),
                    )
                },
            );
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
                .unwrap();
        }
    });

    let app = ecpa_core::runtime::AppHandle::mock();
    app.manage(ReverseProxyManagerState::new());
    let manager = app.state::<ReverseProxyManagerState>();
    let config = ReverseProxyConfig {
        enabled: true,
        listen_host: "127.0.0.1".into(),
        listen_port: 0,
        target_port,
        cert_path: cert_path.to_str().unwrap().into(),
        key_path: key_path.to_str().unwrap().into(),
    };

    for scenario in ["normal stop", "stop patch failure", "disabled apply patch failure", "stop read failure"] {
        let _ = std::fs::remove_dir(&gui_config_path);
        let _ = std::fs::remove_file(&gui_config_path);
        std::fs::write(&config_path, core_config).unwrap();
        let state = manager.save_and_apply(config.clone(), None).await.unwrap();
        assert!(state.running);
        let listen_addr: std::net::SocketAddr = state.listening.unwrap().parse().unwrap();
        assert_ne!(listen_addr.port(), 0);

        let response = run_curl(vec![
            "--silent", "--show-error", "--fail", "--insecure", "--noproxy", "*",
            "--max-time", "5", "--data-binary", "ping through TLS",
            &format!("https://localhost:{}/rp-check?forwarded=yes", listen_addr.port()),
        ].into_iter().map(String::from).collect()).await;
        assert!(response.status.success(), "{}", String::from_utf8_lossy(&response.stderr));
        assert_eq!(response.stdout, b"pong from loopback target");

        let _ = std::fs::remove_file(&gui_config_path);
        let _ = std::fs::remove_dir(&gui_config_path);
        if scenario != "normal stop" {
            std::fs::create_dir_all(&gui_config_path).unwrap();
        }
        if scenario == "stop read failure" {
            manager.inner.lock().unwrap().stored_config = None;
        }
        let stopped = if scenario == "disabled apply patch failure" {
            let mut disabled = config.clone();
            disabled.enabled = false;
            manager.save_and_apply(disabled, None).await.unwrap()
        } else {
            manager.stop_and_save(None).await.unwrap()
        };
        assert!(!stopped.running && stopped.listening.is_none());
        if scenario == "normal stop" {
            assert!(stopped.error.is_none());
            assert!(!read_saved_proxy_config_for_test().unwrap().unwrap().enabled);
        } else {
            assert!(stopped.error.as_deref().unwrap().contains("failed to save configuration"));
        }
        if scenario != "stop read failure" {
            assert!(!stopped.config.unwrap().enabled);
        }
        assert!(tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(listen_addr)).await.unwrap().is_err());
        let _rebound = tokio::net::TcpListener::bind(listen_addr).await.unwrap();
    }
    let _ = std::fs::remove_dir(&gui_config_path);
    let _ = std::fs::remove_file(&gui_config_path);
    tokio::time::timeout(Duration::from_secs(5), backend_task).await.unwrap().unwrap();
    assert_eq!(manager.get_state().unwrap().requests_total, 4);
}

#[tokio::test]
#[ignore = "requires openssl and curl; run explicitly on loopback"]
async fn test_loopback_proxy_real_tls_requests_and_sse_streaming() {
    use std::io::Read;
    use std::process::{Command, Stdio};

    struct ConfigCleanup(PathBuf);
    impl Drop for ConfigCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            if let Some(parent) = self.0.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
    }

    const MESSAGE_JSON: &str =
        r#"{"model":"claude-test","max_tokens":64,"messages":[{"role":"user","content":"ping"}]}"#;
    const AUTH_ERROR_JSON: &str =
        r#"{"type":"error","error":{"type":"authentication_error","message":"invalid api key"}}"#;
    const RATE_LIMIT_JSON: &str =
        r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#;

    let _test_guard = INSTALLED_CONFIG_TEST_LOCK.lock().await;
    let config_path = ecpa_core::core_runtime::core_install_dir()
        .unwrap()
        .join(ecpa_core::CORE_CONFIG_FILE);
    assert!(!config_path.exists(), "run with an isolated Cargo target directory");
    std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let _cfg_cleanup = ConfigCleanup(config_path.clone());
    std::fs::write(&config_path, "host: 127.0.0.1\ntrusted-proxies: [127.0.0.1]\n").unwrap();

    let cert_dir = TempDir::new("rp-loopback-test");
    let (cert_path, key_path) = generate_self_signed_cert(&cert_dir.0, Some("subjectAltName=DNS:localhost"));
    let cacert = cert_path.to_str().unwrap().to_string();

    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = upstream.local_addr().unwrap().port();
    let release_second_event = Arc::new(tokio::sync::Barrier::new(2));
    let upstream_gate = release_second_event.clone();
    let upstream_task = tokio::spawn(async move {
        loop {
            let (stream, _) = upstream.accept().await.unwrap();
            let gate = upstream_gate.clone();
            let service = hyper::service::service_fn(
                move |request: hyper::Request<hyper::body::Incoming>| {
                    let gate = gate.clone();
                    async move {
                        let path = request.uri().path_and_query().map(|pq| pq.as_str().to_string()).unwrap_or_default();
                        assert_eq!(request.method(), hyper::Method::POST);
                        assert_eq!(request.headers()["authorization"], "Bearer sk-test-token");
                        assert_eq!(request.headers()["content-type"], "application/json");
                        assert_eq!(request.headers()["x-forwarded-proto"], "https");
                        assert_eq!(request.headers()["x-forwarded-for"], "127.0.0.1");
                        let api_key = request.headers()["x-api-key"].to_str().unwrap().to_string();
                        let accepts_sse = request.headers()["accept"] == "text/event-stream";
                        let body = request.into_body().collect().await.unwrap().to_bytes();
                        assert_eq!(body, Bytes::from_static(MESSAGE_JSON.as_bytes()));
                        match path.as_str() {
                            "/v1/messages?x=1" => {
                                let (status, retry_after, payload) = match api_key.as_str() {
                                    "key-401" => (StatusCode::UNAUTHORIZED, None, AUTH_ERROR_JSON),
                                    "key-429" => (StatusCode::TOO_MANY_REQUESTS, Some("30"), RATE_LIMIT_JSON),
                                    other => panic!("unexpected x-api-key: {other}"),
                                };
                                let mut b = hyper::Response::builder()
                                    .status(status)
                                    .header("content-type", "application/json")
                                    .header("connection", "close");
                                if let Some(r) = retry_after {
                                    b = b.header("retry-after", r);
                                }
                                Ok::<_, std::convert::Infallible>(b.body(Full::new(Bytes::from(payload)).boxed()).unwrap())
                            }
                            "/v1/messages?stream=true" => {
                                assert!(api_key == "key-stream" && accepts_sse);
                                let frames = futures_util::stream::unfold((gate, 0u8), |(gate, step)| async move {
                                    match step {
                                        0 => Some((
                                            Ok::<_, std::convert::Infallible>(hyper::body::Frame::data(Bytes::from_static(
                                                b"event: message_start\ndata: {\"type\":\"message_start\"}\n\n",
                                            ))),
                                            (gate, 1),
                                        )),
                                        1 => {
                                            gate.wait().await;
                                            Some((
                                                Ok(hyper::body::Frame::data(Bytes::from_static(
                                                    b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
                                                ))),
                                                (gate, 2),
                                            ))
                                        }
                                        _ => None,
                                    }
                                });
                                Ok(hyper::Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-type", "text/event-stream")
                                    .header("cache-control", "no-cache")
                                    .header("connection", "close")
                                    .body(http_body_util::StreamBody::new(frames).boxed())
                                    .unwrap())
                            }
                            other => panic!("unexpected upstream path: {other}"),
                        }
                    }
                },
            );
            tokio::spawn(async move {
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });

    let manager = ReverseProxyManagerState::new();
    let config = ReverseProxyConfig {
        enabled: true,
        listen_host: "127.0.0.1".into(),
        listen_port: 0,
        target_port,
        cert_path: cacert.clone(),
        key_path: key_path.to_str().unwrap().into(),
    };
    let state = manager.save_and_apply(config, None).await.unwrap();
    assert!(state.running);
    let listen_addr: std::net::SocketAddr = state.listening.unwrap().parse().unwrap();
    let base = format!("https://localhost:{}", listen_addr.port());

    let denied = run_curl(vec![
        "--noproxy".into(), "*".into(), "--silent".into(), "--show-error".into(),
        "--max-time".into(), "5".into(), format!("{base}/v1/messages?x=1"),
    ]).await;
    assert!(!denied.status.success());

    let post_args = |api_key: &str| {
        vec![
            "--noproxy".into(), "*".into(), "--cacert".into(), cacert.clone(),
            "--silent".into(), "--show-error".into(), "--include".into(), "--max-time".into(), "10".into(),
            "-H".into(), "authorization: Bearer sk-test-token".into(),
            "-H".into(), format!("x-api-key: {api_key}"),
            "-H".into(), "content-type: application/json".into(),
            "--data-binary".into(), MESSAGE_JSON.into(),
            format!("{base}/v1/messages?x=1"),
        ]
    };

    for (api_key, expected_status, expected_body, expect_retry_after) in [
        ("key-401", "401", AUTH_ERROR_JSON, false),
        ("key-429", "429", RATE_LIMIT_JSON, true),
    ] {
        let out = run_curl(post_args(api_key)).await;
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let (head, body) = split_http_response(&out.stdout);
        assert!(head.starts_with(&format!("HTTP/1.1 {expected_status}")), "{head}");
        assert!(head.to_ascii_lowercase().contains("content-type: application/json"), "{head}");
        if expect_retry_after {
            assert!(head.to_ascii_lowercase().contains("retry-after: 30"), "{head}");
        }
        assert_eq!(body, expected_body.as_bytes());
    }

    let mut child = Command::new("curl")
        .args([
            "--noproxy", "*", "--cacert", &cacert, "--silent", "--show-error", "--no-buffer",
            "--max-time", "15", "-H", "authorization: Bearer sk-test-token",
            "-H", "x-api-key: key-stream", "-H", "accept: text/event-stream",
            "-H", "content-type: application/json", "--data-binary", MESSAGE_JSON,
            "-w", "\n__STATUS__:%{http_code} __CTYPE__:%{content_type}\n",
        ])
        .arg(format!("{base}/v1/messages?stream=true"))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let reader = tokio::task::spawn_blocking(move || {
        let (mut collected, mut buf) = (Vec::new(), [0u8; 4096]);
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 { break; }
            collected.extend_from_slice(&buf[..n]);
            let _ = chunk_tx.send(buf[..n].to_vec());
        }
        (collected, child.wait().unwrap())
    });

    let mut received = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !received.windows(b"message_start".len()).any(|w| w == b"message_start") {
            match chunk_rx.recv().await {
                Some(chunk) => received.extend_from_slice(&chunk),
                None => break,
            }
        }
    })
    .await
    .expect("first SSE event did not arrive while upstream held second event");
    let early = String::from_utf8_lossy(&received);
    assert!(early.contains("message_start") && !early.contains("message_stop"));

    release_second_event.wait().await;
    let (collected, status) = tokio::time::timeout(Duration::from_secs(10), reader).await.unwrap().unwrap();
    assert!(status.success());
    let streamed = String::from_utf8_lossy(&collected);
    assert!(streamed.find("message_start").unwrap() < streamed.find("message_stop").unwrap());
    assert!(streamed.contains("__STATUS__:200") && streamed.contains("__CTYPE__:text/event-stream"));

    upstream_task.abort();
    let _ = upstream_task.await;
    for _ in 0..2 {
        let out = run_curl(post_args("key-401")).await;
        assert!(out.status.success());
        let (head, body) = split_http_response(&out.stdout);
        assert!(head.starts_with("HTTP/1.1 502"), "{head}");
        assert!(String::from_utf8_lossy(&body).contains("Bad Gateway"));
    }
    assert!(manager.get_state().unwrap().running);
    tokio::net::TcpStream::connect(listen_addr).await.unwrap();

    let stopped = manager.stop_and_save(None).await.unwrap();
    assert!(!stopped.running);
    assert!(tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(listen_addr)).await.unwrap().is_err());
    assert_eq!(manager.get_state().unwrap().requests_total, 5);
}

#[test]
fn test_bind_errors_name_the_port_and_explain_access_denied() {
    let generic = std::io::Error::from(std::io::ErrorKind::AddrInUse);
    let message = describe_bind_error("0.0.0.0:443", &generic);
    assert!(message.contains("0.0.0.0:443") && !message.contains("excluded port range"));

    #[cfg(windows)]
    let code = 10013;
    #[cfg(not(windows))]
    let code = libc::EACCES;
    let message = describe_bind_error("0.0.0.0:8444", &std::io::Error::from_raw_os_error(code));
    for expected in ["0.0.0.0:8444", "port 8444", "reserved", "excluded port range"] {
        assert!(message.contains(expected), "{message}");
    }
}

#[test]
fn test_saved_proxy_config_survives_gui_store_rewrite_and_kernel_regeneration() {
    let config = test_saved_proxy_config();
    let home = TempDir::new("cpa-gui-reverse-proxy-persist");
    let gui_config_path = home.0.join("config.toml");

    let saved = attach_saved_proxy_config(config.clone(), &home.0).unwrap();
    assert_eq!(saved.reverse_proxy.as_ref(), Some(&config));
    let loaded: ecpa_core::GuiConfigFile = toml::from_str(&std::fs::read_to_string(&gui_config_path).unwrap()).unwrap();
    assert_eq!(loaded.reverse_proxy.as_ref(), Some(&config));

    let mut unrelated = loaded.clone();
    unrelated.port = 9123;
    ecpa_core::core_config::write_gui_config_to_path(&unrelated, &gui_config_path).unwrap();
    let after_unrelated = std::fs::read_to_string(&gui_config_path).unwrap();
    assert!(after_unrelated.contains("[reverse-proxy]"));
    let reloaded: ecpa_core::GuiConfigFile = toml::from_str(&after_unrelated).unwrap();
    assert_eq!(reloaded.port, 9123);
    assert_eq!(reloaded.reverse_proxy.as_ref(), Some(&config));

    let template = "config-version: 8\nserver: {host: 0.0.0.0, port: 8317}\n";
    let current = format!(
        "{template}reverse-proxy:\n  enabled: true\n  listen-host: 0.0.0.0\n  listen-port: 443\n  target-port: 8258\n  cert-path: /tls/cert.pem\n  key-path: /tls/key.pem\n"
    );
    let regenerated = ecpa_core::core_config::merge_core_config_yaml(template, Some(&current), &loaded).unwrap();
    let stripped = ecpa_core::core_config::remove_core_yaml_section(&regenerated, "reverse-proxy").unwrap().unwrap();
    assert!(!stripped.contains("reverse-proxy"));
    let mut document: serde_norway::Value = serde_norway::from_str(&stripped).unwrap();
    assert!(read_proxy_config_document(&document).unwrap().is_none());
    assert!(prepare_core_start(&mut document, loaded.reverse_proxy.as_ref()).unwrap());
    assert_eq!(document["server"]["host"].as_str(), Some("127.0.0.1"));
    assert!(document.get("reverse-proxy").is_none());

    assert_eq!(read_gui_proxy_config_at(&home.0).unwrap(), Some(config));
    let mut cleared = reloaded;
    cleared.reverse_proxy = None;
    ecpa_core::core_config::write_gui_config_to_path(&cleared, &gui_config_path).unwrap();
    assert!(!std::fs::read_to_string(&gui_config_path).unwrap().contains("reverse-proxy"));
}

#[test]
fn test_saved_proxy_config_survives_whole_file_gui_settings_update() {
    let config = test_saved_proxy_config();
    let home = TempDir::new("cpa-gui-reverse-proxy-gui-state");
    let gui_config_path = home.0.join("config.toml");

    let saved = attach_saved_proxy_config(config.clone(), &home.0).unwrap();
    let in_memory = ecpa_core::GuiConfigState::new(saved);
    in_memory.update(|g| { g.port = 9123; Ok(()) }).unwrap();
    ecpa_core::core_config::write_gui_config_to_path(&in_memory.snapshot().unwrap(), &gui_config_path).unwrap();

    let stored = std::fs::read_to_string(&gui_config_path).unwrap();
    for field in [
        "[reverse-proxy]", "enabled = true", "listen-host = \"0.0.0.0\"", "listen-port = 443",
        "target-port = 8258", "cert-path = \"/tls/cert.pem\"", "key-path = \"/tls/key.pem\"",
    ] {
        assert!(stored.contains(field), "missing {field} in {stored}");
    }
    let reloaded: ecpa_core::GuiConfigFile = toml::from_str(&stored).unwrap();
    assert_eq!(reloaded.port, 9123);
    assert_eq!(reloaded.reverse_proxy.as_ref(), Some(&config));
    assert_eq!(read_gui_proxy_config_at(&home.0).unwrap(), Some(config));
}

#[test]
fn test_proxy_config_legacy_section_reads_paths_and_removal_keeps_other_fields() {
    let config = ReverseProxyConfig {
        enabled: true,
        listen_host: "0.0.0.0".to_string(),
        listen_port: 8443,
        target_port: 8317,
        cert_path: r"C:\TLS files\cert.pem".to_string(),
        key_path: r"C:\TLS files\key.pem".to_string(),
    };
    let value = serde_norway::to_value(&config).unwrap();
    for source in ["# keep\nport: 12345\n", "# keep\nconfig-version: 8\nserver:\n  port: 12345\n"] {
        let saved = ecpa_core::core_config::patch_core_yaml_document(source, |doc| {
            ecpa_core::core_config::set_core_yaml_path_value(doc, &["reverse-proxy"], value.clone())
        })
        .unwrap()
        .unwrap();
        assert!(saved.contains("# keep"));
        let doc: serde_norway::Value = serde_norway::from_str(&saved).unwrap();
        assert_eq!(configured_core_port(&doc).unwrap(), Some(12345));
        assert_eq!(read_proxy_config_document(&doc).unwrap(), Some(config.clone()));

        let removed = ecpa_core::core_config::remove_core_yaml_section(&saved, "reverse-proxy").unwrap().unwrap();
        assert!(removed.contains("# keep"));
        let doc: serde_norway::Value = serde_norway::from_str(&removed).unwrap();
        assert!(read_proxy_config_document(&doc).unwrap().is_none());
        assert_eq!(configured_core_port(&doc).unwrap(), Some(12345));
        assert!(ecpa_core::core_config::remove_core_yaml_section(&removed, "reverse-proxy").unwrap().is_none());
    }
}

#[test]
fn test_legacy_kernel_proxy_config_migrates_into_gui_config() {
    let config = test_saved_proxy_config();
    let (home, gui_path, kernel_dir, kernel_path) =
        setup_migration_fixture("cpa-gui-reverse-proxy-migrate", 443, "# keep\n");

    assert_eq!(read_kernel_proxy_config_at(&kernel_path).unwrap(), Some(config.clone()));
    migrate_proxy_config_from_kernel_at(&home.0, &kernel_dir, None).unwrap();
    let stored = std::fs::read_to_string(&gui_path).unwrap();
    let migrated: ecpa_core::GuiConfigFile = toml::from_str(&stored).unwrap();
    assert_eq!(migrated.reverse_proxy.as_ref(), Some(&config));
    assert_eq!(read_gui_proxy_config_at(&home.0).unwrap(), Some(config));
    let kernel = std::fs::read_to_string(&kernel_path).unwrap();
    assert!(!kernel.contains("reverse-proxy") && kernel.contains("config-version: 8") && kernel.contains("port: 8317"));

    migrate_proxy_config_from_kernel_at(&home.0, &kernel_dir, None).unwrap();
    assert_eq!(std::fs::read_to_string(&kernel_path).unwrap(), kernel);
    assert_eq!(std::fs::read_to_string(&gui_path).unwrap(), stored);
}

#[test]
fn test_legacy_kernel_proxy_config_survives_a_failed_migration() {
    let config = test_saved_proxy_config();
    let (home, gui_path, kernel_dir, kernel_path) =
        setup_migration_fixture("cpa-gui-reverse-proxy-migrate-fail", 443, "");
    let kernel = std::fs::read_to_string(&kernel_path).unwrap();

    std::fs::write(&gui_path, "port = 0\n").unwrap();
    migrate_proxy_config_from_kernel_at(&home.0, &kernel_dir, None).unwrap_err();
    assert_eq!(std::fs::read_to_string(&kernel_path).unwrap(), kernel);
    assert_eq!(read_kernel_proxy_config_at(&kernel_path).unwrap(), Some(config.clone()));

    std::fs::write(&gui_path, "").unwrap();
    migrate_proxy_config_from_kernel_at(&home.0, &kernel_dir, None).unwrap();
    assert_eq!(read_gui_proxy_config_at(&home.0).unwrap(), Some(config));
    let kernel = std::fs::read_to_string(&kernel_path).unwrap();
    assert!(!kernel.contains("reverse-proxy") && kernel.contains("port: 8317"));
}

#[test]
fn test_legacy_kernel_proxy_config_survives_the_startup_settings_save() {
    let mut config = test_saved_proxy_config();
    config.listen_port = 18443;
    let (home, gui_path, kernel_dir, kernel_path) =
        setup_migration_fixture("cpa-gui-reverse-proxy-migrate-startup", 18443, "");
    std::fs::write(&gui_path, "run-on-startup = false\nport = 9123\n").unwrap();

    let loaded: ecpa_core::GuiConfigFile = toml::from_str(&std::fs::read_to_string(&gui_path).unwrap()).unwrap();
    let in_memory = ecpa_core::GuiConfigState::new(loaded);
    assert!(in_memory.snapshot().unwrap().reverse_proxy.is_none());

    migrate_proxy_config_from_kernel_at(&home.0, &kernel_dir, Some(&in_memory)).unwrap();
    let snapshot = in_memory.set_run_on_startup(true).unwrap();
    ecpa_core::core_config::write_gui_config_to_path(&snapshot, &gui_path).unwrap();

    let stored = std::fs::read_to_string(&gui_path).unwrap();
    for field in [
        "[reverse-proxy]", "enabled = true", "listen-host = \"0.0.0.0\"", "listen-port = 18443",
        "target-port = 8258", "cert-path = \"/tls/cert.pem\"", "key-path = \"/tls/key.pem\"",
    ] {
        assert!(stored.contains(field), "missing {field} in {stored}");
    }
    let reloaded: ecpa_core::GuiConfigFile = toml::from_str(&stored).unwrap();
    assert_eq!(reloaded.reverse_proxy.as_ref(), Some(&config));
    assert_eq!(in_memory.snapshot().unwrap().reverse_proxy.as_ref(), Some(&config));
    assert!(reloaded.port == 9123 && reloaded.run_on_startup);
    assert!(!std::fs::read_to_string(&kernel_path).unwrap().contains("reverse-proxy"));
}

#[test]
fn test_target_url_construction() {
    for (port, raw, expected) in [
        (8317, "/", "http://127.0.0.1:8317/"),
        (8317, "/v1/chat/completions", "http://127.0.0.1:8317/v1/chat/completions"),
        (8317, "/v1/models?stream=true&limit=10", "http://127.0.0.1:8317/v1/models?stream=true&limit=10"),
        (9000, "https://custom.domain.org:8443/api/v1/resource?a=1", "http://127.0.0.1:9000/api/v1/resource?a=1"),
        (8317, "http://localhost:443/health", "http://127.0.0.1:8317/health"),
    ] {
        assert_eq!(build_target_url(port, &raw.parse().unwrap()).unwrap(), expected);
    }
}

#[test]
fn test_hop_by_hop_stripping() {
    let mut headers = HeaderMap::new();
    headers.insert(CONNECTION, HeaderValue::from_static("keep-alive, X-Hop-Custom"));
    for (k, v) in [
        ("keep-alive", "timeout=5"),
        ("transfer-encoding", "chunked"),
        ("upgrade", "websocket"),
        ("proxy-connection", "keep-alive"),
        ("proxy-authenticate", "Basic"),
        ("proxy-authorization", "Bearer token"),
        ("x-hop-custom", "drop-me"),
        ("content-type", "application/json"),
    ] {
        headers.insert(HeaderName::from_static(k), HeaderValue::from_static(v));
    }

    let dropped = [
        "connection", "keep-alive", "transfer-encoding", "upgrade",
        "proxy-connection", "proxy-authenticate", "proxy-authorization", "x-hop-custom",
    ];
    for result in [prepare_forwarded_headers(&headers, "192.168.1.100"), prepare_response_headers(&headers)] {
        for key in dropped {
            assert!(!result.contains_key(key), "key={key}");
        }
        assert_eq!(result.get("content-type").unwrap(), "application/json");
    }
}

#[test]
fn test_header_override_and_drop_logic() {
    let mut headers = HeaderMap::new();
    for (k, v) in [
        ("x-forwarded-for", "10.0.0.1, 10.0.0.2"),
        ("x-forwarded-proto", "http"),
        ("authorization", "Bearer token-abc"),
        ("user-agent", "cpa-client/1.0"),
    ] {
        headers.insert(HeaderName::from_static(k), HeaderValue::from_static(v));
    }
    let forwarded = prepare_forwarded_headers(&headers, "203.0.113.195");
    assert_eq!(forwarded.get("x-forwarded-for").unwrap(), "203.0.113.195");
    assert_eq!(forwarded.get("x-forwarded-proto").unwrap(), "https");
    assert_eq!(forwarded.get("authorization").unwrap(), "Bearer token-abc");
    assert_eq!(forwarded.get("user-agent").unwrap(), "cpa-client/1.0");
}

#[test]
fn test_config_validation_allows_ephemeral_listen_port_and_auto_target() {
    let valid = test_saved_proxy_config();
    assert!(validate_config(&valid).is_ok());
    assert!(validate_config(&ReverseProxyConfig { listen_port: 0, ..valid.clone() }).is_ok());
    assert!(validate_config(&ReverseProxyConfig { target_port: 0, ..valid.clone() }).is_ok());
    for bad in [
        ReverseProxyConfig { listen_host: "".into(), ..valid.clone() },
        ReverseProxyConfig { listen_host: "   ".into(), ..valid.clone() },
        ReverseProxyConfig { cert_path: "".into(), ..valid.clone() },
        ReverseProxyConfig { cert_path: "  ".into(), ..valid.clone() },
        ReverseProxyConfig { key_path: "".into(), ..valid.clone() },
        ReverseProxyConfig { key_path: "  ".into(), ..valid },
    ] {
        assert!(validate_config(&bad).is_err());
    }
}

#[test]
fn test_normalize_and_validate_custom_listen_host() {
    let normalized = normalize_proxy_config(ReverseProxyConfig {
        enabled: true,
        listen_host: "  ".into(),
        listen_port: 8443,
        target_port: 8317,
        cert_path: " /tmp/cert.pem ".into(),
        key_path: " /tmp/key.pem ".into(),
    });
    assert_eq!(normalized.listen_host, "0.0.0.0");
    assert_eq!(normalized.cert_path, "/tmp/cert.pem");
    assert_eq!(normalized.key_path, "/tmp/key.pem");
    assert!(validate_config(&normalized).is_ok());

    let ipv6 = normalize_proxy_config(ReverseProxyConfig { listen_host: " [::1] ".into(), ..normalized.clone() });
    assert_eq!(ipv6.listen_host, "::1");
    assert!(validate_config(&ipv6).is_ok());
    assert_eq!(format_bind_addr(&ipv6.listen_host, 8443), "[::1]:8443");

    let lan = normalize_proxy_config(ReverseProxyConfig { listen_host: "192.168.100.100".into(), ..normalized.clone() });
    assert_eq!(lan.listen_host, "192.168.100.100");
    assert!(validate_config(&lan).is_ok());
    assert!(validate_config(&ReverseProxyConfig { listen_host: "192.168.1.2:443".into(), ..normalized }).is_err());
}

#[test]
fn test_config_validation_missing_or_invalid_files() {
    let cfg = ReverseProxyConfig {
        cert_path: "/nonexistent/path/to/cert.pem".into(),
        key_path: "/nonexistent/path/to/key.pem".into(),
        ..test_saved_proxy_config()
    };
    assert!(load_tls_config(&cfg).unwrap_err().contains("Certificate file does not exist"));
}

#[tokio::test]
async fn test_full_reverse_proxy_flow() {
    let temp_dir = TempDir::new("cpa_test_proxy");
    let cert_file = temp_dir.0.join("test_cert.pem");
    let key_file = temp_dir.0.join("test_key.pem");
    std::fs::write(&cert_file, concat!(
        "-----BEGIN CERTIFICATE-----\n",
        "MIIBfjCCASOgAwIBAgIUeH2i9sol4tHt/nKfVZWquQTtj7IwCgYIKoZIzj0EAwIw\n",
        "FDESMBAGA1UEAwwJMTI3LjAuMC4xMB4XDTI2MTEwNDA2MzAwNFoXDTM2MTEwMTA2\n",
        "MzAwNFowFDESMBAGA1UEAwwJMTI3LjAuMC4xMFkwEwYHKoZIzj0CAQYIKoZIzj0D\n",
        "AQcDQgAEppwE/9ezPY/zBzKXW5eXhCnwUraONa2YKaOYxojm+DWWRLmamnafDWba\n",
        "anN76LGQ96ClJe31yZg5SMAVxJGbRaNTMFEwHQYDVR0OBBYEFMFDe2nWoqboK0It\n",
        "0DjJ1DfYqYNIMB8GA1UdIwQYMBaAFMFDe2nWoqboK0It0DjJ1DfYqYNIMA8GA1Ud\n",
        "EwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSQAwRgIhAPv6KkgHo+YplWawXtbpAwde\n",
        "7raXVCxwd4it/8Vh818hAiEAk9SeJ/Ozz8DunoT6hyO4X1XCARYRVwoJZTCWYkwI\n",
        "wJ4=\n",
        "-----END CERTIFICATE-----\n"
    )).unwrap();
    std::fs::write(&key_file, concat!(
        "-----BEGIN PRIVATE KEY-----\n",
        "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg9g2Sc0UuBLZYQ7pQ\n",
        "nXgPnQEdnTr6ot4tkIYGgP5YjAKhRANCAASmnAT/17M9j/MHMpdbl5eEKfBSto41\n",
        "rZgpo5jGiOb4NZZEuZqadp8NZtpqc3vosZD3oKUl7fXJmDlIwBXEkZtF\n",
        "-----END PRIVATE KEY-----\n"
    )).unwrap();

    let mock_backend = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = mock_backend.local_addr().unwrap().port();
    let backend_task = tokio::spawn(async move {
        let (stream, _) = mock_backend.accept().await.unwrap();
        let service = hyper::service::service_fn(|req: hyper::Request<hyper::body::Incoming>| async move {
            assert_eq!(req.headers()["x-forwarded-proto"], "https");
            assert_eq!(req.headers()["x-forwarded-for"], "127.0.0.1");
            assert!(!req.headers().contains_key("connection") && !req.headers().contains_key("proxy-authorization"));
            assert_eq!(req.headers()["authorization"], "Bearer secret-token");
            assert_eq!(req.into_body().collect().await.unwrap().to_bytes(), Bytes::from("ping from client"));
            Ok::<_, std::convert::Infallible>(
                hyper::Response::builder()
                    .status(StatusCode::OK)
                    .header("x-backend-handled", "true")
                    .header(hyper::header::CONNECTION, "close")
                    .body(Full::new(Bytes::from("pong from backend")).boxed())
                    .unwrap(),
            )
        });
        hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service).await.unwrap();
    });

    let proxy_port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let manager = ReverseProxyManagerState::new();
    let config = ReverseProxyConfig {
        enabled: true,
        listen_host: "127.0.0.1".into(),
        listen_port: proxy_port,
        target_port,
        cert_path: cert_file.to_str().unwrap().into(),
        key_path: key_file.to_str().unwrap().into(),
    };

    let disabled = ReverseProxyConfig { enabled: false, ..config.clone() };
    let state = manager.apply(disabled.clone(), None).await.unwrap();
    assert!(!state.running && state.config == Some(disabled));
    let state = manager.apply(config.clone(), None).await.unwrap();
    assert!(state.running && state.listening == Some(format!("127.0.0.1:{proxy_port}")) && state.target == Some(format!("127.0.0.1:{target_port}")));

    let conflict_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let conflicting = ReverseProxyManagerState::new();
    let error = conflicting.start(ReverseProxyConfig { listen_port: conflict_listener.local_addr().unwrap().port(), ..config.clone() }, None).await.unwrap_err();
    assert!(error.contains("Failed to bind listener"));
    let failed = conflicting.get_state().unwrap();
    assert!(!failed.running && failed.listening.is_none() && failed.target.is_none() && failed.error == Some(error));
    assert!(conflicting.inner.lock().unwrap().server_task.is_none());
    assert!(!manager.inner.lock().unwrap().server_task.as_ref().unwrap().is_finished());

    manager.inner.lock().unwrap().error = Some(format!("Failed to bind listener on 127.0.0.1:{proxy_port}: address in use"));
    let state = manager.apply(config.clone(), None).await.unwrap();
    assert!(state.running && state.error.is_none());

    let error = conflicting.apply(config.clone(), None).await.unwrap_err();
    assert!(error.contains("Failed to bind listener"));
    let failed = conflicting.get_state().unwrap();
    assert!(!failed.running && failed.listening.is_none() && failed.error == Some(error));

    let resp = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap()
        .post(format!("https://127.0.0.1:{proxy_port}/api/test"))
        .header("X-Forwarded-For", "spoofed.ip")
        .header("X-Forwarded-Proto", "http")
        .header("Proxy-Authorization", "Basic 123")
        .header("Authorization", "Bearer secret-token")
        .body("ping from client")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    assert_eq!(resp.headers()["x-backend-handled"], "true");
    assert_eq!(resp.text().await.unwrap(), "pong from backend");

    let state = manager.stop().await.unwrap();
    assert!(!state.running && state.listening.is_none() && state.target.is_none() && state.requests_total == 1);
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", proxy_port)).await.is_err());
    let _ = backend_task.await;
}

#[tokio::test]
async fn test_failed_apply_preserves_running_runtime_and_allows_reapply() {
    let temp_dir = TempDir::new("cpa_test_proxy_preserve");
    let cert_file = temp_dir.0.join("test_cert.pem");
    let key_file = temp_dir.0.join("test_key.pem");
    std::fs::write(&cert_file, concat!(
        "-----BEGIN CERTIFICATE-----\n",
        "MIIBfjCCASOgAwIBAgIUeH2i9sol4tHt/nKfVZWquQTtj7IwCgYIKoZIzj0EAwIw\n",
        "FDESMBAGA1UEAwwJMTI3LjAuMC4xMB4XDTI2MTEwNDA2MzAwNFoXDTM2MTEwMTA2\n",
        "MzAwNFowFDESMBAGA1UEAwwJMTI3LjAuMC4xMFkwEwYHKoZIzj0CAQYIKoZIzj0D\n",
        "AQcDQgAEppwE/9ezPY/zBzKXW5eXhCnwUraONa2YKaOYxojm+DWWRLmamnafDWba\n",
        "anN76LGQ96ClJe31yZg5SMAVxJGbRaNTMFEwHQYDVR0OBBYEFMFDe2nWoqboK0It\n",
        "0DjJ1DfYqYNIMB8GA1UdIwQYMBaAFMFDe2nWoqboK0It0DjJ1DfYqYNIMA8GA1Ud\n",
        "EwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSQAwRgIhAPv6KkgHo+YplWawXtbpAwde\n",
        "7raXVCxwd4it/8Vh818hAiEAk9SeJ/Ozz8DunoT6hyO4X1XCARYRVwoJZTCWYkwI\n",
        "wJ4=\n",
        "-----END CERTIFICATE-----\n"
    )).unwrap();
    std::fs::write(&key_file, concat!(
        "-----BEGIN PRIVATE KEY-----\n",
        "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg9g2Sc0UuBLZYQ7pQ\n",
        "nXgPnQEdnTr6ot4tkIYGgP5YjAKhRANCAASmnAT/17M9j/MHMpdbl5eEKfBSto41\n",
        "rZgpo5jGiOb4NZZEuZqadp8NZtpqc3vosZD3oKUl7fXJmDlIwBXEkZtF\n",
        "-----END PRIVATE KEY-----\n"
    )).unwrap();

    let proxy_port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let manager = ReverseProxyManagerState::new();
    let valid_config = ReverseProxyConfig {
        enabled: true,
        listen_host: "127.0.0.1".into(),
        listen_port: proxy_port,
        target_port: 8317,
        cert_path: cert_file.to_str().unwrap().into(),
        key_path: key_file.to_str().unwrap().into(),
    };

    let started = manager.apply(valid_config.clone(), None).await.unwrap();
    assert!(started.running && started.listening == Some(format!("127.0.0.1:{proxy_port}")));

    // Applying an invalid config must fail while keeping the live server state intact.
    let bad_config = ReverseProxyConfig {
        cert_path: "/nonexistent/missing_cert.pem".into(),
        ..valid_config.clone()
    };
    let err = manager.apply(bad_config, None).await.unwrap_err();
    assert!(err.contains("Certificate file does not exist"));

    let after_fail = manager.get_state().unwrap();
    assert!(after_fail.running, "live proxy must remain marked running after failed apply");
    assert_eq!(after_fail.listening, Some(format!("127.0.0.1:{proxy_port}")));
    assert_eq!(after_fail.target, Some("127.0.0.1:8317".into()));
    assert_eq!(after_fail.error, Some(err));

    // Re-applying the valid config must reuse the live listener instead of failing with AddrInUse.
    let reapplied = manager.apply(valid_config, None).await.unwrap();
    assert!(reapplied.running && reapplied.error.is_none());

    let stopped = manager.stop().await.unwrap();
    assert!(!stopped.running && stopped.listening.is_none());
}

#[tokio::test]
async fn test_manager_lifecycle() {
    let manager = ReverseProxyManagerState::new();
    let state = manager.get_state().unwrap();
    assert!(!state.running && state.listening.is_none() && state.target.is_none() && state.requests_total == 0 && state.error.is_none());
    assert!(!manager.stop().await.unwrap().running);

    let cfg = ReverseProxyConfig { enabled: false, ..test_saved_proxy_config() };
    assert!(!manager.apply(cfg, None).await.unwrap().running);

    let bad = ReverseProxyConfig {
        cert_path: "/tmp/nonexistent_cert.pem".into(),
        key_path: "/tmp/nonexistent_key.pem".into(),
        ..test_saved_proxy_config()
    };
    assert!(manager.apply(bad, None).await.is_err());
    let state = manager.get_state().unwrap();
    assert!(!state.running && state.listening.is_none() && state.target.is_none());
    assert!(state.error.unwrap().contains("Certificate file does not exist"));
    assert!(manager.inner.lock().unwrap().server_task.is_none());
}

#[test]
fn test_hardening_already_correct_document_is_idempotent() {
    for (yaml, v8) in [
        ("host: \"127.0.0.1\"\ntrusted-proxies:\n  - \"127.0.0.1\"\nport: 8317\n", false),
        ("config-version: 8\nserver:\n  host: \"127.0.0.1\"\n  trusted-proxies:\n    - \"127.0.0.1\"\n  port: 8317\n", true),
    ] {
        let mut doc: serde_norway::Value = serde_norway::from_str(yaml).unwrap();
        assert!(!harden_core_config_document(&mut doc).unwrap());
        let section = if v8 { &doc["server"] } else { &doc };
        assert_eq!(section["host"].as_str(), Some("127.0.0.1"));
        let proxies = section["trusted-proxies"].as_sequence().unwrap();
        assert_eq!(proxies.len(), 1);
        assert_eq!(proxies[0].as_str(), Some("127.0.0.1"));
    }
}

#[test]
fn test_hardening_legacy_vs_v8_document_layout() {
    for (yaml, v8) in [
        ("host: \"0.0.0.0\"\nport: 8317\n", false),
        ("config-version: 8\nserver:\n  host: \"0.0.0.0\"\n  port: 8317\n", true),
    ] {
        let mut doc: serde_norway::Value = serde_norway::from_str(yaml).unwrap();
        assert!(harden_core_config_document(&mut doc).unwrap());
        let section = if v8 { &doc["server"] } else { &doc };
        assert_eq!(section["host"].as_str(), Some("127.0.0.1"));
        let proxies = section["trusted-proxies"].as_sequence().unwrap();
        assert_eq!(proxies.len(), 1);
        assert_eq!(proxies[0].as_str(), Some("127.0.0.1"));
        assert!(doc.get(if v8 { "host" } else { "server" }).is_none());
    }
}

#[test]
fn test_hardening_preserves_existing_trusted_proxies_no_duplicate() {
    for (yaml, v8, expected) in [
        (
            "config-version: 8\nserver:\n  host: \"0.0.0.0\"\n  trusted-proxies:\n    - \"10.0.0.1\"\n    - \"192.168.1.50\"\n",
            true,
            vec!["10.0.0.1", "192.168.1.50", "127.0.0.1"],
        ),
        (
            "host: \"127.0.0.1\"\ntrusted-proxies:\n  - \"172.16.0.1\"\n",
            false,
            vec!["172.16.0.1", "127.0.0.1"],
        ),
    ] {
        let mut doc: serde_norway::Value = serde_norway::from_str(yaml).unwrap();
        assert!(harden_core_config_document(&mut doc).unwrap());
        let section = if v8 { &doc["server"] } else { &doc };
        let actual: Vec<_> = section["trusted-proxies"].as_sequence().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert_eq!(actual, expected);
        assert!(!harden_core_config_document(&mut doc).unwrap());
    }
}

#[test]
fn test_read_core_hardening_truth_table() {
    for (yaml, loopback, trusted) in [
        ("config-version: 8\nserver:\n  host: \"127.0.0.1\"\n  trusted-proxies: [\"10.0.0.1\", \"127.0.0.1\"]\n", true, true),
        ("host: \"127.0.0.1\"\ntrusted-proxies: [\"127.0.0.1\"]\n", true, true),
        ("config-version: 8\nserver:\n  host: \"0.0.0.0\"\n  trusted-proxies: [\"127.0.0.1\"]\n", false, true),
        ("config-version: 8\nserver:\n  host: \"127.0.0.1\"\n", true, false),
        ("config-version: 8\nserver:\n  host: \"127.0.0.1\"\n  trusted-proxies: [\"10.0.0.1\"]\n", true, false),
        ("config-version: 8\nserver:\n  host: \"0.0.0.0\"\n  trusted-proxies: [\"10.0.0.1\"]\n", false, false),
    ] {
        let h = read_core_hardening(&serde_norway::from_str(yaml).unwrap());
        assert_eq!((h.loopback_bind, h.trusted_proxies, h.restart_required), (loopback, trusted, false), "yaml={yaml}");
    }
    let h = read_core_hardening(&serde_norway::Value::Null);
    assert_eq!((h.loopback_bind, h.trusted_proxies, h.restart_required), (false, false, false));
}

#[tokio::test]
async fn test_reverse_proxy_get_state_preserves_restart_required() {
    let _test_guard = INSTALLED_CONFIG_TEST_LOCK.lock().await;
    for expected in [true, false] {
        let app = ecpa_core::runtime::AppHandle::mock();
        let manager = ReverseProxyManagerState::new();
        manager.inner.lock().unwrap().hardening.restart_required = expected;
        app.manage(manager);
        app.manage(ecpa_core::GuiConfigState::new(ecpa_core::GuiConfigFile::default()));
        let res = reverse_proxy_get_state(
            app.state::<ReverseProxyManagerState>(),
            app.state::<ecpa_core::GuiConfigState>(),
        )
        .await
        .unwrap();
        assert_eq!(res.hardening.restart_required, expected);
    }
}
