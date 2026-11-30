use crate::config::{
    is_loopback_host, normalize_ip, normalize_listen_host, save_file_config, IpCidr, SettingSource,
    WebServerConfig, WebUiFileConfig, DEFAULT_WEB_HOST, DEFAULT_WEB_PORT,
    REMEMBERED_SESSION_TTL_HOURS,
};
use axum::http::{header, HeaderMap};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ecpa_core::AppHandle as CoreAppHandle;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::IpAddr,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const SESSION_COOKIE_NAME: &str = "ecpa_session";
pub const CLIENT_HEADER_NAME: &str = "x-ecpa-client";
pub const CLIENT_HEADER_VALUE: &str = "webui";

const MANAGEMENT_SESSION_SIGNING_LABEL: &[u8] = b"ecpa-web session signing secret v2";
const MANAGEMENT_KEY_SESSION_VERSION: u64 = 2;
const PBKDF2_PREFIX: &str = "pbkdf2-sha256";
const PBKDF2_ITERATIONS: u32 = 600_000;
const MIN_PASSWORD_LEN: usize = 8;
const MAX_LOGIN_TRACKED_CLIENTS: usize = 5_000;
const LOGIN_IDLE_RESET: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthMode {
    None,
    ManagementKey,
    PasswordHash,
}

impl AuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::ManagementKey => "management-key",
            Self::PasswordHash => "password",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedSession {
    pub remembered: bool,
}

#[derive(Debug)]
pub struct AuthBootstrap {
    pub auth: AuthManager,
    pub generated_secret: Option<String>,
    pub legacy_default_warning: bool,
    pub needs_setup: bool,
}

#[derive(Debug)]
pub enum SetupPasswordError {
    AlreadyConfigured,
    Invalid(String),
    Internal(String),
}

#[derive(Clone, Debug)]
pub struct WebServerRuntimeInfo {
    pub active_host: String,
    pub active_port: u16,
    pub host_source: SettingSource,
    pub port_source: SettingSource,
    pub no_auth: bool,
    pub tls_enabled: bool,
}

impl From<&WebServerConfig> for WebServerRuntimeInfo {
    fn from(config: &WebServerConfig) -> Self {
        Self {
            active_host: config.host.clone(),
            active_port: config.port,
            host_source: config.host_source,
            port_source: config.port_source,
            no_auth: config.no_auth,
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
    pub no_auth: bool,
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
    mode: AuthMode,
    core_app: CoreAppHandle,
    trusted_proxy_cidrs: Vec<IpCidr>,
    tls_enabled: bool,
    session_ttl_secs: u64,
    remembered_session_ttl_secs: u64,
    config_path: PathBuf,
    inner: Mutex<AuthInner>,
    attempts: Mutex<HashMap<String, LoginAttempt>>,
}

impl std::fmt::Debug for AuthManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthManager")
            .field("mode", &self.mode)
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

impl AuthManager {
    pub fn initialize(
        config: &WebServerConfig,
        core_app: &CoreAppHandle,
        remote_launch: bool,
        core_generated_management_secret: Option<String>,
    ) -> Result<AuthBootstrap, String> {
        let mut file_config = config.file_config.clone();
        let mut dirty = false;
        let mut generated_secret = None;
        let mut legacy_default_warning = false;

        if file_config.host.is_none() {
            file_config.host = Some(DEFAULT_WEB_HOST.to_string());
            dirty = true;
        }
        if file_config.port.is_none() {
            file_config.port = Some(DEFAULT_WEB_PORT);
            dirty = true;
        }
        if file_config
            .password_hash
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            file_config.password_hash = None;
            dirty = true;
        }

        let session_ttl_secs = config.session_ttl_hours.saturating_mul(3600);
        let remembered_session_ttl_secs = config
            .session_ttl_hours
            .max(REMEMBERED_SESSION_TTL_HOURS)
            .saturating_mul(3600);

        let has_legacy_password_hash = file_config
            .password_hash
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());

        let (mode, session_secret, session_version) = if config.no_auth {
            (AuthMode::None, Vec::new(), 1)
        } else if !remote_launch && !has_legacy_password_hash {
            // Unified management-key mode: the local CPA management key is the single
            // operator credential and derives the HMAC session signing key.
            let active_key = if let Some(override_key) = config.password_override.as_deref() {
                if !is_loopback_host(&config.host)
                    && ecpa_core::is_legacy_default_secret(override_key)
                {
                    return Err(format!(
                        "Refusing to bind non-loopback host '{}' while using the legacy default management key '123456'. Set a strong key via --management-key / ECPA_MANAGEMENT_KEY or rotate it first.",
                        config.host
                    ));
                }
                ecpa_core::update_local_management_secret_key(core_app, override_key.to_string())?
            } else {
                let (key, newly_generated) =
                    ecpa_core::ensure_local_management_secret_key(core_app)?;
                if newly_generated {
                    generated_secret = Some(key.clone());
                } else if core_generated_management_secret.as_deref() == Some(key.as_str()) {
                    generated_secret = core_generated_management_secret;
                }
                key
            };

            if ecpa_core::is_legacy_default_secret(&active_key) {
                if !is_loopback_host(&config.host) {
                    return Err(format!(
                        "Refusing to bind non-loopback host '{}' while using the legacy default management key '123456'. Set a strong key via --management-key / ECPA_MANAGEMENT_KEY or rotate it first.",
                        config.host
                    ));
                }
                legacy_default_warning = true;
            }

            (
                AuthMode::ManagementKey,
                Vec::new(),
                MANAGEMENT_KEY_SESSION_VERSION,
            )
        } else {
            // Legacy standalone webui.toml password hash (preserved so existing
            // deployments never silently downgrade) or remote-launch standalone mode.
            let session_secret = match file_config
                .session_secret
                .as_deref()
                .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
                .filter(|bytes| bytes.len() >= 32)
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

            if let Some(override_password) = config.password_override.as_deref() {
                let needs_update = file_config
                    .password_hash
                    .as_deref()
                    .is_none_or(|hash| !verify_password(override_password, hash));
                if needs_update {
                    file_config.password_hash = Some(hash_password(override_password)?);
                    session_version = session_version.saturating_add(1);
                    file_config.session_version = Some(session_version);
                    dirty = true;
                }
            }

            (AuthMode::PasswordHash, session_secret, session_version)
        };

        if dirty {
            save_file_config(&config.config_path(), &file_config)?;
        }

        let password_hash = file_config.password_hash.clone();
        let needs_setup = mode == AuthMode::PasswordHash
            && password_hash.as_deref().is_none_or(|s| s.trim().is_empty());
        let auth = Self {
            mode,
            core_app: core_app.clone(),
            trusted_proxy_cidrs: config.trusted_proxy_cidrs.clone(),
            tls_enabled: config.tls_enabled(),
            session_ttl_secs,
            remembered_session_ttl_secs,
            config_path: config.config_path(),
            inner: Mutex::new(AuthInner {
                password_hash,
                session_secret,
                session_version,
                file_config,
            }),
            attempts: Mutex::new(HashMap::new()),
        };

        Ok(AuthBootstrap {
            auth,
            generated_secret,
            legacy_default_warning,
            needs_setup,
        })
    }

    pub fn mode(&self) -> AuthMode {
        self.mode
    }

    pub fn auth_mode_str(&self) -> &'static str {
        self.mode.as_str()
    }

    pub fn auth_required(&self) -> bool {
        self.mode != AuthMode::None
    }

    pub fn needs_setup(&self) -> bool {
        if self.mode != AuthMode::PasswordHash {
            return false;
        }
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        inner
            .password_hash
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    }

    pub fn uses_management_key(&self) -> bool {
        self.mode == AuthMode::ManagementKey
    }

    pub fn active_management_key(&self) -> String {
        if self.mode != AuthMode::ManagementKey {
            return String::new();
        }
        ecpa_core::current_local_management_secret_key(&self.core_app).unwrap_or_default()
    }

    pub fn verify_session(&self, headers: &HeaderMap) -> Option<VerifiedSession> {
        match self.mode {
            AuthMode::None => Some(VerifiedSession { remembered: false }),
            AuthMode::ManagementKey => {
                let token = extract_session_cookie(headers)?;
                let key = self.active_management_key();
                if key.is_empty() {
                    return None;
                }
                let secret = derive_management_session_secret(&key);
                verify_session_token(&token, &secret, MANAGEMENT_KEY_SESSION_VERSION)
            }
            AuthMode::PasswordHash => {
                let token = extract_session_cookie(headers)?;
                let inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                verify_session_token(&token, &inner.session_secret, inner.session_version)
            }
        }
    }

    pub fn is_authenticated(&self, headers: &HeaderMap) -> bool {
        self.verify_session(headers).is_some()
    }

    pub fn is_trusted_proxy(&self, peer: IpAddr) -> bool {
        let normalized = normalize_ip(peer);
        self.trusted_proxy_cidrs
            .iter()
            .any(|cidr| cidr.contains(normalized))
    }

    pub fn check_same_origin(
        &self,
        peer: IpAddr,
        headers: &HeaderMap,
    ) -> Result<(), &'static str> {
        let source = headers
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .or_else(|| {
                headers
                    .get(header::REFERER)
                    .and_then(|v| v.to_str().ok())
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
            });

        if let Some(origin) = source {
            let expected_host = self
                .effective_host(peer, headers)
                .ok_or("Missing Host header")?;
            let origin_host = extract_origin_host_port(origin).ok_or("Invalid Origin header")?;
            if !hosts_match(&origin_host, &expected_host) {
                return Err("Cross-origin request rejected");
            }
        }
        Ok(())
    }

    pub fn check_csrf(&self, peer: IpAddr, headers: &HeaderMap) -> Result<(), &'static str> {
        let client = headers
            .get(CLIENT_HEADER_NAME)
            .and_then(|v| v.to_str().ok())
            .map(str::trim);
        if client != Some(CLIENT_HEADER_VALUE) {
            return Err("Missing or invalid X-ECPA-Client header");
        }
        self.check_same_origin(peer, headers)
    }

    pub fn effective_host(&self, peer: IpAddr, headers: &HeaderMap) -> Option<String> {
        if self.is_trusted_proxy(peer) {
            if let Some(forwarded) = headers
                .get("x-forwarded-host")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                return Some(forwarded.to_string());
            }
        }
        headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToString::to_string)
    }

    /// Resolves the client IP used as the login rate-limit bucket.
    /// Forwarding headers are consulted only when the direct TCP peer belongs to
    /// an explicitly trusted proxy CIDR; walking `X-Forwarded-For` right-to-left
    /// picks the rightmost untrusted IP so attackers cannot spoof leftmost values.
    pub fn client_key(&self, peer: IpAddr, headers: &HeaderMap) -> String {
        let normalized_peer = normalize_ip(peer);
        if !self.is_trusted_proxy(normalized_peer) {
            return normalized_peer.to_string();
        }
        if let Some(raw_xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            let mut last_valid: Option<IpAddr> = None;
            for part in raw_xff.rsplit(',') {
                let candidate = part.trim().trim_matches(|c| c == '[' || c == ']');
                let Ok(parsed) = candidate.parse::<IpAddr>() else {
                    continue;
                };
                let ip = normalize_ip(parsed);
                last_valid = Some(ip);
                if !self.is_trusted_proxy(ip) {
                    return ip.to_string();
                }
            }
            if let Some(ip) = last_valid {
                return ip.to_string();
            }
        }
        if let Some(real_ip) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .and_then(|s| s.parse::<IpAddr>().ok())
        {
            return normalize_ip(real_ip).to_string();
        }
        normalized_peer.to_string()
    }

    pub fn check_rate_limit(&self, client_key: &str) -> Result<(), u64> {
        let now = Instant::now();
        let attempts = self
            .attempts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(attempt) = attempts.get(client_key) else {
            return Ok(());
        };
        if let Some(lock_until) = attempt.lock_until {
            if now < lock_until {
                return Err(lock_until.duration_since(now).as_secs().max(1));
            }
        }
        Ok(())
    }

    pub fn record_login_failure(&self, client_key: &str) {
        let now = Instant::now();
        let mut attempts = self
            .attempts
            .lock()
            .unwrap_or_else(|error| error.into_inner());

        if !attempts.contains_key(client_key) && attempts.len() >= MAX_LOGIN_TRACKED_CLIENTS {
            attempts.retain(|_, attempt| {
                let unlocked = attempt.lock_until.is_none_or(|until| now >= until);
                !(unlocked && now.duration_since(attempt.last_failure) > LOGIN_IDLE_RESET)
            });
            if attempts.len() >= MAX_LOGIN_TRACKED_CLIENTS {
                if let Some(oldest_key) = attempts
                    .iter()
                    .min_by_key(|(_, attempt)| attempt.last_failure)
                    .map(|(key, _)| key.clone())
                {
                    attempts.remove(&oldest_key);
                }
            }
        }

        let entry = attempts
            .entry(client_key.to_string())
            .or_insert(LoginAttempt {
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
        let lock_duration = match entry.failures {
            0..=4 => None,
            5 => Some(Duration::from_secs(5)),
            6 => Some(Duration::from_secs(15)),
            7 => Some(Duration::from_secs(30)),
            _ => Some(Duration::from_secs(60)),
        };
        if let Some(duration) = lock_duration {
            entry.lock_until = Some(now + duration);
        }
    }

    pub fn clear_login_failures(&self, client_key: &str) {
        let mut attempts = self
            .attempts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        attempts.remove(client_key);
    }

    pub fn verify_login(
        &self,
        password: &str,
        remember: bool,
    ) -> Result<(String, u64), &'static str> {
        let ttl_secs = self.ttl_for(remember);
        match self.mode {
            AuthMode::None => Ok((String::new(), ttl_secs)),
            AuthMode::ManagementKey => {
                let current = self.active_management_key();
                if current.is_empty() {
                    return Err("CPA management key is not configured");
                }
                let expected = derive_management_session_secret(&current);
                let provided = derive_management_session_secret(password.trim());
                if !ct_eq(&provided, &expected) {
                    return Err("Invalid management key");
                }
                let token = sign_session_token(
                    &expected,
                    MANAGEMENT_KEY_SESSION_VERSION,
                    ttl_secs,
                    remember,
                )
                .map_err(|_| "Failed to create session")?;
                Ok((token, ttl_secs))
            }
            AuthMode::PasswordHash => {
                let inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let hash = inner
                    .password_hash
                    .as_deref()
                    .ok_or("WebUI password is not configured")?;
                if !verify_password(password, hash) {
                    return Err("Invalid password");
                }
                let token = sign_session_token(
                    &inner.session_secret,
                    inner.session_version,
                    ttl_secs,
                    remember,
                )
                .map_err(|_| "Failed to create session")?;
                Ok((token, ttl_secs))
            }
        }
    }

    pub fn change_password(
        &self,
        current_password: &str,
        new_password: &str,
        remember: bool,
    ) -> Result<(String, u64), String> {
        let ttl_secs = self.ttl_for(remember);
        match self.mode {
            AuthMode::None => {
                Err("Cannot change credentials when --no-auth is enabled".to_string())
            }
            AuthMode::ManagementKey => {
                let current_trimmed = current_password.trim();
                let new_trimmed = new_password.trim();
                if new_trimmed.chars().count() < MIN_PASSWORD_LEN {
                    return Err(format!(
                        "New management key must be at least {MIN_PASSWORD_LEN} characters long"
                    ));
                }
                ecpa_core::validate_strong_management_secret_key(new_trimmed)?;
                let existing = self.active_management_key();
                if existing.is_empty() {
                    return Err("CPA management key is not configured".to_string());
                }
                let expected = derive_management_session_secret(&existing);
                let provided = derive_management_session_secret(current_trimmed);
                if !ct_eq(&provided, &expected) {
                    return Err("Current management key is incorrect".to_string());
                }
                let saved = ecpa_core::update_local_management_secret_key(
                    &self.core_app,
                    new_trimmed.to_string(),
                )?;
                let derived = derive_management_session_secret(&saved);
                let token = sign_session_token(
                    &derived,
                    MANAGEMENT_KEY_SESSION_VERSION,
                    ttl_secs,
                    remember,
                )?;
                Ok((token, ttl_secs))
            }
            AuthMode::PasswordHash => {
                if new_password.chars().count() < MIN_PASSWORD_LEN {
                    return Err(format!(
                        "New password must be at least {MIN_PASSWORD_LEN} characters long"
                    ));
                }
                let new_hash = hash_password(new_password)?;
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let existing_hash = inner
                    .password_hash
                    .as_deref()
                    .ok_or_else(|| "WebUI password is not configured".to_string())?;
                if !verify_password(current_password, existing_hash) {
                    return Err("Current password is incorrect".to_string());
                }

                let next_version = inner.session_version.saturating_add(1);
                let mut next_file_config = inner.file_config.clone();
                next_file_config.password_hash = Some(new_hash.clone());
                next_file_config.session_version = Some(next_version);
                save_file_config(&self.config_path, &next_file_config)?;

                inner.password_hash = Some(new_hash);
                inner.session_version = next_version;
                inner.file_config = next_file_config;

                let token = sign_session_token(
                    &inner.session_secret,
                    inner.session_version,
                    ttl_secs,
                    remember,
                )?;
                Ok((token, ttl_secs))
            }
        }
    }

    pub fn setup_initial_password(
        &self,
        new_password: &str,
        remember: bool,
    ) -> Result<(String, u64), SetupPasswordError> {
        if self.mode != AuthMode::PasswordHash {
            return Err(SetupPasswordError::AlreadyConfigured);
        }
        if new_password.chars().count() < MIN_PASSWORD_LEN {
            return Err(SetupPasswordError::Invalid(format!(
                "Password must be at least {MIN_PASSWORD_LEN} characters long"
            )));
        }
        let ttl_secs = self.ttl_for(remember);
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if inner
            .password_hash
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return Err(SetupPasswordError::AlreadyConfigured);
        }
        let new_hash = hash_password(new_password).map_err(SetupPasswordError::Internal)?;
        let next_version = inner.session_version.max(1);
        let mut next_file_config = inner.file_config.clone();
        next_file_config.password_hash = Some(new_hash.clone());
        next_file_config.session_version = Some(next_version);
        save_file_config(&self.config_path, &next_file_config)
            .map_err(SetupPasswordError::Internal)?;

        inner.password_hash = Some(new_hash);
        inner.session_version = next_version;
        inner.file_config = next_file_config;

        let token = sign_session_token(
            &inner.session_secret,
            inner.session_version,
            ttl_secs,
            remember,
        )
        .map_err(SetupPasswordError::Internal)?;
        Ok((token, ttl_secs))
    }

    pub fn network_settings(&self, runtime: &WebServerRuntimeInfo) -> WebUiNetworkSettings {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.build_network_settings(runtime, &inner.file_config)
    }

    pub fn update_network_settings(
        &self,
        runtime: &WebServerRuntimeInfo,
        host: &str,
        port: u16,
    ) -> Result<WebUiNetworkSettings, String> {
        let normalized_host = normalize_listen_host(host)?;
        if port == 0 {
            return Err("Listen port must be between 1 and 65535".to_string());
        }
        if self.mode == AuthMode::None && !is_loopback_host(&normalized_host) {
            return Err(format!(
                "Refusing to bind outside 127.0.0.1 / ::1 while --no-auth is enabled (requested '{normalized_host}')."
            ));
        }
        if self.mode == AuthMode::ManagementKey
            && !is_loopback_host(&normalized_host)
            && ecpa_core::is_legacy_default_secret(&self.active_management_key())
        {
            return Err(format!(
                "Refusing to bind outside 127.0.0.1 / ::1 while using the legacy default management key '123456' (requested '{normalized_host}'). Rotate the management key first."
            ));
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut next_file_config = inner.file_config.clone();
        next_file_config.host = Some(normalized_host);
        next_file_config.port = Some(port);
        save_file_config(&self.config_path, &next_file_config)?;
        inner.file_config = next_file_config;
        Ok(self.build_network_settings(runtime, &inner.file_config))
    }

    fn build_network_settings(
        &self,
        runtime: &WebServerRuntimeInfo,
        file_config: &WebUiFileConfig,
    ) -> WebUiNetworkSettings {
        let saved_host = file_config
            .host
            .as_deref()
            .and_then(|value| normalize_listen_host(value).ok())
            .unwrap_or_else(|| DEFAULT_WEB_HOST.to_string());
        let saved_port = file_config
            .port
            .filter(|port| *port != 0)
            .unwrap_or(DEFAULT_WEB_PORT);
        let restart_required =
            saved_host != runtime.active_host || saved_port != runtime.active_port;
        WebUiNetworkSettings {
            active_host: runtime.active_host.clone(),
            active_port: runtime.active_port,
            allow_lan: !is_loopback_host(&saved_host),
            saved_host,
            saved_port,
            host_source: runtime.host_source,
            port_source: runtime.port_source,
            no_auth: runtime.no_auth,
            tls_enabled: runtime.tls_enabled,
            restart_required,
            config_path: ecpa_core::path_to_string(&self.config_path),
        }
    }

    pub fn issue_management_session_cookie(
        &self,
        remember: bool,
        peer: IpAddr,
        headers: &HeaderMap,
    ) -> Result<String, String> {
        let key = self.active_management_key();
        if key.is_empty() {
            return Err("CPA management key is not configured".to_string());
        }
        let ttl_secs = self.ttl_for(remember);
        let secret = derive_management_session_secret(&key);
        let token = sign_session_token(&secret, MANAGEMENT_KEY_SESSION_VERSION, ttl_secs, remember)?;
        Ok(self.build_session_cookie(&token, ttl_secs, peer, headers))
    }

    pub fn build_session_cookie(
        &self,
        token: &str,
        ttl_secs: u64,
        peer: IpAddr,
        headers: &HeaderMap,
    ) -> String {
        let secure = self.is_https_request(peer, headers);
        let mut cookie = format!(
            "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={ttl_secs}"
        );
        if secure {
            cookie.push_str("; Secure");
        }
        cookie
    }

    pub fn build_logout_cookie(&self, peer: IpAddr, headers: &HeaderMap) -> String {
        let mut cookie =
            format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
        if self.is_https_request(peer, headers) {
            cookie.push_str("; Secure");
        }
        cookie
    }

    fn ttl_for(&self, remember: bool) -> u64 {
        if remember {
            self.remembered_session_ttl_secs
        } else {
            self.session_ttl_secs
        }
    }

    fn is_https_request(&self, peer: IpAddr, headers: &HeaderMap) -> bool {
        if self.tls_enabled {
            return true;
        }
        if !self.is_trusted_proxy(peer) {
            return false;
        }
        headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"))
    }
}

fn derive_management_session_secret(management_key: &str) -> [u8; 32] {
    hmac_sha256(
        management_key.trim().as_bytes(),
        MANAGEMENT_SESSION_SIGNING_LABEL,
    )
}

fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let Some((k, v)) = pair.trim().split_once('=') else {
                continue;
            };
            if k.trim() == SESSION_COOKIE_NAME {
                let token = v.trim();
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            }
        }
    }
    None
}

fn extract_origin_host_port(origin: &str) -> Option<String> {
    let url = reqwest::Url::parse(origin).ok()?;
    let host = url.host_str()?;
    match url.port() {
        Some(port) => Some(format!("{host}:{port}")),
        None => Some(host.to_string()),
    }
}

fn hosts_match(origin_host: &str, request_host: &str) -> bool {
    let normalize = |value: &str| {
        let lower = value.trim().to_ascii_lowercase();
        lower
            .strip_suffix(":80")
            .or_else(|| lower.strip_suffix(":443"))
            .unwrap_or(&lower)
            .to_string()
    };
    origin_host.eq_ignore_ascii_case(request_host.trim())
        || normalize(origin_host) == normalize(request_host)
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sign_session_token(
    secret: &[u8],
    version: u64,
    ttl_secs: u64,
    remembered: bool,
) -> Result<String, String> {
    let nonce_bytes = random_bytes(16)?;
    let claims = SessionClaims {
        exp: unix_now_secs().saturating_add(ttl_secs),
        ver: version,
        nonce: URL_SAFE_NO_PAD.encode(nonce_bytes),
        rem: remembered,
    };
    let payload = serde_json::to_vec(&claims).map_err(|error| error.to_string())?;
    let encoded_payload = URL_SAFE_NO_PAD.encode(payload);
    let mac = hmac_sha256(secret, encoded_payload.as_bytes());
    let encoded_sig = URL_SAFE_NO_PAD.encode(mac);
    Ok(format!("{encoded_payload}.{encoded_sig}"))
}

fn verify_session_token(
    token: &str,
    secret: &[u8],
    expected_version: u64,
) -> Option<VerifiedSession> {
    let (encoded_payload, encoded_sig) = token.split_once('.')?;
    let provided_sig = URL_SAFE_NO_PAD.decode(encoded_sig).ok()?;
    let expected_sig = hmac_sha256(secret, encoded_payload.as_bytes());
    if !ct_eq(&provided_sig, &expected_sig) {
        return None;
    }
    let payload_bytes = URL_SAFE_NO_PAD.decode(encoded_payload).ok()?;
    let claims = serde_json::from_slice::<SessionClaims>(&payload_bytes).ok()?;
    if claims.ver == expected_version && claims.exp > unix_now_secs() {
        Some(VerifiedSession {
            remembered: claims.rem,
        })
    } else {
        None
    }
}

pub fn hash_password(password: &str) -> Result<String, String> {
    let salt = random_bytes(16)?;
    let derived = pbkdf2_hmac_sha256(password.as_bytes(), &salt, PBKDF2_ITERATIONS);
    Ok(format!(
        "{PBKDF2_PREFIX}${PBKDF2_ITERATIONS}${}${}",
        URL_SAFE_NO_PAD.encode(salt),
        URL_SAFE_NO_PAD.encode(derived)
    ))
}

pub fn verify_password(password: &str, stored: &str) -> bool {
    let parts: Vec<&str> = stored.trim().split('$').collect();
    if parts.len() != 4 || parts[0] != PBKDF2_PREFIX {
        return false;
    }
    let Ok(iterations) = parts[1].parse::<u32>() else {
        return false;
    };
    if !(10_000..=5_000_000).contains(&iterations) {
        return false;
    }
    let (Ok(salt), Ok(expected)) = (
        URL_SAFE_NO_PAD.decode(parts[2]),
        URL_SAFE_NO_PAD.decode(parts[3]),
    ) else {
        return false;
    };
    if salt.len() < 8 || expected.len() != 32 {
        return false;
    }
    let derived = pbkdf2_hmac_sha256(password.as_bytes(), &salt, iterations);
    ct_eq(&derived, &expected)
}

fn random_bytes(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|error| format!("CSPRNG failed: {error}"))?;
    Ok(buf)
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());

    let mut u = hmac_sha256(password, &salt_block);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for i in 0..32 {
            out[i] ^= u[i];
        }
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        parse_cidr_list, DEFAULT_SESSION_TTL_HOURS, DEFAULT_WEB_HOST, DEFAULT_WEB_PORT,
    };
    use axum::http::HeaderValue;
    use std::fs;
    use std::net::Ipv4Addr;

    fn shared_test_core_dir() -> PathBuf {
        static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            let dir = std::env::temp_dir().join(format!(
                "ecpa-web-shared-core-test-{}",
                std::process::id()
            ));
            let _ = fs::create_dir_all(&dir);
            ecpa_core::set_data_dir_override(dir.clone());
            dir
        })
        .clone()
    }

    fn mock_core_with_config() -> CoreAppHandle {
        let _ = shared_test_core_dir();
        let app = CoreAppHandle::mock();
        app.manage(ecpa_core::GuiConfigState::new(
            ecpa_core::GuiConfigFile::default(),
        ));
        app
    }

    #[test]
    fn pbkdf2_hashes_and_verifies_passwords() {
        let salt = b"0123456789abcdef";
        let derived = pbkdf2_hmac_sha256(b"password", salt, 10_000);
        let stored = format!(
            "{PBKDF2_PREFIX}$10000${}${}",
            URL_SAFE_NO_PAD.encode(salt),
            URL_SAFE_NO_PAD.encode(derived)
        );
        assert!(verify_password("password", &stored));
        assert!(!verify_password("wrong", &stored));
    }

    #[test]
    fn session_tokens_respect_version_secret_and_remembered_flag() {
        let secret = b"super-secret-32-byte-session-key!";
        let token = sign_session_token(secret, 2, 3600, true).unwrap();
        let verified = verify_session_token(&token, secret, 2).unwrap();
        assert!(verified.remembered);
        assert!(verify_session_token(&token, secret, 3).is_none());
        assert!(verify_session_token(&token, b"wrong-secret", 2).is_none());
    }

    #[test]
    fn trusted_proxy_cidr_resolves_rightmost_untrusted_client_ip() {
        let tmp = std::env::temp_dir().join(format!(
            "ecpa-web-cidr-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let core_app = mock_core_with_config();
        let cfg = WebServerConfig {
            host: DEFAULT_WEB_HOST.to_string(),
            port: DEFAULT_WEB_PORT,
            host_source: SettingSource::Default,
            port_source: SettingSource::Default,
            data_dir: tmp.clone(),
            password_override: Some("strong-management-key-123".to_string()),
            no_auth: false,
            trust_proxy: true,
            trusted_proxy_cidrs: parse_cidr_list("127.0.0.1/32,10.0.0.0/8").unwrap(),
            tls_cert: None,
            tls_key: None,
            static_dir: None,
            session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
            file_config: WebUiFileConfig::default(),
        };
        let bootstrap = AuthManager::initialize(&cfg, &core_app, false, None).unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.1.1.1, 203.0.113.5, 10.0.0.5"),
        );

        // From a trusted proxy peer: picks rightmost untrusted IP (203.0.113.5), ignoring spoofed leftmost 1.1.1.1
        assert_eq!(
            bootstrap
                .auth
                .client_key(IpAddr::V4(Ipv4Addr::LOCALHOST), &headers),
            "203.0.113.5"
        );
        // From an untrusted direct peer: ignores X-Forwarded-For completely
        assert_eq!(
            bootstrap
                .auth
                .client_key(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 9)), &headers),
            "198.51.100.9"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn progressive_rate_limit_locks_after_five_failures() {
        let tmp = std::env::temp_dir().join(format!(
            "ecpa-web-ratelimit-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let core_app = mock_core_with_config();
        let cfg = WebServerConfig {
            host: DEFAULT_WEB_HOST.to_string(),
            port: DEFAULT_WEB_PORT,
            host_source: SettingSource::Default,
            port_source: SettingSource::Default,
            data_dir: tmp.clone(),
            password_override: Some("strong-management-key-123".to_string()),
            no_auth: false,
            trust_proxy: false,
            trusted_proxy_cidrs: Vec::new(),
            tls_cert: None,
            tls_key: None,
            static_dir: None,
            session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
            file_config: WebUiFileConfig::default(),
        };
        let bootstrap = AuthManager::initialize(&cfg, &core_app, false, None).unwrap();
        for _ in 0..4 {
            bootstrap.auth.record_login_failure("203.0.113.10");
            assert!(bootstrap.auth.check_rate_limit("203.0.113.10").is_ok());
        }
        bootstrap.auth.record_login_failure("203.0.113.10");
        assert!(bootstrap.auth.check_rate_limit("203.0.113.10").is_err());
        bootstrap.auth.clear_login_failures("203.0.113.10");
        assert!(bootstrap.auth.check_rate_limit("203.0.113.10").is_ok());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn management_key_rotation_immediately_invalidates_old_sessions() {
        let tmp = std::env::temp_dir().join(format!(
            "ecpa-web-rotate-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let core_app = mock_core_with_config();
        let cfg = WebServerConfig {
            host: DEFAULT_WEB_HOST.to_string(),
            port: DEFAULT_WEB_PORT,
            host_source: SettingSource::Default,
            port_source: SettingSource::Default,
            data_dir: tmp.clone(),
            password_override: Some("initial-strong-key-1234".to_string()),
            no_auth: false,
            trust_proxy: false,
            trusted_proxy_cidrs: Vec::new(),
            tls_cert: None,
            tls_key: None,
            static_dir: None,
            session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
            file_config: WebUiFileConfig::default(),
        };
        let bootstrap = AuthManager::initialize(&cfg, &core_app, false, None).unwrap();
        assert_eq!(bootstrap.auth.mode(), AuthMode::ManagementKey);

        let (old_token, _) = bootstrap
            .auth
            .verify_login("initial-strong-key-1234", false)
            .unwrap();
        let mut old_headers = HeaderMap::new();
        old_headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={old_token}")).unwrap(),
        );
        assert!(bootstrap.auth.is_authenticated(&old_headers));

        // Rotating the management key invalidates the previous cookie immediately
        let (new_token, _) = bootstrap
            .auth
            .change_password("initial-strong-key-1234", "rotated-strong-key-5678", true)
            .unwrap();
        assert!(!bootstrap.auth.is_authenticated(&old_headers));

        let mut new_headers = HeaderMap::new();
        new_headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={new_token}")).unwrap(),
        );
        let session = bootstrap.auth.verify_session(&new_headers).unwrap();
        assert!(session.remembered);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn non_loopback_bind_rejects_legacy_123456_management_key() {
        let tmp = std::env::temp_dir().join(format!(
            "ecpa-web-legacy-reject-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let core_app = mock_core_with_config();
        let cfg = WebServerConfig {
            host: "0.0.0.0".to_string(),
            port: DEFAULT_WEB_PORT,
            host_source: SettingSource::Default,
            port_source: SettingSource::Default,
            data_dir: tmp.clone(),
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
        assert!(AuthManager::initialize(&cfg, &core_app, false, None).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn non_loopback_override_with_legacy_123456_refuses_without_mutating_existing_key() {
        let tmp = std::env::temp_dir().join(format!(
            "ecpa-web-legacy-override-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let core_app = mock_core_with_config();
        ecpa_core::update_local_management_secret_key(
            &core_app,
            "existing-strong-key-9876".to_string(),
        )
        .unwrap();
        let cfg = WebServerConfig {
            host: "0.0.0.0".to_string(),
            port: DEFAULT_WEB_PORT,
            host_source: SettingSource::Default,
            port_source: SettingSource::Default,
            data_dir: tmp.clone(),
            password_override: Some("123456".to_string()),
            no_auth: false,
            trust_proxy: false,
            trusted_proxy_cidrs: Vec::new(),
            tls_cert: None,
            tls_key: None,
            static_dir: None,
            session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
            file_config: WebUiFileConfig::default(),
        };
        assert!(AuthManager::initialize(&cfg, &core_app, false, None).is_err());
        assert_eq!(
            ecpa_core::current_local_management_secret_key(&core_app).unwrap(),
            "existing-strong-key-9876"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn csrf_checks_client_header_and_origin_match() {
        let tmp = std::env::temp_dir().join(format!(
            "ecpa-web-auth-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&tmp).unwrap();
        let core_app = mock_core_with_config();
        let cfg = WebServerConfig {
            host: DEFAULT_WEB_HOST.to_string(),
            port: DEFAULT_WEB_PORT,
            host_source: SettingSource::Default,
            port_source: SettingSource::Default,
            data_dir: tmp.clone(),
            password_override: Some("correct-horse-battery".to_string()),
            no_auth: false,
            trust_proxy: false,
            trusted_proxy_cidrs: Vec::new(),
            tls_cert: None,
            tls_key: None,
            static_dir: None,
            session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
            file_config: WebUiFileConfig::default(),
        };
        let bootstrap = AuthManager::initialize(&cfg, &core_app, false, None).unwrap();
        assert!(bootstrap.generated_secret.is_none());

        let peer = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let mut headers = HeaderMap::new();
        assert!(bootstrap.auth.check_csrf(peer, &headers).is_err());

        headers.insert(CLIENT_HEADER_NAME, HeaderValue::from_static("webui"));
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9317"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:9317"),
        );
        assert!(bootstrap.auth.check_csrf(peer, &headers).is_ok());

        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://evil.example:9317"),
        );
        assert!(bootstrap.auth.check_csrf(peer, &headers).is_err());

        headers.insert(header::ORIGIN, HeaderValue::from_static("null"));
        assert!(bootstrap.auth.check_csrf(peer, &headers).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
