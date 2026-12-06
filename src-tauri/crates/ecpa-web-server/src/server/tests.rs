use super::*;
use crate::auth::hash_password;
use crate::config::{
    WebUiFileConfig, DEFAULT_SESSION_TTL_HOURS, DEFAULT_WEB_HOST, DEFAULT_WEB_PORT,
};
use std::time::{SystemTime, UNIX_EPOCH};

struct TestShellServices;

impl AppShellServices for TestShellServices {
    fn try_run_helper_subcommand(&self) -> Option<i32> {
        None
    }

    fn bootstrap_core_states(
        &self,
        app: &CoreAppHandle,
        instance_guard: ecpa_core::AppInstanceGuard,
    ) -> Result<ecpa_core::CoreBootstrap, String> {
        ecpa_core::bootstrap_core_states(app, instance_guard)
    }

    fn start_local_background_services(
        &self,
        _app: &CoreAppHandle,
        _switch_start: bool,
        _portable_update_ack: Option<PathBuf>,
    ) {
    }

    fn start_remote_background_services(
        &self,
        _app: &CoreAppHandle,
        _portable_update_ack: Option<&Path>,
    ) -> Result<(), String> {
        Ok(())
    }

    fn shutdown_core_services(&self, _app: &CoreAppHandle, _remote_launch: bool) {}

    fn dispatch_rpc(
        &self,
        app: CoreAppHandle,
        command: String,
        args: Value,
    ) -> ecpa_core::runtime::RpcFuture {
        match command.as_str() {
            "get_runtime_capabilities" => {
                ecpa_core::runtime::__ecpa_rpc_get_runtime_capabilities(app, args)
            }
            "clear_core_management_secret_key" => {
                ecpa_core::core_config::commands::__ecpa_rpc_clear_core_management_secret_key(
                    app, args,
                )
            }
            "set_core_management_secret_key" => {
                ecpa_core::core_config::commands::__ecpa_rpc_set_core_management_secret_key(
                    app, args,
                )
            }
            _ => Box::pin(async move { Err(Value::String(format!("Unknown command: {command}"))) }),
        }
    }
}

fn empty_embedded_asset(_path: &str) -> Option<Cow<'static, [u8]>> {
    None
}

fn shared_test_core_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "ecpa-web-shared-server-core-test-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        ecpa_core::set_data_dir_override(dir.clone());
        dir
    })
    .clone()
}

fn test_state_with_host_and_gui(
    host_addr: &str,
    file_config: WebUiFileConfig,
    gui_config: ecpa_core::GuiConfigFile,
) -> (AppState, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "ecpa-web-server-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let _ = shared_test_core_dir();
    let cfg = WebServerConfig {
        host: host_addr.to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: crate::config::SettingSource::Default,
        port_source: crate::config::SettingSource::Default,
        data_dir: dir.clone(),
        password_override: if file_config.password_hash.is_some() {
            None
        } else {
            Some("test-pass-1234".to_string())
        },
        trust_proxy: false,
        trusted_proxy_cidrs: Vec::new(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config,
    };
    let sse_counter = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(WebHostPlatform::new(
        dir.clone(),
        Arc::clone(&sse_counter),
        CancellationToken::new(),
    ));
    let core_app = CoreAppHandle::new(host);
    core_app.manage(ecpa_core::GuiConfigState::new(gui_config));
    let bootstrap = AuthManager::initialize(&cfg).unwrap();
    let runtime = WebServerRuntimeInfo::from(&cfg);
    let state = AppState {
        core_app,
        services: Arc::new(TestShellServices),
        embedded_asset: empty_embedded_asset,
        auth: Arc::new(bootstrap.auth),
        runtime,
        data_dir: dir.clone(),
        static_dir: None,
        active_sse_clients: sse_counter,
        shutdown: CancellationToken::new(),
    };
    (state, dir)
}

fn test_state_with_host(host_addr: &str, file_config: WebUiFileConfig) -> (AppState, PathBuf) {
    test_state_with_host_and_gui(host_addr, file_config, ecpa_core::GuiConfigFile::default())
}

fn test_state_with(file_config: WebUiFileConfig) -> (AppState, PathBuf) {
    test_state_with_host(DEFAULT_WEB_HOST, file_config)
}

fn test_state() -> (AppState, PathBuf) {
    test_state_with(WebUiFileConfig::default())
}

#[tokio::test]
async fn auth_login_rpc_rotation_and_csrf_flow_end_to_end() {
    let (state, dir) = test_state();
    let router = build_router(state);

    // Auth status reports standalone password mode with Cache-Control: no-store
    let status = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/auth/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status.status(), StatusCode::OK);
    assert_eq!(status.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
    let status_body: Value = serde_json::from_slice(
        &axum::body::to_bytes(status.into_body(), 1024 * 64).await.unwrap(),
    )
    .unwrap();
    assert_eq!(status_body["authMode"], "password");
    assert_eq!(status_body["authenticated"], false);

    // Unauthenticated RPC is rejected with 401
    let unauth = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/get_runtime_capabilities")
                .header("x-ecpa-client", "webui")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // Login succeeds and issues HttpOnly SameSite=Strict cookie (remember=true -> 30d)
    let login = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"test-pass-1234","remember":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let set_cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Strict"));
    assert!(set_cookie.contains("Max-Age=2592000"));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

    // Missing X-ECPA-Client header is rejected with 403
    let missing_csrf = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/get_runtime_capabilities")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_csrf.status(), StatusCode::FORBIDDEN);

    // Authenticated RPC with valid CSRF header succeeds
    let ok = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/get_runtime_capabilities")
                .header(header::COOKIE, &cookie_pair)
                .header("x-ecpa-client", "webui")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(ok.into_body(), 1024 * 64).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["ok"], true);
    assert_eq!(json["data"]["mode"], "webui");
    assert_eq!(json["data"]["supportsNativeDialog"], false);

    // Clearing or modifying CPA management key is allowed and does NOT affect WebUI session
    let clear_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/clear_core_management_secret_key")
                .header(header::COOKIE, &cookie_pair)
                .header("x-ecpa-client", "webui")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(clear_resp.status(), StatusCode::OK);
    assert!(clear_resp.headers().get(header::SET_COOKIE).is_none());

    let set_cpa_key_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/set_core_management_secret_key")
                .header(header::COOKIE, &cookie_pair)
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"secretKey":"cpa-only-key-9999"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(set_cpa_key_resp.status(), StatusCode::OK);
    assert!(set_cpa_key_resp.headers().get(header::SET_COOKIE).is_none());

    // Existing WebUI cookie still works after CPA management key changes
    let still_ok = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/get_runtime_capabilities")
                .header(header::COOKIE, &cookie_pair)
                .header("x-ecpa-client", "webui")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(still_ok.status(), StatusCode::OK);

    // Rotating WebUI password via /api/auth/password refreshes caller cookie and invalidates old one
    let rotate_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/password")
                .header(header::COOKIE, &cookie_pair)
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"currentPassword":"test-pass-1234","newPassword":"rotated-new-pass-9999"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rotate_resp.status(), StatusCode::OK);
    let refreshed_cookie = rotate_resp
        .headers()
        .get(header::SET_COOKIE)
        .expect("rotating WebUI password must refresh caller session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    assert_ne!(refreshed_cookie, cookie_pair);

    // Old cookie is immediately rejected
    let old_rejected = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/get_runtime_capabilities")
                .header(header::COOKIE, &cookie_pair)
                .header("x-ecpa-client", "webui")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(old_rejected.status(), StatusCode::UNAUTHORIZED);

    // Refreshed cookie works seamlessly
    let new_ok = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/get_runtime_capabilities")
                .header(header::COOKIE, &refreshed_cookie)
                .header("x-ecpa-client", "webui")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(new_ok.status(), StatusCode::OK);

    // Generic api-call proxy routes are blocked to prevent SSRF
    for blocked_uri in [
        "/v0/management/api-call",
        "/v8/management/requests/api-call",
        "/v8/management/requests/api-call/extra",
    ] {
        let blocked = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(blocked_uri)
                    .header(header::COOKIE, &refreshed_cookie)
                    .header(header::HOST, "127.0.0.1:9317")
                    .header(header::ORIGIN, "http://127.0.0.1:9317")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::FORBIDDEN, "uri={blocked_uri}");
    }

    // Cross-origin mutating management proxy requests are rejected
    let cross_origin = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v8/management/config")
                .header(header::COOKIE, &refreshed_cookie)
                .header(header::HOST, "127.0.0.1:9317")
                .header(header::ORIGIN, "http://evil.example:9317")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), StatusCode::FORBIDDEN);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn standalone_webui_password_is_independent_from_cpa_management_key() {
    let mut file_cfg = WebUiFileConfig::default();
    file_cfg.password_hash = Some(hash_password("standalone-strong-password-42").unwrap());
    let (state, dir) = test_state_with(file_cfg);
    assert_eq!(state.auth.auth_mode_str(), "password");
    let router = build_router(state);

    // CPA default management key must NOT unlock WebUI
    let bad_login = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"123456"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_login.status(), StatusCode::UNAUTHORIZED);

    let good_login = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"standalone-strong-password-42"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(good_login.status(), StatusCode::OK);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn non_loopback_webui_allows_changing_cpa_management_key_freely() {
    let (state, dir) = test_state_with_host("0.0.0.0", WebUiFileConfig::default());
    let router = build_router(state);

    let login = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"test-pass-1234"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie_pair = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let update_cpa = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rpc/set_core_management_secret_key")
                .header(header::COOKIE, &cookie_pair)
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"secretKey":"123456"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(update_cpa.status(), StatusCode::OK);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn webui_network_endpoints_persist_to_config_toml_webui_section() {
    let (state, dir) = test_state();
    let router = build_router(state);

    let login = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"test-pass-1234"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie_pair = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let net_get = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/webui/network")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(net_get.status(), StatusCode::OK);
    let net_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(net_get.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(net_json["data"]["activeHost"], "127.0.0.1");
    assert_eq!(net_json["data"]["activePort"], 9317);
    assert_eq!(net_json["data"]["restartRequired"], false);

    let net_save = router
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/webui/network")
                .header(header::COOKIE, &cookie_pair)
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"host":"0.0.0.0","port":9320}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(net_save.status(), StatusCode::OK);
    let saved_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(net_save.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(saved_json["data"]["savedHost"], "0.0.0.0");
    assert_eq!(saved_json["data"]["savedPort"], 9320);
    assert_eq!(saved_json["data"]["allowLan"], true);
    assert_eq!(saved_json["data"]["restartRequired"], true);
    let persisted =
        crate::config::load_file_config(&dir.join(ecpa_core::GUI_CONFIG_FILE)).unwrap();
    assert_eq!(persisted.host.as_deref(), Some("0.0.0.0"));
    assert_eq!(persisted.port, Some(9320));
    assert!(!dir.join("webui.toml").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn dns_rebinding_requests_without_session_cookie_are_rejected() {
    let (state, dir) = test_state();
    let router = build_router(state);

    for (method, uri, body) in [
        (Method::POST, "/api/rpc/get_runtime_capabilities", ""),
        (Method::GET, "/api/webui/network", ""),
        (
            Method::POST,
            "/api/webui/network",
            r#"{"host":"0.0.0.0","port":9317}"#,
        ),
        (Method::GET, "/api/events", ""),
        (Method::GET, "/v0/management/config", ""),
    ] {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "rebind.attacker.test:9317")
            .header(header::ORIGIN, "http://rebind.attacker.test:9317")
            .header("x-ecpa-client", "webui");
        if !body.is_empty() {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        let resp = router
            .clone()
            .oneshot(builder.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "uri={uri}");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn first_run_auto_generates_password_for_login() {
    let dir = std::env::temp_dir().join(format!(
        "ecpa-web-autogen-server-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let _ = shared_test_core_dir();
    let cfg = WebServerConfig {
        host: "0.0.0.0".to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: crate::config::SettingSource::Default,
        port_source: crate::config::SettingSource::Default,
        data_dir: dir.clone(),
        password_override: None,
        trust_proxy: false,
        trusted_proxy_cidrs: Vec::new(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config: WebUiFileConfig::default(),
    };
    let sse_counter = Arc::new(AtomicUsize::new(0));
    let host = Arc::new(WebHostPlatform::new(
        dir.clone(),
        Arc::clone(&sse_counter),
        CancellationToken::new(),
    ));
    let core_app = CoreAppHandle::new(host);
    core_app.manage(ecpa_core::GuiConfigState::new(
        ecpa_core::GuiConfigFile::default(),
    ));
    let bootstrap = AuthManager::initialize(&cfg).unwrap();
    let generated = bootstrap
        .generated_password
        .clone()
        .expect("first run must generate password");
    let runtime = WebServerRuntimeInfo::from(&cfg);
    let router = build_router(AppState {
        core_app,
        services: Arc::new(TestShellServices),
        embedded_asset: empty_embedded_asset,
        auth: Arc::new(bootstrap.auth),
        runtime,
        data_dir: dir.clone(),
        static_dir: None,
        active_sse_clients: sse_counter,
        shutdown: CancellationToken::new(),
    });

    let login_resp = router
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "password": generated }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn plugin_management_and_core_api_proxy_routes_forward_auth_and_stream_correctly() {
    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_port = mock_listener.local_addr().unwrap().port();
    let mock_origin = format!("http://127.0.0.1:{mock_port}");
    let redirect_target = format!("{mock_origin}/v0/resource/plugins/demo/ui");

    let mock_router = Router::new()
        .route(
            "/v1/models",
            get(|headers: HeaderMap| async move {
                Json(json!({
                    "object": "list",
                    "data": [{ "id": "gpt-test" }],
                    "auth": headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()),
                    "xApiKey": headers.get("x-api-key").and_then(|v| v.to_str().ok()),
                    "hasCookie": headers.contains_key(header::COOKIE),
                    "hasMgmtKey": headers.contains_key("x-management-key"),
                }))
            }),
        )
        .route(
            "/v1/responses",
            post(|headers: HeaderMap, body: axum::body::Bytes| async move {
                Json(json!({
                    "ok": true,
                    "auth": headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()),
                    "body": String::from_utf8_lossy(&body),
                }))
            }),
        )
        .route(
            "/v1beta/models",
            get(|req: Request| async move {
                Json(json!({
                    "models": [{ "name": "models/gemini-test" }],
                    "query": req.uri().query(),
                    "googKey": req.headers().get("x-goog-api-key").and_then(|v| v.to_str().ok()),
                }))
            }),
        )
        .route(
            "/openai/v1/videos/vid_1",
            get(|| async { Json(json!({ "id": "vid_1" })) }),
        )
        .route(
            "/backend-api/codex/responses",
            post(|| async { Json(json!({ "codex": true })) }),
        )
        .route("/healthz", get(|| async { Json(json!({ "status": "ok" })) }))
        .route(
            "/v0/management/plugins/demo/state",
            get(|headers: HeaderMap| async move {
                Json(json!({
                    "auth": headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()),
                    "hasCookie": headers.contains_key(header::COOKIE),
                    "hasMgmtKey": headers.contains_key("x-management-key"),
                }))
            }),
        )
        .route(
            "/v0/management/plugins/demo/events",
            get(|| async move {
                let stream = futures_util::stream::iter(vec![
                    Ok::<_, Infallible>(axum::body::Bytes::from_static(b"data: one\n\n")),
                    Ok::<_, Infallible>(axum::body::Bytes::from_static(b"data: two\n\n")),
                ]);
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/event-stream")
                    .body(Body::from_stream(stream))
                    .unwrap()
            }),
        )
        .route(
            "/v0/resource/plugins/demo/ui",
            get(|headers: HeaderMap| async move {
                assert!(!headers.contains_key(header::COOKIE));
                assert!(!headers.contains_key(header::AUTHORIZATION));
                assert!(!headers.contains_key("x-management-key"));
                Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                    .header(header::CACHE_CONTROL, "public, max-age=60")
                    .header("x-frame-options", "DENY")
                    .header("content-security-policy", "frame-ancestors 'none'")
                    .body(Body::from("<!doctype html><html><head><title>Demo</title></head><body>ok</body></html>"))
                    .unwrap()
            }),
        )
        .route(
            "/v0/resource/plugins/demo/redirect",
            get(move || {
                let location = redirect_target.clone();
                async move {
                    Response::builder()
                        .status(StatusCode::FOUND)
                        .header(header::LOCATION, location)
                        .body(Body::empty())
                        .unwrap()
                }
            }),
        );

    let mock_server = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_router).await;
    });

    let gui_cfg: ecpa_core::GuiConfigFile = toml::from_str(&format!(
        "host = \"127.0.0.1\"\nport = {mock_port}\nmanagement-secret-key = \"real-core-mgmt-key\"\n"
    ))
    .unwrap();
    let (state, dir) =
        test_state_with_host_and_gui(DEFAULT_WEB_HOST, WebUiFileConfig::default(), gui_cfg);
    let router = build_router(state);

    // Unauthenticated /v1/models must be rejected with 401 (never SPA index.html)
    let unauth_models = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_models.status(), StatusCode::UNAUTHORIZED);

    // Login to obtain a WebUI session cookie
    let login = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header("x-ecpa-client", "webui")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"password":"test-pass-1234"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie_pair = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // /v1/models proxies to local CPA and preserves client API-key headers (not management key)
    let models_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .header(header::COOKIE, &cookie_pair)
                .header(header::AUTHORIZATION, "Bearer client-api-key-123")
                .header("x-api-key", "custom-api-key")
                .header("x-management-key", "leaked-key")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(models_resp.status(), StatusCode::OK);
    let models_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(models_resp.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(models_json["data"][0]["id"], "gpt-test");
    assert_eq!(models_json["auth"], "Bearer client-api-key-123");
    assert_eq!(models_json["xApiKey"], "custom-api-key");
    assert_eq!(models_json["hasCookie"], false);
    assert_eq!(models_json["hasMgmtKey"], false);

    // Cross-origin POST to /v1/responses is rejected
    let cross_origin_api = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/responses")
                .header(header::COOKIE, &cookie_pair)
                .header(header::HOST, "127.0.0.1:9317")
                .header(header::ORIGIN, "http://evil.example:9317")
                .body(Body::from(r#"{"model":"gpt-test"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_origin_api.status(), StatusCode::FORBIDDEN);

    // Same-origin POST to /v1/responses succeeds
    let responses_ok = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/responses")
                .header(header::COOKIE, &cookie_pair)
                .header(header::HOST, "127.0.0.1:9317")
                .header(header::ORIGIN, "http://127.0.0.1:9317")
                .header(header::AUTHORIZATION, "Bearer client-api-key-123")
                .body(Body::from(r#"{"model":"gpt-test"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(responses_ok.status(), StatusCode::OK);
    let responses_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(responses_ok.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(responses_json["auth"], "Bearer client-api-key-123");
    assert_eq!(responses_json["body"], r#"{"model":"gpt-test"}"#);

    // Additional CPA API prefixes (/v1beta, /openai/v1, /backend-api/codex, /healthz)
    let v1beta_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1beta/models?key=gem-key")
                .header(header::COOKIE, &cookie_pair)
                .header("x-goog-api-key", "goog-key")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(v1beta_resp.status(), StatusCode::OK);
    let v1beta_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(v1beta_resp.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(v1beta_json["query"], "key=gem-key");
    assert_eq!(v1beta_json["googKey"], "goog-key");

    for (method, uri) in [
        (Method::GET, "/openai/v1/videos/vid_1"),
        (Method::POST, "/backend-api/codex/responses"),
        (Method::GET, "/healthz"),
    ] {
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::COOKIE, &cookie_pair)
                    .header(header::HOST, "127.0.0.1:9317")
                    .header(header::ORIGIN, "http://127.0.0.1:9317")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "uri={uri}");
    }

    // Management proxy replaces caller auth with local CPA management key and strips X-Management-Key
    let mgmt_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v0/management/plugins/demo/state")
                .header(header::COOKIE, &cookie_pair)
                .header(header::AUTHORIZATION, "Bearer webui-session")
                .header("x-management-key", "webui-session")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mgmt_resp.status(), StatusCode::OK);
    let mgmt_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(mgmt_resp.into_body(), 1024 * 64)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(mgmt_json["auth"], "Bearer real-core-mgmt-key");
    assert_eq!(mgmt_json["hasCookie"], false);
    assert_eq!(mgmt_json["hasMgmtKey"], false);

    // SSE responses from plugins stream with no-buffering headers
    let sse_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v0/management/plugins/demo/events")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    assert_eq!(sse_resp.headers().get("x-accel-buffering").unwrap(), "no");
    assert_eq!(
        sse_resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-cache, no-transform"
    );
    let sse_body = axum::body::to_bytes(sse_resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    assert_eq!(sse_body.as_ref(), b"data: one\n\ndata: two\n\n");

    // Plugin HTML resource strips framing headers, avoids duplicate Cache-Control, and injects bootstrap
    let ui_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v0/resource/plugins/demo/ui")
                .header(header::COOKIE, &cookie_pair)
                .header(header::AUTHORIZATION, "Bearer webui-session")
                .header("x-management-key", "webui-session")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ui_resp.status(), StatusCode::OK);
    assert!(ui_resp.headers().get("x-frame-options").is_none());
    assert!(ui_resp.headers().get("content-security-policy").is_none());
    let cc_values: Vec<_> = ui_resp
        .headers()
        .get_all(header::CACHE_CONTROL)
        .iter()
        .collect();
    assert_eq!(cc_values, vec![&HeaderValue::from_static("no-store")]);
    let ui_html = String::from_utf8(
        axum::body::to_bytes(ui_resp.into_body(), 1024 * 64)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(ui_html.contains("<head><script>"));
    assert!(ui_html.contains("apiBase=location.origin"));
    assert!(ui_html.contains("credentials:'same-origin'"));

    // Redirects pointing to local CPA origin are rewritten to relative paths
    let redirect_resp = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v0/resource/plugins/demo/redirect")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(redirect_resp.status(), StatusCode::FOUND);
    assert_eq!(
        redirect_resp.headers().get(header::LOCATION).unwrap(),
        "/v0/resource/plugins/demo/ui"
    );

    // Bare reserved backend prefixes must return 404, never SPA index.html
    for bare in ["/v1", "/v1beta", "/openai/v1", "/backend-api"] {
        let not_found = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(bare)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(not_found.status(), StatusCode::NOT_FOUND, "uri={bare}");
    }

    mock_server.abort();
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn web_host_platform_schedules_reexec_and_cancels_shutdown() {
    let dir = std::env::temp_dir().join(format!(
        "ecpa-web-reexec-host-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let shutdown = CancellationToken::new();
    let host = WebHostPlatform::new(dir.clone(), Arc::new(AtomicUsize::new(0)), shutdown.clone());
    assert!(host.supports_reexec());

    let req = ecpa_core::ReexecRequest {
        executable: PathBuf::from("/opt/ecpa/EasyCLIProxyAPI-web"),
        args: vec!["--port".into(), "9317".into()],
        env_set: vec![(
            ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string(),
            "/tmp/EasyCLIProxyAPI-update-1/update-descriptor.json".into(),
        )],
        env_remove: Vec::new(),
        rollback_descriptor: Some(PathBuf::from(
            "/tmp/EasyCLIProxyAPI-update-1/update-descriptor.json",
        )),
    };
    assert!(host.schedule_reexec(req.clone()));
    assert_eq!(host.take_pending_reexec(), Some(req));
    assert!(host.take_pending_reexec().is_none());

    tokio::time::timeout(Duration::from_secs(2), shutdown.cancelled())
        .await
        .expect("schedule_reexec should trigger shutdown cancellation");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn build_reexec_command_propagates_args_and_env_overrides() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!(
        "ecpa-web-reexec-cmd-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("check-env.sh");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '%s|%s|%s' \"$1\" \"$2\" \"${ECPA_PORTABLE_UPDATE_FINALIZE:-unset}\"\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let set_req = ecpa_core::ReexecRequest {
        executable: script.clone(),
        args: vec!["--host".into(), "127.0.0.1".into()],
        env_set: vec![(
            ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string(),
            "/tmp/EasyCLIProxyAPI-update-x/update-descriptor.json".into(),
        )],
        env_remove: Vec::new(),
        rollback_descriptor: None,
    };
    let output = crate::build_reexec_command(&set_req).output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "--host|127.0.0.1|/tmp/EasyCLIProxyAPI-update-x/update-descriptor.json"
    );

    let clear_req = ecpa_core::ReexecRequest {
        executable: script,
        args: vec!["--host".into(), "127.0.0.1".into()],
        env_set: Vec::new(),
        env_remove: vec![ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string()],
        rollback_descriptor: None,
    };
    let output = crate::build_reexec_command(&clear_req).output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "--host|127.0.0.1|unset"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn serve_http_with_shutdown_bounds_stuck_connections() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/hang",
        get(|| async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            "done"
        }),
    );
    let shutdown = CancellationToken::new();
    let serve_task = tokio::spawn(serve_http_with_shutdown(
        listener,
        router,
        shutdown.clone(),
        Duration::from_millis(200),
    ));

    // Hold an in-flight HTTP request open so graceful shutdown must enforce drain_timeout.
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    use tokio::io::AsyncWriteExt as _;
    stream
        .write_all(b"GET /hang HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    shutdown.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), serve_task)
        .await
        .expect("server shutdown should finish within bounded drain timeout")
        .unwrap();
    assert!(result.is_ok(), "{result:?}");
    drop(stream);
}
