use super::support::agent_test_home;
use super::*;
use std::process::{Child, Stdio};

const SECRET: &str = "isolated-test-secret";

struct TestCore { child: Option<Child>, directory: PathBuf, config: PathBuf, executable: PathBuf, origin: String, port: u16, client: reqwest::Client }

impl Drop for TestCore {
    fn drop(&mut self) {
        self.stop();
        if std::thread::panicking() { eprintln!("{}", fs::read_to_string(self.directory.join("core.log")).unwrap_or_default()); }
        let temp = std::env::temp_dir();
        #[cfg(target_os = "macos")]
        let temp = fs::canonicalize(&temp).unwrap_or(temp);
        if self.directory.parent() == Some(temp.as_path())
            && self.directory.file_name().unwrap().to_string_lossy().starts_with("cpa-gui-agent-v8-contract-")
        { let _ = fs::remove_dir_all(&self.directory); }
    }
}

impl TestCore {
    fn new(name: &str, timeout_secs: u64) -> Self {
        let executable = fs::canonicalize(env::var_os("CPA_V8_TEST_CORE").expect("set CPA_V8_TEST_CORE")).unwrap();
        let directory = agent_test_home(name);
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        Self {
            child: None, config: directory.join("config.yaml"), directory, executable,
            origin: format!("http://127.0.0.1:{port}"), port,
            client: reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(timeout_secs)).build().unwrap(),
        }
    }

    fn gui(&self, auth_sub: &str, client_key: Option<&str>) -> GuiConfigFile {
        GuiConfigFile {
            host: "127.0.0.1".into(), port: self.port, auth_dir: path_to_string(&self.directory.join(auth_sub)),
            management_secret_key: SECRET.into(),
            api_keys: client_key.into_iter().map(|k| GuiApiKeyEntry { key: k.into(), remark: String::new() }).collect(),
            ..GuiConfigFile::default()
        }
    }

    fn stop(&mut self) { if let Some(mut c) = self.child.take() { let _ = c.kill(); let _ = c.wait(); } }

    async fn start(&mut self) {
        let mut cmd = Command::new(&self.executable);
        cmd.args(["-config"]).arg(&self.config).arg("-local-model").current_dir(&self.directory)
            .stdin(Stdio::null()).stdout(Stdio::from(File::create(self.directory.join("core.log")).unwrap())).stderr(Stdio::null());
        configure_background_command(&mut cmd);
        self.child = Some(cmd.spawn().unwrap());
        for _ in 0..100 {
            assert!(self.child.as_mut().unwrap().try_wait().unwrap().is_none(), "test kernel exited during startup");
            if self.client.get(format!("{}/v8/management/config", self.origin)).bearer_auth(SECRET).send().await.is_ok_and(|r| r.status().is_success()) { return; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("test kernel startup timed out");
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> T {
        self.client.get(format!("{}{path}", self.origin)).bearer_auth(SECRET).send().await.unwrap().error_for_status().unwrap().json().await.unwrap()
    }
    async fn config_view(&self) -> serde_json::Value { self.get_json("/v8/management/config").await }

    async fn validate_save(&self, yaml: &str) -> serde_json::Value {
        let resp = self.client.put(format!("{}/v8/management/config.yaml", self.origin))
            .bearer_auth(SECRET).header("Content-Type", "application/yaml").body(yaml.to_string()).send().await.unwrap();
        let (status, body) = (resp.status(), resp.text().await.unwrap());
        assert!(status.is_success(), "v8 rejected generated settings: {status} {body}");
        self.config_view().await
    }

    async fn wait_for_client_key(&self, key: &str, expected: u16) {
        for _ in 0..100 {
            if self.client.get(format!("{}/v1/models", self.origin)).bearer_auth(key).send().await.unwrap().status().as_u16() == expected { return; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("client key did not reach HTTP {expected}");
    }
}

fn assert_json_paths(view: &serde_json::Value, expected: &[(&str, serde_json::Value)]) {
    for (path, val) in expected { assert_eq!(view.pointer(path).unwrap_or(&serde_json::Value::Null), val, "{path}"); }
}

async fn spawn_usage_upstream() -> (u16, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let body = r#"{"id":"usage-test","object":"chat.completion","model":"usage-probe","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":1,"total_tokens":3}}"#;
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (mut req, mut buf) = (Vec::new(), [0_u8; 4096]);
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0);
                req.extend_from_slice(&buf[..n]);
                if let Some(end) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    let len = String::from_utf8_lossy(&req[..end]).lines().find_map(|l| l.split_once(':').and_then(|(k, v)| k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().unwrap()))).unwrap_or(0);
                    if req.len() >= end + 4 + len { break; }
                }
            }
            stream.write_all(resp.as_bytes()).await.unwrap();
        }
    });
    (port, task)
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v8_rejects_both_revoked_keys_after_legacy_yaml_rotation() {
    let mut core = TestCore::new("v8-contract-legacy-rotation", 3);
    let input = format!(
        "host: 127.0.0.1\nport: {}\nauth-dir: '{}'\nremote-management: {{secret-key: {SECRET}, disable-control-panel: true}}\napi-keys:\n  - old-one\n\n# divider\n  - old-two\n\n# Next section\ndebug: false\n",
        core.port, path_to_string(&core.directory.join("auth"))
    );
    fs::write(&core.config, input).unwrap();
    core.start().await;
    for key in ["old-one", "old-two"] { core.wait_for_client_key(key, 200).await; }
    let current = fs::read_to_string(&core.config).unwrap();
    let rotated = patch_core_api_keys_yaml(&current, &["replacement".into()]).unwrap();
    assert!(rotated.contains("# Next section"));
    write_core_config_if_changed(&core.config, &rotated).unwrap();
    for restart in [false, true] {
        if restart { core.stop(); core.start().await; }
        core.wait_for_client_key("replacement", 200).await;
        for key in ["old-one", "old-two"] { core.wait_for_client_key(key, 401).await; }
    }
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v8_model_write_migrates_legacy_provider_with_version_marker() {
    let mut core = TestCore::new("v8-contract-mixed-models", 3);
    let gui = GuiConfigFile { port: core.port, management_secret_key: SECRET.into(), ..GuiConfigFile::default() };
    fs::write(&core.config, format!("config-version: 8\nserver: {{host: 127.0.0.1, port: {}}}\nmanagement: {{secret-key: {SECRET}, disable-control-panel: true, disable-auto-update-panel: true}}\noauth: {{auth-dir: '{}' }}\napi-keys: [isolated-client-key]\ncodex-api-key:\n  - api-key: upstream-test\n    base-url: http://127.0.0.1:1/v1\n    models: [{{name: model-one}}]\n", core.port, path_to_string(&core.directory.join("auth")))).unwrap();
    core.start().await;
    let current = fetch_management_config_yaml(&gui).await.unwrap();
    let mut updated: serde_norway::Value = serde_norway::from_str(&current).unwrap();
    updated["codex-api-key"][0]["models"].as_sequence_mut().unwrap().push(serde_norway::from_str("{name: model-two}").unwrap());
    put_management_alias_config_changes(&gui, &current, &serde_norway::to_string(&updated).unwrap()).await.unwrap();
    assert_json_paths(&core.config_view().await, &[
        ("/access/api-keys", serde_json::json!(["isolated-client-key"])),
        ("/api-keys/codex/0/models", serde_json::json!([{"name": "model-one"}, {"name": "model-two"}])),
        ("/api-keys/codex/0/keys/0/api-key", serde_json::json!("upstream-test")),
    ]);
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v8_alias_save_preserves_multi_key_groups_and_restores_inheritance_after_failure() {
    let mut core = TestCore::new("v8-contract-groups", 3);
    let gui = core.gui("auth", Some("isolated-client-key"));
    let initial = "config-version: 8\nmanagement: {disable-control-panel: true, disable-auto-update-panel: true}\napi-keys:\n  codex:\n    - name: shared-upstream\n      base-url: http://127.0.0.1:1/v1\n      models: [{name: gpt-test}]\n      keys:\n        - {api-key: test-first, weight: 2, priority: null}\n        - {api-key: test-second, weight: 5, models: null, headers: {}, excluded-models: [], disable-cooling: false}\n        - {api-key: test-third, models: [{name: private-model}]}\n";
    fs::write(&core.config, apply_gui_managed_settings(initial, &gui).unwrap()).unwrap();
    core.start().await;
    core.validate_save(&fs::read_to_string(&core.config).unwrap()).await;
    let original = core.config_view().await;
    let prep = || async {
        let cur = fetch_management_config_yaml(&gui).await.unwrap();
        let src = resolved_thinking_alias_sources(&cur, &[], &super::support::test_agent_models(&["gpt-test"])).unwrap();
        let upd = add_model_alias_to_yaml(&cur, &src[0], "gpt-test-fast", "", false).unwrap();
        (cur, upd)
    };
    let (cur, upd) = prep().await;
    let err = commit_management_alias_config_changes(&gui, &cur, &upd, || Err::<(), _>("local save failed".into())).await.unwrap_err();
    assert!(err.contains("Original configuration was restored"), "{err}");
    assert_eq!(core.config_view().await["api-keys"], original["api-keys"]);
    let (cur, upd) = prep().await;
    put_management_alias_config_changes(&gui, &cur, &upd).await.unwrap();
    let saved = core.config_view().await;
    let group = &saved["api-keys"]["codex"][0];
    assert_eq!((saved["api-keys"]["codex"].as_array().unwrap().len(), group["keys"].as_array().unwrap().len()), (1, 3));
    assert_eq!((&group["name"], &group["models"], &group["keys"][0]["models"][1]["alias"], &group["keys"][1], &group["keys"][2]),
        (&serde_json::json!("shared-upstream"), &original["api-keys"]["codex"][0]["models"], &serde_json::json!("gpt-test-fast"), &original["api-keys"]["codex"][0]["keys"][1], &original["api-keys"]["codex"][0]["keys"][2]));
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v8_accepts_gui_settings_and_reloads_client_keys() {
    let mut core = TestCore::new("v8-contract", 2);
    let mut gui = GuiConfigFile {
        proxy_url: "direct".into(), routing_strategy: "round-robin".into(), routing_session_affinity: true,
        routing_session_affinity_ttl: "2h30m".into(), request_retry: 2, max_retry_credentials: 3, max_retry_interval: 5,
        streaming_bootstrap_retries: 2, disable_cooling: true, debug: true, commercial_mode: true, logging_to_file: true,
        logs_max_total_size_mb: 5, error_logs_max_files: 4, usage_statistics_enabled: true,
        redis_usage_queue_retention_seconds: 90, request_log: true, ..core.gui("auth", Some("client-one"))
    };
    let initial = "config-version: 8\nmanagement: {disable-control-panel: true, disable-auto-update-panel: true}\nrequests: null\nobservability: null\noauth: {providers: {codex: {header-defaults: {user-agent: preserve-test}}}}\napi-keys: {openai-compatibility: [{name: preserved, base-url: 'http://127.0.0.1:1/v1', models: [{name: test-model}], keys: [{api-key: upstream-test}]}]}\n";
    let content = patch_core_sensitive_words_yaml(&apply_gui_managed_settings(initial, &gui).unwrap(), &CoreSensitiveWordsSettings {
        antigravity_sensitive_words: vec!["sample".into()], devin_sensitive_words: vec!["sample-devin".into()], ..Default::default()
    }).unwrap().unwrap();
    fs::write(&core.config, &content).unwrap();
    core.start().await;
    assert_json_paths(&core.validate_save(&content).await, &[
        ("/routing/strategy", serde_json::json!("round-robin")), ("/routing/retry/request-retry", serde_json::json!(2)),
        ("/routing/retry/max-retry-credentials", serde_json::json!(3)), ("/routing/retry/max-retry-interval", serde_json::json!(5)),
        ("/requests/streaming/bootstrap-retries", serde_json::json!(2)), ("/routing/cooldown/disable-cooling", serde_json::json!(true)),
        ("/observability/usage/redis-usage-queue-retention-seconds", serde_json::json!(90)), ("/oauth/providers/devin/sensitive-words/0", serde_json::json!("sample-devin")),
    ]);
    gui.request_retry = 0; gui.max_retry_credentials = 0; gui.max_retry_interval = 0;
    gui.streaming_bootstrap_retries = 0; gui.disable_cooling = false; gui.routing_session_affinity = false;
    gui.routing_session_affinity_ttl.clear(); gui.proxy_url.clear();
    let content = patch_core_retry_yaml(&fs::read_to_string(&core.config).unwrap(), &gui).unwrap().unwrap();
    let content = patch_core_network_endpoint_yaml(&patch_core_session_routing_yaml(&content, &gui).unwrap().unwrap(), &gui).unwrap().unwrap();
    let mut logging = core_config_settings_from_value(&serde_norway::from_str(&content).unwrap()).unwrap();
    logging.debug = false; logging.commercial_mode = false; logging.logging_to_file = false;
    logging.logs_max_total_size_mb = 0; logging.error_logs_max_files = 0; logging.usage_statistics_enabled = false; logging.redis_usage_queue_retention_seconds = 1;
    let content = patch_core_yaml_document(&content, |d| apply_core_logging_settings(d, &logging)).unwrap().unwrap();
    let content = patch_core_sensitive_words_yaml(&content, &CoreSensitiveWordsSettings::default()).unwrap().unwrap();
    let content = patch_core_tls_settings_yaml(&content, &CoreTlsSettings { enabled: false, cert: "test-cert.pem".into(), key: "test-key.pem".into() }).unwrap().unwrap();
    assert_json_paths(&core.validate_save(&content).await, &[
        ("/routing/retry/request-retry", serde_json::json!(0)), ("/routing/session-affinity", serde_json::json!(false)),
        ("/routing/session-affinity-ttl", serde_json::json!("")), ("/routing/cooldown/disable-cooling", serde_json::json!(false)),
        ("/observability/usage/usage-statistics-enabled", serde_json::json!(false)), ("/observability/logs/logging-to-file", serde_json::json!(false)),
        ("/observability/logs/request-log", serde_json::json!(true)), ("/server/tls/cert", serde_json::json!("test-cert.pem")),
        ("/server/tls/enable", serde_json::json!(false)), ("/api-keys/openai-compatibility/0/name", serde_json::json!("preserved")),
        ("/oauth/providers/codex/header-defaults/user-agent", serde_json::json!("preserve-test")), ("/oauth/providers/antigravity/sensitive-words", serde_json::json!([])),
    ]);
    write_core_config_if_changed(&core.config, &patch_core_api_keys_yaml(&fs::read_to_string(&core.config).unwrap(), &["client-two".into()]).unwrap()).unwrap();
    for restart in [false, true] {
        if restart { core.stop(); core.start().await; }
        core.wait_for_client_key("client-two", 200).await;
        core.wait_for_client_key("client-one", 401).await;
    }
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v8_config_document_conditional_raw_yaml_and_readback() {
    use remote_cpa::config_document::{put_yaml, read_yaml, DocumentError};
    let mut core = TestCore::new("v8-contract-config-document", 3);
    fs::create_dir_all(core.directory.join("auth")).unwrap();
    fs::write(&core.config, format!("config-version: 8\nserver: {{host: 127.0.0.1, port: {}}}\nmanagement: {{secret-key: {SECRET}, disable-control-panel: true}}\noauth: {{auth-dir: ./auth}}\nrouting:\n  strategy: round-robin\n", core.port)).unwrap();
    core.start().await;
    let target = remote_cpa::Target::new(&core.origin, SECRET).unwrap();
    let baseline = read_yaml(&target).await.unwrap();
    let etag = baseline.etag.unwrap();
    let draft = baseline.yaml.replace("strategy: round-robin", "strategy: fill-first");
    assert_ne!(draft, baseline.yaml);
    let saved_etag = put_yaml(&target, &etag, draft).await.unwrap().unwrap();
    assert_eq!(put_yaml(&target, &etag, baseline.yaml).await, Err(DocumentError::Conflict));
    let saved = read_yaml(&target).await.unwrap();
    assert_eq!((saved.etag.as_deref(), saved.yaml.as_str()), (saved_etag.to_str().ok(), fs::read_to_string(&core.config).unwrap().as_str()));
    assert!(saved.yaml.contains("strategy: fill-first"));
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v8_reloads_usage_after_repeated_gui_saves_in_both_config_layouts() {
    for initial in [
        "remote-management: {disable-control-panel: true, disable-auto-update-panel: true}\nusage-statistics-enabled: false\n",
        "config-version: 8\nmanagement: {disable-control-panel: true, disable-auto-update-panel: true}\nobservability: {usage: {usage-statistics-enabled: false}}\nusage-statistics-enabled: true\n",
    ] {
        let mut core = TestCore::new("v8-contract-usage", 2);
        let gui = GuiConfigFile { usage_statistics_enabled: false, ..core.gui("existing-credentials", Some("isolated-client-key")) };
        let (upstream_port, upstream_task) = spawn_usage_upstream().await;
        fs::create_dir_all(&gui.auth_dir).unwrap();
        let initial = format!("{initial}openai-compatibility:\n  - name: isolated-usage-test\n    base-url: http://127.0.0.1:{upstream_port}/v1\n    api-key-entries: [{{api-key: isolated-upstream-key}}]\n    models: [{{name: usage-probe, alias: usage-probe}}]\n");
        fs::write(&core.config, apply_gui_managed_settings(&initial, &gui).unwrap()).unwrap();
        core.start().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(core.config_view().await["observability"]["usage"]["usage-statistics-enabled"], false);
        for enabled in [true, false, true] {
            let content = fs::read_to_string(&core.config).unwrap();
            let mut settings = core_config_settings_from_value(&serde_norway::from_str(&content).unwrap()).unwrap();
            assert_eq!(settings.auth_dir, gui.auth_dir);
            settings.usage_statistics_enabled = enabled;
            write_core_config_if_changed(&core.config, &patch_core_yaml_document(&content, |d| apply_core_logging_settings(d, &settings)).unwrap().unwrap()).unwrap();
            tokio::time::sleep(Duration::from_secs(1)).await;
            let settings = core_config_settings_from_value(&serde_norway::from_str(&fs::read_to_string(&core.config).unwrap()).unwrap()).unwrap();
            assert_eq!((settings.auth_dir.as_str(), settings.usage_statistics_enabled), (gui.auth_dir.as_str(), enabled));
            core.client.post(format!("{}/v1/chat/completions", core.origin)).bearer_auth(&gui.api_keys[0].key)
                .json(&serde_json::json!({"model": "usage-probe", "messages": [{"role": "user", "content": "test"}]}))
                .send().await.unwrap().error_for_status().unwrap().bytes().await.unwrap();
            let mut records = Vec::new();
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                records.extend(core.get_json::<Vec<serde_json::Value>>("/v8/management/observability/usage/queue?count=100").await);
                if !records.is_empty() { break; }
            }
            assert_eq!(records.len(), usize::from(enabled), "usage output did not follow the saved setting");
        }
        upstream_task.await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE and CPA_LOCAL_TEST_PLUGIN"]
async fn local_plugin_copy_is_discovered_and_loads_in_real_kernel() {
    let source = fs::canonicalize(env::var_os("CPA_LOCAL_TEST_PLUGIN").expect("set CPA_LOCAL_TEST_PLUGIN")).unwrap();
    let mut core = TestCore::new("v8-contract-local-plugin", 3);
    let gui = GuiConfigFile { plugins_enabled: true, ..core.gui("auth", Some("isolated-client-key")) };
    fs::write(&core.config, merge_core_config_yaml("config-version: 8\nmanagement: {disable-control-panel: true, disable-auto-update-panel: true}\nplugins: {enabled: true, dir: plugins}\n", None, &gui).unwrap()).unwrap();
    core.start().await;
    let before: serde_json::Value = core.get_json("/v8/management/plugins").await;
    let returned = PathBuf::from(before["plugins_dir"].as_str().unwrap());
    let root = if returned.is_absolute() { returned } else { core.directory.join(returned) };
    let os = if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" };
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" };
    let installed = crate::plugins::local_install::copy_plugin(&source, &root.join(os).join(arch), source.extension().unwrap().to_str().unwrap()).unwrap();
    assert_eq!(fs::read(&installed).unwrap(), fs::read(&source).unwrap());
    let after: serde_json::Value = core.get_json("/v8/management/plugins").await;
    let id = after["plugins"].as_array().unwrap().iter().find(|e| Path::new(e["path"].as_str().unwrap_or("")).file_name() == source.file_name())
        .expect("copied plugin must be discovered")["id"].as_str().unwrap().to_string();
    core.client.put(format!("{}/v8/management/config/plugins/configs/{id}/enabled", core.origin)).bearer_auth(SECRET).json(&true).send().await.unwrap().error_for_status().unwrap();
    core.stop();
    core.start().await;
    let loaded: serde_json::Value = core.get_json("/v8/management/plugins").await;
    let entry = loaded["plugins"].as_array().unwrap().iter().find(|e| e["id"] == id).unwrap();
    assert_eq!((&entry["registered"], &entry["effective_enabled"]), (&serde_json::json!(true), &serde_json::json!(true)), "plugin must load & enable: {entry}");
    println!("Verified actual kernel discovery and loading: {id}");
}
