use super::support::*;
use super::*;

#[test]
fn remote_agent_writes_target_origin_and_client_key_not_loopback() {
    let directory = agent_test_home("remote-agent-origin");
    let origin = "https://example.test:9443/team/cpa";
    for (client, suffix) in [
        (AgentClient::ClaudeCode, ""),
        (AgentClient::OpenCode, "/v1"),
        (AgentClient::Codex, "/v1"),
    ] {
        remote_cpa::AGENT_ORIGIN.sync_scope(origin.to_owned(), || {
            apply_agent_configuration_with_oauth(
                client,
                &directory,
                8317,
                "client-only",
                "fixture-model",
                AgentConfigurationOptions {
                    models: &[],
                    codex_catalog: Some(r#"{"models":[{"slug":"fixture-model"}]}"#),
                    oauth_configuration: false,
                    claude_code_model_mappings: None,
                    claude_desktop_model_mappings: None,
                },
            )
            .unwrap();
        });
        let saved = fs::read_to_string(&agent_config_paths(client, &directory)[0]).unwrap();
        assert!(saved.contains(&format!("{origin}{suffix}")));
        assert!(
            saved.contains("client-only")
                || fs::read_to_string(directory.join(".codex/auth.json"))
                    .unwrap()
                    .contains("client-only")
        );
        assert!(!saved.contains("127.0.0.1") && !saved.contains("remote-secret-key"));
    }
    let _ = fs::remove_dir_all(&directory);
}

#[tokio::test]
async fn oauth_plugin_provider_resolves_claude_desktop_mapping_preparation() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let credentials = serde_json::json!({"files": [{"provider": "doubao"}]});
    let plugins = serde_json::json!({"plugins": [{"enabled": true, "supports_oauth": true,
        "oauth_providers": ["doubao", "dola"]}]});
    let models = serde_json::json!({"doubao": {"models": [{"id": "doubao-pro"}, {"id": "doubao"}]}});

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 2048];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let request = String::from_utf8(request).unwrap();
            let path = request.split_whitespace().nth(1).unwrap();
            let payload = match path {
                "/v8/management/credentials" => Some(&credentials),
                "/v8/management/plugins" => Some(&plugins),
                _ => path
                    .strip_prefix("/v8/management/routing/model-definitions/")
                    .and_then(|provider| models.get(provider)),
            }
            .filter(|payload| !payload.is_null());
            let (status, body) = if path == "/v8/management/config.yaml" {
                ("200 OK", "config-version: 8\n".to_string())
            } else if let Some(payload) = payload {
                ("200 OK", payload.to_string())
            } else {
                ("404 Not Found", "{}".to_string())
            };
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len(),
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let config = GuiConfigFile {
        port,
        management_secret_key: "oauth-provider-test-key".to_string(),
        ..GuiConfigFile::default()
    };

    let mut mappings = ClaudeDesktopModelMappings::all("doubao-pro");
    mappings.desktop_models = Some(vec![
        ClaudeDesktopModelMapping {
            model: "doubao-pro".to_string(),
            alias: "claude-sonnet-5-5".to_string(),
            context_1m: true,
        },
        ClaudeDesktopModelMapping {
            model: "doubao".to_string(),
            alias: "claude-haiku-5-5".to_string(),
            context_1m: false,
        },
    ]);
    let available = test_agent_models(&["doubao-pro", "doubao"]);
    let (_, after) = prepare_desktop_core_update(&config, &mut mappings, &available)
        .await
        .unwrap();
    task.abort();
    let document: serde_norway::Value = serde_norway::from_str(&after).unwrap();
    let aliases = document["oauth-model-alias"]["doubao"]
        .as_sequence()
        .unwrap();
    for (model, alias) in [
        ("doubao-pro", "claude-sonnet-5-5"),
        ("doubao", "claude-haiku-5-5"),
    ] {
        assert!(aliases.iter().any(|entry| entry["name"].as_str() == Some(model)
            && entry["alias"].as_str() == Some(alias)
            && entry["fork"].as_bool() == Some(true)));
    }
    assert!(mappings.desktop_models.as_ref().unwrap()[0].context_1m);
    assert!(!mappings.desktop_models.as_ref().unwrap()[1].context_1m);
    assert_eq!(
        resolve_available_agent_model(&available, "doubao-pro").unwrap(),
        "doubao-pro"
    );
}

struct V8TestCore {
    child: Option<Child>,
    directory: PathBuf,
    config: PathBuf,
    executable: PathBuf,
    origin: String,
    client: reqwest::Client,
}

impl Drop for V8TestCore {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if self.directory.parent() == Some(std::env::temp_dir().as_path())
            && self
                .directory
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("cpa-gui-agent-v8-contract-")
        {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

impl V8TestCore {
    async fn start(&mut self) {
        let mut command = Command::new(&self.executable);
        command
            .args(["-config"])
            .arg(&self.config)
            .arg("-local-model")
            .current_dir(&self.directory)
            .stdin(Stdio::null())
            .stdout(Stdio::from(
                File::create(self.directory.join("core.log")).unwrap(),
            ))
            .stderr(Stdio::null());
        configure_background_command(&mut command);
        self.child = Some(command.spawn().unwrap());
        for _ in 0..100 {
            assert!(
                self.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "test kernel exited during startup"
            );
            if self
                .client
                .get(format!("{}/v8/management/config", self.origin))
                .bearer_auth("isolated-test-secret")
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("test kernel startup timed out");
    }

    async fn config_view(&self) -> serde_json::Value {
        self.client
            .get(format!("{}/v8/management/config", self.origin))
            .bearer_auth("isolated-test-secret")
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

#[tokio::test]
#[ignore = "requires an explicitly prepared isolated CPA_DESKTOP_E2E_CONFIG; never use a production config"]
async fn desktop_e2e_prepare_isolated_gateway_profile() {
    let path = PathBuf::from(
        std::env::var_os("CPA_DESKTOP_E2E_CONFIG").expect("set isolated config path"),
    );
    let native: serde_json::Value =
        serde_norway::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let port = native["server"]["port"].as_u64().unwrap() as u16;
    assert_ne!(port, 8317, "Never modify the production kernel");
    assert_eq!(native["server"]["host"], "127.0.0.1");
    let key = native["access"]["api-keys"][0].as_str().unwrap();
    let gui = GuiConfigFile {
        port,
        management_secret_key: "claude-e2e-local-management".into(),
        api_keys: vec![ecpa_core::GuiApiKeyEntry {
            key: key.into(),
            remark: String::new(),
        }],
        ..GuiConfigFile::default()
    };
    let models = fetch_agent_models(port, key).await.unwrap();
    let mappings = ClaudeDesktopModelMappings {
        desktop_models: Some(vec![ClaudeDesktopModelMapping {
            model: "grok-4.7-build-fast".into(),
            alias: "claude-sonnet-5-cc".into(),
            context_1m: true,
        }]),
        ..ClaudeDesktopModelMappings::all("grok-4.7-build-fast")
    };
    let profile = commit_agent_with_core(&gui, Some(mappings), &models, |mappings| {
        build_claude_desktop_profile(
            None,
            &managed_core_loopback_origin(port),
            key,
            "grok-4.7-build-fast",
            &models,
            mappings,
        )
    })
    .await
    .unwrap();
    fs::write(path.parent().unwrap().join("desktop-profile.json"), profile).unwrap();
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v8_claude_desktop_and_code_share_persisted_model_routes() {
    check_claude_model_routes(None).await;
}

#[tokio::test]
#[ignore = "requires CPA_V8_TEST_CORE pointing to a v8 executable"]
async fn v7_claude_routes_survive_v8_migration_and_reapply() {
    for marker in ["", "config-version: 7\n"] {
        check_claude_model_routes(Some(marker)).await;
    }
}

async fn check_claude_model_routes(legacy_marker: Option<&str>) {
    let executable =
        fs::canonicalize(std::env::var_os("CPA_V8_TEST_CORE").expect("set CPA_V8_TEST_CORE"))
            .unwrap();
    let directory = agent_test_home("v8-contract-claude-routes");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut core = V8TestCore {
        child: None,
        config: directory.join("config.yaml"),
        directory,
        executable,
        origin: format!("http://127.0.0.1:{port}"),
        client: reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap(),
    };
    let gui = GuiConfigFile {
        port,
        management_secret_key: "isolated-test-secret".into(),
        auth_dir: path_to_string(&core.directory.join("auth")),
        api_keys: vec![ecpa_core::GuiApiKeyEntry {
            key: "isolated-client-key".into(),
            remark: String::new(),
        }],
        ..GuiConfigFile::default()
    };
    let initial = "config-version: 8\nmanagement: {disable-control-panel: true, disable-auto-update-panel: true}\noauth:\n  providers:\n    antigravity:\n      sensitive-words-replace: {\"first: key\": \"val 1\", \"second key\": \"val 2\"}\n      antigravity-credits: true\napi-keys:\n  codex:\n    - name: test-upstream\n      base-url: http://127.0.0.1:1/v1\n      models: [{name: model-one}]\n      keys: [{api-key: upstream-test, weight: 2}]\n";
    let migrated;
    let initial = if let Some(marker) = legacy_marker {
        let legacy = format!("{marker}codex-api-key:\n  - api-key: upstream-test\n    base-url: http://127.0.0.1:1/v1\n    models: [{{name: model-one, alias: claude-sonnet-custom}}]\noauth-model-alias:\n  codex: [{{name: oauth-original, alias: claude-opus-legacy, fork: true}}]\npayload:\n  override:\n    - models: [{{name: claude-sonnet-custom, protocol: codex}}]\n      params: {{reasoning.effort: high, service_tier: priority}}\n");
        migrated = migrate_legacy_core_config_to_v8("config-version: 8\nserver: {port: 8317}\nmanagement: {disable-control-panel: true, disable-auto-update-panel: true}\n", &legacy).unwrap();
        let document: serde_norway::Value = serde_norway::from_str(&migrated).unwrap();
        assert_eq!(document["config-version"].as_u64(), Some(8));
        assert_eq!(
            document["oauth"]["model-alias"]["codex"][0]["alias"],
            "claude-opus-legacy"
        );
        assert_eq!(
            document["requests"]["payload"]["override"][0]["params"]["service_tier"],
            "priority"
        );
        for key in ["codex-api-key", "oauth-model-alias", "payload"] {
            assert!(
                document.get(key).is_none(),
                "legacy field {key} must be migrated"
            );
        }
        migrated.as_str()
    } else {
        initial
    };
    fs::write(&core.config, apply_gui_managed_settings(initial, &gui).unwrap()).unwrap();
    core.start().await;
    let before = core.config_view().await;
    let desktop = fetch_prepared_agent_models(AgentClient::ClaudeDesktop, &gui)
        .await
        .unwrap();
    let mappings = ClaudeDesktopModelMappings {
        desktop_models: Some(vec![ClaudeDesktopModelMapping {
            model: if legacy_marker.is_some() {
                "claude-sonnet-custom"
            } else {
                "model-one"
            }
            .into(),
            alias: if legacy_marker.is_some() {
                ""
            } else {
                "claude-sonnet-custom"
            }
            .into(),
            context_1m: false,
        }]),
        ..ClaudeDesktopModelMappings::all("model-one")
    };
    let profile = commit_agent_with_core(&gui, Some(mappings), &desktop.models, |mappings| {
        build_claude_desktop_profile(
            None,
            &core.origin,
            "isolated-client-key",
            "model-one",
            &desktop.models,
            mappings,
        )
    })
    .await
    .unwrap();
    let profile: serde_json::Value = serde_json::from_str(&profile).unwrap();
    assert_eq!(profile["inferenceModels"][0]["name"], "claude-sonnet-custom");
    assert_eq!(profile["inferenceGatewayBaseUrl"], core.origin);
    let saved = core.config_view().await;
    if legacy_marker.is_some() {
        assert_eq!(saved["api-keys"], before["api-keys"]);
        assert_eq!(saved["oauth"]["model-alias"], before["oauth"]["model-alias"]);
        assert_eq!(saved["requests"]["payload"], before["requests"]["payload"]);
    }
    assert_eq!(
        saved["api-keys"]["codex"][0]["keys"],
        before["api-keys"]["codex"][0]["keys"]
    );
    assert_eq!(saved["oauth"]["providers"], before["oauth"]["providers"]);
    if legacy_marker.is_none() {
        assert_eq!(
            saved["oauth"]["providers"]["antigravity"]["sensitive-words-replace"]["second key"],
            "val 2"
        );
        assert_eq!(
            saved["oauth"]["providers"]["antigravity"]["antigravity-credits"],
            true
        );
    }
    assert!(saved["api-keys"]["codex"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["name"] == "model-one" && entry["alias"] == "claude-sonnet-custom"));

    for client in [AgentClient::ClaudeDesktop, AgentClient::ClaudeCode] {
        let mut available = None;
        for _ in 0..50 {
            let prepared = fetch_prepared_agent_models(client, &gui).await.unwrap();
            if prepared
                .models
                .iter()
                .any(|model| model.name == "claude-sonnet-custom")
            {
                available = Some(prepared.models);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let models = available.expect("Claude client must see the route published by the core");
        if client == AgentClient::ClaudeCode {
            let settings = build_claude_agent_config(
                None,
                &core.origin,
                "isolated-client-key",
                "claude-sonnet-custom",
                &models,
                None,
            )
            .unwrap();
            let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
            assert_eq!(settings["env"]["ANTHROPIC_MODEL"], "claude-sonnet-custom");
            assert_eq!(settings["env"]["ANTHROPIC_BASE_URL"], core.origin);
        }
    }
}
