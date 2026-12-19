use super::*;
use crate::auth::hash_password;
use crate::config::{
    WebUiFileConfig, DEFAULT_SESSION_TTL_HOURS, DEFAULT_WEB_HOST, DEFAULT_WEB_PORT,
};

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

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = ecpa_core::unique_test_temp_path(prefix);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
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

fn build_test_state(
    host_addr: &str,
    file_config: WebUiFileConfig,
    gui_config: ecpa_core::GuiConfigFile,
    password_override: Option<&str>,
) -> (AppState, TempDir, Option<String>) {
    let dir = TempDir::new("ecpa-web-server-test");
    let _ = shared_test_core_dir();
    let cfg = WebServerConfig {
        host: host_addr.to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: crate::config::SettingSource::Default,
        port_source: crate::config::SettingSource::Default,
        data_dir: dir.0.clone(),
        password_override: password_override.map(ToString::to_string),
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
        dir.0.clone(),
        Arc::clone(&sse_counter),
        CancellationToken::new(),
    ));
    let core_app = CoreAppHandle::new(host);
    core_app.manage(ecpa_core::GuiConfigState::new(gui_config));
    let bootstrap = AuthManager::initialize(&cfg).unwrap();
    let generated = bootstrap.generated_password;
    let state = AppState {
        core_app,
        services: Arc::new(TestShellServices),
        embedded_asset: empty_embedded_asset,
        auth: Arc::new(bootstrap.auth),
        runtime: WebServerRuntimeInfo::from(&cfg),
        data_dir: dir.0.clone(),
        static_dir: None,
        active_sse_clients: sse_counter,
        shutdown: CancellationToken::new(),
    };
    (state, dir, generated)
}

fn test_state() -> (AppState, TempDir) {
    let (state, dir, _) = build_test_state(
        DEFAULT_WEB_HOST,
        WebUiFileConfig::default(),
        ecpa_core::GuiConfigFile::default(),
        Some("test-pass-1234"),
    );
    (state, dir)
}

async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
    body: impl Into<Body>,
) -> Response {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    router
        .clone()
        .oneshot(builder.body(body.into()).unwrap())
        .await
        .unwrap()
}

async fn read_json(resp: Response) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn login_with(router: &Router, password: &str, remember: Option<bool>) -> (Response, String) {
    let payload = match remember {
        Some(r) => json!({ "password": password, "remember": r }),
        None => json!({ "password": password }),
    };
    let resp = send(
        router,
        Method::POST,
        "/api/auth/login",
        &[("x-ecpa-client", "webui"), ("content-type", "application/json")],
        payload.to_string(),
    )
    .await;
    let cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .unwrap_or("")
        .to_string();
    (resp, cookie)
}

#[tokio::test]
async fn auth_login_rpc_rotation_and_csrf_flow_end_to_end() {
    let (state, _dir) = test_state();
    let router = build_router(state);

    let status = send(&router, Method::GET, "/api/auth/status", &[], Body::empty()).await;
    assert_eq!(status.status(), StatusCode::OK);
    assert_eq!(status.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
    let status_body = read_json(status).await;
    assert_eq!(status_body["authMode"], "password");
    assert_eq!(status_body["authenticated"], false);

    let unauth = send(
        &router,
        Method::POST,
        "/api/rpc/get_runtime_capabilities",
        &[("x-ecpa-client", "webui")],
        Body::empty(),
    )
    .await;
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let (login, cookie_pair) = login_with(&router, "test-pass-1234", Some(true)).await;
    assert_eq!(login.status(), StatusCode::OK);
    let set_cookie = login.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Strict") && set_cookie.contains("Max-Age=2592000"));

    // Missing CSRF header -> 403
    let missing_csrf = send(
        &router,
        Method::POST,
        "/api/rpc/get_runtime_capabilities",
        &[("cookie", &cookie_pair)],
        Body::empty(),
    )
    .await;
    assert_eq!(missing_csrf.status(), StatusCode::FORBIDDEN);

    let authed_csrf = [("cookie", cookie_pair.as_str()), ("x-ecpa-client", "webui")];
    let ok = send(&router, Method::POST, "/api/rpc/get_runtime_capabilities", &authed_csrf, Body::empty()).await;
    assert_eq!(ok.status(), StatusCode::OK);
    let json = read_json(ok).await;
    assert_eq!(json["ok"], true);
    assert_eq!(json["data"]["mode"], "webui");
    assert_eq!(json["data"]["supportsNativeDialog"], false);

    // Clearing or setting CPA management key does NOT affect WebUI session
    let clear_resp = send(&router, Method::POST, "/api/rpc/clear_core_management_secret_key", &authed_csrf, Body::empty()).await;
    assert_eq!(clear_resp.status(), StatusCode::OK);
    assert!(clear_resp.headers().get(header::SET_COOKIE).is_none());

    let set_cpa = send(
        &router,
        Method::POST,
        "/api/rpc/set_core_management_secret_key",
        &[("cookie", &cookie_pair), ("x-ecpa-client", "webui"), ("content-type", "application/json")],
        r#"{"secretKey":"cpa-only-key-9999"}"#,
    )
    .await;
    assert_eq!(set_cpa.status(), StatusCode::OK);
    assert!(set_cpa.headers().get(header::SET_COOKIE).is_none());
    assert_eq!(
        send(&router, Method::POST, "/api/rpc/get_runtime_capabilities", &authed_csrf, Body::empty()).await.status(),
        StatusCode::OK
    );

    // Rotating WebUI password refreshes cookie and invalidates old one
    let rotate_resp = send(
        &router,
        Method::POST,
        "/api/auth/password",
        &[("cookie", &cookie_pair), ("x-ecpa-client", "webui"), ("content-type", "application/json")],
        r#"{"currentPassword":"test-pass-1234","newPassword":"rotated-new-pass-9999"}"#,
    )
    .await;
    assert_eq!(rotate_resp.status(), StatusCode::OK);
    let refreshed_cookie = rotate_resp.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    assert_ne!(refreshed_cookie, cookie_pair);

    assert_eq!(
        send(&router, Method::POST, "/api/rpc/get_runtime_capabilities", &authed_csrf, Body::empty()).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(
            &router,
            Method::POST,
            "/api/rpc/get_runtime_capabilities",
            &[("cookie", &refreshed_cookie), ("x-ecpa-client", "webui")],
            Body::empty(),
        )
        .await
        .status(),
        StatusCode::OK
    );

    for blocked_uri in [
        "/v0/management/api-call",
        "/v8/management/requests/api-call",
        "/v8/management/requests/api-call/extra",
    ] {
        let blocked = send(
            &router,
            Method::POST,
            blocked_uri,
            &[("cookie", &refreshed_cookie), ("host", "127.0.0.1:9317"), ("origin", "http://127.0.0.1:9317")],
            Body::empty(),
        )
        .await;
        assert_eq!(blocked.status(), StatusCode::FORBIDDEN, "uri={blocked_uri}");
    }

    let cross_origin = send(
        &router,
        Method::POST,
        "/v8/management/config",
        &[("cookie", &refreshed_cookie), ("host", "127.0.0.1:9317"), ("origin", "http://evil.example:9317")],
        Body::empty(),
    )
    .await;
    assert_eq!(cross_origin.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn standalone_webui_password_is_independent_from_cpa_management_key() {
    let mut file_cfg = WebUiFileConfig::default();
    file_cfg.password_hash = Some(hash_password("standalone-strong-password-42").unwrap());
    let (state, _dir, _) = build_test_state(DEFAULT_WEB_HOST, file_cfg, ecpa_core::GuiConfigFile::default(), None);
    assert_eq!(state.auth.auth_mode_str(), "password");
    let router = build_router(state);

    assert_eq!(login_with(&router, "123456", None).await.0.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(login_with(&router, "standalone-strong-password-42", None).await.0.status(), StatusCode::OK);
}

#[tokio::test]
async fn non_loopback_webui_allows_changing_cpa_management_key_freely() {
    let (state, _dir, _) = build_test_state("0.0.0.0", WebUiFileConfig::default(), ecpa_core::GuiConfigFile::default(), Some("test-pass-1234"));
    let router = build_router(state);
    let (login, cookie_pair) = login_with(&router, "test-pass-1234", None).await;
    assert_eq!(login.status(), StatusCode::OK);
    let update = send(
        &router,
        Method::POST,
        "/api/rpc/set_core_management_secret_key",
        &[("cookie", &cookie_pair), ("x-ecpa-client", "webui"), ("content-type", "application/json")],
        r#"{"secretKey":"123456"}"#,
    )
    .await;
    assert_eq!(update.status(), StatusCode::OK);
}

#[tokio::test]
async fn webui_network_endpoints_persist_to_config_toml_webui_section() {
    let (state, dir) = test_state();
    let router = build_router(state);
    let (login, cookie_pair) = login_with(&router, "test-pass-1234", None).await;
    assert_eq!(login.status(), StatusCode::OK);

    let net_get = send(&router, Method::GET, "/api/webui/network", &[("cookie", &cookie_pair)], Body::empty()).await;
    assert_eq!(net_get.status(), StatusCode::OK);
    let net_json = read_json(net_get).await;
    assert_eq!(net_json["data"]["activeHost"], "127.0.0.1");
    assert_eq!(net_json["data"]["activePort"], 9317);
    assert_eq!(net_json["data"]["restartRequired"], false);

    let net_save = send(
        &router,
        Method::POST,
        "/api/webui/network",
        &[("cookie", &cookie_pair), ("x-ecpa-client", "webui"), ("content-type", "application/json")],
        r#"{"host":"0.0.0.0","port":9320}"#,
    )
    .await;
    assert_eq!(net_save.status(), StatusCode::OK);
    let saved_json = read_json(net_save).await;
    assert_eq!(saved_json["data"]["savedHost"], "0.0.0.0");
    assert_eq!(saved_json["data"]["savedPort"], 9320);
    assert_eq!(saved_json["data"]["allowLan"], true);
    assert_eq!(saved_json["data"]["restartRequired"], true);
    let persisted = crate::config::load_file_config(&dir.0.join(ecpa_core::GUI_CONFIG_FILE)).unwrap();
    assert_eq!(persisted.host.as_deref(), Some("0.0.0.0"));
    assert_eq!(persisted.port, Some(9320));
    assert!(!dir.0.join("webui.toml").exists());
}

#[tokio::test]
async fn dns_rebinding_requests_without_session_cookie_are_rejected() {
    let (state, _dir) = test_state();
    let router = build_router(state);
    for (method, uri, body) in [
        (Method::POST, "/api/rpc/get_runtime_capabilities", ""),
        (Method::GET, "/api/webui/network", ""),
        (Method::POST, "/api/webui/network", r#"{"host":"0.0.0.0","port":9317}"#),
        (Method::GET, "/api/events", ""),
        (Method::GET, "/v0/management/config", ""),
    ] {
        let mut hdrs = vec![
            ("host", "rebind.attacker.test:9317"),
            ("origin", "http://rebind.attacker.test:9317"),
            ("x-ecpa-client", "webui"),
        ];
        if !body.is_empty() {
            hdrs.push(("content-type", "application/json"));
        }
        assert_eq!(send(&router, method, uri, &hdrs, body).await.status(), StatusCode::UNAUTHORIZED, "uri={uri}");
    }
}

#[tokio::test]
async fn first_run_auto_generates_password_for_login() {
    let (state, _dir, generated) =
        build_test_state("0.0.0.0", WebUiFileConfig::default(), ecpa_core::GuiConfigFile::default(), None);
    let generated = generated.expect("first run must generate password");
    let router = build_router(state);
    assert_eq!(login_with(&router, &generated, None).await.0.status(), StatusCode::OK);
}

#[tokio::test]
async fn plugin_management_and_core_api_proxy_routes_forward_auth_and_stream_correctly() {
    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_port = mock_listener.local_addr().unwrap().port();
    let redirect_target = format!("http://127.0.0.1:{mock_port}/v0/resource/plugins/demo/ui");

    let mock_router = Router::new()
        .route("/v1/models", get(|h: HeaderMap| async move {
            Json(json!({
                "object": "list",
                "data": [{ "id": "gpt-test" }],
                "auth": h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()),
                "xApiKey": h.get("x-api-key").and_then(|v| v.to_str().ok()),
                "hasCookie": h.contains_key(header::COOKIE),
                "hasMgmtKey": h.contains_key("x-management-key"),
            }))
        }))
        .route("/v1/responses", post(|h: HeaderMap, body: Bytes| async move {
            Json(json!({
                "ok": true,
                "auth": h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()),
                "body": String::from_utf8_lossy(&body),
            }))
        }))
        .route("/v1beta/models", get(|req: Request| async move {
            Json(json!({
                "models": [{ "name": "models/gemini-test" }],
                "query": req.uri().query(),
                "googKey": req.headers().get("x-goog-api-key").and_then(|v| v.to_str().ok()),
            }))
        }))
        .route("/openai/v1/videos/vid_1", get(|| async { Json(json!({ "id": "vid_1" })) }))
        .route("/backend-api/codex/responses", post(|| async { Json(json!({ "codex": true })) }))
        .route("/healthz", get(|| async { Json(json!({ "status": "ok" })) }))
        .route("/v0/management/plugins/demo/state", get(|h: HeaderMap| async move {
            Json(json!({
                "auth": h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()),
                "hasCookie": h.contains_key(header::COOKIE),
                "hasMgmtKey": h.contains_key("x-management-key"),
            }))
        }))
        .route("/v0/management/plugins/demo/events", get(|| async move {
            let stream = futures_util::stream::iter(vec![
                Ok::<_, Infallible>(Bytes::from_static(b"data: one\n\n")),
                Ok::<_, Infallible>(Bytes::from_static(b"data: two\n\n")),
            ]);
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap()
        }))
        .route("/v0/resource/plugins/demo/ui", get(|h: HeaderMap| async move {
            assert!(!h.contains_key(header::COOKIE) && !h.contains_key(header::AUTHORIZATION) && !h.contains_key("x-management-key"));
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header(header::CACHE_CONTROL, "public, max-age=60")
                .header("x-frame-options", "DENY")
                .header("content-security-policy", "frame-ancestors 'none'")
                .body(Body::from("<!doctype html><html><head><title>Demo</title></head><body>ok</body></html>"))
                .unwrap()
        }))
        .route("/v0/resource/plugins/demo/redirect", get(move || {
            let location = redirect_target.clone();
            async move {
                Response::builder()
                    .status(StatusCode::FOUND)
                    .header(header::LOCATION, location)
                    .body(Body::empty())
                    .unwrap()
            }
        }));
    let mock_server = tokio::spawn(async move { let _ = axum::serve(mock_listener, mock_router).await; });

    let gui_cfg: ecpa_core::GuiConfigFile = toml::from_str(&format!(
        "host = \"127.0.0.1\"\nport = {mock_port}\nmanagement-secret-key = \"real-core-mgmt-key\"\n"
    ))
    .unwrap();
    let (state, _dir, _) = build_test_state(DEFAULT_WEB_HOST, WebUiFileConfig::default(), gui_cfg, Some("test-pass-1234"));
    let router = build_router(state);

    assert_eq!(send(&router, Method::GET, "/v1/models", &[], Body::empty()).await.status(), StatusCode::UNAUTHORIZED);
    let (login, cookie) = login_with(&router, "test-pass-1234", None).await;
    assert_eq!(login.status(), StatusCode::OK);

    let models = send(
        &router,
        Method::GET,
        "/v1/models",
        &[("cookie", &cookie), ("authorization", "Bearer client-api-key-123"), ("x-api-key", "custom-api-key"), ("x-management-key", "leaked-key")],
        Body::empty(),
    )
    .await;
    assert_eq!(models.status(), StatusCode::OK);
    let models_json = read_json(models).await;
    assert_eq!(models_json["data"][0]["id"], "gpt-test");
    assert_eq!(models_json["auth"], "Bearer client-api-key-123");
    assert_eq!(models_json["xApiKey"], "custom-api-key");
    assert_eq!(models_json["hasCookie"], false);
    assert_eq!(models_json["hasMgmtKey"], false);

    assert_eq!(
        send(&router, Method::POST, "/v1/responses", &[("cookie", &cookie), ("host", "127.0.0.1:9317"), ("origin", "http://evil.example:9317")], r#"{"model":"gpt-test"}"#).await.status(),
        StatusCode::FORBIDDEN
    );
    let responses_ok = send(
        &router,
        Method::POST,
        "/v1/responses",
        &[("cookie", &cookie), ("host", "127.0.0.1:9317"), ("origin", "http://127.0.0.1:9317"), ("authorization", "Bearer client-api-key-123")],
        r#"{"model":"gpt-test"}"#,
    )
    .await;
    assert_eq!(responses_ok.status(), StatusCode::OK);
    let responses_json = read_json(responses_ok).await;
    assert_eq!(responses_json["auth"], "Bearer client-api-key-123");
    assert_eq!(responses_json["body"], r#"{"model":"gpt-test"}"#);

    let v1beta = send(&router, Method::GET, "/v1beta/models?key=gem-key", &[("cookie", &cookie), ("x-goog-api-key", "goog-key")], Body::empty()).await;
    assert_eq!(v1beta.status(), StatusCode::OK);
    let v1beta_json = read_json(v1beta).await;
    assert_eq!(v1beta_json["query"], "key=gem-key");
    assert_eq!(v1beta_json["googKey"], "goog-key");

    for (method, uri) in [
        (Method::GET, "/openai/v1/videos/vid_1"),
        (Method::POST, "/backend-api/codex/responses"),
        (Method::GET, "/healthz"),
    ] {
        assert_eq!(
            send(&router, method, uri, &[("cookie", &cookie), ("host", "127.0.0.1:9317"), ("origin", "http://127.0.0.1:9317")], Body::empty()).await.status(),
            StatusCode::OK,
            "uri={uri}"
        );
    }

    let mgmt = send(
        &router,
        Method::GET,
        "/v0/management/plugins/demo/state",
        &[("cookie", &cookie), ("authorization", "Bearer webui-session"), ("x-management-key", "webui-session")],
        Body::empty(),
    )
    .await;
    assert_eq!(mgmt.status(), StatusCode::OK);
    let mgmt_json = read_json(mgmt).await;
    assert_eq!(mgmt_json["auth"], "Bearer real-core-mgmt-key");
    assert_eq!(mgmt_json["hasCookie"], false);
    assert_eq!(mgmt_json["hasMgmtKey"], false);

    let sse = send(&router, Method::GET, "/v0/management/plugins/demo/events", &[("cookie", &cookie)], Body::empty()).await;
    assert_eq!(sse.status(), StatusCode::OK);
    assert_eq!(sse.headers()["x-accel-buffering"], "no");
    assert_eq!(sse.headers()[header::CACHE_CONTROL], "no-cache, no-transform");
    assert_eq!(axum::body::to_bytes(sse.into_body(), 64 * 1024).await.unwrap().as_ref(), b"data: one\n\ndata: two\n\n");

    let ui = send(
        &router,
        Method::GET,
        "/v0/resource/plugins/demo/ui",
        &[("cookie", &cookie), ("authorization", "Bearer webui-session"), ("x-management-key", "webui-session")],
        Body::empty(),
    )
    .await;
    assert_eq!(ui.status(), StatusCode::OK);
    assert!(ui.headers().get("x-frame-options").is_none() && ui.headers().get("content-security-policy").is_none());
    let cc: Vec<_> = ui.headers().get_all(header::CACHE_CONTROL).iter().collect();
    assert_eq!(cc, vec![&HeaderValue::from_static("no-store")]);
    let html = String::from_utf8(axum::body::to_bytes(ui.into_body(), 64 * 1024).await.unwrap().to_vec()).unwrap();
    assert!(html.contains("<head><script>") && html.contains("apiBase=location.origin") && html.contains("credentials:'same-origin'"));

    let redirect = send(&router, Method::GET, "/v0/resource/plugins/demo/redirect", &[("cookie", &cookie)], Body::empty()).await;
    assert_eq!(redirect.status(), StatusCode::FOUND);
    assert_eq!(redirect.headers()[header::LOCATION], "/v0/resource/plugins/demo/ui");

    for bare in ["/v1", "/v1beta", "/openai/v1", "/backend-api"] {
        assert_eq!(send(&router, Method::GET, bare, &[], Body::empty()).await.status(), StatusCode::NOT_FOUND, "uri={bare}");
    }
    mock_server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn web_host_platform_schedules_reexec_and_cancels_shutdown() {
    let dir = TempDir::new("ecpa-web-reexec-host-test");
    let shutdown = CancellationToken::new();
    let host = WebHostPlatform::new(dir.0.clone(), Arc::new(AtomicUsize::new(0)), shutdown.clone());
    assert!(host.supports_reexec());

    let req = ecpa_core::ReexecRequest {
        executable: PathBuf::from("/opt/ecpa/EasyCLIProxyAPI-web"),
        args: vec!["--port".into(), "9317".into()],
        env_set: vec![(ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string(), "/tmp/EasyCLIProxyAPI-update-1/update-descriptor.json".into())],
        env_remove: Vec::new(),
        rollback_descriptor: Some(PathBuf::from("/tmp/EasyCLIProxyAPI-update-1/update-descriptor.json")),
    };
    assert!(host.schedule_reexec(req.clone()));
    assert_eq!(host.take_pending_reexec(), Some(req));
    assert!(host.take_pending_reexec().is_none());
    tokio::time::timeout(Duration::from_secs(2), shutdown.cancelled()).await.unwrap();
}

#[cfg(unix)]
#[test]
fn build_reexec_command_propagates_args_and_env_overrides() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("ecpa-web-reexec-cmd-test");
    let script = dir.0.join("check-env.sh");
    fs::write(&script, "#!/bin/sh\nprintf '%s|%s|%s' \"$1\" \"$2\" \"${ECPA_PORTABLE_UPDATE_FINALIZE:-unset}\"\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    for (env_set, env_remove, expected) in [
        (
            vec![(ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string(), "/tmp/EasyCLIProxyAPI-update-x/update-descriptor.json".into())],
            Vec::new(),
            "--host|127.0.0.1|/tmp/EasyCLIProxyAPI-update-x/update-descriptor.json",
        ),
        (
            Vec::new(),
            vec![ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string()],
            "--host|127.0.0.1|unset",
        ),
    ] {
        let req = ecpa_core::ReexecRequest {
            executable: script.clone(),
            args: vec!["--host".into(), "127.0.0.1".into()],
            env_set,
            env_remove,
            rollback_descriptor: None,
        };
        let out = crate::build_reexec_command(&req).output().unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    }
}

#[tokio::test]
async fn serve_http_with_shutdown_bounds_stuck_connections() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route("/hang", get(|| async { tokio::time::sleep(Duration::from_secs(30)).await; "done" }));
    let shutdown = CancellationToken::new();
    let serve_task = tokio::spawn(serve_http_with_shutdown(listener, router, shutdown.clone(), Duration::from_millis(200)));

    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    use tokio::io::AsyncWriteExt as _;
    stream.write_all(b"GET /hang HTTP/1.1\r\nHost: localhost\r\n\r\n").await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    shutdown.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), serve_task).await.unwrap().unwrap();
    assert!(result.is_ok(), "{result:?}");
    drop(stream);
}

#[tokio::test]
async fn static_favicon_and_icon_assets_are_served_without_auth() {
    fn icon_embedded_asset(path: &str) -> Option<Cow<'static, [u8]>> {
        match path {
            "favicon.ico" => Some(Cow::Borrowed(b"\x00\x00\x01\x00")),
            "favicon-32x32.png" | "apple-touch-icon.png" | "icon-192.png" => {
                Some(Cow::Borrowed(b"\x89PNG\r\n\x1a\n"))
            }
            _ => None,
        }
    }

    let (mut state, _dir) = test_state();
    state.embedded_asset = icon_embedded_asset;
    let router = build_router(state);

    for (uri, expected_mime_prefix) in [
        ("/favicon.ico", "image/"),
        ("/favicon-32x32.png", "image/png"),
        ("/icon-192.png", "image/png"),
        ("/apple-touch-icon.png", "image/png"),
    ] {
        let resp = send(&router, Method::GET, uri, &[], Body::empty()).await;
        assert_eq!(resp.status(), StatusCode::OK, "uri={uri}");
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            content_type.starts_with(expected_mime_prefix),
            "uri={uri}, content_type={content_type}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn static_dir_rejects_symlinks_escaping_root_while_serving_in_root_files() {
    let static_root = TempDir::new("ecpa-web-static-root");
    let outside_dir = TempDir::new("ecpa-web-static-outside");
    let assets_dir = static_root.0.join("assets");
    fs::create_dir_all(&assets_dir).unwrap();
    fs::write(static_root.0.join("index.html"), "<html>ok</html>").unwrap();
    fs::write(assets_dir.join("app.js"), "console.log('ok');").unwrap();
    fs::write(outside_dir.0.join("secret.txt"), "top-secret").unwrap();

    std::os::unix::fs::symlink(
        outside_dir.0.join("secret.txt"),
        static_root.0.join("escape.txt"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        outside_dir.0.join("secret.txt"),
        static_root.0.join("escape-no-ext"),
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside_dir.0, static_root.0.join("linked-dir")).unwrap();
    std::os::unix::fs::symlink(assets_dir.join("app.js"), static_root.0.join("alias.js")).unwrap();

    let (mut state, _dir) = test_state();
    state.static_dir = Some(static_root.0.clone());
    let router = build_router(state);

    let ok_asset = send(&router, Method::GET, "/assets/app.js", &[], Body::empty()).await;
    assert_eq!(ok_asset.status(), StatusCode::OK);
    let ok_alias = send(&router, Method::GET, "/alias.js", &[], Body::empty()).await;
    assert_eq!(ok_alias.status(), StatusCode::OK);
    let ok_spa = send(&router, Method::GET, "/dashboard", &[], Body::empty()).await;
    assert_eq!(ok_spa.status(), StatusCode::OK);
    assert_eq!(
        axum::body::to_bytes(ok_spa.into_body(), 1024).await.unwrap(),
        Bytes::from_static(b"<html>ok</html>")
    );

    for escaping_uri in ["/escape.txt", "/escape-no-ext", "/linked-dir/secret.txt"] {
        let resp = send(&router, Method::GET, escaping_uri, &[], Body::empty()).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "uri={escaping_uri}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "microbenchmark for before/after auth p99 tail, PBKDF2, static asset, and proxy latency"]
async fn bench_web_auth_and_proxy() {
    use std::time::Instant;

    static STATIC_BUNDLE: &[u8] = &[b'a'; 2 * 1024 * 1024];
    fn bench_embedded_asset(path: &str) -> Option<Cow<'static, [u8]>> {
        (path == "assets/app.js").then_some(Cow::Borrowed(STATIC_BUNDLE))
    }

    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_port = mock_listener.local_addr().unwrap().port();
    let mock_server = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, Router::new().route("/healthz", get(|| async { "ok" }))).await;
    });

    let gui_cfg: ecpa_core::GuiConfigFile = toml::from_str(&format!(
        "host = \"127.0.0.1\"\nport = {mock_port}\nmanagement-secret-key = \"bench-key\"\n"
    ))
    .unwrap();
    let (mut state, _dir, _) = build_test_state(DEFAULT_WEB_HOST, WebUiFileConfig::default(), gui_cfg, Some("test-pass-1234"));
    state.embedded_asset = bench_embedded_asset;

    let t0 = Instant::now();
    let stored = hash_password("bench-pass-1234").unwrap();
    let hash_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    assert!(crate::auth::verify_password("bench-pass-1234", &stored));
    let verify_ms = t1.elapsed().as_secs_f64() * 1000.0;

    let router = build_router(state);
    let (login_resp, cookie) = login_with(&router, "test-pass-1234", None).await;
    assert_eq!(login_resp.status(), StatusCode::OK);

    let login_router = router.clone();
    let login_task = tokio::spawn(async move {
        assert_eq!(login_with(&login_router, "test-pass-1234", None).await.0.status(), StatusCode::OK);
    });
    tokio::time::sleep(Duration::from_millis(2)).await;
    let mut status_us = Vec::with_capacity(64);
    for _ in 0..64 {
        let start = Instant::now();
        assert_eq!(send(&router, Method::GET, "/api/auth/status", &[("cookie", &cookie)], Body::empty()).await.status(), StatusCode::OK);
        status_us.push(start.elapsed().as_secs_f64() * 1_000_000.0);
    }
    login_task.await.unwrap();
    status_us.sort_by(|a, b| a.total_cmp(b));
    let p99_us = status_us[(status_us.len() * 99) / 100];
    let max_us = *status_us.last().unwrap();

    let t_static = Instant::now();
    for _ in 0..200 {
        let resp = send(&router, Method::GET, "/assets/app.js", &[], Body::empty()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap().len(), STATIC_BUNDLE.len());
    }
    let static_ms = t_static.elapsed().as_secs_f64() * 1000.0;

    let t_proxy = Instant::now();
    for _ in 0..200 {
        let resp = send(&router, Method::GET, "/healthz", &[("cookie", &cookie)], Body::empty()).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = axum::body::to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
    }
    let proxy_ms = t_proxy.elapsed().as_secs_f64() * 1000.0;

    println!("BENCH_WEB: pbkdf2_hash={hash_ms:.2}ms pbkdf2_verify={verify_ms:.2}ms status_during_login_p99={p99_us:.1}us max={max_us:.1}us static_200x2MB={static_ms:.2}ms proxy_200x_healthz={proxy_ms:.2}ms");
    mock_server.abort();
}
