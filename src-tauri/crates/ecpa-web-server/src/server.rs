use crate::{
    auth::{AuthManager, WebServerRuntimeInfo},
    config::WebServerConfig,
    proxy::{is_blocked_management_proxy_path, proxy_to_local_core, CoreProxyMode},
    upload::stage_multipart_upload,
};
use axum::{
    body::{Body, Bytes},
    extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path as AxumPath, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{sse::{Event, KeepAlive, Sse}, IntoResponse, Response},
    routing::{any, get, post, MethodRouter},
    serve::ListenerExt as _,
    Json, Router,
};
use ecpa_core::{
    AppHandle as CoreAppHandle, AppShellServices, HostPlatform, OpenUrlOutcome, ReexecRequest,
    RuntimeCapabilities,
};
use futures_util::stream::Stream;
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    convert::Infallible,
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicUsize, Ordering}, Arc, Mutex},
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
    pub fn new(data_dir: PathBuf, active_sse_clients: Arc<AtomicUsize>, shutdown: CancellationToken) -> Self {
        let data_dir_string = ecpa_core::path_to_string(&data_dir);
        Self { data_dir, data_dir_string, active_sse_clients, shutdown, pending_reexec: Mutex::new(None) }
    }

    pub fn take_pending_reexec(&self) -> Option<ReexecRequest> {
        self.pending_reexec.lock().unwrap_or_else(|e| e.into_inner()).take()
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
    fn request_restart(&self) { self.exit(0); }
    fn supports_reexec(&self) -> bool { cfg!(unix) }
    fn schedule_reexec(&self, request: ReexecRequest) -> bool {
        if !cfg!(unix) { return false; }
        *self.pending_reexec.lock().unwrap_or_else(|e| e.into_inner()) = Some(request);
        self.exit(0);
        true
    }
    fn app_data_dir(&self) -> Result<PathBuf, String> {
        let dir = self.data_dir.join("app-data");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }
    fn is_ui_active(&self) -> bool { self.active_sse_clients.load(Ordering::Acquire) > 0 }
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

fn proxy_route(mode: CoreProxyMode) -> MethodRouter<AppState> {
    any(move |State(state): State<AppState>, req: Request| handle_core_proxy(state, req, mode))
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/auth/status", get(handle_auth_status))
        .route("/api/auth/login", post(handle_auth_login).layer(DefaultBodyLimit::max(MAX_AUTH_BODY_BYTES)))
        .route("/api/auth/logout", post(handle_auth_logout))
        .route("/api/auth/password", post(handle_auth_password).layer(DefaultBodyLimit::max(MAX_AUTH_BODY_BYTES)))
        .route("/api/webui/network", get(handle_get_webui_network).post(handle_save_webui_network))
        .route("/api/rpc/{command}", post(handle_rpc))
        .route("/api/events", get(handle_events))
        .route("/api/upload/temp", post(handle_upload_temp).layer(DefaultBodyLimit::max(crate::upload::MAX_UPLOAD_BYTES + 1024 * 1024)))
        .route("/v0/resource/plugins", proxy_route(CoreProxyMode::PluginResource))
        .route("/v0/resource/plugins/{*rest}", proxy_route(CoreProxyMode::PluginResource))
        .route("/v0/management", proxy_route(CoreProxyMode::ManagementApi))
        .route("/v0/management/{*rest}", proxy_route(CoreProxyMode::ManagementApi))
        .route("/v8/management", proxy_route(CoreProxyMode::ManagementApi))
        .route("/v8/management/{*rest}", proxy_route(CoreProxyMode::ManagementApi))
        .route("/v1/{*rest}", proxy_route(CoreProxyMode::CoreApi))
        .route("/v1beta/{*rest}", proxy_route(CoreProxyMode::CoreApi))
        .route("/openai/v1/{*rest}", proxy_route(CoreProxyMode::CoreApi))
        .route("/backend-api/codex/{*rest}", proxy_route(CoreProxyMode::CoreApi))
        .route("/healthz", proxy_route(CoreProxyMode::CoreApi))
        .fallback(get(handle_static_asset))
        .with_state(state)
}

fn peer_ip(ext: &axum::http::Extensions) -> IpAddr {
    ext.get::<ConnectInfo<SocketAddr>>().map(|ConnectInfo(a)| a.ip()).unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

fn with_api_headers(mut resp: Response) -> Response {
    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    h.insert(header::HeaderName::from_static("referrer-policy"), HeaderValue::from_static("same-origin"));
    resp
}

fn api_ok(data: impl Serialize) -> Response {
    with_api_headers((StatusCode::OK, Json(json!({ "ok": true, "data": data }))).into_response())
}

fn api_ok_empty() -> Response {
    with_api_headers((StatusCode::OK, Json(json!({ "ok": true }))).into_response())
}

fn api_err(status: StatusCode, error: impl Serialize) -> Response {
    with_api_headers((status, Json(json!({ "ok": false, "error": error }))).into_response())
}

fn with_cookie(mut resp: Response, cookie: &str) -> Response {
    if let Ok(val) = HeaderValue::from_str(cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

fn require_auth_csrf(state: &AppState, headers: &HeaderMap, ext: &axum::http::Extensions) -> Result<(), Response> {
    if !state.auth.is_authenticated(headers) {
        return Err(api_err(StatusCode::UNAUTHORIZED, "Authentication required"));
    }
    state.auth.check_csrf(peer_ip(ext), headers).map_err(|r| api_err(StatusCode::FORBIDDEN, r))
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

async fn handle_auth_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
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
    ext: axum::http::Extensions,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Response {
    let peer = peer_ip(&ext);
    if let Err(reason) = state.auth.check_csrf(peer, &headers) {
        return api_err(StatusCode::FORBIDDEN, reason);
    }
    let client_key = state.auth.client_key(peer, &headers);
    if let Err(retry_after) = state.auth.check_rate_limit(&client_key) {
        let mut resp = api_err(
            StatusCode::TOO_MANY_REQUESTS,
            format!("Too many failed login attempts. Try again in {retry_after} seconds."),
        );
        if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, val);
        }
        return resp;
    }
    match state.auth.verify_login_async(body.password, body.remember).await {
        Ok((token, ttl_secs)) => {
            state.auth.clear_login_failures(&client_key);
            if token.is_empty() {
                api_ok_empty()
            } else {
                with_cookie(api_ok_empty(), &state.auth.build_session_cookie(&token, ttl_secs, peer, &headers))
            }
        }
        Err(reason) => {
            state.auth.record_login_failure(&client_key);
            api_err(StatusCode::UNAUTHORIZED, reason)
        }
    }
}

async fn handle_auth_logout(State(state): State<AppState>, ext: axum::http::Extensions, headers: HeaderMap) -> Response {
    let peer = peer_ip(&ext);
    if let Err(reason) = state.auth.check_csrf(peer, &headers) {
        return api_err(StatusCode::FORBIDDEN, reason);
    }
    with_cookie(api_ok_empty(), &state.auth.build_logout_cookie(peer, &headers))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

async fn handle_auth_password(
    State(state): State<AppState>,
    ext: axum::http::Extensions,
    headers: HeaderMap,
    Json(body): Json<ChangePasswordRequest>,
) -> Response {
    let peer = peer_ip(&ext);
    let Some(session) = state.auth.verify_session(&headers) else {
        return api_err(StatusCode::UNAUTHORIZED, "Authentication required");
    };
    if let Err(reason) = state.auth.check_csrf(peer, &headers) {
        return api_err(StatusCode::FORBIDDEN, reason);
    }
    match state.auth.change_password_async(body.current_password, body.new_password, session.remembered).await {
        Ok((token, ttl_secs)) => with_cookie(api_ok_empty(), &state.auth.build_session_cookie(&token, ttl_secs, peer, &headers)),
        Err(error) => api_err(StatusCode::BAD_REQUEST, error),
    }
}

async fn handle_get_webui_network(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !state.auth.is_authenticated(&headers) {
        return api_err(StatusCode::UNAUTHORIZED, "Authentication required");
    }
    api_ok(state.auth.network_settings(&state.runtime))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveWebUiNetworkRequest {
    host: String,
    port: u16,
}

async fn handle_save_webui_network(
    State(state): State<AppState>,
    ext: axum::http::Extensions,
    headers: HeaderMap,
    Json(body): Json<SaveWebUiNetworkRequest>,
) -> Response {
    if let Err(resp) = require_auth_csrf(&state, &headers, &ext) {
        return resp;
    }
    match state.auth.update_network_settings_async(state.runtime.clone(), body.host, body.port).await {
        Ok(settings) => api_ok(settings),
        Err(error) => api_err(StatusCode::BAD_REQUEST, error),
    }
}

async fn handle_rpc(
    State(state): State<AppState>,
    AxumPath(command): AxumPath<String>,
    ext: axum::http::Extensions,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(resp) = require_auth_csrf(&state, &headers, &ext) {
        return resp;
    }
    let payload: Value = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return api_err(StatusCode::BAD_REQUEST, format!("Invalid JSON payload: {e}")),
        }
    };
    match state.services.dispatch_rpc(state.core_app.clone(), command, payload).await {
        Ok(data) => api_ok(data),
        Err(error) => api_err(StatusCode::BAD_REQUEST, error),
    }
}

struct SseClientGuard(Arc<AtomicUsize>);
impl Drop for SseClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn event_stream(
    rx: tokio::sync::broadcast::Receiver<ecpa_core::AppEvent>,
    shutdown: CancellationToken,
    counter: Arc<AtomicUsize>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    counter.fetch_add(1, Ordering::AcqRel);
    let guard = SseClientGuard(counter);
    let initial = futures_util::stream::once(async { Ok(Event::default().comment("connected")) });
    let updates = futures_util::stream::unfold((rx, shutdown, guard), |(mut rx, shutdown, guard)| async move {
        loop {
            tokio::select! {
                biased;
                received = rx.recv() => match received {
                    Ok(ev) => return Some((Ok(Event::default().event("ecpa").data(serde_json::to_string(&ev).unwrap_or_default())), (rx, shutdown, guard))),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                },
                _ = shutdown.cancelled() => return None,
            }
        }
    });
    futures_util::stream::StreamExt::chain(initial, updates)
}

async fn handle_events(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !state.auth.is_authenticated(&headers) {
        return api_err(StatusCode::UNAUTHORIZED, "Authentication required");
    }
    let stream = event_stream(
        state.core_app.subscribe_events(),
        state.shutdown.clone(),
        Arc::clone(&state.active_sse_clients),
    );
    let mut resp = Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(20)).text("keepalive"))
        .into_response();
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache, no-transform"));
    resp.headers_mut().insert(header::HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
    resp
}

async fn handle_upload_temp(
    State(state): State<AppState>,
    ext: axum::http::Extensions,
    headers: HeaderMap,
    multipart: Multipart,
) -> Response {
    if let Err(resp) = require_auth_csrf(&state, &headers, &ext) {
        return resp;
    }
    match stage_multipart_upload(&state.data_dir, multipart).await {
        Ok(staged) => api_ok(staged),
        Err(error) => api_err(StatusCode::BAD_REQUEST, error),
    }
}

async fn handle_core_proxy(state: AppState, req: Request, mode: CoreProxyMode) -> Response {
    if !state.auth.is_authenticated(req.headers()) {
        return api_err(StatusCode::UNAUTHORIZED, "Authentication required");
    }
    if matches!(mode, CoreProxyMode::ManagementApi) && is_blocked_management_proxy_path(req.uri().path()) {
        return api_err(StatusCode::FORBIDDEN, "Direct browser access to generic api-call proxy routes is disabled");
    }
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        if let Err(reason) = state.auth.check_same_origin(peer_ip(req.extensions()), req.headers()) {
            return api_err(StatusCode::FORBIDDEN, reason);
        }
    }
    proxy_to_local_core(&state.core_app, req, mode).await
}

fn is_reserved_backend_path(path: &str) -> bool {
    matches!(path, "/api" | "/v0" | "/v1" | "/v1beta" | "/v8" | "/openai/v1" | "/backend-api" | "/backend-api/codex" | "/healthz")
        || ["/api/", "/v0/", "/v1/", "/v1beta/", "/v8/", "/openai/v1/", "/backend-api/"].iter().any(|p| path.starts_with(p))
}

fn cow_to_body(data: Cow<'static, [u8]>) -> Body {
    match data {
        Cow::Borrowed(slice) => Body::from(Bytes::from_static(slice)),
        Cow::Owned(vec) => Body::from(vec),
    }
}

async fn handle_static_asset(State(state): State<AppState>, req: Request) -> Response {
    let raw_path = req.uri().path();
    if is_reserved_backend_path(raw_path) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let trimmed = raw_path.trim_start_matches('/');
    let rel_path = if trimmed.is_empty() { "index.html" } else { trimmed };

    if let Some(static_dir) = state.static_dir.as_deref() {
        return serve_from_disk(static_dir, rel_path).await;
    }
    for candidate in [Some(rel_path), (!rel_path.contains('.')).then_some("index.html")].into_iter().flatten() {
        if let Some(data) = (state.embedded_asset)(candidate) {
            return build_asset_response(candidate, cow_to_body(data));
        }
    }
    (
        StatusCode::NOT_FOUND,
        "Frontend assets not found. Build the frontend (`bun run build`) or pass `--static-dir <path>`.",
    )
        .into_response()
}

async fn serve_from_disk(root: &Path, rel_path: &str) -> Response {
    let Ok(canonical_root) = tokio::fs::canonicalize(root).await else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let safe_join = |candidate: &str| -> Option<PathBuf> {
        let mut out = canonical_root.clone();
        for component in Path::new(candidate).components() {
            match component {
                std::path::Component::Normal(part) => out.push(part),
                _ => return None,
            }
        }
        Some(out)
    };
    for candidate in [Some(rel_path), (!rel_path.contains('.')).then_some("index.html")]
        .into_iter()
        .flatten()
    {
        let Some(path) = safe_join(candidate) else {
            continue;
        };
        let Ok(canonical_path) = tokio::fs::canonicalize(&path).await else {
            continue;
        };
        if !canonical_path.starts_with(&canonical_root) {
            return (StatusCode::NOT_FOUND, "Not found").into_response();
        }
        if tokio::fs::metadata(&canonical_path)
            .await
            .is_ok_and(|m| m.is_file())
        {
            if let Ok(bytes) = tokio::fs::read(&canonical_path).await {
                return build_asset_response(candidate, Body::from(bytes));
            }
        }
    }
    (StatusCode::NOT_FOUND, "Not found").into_response()
}

fn build_asset_response(path: &str, body: Body) -> Response {
    let mime = mime_guess::from_path(path).first_raw().unwrap_or("application/octet-stream");
    let cache_control = if path == "index.html" {
        "no-cache"
    } else if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static(mime))
        .header(header::CACHE_CONTROL, HeaderValue::from_static(cache_control))
        .header(header::HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"))
        .header(header::HeaderName::from_static("referrer-policy"), HeaderValue::from_static("same-origin"))
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    if path == "index.html" {
        resp.headers_mut().insert(header::HeaderName::from_static("x-frame-options"), HeaderValue::from_static("SAMEORIGIN"));
    }
    resp
}

pub fn load_tls_acceptor(cert_path: &Path, key_path: &Path) -> Result<TlsAcceptor, String> {
    ecpa_reverse_proxy::load_tls_server_config(cert_path, key_path, false).map(TlsAcceptor::from)
}

pub struct BoundWebServer {
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
}

pub async fn bind_server(config: &WebServerConfig) -> Result<BoundWebServer, String> {
    let addr = config.socket_addr()?;
    let listener = TcpListener::bind(addr).await.map_err(|e| format!("Failed to bind {addr}: {e}"))?;
    let tls = match (config.tls_cert.as_deref(), config.tls_key.as_deref()) {
        (Some(cert), Some(key)) => Some(load_tls_acceptor(cert, key)?),
        _ => None,
    };
    Ok(BoundWebServer { listener, tls })
}

pub async fn serve(config: &WebServerConfig, router: Router, shutdown: CancellationToken) -> Result<(), String> {
    serve_bound(bind_server(config).await?, router, shutdown).await
}

pub async fn serve_bound(bound: BoundWebServer, router: Router, shutdown: CancellationToken) -> Result<(), String> {
    if shutdown.is_cancelled() {
        return Ok(());
    }
    if let Some(acceptor) = bound.tls {
        serve_tls(bound.listener, acceptor, router, shutdown).await
    } else {
        serve_http_with_shutdown(bound.listener, router, shutdown, GRACEFUL_SHUTDOWN_DRAIN_TIMEOUT).await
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
    let nodelay = listener.tap_io(|stream| { let _ = stream.set_nodelay(true); });
    let mut server = Box::pin(
        axum::serve(nodelay, router.into_make_service_with_connect_info::<SocketAddr>())
            .with_graceful_shutdown(async move { serve_shutdown.cancelled().await })
            .into_future(),
    );
    tokio::select! {
        result = &mut server => result.map_err(|e| format!("WebUI HTTP server error: {e}")),
        _ = shutdown.cancelled() => match tokio::time::timeout(drain_timeout, server).await {
            Ok(result) => result.map_err(|e| format!("WebUI HTTP server error: {e}")),
            Err(_) => {
                eprintln!("WebUI HTTP server graceful shutdown timed out after {}s; closing remaining connections", drain_timeout.as_secs());
                Ok(())
            }
        }
    }
}

async fn serve_tls(listener: TcpListener, acceptor: TlsAcceptor, router: Router, shutdown: CancellationToken) -> Result<(), String> {
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            accepted = listener.accept() => {
                let (tcp_stream, peer_addr) = match accepted {
                    Ok(conn) => conn,
                    Err(e) => { eprintln!("TLS accept error: {e}"); continue; }
                };
                let _ = tcp_stream.set_nodelay(true);
                let (acceptor, router) = (acceptor.clone(), router.clone());
                tokio::spawn(async move {
                    let Ok(tls_stream) = acceptor.accept(tcp_stream).await else { return; };
                    let service = hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                        let router = router.clone();
                        async move {
                            let mut axum_req = req.map(Body::new);
                            axum_req.extensions_mut().insert(ConnectInfo(peer_addr));
                            router.oneshot(axum_req).await
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls_stream), service).await;
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
