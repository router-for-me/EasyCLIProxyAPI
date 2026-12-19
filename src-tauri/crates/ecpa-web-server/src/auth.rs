use crate::config::{
    is_loopback_host, normalize_ip, normalize_listen_host, save_file_config, IpCidr, SettingSource,
    WebServerConfig, WebUiFileConfig, DEFAULT_WEB_HOST, DEFAULT_WEB_PORT,
    REMEMBERED_SESSION_TTL_HOURS,
};
use axum::http::{header, HeaderMap};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use pbkdf2::{hmac::{Hmac, Mac}, pbkdf2_hmac_array};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::HashMap,
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type HmacSha256 = Hmac<Sha256>;

pub const SESSION_COOKIE_NAME: &str = "ecpa_session";
pub const CLIENT_HEADER_NAME: &str = "x-ecpa-client";
pub const CLIENT_HEADER_VALUE: &str = "webui";

const GENERATED_PASSWORD_PREFIX: &str = "ecpa-";
const GENERATED_PASSWORD_RANDOM_BYTES: usize = 16;
const PBKDF2_PREFIX: &str = "pbkdf2-sha256";
const PBKDF2_ITERATIONS: u32 = 600_000;
const MIN_PASSWORD_LEN: usize = 8;
const MAX_LOGIN_TRACKED_CLIENTS: usize = 5_000;
const LOGIN_IDLE_RESET: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedSession {
    pub remembered: bool,
}

#[derive(Debug)]
pub struct AuthBootstrap {
    pub auth: AuthManager,
    pub generated_password: Option<String>,
    pub password_updated: bool,
}

#[derive(Clone, Debug)]
pub struct WebServerRuntimeInfo {
    pub active_host: String,
    pub active_port: u16,
    pub host_source: SettingSource,
    pub port_source: SettingSource,
    pub tls_enabled: bool,
}

impl From<&WebServerConfig> for WebServerRuntimeInfo {
    fn from(config: &WebServerConfig) -> Self {
        Self {
            active_host: config.host.clone(),
            active_port: config.port,
            host_source: config.host_source,
            port_source: config.port_source,
            tls_enabled: config.tls_enabled(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebUiNetworkSettings {
    pub active_host: String,
    pub active_port: u16,
    pub saved_host: String,
    pub saved_port: u16,
    pub host_source: SettingSource,
    pub port_source: SettingSource,
    pub allow_lan: bool,
    pub tls_enabled: bool,
    pub restart_required: bool,
    pub config_path: String,
}

struct AuthInner {
    password_hash: Option<String>,
    session_secret: Vec<u8>,
    session_version: u64,
    file_config: WebUiFileConfig,
}

#[derive(Clone, Debug)]
struct LoginAttempt {
    failures: u32,
    last_failure: Instant,
    lock_until: Option<Instant>,
}

pub struct AuthManager {
    trusted_proxy_cidrs: Vec<IpCidr>,
    tls_enabled: bool,
    session_ttl_secs: u64,
    remembered_session_ttl_secs: u64,
    config_path: PathBuf,
    inner: RwLock<AuthInner>,
    config_write_lock: Mutex<()>,
    attempts: Mutex<HashMap<String, LoginAttempt>>,
}

impl std::fmt::Debug for AuthManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthManager")
            .field("auth_mode", &self.auth_mode_str())
            .field("trusted_proxy_cidrs", &self.trusted_proxy_cidrs.len())
            .field("tls_enabled", &self.tls_enabled)
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
struct SessionClaims {
    exp: u64,
    ver: u64,
    #[serde(default)]
    nonce: String,
    #[serde(default)]
    rem: bool,
}

fn header_trimmed<'a>(headers: &'a HeaderMap, key: impl header::AsHeaderName) -> Option<&'a str> {
    headers.get(key)?.to_str().ok().map(str::trim).filter(|v| !v.is_empty())
}

impl AuthManager {
    pub fn initialize(config: &WebServerConfig) -> Result<AuthBootstrap, String> {
        let mut file_config = config.file_config.clone();
        let (mut dirty, mut generated_password, mut password_updated) = (false, None, false);

        if file_config.host.is_none() {
            file_config.host = Some(DEFAULT_WEB_HOST.to_string());
            dirty = true;
        }
        if file_config.port.is_none() {
            file_config.port = Some(DEFAULT_WEB_PORT);
            dirty = true;
        }
        if file_config.password_hash.as_deref().is_some_and(|s| s.trim().is_empty()) {
            file_config.password_hash = None;
            dirty = true;
        }

        let session_ttl_secs = config.session_ttl_hours.saturating_mul(3600);
        let remembered_session_ttl_secs = config.session_ttl_hours.max(REMEMBERED_SESSION_TTL_HOURS).saturating_mul(3600);
        let session_secret = match file_config
            .session_secret
            .as_deref()
            .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
            .filter(|b| b.len() >= 32)
        {
            Some(bytes) => bytes,
            None => {
                let bytes = random_bytes(32)?;
                file_config.session_secret = Some(URL_SAFE_NO_PAD.encode(&bytes));
                dirty = true;
                bytes
            }
        };
        let mut session_version = file_config.session_version.unwrap_or(1).max(1);

        if let Some(override_pw) = config.password_override.as_deref() {
            if file_config.password_hash.as_deref().is_none_or(|h| !verify_password(override_pw, h)) {
                file_config.password_hash = Some(hash_password(override_pw)?);
                session_version = session_version.saturating_add(1);
                file_config.session_version = Some(session_version);
                password_updated = true;
                dirty = true;
            }
        } else if file_config.password_hash.is_none() {
            let generated = generate_webui_password()?;
            file_config.password_hash = Some(hash_password(&generated)?);
            file_config.session_version = Some(session_version);
            generated_password = Some(generated);
            dirty = true;
        }
        if dirty {
            save_file_config(&config.config_path(), &file_config)?;
        }

        let password_hash = file_config.password_hash.clone();
        Ok(AuthBootstrap {
            auth: Self {
                trusted_proxy_cidrs: config.trusted_proxy_cidrs.clone(),
                tls_enabled: config.tls_enabled(),
                session_ttl_secs,
                remembered_session_ttl_secs,
                config_path: config.config_path(),
                inner: RwLock::new(AuthInner { password_hash, session_secret, session_version, file_config }),
                config_write_lock: Mutex::new(()),
                attempts: Mutex::new(HashMap::new()),
            },
            generated_password,
            password_updated,
        })
    }

    fn read_inner(&self) -> std::sync::RwLockReadGuard<'_, AuthInner> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write_inner(&self) -> std::sync::RwLockWriteGuard<'_, AuthInner> {
        self.inner.write().unwrap_or_else(|e| e.into_inner())
    }

    pub fn auth_mode_str(&self) -> &'static str { "password" }
    pub fn auth_required(&self) -> bool { true }

    pub fn verify_session(&self, headers: &HeaderMap) -> Option<VerifiedSession> {
        let token = extract_session_cookie(headers)?;
        let inner = self.read_inner();
        verify_session_token(token, &inner.session_secret, inner.session_version)
    }

    pub fn is_authenticated(&self, headers: &HeaderMap) -> bool {
        self.verify_session(headers).is_some()
    }

    pub fn is_trusted_proxy(&self, peer: IpAddr) -> bool {
        let normalized = normalize_ip(peer);
        self.trusted_proxy_cidrs.iter().any(|cidr| cidr.contains(normalized))
    }

    pub fn check_same_origin(&self, peer: IpAddr, headers: &HeaderMap) -> Result<(), &'static str> {
        let source = header_trimmed(headers, header::ORIGIN).or_else(|| header_trimmed(headers, header::REFERER));
        if let Some(origin) = source {
            let expected_host = self.effective_host(peer, headers).ok_or("Missing Host header")?;
            let origin_host = extract_origin_host_port(origin).ok_or("Invalid Origin header")?;
            if !hosts_match(&origin_host, &expected_host) {
                return Err("Cross-origin request rejected");
            }
        }
        Ok(())
    }

    pub fn check_csrf(&self, peer: IpAddr, headers: &HeaderMap) -> Result<(), &'static str> {
        if header_trimmed(headers, CLIENT_HEADER_NAME) != Some(CLIENT_HEADER_VALUE) {
            return Err("Missing or invalid X-ECPA-Client header");
        }
        self.check_same_origin(peer, headers)
    }

    pub fn effective_host(&self, peer: IpAddr, headers: &HeaderMap) -> Option<String> {
        if self.is_trusted_proxy(peer) {
            if let Some(forwarded) = header_trimmed(headers, "x-forwarded-host")
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                return Some(forwarded.to_string());
            }
        }
        header_trimmed(headers, header::HOST).map(ToString::to_string)
    }

    pub fn client_key(&self, peer: IpAddr, headers: &HeaderMap) -> String {
        let normalized_peer = normalize_ip(peer);
        if !self.is_trusted_proxy(normalized_peer) {
            return normalized_peer.to_string();
        }
        let mut last_valid = None;
        for value in headers.get_all("x-forwarded-for").iter().rev() {
            let Ok(raw_xff) = value.to_str() else {
                continue;
            };
            for part in raw_xff.rsplit(',') {
                let Some(ip) = parse_forwarded_ip(part) else {
                    continue;
                };
                last_valid = Some(ip);
                if !self.is_trusted_proxy(ip) {
                    return ip.to_string();
                }
            }
        }
        if let Some(ip) = last_valid {
            return ip.to_string();
        }
        headers
            .get_all("x-real-ip")
            .iter()
            .rev()
            .filter_map(|v| v.to_str().ok())
            .find_map(parse_forwarded_ip)
            .unwrap_or(normalized_peer)
            .to_string()
    }

    pub fn check_rate_limit(&self, client_key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let attempts = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(until) = attempts.get(client_key).and_then(|a| a.lock_until).filter(|&u| now < u) {
            return Err(until.duration_since(now).as_secs().max(1));
        }
        Ok(())
    }

    pub fn record_login_failure(&self, client_key: &str) {
        let now = Instant::now();
        let mut attempts = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        if !attempts.contains_key(client_key) && attempts.len() >= MAX_LOGIN_TRACKED_CLIENTS {
            attempts.retain(|_, a| !(a.lock_until.is_none_or(|u| now >= u) && now.duration_since(a.last_failure) > LOGIN_IDLE_RESET));
            if attempts.len() >= MAX_LOGIN_TRACKED_CLIENTS {
                if let Some(oldest) = attempts.iter().min_by_key(|(_, a)| a.last_failure).map(|(k, _)| k.clone()) {
                    attempts.remove(&oldest);
                }
            }
        }
        let entry = attempts.entry(client_key.to_string()).or_insert(LoginAttempt {
            failures: 0,
            last_failure: now,
            lock_until: None,
        });
        if now.duration_since(entry.last_failure) > LOGIN_IDLE_RESET {
            entry.failures = 0;
            entry.lock_until = None;
        }
        entry.failures = entry.failures.saturating_add(1);
        entry.last_failure = now;
        let lock_secs = match entry.failures { 0..=4 => None, 5 => Some(5), 6 => Some(15), 7 => Some(30), _ => Some(60) };
        if let Some(secs) = lock_secs {
            entry.lock_until = Some(now + Duration::from_secs(secs));
        }
    }

    pub fn clear_login_failures(&self, client_key: &str) {
        self.attempts.lock().unwrap_or_else(|e| e.into_inner()).remove(client_key);
    }

    fn sign_current_session(&self, remember: bool) -> Result<(String, u64), String> {
        let ttl_secs = self.ttl_for(remember);
        let inner = self.read_inner();
        Ok((sign_session_token(&inner.session_secret, inner.session_version, ttl_secs, remember)?, ttl_secs))
    }

    pub fn verify_login(&self, password: &str, remember: bool) -> Result<(String, u64), &'static str> {
        let hash = self.read_inner().password_hash.clone().ok_or("WebUI password is not configured")?;
        if !verify_password(password, &hash) {
            return Err("Invalid password");
        }
        self.sign_current_session(remember).map_err(|_| "Failed to create session")
    }

    pub async fn verify_login_async(self: &Arc<Self>, password: String, remember: bool) -> Result<(String, u64), &'static str> {
        let hash = self.read_inner().password_hash.clone().ok_or("WebUI password is not configured")?;
        let ok = tokio::task::spawn_blocking(move || verify_password(&password, &hash))
            .await
            .map_err(|_| "Failed to verify password")?;
        if !ok {
            return Err("Invalid password");
        }
        self.sign_current_session(remember).map_err(|_| "Failed to create session")
    }

    pub fn change_password(&self, current_password: &str, new_password: &str, remember: bool) -> Result<(String, u64), String> {
        if new_password.chars().count() < MIN_PASSWORD_LEN {
            return Err(format!("New password must be at least {MIN_PASSWORD_LEN} characters long"));
        }
        let existing_hash = self.read_inner().password_hash.clone().ok_or_else(|| "WebUI password is not configured".to_string())?;
        if !verify_password(current_password, &existing_hash) {
            return Err("Current password is incorrect".to_string());
        }
        let new_hash = hash_password(new_password)?;

        let _write_guard = self.config_write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (latest_hash, mut next_cfg, next_version) = {
            let inner = self.read_inner();
            let latest = inner.password_hash.clone().ok_or_else(|| "WebUI password is not configured".to_string())?;
            (latest, inner.file_config.clone(), inner.session_version.saturating_add(1))
        };
        if latest_hash != existing_hash && !verify_password(current_password, &latest_hash) {
            return Err("Current password is incorrect".to_string());
        }
        next_cfg.password_hash = Some(new_hash.clone());
        next_cfg.session_version = Some(next_version);
        save_file_config(&self.config_path, &next_cfg)?;

        let ttl_secs = self.ttl_for(remember);
        let mut inner = self.write_inner();
        inner.password_hash = Some(new_hash);
        inner.session_version = next_version;
        inner.file_config = next_cfg;
        Ok((sign_session_token(&inner.session_secret, inner.session_version, ttl_secs, remember)?, ttl_secs))
    }

    pub async fn change_password_async(self: &Arc<Self>, current: String, new: String, remember: bool) -> Result<(String, u64), String> {
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.change_password(&current, &new, remember))
            .await
            .map_err(|e| format!("Password update task failed: {e}"))?
    }

    pub fn network_settings(&self, runtime: &WebServerRuntimeInfo) -> WebUiNetworkSettings {
        self.build_network_settings(runtime, &self.read_inner().file_config)
    }

    pub fn update_network_settings(&self, runtime: &WebServerRuntimeInfo, host: &str, port: u16) -> Result<WebUiNetworkSettings, String> {
        let normalized_host = normalize_listen_host(host)?;
        if port == 0 {
            return Err("Listen port must be between 1 and 65535".to_string());
        }
        let _write_guard = self.config_write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut next_cfg = self.read_inner().file_config.clone();
        next_cfg.host = Some(normalized_host);
        next_cfg.port = Some(port);
        save_file_config(&self.config_path, &next_cfg)?;
        let mut inner = self.write_inner();
        inner.file_config = next_cfg;
        Ok(self.build_network_settings(runtime, &inner.file_config))
    }

    pub async fn update_network_settings_async(self: &Arc<Self>, runtime: WebServerRuntimeInfo, host: String, port: u16) -> Result<WebUiNetworkSettings, String> {
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.update_network_settings(&runtime, &host, port))
            .await
            .map_err(|e| format!("Network settings update task failed: {e}"))?
    }

    fn build_network_settings(&self, runtime: &WebServerRuntimeInfo, file_config: &WebUiFileConfig) -> WebUiNetworkSettings {
        let saved_host = file_config.host.as_deref().and_then(|v| normalize_listen_host(v).ok()).unwrap_or_else(|| DEFAULT_WEB_HOST.to_string());
        let saved_port = file_config.port.filter(|&p| p != 0).unwrap_or(DEFAULT_WEB_PORT);
        let restart_required = saved_host != runtime.active_host || saved_port != runtime.active_port;
        WebUiNetworkSettings {
            active_host: runtime.active_host.clone(),
            active_port: runtime.active_port,
            allow_lan: !is_loopback_host(&saved_host),
            saved_host,
            saved_port,
            host_source: runtime.host_source,
            port_source: runtime.port_source,
            tls_enabled: runtime.tls_enabled,
            restart_required,
            config_path: ecpa_core::path_to_string(&self.config_path),
        }
    }

    fn build_cookie(&self, value: &str, max_age: u64, peer: IpAddr, headers: &HeaderMap) -> String {
        let secure = if self.is_https_request(peer, headers) { "; Secure" } else { "" };
        format!("{SESSION_COOKIE_NAME}={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{secure}")
    }

    pub fn build_session_cookie(&self, token: &str, ttl_secs: u64, peer: IpAddr, headers: &HeaderMap) -> String {
        self.build_cookie(token, ttl_secs, peer, headers)
    }

    pub fn build_logout_cookie(&self, peer: IpAddr, headers: &HeaderMap) -> String {
        self.build_cookie("", 0, peer, headers)
    }

    fn ttl_for(&self, remember: bool) -> u64 {
        if remember { self.remembered_session_ttl_secs } else { self.session_ttl_secs }
    }

    fn is_https_request(&self, peer: IpAddr, headers: &HeaderMap) -> bool {
        self.tls_enabled
            || (self.is_trusted_proxy(peer)
                && header_trimmed(headers, "x-forwarded-proto")
                    .and_then(|v| v.split(',').next())
                    .is_some_and(|p| p.trim().eq_ignore_ascii_case("https")))
    }
}

fn generate_webui_password() -> Result<String, String> {
    let bytes = random_bytes(GENERATED_PASSWORD_RANDOM_BYTES)?;
    let mut out = String::with_capacity(GENERATED_PASSWORD_PREFIX.len() + GENERATED_PASSWORD_RANDOM_BYTES * 2);
    out.push_str(GENERATED_PASSWORD_PREFIX);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn extract_session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|raw| raw.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(k, v)| {
            let token = v.trim();
            (k.trim() == SESSION_COOKIE_NAME && !token.is_empty()).then_some(token)
        })
}

fn extract_origin_host_port(origin: &str) -> Option<String> {
    let url = reqwest::Url::parse(origin).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

fn hosts_match(origin_host: &str, request_host: &str) -> bool {
    fn strip_default_port(s: &str) -> &str {
        let s = s.trim();
        s.strip_suffix(":80").or_else(|| s.strip_suffix(":443")).unwrap_or(s)
    }
    origin_host.trim().eq_ignore_ascii_case(request_host.trim())
        || strip_default_port(origin_host).eq_ignore_ascii_case(strip_default_port(request_host))
}

fn unix_now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn sign_session_token(secret: &[u8], version: u64, ttl_secs: u64, remembered: bool) -> Result<String, String> {
    let claims = SessionClaims {
        exp: unix_now_secs().saturating_add(ttl_secs),
        ver: version,
        nonce: URL_SAFE_NO_PAD.encode(random_bytes(16)?),
        rem: remembered,
    };
    let encoded_payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).map_err(|e| e.to_string())?);
    let mac = hmac_sha256(secret, encoded_payload.as_bytes());
    Ok(format!("{encoded_payload}.{}", URL_SAFE_NO_PAD.encode(mac)))
}

fn verify_session_token(token: &str, secret: &[u8], expected_version: u64) -> Option<VerifiedSession> {
    let (encoded_payload, encoded_sig) = token.split_once('.')?;
    let provided_sig = URL_SAFE_NO_PAD.decode(encoded_sig).ok()?;
    if !ct_eq(&provided_sig, &hmac_sha256(secret, encoded_payload.as_bytes())) {
        return None;
    }
    let claims = serde_json::from_slice::<SessionClaims>(&URL_SAFE_NO_PAD.decode(encoded_payload).ok()?).ok()?;
    (claims.ver == expected_version && claims.exp > unix_now_secs()).then_some(VerifiedSession { remembered: claims.rem })
}

pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = random_bytes(16)?;
    let derived = pbkdf2_hmac_sha256(password.as_bytes(), &salt, PBKDF2_ITERATIONS);
    Ok(format!("{PBKDF2_PREFIX}${PBKDF2_ITERATIONS}${}${}", URL_SAFE_NO_PAD.encode(salt), URL_SAFE_NO_PAD.encode(derived)))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let mut parts = stored.trim().split('$');
    let (Some(PBKDF2_PREFIX), Some(iter_str), Some(salt_b64), Some(hash_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Ok(iterations) = iter_str.parse::<u32>() else { return false; };
    if !(10_000..=5_000_000).contains(&iterations) {
        return false;
    }
    let (Ok(salt), Ok(expected)) = (URL_SAFE_NO_PAD.decode(salt_b64), URL_SAFE_NO_PAD.decode(hash_b64)) else {
        return false;
    };
    salt.len() >= 8
        && expected.len() == 32
        && ct_eq(&pbkdf2_hmac_sha256(password.as_bytes(), &salt, iterations), &expected)
}

fn random_bytes(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| format!("CSPRNG failed: {e}"))?;
    Ok(buf)
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    pbkdf2_hmac_array::<Sha256, 32>(password, salt, iterations)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (&x, &y)| acc | (x ^ y)) == 0
}

fn parse_forwarded_ip(raw: &str) -> Option<IpAddr> {
    raw.trim()
        .trim_matches(|c| c == '[' || c == ']')
        .parse::<IpAddr>()
        .ok()
        .map(normalize_ip)
}

#[cfg(test)]
mod tests;
