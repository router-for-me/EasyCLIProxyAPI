use super::support::*;
use super::*;
use serde_json::{json, Value};

fn gui_cfg(port: u16, secret: &str, api_key: Option<&str>, auth_dir: Option<String>) -> GuiConfigFile {
    GuiConfigFile {
        port,
        management_secret_key: secret.into(),
        auth_dir: auth_dir.unwrap_or_default(),
        api_keys: api_key.into_iter().map(|k| ecpa_core::GuiApiKeyEntry { key: k.into(), remark: String::new() }).collect(),
        ..GuiConfigFile::default()
    }
}

#[test]
fn remote_agent_writes_target_origin_and_client_key_not_loopback() {
    let home = TestHome::new("remote-agent-origin");
    let origin = "https://example.test:9443/team/cpa";
    for (client, suffix) in [(AgentClient::ClaudeCode, ""), (AgentClient::OpenCode, "/v1"), (AgentClient::Codex, "/v1")] {
        remote_cpa::AGENT_ORIGIN.sync_scope(origin.to_owned(), || {
            apply_agent_configuration_with_oauth(
                client, &home, 8317, "client-only", "fixture-model",
                AgentConfigurationOptions {
                    models: &[], codex_catalog: Some(r#"{"models":[{"slug":"fixture-model"}]}"#),
                    oauth_configuration: false, claude_code_model_mappings: None, claude_desktop_model_mappings: None,
                },
            ).unwrap();
        });
        let saved = read_text(&agent_config_paths(client, &home)[0]);
        assert!(saved.contains(&format!("{origin}{suffix}")));
        assert!(saved.contains("client-only") || home.read(".codex/auth.json").contains("client-only"));
        assert!(!saved.contains("127.0.0.1") && !saved.contains("remote-secret-key"));
    }
}

#[tokio::test]
async fn oauth_plugin_provider_resolves_claude_desktop_mapping_preparation() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let credentials = json!({"files": [{"provider": "doubao"}]});
    let plugins = json!({"plugins": [{"enabled": true, "supports_oauth": true, "oauth_providers": ["doubao", "dola"]}]});
    let models = json!({"doubao": {"models": [{"id": "doubao-pro"}, {"id": "doubao"}]}});

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (mut req, mut buf) = (Vec::new(), [0; 2048]);
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).await.unwrap();
                assert!(n > 0);
                req.extend_from_slice(&buf[..n]);
            }
            let req = String::from_utf8(req).unwrap();
            let path = req.split_whitespace().nth(1).unwrap();
            let (status, body) = if path == "/v8/management/config.yaml" {
                ("200 OK", "config-version: 8\n".to_string())
            } else if let Some(payload) = match path {
                "/v8/management/credentials" => Some(&credentials),
                "/v8/management/plugins" => Some(&plugins),
                _ => path.strip_prefix("/v8/management/routing/model-definitions/").and_then(|p| models.get(p)),
            }.filter(|v| !v.is_null()) {
                ("200 OK", payload.to_string())
            } else {
                ("404 Not Found", "{}".to_string())
            };
            let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });

    let config = gui_cfg(port, "oauth-provider-test-key", None, None);
    let mut mappings = ClaudeDesktopModelMappings {
        desktop_models: Some(vec![desktop_mapping("doubao-pro", "claude-sonnet-5-5", true), desktop_mapping("doubao", "claude-haiku-5-5", false)]),
        ..ClaudeDesktopModelMappings::all("doubao-pro")
    };
    let available = test_agent_models(&["doubao-pro", "doubao"]);
    let (_, after) = prepare_desktop_core_update(&config, &mut mappings, &available).await.unwrap();
    task.abort();

    let aliases = yaml_json(&after)["oauth-model-alias"]["doubao"].as_array().unwrap().clone();
    for (model, alias) in [("doubao-pro", "claude-sonnet-5-5"), ("doubao", "claude-haiku-5-5")] {
        assert!(aliases.iter().any(|e| e["name"] == model && e["alias"] == alias && e["fork"] == true));
    }
    let dm = mappings.desktop_models.as_ref().unwrap();
    assert!(dm[0].context_1m && !dm[1].context_1m);
    assert_eq!(resolve_available_agent_model(&available, "doubao-pro").unwrap(), "doubao-pro");
}

struct V8TestCore { child: Option<Child>, home: TestHome, config: PathBuf, executable: PathBuf, origin: String, client: reqwest::Client }

impl Drop for V8TestCore {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() { let _ = child.kill(); let _ = child.wait(); }
    }
}

impl V8TestCore {
    async fn start(&mut self) {
        let mut command = Command::new(&self.executable);
        command.args(["-config"]).arg(&self.config).arg("-local-model")
            .current_dir(self.home.path()).stdin(Stdio::null())
            .stdout(Stdio::from(File::create(self.home.join("core.log")).unwrap())).stderr(Stdio::null());
        configure_background_command(&mut command);
        self.child = Some(command.spawn().unwrap());
        let url = format!("{}/v8/management/config", self.origin);
        for _ in 0..100 {
            assert!(self.child.as_mut().unwrap().try_wait().unwrap().is_none(), "test kernel exited during startup");
            if self.client.get(&url).bearer_auth("isolated-test-secret").send().await.is_ok_and(|r| r.status().is_success()) { return; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("test kernel startup timed out");
    }

    async fn config_view(&self) -> Value {
        self.client.get(format!("{}/v8/management/config", self.origin))
            .bearer_auth("isolated-test-secret").send().await.unwrap()
            .error_for_status().unwrap().json().await.unwrap()
    }
}

#[tokio::test]
#[ignore = "requires an explicitly prepared isolated CPA_DESKTOP_E2E_CONFIG; never use a production config"]
async fn desktop_e2e_prepare_isolated_gateway_profile() {
    let path = PathBuf::from(std::env::var_os("CPA_DESKTOP_E2E_CONFIG").expect("set isolated config path"));
    let native = yaml_json(&read_text(&path));
    let port = native["server"]["port"].as_u64().unwrap() as u16;
    assert_ne!(port, 8317, "Never modify the production kernel");
    assert_eq!(native["server"]["host"], "127.0.0.1");
    let key = native["access"]["api-keys"][0].as_str().unwrap();
    let gui = gui_cfg(port, "claude-e2e-local-management", Some(key), None);
    let models = fetch_agent_models(port, key).await.unwrap();
    let mappings = ClaudeDesktopModelMappings {
        desktop_models: Some(vec![desktop_mapping("grok-4.7-build-fast", "claude-sonnet-5-cc", true)]),
        ..ClaudeDesktopModelMappings::all("grok-4.7-build-fast")
    };
    let profile = commit_agent_with_core(&gui, Some(mappings), &models, |m| {
        build_claude_desktop_profile(None, &managed_core_loopback_origin(port), key, "grok-4.7-build-fast", &models, m)
    }).await.unwrap();
    write_file(path.parent().unwrap().join("desktop-profile.json"), profile);
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v8_claude_desktop_and_code_share_persisted_model_routes() {
    check_claude_model_routes(None).await;
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v7_claude_routes_survive_v8_migration_and_reapply() {
    for marker in ["", "config-version: 7\n"] { check_claude_model_routes(Some(marker)).await; }
}

async fn check_claude_model_routes(legacy_marker: Option<&str>) {
    let executable = fs::canonicalize(std::env::var_os("CPA_V8_TEST_CORE").expect("set CPA_V8_TEST_CORE")).unwrap();
    let home = TestHome::new("v8-contract-claude-routes");
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut core = V8TestCore {
        child: None, config: home.join("config.yaml"), home, executable, origin: format!("http://127.0.0.1:{port}"),
        client: reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().unwrap(),
    };
    let gui = gui_cfg(port, "isolated-test-secret", Some("isolated-client-key"), Some(path_to_string(&core.home.join("auth"))));
    let initial = if let Some(marker) = legacy_marker {
        let legacy = format!("{marker}codex-api-key:\n  - api-key: upstream-test\n    base-url: http://127.0.0.1:1/v1\n    models: [{{name: model-one, alias: claude-sonnet-custom}}]\noauth-model-alias:\n  codex: [{{name: oauth-original, alias: claude-opus-legacy, fork: true}}]\npayload:\n  override:\n    - models: [{{name: claude-sonnet-custom, protocol: codex}}]\n      params: {{reasoning.effort: high, service_tier: priority}}\n");
        let migrated = migrate_legacy_core_config_to_v8("config-version: 8\nserver: {port: 8317}\nmanagement: {disable-control-panel: true, disable-auto-update-panel: true}\n", &legacy).unwrap();
        let doc = yaml_json(&migrated);
        assert_eq!((&doc["config-version"], &doc["oauth"]["model-alias"]["codex"][0]["alias"], &doc["requests"]["payload"]["override"][0]["params"]["service_tier"]), (&json!(8), &json!("claude-opus-legacy"), &json!("priority")));
        for key in ["codex-api-key", "oauth-model-alias", "payload"] {
            assert!(doc.get(key).is_none(), "legacy field {key} must be migrated");
        }
        migrated
    } else {
        "config-version: 8\nmanagement: {disable-control-panel: true, disable-auto-update-panel: true}\noauth:\n  providers:\n    antigravity:\n      sensitive-words-replace: {\"first: key\": \"val 1\", \"second key\": \"val 2\"}\n      antigravity-credits: true\napi-keys:\n  codex:\n    - name: test-upstream\n      base-url: http://127.0.0.1:1/v1\n      models: [{name: model-one}]\n      keys: [{api-key: upstream-test, weight: 2}]\n".into()
    };
    write_file(&core.config, apply_gui_managed_settings(&initial, &gui).unwrap());
    core.start().await;
    let before = core.config_view().await;
    let desktop = fetch_prepared_agent_models(AgentClient::ClaudeDesktop, &gui).await.unwrap();
    let (m, a) = if legacy_marker.is_some() { ("claude-sonnet-custom", "") } else { ("model-one", "claude-sonnet-custom") };
    let mappings = ClaudeDesktopModelMappings { desktop_models: Some(vec![desktop_mapping(m, a, false)]), ..ClaudeDesktopModelMappings::all("model-one") };
    let profile = parse_json(&commit_agent_with_core(&gui, Some(mappings), &desktop.models, |m| {
        build_claude_desktop_profile(None, &core.origin, "isolated-client-key", "model-one", &desktop.models, m)
    }).await.unwrap());
    assert_eq!((&profile["inferenceModels"][0]["name"], &profile["inferenceGatewayBaseUrl"]), (&json!("claude-sonnet-custom"), &json!(core.origin)));

    let saved = core.config_view().await;
    if legacy_marker.is_some() {
        assert_eq!((&saved["api-keys"], &saved["oauth"]["model-alias"], &saved["requests"]["payload"]), (&before["api-keys"], &before["oauth"]["model-alias"], &before["requests"]["payload"]));
    } else {
        assert_eq!((&saved["oauth"]["providers"]["antigravity"]["sensitive-words-replace"]["second key"], &saved["oauth"]["providers"]["antigravity"]["antigravity-credits"]), (&json!("val 2"), &json!(true)));
    }
    assert_eq!((&saved["api-keys"]["codex"][0]["keys"], &saved["oauth"]["providers"]), (&before["api-keys"]["codex"][0]["keys"], &before["oauth"]["providers"]));
    assert!(saved["api-keys"]["codex"][0]["models"].as_array().unwrap().iter().any(|e| e["name"] == "model-one" && e["alias"] == "claude-sonnet-custom"));

    for client in [AgentClient::ClaudeDesktop, AgentClient::ClaudeCode] {
        let mut available = None;
        for _ in 0..50 {
            let prepared = fetch_prepared_agent_models(client, &gui).await.unwrap();
            if prepared.models.iter().any(|model| model.name == "claude-sonnet-custom") { available = Some(prepared.models); break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let models = available.expect("Claude client must see the route published by the core");
        if client == AgentClient::ClaudeCode {
            let settings = parse_json(&build_claude_agent_config(None, &core.origin, "isolated-client-key", "claude-sonnet-custom", &models, None).unwrap());
            assert_eq!((&settings["env"]["ANTHROPIC_MODEL"], &settings["env"]["ANTHROPIC_BASE_URL"]), (&json!("claude-sonnet-custom"), &json!(core.origin)));
        }
    }
}
