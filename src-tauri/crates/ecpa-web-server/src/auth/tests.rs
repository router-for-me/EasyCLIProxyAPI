use super::*;
use crate::config::{
    load_file_config, parse_cidr_list, DEFAULT_SESSION_TTL_HOURS, DEFAULT_WEB_HOST,
    DEFAULT_WEB_PORT,
};
use axum::http::HeaderValue;
use std::fs;
use std::net::Ipv4Addr;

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

fn test_config(data_dir: &PathBuf, password_override: Option<&str>) -> WebServerConfig {
    WebServerConfig {
        host: DEFAULT_WEB_HOST.to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: SettingSource::Default,
        port_source: SettingSource::Default,
        data_dir: data_dir.clone(),
        password_override: password_override.map(ToString::to_string),
        trust_proxy: false,
        trusted_proxy_cidrs: Vec::new(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config: WebUiFileConfig::default(),
    }
}

fn cookie_headers(token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={token}")).unwrap(),
    );
    headers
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
    assert!(verify_session_token(&token, secret, 2).unwrap().remembered);
    assert!(verify_session_token(&token, secret, 3).is_none());
    assert!(verify_session_token(&token, b"wrong-secret", 2).is_none());
}

#[test]
fn first_run_generates_and_persists_standalone_password_then_reuses_it() {
    let tmp = TempDir::new("ecpa-web-autogen-test");
    let mut cfg = test_config(&tmp.0, None);
    cfg.host = "0.0.0.0".to_string();
    let first = AuthManager::initialize(&cfg).unwrap();
    assert_eq!(first.auth.auth_mode_str(), "password");
    let generated = first
        .generated_password
        .as_deref()
        .expect("first run must generate a standalone password");
    assert!(generated.starts_with(GENERATED_PASSWORD_PREFIX));
    assert!(generated.len() >= GENERATED_PASSWORD_PREFIX.len() + 32);
    assert!(first.auth.verify_login(generated, false).is_ok());
    assert!(first.auth.verify_login("wrong-password", false).is_err());

    let reloaded_file = load_file_config(&cfg.config_path()).unwrap();
    assert!(reloaded_file.password_hash.is_some());
    let second = AuthManager::initialize(&WebServerConfig {
        file_config: reloaded_file,
        ..cfg
    })
    .unwrap();
    assert!(second.generated_password.is_none());
    assert!(second.auth.verify_login(generated, false).is_ok());
}

#[test]
fn trusted_proxy_cidr_resolves_rightmost_untrusted_client_ip() {
    let tmp = TempDir::new("ecpa-web-cidr-test");
    let mut cfg = test_config(&tmp.0, Some("strong-webui-password-123"));
    cfg.trust_proxy = true;
    cfg.trusted_proxy_cidrs = parse_cidr_list("127.0.0.1/32,10.0.0.0/8").unwrap();
    let bootstrap = AuthManager::initialize(&cfg).unwrap();

    let mut headers = HeaderMap::new();
    headers.insert(
        "x-forwarded-for",
        HeaderValue::from_static("1.1.1.1, 203.0.113.5, 10.0.0.5"),
    );
    assert_eq!(
        bootstrap.auth.client_key(IpAddr::V4(Ipv4Addr::LOCALHOST), &headers),
        "203.0.113.5"
    );
    assert_eq!(
        bootstrap
            .auth
            .client_key(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 9)), &headers),
        "198.51.100.9"
    );
}

#[test]
fn trusted_proxy_scans_all_xff_headers_right_to_left() {
    let tmp = TempDir::new("ecpa-web-multi-xff-test");
    let mut cfg = test_config(&tmp.0, Some("strong-webui-password-123"));
    cfg.trust_proxy = true;
    cfg.trusted_proxy_cidrs = parse_cidr_list("127.0.0.1/32,10.0.0.0/8").unwrap();
    let bootstrap = AuthManager::initialize(&cfg).unwrap();

    // Client spoofs an earlier X-Forwarded-For header while the trusted proxy
    // appends its own header instead of folding into the first one.
    let mut headers = HeaderMap::new();
    headers.append("x-forwarded-for", HeaderValue::from_static("198.51.100.1"));
    headers.append(
        "x-forwarded-for",
        HeaderValue::from_static("203.0.113.5, 10.0.0.5"),
    );
    assert_eq!(
        bootstrap
            .auth
            .client_key(IpAddr::V4(Ipv4Addr::LOCALHOST), &headers),
        "203.0.113.5"
    );

    // When the appended header only carries a trusted proxy hop, scanning
    // continues into the preceding header to find the client IP.
    let mut hop_headers = HeaderMap::new();
    hop_headers.append("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
    hop_headers.append("x-forwarded-for", HeaderValue::from_static("10.0.0.8"));
    assert_eq!(
        bootstrap
            .auth
            .client_key(IpAddr::V4(Ipv4Addr::LOCALHOST), &hop_headers),
        "203.0.113.9"
    );

    // Multiple X-Real-IP headers also prefer the rightmost valid proxy-added value
    // and accept bracketed IPv6 literals.
    let mut real_ip_headers = HeaderMap::new();
    real_ip_headers.append("x-real-ip", HeaderValue::from_static("198.51.100.2"));
    real_ip_headers.append("x-real-ip", HeaderValue::from_static("[2001:db8::42]"));
    assert_eq!(
        bootstrap
            .auth
            .client_key(IpAddr::V4(Ipv4Addr::LOCALHOST), &real_ip_headers),
        "2001:db8::42"
    );
}

#[test]
fn progressive_rate_limit_locks_after_five_failures() {
    let tmp = TempDir::new("ecpa-web-ratelimit-test");
    let bootstrap =
        AuthManager::initialize(&test_config(&tmp.0, Some("strong-webui-password-123"))).unwrap();
    for _ in 0..4 {
        bootstrap.auth.record_login_failure("203.0.113.10");
        assert!(bootstrap.auth.check_rate_limit("203.0.113.10").is_ok());
    }
    bootstrap.auth.record_login_failure("203.0.113.10");
    assert!(bootstrap.auth.check_rate_limit("203.0.113.10").is_err());
    bootstrap.auth.clear_login_failures("203.0.113.10");
    assert!(bootstrap.auth.check_rate_limit("203.0.113.10").is_ok());
}

#[test]
fn password_rotation_immediately_invalidates_old_sessions() {
    let tmp = TempDir::new("ecpa-web-rotate-test");
    let bootstrap =
        AuthManager::initialize(&test_config(&tmp.0, Some("initial-strong-pass-1234"))).unwrap();
    assert_eq!(bootstrap.auth.auth_mode_str(), "password");

    let (old_token, _) = bootstrap
        .auth
        .verify_login("initial-strong-pass-1234", false)
        .unwrap();
    let old_headers = cookie_headers(&old_token);
    assert!(bootstrap.auth.is_authenticated(&old_headers));

    let (new_token, _) = bootstrap
        .auth
        .change_password("initial-strong-pass-1234", "rotated-strong-pass-5678", true)
        .unwrap();
    assert!(!bootstrap.auth.is_authenticated(&old_headers));
    assert!(bootstrap.auth.verify_session(&cookie_headers(&new_token)).unwrap().remembered);
}

#[test]
fn csrf_checks_client_header_and_origin_match() {
    let tmp = TempDir::new("ecpa-web-auth-test");
    let bootstrap =
        AuthManager::initialize(&test_config(&tmp.0, Some("correct-horse-battery"))).unwrap();
    assert!(bootstrap.generated_password.is_none());

    let peer = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut headers = HeaderMap::new();
    assert!(bootstrap.auth.check_csrf(peer, &headers).is_err());

    headers.insert(CLIENT_HEADER_NAME, HeaderValue::from_static("webui"));
    headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9317"));
    headers.insert(header::ORIGIN, HeaderValue::from_static("http://127.0.0.1:9317"));
    assert!(bootstrap.auth.check_csrf(peer, &headers).is_ok());

    for bad_origin in ["http://evil.example:9317", "null"] {
        headers.insert(header::ORIGIN, HeaderValue::from_static(bad_origin));
        assert!(bootstrap.auth.check_csrf(peer, &headers).is_err());
    }
}

#[test]
fn startup_password_override_updates_hash_and_invalidates_old_sessions() {
    let tmp = TempDir::new("ecpa-web-startup-override-test");
    let cfg = test_config(&tmp.0, None);
    let first = AuthManager::initialize(&cfg).unwrap();
    assert!(!first.password_updated);
    let generated = first.generated_password.clone().unwrap();
    let (old_token, _) = first.auth.verify_login(&generated, false).unwrap();

    let second = AuthManager::initialize(&WebServerConfig {
        password_override: Some("new-startup-secret-9999".to_string()),
        file_config: load_file_config(&cfg.config_path()).unwrap(),
        ..cfg.clone()
    })
    .unwrap();
    assert!(second.generated_password.is_none() && second.password_updated);
    assert!(second.auth.verify_login(&generated, false).is_err());
    let (new_token, _) = second
        .auth
        .verify_login("new-startup-secret-9999", false)
        .unwrap();
    assert!(!second.auth.is_authenticated(&cookie_headers(&old_token)));

    let third = AuthManager::initialize(&WebServerConfig {
        password_override: Some("new-startup-secret-9999".to_string()),
        file_config: load_file_config(&cfg.config_path()).unwrap(),
        ..cfg
    })
    .unwrap();
    assert!(!third.password_updated);
    assert!(third.auth.is_authenticated(&cookie_headers(&new_token)));
}
