use super::support::*;
use super::*;
use serde_json::json;

const URL: &str = "http://127.0.0.1:8317";
const URL_V1: &str = "http://127.0.0.1:8317/v1";

fn apply_codex(home: &Path, api_key: &str, default_model: &str, models: &[&str]) -> String {
    let catalog = test_codex_models(models);
    apply_agent_configuration(
        AgentClient::Codex, home, 8317, api_key, default_model, &test_agent_models(models), Some(&catalog),
    ).unwrap();
    catalog
}

fn sync_codex(home: &Path, models: &[&str]) -> (bool, String) {
    let catalog = test_codex_models(models);
    let changed = sync_codex_model_catalog_if_configured(
        home, 8317, DEFAULT_API_KEY, &test_agent_models(models), &catalog,
    ).unwrap();
    (changed, catalog)
}

#[test]
fn pi_provider_config_and_settings_preserve_user_fields_and_sync_cpa_defaults() {
    let cfg = parse_json(
        &build_pi_provider_config(
            Some(r#"{"fast":true,"providerId":"custom","nested":{"keep":1}}"#),
            "http://127.0.0.1:9527", "agent-key",
        ).unwrap(),
    );
    assert_eq!(cfg["baseUrl"], "http://127.0.0.1:9527");
    assert_eq!(cfg["apiKey"], "agent-key");
    assert_eq!(cfg["fast"], true);
    assert_eq!(cfg["providerId"], "custom");
    assert_eq!(cfg["nested"]["keep"], 1);

    let settings = parse_json(
        &build_pi_provider_settings(
            r#"{"theme":"dark","packages":["npm:@router-for-me/pi-cliproxyapi-provider"],"defaultProvider":"other","defaultModel":"old-model"}"#,
            "new-model",
        ).unwrap(),
    );
    assert_eq!(settings["theme"], "dark");
    assert_eq!(settings["packages"][0], PI_CLIPROXYAPI_PACKAGE);
    assert_eq!(settings["defaultProvider"], PI_CLIPROXYAPI_PROVIDER_ID);
    assert_eq!(settings["defaultModel"], "new-model");
}

#[test]
fn repairing_pi_provider_updates_credentials_clears_cache_and_aborts_on_cache_error() {
    let home = TestHome::new("repair-pi-provider");
    let settings_path = pi_provider_settings_path(&home);
    write_file(
        &settings_path,
        format!(r#"{{"packages":["{PI_CLIPROXYAPI_PACKAGE}"],"defaultProvider":"other","defaultModel":"old-model"}}"#),
    );
    let result = repair_pi_provider_inner(&home, 9527, "agent-key", "new-model").unwrap();
    let (provider, settings) = (read_json(pi_provider_config_path(&home)), read_json(&settings_path));
    assert_eq!(result.model.as_deref(), Some("new-model"));
    assert_eq!(provider["baseUrl"], "http://127.0.0.1:9527");
    assert_eq!(provider["apiKey"], "agent-key");
    assert_eq!(settings["defaultProvider"], PI_CLIPROXYAPI_PROVIDER_ID);
    assert_eq!(settings["defaultModel"], "new-model");

    let cache_home = TestHome::new("repair-pi-provider-cache");
    write_file(pi_provider_settings_path(&cache_home), format!(r#"{{"packages":["{PI_CLIPROXYAPI_PACKAGE}"]}}"#));
    let cache_path = pi_provider_models_cache_path(&cache_home);
    write_file(&cache_path, r#"{"models":[{"id":"removed","stale":true}]}"#);
    repair_pi_provider_inner(&cache_home, 9527, "agent-key", "new-model").unwrap();
    assert!(!cache_path.exists());

    let err_home = TestHome::new("repair-pi-provider-cache-failure");
    let err_settings = format!(r#"{{"packages":["{PI_CLIPROXYAPI_PACKAGE}"]}}"#);
    let err_settings_path = pi_provider_settings_path(&err_home);
    write_file(&err_settings_path, &err_settings);
    fs::create_dir_all(pi_provider_models_cache_path(&err_home)).unwrap();
    assert!(repair_pi_provider_inner(&err_home, 9527, "agent-key", "new-model").is_err());
    assert!(!pi_provider_config_path(&err_home).exists());
    assert_eq!(read_text(&err_settings_path), err_settings);
}

#[tokio::test]
async fn pi_models_use_pi_client_catalog_and_skip_hidden_entries() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (mut request, mut buf) = (Vec::new(), [0; 2048]);
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
            let read = socket.read(&mut buf).unwrap();
            assert!(read > 0);
            request.extend_from_slice(&buf[..read]);
        }
        let req = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(req.starts_with("get /v1/models?client_version=pi http/1.1\r\n"));
        assert!(req.contains("authorization: bearer pi-key\r\n"));
        let body = r#"{"models":[{"slug":"visible","display_name":"Visible Model","context_window":272000,"input_modalities":["text","image"]},{"slug":"hidden-image","visibility":"hide"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
    });
    let models = fetch_pi_agent_models(port, "pi-key").await.unwrap();
    server.join().unwrap();
    assert_eq!(
        models,
        vec![model_opt("visible").ctx(Some(272000)).alias("Visible Model", false).modalities(&["text", "image"])]
    );
}

#[test]
fn pi_provider_version_update_and_package_source_helpers() {
    let home = TestHome::new("pi-provider-version");
    write_file(pi_provider_package_json_path(&home), r#"{"version":"1.4.10"}"#);
    assert_eq!(read_pi_provider_version(&home).unwrap().as_deref(), Some("1.4.10"));
    assert_eq!(parse_pi_provider_latest_version(&json!({ "version": "1.5.0" })).unwrap(), "1.5.0");
    assert!(parse_pi_provider_latest_version(&json!({})).is_err());
    for (current, latest, expected) in [("1.4.12", "1.5.0", true), ("1.4.12", "1.4.12", false), ("1.4.12", "1.4.11", false)] {
        assert_eq!(pi_provider_update_available(current, latest).unwrap(), expected);
    }
    for (source, expected) in [
        (PI_CLIPROXYAPI_PACKAGE, true),
        ("npm:@router-for-me/pi-cliproxyapi-provider@1.4.10", true),
        ("npm:@router-for-me/other-provider", false),
    ] {
        assert_eq!(pi_package_source_matches(source), expected, "{source}");
    }
    assert!(pi_settings_contains_provider(&json!({ "packages": [{"source": PI_CLIPROXYAPI_PACKAGE}] })));
}

#[test]
fn pi_provider_detects_and_clears_conflicting_auth_json_and_supports_remote_origin() {
    let home = TestHome::new("pi-auth-conflict");
    write_file(
        pi_provider_settings_path(&home),
        format!(r#"{{"packages":["{PI_CLIPROXYAPI_PACKAGE}"],"defaultProvider":"{PI_CLIPROXYAPI_PROVIDER_ID}","defaultModel":"gpt-local"}}"#),
    );
    write_file(
        pi_provider_config_path(&home),
        r#"{"baseUrl":"http://127.0.0.1:8317/","apiKey":"sk-local","providerId":"cliproxyapi"}"#,
    );
    let auth_path = pi_provider_auth_path(&home);
    write_file(
        &auth_path,
        r#"{"cliproxyapi":{"type":"oauth","access":"old-key","refresh":"{\"baseUrl\":\"https://old.example\"}","expires":9999999999999},"openai":{"type":"api_key","key":"keep-me"}}"#,
    );

    // Conflicting auth.json must mark Pi as needing update.
    let status = inspect_pi_provider_status_with_executable(&home, 8317, "sk-local", None);
    assert!(!status.configured);
    assert_eq!(status.connection_state, "needs-update");

    // Repair clears only the conflicting cliproxyapi entry while preserving other providers.
    let repaired = repair_pi_provider_inner(&home, 8317, "sk-local", "gpt-local").unwrap();
    assert_eq!(repaired.outcome, "updated");
    let auth_after = read_json(&auth_path);
    assert!(auth_after.get("cliproxyapi").is_none());
    assert_eq!(auth_after["openai"]["key"], "keep-me");
    let status_after = inspect_pi_provider_status_with_executable(&home, 8317, "sk-local", None);
    assert!(status_after.configured);
    assert_eq!(status_after.connection_state, "configured");

    // Remote CPA origin is written and recognized via AGENT_ORIGIN scope.
    let remote_home = TestHome::new("pi-remote-origin");
    write_file(
        pi_provider_settings_path(&remote_home),
        format!(r#"{{"packages":["{PI_CLIPROXYAPI_PACKAGE}"]}}"#),
    );
    ecpa_core::remote_cpa::AGENT_ORIGIN.sync_scope("https://cpa.example.test".into(), || {
        repair_pi_provider_inner(&remote_home, 443, "remote-key", "gpt-remote").unwrap();
        let cfg = read_json(pi_provider_config_path(&remote_home));
        assert_eq!(cfg["baseUrl"], "https://cpa.example.test");
        assert_eq!(cfg["apiKey"], "remote-key");
        let st = inspect_pi_provider_status_with_executable(&remote_home, 443, "remote-key", None);
        assert!(st.configured);
        assert_eq!(st.current_api_key.as_deref(), Some("remote-key"));
    });
}

#[cfg(unix)]
#[test]
fn pi_package_commands_forward_custom_agent_dir_and_preserve_error_details() {
    use std::os::unix::fs::PermissionsExt;

    let home = TestHome::new("pi-custom-dir-install");
    let custom_dir = home.join("custom-pi-agent");
    fs::create_dir_all(&custom_dir).unwrap();
    let fake_pi = home.join("bin/pi");
    write_file(
        &fake_pi,
        r#"#!/bin/sh
if [ "$1" = "install" ]; then
  mkdir -p "$PI_CODING_AGENT_DIR"
  printf '{"packages":["npm:@router-for-me/pi-cliproxyapi-provider"]}\n' > "$PI_CODING_AGENT_DIR/settings.json"
  exit 0
fi
if [ "$1" = "remove" ]; then
  echo "simulated remove failure" >&2
  exit 1
fi
exit 0
"#,
    );
    fs::set_permissions(&fake_pi, fs::Permissions::from_mode(0o755)).unwrap();

    let dirs = std::collections::HashMap::from([(PI_AGENT_ID.to_string(), path_to_string(&custom_dir))]);
    AGENT_CONFIG_DIRECTORIES.sync_scope(dirs, || {
        install_pi_provider_inner(&home, &fake_pi, 8317, "sk-custom", "gpt-custom", "").unwrap();
        assert_eq!(read_json(custom_dir.join("cliproxyapi.json"))["apiKey"], "sk-custom");
        assert_eq!(read_json(custom_dir.join("settings.json"))["defaultModel"], "gpt-custom");
        assert!(!home.join(".pi/agent/settings.json").exists());

        let err = uninstall_pi_provider_inner(&home, &fake_pi).unwrap_err();
        assert!(err.contains("simulated remove failure"), "unexpected error: {err}");
    });
}

#[test]
fn agent_status_cache_and_api_key_selection() {
    let cache = AgentConfigStatusCache::default();
    cache.replace(8317, "agent-key", Vec::new()).unwrap();
    assert!(cache.get(8317, "agent-key").unwrap().is_some_and(|s| s.is_empty()));
    for (port, key) in [(8318, "agent-key"), (8317, "different-key")] {
        assert!(cache.get(port, key).unwrap().is_none());
    }
    cache.clear().unwrap();
    assert!(cache.get(8317, "agent-key").unwrap().is_none());

    let entry = |key: &str, remark: &str| GuiApiKeyEntry { key: key.into(), remark: remark.into() };
    let mut config = GuiConfigFile { api_keys: vec![entry("custom-agent-key", "")], ..GuiConfigFile::default() };
    assert_eq!(effective_agent_api_key(&config), "custom-agent-key");
    config.api_keys.clear();
    assert_eq!(effective_agent_api_key(&config), DEFAULT_API_KEY);

    config.api_keys = vec![entry("primary-key", "Primary"), entry("secondary-key", "Secondary")];
    for (requested, expected) in [
        (Some("secondary-key"), "secondary-key"), (Some("  primary-key  "), "primary-key"),
        (Some("unknown-key"), "primary-key"), (None, "primary-key"), (Some(""), "primary-key"),
    ] {
        assert_eq!(resolve_agent_api_key(&config, requested), expected);
    }
}

#[test]
fn codex_oauth_requires_auth_json_with_tokens() {
    let home = TestHome::new("codex-oauth-login");
    let auth_path = home.join("auth.json");
    let err = Err(CODEX_OAUTH_LOGIN_REQUIRED_ERROR.to_string());
    assert_eq!(validate_codex_oauth_login_at(&auth_path), err);
    for invalid in ["{ invalid json", r#"{"OPENAI_API_KEY":"sk-api-key"}"#] {
        write_file(&auth_path, invalid);
        assert_eq!(validate_codex_oauth_login_at(&auth_path), err);
    }
    write_file(&auth_path, r#"{"tokens":{"access_token":"oauth-access-token"}}"#);
    assert!(validate_codex_oauth_login_at(&auth_path).is_ok());
}

#[test]
fn session_merge_preserves_runtime_fields_for_other_agent_formats() {
    let models = test_agent_models(&["gpt-test"]);

    let claude_orig = r#"{"env":{"KEEP_ENV":"original","CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY":"0","CLAUDE_CODE_AUTO_MODE_SERVER":"1"},"keep":"claude"}"#;
    let mut claude_cur = parse_json(&build_claude_agent_config(Some(claude_orig), URL, DEFAULT_API_KEY, "gpt-test", &models, None).unwrap());
    claude_cur["runtimeAdded"] = json!(true);
    claude_cur["env"]["RUNTIME_ENV"] = json!("keep");
    claude_cur["env"]["ANTHROPIC_BASE_URL"] = json!("https://agent-overwrite.invalid");
    let claude = parse_json(&build_restored_claude_code_config(&claude_cur.to_string(), Some(claude_orig)).unwrap().unwrap());
    assert_eq!(claude["runtimeAdded"], true);
    assert_eq!(claude["env"]["RUNTIME_ENV"], "keep");
    assert_eq!(claude["env"]["KEEP_ENV"], "original");
    assert_eq!(claude["env"][CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV], "0");
    assert_eq!(claude["env"][CLAUDE_CODE_AUTO_MODE_SERVER_ENV], "1");
    assert!(claude["env"].get("ANTHROPIC_BASE_URL").is_none() && claude.get("model").is_none());

    let desktop_orig = r#"{"keep":"desktop-profile"}"#;
    let mut desktop_cur = parse_json(&build_claude_desktop_profile(Some(desktop_orig), URL, DEFAULT_API_KEY, "gpt-test", &[], None).unwrap());
    desktop_cur["runtimeAdded"] = json!({"keep": true});
    desktop_cur["inferenceGatewayBaseUrl"] = json!("https://agent-overwrite.invalid");
    let desktop = parse_json(&build_restored_claude_desktop_config(2, &desktop_cur.to_string(), Some(desktop_orig)).unwrap().unwrap());
    assert_eq!(desktop["keep"], "desktop-profile");
    assert_eq!(desktop["runtimeAdded"]["keep"], true);
    assert!(desktop.get("inferenceGatewayBaseUrl").is_none() && desktop.get("inferenceGatewayApiKey").is_none());

    let openclaw_orig = r#"{"models":{"providers":{"other":{"keep":true}}},"agents":{"defaults":{"model":{"primary":"other/original","fallback":"other/fallback"},"models":{"other/original":{}}}},"keep":"openclaw"}"#;
    let mut openclaw_cur: serde_json::Value = json5::from_str(
        &build_openclaw_agent_config(Some(openclaw_orig), URL_V1, DEFAULT_API_KEY, "gpt-test", &models).unwrap(),
    ).unwrap();
    openclaw_cur["runtimeAdded"] = json!(true);
    openclaw_cur["models"]["providers"][MANAGED_AGENT_PROVIDER_ID]["customAfterApply"] = json!("keep");
    openclaw_cur["models"]["providers"][MANAGED_AGENT_PROVIDER_ID]["baseUrl"] = json!("https://agent-overwrite.invalid");
    openclaw_cur["agents"]["defaults"]["models"]["other/runtime"] = json!({"keep": true});
    let openclaw: serde_json::Value = json5::from_str(
        &build_restored_openclaw_config(&openclaw_cur.to_string(), Some(openclaw_orig)).unwrap().unwrap(),
    ).unwrap();
    assert_eq!(openclaw["runtimeAdded"], true);
    assert_eq!(openclaw["models"]["providers"][MANAGED_AGENT_PROVIDER_ID]["customAfterApply"], "keep");
    assert!(openclaw["models"]["providers"][MANAGED_AGENT_PROVIDER_ID].get("baseUrl").is_none());
    assert_eq!(openclaw["agents"]["defaults"]["model"]["primary"], "other/original");
    assert!(openclaw["agents"]["defaults"]["models"].get("cpa-gui/gpt-test").is_none());
    assert_eq!(openclaw["agents"]["defaults"]["models"]["other/runtime"]["keep"], true);
    let generated_openclaw = build_openclaw_agent_config(None, URL_V1, DEFAULT_API_KEY, "gpt-test", &models).unwrap();
    assert!(build_restored_openclaw_config(&generated_openclaw, None).unwrap().is_none());

    let hermes_orig = "keep: hermes\ncustom_providers:\n  - name: other\n    keep: true\nmodel:\n  default: original-model\n  provider: other\n  keep: model\n";
    let mut hermes_cur: serde_norway::Value = serde_norway::from_str(
        &build_hermes_agent_config(Some(hermes_orig), URL_V1, DEFAULT_API_KEY, "gpt-test", &models).unwrap(),
    ).unwrap();
    let root = hermes_cur.as_mapping_mut().unwrap();
    root.insert(yaml_key("runtimeAdded"), serde_norway::Value::Bool(true));
    let managed = root.get_mut(yaml_key("custom_providers")).and_then(serde_norway::Value::as_sequence_mut).unwrap()
        .iter_mut()
        .find(|p| p.get("name").and_then(serde_norway::Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID))
        .and_then(serde_norway::Value::as_mapping_mut).unwrap();
    managed.insert(yaml_key("custom_after_apply"), serde_norway::Value::String("keep".into()));
    managed.insert(yaml_key("base_url"), serde_norway::Value::String("https://agent-overwrite.invalid".into()));
    let hermes = yaml_json(&build_restored_hermes_config(&serde_norway::to_string(&hermes_cur).unwrap(), Some(hermes_orig)).unwrap().unwrap());
    assert_eq!(hermes["runtimeAdded"], true);
    assert_eq!(hermes["model"]["default"], "original-model");
    assert_eq!(hermes["model"]["provider"], "other");
    let restored_managed = hermes["custom_providers"].as_array().unwrap().iter().find(|p| p["name"] == MANAGED_AGENT_PROVIDER_ID).unwrap();
    assert_eq!(restored_managed["custom_after_apply"], "keep");
    assert!(restored_managed.get("base_url").is_none());
}

#[test]
fn codex_session_commit_and_restore_without_state_file() {
    let home = TestHome::new("codex-session-without-state-file");
    let config_path = home.write(".codex/config.toml", "approval_policy = \"never\"\n");
    let catalog_path = codex_model_catalog_path(&home);
    let state_path = agent_state_path(std::slice::from_ref(&config_path)).unwrap();
    let backup = create_backup("codex", &home).unwrap();
    commit_agent_configuration(
        AgentClient::Codex, &home, "gpt-test",
        &[
            AgentFileUpdate { path: config_path.clone(), after: "approval_policy = \"never\"\nmodel = \"gpt-test\"\n".into() },
            AgentFileUpdate { path: catalog_path.clone(), after: "{\"models\":[]}".into() },
        ],
        "applied", None,
    ).unwrap();
    assert!(!state_path.exists());
    assert_eq!(test_backup_count(AgentClient::Codex, &home), 1);
    assert!(read_text(&config_path).contains("gpt-test"));
    test_restore_backup(AgentClient::Codex, &home, &backup.id);
    assert!(read_text(&config_path).contains("approval_policy"));
    assert!(!catalog_path.exists() && !state_path.exists());
}

#[test]
fn codex_catalog_sync_removes_stale_models_and_replaces_missing_default() {
    let home = TestHome::new("codex-runtime-catalog-sync");
    let backup = create_backup("codex", &home).unwrap();
    apply_codex(&home, DEFAULT_API_KEY, "gpt-active", &["gpt-active", "gpt-stale"]);
    assert!(sync_codex(&home, &["gpt-active"]).0);
    let catalog_path = codex_model_catalog_path(&home);
    let written = read_text(&catalog_path);
    assert!(written.contains("gpt-active") && !written.contains("gpt-stale"));
    test_restore_backup(AgentClient::Codex, &home, &backup.id);
    assert!(!catalog_path.exists());

    let home2 = TestHome::new("codex-runtime-catalog-default-missing");
    let original = "# Keep my settings\nmodel = \"personal-model\"\napproval_policy = \"on-request\"\n";
    let config_path = home2.write(".codex/config.toml", original);
    let backup2 = create_backup("codex", &home2).unwrap();
    apply_codex(&home2, DEFAULT_API_KEY, "gpt-stale", &["gpt-stale"]);
    let (changed, current_catalog) = sync_codex(&home2, &["gpt-active"]);
    assert!(changed);
    assert_eq!(read_text(codex_model_catalog_path(&home2)), current_catalog);
    let updated = read_text(&config_path);
    let doc = parse_toml(&updated);
    assert_eq!(doc["model"].as_str(), Some("gpt-active"));
    assert_eq!(doc["approval_policy"].as_str(), Some("on-request"));
    assert!(updated.contains("# Keep my settings"));
    assert_eq!(test_backup_count(AgentClient::Codex, &home2), 1);
    assert!(!sync_codex(&home2, &["gpt-active"]).0);
    test_restore_backup(AgentClient::Codex, &home2, &backup2.id);
    assert_eq!(read_text(&config_path), original);
}

#[test]
fn codex_catalog_sync_clears_empty_list_and_recovers_when_models_return() {
    let home = TestHome::new("codex-runtime-catalog-empty-and-recovery");
    let (config_path, catalog_path, auth_path) = (
        home.join(".codex/config.toml"), codex_model_catalog_path(&home), home.join(".codex/auth.json"),
    );
    let backup = create_backup("codex", &home).unwrap();
    apply_codex(&home, DEFAULT_API_KEY, "gpt-stale", &["gpt-stale"]);
    let original_auth = fs::read(&auth_path).unwrap();
    let empty = prepare_codex_agent_models(&[]).unwrap();
    let empty_catalog = empty.codex_catalog.as_deref().unwrap();

    assert!(sync_codex_model_catalog_if_configured(&home, 8317, DEFAULT_API_KEY, &empty.models, empty_catalog).unwrap());
    let doc = read_toml(&config_path);
    assert!(doc.get("model").is_none());
    assert_eq!(doc["model_provider"].as_str(), Some(MANAGED_AGENT_PROVIDER_ID));
    assert_eq!(read_text(&catalog_path), empty_catalog);
    assert_eq!(fs::read(&auth_path).unwrap(), original_auth);
    assert!(!sync_codex_model_catalog_if_configured(&home, 8317, DEFAULT_API_KEY, &empty.models, empty_catalog).unwrap());

    let (changed, returned_catalog) = sync_codex(&home, &["gpt-returned", "gpt-second"]);
    assert!(changed);
    assert_eq!(read_toml(&config_path)["model"].as_str(), Some("gpt-returned"));
    assert_eq!(read_text(&catalog_path), returned_catalog);
    assert_eq!(fs::read(&auth_path).unwrap(), original_auth);
    test_restore_backup(AgentClient::Codex, &home, &backup.id);
    assert!(!config_path.exists() && !catalog_path.exists());
}

#[test]
fn codex_catalog_sync_after_restart_preserves_manual_backups_and_config() {
    let home = TestHome::new("codex-runtime-catalog-after-restart");
    let catalog_path = codex_model_catalog_path(&home);
    let original_catalog = apply_codex(&home, DEFAULT_API_KEY, "gpt-stale", &["gpt-stale"]);
    let backup = create_backup("codex", &home).unwrap();
    let (changed, current_catalog) = sync_codex(&home, &["gpt-active"]);
    assert!(changed);
    assert_eq!(read_text(&catalog_path), current_catalog);
    assert_eq!(test_backup_count(AgentClient::Codex, &home), 1);
    test_restore_backup(AgentClient::Codex, &home, &backup.id);
    assert_eq!(read_text(&catalog_path), original_catalog);

    let home2 = TestHome::new("codex-runtime-catalog-only-after-restart");
    let (cfg2, cat2) = (home2.join(".codex/config.toml"), codex_model_catalog_path(&home2));
    let orig_cat2 = apply_codex(&home2, DEFAULT_API_KEY, "gpt-active", &["gpt-active", "gpt-stale"]);
    let orig_cfg2 = fs::read(&cfg2).unwrap();
    let backup2 = create_backup("codex", &home2).unwrap();
    assert!(sync_codex(&home2, &["gpt-active"]).0);
    assert_eq!(fs::read(&cfg2).unwrap(), orig_cfg2);
    test_restore_backup(AgentClient::Codex, &home2, &backup2.id);
    assert_eq!(fs::read(&cfg2).unwrap(), orig_cfg2);
    assert_eq!(read_text(&cat2), orig_cat2);
}

#[test]
fn codex_catalog_sync_guards_unmanaged_and_invalid_snapshots() {
    let home = TestHome::new("codex-runtime-catalog-unmanaged");
    let orig_cfg = "model_provider = \"personal\"\nmodel = \"personal-model\"\n";
    let orig_cat = test_codex_models(&["personal-model"]);
    let cfg_path = home.write(".codex/config.toml", orig_cfg);
    let cat_path = codex_model_catalog_path(&home);
    write_file(&cat_path, &orig_cat);
    assert!(!sync_codex_model_catalog_if_configured(&home, 8317, DEFAULT_API_KEY, &[], "{\"models\":[]}").unwrap());
    assert_eq!(read_text(&cfg_path), orig_cfg);
    assert_eq!(read_text(&cat_path), orig_cat);

    let inv_home = TestHome::new("codex-runtime-catalog-invalid-snapshot");
    let (inv_cfg, inv_cat) = (inv_home.join(".codex/config.toml"), codex_model_catalog_path(&inv_home));
    let backup = create_backup("codex", &inv_home).unwrap();
    apply_codex(&inv_home, DEFAULT_API_KEY, "gpt-stale", &["gpt-stale"]);
    let (cfg_before, cat_before) = (fs::read(&inv_cfg).unwrap(), fs::read(&inv_cat).unwrap());
    for invalid in ["not json", "{}", "{\"models\":null}", "{\"models\":[{\"slug\":\"gpt-stale\"}]}"] {
        assert!(sync_codex_model_catalog_if_configured(&inv_home, 8317, DEFAULT_API_KEY, &[], invalid).is_err());
    }
    assert!(sync_codex_model_catalog_if_configured(&inv_home, 8317, DEFAULT_API_KEY, &test_agent_models(&["gpt-active"]), "{\"models\":[]}").is_err());
    assert_eq!(fs::read(&inv_cfg).unwrap(), cfg_before);
    assert_eq!(fs::read(&inv_cat).unwrap(), cat_before);
    test_restore_backup(AgentClient::Codex, &inv_home, &backup.id);
}

#[test]
fn direct_agent_apply_preserves_unrelated_fields_and_default_reset_removes_them() {
    let home = TestHome::new("direct-apply");
    let path = home.write(
        ".codex/config.toml",
        "# user comment\nuser_setting = \"keep\"\nmodel = \"external\"\nmodel_provider = \"other\"\n\n[model_providers.other]\nname = \"Other\"\nbase_url = \"https://example.com\"\n",
    );
    let models = test_agent_models(&["gpt-test"]);
    let codex_models = test_codex_models(&["gpt-test"]);
    let api_key = "custom-agent-key";

    let result = apply_agent_configuration(AgentClient::Codex, &home, 8317, api_key, "gpt-test", &models, Some(&codex_models)).unwrap();
    assert_eq!(result.outcome, "updated");
    let applied = read_text(&path);
    for needle in ["# user comment", "user_setting = \"keep\"", "[model_providers.other]", "model = \"gpt-test\"", "experimental_bearer_token = \"custom-agent-key\""] {
        assert!(applied.contains(needle), "missing {needle}");
    }
    let auth = home.read_json(".codex/auth.json");
    assert_eq!(auth["OPENAI_API_KEY"], api_key);
    assert_eq!(auth["auth_mode"], "apikey");
    assert!(!path.with_file_name("config.toml.cpa-gui.backup").exists());
    assert_eq!(test_backup_count(AgentClient::Codex, &home), 0);

    let mut doc = parse_toml(&applied);
    for (k, v) in [("user_setting", "changed-externally"), ("model", "external-model")] {
        doc[k] = toml_edit::value(v);
        write_file(&path, doc.to_string());
        assert_eq!(test_backup_count(AgentClient::Codex, &home), 0);
    }

    apply_codex(&home, api_key, "gpt-test", &["gpt-test"]);
    let reapplied = read_text(&path);
    assert!(reapplied.contains("user_setting = \"changed-externally\"") && reapplied.contains("model = \"gpt-test\""));

    reset_agent_configuration_to_default(AgentClient::Codex, &home, 8317, api_key, "gpt-test", Some(&codex_models)).unwrap();
    let reset = read_text(&path);
    assert!(!reset.contains("user_setting") && !reset.contains("model_providers.other") && reset.contains("model = \"gpt-test\""));
}

#[test]
fn clear_codex_config_removes_only_requested_config_files_and_preserves_legacy_state() {
    let home = TestHome::new("clear-codex-config");
    let auth_path = home.write(".codex/auth.json", "{}");
    let config_path = home.write(".codex/config.toml", "model = \"gpt-test\"\n");
    let state_path = agent_state_path(std::slice::from_ref(&config_path)).unwrap();
    write_file(&state_path, "{}");
    let preserved = home.write(".codex/history.jsonl", "keep");

    assert_eq!(clear_codex_config_files(&home).unwrap().len(), 2);
    assert!(!auth_path.exists() && !config_path.exists() && state_path.exists());
    assert_eq!(test_backup_count(AgentClient::Codex, &home), 0);
    assert_eq!(read_text(&preserved), "keep");
    assert!(clear_codex_config_files(&home).unwrap().is_empty());

    apply_codex(&home, "reapplied-api-key", "gpt-test", &["gpt-test"]);
    assert!(config_path.is_file());
    let auth = read_json(&auth_path);
    assert_eq!(auth["OPENAI_API_KEY"], "reapplied-api-key");
    assert_eq!(auth["auth_mode"], "apikey");
}

#[test]
fn invalid_configs_reject_updates_repair_wrong_nodes_and_reset_cleanly() {
    let home = TestHome::new("invalid-apply");
    let path = home.write(".config/opencode/opencode.json", "{ invalid json");
    let models = test_agent_models(&["model-a"]);
    assert!(apply_agent_configuration(AgentClient::OpenCode, &home, 8317, DEFAULT_API_KEY, "model-a", &models, None).is_err());
    assert_eq!(read_text(&path), "{ invalid json");
    assert_eq!(test_backup_count(AgentClient::OpenCode, &home), 0);
    reset_agent_configuration_to_default(AgentClient::OpenCode, &home, 8317, DEFAULT_API_KEY, "model-a", None).unwrap();
    assert_eq!(test_backup_count(AgentClient::OpenCode, &home), 0);
    assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).is_ok());

    let claude = parse_json(&build_claude_agent_config(Some(r#"{"keep":true,"env":"broken"}"#), URL, DEFAULT_API_KEY, "model-a", &models, None).unwrap());
    assert_eq!(claude["keep"], true);
    assert_eq!(claude["env"]["ANTHROPIC_MODEL"], "model-a");
    let codex = parse_toml(&build_codex_agent_config(Some("custom = true\nmodel_providers = 7\n"), URL_V1, DEFAULT_API_KEY, "model-a").unwrap());
    assert_eq!(codex["custom"].as_bool(), Some(true));
    assert_eq!(codex["model_providers"][MANAGED_AGENT_PROVIDER_ID]["base_url"].as_str(), Some(URL_V1));
    let hermes = yaml_json(&build_hermes_agent_config(Some("theme: dark\ncustom_providers: broken\nmodel: 1\n"), URL_V1, DEFAULT_API_KEY, "model-a", &models).unwrap());
    assert_eq!(hermes["theme"], "dark");
    assert_eq!(hermes["model"]["default"], "model-a");
    assert!(hermes["custom_providers"].is_array());

    let fmt_home = TestHome::new("invalid-formats");
    let codex_models = test_codex_models(&["model-a"]);
    for (client, rel) in [
        (AgentClient::ClaudeCode, ".claude/settings.json"),
        (AgentClient::Codex, ".codex/config.toml"),
        (AgentClient::OpenClaw, ".openclaw/openclaw.json"),
    ] {
        let p = fmt_home.write(rel, "not valid {{{");
        let res = build_agent_updates(
            client, &fmt_home, 8317, DEFAULT_API_KEY, "model-a", &models,
            (client == AgentClient::Codex).then_some(codex_models.as_str()),
        );
        assert!(res.is_err());
        assert_eq!(read_text(p), "not valid {{{");
    }
    assert!(build_hermes_agent_config(Some("not valid {{{"), URL_V1, DEFAULT_API_KEY, "model-a", &models).is_err());
}

#[test]
fn connection_state_and_evidence_survive_port_key_and_partial_config_changes() {
    for (configured, valid, evidence, expected) in [
        (false, true, Ok(false), "not-configured"), (false, true, Ok(true), "needs-update"),
        (true, true, Ok(true), "configured"), (false, false, Ok(false), "invalid"),
        (false, true, Err("read failed".into()), "invalid"),
    ] {
        assert_eq!(agent_connection_state(configured, valid, evidence), expected);
    }

    let home = TestHome::new("connection-evidence");
    let paths = agent_config_paths(AgentClient::Codex, &home);
    assert!(!agent_has_connection_evidence(AgentClient::Codex, &paths).unwrap());
    write_file(&paths[0], "model_provider = 'personal'\ncustom_note = 'cpa-gui'\n");
    assert!(!agent_has_connection_evidence(AgentClient::Codex, &paths).unwrap());
    apply_codex(&home, "old-key", "gpt-one", &["gpt-one"]);
    for (port, key) in [(8318, "old-key"), (8317, "new-key")] {
        let (configured, _, _) = inspect_codex_agent_config(&paths[0], port, key).unwrap();
        assert!(!configured);
        assert_eq!(agent_connection_state(configured, true, agent_has_connection_evidence(AgentClient::Codex, &paths)), "needs-update");
    }
    fs::remove_file(home.join(".codex/auth.json")).unwrap();
    assert!(!inspect_codex_agent_config(&paths[0], 8317, "old-key").unwrap().0);
    assert!(agent_has_connection_evidence(AgentClient::Codex, &paths).unwrap());
    write_file(&paths[0], "[model_providers.cpa-gui]\nbase_url = 'http://127.0.0.1:1234/v1'\n");
    assert!(!agent_has_connection_evidence(AgentClient::Codex, &paths).unwrap());
    write_file(&paths[0], "{{broken");
    assert!(agent_has_connection_evidence(AgentClient::Codex, &paths).is_err());

    let oc_home = TestHome::new("provider-only-connection-evidence");
    let oc_paths = agent_config_paths(AgentClient::OpenCode, &oc_home);
    write_file(&oc_paths[0], r#"{"provider":{"cpa-gui":{"name":"EasyCLIProxyAPI"}}}"#);
    assert!(agent_has_connection_evidence(AgentClient::OpenCode, &oc_paths).unwrap());
}
