use super::*;
use crate::config::{
    load_file_config, parse_cidr_list, DEFAULT_SESSION_TTL_HOURS, DEFAULT_WEB_HOST,
    DEFAULT_WEB_PORT,
};
use axum::http::HeaderValue;
use std::fs;
use std::net::Ipv4Addr;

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
fn first_run_generates_and_persists_standalone_password_then_reuses_it() {
    let tmp = std::env::temp_dir().join(format!(
        "ecpa-web-autogen-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&tmp).unwrap();
    let cfg = WebServerConfig {
        host: "0.0.0.0".to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: SettingSource::Default,
        port_source: SettingSource::Default,
        data_dir: tmp.clone(),
        password_override: None,
        trust_proxy: false,
        trusted_proxy_cidrs: Vec::new(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config: WebUiFileConfig::default(),
    };
    let first = AuthManager::initialize(&cfg).unwrap();
    assert_eq!(first.auth.mode(), AuthMode::PasswordHash);
    let generated = first
        .generated_password
        .as_deref()
        .expect("first run must generate a standalone password");
    assert!(generated.starts_with(GENERATED_PASSWORD_PREFIX));
    assert!(generated.len() >= GENERATED_PASSWORD_PREFIX.len() + 32);
    assert!(first.auth.verify_login(generated, false).is_ok());
    assert!(first.auth.verify_login("wrong-password", false).is_err());

    // Second start loads persisted hash and does not regenerate
    let reloaded_file = load_file_config(&cfg.config_path()).unwrap();
    assert!(reloaded_file.password_hash.is_some());
    let cfg2 = WebServerConfig {
        file_config: reloaded_file,
        ..cfg
    };
    let second = AuthManager::initialize(&cfg2).unwrap();
    assert!(second.generated_password.is_none());
    assert!(second.auth.verify_login(generated, false).is_ok());

    let _ = fs::remove_dir_all(&tmp);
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
    let cfg = WebServerConfig {
        host: DEFAULT_WEB_HOST.to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: SettingSource::Default,
        port_source: SettingSource::Default,
        data_dir: tmp.clone(),
        password_override: Some("strong-webui-password-123".to_string()),
        trust_proxy: true,
        trusted_proxy_cidrs: parse_cidr_list("127.0.0.1/32,10.0.0.0/8").unwrap(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config: WebUiFileConfig::default(),
    };
    let bootstrap = AuthManager::initialize(&cfg).unwrap();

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
    let cfg = WebServerConfig {
        host: DEFAULT_WEB_HOST.to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: SettingSource::Default,
        port_source: SettingSource::Default,
        data_dir: tmp.clone(),
        password_override: Some("strong-webui-password-123".to_string()),
        trust_proxy: false,
        trusted_proxy_cidrs: Vec::new(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config: WebUiFileConfig::default(),
    };
    let bootstrap = AuthManager::initialize(&cfg).unwrap();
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
fn password_rotation_immediately_invalidates_old_sessions() {
    let tmp = std::env::temp_dir().join(format!(
        "ecpa-web-rotate-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&tmp).unwrap();
    let cfg = WebServerConfig {
        host: DEFAULT_WEB_HOST.to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: SettingSource::Default,
        port_source: SettingSource::Default,
        data_dir: tmp.clone(),
        password_override: Some("initial-strong-pass-1234".to_string()),
        trust_proxy: false,
        trusted_proxy_cidrs: Vec::new(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config: WebUiFileConfig::default(),
    };
    let bootstrap = AuthManager::initialize(&cfg).unwrap();
    assert_eq!(bootstrap.auth.mode(), AuthMode::PasswordHash);

    let (old_token, _) = bootstrap
        .auth
        .verify_login("initial-strong-pass-1234", false)
        .unwrap();
    let mut old_headers = HeaderMap::new();
    old_headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={old_token}")).unwrap(),
    );
    assert!(bootstrap.auth.is_authenticated(&old_headers));

    // Rotating the password bumps session_version and invalidates the previous cookie immediately
    let (new_token, _) = bootstrap
        .auth
        .change_password("initial-strong-pass-1234", "rotated-strong-pass-5678", true)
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
fn csrf_checks_client_header_and_origin_match() {
    let tmp = std::env::temp_dir().join(format!(
        "ecpa-web-auth-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&tmp).unwrap();
    let cfg = WebServerConfig {
        host: DEFAULT_WEB_HOST.to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: SettingSource::Default,
        port_source: SettingSource::Default,
        data_dir: tmp.clone(),
        password_override: Some("correct-horse-battery".to_string()),
        trust_proxy: false,
        trusted_proxy_cidrs: Vec::new(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config: WebUiFileConfig::default(),
    };
    let bootstrap = AuthManager::initialize(&cfg).unwrap();
    assert!(bootstrap.generated_password.is_none());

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

#[test]
fn startup_password_override_updates_hash_and_invalidates_old_sessions() {
    let tmp = std::env::temp_dir().join(format!(
        "ecpa-web-startup-override-test-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&tmp).unwrap();
    let cfg = WebServerConfig {
        host: DEFAULT_WEB_HOST.to_string(),
        port: DEFAULT_WEB_PORT,
        host_source: SettingSource::Default,
        port_source: SettingSource::Default,
        data_dir: tmp.clone(),
        password_override: None,
        trust_proxy: false,
        trusted_proxy_cidrs: Vec::new(),
        tls_cert: None,
        tls_key: None,
        static_dir: None,
        session_ttl_hours: DEFAULT_SESSION_TTL_HOURS,
        file_config: WebUiFileConfig::default(),
    };
    let first = AuthManager::initialize(&cfg).unwrap();
    assert!(!first.password_updated);
    let generated = first.generated_password.clone().unwrap();
    let (old_token, _) = first.auth.verify_login(&generated, false).unwrap();

    // Restart with a new --password override: updates hash, bumps session_version, invalidates old cookie
    let reloaded = load_file_config(&cfg.config_path()).unwrap();
    let cfg_override = WebServerConfig {
        password_override: Some("new-startup-secret-9999".to_string()),
        file_config: reloaded,
        ..cfg.clone()
    };
    let second = AuthManager::initialize(&cfg_override).unwrap();
    assert!(second.generated_password.is_none());
    assert!(second.password_updated);
    assert!(second.auth.verify_login(&generated, false).is_err());
    let (new_token, _) = second
        .auth
        .verify_login("new-startup-secret-9999", false)
        .unwrap();

    let mut old_headers = HeaderMap::new();
    old_headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={old_token}")).unwrap(),
    );
    assert!(!second.auth.is_authenticated(&old_headers));

    // Restarting again with the same --password is a no-op and preserves active sessions
    let reloaded_again = load_file_config(&cfg.config_path()).unwrap();
    let cfg_same = WebServerConfig {
        password_override: Some("new-startup-secret-9999".to_string()),
        file_config: reloaded_again,
        ..cfg
    };
    let third = AuthManager::initialize(&cfg_same).unwrap();
    assert!(!third.password_updated);
    let mut new_headers = HeaderMap::new();
    new_headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{SESSION_COOKIE_NAME}={new_token}")).unwrap(),
    );
    assert!(third.auth.is_authenticated(&new_headers));

    let _ = fs::remove_dir_all(&tmp);
}
