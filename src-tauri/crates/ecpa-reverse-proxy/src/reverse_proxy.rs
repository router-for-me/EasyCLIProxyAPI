use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use ecpa_core::core_config::{
    core_config_uses_v8, lock_core_config_file, nested_yaml_value,
    patch_existing_core_config, read_core_config_document,
};
pub use ecpa_core::reverse_proxy::{
    harden_core_config_document, prepare_core_start, ReverseProxyConfig,
};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use tokio_rustls::TlsAcceptor;

type ProxyClient = Client<hyper_rustls::HttpsConnector<HttpConnector>, hyper::body::Incoming>;

#[cfg(test)]
mod real_kernel_tests;

fn read_proxy_config_document(
    document: &serde_norway::Value,
) -> Result<Option<ReverseProxyConfig>, String> {
    document
        .get("reverse-proxy")
        .map(|value| {
            serde_norway::from_value(value.clone())
                .map_err(|error| format!("Failed to read reverse proxy configuration: {error}"))
        })
        .transpose()
}

fn configured_core_port(document: &serde_norway::Value) -> Result<Option<u16>, String> {
    let port = if core_config_uses_v8(document) {
        document.get("server").and_then(|server| server.get("port"))
    } else {
        document.get("port")
    };
    port.map(|port| {
        port.as_u64()
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port != 0)
            .ok_or_else(|| "Kernel port must be between 1 and 65535".to_string())
    }).transpose()
}

fn core_forward_client(config: &ReverseProxyConfig) -> Result<(ProxyClient, bool, u16), String> {
    let mut roots = rustls::RootCertStore::empty();
    let mut tls_enabled = false;
    let mut core_port = None;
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
                let file = File::open(&cert_path).map_err(|error| {
                    format!("Failed to read kernel TLS certificate '{}': {error}", cert_path.display())
                })?;
                for certificate in rustls_pemfile::certs(&mut BufReader::new(file)) {
                    roots.add(certificate.map_err(|error| format!("Invalid kernel TLS certificate: {error}"))?)
                        .map_err(|error| format!("Invalid kernel TLS certificate: {error}"))?;
                }
                if roots.is_empty() {
                    return Err("Kernel TLS certificate file contains no certificates".to_string());
                }
            }
        }
    }
    let target_port = match config.target_port {
        0 => core_port.ok_or_else(|| {
            "Reverse proxy target port follows the kernel port, but no kernel port is configured"
                .to_string()
        })?,
        port => port,
    };
    let tls = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
    let connector = hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls)
        .https_or_http().enable_http1().build();
    Ok((Client::builder(TokioExecutor::new()).build(connector), tls_enabled, target_port))
}

/// Reads the saved settings from the GUI configuration, which is where they are
/// stored; used by tests that check what a save left behind.
#[cfg(test)]
fn read_saved_proxy_config_for_test() -> Result<Option<ReverseProxyConfig>, String> {
    read_gui_proxy_config_at(&ecpa_core::core_runtime::core_base_dir()?)
}

/// The GUI's own durable configuration (config.toml). Its copy of the settings
/// survives kernel configuration regeneration, which is why it is read first
/// when the listener is restored and written first when settings are saved.
fn read_gui_proxy_config_at(base_dir: &Path) -> Result<Option<ReverseProxyConfig>, String> {
    let config_path = base_dir.join(ecpa_core::GUI_CONFIG_FILE);
    let content = match std::fs::read_to_string(&config_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Failed to read GUI configuration {}: {error}",
                config_path.display()
            ))
        }
    };
    let config = toml::from_str::<ecpa_core::GuiConfigFile>(&content)
        .map_err(|error| format!("Failed to parse GUI configuration: {error}"))?;
    Ok(config.reverse_proxy)
}

fn read_saved_proxy_config(
    gui_state: Option<&ecpa_core::GuiConfigState>,
) -> Result<Option<ReverseProxyConfig>, String> {
    let base_dir = ecpa_core::core_runtime::core_base_dir()?;
    migrate_proxy_config_from_kernel(&base_dir, gui_state)?;
    read_gui_proxy_config_at(&base_dir)
}

/// Moves settings written by older versions out of the kernel configuration.
/// The kernel copy is removed only after the GUI configuration file holds the
/// same values and, when the in-memory GUI settings are available, after they
/// hold them too, so a failure at either step keeps the settings readable and
/// the next attempt migrates them again.
fn migrate_proxy_config_from_kernel(
    base_dir: &Path,
    gui_state: Option<&ecpa_core::GuiConfigState>,
) -> Result<(), String> {
    migrate_proxy_config_from_kernel_at(
        base_dir,
        &ecpa_core::core_runtime::core_install_dir()?,
        gui_state,
    )
}

fn migrate_proxy_config_from_kernel_at(
    base_dir: &Path,
    kernel_dir: &Path,
    gui_state: Option<&ecpa_core::GuiConfigState>,
) -> Result<(), String> {
    if read_gui_proxy_config_at(base_dir)?.is_some() {
        return Ok(());
    }
    if gui_state
        .and_then(|state| state.snapshot().ok())
        .and_then(|config| config.reverse_proxy)
        .is_some()
    {
        return Ok(());
    }
    let config_path = kernel_dir.join(ecpa_core::CORE_CONFIG_FILE);
    let Some(kernel_config) = read_kernel_proxy_config_at(&config_path)? else {
        return Ok(());
    };
    // The file and the in-memory settings are written together; the kernel copy
    // stays in place unless both succeeded, because the in-memory settings are
    // serialized as a whole on the next unrelated GUI save.
    let stored = persist_proxy_config_in_gui_state(kernel_config, base_dir, gui_state)?;
    if stored.is_some() {
        if let Err(error) = remove_kernel_proxy_config_at(&config_path) {
            eprintln!(
                "Failed to remove reverse proxy settings from the kernel configuration: {error}"
            );
        }
    }
    Ok(())
}

fn read_kernel_proxy_config_at(config_path: &Path) -> Result<Option<ReverseProxyConfig>, String> {
    if !config_path.is_file() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(config_path).map_err(|error| {
        format!(
            "Failed to read kernel configuration {}: {error}",
            config_path.display()
        )
    })?;
    let document = serde_norway::from_str::<serde_norway::Value>(&content)
        .map_err(|error| format!("Failed to parse kernel configuration: {error}"))?;
    read_proxy_config_document(&document)
}

fn remove_kernel_proxy_config() -> Result<(), String> {
    remove_kernel_proxy_config_at(&ecpa_core::core_runtime::core_install_dir()?.join(ecpa_core::CORE_CONFIG_FILE))
}

fn remove_kernel_proxy_config_at(config_path: &Path) -> Result<(), String> {
    let _config_guard = lock_core_config_file()?;
    let content = match std::fs::read_to_string(config_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Failed to read kernel configuration {}: {error}",
                config_path.display()
            ))
        }
    };
    if let Some(updated) = ecpa_core::core_config::remove_core_yaml_section(&content, "reverse-proxy")? {
        ecpa_core::core_config::write_bytes_atomically(config_path, updated.as_bytes())?;
    }
    Ok(())
}

/// Stores the settings in the GUI configuration file at `base_dir`, keeping
/// every other field of the currently saved GUI settings.
fn attach_saved_proxy_config(
    config: ReverseProxyConfig,
    base_dir: &Path,
) -> Result<ecpa_core::GuiConfigFile, String> {
    let config_path = base_dir.join(ecpa_core::GUI_CONFIG_FILE);
    let mut gui_config = match std::fs::read_to_string(&config_path) {
        Ok(content) => toml::from_str::<ecpa_core::GuiConfigFile>(&content).unwrap_or_default(),
        Err(_) => ecpa_core::GuiConfigFile::default(),
    };
    gui_config.reverse_proxy = Some(config);
    ecpa_core::core_config::write_gui_config_to_path(&gui_config, &config_path)?;
    Ok(gui_config)
}

fn persist_proxy_config_in_gui(
    config: &ReverseProxyConfig,
    app: Option<&ecpa_core::runtime::AppHandle>,
) -> Result<(), String> {
    let base_dir = ecpa_core::core_runtime::core_base_dir()?;
    match app {
        Some(app) => {
            let gui_state = gui_state_of(app);
            persist_proxy_config_in_gui_state(
                config.clone(),
                &base_dir,
                Some(gui_state.inner()),
            )?
            .ok_or_else(|| {
                "Failed to store reverse proxy settings in the GUI configuration".to_string()
            })?;
        }
        None => {
            attach_saved_proxy_config(config.clone(), &base_dir)?;
        }
    }
    if let Err(error) = remove_kernel_proxy_config() {
        eprintln!("Failed to remove reverse proxy settings from the kernel configuration: {error}");
    }
    Ok(())
}

/// The in-memory GUI settings of the running application.
fn gui_state_of(app: &ecpa_core::runtime::AppHandle) -> ecpa_core::runtime::State<'_, ecpa_core::GuiConfigState> {
    app.state::<ecpa_core::GuiConfigState>()
}

/// Writes the block into the GUI configuration file and, when the in-memory GUI
/// settings are available, mirrors it there in the same step. The next unrelated
/// GUI save serializes the whole file from those in-memory settings, so a file
/// write that is not mirrored there would be undone by that save. A state that
/// could not be updated is reported through the `Option`, which keeps the kernel
/// copy so the migration can be retried.
fn persist_proxy_config_in_gui_state(
    config: ReverseProxyConfig,
    base_dir: &Path,
    gui_state: Option<&ecpa_core::GuiConfigState>,
) -> Result<Option<ecpa_core::GuiConfigFile>, String> {
    let saved = attach_saved_proxy_config(config.clone(), base_dir)?;
    let Some(gui_state) = gui_state else {
        return Ok(Some(saved));
    };
    remember_proxy_config_in_gui_state(gui_state, &config)?;
    match gui_state.snapshot() {
        Ok(snapshot) if snapshot.reverse_proxy.as_ref() == Some(&config) => Ok(Some(snapshot)),
        _ => Ok(None),
    }
}

fn remember_proxy_config_in_gui_state(
    gui_state: &ecpa_core::GuiConfigState,
    config: &ReverseProxyConfig,
) -> Result<(), String> {
    let updated = gui_state.update(|gui_config| {
        gui_config.reverse_proxy = Some(config.clone());
        Ok(())
    });
    match updated {
        Ok(_) => Ok(()),
        Err(error) => {
            eprintln!("Failed to keep reverse proxy settings in the in-memory GUI settings: {error}");
            Err(error)
        }
    }
}

fn persist_proxy_config(
    config: &ReverseProxyConfig,
    app: Option<&ecpa_core::runtime::AppHandle>,
) -> Result<(), String> {
    persist_proxy_config_in_gui(config, app)
}

/// Explains an OS access-denied bind failure, which on Windows (os error 10013)
/// is usually a reserved or excluded port range rather than a listener conflict.
fn describe_bind_error(bind_addr: &str, error: &std::io::Error) -> String {
    #[cfg(windows)]
    let access_denied = error.kind() == std::io::ErrorKind::PermissionDenied
        || error.raw_os_error() == Some(10013);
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
    pub listening: Option<String>, // "0.0.0.0:443"
    pub target: Option<String>,    // "127.0.0.1:8317"
    pub requests_total: u64,
    pub error: Option<String>, // last failure, user-facing and specific
    pub hardening: ReverseProxyHardening,
    pub config: Option<ReverseProxyConfig>,
}

pub fn read_core_hardening(document: &serde_norway::Value) -> ReverseProxyHardening {
    let (host_val, proxies_val) = if let Some(root) = document.as_mapping() {
        if core_config_uses_v8(document) {
            (
                nested_yaml_value(root, &["server", "host"]),
                nested_yaml_value(root, &["server", "trusted-proxies"]),
            )
        } else {
            (
                nested_yaml_value(root, &["host"]),
                nested_yaml_value(root, &["trusted-proxies"]),
            )
        }
    } else {
        (None, None)
    };

    let loopback_bind = host_val.and_then(|v| v.as_str()) == Some("127.0.0.1");
    let trusted_proxies = proxies_val
        .and_then(|v| v.as_sequence())
        .map(|seq| seq.iter().any(|item| item.as_str() == Some("127.0.0.1")))
        .unwrap_or(false);

    ReverseProxyHardening {
        loopback_bind,
        trusted_proxies,
        restart_required: false,
    }
}

pub fn apply_core_hardening() -> Result<ReverseProxyHardening, String> {
    let install_dir = ecpa_core::core_runtime::core_install_dir()?;
    let config_path = install_dir.join(ecpa_core::CORE_CONFIG_FILE);
    if !config_path.is_file() {
        return Err("Kernel configuration has not been generated. Start the CPA kernel first".to_string());
    }

    let mut changed = false;
    patch_existing_core_config(|document| {
        changed = harden_core_config_document(document)?;
        Ok(changed)
    })?;

    let _config_guard = lock_core_config_file()?;
    let (_, document) = read_core_config_document()?;
    let mut hardening = read_core_hardening(&document);
    hardening.restart_required = changed;
    Ok(hardening)
}

pub fn read_installed_core_hardening() -> ReverseProxyHardening {
    let Ok(_config_guard) = lock_core_config_file() else {
        return ReverseProxyHardening::default();
    };
    match read_core_config_document() {
        Ok((_, document)) => {
            let mut hardening = read_core_hardening(&document);
            hardening.restart_required = false;
            hardening
        }
        Err(_) => ReverseProxyHardening::default(),
    }
}

pub fn is_hop_by_hop(name: &hyper::header::HeaderName) -> bool {
    let s = name.as_str();
    s.eq_ignore_ascii_case("connection")
        || s.eq_ignore_ascii_case("keep-alive")
        || s.eq_ignore_ascii_case("transfer-encoding")
        || s.eq_ignore_ascii_case("upgrade")
        || s.to_ascii_lowercase().starts_with("proxy-")
}

pub fn prepare_forwarded_headers(
    headers: &hyper::HeaderMap,
    peer_ip: &str,
) -> hyper::HeaderMap {
    let mut forwarded = hyper::HeaderMap::new();

    let mut connection_tokens = Vec::new();
    for val in headers.get_all(hyper::header::CONNECTION) {
        if let Ok(s) = val.to_str() {
            for part in s.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    connection_tokens.push(trimmed.to_ascii_lowercase());
                }
            }
        }
    }

    for (name, value) in headers.iter() {
        let name_str = name.as_str();

        if is_hop_by_hop(name) {
            continue;
        }

        if connection_tokens
            .iter()
            .any(|token| token.eq_ignore_ascii_case(name_str))
        {
            continue;
        }

        if name_str.eq_ignore_ascii_case("x-forwarded-for")
            || name_str.eq_ignore_ascii_case("x-forwarded-proto")
        {
            continue;
        }

        forwarded.append(name.clone(), value.clone());
    }

    if let Ok(val) = hyper::header::HeaderValue::from_str(peer_ip) {
        forwarded.insert(
            hyper::header::HeaderName::from_static("x-forwarded-for"),
            val,
        );
    }
    forwarded.insert(
        hyper::header::HeaderName::from_static("x-forwarded-proto"),
        hyper::header::HeaderValue::from_static("https"),
    );

    forwarded
}

pub fn prepare_response_headers(headers: &hyper::HeaderMap) -> hyper::HeaderMap {
    let mut response_headers = hyper::HeaderMap::new();

    let mut connection_tokens = Vec::new();
    for val in headers.get_all(hyper::header::CONNECTION) {
        if let Ok(s) = val.to_str() {
            for part in s.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty() {
                    connection_tokens.push(trimmed.to_ascii_lowercase());
                }
            }
        }
    }

    for (name, value) in headers.iter() {
        let name_str = name.as_str();
        if is_hop_by_hop(name) {
            continue;
        }
        if connection_tokens
            .iter()
            .any(|token| token.eq_ignore_ascii_case(name_str))
        {
            continue;
        }
        response_headers.append(name.clone(), value.clone());
    }

    response_headers
}

pub fn build_target_uri(target_port: u16, original_uri: &hyper::Uri) -> Result<hyper::Uri, String> {
    build_target_uri_with_scheme(target_port, original_uri, "http")
}

fn build_target_uri_with_scheme(target_port: u16, original_uri: &hyper::Uri, scheme: &str) -> Result<hyper::Uri, String> {
    let path_and_query = match original_uri.path_and_query() {
        Some(pq) => {
            let s = pq.as_str();
            if s.starts_with('/') {
                s.to_string()
            } else {
                format!("/{s}")
            }
        }
        None => {
            let path = original_uri.path();
            if path.is_empty() {
                "/".to_string()
            } else if path.starts_with('/') {
                path.to_string()
            } else {
                format!("/{path}")
            }
        }
    };
    let url_str = format!("{scheme}://127.0.0.1:{}{}", target_port, path_and_query);
    url_str
        .parse::<hyper::Uri>()
        .map_err(|e| format!("Failed to build target URI from '{}': {e}", original_uri))
}

#[allow(dead_code)]
pub fn build_target_url(target_port: u16, original_uri: &hyper::Uri) -> Result<String, String> {
    let uri = build_target_uri(target_port, original_uri)?;
    Ok(uri.to_string())
}

pub fn normalize_proxy_config(mut config: ReverseProxyConfig) -> ReverseProxyConfig {
    let trimmed_host = config
        .listen_host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    config.listen_host = if trimmed_host.is_empty() {
        "0.0.0.0".to_string()
    } else {
        trimmed_host.to_string()
    };
    config.cert_path = config.cert_path.trim().to_string();
    config.key_path = config.key_path.trim().to_string();
    config
}

fn format_bind_addr(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub fn validate_config(config: &ReverseProxyConfig) -> Result<(), String> {
    let raw_host = config
        .listen_host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if raw_host.is_empty() {
        return Err("Listen host cannot be empty".to_string());
    }
    if !raw_host.eq_ignore_ascii_case("localhost") && raw_host.parse::<std::net::IpAddr>().is_err() {
        return Err("Listen host must be localhost or a valid IPv4/IPv6 address".to_string());
    }
    // target_port 0 is the "follow the kernel port" sentinel; it is resolved to
    // the effective kernel port when the forwarding client is built.
    if config.cert_path.trim().is_empty() {
        return Err("Certificate path cannot be empty".to_string());
    }
    if config.key_path.trim().is_empty() {
        return Err("Private key path cannot be empty".to_string());
    }
    Ok(())
}

pub fn load_tls_config(config: &ReverseProxyConfig) -> Result<Arc<rustls::ServerConfig>, String> {
    let cert_path = Path::new(&config.cert_path);
    if !cert_path.exists() {
        return Err(format!("Certificate file does not exist: {}", config.cert_path));
    }
    let cert_file = File::open(cert_path)
        .map_err(|e| format!("Failed to read certificate file '{}': {e}", config.cert_path))?;
    let mut cert_reader = BufReader::new(cert_file);
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Failed to parse certificate PEM in '{}': {e}", config.cert_path))?;
    if certs.is_empty() {
        return Err(format!("No certificates found in '{}'", config.cert_path));
    }

    let key_path = Path::new(&config.key_path);
    if !key_path.exists() {
        return Err(format!("Private key file does not exist: {}", config.key_path));
    }
    let key_file = File::open(key_path)
        .map_err(|e| format!("Failed to read private key file '{}': {e}", config.key_path))?;
    let mut key_reader = BufReader::new(key_file);
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| format!("Failed to parse private key PEM in '{}': {e}", config.key_path))?
        .ok_or_else(|| format!("No private key found in '{}'", config.key_path))?;

    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut server_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("Invalid TLS certificate/key configuration: {e}"))?;

    server_config.alpn_protocols = vec![b"http/1.1".to_vec()];

    Ok(Arc::new(server_config))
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
        Err(err) => {
            let resp = hyper::Response::builder()
                .status(hyper::StatusCode::BAD_REQUEST)
                .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(
                    Full::new(Bytes::from(format!("Bad Request: {err}")))
                        .map_err(|e| match e {})
                        .boxed(),
                )
                .unwrap();
            return Ok(resp);
        }
    };

    let forwarded_headers = prepare_forwarded_headers(&parts.headers, &peer_ip);

    let mut forwarded_req_builder = hyper::Request::builder()
        .method(parts.method)
        .uri(target_uri);

    if let Some(headers_mut) = forwarded_req_builder.headers_mut() {
        *headers_mut = forwarded_headers;
    }

    let forwarded_req = match forwarded_req_builder.body(body) {
        Ok(req) => req,
        Err(err) => {
            let resp = hyper::Response::builder()
                .status(hyper::StatusCode::INTERNAL_SERVER_ERROR)
                .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(
                    Full::new(Bytes::from(format!("Internal Server Error: {err}")))
                        .map_err(|e| match e {})
                        .boxed(),
                )
                .unwrap();
            return Ok(resp);
        }
    };

    match client.request(forwarded_req).await {
        Ok(backend_resp) => {
            let (resp_parts, resp_body) = backend_resp.into_parts();
            let mut resp_builder = hyper::Response::builder().status(resp_parts.status);
            if let Some(headers_mut) = resp_builder.headers_mut() {
                *headers_mut = prepare_response_headers(&resp_parts.headers);
            }
            let resp = resp_builder.body(resp_body.boxed()).unwrap();
            Ok(resp)
        }
        Err(err) => {
            let resp = hyper::Response::builder()
                .status(hyper::StatusCode::BAD_GATEWAY)
                .header(hyper::header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(
                    Full::new(Bytes::from(format!(
                        "Bad Gateway: upstream target connection failed: {err}"
                    )))
                    .map_err(|e| match e {})
                    .boxed(),
                )
                .unwrap();
            Ok(resp)
        }
    }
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

fn accept_retry_delay(error: &std::io::Error, consecutive_errors: u32) -> Option<std::time::Duration> {
    let transient = matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionAborted
    );
    #[cfg(unix)]
    let transient = transient
        || matches!(
            error.raw_os_error(),
            Some(libc::EMFILE) | Some(libc::ENFILE)
        );
    #[cfg(windows)]
    let transient = transient || error.raw_os_error() == Some(10024);
    if !transient || consecutive_errors >= 10 {
        return None;
    }
    Some(std::time::Duration::from_millis(
        (50_u64 << consecutive_errors.saturating_sub(1).min(2)).min(200),
    ))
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

    pub fn get_state(&self) -> Result<ReverseProxyState, String> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|e| format!("Failed to acquire state lock: {e}"))?;
        if guard.running
            && guard
                .server_task
                .as_ref()
                .is_some_and(|task| task.is_finished())
        {
            guard.running = false;
            guard.listening = None;
            guard.target = None;
            guard.listener = None;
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
            let mut guard = self
                .inner
                .lock()
                .map_err(|e| format!("Failed to acquire state lock: {e}"))?;
            guard.running = false;
            guard.listening = None;
            guard.target = None;
            guard.listener = None;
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
        self.start_inner(config, app.into()).await
    }

    fn fail_start(&self, error: String) -> Result<ReverseProxyState, String> {
        eprintln!("Reverse proxy failed: {error}");
        let mut guard = self
            .inner
            .lock()
            .map_err(|e| format!("Failed to acquire state lock: {e}"))?;
        // A failed attempt must not keep looking like a running listener next
        // to the new error.
        guard.running = false;
        guard.listening = None;
        guard.target = None;
        guard.listener = None;
        guard.error = Some(error.clone());
        Err(error)
    }

    async fn start_inner(
        &self,
        config: ReverseProxyConfig,
        app: Option<ecpa_core::runtime::AppHandle>,
    ) -> Result<ReverseProxyState, String> {
        self.start_candidate(config, app, false).await
    }

    async fn start_candidate(
        &self,
        config: ReverseProxyConfig,
        app: Option<ecpa_core::runtime::AppHandle>,
        persist: bool,
    ) -> Result<ReverseProxyState, String> {
        let previous = self.get_state()?;
        let result = self.start_candidate_inner(config, app, persist).await;
        if let Err(error) = result {
            if previous.running && !self.get_state()?.running {
                if let Some(config) = previous.config {
                    if let Err(rollback) = Box::pin(self.start_inner(config, None)).await {
                        return self.fail_start(format!("{error}; failed to restore previous listener: {rollback}"));
                    }
                }
            }
            return self.fail_start(error);
        }
        result
    }

    async fn start_candidate_inner(
        &self,
        mut config: ReverseProxyConfig,
        app: Option<ecpa_core::runtime::AppHandle>,
        persist: bool,
    ) -> Result<ReverseProxyState, String> {
        if let Err(err) = validate_config(&config) {
            return self.fail_start(err);
        }
        config = normalize_proxy_config(config);

        let tls_config = match load_tls_config(&config) {
            Ok(c) => c,
            Err(err) => {
                return self.fail_start(err);
            }
        };

        let bind_addr = format_bind_addr(&config.listen_host, config.listen_port);
        let retained_listener = {
            let guard = self
                .inner
                .lock()
                .map_err(|error| format!("Failed to acquire state lock: {error}"))?;
            guard
                .stored_config
                .as_ref()
                .filter(|previous| {
                    previous.listen_host == config.listen_host
                        && previous.listen_port == config.listen_port
                        && guard.running
                        && guard.server_task.as_ref().is_some_and(|task| !task.is_finished())
                })
                .and(guard.listener.clone())
        };
        let listener = if let Some(listener) = retained_listener {
            listener
        } else {
            match tokio::net::TcpListener::bind((config.listen_host.as_str(), config.listen_port))
                .await
            {
                Ok(listener) => Arc::new(listener),
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                    let previous = self.get_state()?;
                    if !previous.running || !previous.config.as_ref().is_some_and(|previous| {
                        previous.listen_port == config.listen_port
                            && previous.listen_host != config.listen_host
                    }) {
                        return self.fail_start(describe_bind_error(&bind_addr, &error));
                    }
                    self.stop_inner().await?;
                    match tokio::net::TcpListener::bind((config.listen_host.as_str(), config.listen_port)).await {
                        Ok(listener) => Arc::new(listener),
                        Err(error) => return self.fail_start(describe_bind_error(&bind_addr, &error)),
                    }
                }
                Err(err) => {
                    return self.fail_start(describe_bind_error(&bind_addr, &err));
                }
            }
        };

        let listening_addr = listener
            .local_addr()
            .map_err(|error| format!("Failed to read listener address: {error}"))?
            .to_string();
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let acceptor = TlsAcceptor::from(tls_config);
        let requests_total = self.requests_total.clone();

        let mut hardening = match apply_core_hardening() {
            Ok(h) => h,
            Err(err) => {
                eprintln!("Reverse proxy hardening failed: {err}");
                ReverseProxyHardening::default()
            }
        };
        if hardening.loopback_bind {
            if let Some(app_handle) = app.as_ref() {
                if let Err(error) = gui_state_of(app_handle).update(|gui_config| {
                    gui_config.host = "127.0.0.1".to_string();
                    gui_config.allow_lan = false;
                    Ok(())
                }) {
                    eprintln!("Failed to sync hardened host into GUI configuration: {error}");
                }
            }
        }

        if hardening.restart_required {
            if let Some(app_handle) = app.as_ref() {
                if let Err(err) = ecpa_core::core_runtime::restart_core_for_proxy(app_handle.clone()).await {
                    eprintln!("Reverse proxy hardening failed: Failed to restart CPA kernel: {err}");
                } else {
                    hardening.restart_required = false;
                }
            }
        }

        let (client, target_tls, target_port) = match core_forward_client(&config) {
            Ok(target) => target,
            Err(error) => return self.fail_start(error),
        };
        if persist {
            if let Err(error) = persist_proxy_config(&config, app.as_ref()) {
                return self.fail_start(error);
            }
        }
        let target_addr = format!("127.0.0.1:{target_port}");

        self.stop_inner().await?;
        let inner = Arc::downgrade(&self.inner);
        let mut guard = self
            .inner
            .lock()
            .map_err(|e| format!("Failed to acquire state lock: {e}"))?;

        guard.listener = Some(listener.clone());
        let server_task = tokio::spawn(async move {
            let mut consecutive_errors = 0;
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        break;
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((tcp_stream, peer_addr)) => {
                                consecutive_errors = 0;
                                let acceptor = acceptor.clone();
                                let client = client.clone();
                                let requests_total = requests_total.clone();
                                let peer_ip = peer_addr.ip().to_string();

                                tokio::spawn(async move {
                                    let tls_stream = match acceptor.accept(tcp_stream).await {
                                        Ok(s) => s,
                                        Err(error) => {
                                            eprintln!("Reverse proxy TLS handshake failed for {peer_addr}: {error}");
                                            return;
                                        }
                                    };

                                    let io = TokioIo::new(tls_stream);
                                    let service = hyper::service::service_fn(move |req| {
                                        let client = client.clone();
                                        let peer_ip = peer_ip.clone();
                                        let requests_total = requests_total.clone();
                                        async move {
                                            handle_forward(req, client, target_port, target_tls, peer_ip, requests_total).await
                                        }
                                    });

                                    let _ = hyper::server::conn::http1::Builder::new()
                                        .serve_connection(io, service)
                                        .await;
                                });
                            }
                            Err(error) => {
                                consecutive_errors += 1;
                                if let Some(delay) = accept_retry_delay(&error, consecutive_errors) {
                                    eprintln!("Reverse proxy listener accept retry {consecutive_errors}: {error}");
                                    tokio::select! {
                                        _ = &mut shutdown_rx => break,
                                        _ = tokio::time::sleep(delay) => {}
                                    }
                                    continue;
                                }
                                let message = format!("Reverse proxy listener accept failed: {error}");
                                eprintln!("{message}");
                                if let Some(inner) = inner.upgrade() {
                                    if let Ok(mut guard) = inner.lock() {
                                        guard.error = Some(message);
                                    }
                                }
                                break;
                            }
                        }
                    }
                }
            }
            if let Some(inner) = inner.upgrade() {
                if let Ok(mut guard) = inner.lock() {
                    guard.running = false;
                    guard.listening = None;
                    guard.target = None;
                    guard.listener = None;
                }
            }
        });

        guard.running = true;
        guard.listening = Some(listening_addr.clone());
        guard.target = Some(target_addr);
        // A successful start replaces any bind or restore error from an earlier
        // attempt, so a running listener never shows an unrelated stale error.
        // Hardening problems keep their own notice instead.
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

    async fn apply_inner(
        &self,
        config: ReverseProxyConfig,
        app: Option<ecpa_core::runtime::AppHandle>,
    ) -> Result<ReverseProxyState, String> {
        if config.enabled {
            self.start_inner(config, app).await
        } else {
            self.stop_inner().await?;
            let mut guard = self
                .inner
                .lock()
                .map_err(|e| format!("Failed to acquire state lock: {e}"))?;
            guard.stored_config = Some(config);
            guard.error = None;
            drop(guard);
            self.get_state()
        }
    }

    async fn save_and_apply(
        &self,
        config: ReverseProxyConfig,
        app: Option<ecpa_core::runtime::AppHandle>,
    ) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        if config.enabled {
            self.start_candidate(config, app, true).await
        } else {
            let persisted = persist_proxy_config(&config, app.as_ref());
            let stopped = self.apply_inner(config, app).await?;
            match persisted {
                Ok(()) => Ok(stopped),
                Err(error) => self.config_warning(error),
            }
        }
    }

    fn config_warning(&self, error: String) -> Result<ReverseProxyState, String> {
        let warning = format!("Reverse proxy stopped, but failed to save configuration: {error}");
        eprintln!("{warning}");
        self.inner
            .lock()
            .map_err(|error| format!("Failed to acquire state lock: {error}"))?
            .error = Some(warning);
        self.get_state()
    }

    async fn stop_and_save(
        &self,
        app: Option<ecpa_core::runtime::AppHandle>,
    ) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        self.stop_inner().await?;
        let saved = (|| {
            let gui_state = app.as_ref().map(gui_state_of);
            let config = match self.get_state()?.config {
                Some(config) => Some(config),
                None => read_saved_proxy_config(gui_state.as_deref())?,
            };
            if let Some(mut config) = config {
                config.enabled = false;
                self.inner
                    .lock()
                    .map_err(|error| format!("Failed to acquire state lock: {error}"))?
                    .stored_config = Some(config.clone());
                persist_proxy_config(&config, app.as_ref())?;
            }
            Ok::<_, String>(())
        })();
        match saved {
            Ok(()) => {
                self.inner
                    .lock()
                    .map_err(|error| format!("Failed to acquire state lock: {error}"))?
                    .error = None;
                self.get_state()
            }
            Err(error) => self.config_warning(error),
        }
    }

    pub async fn restore(&self, app: ecpa_core::runtime::AppHandle) -> Result<ReverseProxyState, String> {
        let _operation = self.operation.lock().await;
        let gui_state = gui_state_of(&app);
        match read_saved_proxy_config(Some(gui_state.inner())) {
            Ok(Some(config)) => self.apply_inner(config, Some(app)).await,
            Ok(None) => self.get_state(),
            Err(error) => {
                self.stop_inner().await?;
                self.fail_start(error)
            }
        }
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
        // Restoring only starts the listener; it never rewrites the saved
        // settings, so the next start can retry with the same configuration.
        let gui_state = gui_state_of(app);
        let result = match read_saved_proxy_config(Some(gui_state.inner())) {
            Ok(Some(config)) => self.apply_inner(config, None).await,
            Ok(None) => self.get_state(),
            Err(error) => {
                self.stop_inner().await?;
                self.fail_start(error)
            }
        };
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
    let previous_restart_required = current.hardening.restart_required;
    let mut hardening = read_installed_core_hardening();
    hardening.restart_required = previous_restart_required;
    current.hardening = hardening;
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
