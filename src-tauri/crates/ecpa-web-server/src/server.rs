use crate::{
    auth::{AuthManager, WebServerRuntimeInfo},
    config::WebServerConfig,
    proxy::{is_blocked_management_proxy_path, proxy_to_local_core, CoreProxyMode},
    upload::stage_multipart_upload,
};
use axum::{
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path as AxumPath, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{any, get, post},
    Json, Router,
};
use ecpa_core::{
    AppHandle as CoreAppHandle, AppShellServices, HostPlatform, OpenUrlOutcome, ReexecRequest,
    RuntimeCapabilities,
};
use futures_util::stream::Stream;
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    convert::Infallible,
    fs::{self, File},
    io::BufReader,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const MAX_AUTH_BODY_BYTES: usize = 8 * 1024;
const GRACEFUL_SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

pub type EmbeddedAssetLookup = fn(&str) -> Option<Cow<'static, [u8]>>;

pub struct WebHostPlatform {
    data_dir: PathBuf,
    data_dir_string: String,
    active_sse_clients: Arc<AtomicUsize>,
    shutdown: CancellationToken,
    pending_reexec: Mutex<Option<ReexecRequest>>,
}

impl WebHostPlatform {
    pub fn new(
        data_dir: PathBuf,
        active_sse_clients: Arc<AtomicUsize>,
        shutdown: CancellationToken,
    ) -> Self {
        let data_dir_string = ecpa_core::path_to_string(&data_dir);
        Self {
            data_dir,
            data_dir_string,
            active_sse_clients,
            shutdown,
            pending_reexec: Mutex::new(None),
        }
    }

    pub fn take_pending_reexec(&self) -> Option<ReexecRequest> {
        self.pending_reexec
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }
}

impl HostPlatform for WebHostPlatform {
    fn capabilities(&self) -> RuntimeCapabilities {
        RuntimeCapabilities::webui(self.data_dir_string.clone())
    }

    fn exit(&self, _code: i32) {
        let shutdown = self.shutdown.clone();
        ecpa_core::runtime::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            shutdown.cancel();
        });
    }

    fn request_restart(&self) {
        self.exit(0);
    }

    fn supports_reexec(&self) -> bool {
        cfg!(unix)
    }

    fn schedule_reexec(&self, request: ReexecRequest) -> bool {
        if !cfg!(unix) {
            return false;
        }
        let mut slot = self
            .pending_reexec
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *slot = Some(request);
        drop(slot);
        self.exit(0);
        true
    }

    fn app_data_dir(&self) -> Result<PathBuf, String> {
        let dir = self.data_dir.join("app-data");
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        Ok(dir)
    }

    fn is_ui_active(&self) -> bool {
        self.active_sse_clients.load(Ordering::Acquire) > 0
    }

    fn open_url(&self, _url: &str, _program: Option<&str>) -> Result<OpenUrlOutcome, String> {
        Ok(OpenUrlOutcome::ClientOpenRequired)
    }

    fn open_path(&self, _path: &Path) -> Result<(), String> {
        Err("Opening server folders in a desktop file manager is unavailable in headless WebUI mode".to_string())
    }
}

#[derive(Clone)]
pub struct AppState {
    pub core_app: CoreAppHandle,
    pub services: Arc<dyn AppShellServices>,
    pub embedded_asset: EmbeddedAssetLookup,
    pub auth: Arc<AuthManager>,
    pub runtime: WebServerRuntimeInfo,
    pub data_dir: PathBuf,
    pub static_dir: Option<PathBuf>,
    pub active_sse_clients: Arc<AtomicUsize>,
    pub shutdown: CancellationToken,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/auth/status", get(handle_auth_status))
        .route(
            "/api/auth/login",
            post(handle_auth_login).layer(DefaultBodyLimit::max(MAX_AUTH_BODY_BYTES)),
        )
        .route("/api/auth/logout", post(handle_auth_logout))
        .route(
            "/api/auth/password",
            post(handle_auth_password).layer(DefaultBodyLimit::max(MAX_AUTH_BODY_BYTES)),
        )
        .route(
            "/api/webui/network",
            get(handle_get_webui_network).post(handle_save_webui_network),
        )
        .route("/api/rpc/{command}", post(handle_rpc))
        .route("/api/events", get(handle_events))
        .route(
            "/api/upload/temp",
            post(handle_upload_temp)
                .layer(DefaultBodyLimit::max(crate::upload::MAX_UPLOAD_BYTES + 1024 * 1024)),
        )
        .route("/v0/resource/plugins", any(handle_plugin_proxy))
        .route("/v0/resource/plugins/{*rest}", any(handle_plugin_proxy))
        .route("/v0/management", any(handle_management_proxy))
        .route("/v0/management/{*rest}", any(handle_management_proxy))
        .route("/v8/management", any(handle_management_proxy))
        .route("/v8/management/{*rest}", any(handle_management_proxy))
        .route("/v1/{*rest}", any(handle_core_api_proxy))
        .route("/v1beta/{*rest}", any(handle_core_api_proxy))
        .route("/openai/v1/{*rest}", any(handle_core_api_proxy))
        .route("/backend-api/codex/{*rest}", any(handle_core_api_proxy))
        .route("/healthz", any(handle_core_api_proxy))
        .fallback(get(handle_static_asset))
        .with_state(state)
}

fn extract_peer_ip(extensions: &axum::http::Extensions) -> IpAddr {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

fn with_api_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("same-origin"),
    );
    resp
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatusResponse {
    auth_required: bool,
    authenticated: bool,
    auth_mode: &'static str,
    mode: &'static str,
    version: &'static str,
}

async fn handle_auth_status(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    with_api_headers(
        Json(AuthStatusResponse {
            auth_required: state.auth.auth_required(),
            authenticated: state.auth.is_authenticated(&headers),
            auth_mode: state.auth.auth_mode_str(),
            mode: "webui",
            version: ecpa_core::app_version(),
        })
        .into_response(),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginRequest {
    password: String,
    #[serde(default)]
    remember: bool,
}

async fn handle_auth_login(
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Response {
    let peer_ip = extract_peer_ip(&extensions);
    if let Err(reason) = state.auth.check_csrf(peer_ip, &headers) {
        return with_api_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": reason })),
            )
                .into_response(),
        );
    }

    let client_key = state.auth.client_key(peer_ip, &headers);
    if let Err(retry_after) = state.auth.check_rate_limit(&client_key) {
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "ok": false,
                "error": format!("Too many failed login attempts. Try again in {retry_after} seconds.")
            })),
        )
            .into_response();
        if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, val);
        }
        return with_api_headers(resp);
    }

    match state.auth.verify_login(&body.password, body.remember) {
        Ok((token, ttl_secs)) => {
            state.auth.clear_login_failures(&client_key);
            let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
            if !token.is_empty() {
                let cookie =
                    state
                        .auth
                        .build_session_cookie(&token, ttl_secs, peer_ip, &headers);
                if let Ok(cookie_val) = HeaderValue::from_str(&cookie) {
                    resp.headers_mut().insert(header::SET_COOKIE, cookie_val);
                }
            }
            with_api_headers(resp)
        }
        Err(reason) => {
            state.auth.record_login_failure(&client_key);
            with_api_headers(
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "ok": false, "error": reason })),
                )
                    .into_response(),
            )
        }
    }
}

async fn handle_auth_logout(
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
) -> Response {
    let peer_ip = extract_peer_ip(&extensions);
    if let Err(reason) = state.auth.check_csrf(peer_ip, &headers) {
        return with_api_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": reason })),
            )
                .into_response(),
        );
    }
    let cookie = state.auth.build_logout_cookie(peer_ip, &headers);
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(cookie_val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, cookie_val);
    }
    with_api_headers(resp)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

async fn handle_auth_password(
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    Json(body): Json<ChangePasswordRequest>,
) -> Response {
    let peer_ip = extract_peer_ip(&extensions);
    let Some(session) = state.auth.verify_session(&headers) else {
        return unauthorized_response();
    };
    if let Err(reason) = state.auth.check_csrf(peer_ip, &headers) {
        return with_api_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": reason })),
            )
                .into_response(),
        );
    }

    match state.auth.change_password(
        &body.current_password,
        &body.new_password,
        session.remembered,
    ) {
        Ok((new_token, ttl_secs)) => {
            let cookie =
                state
                    .auth
                    .build_session_cookie(&new_token, ttl_secs, peer_ip, &headers);
            let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
            if let Ok(cookie_val) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(header::SET_COOKIE, cookie_val);
            }
            with_api_headers(resp)
        }
        Err(error) => with_api_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": error })),
            )
                .into_response(),
        ),
    }
}

async fn handle_get_webui_network(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    if !state.auth.is_authenticated(&headers) {
        return unauthorized_response();
    }
    let settings = state.auth.network_settings(&state.runtime);
    with_api_headers((StatusCode::OK, Json(json!({ "ok": true, "data": settings }))).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveWebUiNetworkRequest {
    host: String,
    port: u16,
}

async fn handle_save_webui_network(
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    Json(body): Json<SaveWebUiNetworkRequest>,
) -> Response {
    let peer_ip = extract_peer_ip(&extensions);
    if !state.auth.is_authenticated(&headers) {
        return unauthorized_response();
    }
    if let Err(reason) = state.auth.check_csrf(peer_ip, &headers) {
        return with_api_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": reason })),
            )
                .into_response(),
        );
    }
    match state
        .auth
        .update_network_settings(&state.runtime, &body.host, body.port)
    {
        Ok(settings) => with_api_headers(
            (StatusCode::OK, Json(json!({ "ok": true, "data": settings }))).into_response(),
        ),
        Err(error) => with_api_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": error })),
            )
                .into_response(),
        ),
    }
}

async fn handle_rpc(
    State(state): State<AppState>,
    AxumPath(command): AxumPath<String>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let peer_ip = extract_peer_ip(&extensions);
    if !state.auth.is_authenticated(&headers) {
        return unauthorized_response();
    }
    if let Err(reason) = state.auth.check_csrf(peer_ip, &headers) {
        return with_api_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": reason })),
            )
                .into_response(),
        );
    }

    let payload: Value = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(error) => {
                return with_api_headers(
                    (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "ok": false, "error": format!("Invalid JSON payload: {error}") })),
                    )
                        .into_response(),
                );
            }
        }
    };

    match state
        .services
        .dispatch_rpc(state.core_app.clone(), command, payload)
        .await
    {
        Ok(data) => {
            with_api_headers((StatusCode::OK, Json(json!({ "ok": true, "data": data }))).into_response())
        }
        Err(error) => with_api_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": error })),
            )
                .into_response(),
        ),
    }
}

struct SseClientGuard {
    counter: Arc<AtomicUsize>,
}

impl SseClientGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self { counter }
    }
}

impl Drop for SseClientGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

async fn handle_events(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !state.auth.is_authenticated(&headers) {
        return unauthorized_response();
    }

    let rx = state.core_app.subscribe_events();
    let guard = SseClientGuard::new(Arc::clone(&state.active_sse_clients));
    let stream = async_stream_events(rx_to_stream(rx, state.shutdown.clone()), guard);

    let sse = Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(20))
            .text("keepalive"),
    );

    let mut resp = sse.into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    resp
}

fn rx_to_stream(
    rx: tokio::sync::broadcast::Receiver<ecpa_core::AppEvent>,
    shutdown: CancellationToken,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold((rx, shutdown), |(mut rx, shutdown)| async move {
        loop {
            tokio::select! {
                biased;
                received = rx.recv() => match received {
                    Ok(app_event) => {
                        let payload = serde_json::to_string(&app_event).unwrap_or_default();
                        let event = Event::default().event("ecpa").data(payload);
                        return Some((Ok(event), (rx, shutdown)));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                },
                _ = shutdown.cancelled() => return None,
            }
        }
    })
}

fn async_stream_events<S>(
    inner: S,
    guard: SseClientGuard,
) -> impl Stream<Item = Result<Event, Infallible>>
where
    S: Stream<Item = Result<Event, Infallible>> + Send + 'static,
{
    let initial = futures_util::stream::once(async move {
        Ok(Event::default().comment("connected"))
    });
    futures_util::stream::StreamExt::chain(
        initial,
        futures_util::stream::unfold((Box::pin(inner), guard), |(mut stream, guard)| async move {
            use futures_util::StreamExt as _;
            stream.next().await.map(|item| (item, (stream, guard)))
        }),
    )
}

async fn handle_upload_temp(
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    headers: HeaderMap,
    multipart: Multipart,
) -> Response {
    let peer_ip = extract_peer_ip(&extensions);
    if !state.auth.is_authenticated(&headers) {
        return unauthorized_response();
    }
    if let Err(reason) = state.auth.check_csrf(peer_ip, &headers) {
        return with_api_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": reason })),
            )
                .into_response(),
        );
    }

    match stage_multipart_upload(&state.data_dir, multipart).await {
        Ok(staged) => with_api_headers(
            (StatusCode::OK, Json(json!({ "ok": true, "data": staged }))).into_response(),
        ),
        Err(error) => with_api_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": error })),
            )
                .into_response(),
        ),
    }
}

async fn handle_plugin_proxy(State(state): State<AppState>, req: Request) -> Response {
    if !state.auth.is_authenticated(req.headers()) {
        return unauthorized_response();
    }
    let peer_ip = extract_peer_ip(req.extensions());
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        if let Err(reason) = state.auth.check_same_origin(peer_ip, req.headers()) {
            return with_api_headers(
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "ok": false, "error": reason })),
                )
                    .into_response(),
            );
        }
    }
    proxy_to_local_core(&state.core_app, req, CoreProxyMode::PluginResource).await
}

async fn handle_management_proxy(State(state): State<AppState>, req: Request) -> Response {
    if !state.auth.is_authenticated(req.headers()) {
        return unauthorized_response();
    }
    if is_blocked_management_proxy_path(req.uri().path()) {
        return with_api_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "ok": false,
                    "error": "Direct browser access to generic api-call proxy routes is disabled"
                })),
            )
                .into_response(),
        );
    }
    let peer_ip = extract_peer_ip(req.extensions());
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        if let Err(reason) = state.auth.check_same_origin(peer_ip, req.headers()) {
            return with_api_headers(
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "ok": false, "error": reason })),
                )
                    .into_response(),
            );
        }
    }
    proxy_to_local_core(&state.core_app, req, CoreProxyMode::ManagementApi).await
}

async fn handle_core_api_proxy(State(state): State<AppState>, req: Request) -> Response {
    if !state.auth.is_authenticated(req.headers()) {
        return unauthorized_response();
    }
    let peer_ip = extract_peer_ip(req.extensions());
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        if let Err(reason) = state.auth.check_same_origin(peer_ip, req.headers()) {
            return with_api_headers(
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({ "ok": false, "error": reason })),
                )
                    .into_response(),
            );
        }
    }
    proxy_to_local_core(&state.core_app, req, CoreProxyMode::CoreApi).await
}

fn is_reserved_backend_path(path: &str) -> bool {
    matches!(
        path,
        "/api"
            | "/v0"
            | "/v1"
            | "/v1beta"
            | "/v8"
            | "/openai/v1"
            | "/backend-api"
            | "/backend-api/codex"
            | "/healthz"
    ) || path.starts_with("/api/")
        || path.starts_with("/v0/")
        || path.starts_with("/v1/")
        || path.starts_with("/v1beta/")
        || path.starts_with("/v8/")
        || path.starts_with("/openai/v1/")
        || path.starts_with("/backend-api/")
}

async fn handle_static_asset(State(state): State<AppState>, req: Request) -> Response {
    let raw_path = req.uri().path();
    if is_reserved_backend_path(raw_path) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }

    let trimmed = raw_path.trim_start_matches('/');
    let rel_path = if trimmed.is_empty() {
        "index.html"
    } else {
        trimmed
    };

    if let Some(static_dir) = state.static_dir.as_deref() {
        return serve_from_disk(static_dir, rel_path);
    }

    if let Some(data) = (state.embedded_asset)(rel_path) {
        return build_asset_response(rel_path, data.into_owned());
    }

    // SPA client-side routing fallback (only for paths without a file extension)
    if !rel_path.contains('.') {
        if let Some(index) = (state.embedded_asset)("index.html") {
            return build_asset_response("index.html", index.into_owned());
        }
    }

    (
        StatusCode::NOT_FOUND,
        "Frontend assets not found. Build the frontend (`bun run build`) or pass `--static-dir <path>`.",
    )
        .into_response()
}

fn serve_from_disk(root: &Path, rel_path: &str) -> Response {
    let safe_join = |candidate: &str| -> Option<PathBuf> {
        let mut out = root.to_path_buf();
        for component in Path::new(candidate).components() {
            match component {
                std::path::Component::Normal(part) => out.push(part),
                _ => return None,
            }
        }
        Some(out)
    };

    if let Some(path) = safe_join(rel_path) {
        if path.is_file() {
            if let Ok(bytes) = fs::read(&path) {
                return build_asset_response(rel_path, bytes);
            }
        }
    }
    if !rel_path.contains('.') {
        let index = root.join("index.html");
        if index.is_file() {
            if let Ok(bytes) = fs::read(&index) {
                return build_asset_response("index.html", bytes);
            }
        }
    }
    (StatusCode::NOT_FOUND, "Not found").into_response()
}

fn build_asset_response(path: &str, bytes: Vec<u8>) -> Response {
    let mime = mime_guess::from_path(path)
        .first_or_octet_stream()
        .essence_str()
        .to_string();
    let cache_control = if path == "index.html" {
        "no-cache"
    } else if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, cache_control)
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            "nosniff",
        )
        .header(
            header::HeaderName::from_static("referrer-policy"),
            "same-origin",
        )
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    if path == "index.html" {
        resp.headers_mut().insert(
            header::HeaderName::from_static("x-frame-options"),
            HeaderValue::from_static("SAMEORIGIN"),
        );
    }
    resp
}

fn unauthorized_response() -> Response {
    with_api_headers(
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "Authentication required" })),
        )
            .into_response(),
    )
}

pub fn load_tls_acceptor(cert_path: &Path, key_path: &Path) -> Result<TlsAcceptor, String> {
    let cert_file = File::open(cert_path).map_err(|error| {
        format!(
            "Failed to open TLS certificate '{}': {error}",
            cert_path.display()
        )
    })?;
    let mut cert_reader = BufReader::new(cert_file);
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            format!(
                "Failed to parse TLS certificate PEM '{}': {error}",
                cert_path.display()
            )
        })?;
    if certs.is_empty() {
        return Err(format!(
            "TLS certificate file '{}' contains no certificates",
            cert_path.display()
        ));
    }

    let key_file = File::open(key_path).map_err(|error| {
        format!(
            "Failed to open TLS private key '{}': {error}",
            key_path.display()
        )
    })?;
    let mut key_reader = BufReader::new(key_file);
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|error| {
            format!(
                "Failed to parse TLS private key PEM '{}': {error}",
                key_path.display()
            )
        })?
        .ok_or_else(|| {
            format!(
                "TLS private key file '{}' contains no private key",
                key_path.display()
            )
        })?;

    let _ = rustls::crypto::ring::default_provider().install_default();
    let server_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|error| format!("Invalid TLS certificate/key pair: {error}"))?;
    Ok(TlsAcceptor::from(Arc::new(server_config)))
}

pub struct BoundWebServer {
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
}

pub async fn bind_server(config: &WebServerConfig) -> Result<BoundWebServer, String> {
    let addr = config.socket_addr()?;
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|error| format!("Failed to bind {addr}: {error}"))?;
    let tls = if let (Some(cert_path), Some(key_path)) =
        (config.tls_cert.as_deref(), config.tls_key.as_deref())
    {
        Some(load_tls_acceptor(cert_path, key_path)?)
    } else {
        None
    };
    Ok(BoundWebServer { listener, tls })
}

pub async fn serve(
    config: &WebServerConfig,
    router: Router,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let bound = bind_server(config).await?;
    serve_bound(bound, router, shutdown).await
}

pub async fn serve_bound(
    bound: BoundWebServer,
    router: Router,
    shutdown: CancellationToken,
) -> Result<(), String> {
    if shutdown.is_cancelled() {
        return Ok(());
    }
    if let Some(acceptor) = bound.tls {
        serve_tls(bound.listener, acceptor, router, shutdown).await
    } else {
        serve_http_with_shutdown(
            bound.listener,
            router,
            shutdown,
            GRACEFUL_SHUTDOWN_DRAIN_TIMEOUT,
        )
        .await
    }
}

async fn serve_http_with_shutdown(
    listener: TcpListener,
    router: Router,
    shutdown: CancellationToken,
    drain_timeout: Duration,
) -> Result<(), String> {
    use std::future::IntoFuture as _;

    let serve_shutdown = shutdown.clone();
    let mut server = Box::pin(
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            serve_shutdown.cancelled().await;
        })
        .into_future(),
    );
    tokio::select! {
        result = &mut server => {
            result.map_err(|error| format!("WebUI HTTP server error: {error}"))
        }
        _ = shutdown.cancelled() => {
            match tokio::time::timeout(drain_timeout, server).await {
                Ok(result) => result.map_err(|error| format!("WebUI HTTP server error: {error}")),
                Err(_) => {
                    eprintln!(
                        "WebUI HTTP server graceful shutdown timed out after {}s; closing remaining connections",
                        drain_timeout.as_secs()
                    );
                    Ok(())
                }
            }
        }
    }
}

async fn serve_tls(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    router: Router,
    shutdown: CancellationToken,
) -> Result<(), String> {
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => {
                break;
            }
            accepted = listener.accept() => {
                let (tcp_stream, peer_addr) = match accepted {
                    Ok(conn) => conn,
                    Err(error) => {
                        eprintln!("TLS accept error: {error}");
                        continue;
                    }
                };
                let acceptor = acceptor.clone();
                let router = router.clone();
                tokio::spawn(async move {
                    let tls_stream = match acceptor.accept(tcp_stream).await {
                        Ok(stream) => stream,
                        Err(_) => return,
                    };
                    let io = TokioIo::new(tls_stream);
                    let service = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                        let router = router.clone();
                        async move {
                            let mut axum_req = req.map(Body::new);
                            axum_req.extensions_mut().insert(ConnectInfo(peer_addr));
                            router.oneshot(axum_req).await
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(io, service)
                        .await;
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
