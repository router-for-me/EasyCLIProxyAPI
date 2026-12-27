use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU64, Ordering}, Arc, LazyLock, RwLock},
    time::{Duration, UNIX_EPOCH},
};

use ecpa_core::core_config::{
    core_config_uses_v8, lock_core_config_file, nested_yaml_value, patch_existing_core_config,
    read_core_config_document,
};
pub use ecpa_core::reverse_proxy::{
    harden_core_config_document, prepare_core_start, ReverseProxyConfig,
};
use http_body_util::{combinators::BoxBody, BodyExt, Full};
use hyper::{body::Bytes, header::{HeaderName, HeaderValue}, HeaderMap, StatusCode};
use hyper_util::{client::legacy::{connect::HttpConnector, Client}, rt::{TokioExecutor, TokioIo}};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use tokio_rustls::TlsAcceptor;

type ProxyClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, hyper::body::Incoming>;

#[cfg(test)]
mod real_kernel_tests;

#[cfg(unix)]
type FileStamp = (PathBuf, u64, Option<u128>, (i64, i64), u64);
#[cfg(not(unix))]
type FileStamp = (PathBuf, u64, Option<u128>);

fn file_stamp(path: &Path, meta: &std::fs::Metadata) -> FileStamp {
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (path.to_path_buf(), meta.len(), mtime, (meta.ctime(), meta.ctime_nsec()), meta.ino())
    }
    #[cfg(not(unix))]
    (path.to_path_buf(), meta.len(), mtime)
}

static INSTALLED_HARDENING_CACHE: LazyLock<RwLock<Option<(FileStamp, ReverseProxyHardening)>>> =
    LazyLock::new(|| RwLock::new(None));

fn update_hardening_cache(path: &Path, meta: Option<std::fs::Metadata>, hardening: &ReverseProxyHardening) {
    if let Some(meta) = meta.filter(std::fs::Metadata::is_file) {
        if let Ok(mut cache) = INSTALLED_HARDENING_CACHE.write() {
            *cache = Some((file_stamp(path, &meta), hardening.clone()));
        }
    }
}

fn read_proxy_config_document(document: &serde_norway::Value) -> Result<Option<ReverseProxyConfig>, String> {
    document
        .get("reverse-proxy")
        .map(|v| serde_norway::from_value(v.clone()).map_err(|e| format!("Failed to read reverse proxy configuration: {e}")))
        .transpose()
}

fn configured_core_port(document: &serde_norway::Value) -> Result<Option<u16>, String> {
    let port = if core_config_uses_v8(document) {
        document.get("server").and_then(|s| s.get("port"))
    } else {
        document.get("port")
    };
    port.map(|p| {
        p.as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .filter(|&p| p != 0)
            .ok_or_else(|| "Kernel port must be between 1 and 65535".to_string())
    })
    .transpose()
}

fn read_pem_certs(cert_path: &Path, missing_err: &str, open_err: &str, parse_err: &str, empty_err: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    if !cert_path.exists() {
        return Err(missing_err.to_string());
    }
    let file = File::open(cert_path).map_err(|e| format!("{open_err}: {e}"))?;
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{parse_err}: {e}"))?;
    if certs.is_empty() {
        return Err(empty_err.to_string());
    }
    Ok(certs)
}

fn core_forward_client(config: &ReverseProxyConfig) -> Result<(ProxyClient, bool, u16), String> {
    let (mut roots, mut tls_enabled, mut core_port) = (rustls::RootCertStore::empty(), false, None);
    {
        let _config_guard = lock_core_config_file()?;
        let install_dir = ecpa_core::core_runtime::core_install_dir()?;
        if install_dir.join(ecpa_core::CORE_CONFIG_FILE).is_file() {
            let (_, document) = read_core_config_document()?;
            core_port = configured_core_port(&document)?;
            let tls = ecpa_core::core_config::core_tls_settings_from_value(&document)?;
            tls_enabled = tls.enabled;
            if tls_enabled {
                let cert_path = install_dir.join(&tls.cert);
                let open_msg = format!("Failed to read kernel TLS certificate '{}'", cert_path.display());
                let certs = read_pem_certs(
                    &cert_path,
                    &open_msg,
                    &open_msg,
                    "Invalid kernel TLS certificate",
                    "Kernel TLS certificate file contains no certificates",
                )?;
                for cert in certs {
                    roots.add(cert).map_err(|e| format!("Invalid kernel TLS certificate: {e}"))?;
                }
            }
        }
    }
    let target_port = match config.target_port {
        0 => core_port.ok_or_else(|| "Reverse proxy target port follows the kernel port, but no kernel port is configured".to_string())?,
        port => port,
    };
    let tls = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_nodelay(true);
    let connector = hyper_rustls::HttpsConnectorBuilder::new()
        .with_tls_config(tls)
        .https_or_http()
        .enable_http1()
        .wrap_connector(http);
    Ok((Client::builder(TokioExecutor::new()).build(connector), tls_enabled, target_port))
}

#[cfg(test)]
fn read_saved_proxy_config_for_test() -> Result<Option<ReverseProxyConfig>, String> {
    read_gui_proxy_config_at(&ecpa_core::core_runtime::core_base_dir()?)
}

fn read_gui_proxy_config_at(base_dir: &Path) -> Result<Option<ReverseProxyConfig>, String> {
    let path = base_dir.join(ecpa_core::GUI_CONFIG_FILE);
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Failed to read GUI configuration {}: {e}", path.display())),
    };
    Ok(toml::from_str::<ecpa_core::GuiConfigFile>(&content)
        .map_err(|e| format!("Failed to parse GUI configuration: {e}"))?
        .reverse_proxy)
}

fn read_saved_proxy_config(gui_state: Option<&ecpa_core::GuiConfigState>) -> Result<Option<ReverseProxyConfig>, String> {
    let base_dir = ecpa_core::core_runtime::core_base_dir()?;
    if let Some(config) = read_gui_proxy_config_at(&base_dir)? {
        return Ok(Some(config));
    }
    migrate_proxy_config_inner(&base_dir, &ecpa_core::core_runtime::core_install_dir()?, gui_state, false)
}

#[cfg(test)]
fn migrate_proxy_config_from_kernel_at(
    base_dir: &Path,
    kernel_dir: &Path,
    gui_state: Option<&ecpa_core::GuiConfigState>,
) -> Result<(), String> {
    migrate_proxy_config_inner(base_dir, kernel_dir, gui_state, true).map(|_| ())
}

fn migrate_proxy_config_inner(
    base_dir: &Path,
    kernel_dir: &Path,
    gui_state: Option<&ecpa_core::GuiConfigState>,
    check_gui_file: bool,
) -> Result<Option<ReverseProxyConfig>, String> {
    if check_gui_file {
        if let Some(existing) = read_gui_proxy_config_at(base_dir)? {
            return Ok(Some(existing));
        }
    }
    if let Some(existing) = gui_state.and_then(|s| s.snapshot().ok()).and_then(|c| c.reverse_proxy) {
        return Ok(Some(existing));
    }
    let config_path = kernel_dir.join(ecpa_core::CORE_CONFIG_FILE);
    let Some(kernel_config) = read_kernel_proxy_config_at(&config_path)? else {
        return Ok(None);
    };
    if persist_proxy_config_in_gui_state(kernel_config.clone(), base_dir, gui_state)?.is_some() {
        if let Err(e) = remove_kernel_proxy_config_at(&config_path) {
            eprintln!("Failed to remove reverse proxy settings from the kernel configuration: {e}");
        }
        return Ok(Some(kernel_config));
    }
    Ok(None)
}

fn read_kernel_proxy_config_at(config_path: &Path) -> Result<Option<ReverseProxyConfig>, String> {
    if !config_path.is_file() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(config_path)
        .map_err(|e| format!("Failed to read kernel configuration {}: {e}", config_path.display()))?;
    if !content.contains("reverse-proxy") {
        return Ok(None);
    }
    let doc = serde_norway::from_str::<serde_norway::Value>(&content)
        .map_err(|e| format!("Failed to parse kernel configuration: {e}"))?;
    read_proxy_config_document(&doc)
}

fn remove_kernel_proxy_config_at(config_path: &Path) -> Result<(), String> {
    let _config_guard = lock_core_config_file()?;
    let content = match std::fs::read_to_string(config_path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Failed to read kernel configuration {}: {e}", config_path.display())),
    };
    if !content.contains("reverse-proxy") {
        return Ok(());
    }
    if let Some(updated) = ecpa_core::core_config::remove_core_yaml_section(&content, "reverse-proxy")? {
        ecpa_core::core_config::write_bytes_atomically(config_path, updated.as_bytes())?;
    }
    Ok(())
}

fn attach_saved_proxy_config(config: ReverseProxyConfig, base_dir: &Path) -> Result<ecpa_core::GuiConfigFile, String> {
    let path = base_dir.join(ecpa_core::GUI_CONFIG_FILE);
    let mut gui_config = std::fs::read_to_string(&path)
        .ok()
        .and_then(|c| toml::from_str::<ecpa_core::GuiConfigFile>(&c).ok())
        .unwrap_or_default();
    gui_config.reverse_proxy = Some(config);
    ecpa_core::core_config::write_gui_config_to_path(&gui_config, &path)?;
    Ok(gui_config)
}

fn persist_proxy_config_in_gui_state(
    config: ReverseProxyConfig,
    base_dir: &Path,
    gui_state: Option<&ecpa_core::GuiConfigState>,
) -> Result<Option<ecpa_core::GuiConfigFile>, String> {
    let saved = attach_saved_proxy_config(config.clone(), base_dir)?;
    let Some(gui_state) = gui_state else {
        return Ok(Some(saved));
    };
    gui_state.update(|g| { g.reverse_proxy = Some(config.clone()); Ok(()) }).map_err(|e| {
        eprintln!("Failed to keep reverse proxy settings in the in-memory GUI settings: {e}");
        e
    })?;
    Ok(gui_state.snapshot().ok().filter(|s| s.reverse_proxy.as_ref() == Some(&config)))
}

fn persist_proxy_config(config: &ReverseProxyConfig, app: Option<&ecpa_core::runtime::AppHandle>) -> Result<(), String> {
    let base_dir = ecpa_core::core_runtime::core_base_dir()?;
    let gui_state = app.map(|a| a.state::<ecpa_core::GuiConfigState>());
    if persist_proxy_config_in_gui_state(config.clone(), &base_dir, gui_state.as_deref())?.is_none() {
        return Err("Failed to store reverse proxy settings in the GUI configuration".to_string());
    }
    if let Ok(install_dir) = ecpa_core::core_runtime::core_install_dir() {
        if let Err(e) = remove_kernel_proxy_config_at(&install_dir.join(ecpa_core::CORE_CONFIG_FILE)) {
            eprintln!("Failed to remove reverse proxy settings from the kernel configuration: {e}");
        }
    }
    Ok(())
}

fn describe_bind_error(bind_addr: &str, error: &std::io::Error) -> String {
    #[cfg(windows)]
    let access_denied = error.kind() == std::io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(10013);
    #[cfg(not(windows))]
    let access_denied = error.raw_os_error() == Some(libc::EACCES);
    let base = format!("Failed to bind listener on {bind_addr}: {error}");
    if !access_denied {
        return base;
    }
    let port = bind_addr.rsplit(':').next().unwrap_or(bind_addr);
    format!(
        "{base}. Listening on port {port} is not allowed by the operating system; \
         the port may be reserved or inside an excluded port range \
         (Windows: `netsh interface ipv4 show excludedportrange protocol=tcp`). \
         Choose a different listen port or reserve port {port} for this application."
    )
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReverseProxyHardening {
    pub loopback_bind: bool,
    pub trusted_proxies: bool,
    pub restart_required: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReverseProxyState {
    pub running: bool,
    pub listening: Option<String>,
    pub target: Option<String>,
    pub requests_total: u64,
    pub error: Option<String>,
    pub hardening: ReverseProxyHardening,
    pub config: Option<ReverseProxyConfig>,
}

pub fn read_core_hardening(document: &serde_norway::Value) -> ReverseProxyHardening {
    let (host_val, proxies_val) = document.as_mapping().map_or((None, None), |root| {
        if core_config_uses_v8(document) {
            (nested_yaml_value(root, &["server", "host"]), nested_yaml_value(root, &["server", "trusted-proxies"]))
        } else {
            (nested_yaml_value(root, &["host"]), nested_yaml_value(root, &["trusted-proxies"]))
        }
    });
    ReverseProxyHardening {
        loopback_bind: host_val.and_then(|v| v.as_str()) == Some("127.0.0.1"),
        trusted_proxies: proxies_val
            .and_then(|v| v.as_sequence())
            .is_some_and(|seq| seq.iter().any(|item| item.as_str() == Some("127.0.0.1"))),
        restart_required: false,
    }
}

pub fn apply_core_hardening() -> Result<ReverseProxyHardening, String> {
    let config_path = ecpa_core::core_runtime::core_install_dir()?.join(ecpa_core::CORE_CONFIG_FILE);
    if !config_path.is_file() {
        return Err("Kernel configuration has not been generated. Start the CPA kernel first".to_string());
    }
    let mut changed = false;
    patch_existing_core_config(|doc| {
        changed = harden_core_config_document(doc)?;
        Ok(changed)
    })?;
    let _guard = lock_core_config_file()?;
    let (_, doc) = read_core_config_document()?;
    let mut hardening = read_core_hardening(&doc);
    update_hardening_cache(&config_path, std::fs::metadata(&config_path).ok(), &hardening);
    hardening.restart_required = changed;
    Ok(hardening)
}

pub fn read_installed_core_hardening() -> ReverseProxyHardening {
    let Ok(install_dir) = ecpa_core::core_runtime::core_install_dir() else {
        return ReverseProxyHardening::default();
    };
    let config_path = install_dir.join(ecpa_core::CORE_CONFIG_FILE);
    let Ok(meta) = std::fs::metadata(&config_path) else {
        return ReverseProxyHardening::default();
    };
    if !meta.is_file() {
        return ReverseProxyHardening::default();
    }
    let stamp = file_stamp(&config_path, &meta);
    if let Ok(cache) = INSTALLED_HARDENING_CACHE.read() {
        if let Some((cached_stamp, cached)) = cache.as_ref() {
            if *cached_stamp == stamp {
                return cached.clone();
            }
        }
    }
    let Ok(_guard) = lock_core_config_file() else {
        return ReverseProxyHardening::default();
    };
    match read_core_config_document() {
        Ok((_, doc)) => {
            let hardening = read_core_hardening(&doc);
            update_hardening_cache(&config_path, std::fs::metadata(&config_path).ok(), &hardening);
            hardening
        }
        Err(_) => ReverseProxyHardening::default(),
    }
}

/// Zero-allocation RFC 9110 hop-by-hop header check shared across reverse-proxy and WebUI proxy.
pub fn is_hop_by_hop_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("connection")
        || name.eq_ignore_ascii_case("keep-alive")
        || name.eq_ignore_ascii_case("te")
        || name.eq_ignore_ascii_case("trailer")
        || name.eq_ignore_ascii_case("transfer-encoding")
        || name.eq_ignore_ascii_case("upgrade")
        || (name.len() >= 6 && name.as_bytes()[..6].eq_ignore_ascii_case(b"proxy-"))
}

pub fn is_hop_by_hop(name: &HeaderName) -> bool {
    is_hop_by_hop_name(name.as_str())
}

pub fn connection_header_tokens<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    values.into_iter().flat_map(|s| s.split(',')).map(str::trim).filter(|t| !t.is_empty()).collect()
}

pub fn has_connection_token(tokens: &[&str], name: &str) -> bool {
    tokens.iter().any(|t| t.eq_ignore_ascii_case(name))
}

fn filter_hop_by_hop_headers(headers: &HeaderMap, extra_skip: &[&str]) -> HeaderMap {
    let tokens = connection_header_tokens(
        headers.get_all(hyper::header::CONNECTION).iter().filter_map(|v| v.to_str().ok()),
    );
    let mut filtered = HeaderMap::with_capacity(headers.len());
    for (name, value) in headers {
        let s = name.as_str();
        if is_hop_by_hop_name(s)
            || has_connection_token(&tokens, s)
            || extra_skip.iter().any(|skip| s.eq_ignore_ascii_case(skip))
        {
            continue;
        }
        filtered.append(name.clone(), value.clone());
    }
    filtered
}

pub fn prepare_forwarded_headers(headers: &HeaderMap, peer_ip: &str) -> HeaderMap {
    let mut forwarded = filter_hop_by_hop_headers(headers, &["x-forwarded-for", "x-forwarded-proto"]);
    if let Ok(val) = HeaderValue::from_str(peer_ip) {
        forwarded.insert(HeaderName::from_static("x-forwarded-for"), val);
    }
    forwarded.insert(HeaderName::from_static("x-forwarded-proto"), HeaderValue::from_static("https"));
    forwarded
}

pub fn prepare_response_headers(headers: &HeaderMap) -> HeaderMap {
    filter_hop_by_hop_headers(headers, &[])
}

pub fn build_target_uri(target_port: u16, original_uri: &hyper::Uri) -> Result<hyper::Uri, String> {
    build_target_uri_with_scheme(target_port, original_uri, "http")
}

fn build_target_uri_with_scheme(target_port: u16, original_uri: &hyper::Uri, scheme: &str) -> Result<hyper::Uri, String> {
    let raw = original_uri.path_and_query().map(|pq| pq.as_str()).unwrap_or_else(|| {
        let path = original_uri.path();
        if path.is_empty() { "/" } else { path }
    });
    let slash = if raw.starts_with('/') { "" } else { "/" };
    format!("{scheme}://127.0.0.1:{target_port}{slash}{raw}")
        .parse()
        .map_err(|e| format!("Failed to build target URI from '{original_uri}': {e}"))
}

#[allow(dead_code)]
pub fn build_target_url(target_port: u16, original_uri: &hyper::Uri) -> Result<String, String> {
    build_target_uri(target_port, original_uri).map(|uri| uri.to_string())
}

pub fn normalize_proxy_config(mut config: ReverseProxyConfig) -> ReverseProxyConfig {
    let trimmed = config.listen_host.trim().trim_start_matches('[').trim_end_matches(']');
    config.listen_host = if trimmed.is_empty() { "0.0.0.0" } else { trimmed }.to_string();
    config.cert_path = config.cert_path.trim().to_string();
    config.key_path = config.key_path.trim().to_string();
    config
}

fn format_bind_addr(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

pub fn validate_config(config: &ReverseProxyConfig) -> Result<(), String> {
    let raw_host = config.listen_host.trim().trim_start_matches('[').trim_end_matches(']');
    if raw_host.is_empty() {
        return Err("Listen host cannot be empty".to_string());
    }
    if !raw_host.eq_ignore_ascii_case("localhost") && raw_host.parse::<std::net::IpAddr>().is_err() {
        return Err("Listen host must be localhost or a valid IPv4/IPv6 address".to_string());
    }
    if config.cert_path.trim().is_empty() {
        return Err("Certificate path cannot be empty".to_string());
    }
    if config.key_path.trim().is_empty() {
        return Err("Private key path cannot be empty".to_string());
    }
    Ok(())
}

/// Shared PEM TLS server loader used by both `ecpa-reverse-proxy` and `ecpa-web-server`.
pub fn load_tls_server_config(cert_path: &Path, key_path: &Path, alpn_http1: bool) -> Result<Arc<rustls::ServerConfig>, String> {
    let certs = read_pem_certs(
        cert_path,
        &format!("Certificate file does not exist: {}", cert_path.display()),
        &format!("Failed to read certificate file '{}'", cert_path.display()),
        &format!("Failed to parse certificate PEM in '{}'", cert_path.display()),
        &format!("No certificates found in '{}'", cert_path.display()),
    )?;
    if !key_path.exists() {
        return Err(format!("Private key file does not exist: {}", key_path.display()));
    }
    let key_file = File::open(key_path).map_err(|e| format!("Failed to read private key file '{}': {e}", key_path.display()))?;
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut BufReader::new(key_file))
        .map_err(|e| format!("Failed to parse private key PEM in '{}': {e}", key_path.display()))?
        .ok_or_else(|| format!("No private key found in '{}'", key_path.display()))?;

    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("Invalid TLS certificate/key configuration: {e}"))?;
    if alpn_http1 {
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    }
    Ok(Arc::new(cfg))
}

pub fn load_tls_config(config: &ReverseProxyConfig) -> Result<Arc<rustls::ServerConfig>, String> {
    load_tls_server_config(Path::new(&config.cert_path), Path::new(&config.key_path), true)
}

fn text_error(status: StatusCode, body: String) -> hyper::Response<BoxBody<Bytes, hyper::Error>> {
    hyper::Response::builder()
        .status(status)
        .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Full::new(Bytes::from(body)).map_err(|e| match e {}).boxed())
        .unwrap()
}

async fn handle_forward(
    req: hyper::Request<hyper::body::Incoming>,
    client: ProxyClient,
    target_port: u16,
    target_tls: bool,
    peer_ip: String,
    requests_total: Arc<AtomicU64>,
) -> Result<hyper::Response<BoxBody<Bytes, hyper::Error>>, std::convert::Infallible> {
    requests_total.fetch_add(1, Ordering::Relaxed);
    let (parts, body) = req.into_parts();
    let target_uri = match build_target_uri_with_scheme(target_port, &parts.uri, if target_tls { "https" } else { "http" }) {
        Ok(uri) => uri,
        Err(err) => return Ok(text_error(StatusCode::BAD_REQUEST, format!("Bad Request: {err}"))),
    };
    let mut req_builder = hyper::Request::builder().method(parts.method).uri(target_uri);
    if let Some(h) = req_builder.headers_mut() {
        *h = prepare_forwarded_headers(&parts.headers, &peer_ip);
    }
    let forwarded_req = match req_builder.body(body) {
        Ok(req) => req,
        Err(err) => return Ok(text_error(StatusCode::INTERNAL_SERVER_ERROR, format!("Internal Server Error: {err}"))),
    };
    Ok(match client.request(forwarded_req).await {
        Ok(backend_resp) => {
            let (resp_parts, resp_body) = backend_resp.into_parts();
            let mut resp_builder = hyper::Response::builder().status(resp_parts.status);
            if let Some(h) = resp_builder.headers_mut() {
                *h = prepare_response_headers(&resp_parts.headers);
            }
            resp_builder.body(resp_body.boxed()).unwrap()
        }
        Err(err) => text_error(StatusCode::BAD_GATEWAY, format!("Bad Gateway: upstream target connection failed: {err}")),
    })
}

#[derive(Default)]
struct ReverseProxyInner {
    running: bool,
    listening: Option<String>,
    target: Option<String>,
    error: Option<String>,
    stored_config: Option<ReverseProxyConfig>,
    hardening: ReverseProxyHardening,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    server_task: Option<tokio::task::JoinHandle<()>>,
    listener: Option<Arc<tokio::net::TcpListener>>,
}

impl ReverseProxyInner {
    fn clear_runtime(&mut self) {
        self.running = false;
        self.listening = None;
        self.target = None;
        self.listener = None;
    }
}

fn accept_retry_delay(error: &std::io::Error, consecutive_errors: u32) -> Option<Duration> {
    let transient = matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted | std::io::ErrorKind::ConnectionAborted
    );
    #[cfg(unix)]
    let transient = transient || matches!(error.raw_os_error(), Some(libc::EMFILE) | Some(libc::ENFILE));
    #[cfg(windows)]
    let transient = transient || error.raw_os_error() == Some(10024);
    (transient && consecutive_errors < 10)
        .then(|| Duration::from_millis((50_u64 << consecutive_errors.saturating_sub(1).min(2)).min(200)))
}

#[derive(Clone, Default)]
pub struct ReverseProxyManagerState {
    inner: Arc<std::sync::Mutex<ReverseProxyInner>>,
    requests_total: Arc<AtomicU64>,
    operation: Arc<tokio::sync::Mutex<()>>,
}

impl ReverseProxyManagerState {
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, ReverseProxyInner>, String> {
        self.inner.lock().map_err(|e| format!("Failed to acquire state lock: {e}"))
    }

    pub fn get_state(&self) -> Result<ReverseProxyState, String> {
        let mut guard = self.lock_inner()?;
        if guard.running && guard.server_task.as_ref().is_some_and(|t| t.is_finished()) {
            guard.clear_runtime();
            guard.error = Some("Reverse proxy listener task stopped unexpectedly".to_string());
            eprintln!("Reverse proxy listener task stopped unexpectedly");
        }
        Ok(ReverseProxyState {
            running: guard.running,
            listening: guard.listening.clone(),
            target: guard.target.clone(),
            requests_total: self.requests_total.load(Ordering::Relaxed),
            error: guard.error.clone(),
            hardening: guard.hardening.clone(),
            config: guard.stored_config.clone(),
        })
    }

    #[cfg(test)]
    pub async fn stop(&self) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        self.stop_inner().await
    }

    async fn stop_inner(&self) -> Result<ReverseProxyState, String> {
        let (shutdown_tx, server_task) = {
            let mut guard = self.lock_inner()?;
            guard.clear_runtime();
            (guard.shutdown_tx.take(), guard.server_task.take())
        };
        if let Some(tx) = shutdown_tx {
            let _ = tx.send(());
        }
        if let Some(task) = server_task {
            let _ = task.await;
        }
        self.get_state()
    }

    #[cfg(test)]
    pub async fn start<A: Into<Option<ecpa_core::runtime::AppHandle>>>(
        &self,
        config: ReverseProxyConfig,
        app: A,
    ) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        self.start_candidate(config, app.into(), false).await
    }

    fn fail_start(&self, error: String) -> Result<ReverseProxyState, String> {
        eprintln!("Reverse proxy failed: {error}");
        let mut guard = self.lock_inner()?;
        // Validation can fail before replacing the listener, or after it was restored.
        if !guard.running { guard.clear_runtime(); }
        guard.error = Some(error.clone());
        Err(error)
    }

    async fn bind_or_reuse_listener(&self, config: &ReverseProxyConfig) -> Result<Arc<tokio::net::TcpListener>, String> {
        let retained = {
            let guard = self.lock_inner()?;
            guard
                .stored_config
                .as_ref()
                .filter(|prev| {
                    prev.listen_host == config.listen_host
                        && prev.listen_port == config.listen_port
                        && guard.running
                        && guard.server_task.as_ref().is_some_and(|t| !t.is_finished())
                })
                .and(guard.listener.clone())
        };
        if let Some(listener) = retained {
            return Ok(listener);
        }
        let bind_addr = format_bind_addr(&config.listen_host, config.listen_port);
        match tokio::net::TcpListener::bind((config.listen_host.as_str(), config.listen_port)).await {
            Ok(listener) => Ok(Arc::new(listener)),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                let prev = self.get_state()?;
                let can_rebind = prev.running && prev.config.as_ref().is_some_and(|p| {
                    p.listen_port == config.listen_port && p.listen_host != config.listen_host
                });
                if !can_rebind {
                    return Err(describe_bind_error(&bind_addr, &error));
                }
                self.stop_inner().await?;
                tokio::net::TcpListener::bind((config.listen_host.as_str(), config.listen_port))
                    .await
                    .map(Arc::new)
                    .map_err(|e| describe_bind_error(&bind_addr, &e))
            }
            Err(err) => Err(describe_bind_error(&bind_addr, &err)),
        }
    }

    async fn start_candidate(
        &self,
        config: ReverseProxyConfig,
        app: Option<ecpa_core::runtime::AppHandle>,
        persist: bool,
    ) -> Result<ReverseProxyState, String> {
        let previous = self.get_state()?;
        match self.start_candidate_inner(config, app, persist).await {
            Ok(state) => Ok(state),
            Err(error) => {
                if previous.running && !self.get_state()?.running {
                    if let Some(prev_cfg) = previous.config {
                        if let Err(rollback) = Box::pin(self.start_candidate(prev_cfg, None, false)).await {
                            return self.fail_start(format!("{error}; failed to restore previous listener: {rollback}"));
                        }
                    }
                }
                self.fail_start(error)
            }
        }
    }

    async fn start_candidate_inner(
        &self,
        config: ReverseProxyConfig,
        app: Option<ecpa_core::runtime::AppHandle>,
        persist: bool,
    ) -> Result<ReverseProxyState, String> {
        validate_config(&config)?;
        let config = normalize_proxy_config(config);
        let acceptor = TlsAcceptor::from(load_tls_config(&config)?);
        let listener = self.bind_or_reuse_listener(&config).await?;
        let listening_addr = listener.local_addr().map_err(|e| format!("Failed to read listener address: {e}"))?.to_string();

        let mut hardening = apply_core_hardening().unwrap_or_else(|err| {
            eprintln!("Reverse proxy hardening failed: {err}");
            ReverseProxyHardening::default()
        });
        if let Some(app_handle) = app.as_ref() {
            if hardening.loopback_bind {
                if let Err(e) = app_handle.state::<ecpa_core::GuiConfigState>().update(|g| {
                    g.host = "127.0.0.1".to_string();
                    g.allow_lan = false;
                    Ok(())
                }) {
                    eprintln!("Failed to sync hardened host into GUI configuration: {e}");
                }
            }
            if hardening.restart_required {
                match ecpa_core::core_runtime::restart_core_for_proxy(app_handle.clone()).await {
                    Ok(_) => hardening.restart_required = false,
                    Err(e) => eprintln!("Reverse proxy hardening failed: Failed to restart CPA kernel: {e}"),
                }
            }
        }

        let (client, target_tls, target_port) = core_forward_client(&config)?;
        if persist {
            persist_proxy_config(&config, app.as_ref())?;
        }
        self.stop_inner().await?;

        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let (requests_total, inner) = (self.requests_total.clone(), Arc::downgrade(&self.inner));
        let mut guard = self.lock_inner()?;
        guard.listener = Some(listener.clone());

        let server_task = tokio::spawn(async move {
            let mut consecutive_errors = 0;
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    res = listener.accept() => match res {
                        Ok((tcp_stream, peer_addr)) => {
                            consecutive_errors = 0;
                            let _ = tcp_stream.set_nodelay(true);
                            let (acceptor, client, requests_total, peer_ip) =
                                (acceptor.clone(), client.clone(), requests_total.clone(), peer_addr.ip().to_string());
                            tokio::spawn(async move {
                                let Ok(tls_stream) = acceptor.accept(tcp_stream).await.map_err(|e| {
                                    eprintln!("Reverse proxy TLS handshake failed for {peer_addr}: {e}");
                                }) else { return; };
                                let service = hyper::service::service_fn(move |req| {
                                    handle_forward(req, client.clone(), target_port, target_tls, peer_ip.clone(), requests_total.clone())
                                });
                                let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tls_stream), service).await;
                            });
                        }
                        Err(error) => {
                            consecutive_errors += 1;
                            if let Some(delay) = accept_retry_delay(&error, consecutive_errors) {
                                eprintln!("Reverse proxy listener accept retry {consecutive_errors}: {error}");
                                tokio::select! { _ = &mut shutdown_rx => break, _ = tokio::time::sleep(delay) => continue }
                            }
                            let msg = format!("Reverse proxy listener accept failed: {error}");
                            eprintln!("{msg}");
                            if let Some(inner) = inner.upgrade() {
                                if let Ok(mut g) = inner.lock() { g.error = Some(msg); }
                            }
                            break;
                        }
                    }
                }
            }
            if let Some(inner) = inner.upgrade() {
                if let Ok(mut g) = inner.lock() { g.clear_runtime(); }
            }
        });

        guard.running = true;
        guard.listening = Some(listening_addr.clone());
        guard.target = Some(format!("127.0.0.1:{target_port}"));
        guard.error = None;
        guard.stored_config = Some(config);
        guard.hardening = hardening;
        guard.shutdown_tx = Some(shutdown_tx);
        guard.server_task = Some(server_task);
        drop(guard);
        eprintln!("Reverse proxy listening on {listening_addr}");
        self.get_state()
    }

    #[cfg(test)]
    pub async fn apply<A: Into<Option<ecpa_core::runtime::AppHandle>>>(
        &self,
        config: ReverseProxyConfig,
        app: A,
    ) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        self.apply_inner(config, app.into()).await
    }

    async fn apply_inner(&self, config: ReverseProxyConfig, app: Option<ecpa_core::runtime::AppHandle>) -> Result<ReverseProxyState, String> {
        if config.enabled {
            return self.start_candidate(config, app, false).await;
        }
        self.stop_inner().await?;
        let mut guard = self.lock_inner()?;
        guard.stored_config = Some(config);
        guard.error = None;
        drop(guard);
        self.get_state()
    }

    async fn save_and_apply(&self, config: ReverseProxyConfig, app: Option<ecpa_core::runtime::AppHandle>) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        if config.enabled {
            return self.start_candidate(config, app, true).await;
        }
        let persisted = persist_proxy_config(&config, app.as_ref());
        let stopped = self.apply_inner(config, app).await?;
        match persisted {
            Ok(()) => Ok(stopped),
            Err(error) => self.config_warning(error),
        }
    }

    fn config_warning(&self, error: String) -> Result<ReverseProxyState, String> {
        let warning = format!("Reverse proxy stopped, but failed to save configuration: {error}");
        eprintln!("{warning}");
        self.lock_inner()?.error = Some(warning);
        self.get_state()
    }

    async fn stop_and_save(&self, app: Option<ecpa_core::runtime::AppHandle>) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        self.stop_inner().await?;
        let saved = (|| {
            let gui_state = app.as_ref().map(|a| a.state::<ecpa_core::GuiConfigState>());
            let config = match self.get_state()?.config {
                Some(c) => Some(c),
                None => read_saved_proxy_config(gui_state.as_deref())?,
            };
            if let Some(mut config) = config {
                config.enabled = false;
                self.lock_inner()?.stored_config = Some(config.clone());
                persist_proxy_config(&config, app.as_ref())?;
            }
            Ok::<_, String>(())
        })();
        match saved {
            Ok(()) => {
                self.lock_inner()?.error = None;
                self.get_state()
            }
            Err(error) => self.config_warning(error),
        }
    }

    async fn restore_saved(&self, gui_state: &ecpa_core::GuiConfigState, app_for_apply: Option<ecpa_core::runtime::AppHandle>) -> Result<ReverseProxyState, String> {
        match read_saved_proxy_config(Some(gui_state)) {
            Ok(Some(config)) => self.apply_inner(config, app_for_apply).await,
            Ok(None) => self.get_state(),
            Err(error) => {
                self.stop_inner().await?;
                self.fail_start(error)
            }
        }
    }

    pub async fn restore(&self, app: ecpa_core::runtime::AppHandle) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        let gui_state = app.state::<ecpa_core::GuiConfigState>();
        self.restore_saved(gui_state.inner(), Some(app.clone())).await
    }

    pub(crate) async fn restore_after_core_start(
        &self,
        app: &ecpa_core::runtime::AppHandle,
        process_state: &ecpa_core::CoreProcessState,
    ) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        if process_state.is_shutting_down() || process_state.managed_pid().is_none() {
            return self.stop_inner().await;
        }
        let gui_state = app.state::<ecpa_core::GuiConfigState>();
        let result = self.restore_saved(gui_state.inner(), None).await;
        if process_state.is_shutting_down() || process_state.managed_pid().is_none() {
            return self.stop_inner().await;
        }
        result
    }
}

#[ecpa_macros::ecpa_command]
pub async fn reverse_proxy_get_state(
    state: ecpa_core::runtime::State<'_, ReverseProxyManagerState>,
    gui_config_state: ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState>,
) -> Result<ReverseProxyState, String> {
    let mut current = state.get_state()?;
    if current.config.is_none() {
        current.config = read_saved_proxy_config(Some(gui_config_state.inner()))?;
    }
    let prev_restart = current.hardening.restart_required;
    current.hardening = read_installed_core_hardening();
    current.hardening.restart_required = prev_restart;
    if let Ok(mut guard) = state.inner.lock() {
        guard.hardening = current.hardening.clone();
    }
    Ok(current)
}

#[ecpa_macros::ecpa_command]
pub async fn reverse_proxy_apply(
    app: ecpa_core::runtime::AppHandle,
    config: ReverseProxyConfig,
    state: ecpa_core::runtime::State<'_, ReverseProxyManagerState>,
) -> Result<ReverseProxyState, String> {
    state.save_and_apply(normalize_proxy_config(config), Some(app)).await
}

#[ecpa_macros::ecpa_command]
pub async fn reverse_proxy_start(
    app: ecpa_core::runtime::AppHandle,
    mut config: ReverseProxyConfig,
    state: ecpa_core::runtime::State<'_, ReverseProxyManagerState>,
) -> Result<ReverseProxyState, String> {
    config.enabled = true;
    state.save_and_apply(normalize_proxy_config(config), Some(app)).await
}

#[ecpa_macros::ecpa_command]
pub async fn reverse_proxy_stop(
    app: ecpa_core::runtime::AppHandle,
    state: ecpa_core::runtime::State<'_, ReverseProxyManagerState>,
) -> Result<ReverseProxyState, String> {
    state.stop_and_save(Some(app)).await
}

#[cfg(test)]
mod tests;
