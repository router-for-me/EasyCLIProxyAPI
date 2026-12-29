use super::*;
use reqwest::Method;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const KEY: &str = "fixture-management-key";
const ETAG: &str = "\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"";

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        let path = crate::unique_test_temp_path("ecpa-remote-test");
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn bind_target(prefix: &str) -> (TcpListener, Target) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = Target::new(&format!("http://{}{prefix}", listener.local_addr().unwrap()), KEY).unwrap();
    (listener, target)
}

async fn persist_state(state: &RemoteCpaState, profile: Profile) -> ConnectionView {
    let mut selection = state.selection.lock().await;
    state.persist(&mut selection, profile).unwrap()
}

fn remote_profile(endpoint: &str, key: &str) -> Profile {
    Profile::Remote { endpoint: endpoint.into(), key: key.into() }
}

async fn receive(tcp: &mut TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let header_end = loop {
        let mut bytes = [0; 1024];
        let count = tcp.read(&mut bytes).await.unwrap();
        assert_ne!(count, 0);
        buf.extend_from_slice(&bytes[..count]);
        if let Some(i) = buf.windows(4).position(|b| b == b"\r\n\r\n") {
            break i + 4;
        }
        assert!(buf.len() < 16384);
    };
    let headers = std::str::from_utf8(&buf[..header_end]).unwrap().to_owned();
    let len = headers
        .lines()
        .find_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    while buf.len() < header_end + len {
        let mut bytes = [0; 1024];
        let count = tcp.read(&mut bytes).await.unwrap();
        assert_ne!(count, 0);
        buf.extend_from_slice(&bytes[..count]);
    }
    (headers, std::str::from_utf8(&buf[header_end..header_end + len]).unwrap().to_owned())
}

async fn accept_receive(listener: &TcpListener) -> (TcpStream, String, String) {
    let (mut tcp, _) = listener.accept().await.unwrap();
    let (headers, body) = receive(&mut tcp).await;
    (tcp, headers, body)
}

async fn send(tcp: &mut TcpStream, status: &str, other_headers: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{other_headers}\r\n{body}",
        body.len()
    );
    tcp.write_all(response.as_bytes()).await.unwrap();
}

async fn send_etag(tcp: &mut TcpStream, status: &str, body: &str) {
    send(tcp, status, &format!("ETag: {ETAG}\r\n"), body).await;
}

#[test]
fn validates_endpoint_base_and_accepts_http_and_https() {
    for (input, expected) in [
        (" http://127.0.0.1:8317 ", "http://127.0.0.1:8317/"),
        ("http://localhost:8317", "http://localhost:8317/"),
        ("http://[::1]:8317", "http://[::1]:8317/"),
        ("http://[fd12::1]/cpa", "http://[fd12::1]/cpa/"),
        ("http://192.168.2.5/cpa/", "http://192.168.2.5/cpa/"),
        ("https://CPA.example.com/cpa_A/~edge", "https://cpa.example.com/cpa_A/~edge/"),
    ] {
        assert_eq!(parse_endpoint(input).unwrap().as_str(), expected);
    }
    for input in ["http://cpa.lan", "http://example.com", "http://8.8.8.8", "http://169.254.169.254", "http://[2001:db8::1]/cpa"] {
        assert_eq!(parse_endpoint(input).unwrap().as_str(), format!("{input}/"));
    }
    for input in [
        "ftp://127.0.0.1", "http:127.0.0.1", "https:///example.com", "https://", "https://example.com:0",
        "https://user:pass@example.com", "https://example.com?a=key", "https://example.com/#key",
        "https://example.com//", "https://example.com/cpa//core", "https://example.com/cpa/../core",
        "https://example.com/cpa/%2e%2e", "https://example.com/cpa\\core",
        "https://example.com/cpa/v8/management/", "http://0.0.0.0",
    ] {
        assert_eq!(parse_endpoint(input).unwrap_err(), RemoteError::InvalidEndpoint, "{input}");
    }
    assert!(matches!(Target::new("http://localhost", "key\r\nforged"), Err(RemoteError::InvalidKey)));
    assert!(matches!(Target::new("http://localhost", " "), Err(RemoteError::KeyRequired)));
}

#[tokio::test]
async fn agent_catalog_uses_remote_prefix_and_client_authorization() {
    let (listener, target) = bind_target("/team/cpa").await;
    let fixture = tokio::spawn(async move {
        let (mut tcp, headers, _) = accept_receive(&listener).await;
        assert!(headers.starts_with("GET /team/cpa/v1/models HTTP/1.1"));
        assert!(headers.to_ascii_lowercase().contains("authorization: bearer client-only"));
        assert!(!headers.contains(KEY));
        send(&mut tcp, "200 OK", "", r#"{"data":[{"id":"only-on-remote"}]}"#).await;
    });
    let origin = target.endpoint.as_str().trim_end_matches('/').to_owned();
    let result = AGENT_ORIGIN.scope(origin, crate::fetch_agent_models_basic(443, "client-only")).await.unwrap();
    assert_eq!(result[0].name, "only-on-remote");
    fixture.await.unwrap();
}

#[tokio::test]
async fn profile_switch_keeps_local_files_unmodified_and_never_exports_its_key() {
    let dir = TestDir::new();
    let (path, local_file) = (dir.0.join(PROFILE_FILE), dir.0.join("config.toml"));
    fs::write(&local_file, "local setting sentinel").unwrap();
    let local = RemoteCpaState::from_path(Some(path.clone()));
    assert!(!local.remote_launch);
    {
        let mut sel = local.selection.lock().await;
        let chosen = local.persist(&mut sel, remote_profile("http://127.0.0.1:9999/", KEY)).unwrap();
        assert!(chosen.remote_active && chosen.remote_selected);
        assert!(!serde_json::to_string(&chosen).unwrap().contains(KEY));
        assert!(matches!(current_target(local.remote_launch, &sel, chosen.revision), Err(RemoteError::NotActive)));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let remote = RemoteCpaState::from_path(Some(path.clone()));
    assert!(remote.remote_launch);
    let mut sel = remote.selection.lock().await;
    assert!(candidate(&sel, "http://127.0.0.1:9999".into(), "".into()).is_ok());
    for changed in ["http://127.0.0.1:9998", "http://127.0.0.1:9999/new", "https://127.0.0.1:9999"] {
        assert!(matches!(candidate(&sel, changed.into(), "".into()), Err(RemoteError::KeyRequired)));
    }
    sel.keys_etag = Some((1, header::HeaderValue::from_static(ETAG)));
    let active_rev = sel.revision;
    assert!(remote.selection.try_lock().is_err());
    remote.persist(&mut sel, remote_profile("http://127.0.0.1:9998/", "second-key")).unwrap();
    assert!(matches!(current_target(true, &sel, active_rev), Err(RemoteError::EndpointChanged)));
    assert!(sel.keys_etag.is_none());
    let active = current_target(true, &sel, sel.revision).unwrap();
    assert_eq!((active.endpoint.port(), &active.auth), (Some(9998), &header::HeaderValue::from_static("Bearer second-key")));
    let restored = remote.persist(&mut sel, Profile::Local).unwrap();
    assert_eq!(restored.endpoint, None);
    assert!(!restored.remote_selected && !restored.remote_active);
    let persisted = read_profile(&path).unwrap();
    assert!(persisted.active.is_none() && persisted.instances.len() == 2);
    assert_eq!(candidate(&sel, "http://127.0.0.1:9999/".into(), String::new()).unwrap().1, KEY);
    assert!(!serde_json::to_string(&restored).unwrap().contains("second-key"));
    drop(sel);

    let mut restarted = RemoteCpaState::from_path(Some(path.clone()));
    assert!(!restarted.remote_launch && restarted.take_builtin_start().unwrap());
    assert!(!RemoteCpaState::from_path(Some(path.clone())).take_builtin_start().unwrap());
    assert_eq!(fs::read_to_string(local_file).unwrap(), "local setting sentinel");
    fs::write(&path, "unable to parse").unwrap();
    let corrupt = RemoteCpaState::from_path(Some(path));
    assert!(corrupt.remote_launch && corrupt.view(&*corrupt.selection.lock().await).needs_repair);
}

#[tokio::test]
async fn external_dispatch_gate_allows_builtin_commands_after_returning_to_local() {
    let dir = TestDir::new();
    let path = dir.0.join(PROFILE_FILE);
    let local = RemoteCpaState::from_path(Some(path.clone()));
    assert!(!local.uses_external_dispatch());
    persist_state(&local, remote_profile("http://127.0.0.1:9999/", KEY)).await;
    assert!(local.uses_external_dispatch());
    persist_state(&local, Profile::Local).await;
    assert!(!local.uses_external_dispatch());

    persist_state(&local, remote_profile("http://127.0.0.1:9999/", KEY)).await;
    let remote = RemoteCpaState::from_path(Some(path.clone()));
    assert!(remote.remote_launch && remote.uses_external_dispatch());
    persist_state(&remote, Profile::Local).await;
    assert!(remote.uses_external_dispatch());
    let mut restarted = RemoteCpaState::from_path(Some(path));
    assert!(!restarted.remote_launch && !restarted.uses_external_dispatch() && restarted.take_builtin_start().unwrap());
}

#[tokio::test]
async fn settings_form_sends_only_changed_field_and_checks_readback() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/team/", listener.local_addr().unwrap());
    let dir = TestDir::new();
    let path = dir.0.join(PROFILE_FILE);
    fs::write(&path, serde_json::to_vec(&remote_profile(&endpoint, KEY)).unwrap()).unwrap();
    let state = RemoteCpaState::from_path(Some(path));
    let fixture = tokio::spawn(async move {
        for (method, route, body, status, expected) in [
            ("GET", "config", r#"{"config-version":8}"#, "200 OK", ""),
            ("PUT", "config/observability/usage/redis-usage-queue-retention-seconds", "{}", "200 OK", "3600"),
            ("GET", "config/observability/usage/redis-usage-queue-retention-seconds", "3600", "200 OK", ""),
            ("GET", "config", r#"{"config-version":8,"observability":{"usage":{"redis-usage-queue-retention-seconds":3600}}}"#, "200 OK", ""),
            ("GET", "config", r#"{"config-version":8,"routing":{"strategy":"round-robin"}}"#, "200 OK", ""),
            ("PUT", "config/routing/strategy", "{}", "200 OK", r#""fill-first""#),
            ("GET", "config/routing/strategy", r#""fill-first""#, "200 OK", ""),
            ("GET", "config", r#"{"config-version":8,"routing":{"strategy":"fill-first"}}"#, "200 OK", ""),
            ("GET", "config", r#"{"config-version":8,"routing":{"retry":{"request-retry":2,"max-retry-interval":90}}}"#, "200 OK", ""),
            ("PUT", "config/routing/retry/request-retry", "{}", "412 Precondition Failed", "3"),
        ] {
            let (mut tcp, headers, request) = accept_receive(&listener).await;
            assert_eq!(headers.lines().next().unwrap(), format!("{method} /team/v8/management/{route} HTTP/1.1"));
            assert_eq!(request, expected);
            if method == "PUT" { assert!(headers.contains(&format!("if-match: {ETAG}\r\n"))); }
            send_etag(&mut tcp, status, body).await;
        }
    });
    let mut logging = serde_json::to_value(remote_settings_view(&parse_yaml_doc("config-version: 8").unwrap(), None).unwrap()).unwrap();
    let expected = logging.clone();
    logging["redisUsageQueueRetentionSeconds"] = json!(3600);
    let result = remote_settings_operation(&state, 0, "save_core_logging_settings", json!({"settings": logging, "expected": expected})).await.unwrap();
    assert_eq!(result["redisUsageQueueRetentionSeconds"], 3600);
    let result = remote_settings_operation(&state, 0, "set_core_routing_strategy", json!({"strategy":"fill-first","expected":{"routingStrategy":"round-robin"}})).await.unwrap();
    assert_eq!(result["routingStrategy"], "fill-first");
    let retry = json!({"settings":{"disableCooling":false,"requestRetry":3,"maxRetryCredentials":0,"maxRetryInterval":20,"streamingBootstrapRetries":0},"expected":{"requestRetry":2,"maxRetryInterval":20,"disableCooling":false,"maxRetryCredentials":0,"streamingBootstrapRetries":0}});
    assert!(remote_settings_operation(&state, 0, "save_retry_settings", retry).await.unwrap_err().contains("412"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn field_update_falls_back_only_when_route_is_unsupported() {
    for (result, fallback) in [("405 Method Not Allowed", true), ("401 Unauthorized", false), ("500 Server Error", false)] {
        let (listener, target) = bind_target("").await;
        let fixture = tokio::spawn(async move {
            let (mut tcp, headers, body) = accept_receive(&listener).await;
            assert!(headers.starts_with("PUT /v8/management/config/routing/strategy "));
            assert_eq!(body, r#""fill-first""#);
            send(&mut tcp, result, "", "{}").await;
            if fallback {
                let (mut tcp, headers, _) = accept_receive(&listener).await;
                assert!(headers.starts_with("GET /v8/management/config.yaml "));
                send_etag(&mut tcp, "200 OK", "routing: {strategy: round-robin}\nunknown: {untouched: true}\n").await;
                let (mut tcp, headers, body) = accept_receive(&listener).await;
                assert!(headers.starts_with("PUT /v8/management/config.yaml ") && headers.contains(&format!("if-match: {ETAG}")));
                assert_eq!(serde_norway::from_str::<serde_json::Value>(&body).unwrap(), json!({"routing":{"strategy":"fill-first"},"unknown":{"untouched":true}}));
                send(&mut tcp, "200 OK", "", "{}").await;
            }
            assert!(tokio::time::timeout(Duration::from_millis(100), listener.accept()).await.is_err());
        });
        let saved = write_setting_changes(&target, &header::HeaderValue::from_static(ETAG), &[("routing/strategy".into(), Some(json!("fill-first")))]).await;
        assert_eq!(saved.is_ok(), fallback);
        fixture.await.unwrap();
    }
}

#[tokio::test]
async fn partial_multi_field_save_reports_accepted_and_unattempted_fields() {
    let (listener, target) = bind_target("").await;
    let fixture = tokio::spawn(async move {
        for (field, status) in [("one", "200 OK"), ("two", "412 Precondition Failed")] {
            let (mut tcp, headers, _) = accept_receive(&listener).await;
            assert!(headers.starts_with(&format!("PUT /v8/management/config/{field} ")));
            send_etag(&mut tcp, status, "{}").await;
        }
    });
    let edits = ["one", "two", "three"].map(|k| (k.into(), Some(json!({"field": 1}))));
    let error = write_setting_changes(&target, &header::HeaderValue::from_static(ETAG), &edits).await.unwrap_err();
    assert!(error.contains("Saved: [\"one\"]") && error.contains("rejected: two") && error.contains("not attempted: [\"three\"]"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn disconnect_after_endpoint_write_does_not_retry_on_another_route() {
    let (listener, target) = bind_target("").await;
    let fixture = tokio::spawn(async move {
        let (tcp, headers, port) = accept_receive(&listener).await;
        assert!(headers.starts_with("PUT /v8/management/config/server/port ") && port == "9999");
        drop(tcp);
        assert!(tokio::time::timeout(Duration::from_millis(125), listener.accept()).await.is_err());
    });
    let error = write_setting_changes(&target, &header::HeaderValue::from_static(ETAG), &[("server/port".into(), Some(json!(9999)))]).await.unwrap_err();
    assert!(error.contains("unknown"));
    fixture.await.unwrap();
}

#[tokio::test]
async fn fixed_v8_routes_use_header_auth_prefix_and_conditional_update() {
    let (listener, target) = bind_target("/edge/cpa").await;
    let fixture = tokio::spawn(async move {
        for (method, route, status, body) in [
            ("GET", VERSION_PATH, "200 OK", "8"),
            ("GET", KEYS_PATH, "200 OK", r#"["first-client"]"#),
            ("PUT", KEYS_PATH, "200 OK", r#"{"status":"ok","config-version":8}"#),
            ("PUT", KEYS_PATH, "412 Precondition Failed", r#"{"error":"precondition_failed"}"#),
        ] {
            let (mut tcp, headers, req_body) = accept_receive(&listener).await;
            assert_eq!(headers.lines().next().unwrap(), format!("{method} /edge/cpa/v8/management/{route} HTTP/1.1"));
            assert!(headers.lines().any(|l| l == format!("authorization: Bearer {KEY}")));
            assert_eq!(headers.matches(KEY).count(), 1);
            if method == "PUT" {
                assert!(headers.contains(&format!("if-match: {ETAG}\r\n")) && req_body == r#"["new-client"]"#);
            }
            send_etag(&mut tcp, status, body).await;
        }
    });
    let (keys, etag) = load_keys(&target).await.unwrap();
    assert_eq!(keys, ["first-client"]);
    let new_keys = vec!["new-client".into()];
    save_keys(&target, etag.clone(), &new_keys).await.unwrap();
    assert_eq!(save_keys(&target, etag, &new_keys).await, Err(RemoteError::Conflict));
    fixture.await.unwrap();
}

#[tokio::test]
async fn remote_errors_are_actionable_and_do_not_reflect_response_or_follow_redirects() {
    let (listener, target) = bind_target("").await;
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect = format!("Location: http://{}/should-not-see-key\r\n", other.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        for (status, headers, body) in [
            ("401 Unauthorized", String::new(), KEY),
            ("307 Temporary Redirect", redirect, KEY),
            ("200 OK", format!("ETag: {ETAG}\r\n"), KEY),
        ] {
            let (mut tcp, _, _) = accept_receive(&listener).await;
            send(&mut tcp, status, &headers, body).await;
        }
    });
    for expected in [RemoteError::NotAuthorized, RemoteError::Redirect, RemoteError::InvalidResponse] {
        let actual = check_target(&target).await.unwrap_err();
        assert_eq!(actual, expected);
        assert!(!serde_json::to_string(&actual).unwrap().contains(KEY));
    }
    fixture.await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(50), other.accept()).await.is_err());
    assert_eq!(check_target(&target).await.unwrap_err(), RemoteError::Unreachable);
}

#[test]
fn valid_replacements_require_distinct_nonempty_keys() {
    assert_eq!(normalize_keys(vec![" new-client ".into()]).unwrap(), ["new-client"]);
    for keys in [vec![], vec!["".into()], vec!["a".into(), " a ".into()], vec!["with space".into()]] {
        assert_eq!(normalize_keys(keys), Err(RemoteError::InvalidKeys));
    }
}

#[tokio::test]
#[ignore = "requires a pinned disposable CPA binary via CPA_V8_TEST_CORE"]
async fn pinned_cpa_accepts_reads_and_conditional_updates_only_on_selected_instance() {
    use std::process::{Child, Command, Stdio};
    struct Core(Child);
    impl Drop for Core {
        fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
    }
    let executable = fs::canonicalize(std::env::var_os("CPA_V8_TEST_CORE").expect("CPA_V8_TEST_CORE")).unwrap();
    let dir = TestDir::new();
    let config = dir.0.join("config.yaml");
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    fs::write(&config, format!("config-version: 8\nserver: {{host: 127.0.0.1, port: {port}}}\nmanagement: {{secret-key: {KEY}, disable-control-panel: true, disable-auto-update-panel: true}}\noauth: {{auth-dir: auth}}\n")).unwrap();
    let origin = format!("http://127.0.0.1:{port}");
    let mut core = Core(
        Command::new(executable).args(["--config", config.to_str().unwrap(), "--local-model"])
            .current_dir(&dir.0).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap(),
    );
    let target = Target::new(&origin, KEY).unwrap();
    let (keys, _) = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(core.0.try_wait().unwrap().is_none(), "fixture core exited during startup");
            if let Ok(result) = load_keys(&target).await { break result; }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }).await.expect("v8 fixture did not return supported version and keys");
    assert!(keys.is_empty());
    let profile_path = dir.0.join(PROFILE_FILE);
    fs::write(&profile_path, serde_json::to_vec(&remote_profile(&origin, KEY)).unwrap()).unwrap();
    let ws = RemoteCpaState::from_path(Some(profile_path));
    assert!(ws.management_operation(Some(1), async { Ok(()) }).await.is_err());
    ws.management_operation(Some(0), async {
        let cfg = AGENT_CONFIG.with(Clone::clone);
        let cur = crate::fetch_management_config_yaml(&cfg).await?;
        let mut updated: serde_norway::Value = serde_norway::from_str(&cur).unwrap();
        updated["oauth-model-alias"] = serde_norway::from_str("codex: [{name: sample-model, alias: external-only, fork: true}]").unwrap();
        crate::put_management_alias_config_changes(&cfg, &cur, &serde_norway::to_string(&updated).unwrap()).await?;
        assert!(crate::fetch_management_config_yaml(&cfg).await?.contains("external-only"));
        Ok(())
    }).await.unwrap();
    let op = |rev, name, args| remote_settings_operation(&ws, rev, name, args);
    assert_eq!(op(0, "get_core_config_settings", json!({})).await.unwrap()["port"], port);
    op(0, "save_session_routing_settings", json!({"settings":{"routingSessionAffinity":true,"routingSessionAffinityTtl":"15m"}})).await.unwrap();
    let after = op(0, "get_core_config_settings", json!({})).await.unwrap();
    assert_eq!((&after["routingSessionAffinityTtl"], &after["port"]), (&json!("15m"), &json!(port)));
    assert!(op(1, "get_core_config_settings", json!({})).await.is_err());
    let logging = json!({"debug":false,"commercialMode":false,"loggingToFile":true,"logsMaxTotalSizeMb":10,"errorLogsMaxFiles":3,"usageStatisticsEnabled":true,"redisUsageQueueRetentionSeconds":90});
    assert_eq!(op(0, "save_core_logging_settings", json!({"settings":logging,"expected":after})).await.unwrap()["usageStatisticsEnabled"], true);
    let logs = ws.workspace_request(Method::GET, "/observability/logs", 0).await.unwrap().query(&[("limit", 200)]).send().await.unwrap().error_for_status().unwrap().json::<serde_json::Value>().await.unwrap();
    assert!(logs["lines"].is_array());
    let retry = json!({"disableCooling":true,"requestRetry":4,"maxRetryCredentials":2,"maxRetryInterval":12,"streamingBootstrapRetries":1});
    assert_eq!(op(0, "save_retry_settings", json!({"settings":retry})).await.unwrap()["requestRetry"], 4);
    let tls = json!({"enabled":false,"cert":"server.crt","key":"server.key"});
    assert_eq!(op(0, "save_core_tls_settings", json!({"settings":tls})).await.unwrap(), tls);
    let words = json!({"antigravitySensitiveWords":["fixture-word"],"devinSensitiveWords":[],"antigravitySensitiveWordsReplace":{},"devinSensitiveWordsReplace":{},"antigravitySensitivePatternsReplace":[{"pattern":"^demo","replacement":""},{"pattern":"(?P<tag>a)|(?P<tag>b)","replacement":"$tag"},{"pattern":"\\p{ASCII}","replacement":""}],"devinSensitivePatternsReplace":[]});
    assert_eq!(op(0, "save_core_sensitive_words_settings", json!({"settings":words})).await.unwrap(), words);
    let loaded = op(0, "get_core_sensitive_words_settings", json!({})).await.unwrap();
    assert_eq!(loaded, words);
    let mut cleared = words.clone();
    cleared["antigravitySensitivePatternsReplace"] = json!([]);
    assert_eq!(op(0, "save_core_sensitive_words_settings", json!({"settings":cleared,"expected":loaded})).await.unwrap(), cleared);
    assert_eq!(op(0, "get_core_sensitive_words_settings", json!({})).await.unwrap(), cleared);
    assert_eq!(op(0, "save_network_endpoint_settings", json!({"settings":{"host":"127.0.0.1","port":port,"proxyUrl":"direct","proxyOverride":true}})).await.unwrap()["proxyUrl"], "direct");
    let extended = op(0, "get_extended_core_config", json!({})).await.unwrap();
    let orig = extended.pointer("/observability/logs/request-log");
    assert_eq!(op(0, "save_extended_core_config", json!({"changes":[{"path":["observability","logs","request-log"],"expectedExists":orig.is_some(),"expected":orig,"value":true}]})).await.unwrap()["config"]["observability"]["logs"]["request-log"], true);
    assert_eq!(op(0, "add_core_api_key", json!({"apiKey":"test-client","remark":"A"})).await.unwrap()["apiKeys"][0]["remark"], "A");
    assert!(op(0, "delete_core_api_key", json!({"apiKey":"test-client"})).await.is_err());
    op(0, "add_core_api_key", json!({"apiKey":"retained-client","remark":"B"})).await.unwrap();
    let removed = op(0, "delete_core_api_key", json!({"apiKey":"test-client"})).await.unwrap();
    assert_eq!((removed["apiKeys"].as_array().unwrap().len(), &removed["apiKeys"][0]["remark"]), (1, &json!("B")));
    let route = "/config/routing/strategy";
    assert_eq!(ws.workspace_request(Method::PUT, route, 0).await.unwrap().json("fill-first").send().await.unwrap().status(), StatusCode::OK);
    assert_eq!(ws.workspace_request(Method::GET, route, 0).await.unwrap().send().await.unwrap().json::<String>().await.unwrap(), "fill-first");
    assert!(ws.workspace_request(Method::GET, "/credentials/../config", 0).await.is_err());
    let (_, stale_tag) = load_keys(&target).await.unwrap();
    let updated = vec!["isolated-client".into(), "second-isolated-client".into()];
    save_keys(&target, stale_tag.clone(), &updated).await.unwrap();
    assert_eq!(load_keys(&target).await.unwrap().0, updated);
    assert_eq!(save_keys(&target, stale_tag, &["stale-edit".into()]).await, Err(RemoteError::Conflict));
    assert_eq!(check_target(&Target::new(&origin, "incorrect-test-key").unwrap()).await.unwrap_err(), RemoteError::NotAuthorized);
    assert_eq!(target.send(Method::GET, KEYS_PATH, None).await.unwrap().status(), StatusCode::OK);
    assert!(core.0.try_wait().unwrap().is_none(), "CPA still belongs to the fixture owner");
}

#[test]
fn remote_usage_retention_follows_the_server_default() {
    for (yaml, expected) in [
        ("config-version: 8", 60),
        ("observability: {usage: {redis-usage-queue-retention-seconds: 0}}", 60),
        ("redis-usage-queue-retention-seconds: 600", 600),
        ("observability: {usage: {redis-usage-queue-retention-seconds: 3600}}", 3600),
    ] {
        let view = remote_settings_view(&parse_yaml_doc(yaml).unwrap(), None).unwrap();
        assert_eq!(serde_json::to_value(view).unwrap()["redisUsageQueueRetentionSeconds"], expected);
    }
}
