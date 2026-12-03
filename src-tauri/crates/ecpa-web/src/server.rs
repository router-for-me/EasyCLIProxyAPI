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
    AppHandle as CoreAppHandle, HostPlatform, OpenUrlOutcome, RuntimeCapabilities,
};
use futures_util::stream::Stream;
use hyper_util::rt::TokioIo;
use rust_embed::RustEmbed;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    convert::Infallible,
    fs::{self, File},
    io::BufReader,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

const MAX_AUTH_BODY_BYTES: usize = 8 * 1024;

#[derive(RustEmbed)]
#[folder = "$ECPA_WEB_DIST_DIR"]
struct EmbeddedDist;

pub struct WebHostPlatform {
    data_dir: PathBuf,
    data_dir_string: String,
    active_sse_clients: Arc<AtomicUsize>,
    shutdown: CancellationToken,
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
        }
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
            version: env!("CARGO_PKG_VERSION"),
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

    match ecpa_app::rpc::dispatch(state.core_app.clone(), &command, payload).await {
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

    if let Some(file) = EmbeddedDist::get(rel_path) {
        return build_asset_response(rel_path, file.data.into_owned());
    }

    // SPA client-side routing fallback (only for paths without a file extension)
    if !rel_path.contains('.') {
        if let Some(index) = EmbeddedDist::get("index.html") {
            return build_asset_response("index.html", index.data.into_owned());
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

pub async fn serve(
    config: &WebServerConfig,
    router: Router,
    shutdown: CancellationToken,
) -> Result<(), String> {
    let addr = config.socket_addr()?;
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|error| format!("Failed to bind {addr}: {error}"))?;

    if let (Some(cert_path), Some(key_path)) =
        (config.tls_cert.as_deref(), config.tls_key.as_deref())
    {
        let acceptor = load_tls_acceptor(cert_path, key_path)?;
        serve_tls(listener, acceptor, router, shutdown).await
    } else {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            shutdown.cancelled().await;
        })
        .await
        .map_err(|error| format!("WebUI HTTP server error: {error}"))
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
mod tests {
    use super::*;
    use crate::auth::hash_password;
    use crate::config::{
        WebUiFileConfig, DEFAULT_SESSION_TTL_HOURS, DEFAULT_WEB_HOST, DEFAULT_WEB_PORT,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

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
        no_auth: bool,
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
            no_auth,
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
            auth: Arc::new(bootstrap.auth),
            runtime,
            data_dir: dir.clone(),
            static_dir: None,
            active_sse_clients: sse_counter,
            shutdown: CancellationToken::new(),
        };
        (state, dir)
    }

    fn test_state_with_host(
        host_addr: &str,
        no_auth: bool,
        file_config: WebUiFileConfig,
    ) -> (AppState, PathBuf) {
        test_state_with_host_and_gui(
            host_addr,
            no_auth,
            file_config,
            ecpa_core::GuiConfigFile::default(),
        )
    }

    fn test_state_with(no_auth: bool, file_config: WebUiFileConfig) -> (AppState, PathBuf) {
        test_state_with_host(DEFAULT_WEB_HOST, no_auth, file_config)
    }

    fn test_state(no_auth: bool) -> (AppState, PathBuf) {
        test_state_with(no_auth, WebUiFileConfig::default())
    }

    #[tokio::test]
    async fn auth_login_rpc_rotation_and_csrf_flow_end_to_end() {
        let (state, dir) = test_state(false);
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
        let (state, dir) = test_state_with(false, file_cfg);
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
        let (state, dir) = test_state_with_host("0.0.0.0", false, WebUiFileConfig::default());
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
        let (state, dir) = test_state(false);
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
    async fn webui_network_rejects_non_loopback_when_no_auth_enabled() {
        let (state, dir) = test_state(true);
        let router = build_router(state);

        let resp = router
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/webui/network")
                    .header("x-ecpa-client", "webui")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"host":"0.0.0.0","port":9317}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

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
            no_auth: false,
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
            test_state_with_host_and_gui(DEFAULT_WEB_HOST, false, WebUiFileConfig::default(), gui_cfg);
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
}
