use super::support::*;
use super::*;
use crate::zcode::{save_zcode_editor, ZCodeCatalogEditorSaveRequest};
use serde_json::{json, Value};
use std::io::{Read, Write};

const BASE: &str = "http://127.0.0.1:8317";
const BASE_V1: &str = "http://127.0.0.1:8317/v1";
const ZCODE_FIXTURE: &str = include_str!("fixtures/zcode-provider-config-3.14.4.json");

fn claude_cfg(
    existing: Option<&str>,
    base: &str,
    key: &str,
    model: &str,
    models: &[AgentModelOption],
    mappings: Option<&ClaudeDesktopModelMappings>,
) -> (String, Value) {
    let raw = build_claude_agent_config(existing, base, key, model, models, mappings).unwrap();
    let val = parse_json(&raw);
    (raw, val)
}

fn desktop_profile(
    existing: Option<&str>,
    key: &str,
    model: &str,
    models: &[AgentModelOption],
    mappings: Option<&ClaudeDesktopModelMappings>,
) -> (String, Value) {
    let raw = build_claude_desktop_profile(existing, BASE, key, model, models, mappings).unwrap();
    let val = parse_json(&raw);
    (raw, val)
}

fn opencode_cfg(existing: Option<&str>, key: &str, model: &str, models: &[AgentModelOption]) -> Value {
    parse_json(&build_opencode_agent_config(existing, BASE_V1, key, model, models).unwrap())
}

fn zcode_cfg(existing: Option<&str>, base: &str, model: &str, models: &[AgentModelOption]) -> (String, Value) {
    let raw = build_zcode_agent_config(existing, base, DEFAULT_API_KEY, model, models).unwrap();
    let val = parse_json(&raw);
    (raw, val)
}

fn zcode_manual_fixture(personal: &[&str], order: &[&str], manual_rules: Value) -> String {
    json!({
        "schemaVersion": 1,
        "config": {
            "providerConfigRules": {
                "providerRules": [{
                    "providerId": "cpa-gui",
                    "providerName": "EasyCLIProxyAPI",
                    "enabled": true,
                    "config": {
                        "group": "standard-personal",
                        "access": { "type": "api-key", "apiKey": "old" },
                        "api": { "type": "anthropic-messages", "baseUrl": BASE_V1 },
                        "personalModelIds": personal,
                        "modelOrder": order
                    }
                }]
            },
            "modelConfigRules": {
                "providerModelRules": [],
                "manualProviderModelRules": manual_rules
            }
        }
    })
    .to_string()
}

fn zcode_rule<'a>(val: &'a Value, section: &str, id: &str) -> &'a Value {
    val["config"]["modelConfigRules"][section]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["modelId"] == id)
        .unwrap()
}

fn zcode_provider_cfg(val: &Value) -> &Value {
    &val["config"]["providerConfigRules"]["providerRules"][0]["config"]
}

fn zcode_provider_cfg_mut(val: &mut Value) -> &mut Value {
    &mut val["config"]["providerConfigRules"]["providerRules"][0]["config"]
}

fn role_mappings(opus: &str, sonnet: &str, haiku: &str, flags: (bool, bool, bool)) -> ClaudeDesktopModelMappings {
    ClaudeDesktopModelMappings {
        opus: opus.into(),
        sonnet: sonnet.into(),
        haiku: haiku.into(),
        opus_1m: flags.0,
        sonnet_1m: flags.1,
        haiku_1m: flags.2,
        ..ClaudeDesktopModelMappings::all("")
    }
}

fn codex_updates(
    home: &Path,
    model: &str,
    models: &[AgentModelOption],
    catalog: &str,
    oauth_configuration: bool,
) -> Vec<AgentFileUpdate> {
    build_agent_updates_with_oauth(
        AgentClient::Codex,
        home,
        8317,
        DEFAULT_API_KEY,
        model,
        AgentConfigurationOptions {
            models,
            codex_catalog: Some(catalog),
            oauth_configuration,
            claude_code_model_mappings: None,
            claude_desktop_model_mappings: None,
        },
    )
    .unwrap()
}

fn codex_def(id: &str, ctx: u64) -> CodexModelDefinition {
    CodexModelDefinition {
        id: id.into(),
        display_name: None,
        description: None,
        context_window: Some(ctx),
        reasoning_levels: vec!["high".into()],
        supports_tools: Some(true),
    }
}

fn yaml_val(raw: &str) -> serde_norway::Value {
    serde_norway::from_str(raw).unwrap()
}

fn toml_val(raw: &str) -> toml::Value {
    toml::from_str(raw).unwrap()
}

fn yaml_provider_models(rendered: &str, section: &str) -> Vec<serde_norway::Value> {
    let val = yaml_val(rendered);
    let root = val.as_mapping().unwrap();
    let providers = yaml_mapping_value(root, section).and_then(serde_norway::Value::as_sequence).unwrap();
    yaml_mapping_value(providers[0].as_mapping().unwrap(), "models")
        .and_then(serde_norway::Value::as_sequence)
        .unwrap()
        .clone()
}

fn test_gui_config(port: u16, api_key: &str) -> GuiConfigFile {
    GuiConfigFile {
        port,
        management_secret_key: "management-test-key".into(),
        api_keys: vec![GuiApiKeyEntry { key: api_key.into(), remark: String::new() }],
        ..GuiConfigFile::default()
    }
}

fn spawn_mock_http<F>(count: usize, handler: F) -> (u16, std::thread::JoinHandle<Vec<String>>)
where
    F: Fn(&str, &str) -> (&'static str, &'static str) + Send + 'static,
{
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let mut paths = Vec::new();
        for _ in 0..count {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let (mut req, mut buf) = (Vec::new(), [0; 2048]);
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                req.extend_from_slice(&buf[..n]);
            }
            let req_str = String::from_utf8(req).unwrap();
            let path = req_str.split_whitespace().nth(1).unwrap().to_string();
            let (status, body) = handler(&path, &req_str);
            write!(socket, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            paths.push(path);
        }
        paths
    });
    (port, handle)
}

#[test]
fn claude_response_language_round_trip_and_reset() {
    let dir = TestHome::new("response-language");
    let path = dir.join("settings.json");
    let models = test_agent_models(&["route-model"]);
    let existing = r#"{"language":"  日本語（関西弁）  ","permissions":{"allow":["Read"]},"env":{"KEEP":"yes"}}"#;
    let mut mappings = ClaudeDesktopModelMappings::all("route-model");
    for language in [None, Some("Japanese"), Some("  日本語（関西弁）  ")] {
        mappings.response_language = language.map(str::to_string);
        let (rendered, value) = claude_cfg(Some(existing), "http://localhost:8317", "fixture-key", "route-model", &models, Some(&mappings));
        assert_eq!(value["language"], language.unwrap_or("  日本語（関西弁）  "));
        assert_eq!(value["permissions"]["allow"][0], "Read");
        assert_eq!(value["env"]["KEEP"], "yes");
        assert!(value["env"].get("language").is_none());
        write_file(&path, &rendered);
        let inspected = inspect_claude_code_model_mappings(&path).unwrap().unwrap();
        assert_eq!(inspected.response_language.as_deref(), value["language"].as_str());
        let mut reloaded: ClaudeDesktopModelMappings = serde_json::from_str(&serde_json::to_string(&inspected).unwrap()).unwrap();
        reloaded.sonnet = "another-model".into();
        let (_, updated) = claude_cfg(Some(&rendered), "http://localhost:8317", "fixture-key", "route-model", &models, Some(&reloaded));
        assert_eq!(updated["language"], value["language"]);
    }
    write_file(&path, r#"{"language":"Cymraeg"}"#);
    assert_eq!(inspect_claude_code_model_mappings(&path).unwrap().unwrap().response_language.as_deref(), Some("Cymraeg"));

    let mut legacy: ClaudeDesktopModelMappings = serde_json::from_str(r#"{"opus":"route-model","sonnet":"route-model","haiku":"route-model"}"#).unwrap();
    assert_eq!(legacy.response_language, None);
    for existing in [r#"{"language":"custom dialect"}"#, r#"{"language":{"future":"format"}}"#, "{}"] {
        let (_, value) = claude_cfg(Some(existing), "http://localhost:8317", "fixture-key", "route-model", &models, Some(&legacy));
        assert_eq!(value.get("language"), parse_json(existing).get("language"));
    }
    for reset in ["", "  "] {
        legacy.response_language = Some(reset.into());
        let (_, value) = claude_cfg(Some(r#"{"language":"custom dialect","unrelated":true}"#), "http://localhost:8317", "fixture-key", "route-model", &models, Some(&legacy));
        assert!(value.get("language").is_none());
        assert_eq!(value["unrelated"], true);
    }
    legacy.response_language = Some("Gaeilge".into());
    assert!(resolve_claude_code_model_mappings(AgentClient::ClaudeDesktop, &models, "route-model", Some(legacy.clone())).unwrap().is_none());
    let desktop = resolve_claude_desktop_model_mappings(AgentClient::ClaudeDesktop, &models, "route-model", Some(legacy.clone())).unwrap().unwrap();
    assert_eq!(desktop.response_language, None);
    let profile = build_claude_desktop_profile(None, "http://localhost:8317", "fixture-key", "route-model", &models, Some(&legacy)).unwrap();
    assert!(parse_json(&profile).get("language").is_none());
    let code = resolve_claude_code_model_mappings(AgentClient::ClaudeCode, &models, "route-model", Some(legacy)).unwrap().unwrap();
    assert_eq!(code.response_language.as_deref(), Some("Gaeilge"));
}

#[test]
fn claude_code_explicit_models_and_role_selection() {
    let dir = TestHome::new("claude-code-explicit-models");
    let path = dir.join("settings.json");
    let models = test_agent_models(&["route-model"]);
    let mut mappings = ClaudeDesktopModelMappings::all("route-model");
    mappings.startup_model = Some(" custom-startup[1m] ".into());
    mappings.subagent_model = Some("custom-worker".into());
    let resolved = resolve_claude_code_model_mappings(AgentClient::ClaudeCode, &models, "route-model", Some(mappings)).unwrap().unwrap();
    let (rendered, value) = claude_cfg(
        Some(r#"{"model":"user-choice","env":{"KEEP":"yes","ANTHROPIC_MODEL":"old-startup","CLAUDE_CODE_SUBAGENT_MODEL":"old-worker"}}"#),
        BASE, "test-key", "route-model", &models, Some(&resolved),
    );
    assert_eq!(value["model"], "custom-startup[1m]");
    assert_eq!(value["env"]["CLAUDE_CODE_SUBAGENT_MODEL"], "custom-worker");
    assert_eq!(value["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"], "route-model");
    assert_eq!(value["modelSettings"]["route-model"]["autoCompactWindow"], 200_000);
    assert_eq!(value["modelSettings"]["custom-startup"]["autoCompactWindow"], 200_000);
    assert_eq!(value["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "200000");
    assert_eq!(value["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "200000");
    assert_eq!(value["autoCompactWindow"], 200_000);
    write_file(&path, &rendered);
    let mut inspected = inspect_claude_code_model_mappings(&path).unwrap().unwrap();
    assert_eq!(inspected.startup_model.as_deref(), Some("custom-startup[1m]"));
    assert_eq!(inspected.subagent_model.as_deref(), Some("custom-worker"));
    inspected.startup_model = Some(String::new());
    inspected.subagent_model = Some(String::new());
    let (_, cleared) = claude_cfg(Some(&rendered), BASE, "test-key", "route-model", &models, Some(&inspected));
    assert!(cleared["env"].get("ANTHROPIC_MODEL").is_none());
    assert!(cleared["env"].get("CLAUDE_CODE_SUBAGENT_MODEL").is_none());
    assert!(cleared.get("model").is_none());
    assert_eq!(cleared["env"]["KEEP"], "yes");

    let ab = test_agent_models(&["route-a", "route-b"]);
    let mut m = ClaudeDesktopModelMappings::all("route-a");
    m.startup_model = Some("sonnet".into());
    m.subagent_model = Some("haiku".into());
    for route in ["route-a", "route-b"] {
        m.sonnet = route.into();
        m.sonnet_1m = true;
        let (_, v) = claude_cfg(Some(r#"{"model":"user-choice","env":{"CLAUDE_CODE_EFFORT_LEVEL":"max"}}"#), BASE, "test-key", route, &ab, Some(&m));
        assert_eq!(v["model"], "sonnet");
        assert_eq!(v["env"]["CLAUDE_CODE_SUBAGENT_MODEL"], "haiku");
        assert_eq!(v["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"], format!("{route}[1m]"));
        assert_eq!(v["modelSettings"][route]["autoCompactWindow"], 200_000);
        assert_eq!(v["env"]["CLAUDE_CODE_MAX_CONTEXT_TOKENS"], "200000");
        assert_eq!(v["env"]["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "200000");
        assert!(v["env"].get("CLAUDE_CODE_EFFORT_LEVEL").is_none());
    }
    m.sonnet_1m = false;
    m.startup_model = Some("route-a[1m]".into());
    let resolved = resolve_claude_code_model_mappings(AgentClient::ClaudeCode, &ab, "route-a", Some(m)).unwrap().unwrap();
    assert_eq!(resolved.max_context_tokens, 200_000);
    assert_eq!(resolved.startup_model.as_deref(), Some("route-a[1m]"));
    assert_eq!(resolved.fable_1m, resolved.sonnet_1m);
}

#[test]
fn claude_agent_config_preserves_fields_and_inspects_flags() {
    let (_, value) = claude_cfg(
        Some(r#"{"theme":"dark","env":{"KEEP":"yes","ANTHROPIC_API_KEY":"legacy-key","CLAUDE_CODE_EFFORT_LEVEL":"max","CLAUDE_CODE_AUTO_MODE_SERVER":"1"}}"#),
        BASE, DEFAULT_API_KEY, "claude-test", &test_agent_models(&["claude-test"]), None,
    );
    assert_eq!(value["theme"], "dark");
    assert_eq!(value["env"]["KEEP"], "yes");
    assert!(value["env"].get("ANTHROPIC_API_KEY").is_none());
    assert_eq!(value["env"]["ANTHROPIC_BASE_URL"], BASE);
    assert_eq!(value["env"]["ANTHROPIC_AUTH_TOKEN"], DEFAULT_API_KEY);
    assert_eq!(value["env"]["ANTHROPIC_MODEL"], "claude-test");
    assert_eq!(value["env"][CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV], "1");
    assert_eq!(value["env"][CLAUDE_CODE_AUTO_MODE_SERVER_ENV], "1");
    assert_eq!(value["autoCompactWindow"], 200_000);
    assert_eq!(value["autoCompactEnabled"], true);
    assert!(value["env"].get("CLAUDE_CODE_EFFORT_LEVEL").is_none());
    assert_eq!(value["env"]["CLAUDE_CODE_SUBAGENT_MODEL"], "claude-test");
    assert_eq!(value["env"]["ANTHROPIC_CUSTOM_MODEL_OPTION_NAME"], "claude-test");
    assert_eq!(value["env"]["ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION"], "Auto-compact window: 200K");
    assert_eq!(value["model"], "claude-test");

    let dir = TestHome::new("claude-code-inspection");
    let path = dir.write("settings.json", json!({
        "env": {
            "ANTHROPIC_BASE_URL": BASE, "ANTHROPIC_AUTH_TOKEN": "test-key",
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY": "1", "CLAUDE_CODE_AUTO_MODE_SERVER": "0",
            "ANTHROPIC_MODEL": "deepseek-v4-pro[1m]", "ANTHROPIC_DEFAULT_OPUS_MODEL": "deepseek-v4-pro[1m]",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "deepseek-v4-pro[1m]", "ANTHROPIC_DEFAULT_HAIKU_MODEL": "deepseek-v4-flash"
        },
        "model": "deepseek-v4-pro[1m]"
    }).to_string());
    let (configured, model) = inspect_claude_agent_config(&path, 8317, "test-key").unwrap();
    let mappings = inspect_claude_code_model_mappings(&path).unwrap().unwrap();
    assert!(configured);
    assert_eq!(model.as_deref(), Some("deepseek-v4-pro"));
    assert_eq!((mappings.opus.as_str(), mappings.sonnet.as_str(), mappings.haiku.as_str()), ("deepseek-v4-pro", "deepseek-v4-pro", "deepseek-v4-flash"));
    assert_eq!((mappings.opus_1m, mappings.sonnet_1m, mappings.haiku_1m), (true, true, false));
    assert_eq!((mappings.max_context_tokens, mappings.auto_compact_pct, mappings.disable_auto_compact), (1_000_000, 90, false));

    for (discovery, auto_server, expected) in [("0", "0", false), ("1", "1", true)] {
        dir.write_json("settings.json", &json!({
            "env": {
                "ANTHROPIC_BASE_URL": BASE, "ANTHROPIC_AUTH_TOKEN": "test-key",
                "ANTHROPIC_MODEL": "gpt-test",
                "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY": discovery,
                "CLAUDE_CODE_AUTO_MODE_SERVER": auto_server
            }
        }));
        assert_eq!(inspect_claude_agent_config(&path, 8317, "test-key").unwrap(), (expected, Some("gpt-test".into())));
    }

    let legacy: ClaudeDesktopModelMappings = serde_json::from_str(r#"{"opus":"model-a","sonnet":"model-b","haiku":"model-c"}"#).unwrap();
    assert_eq!((legacy.opus_1m, legacy.sonnet_1m, legacy.haiku_1m, legacy.max_context_tokens, legacy.auto_compact_pct, legacy.disable_auto_compact), (false, false, false, 200_000, 90, false));
}

#[test]
fn claude_code_role_mappings_unmanaged_mode_and_1m_suffixes() {
    let mut mappings = role_mappings("gpt-opus", "gpt-sonnet", "gpt-haiku", (false, false, false));
    mappings.max_context_tokens = 272_000;
    mappings.auto_compact_pct = 80;
    let models = vec![
        model_opt("gpt-opus-base").ctx(Some(1_000_000)),
        model_opt("gpt-opus").alias("gpt-opus-base", true).ctx(Some(128_000)),
        model_opt("gpt-sonnet").ctx(Some(272_000)),
        model_opt("gpt-haiku").ctx(Some(128_000)),
    ];
    let (_, value) = claude_cfg(None, BASE, "test-key", "gpt-sonnet", &models, Some(&mappings));
    assert_eq!(value["env"]["ANTHROPIC_MODEL"], "gpt-sonnet");
    assert_eq!(value["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"], "gpt-opus");
    assert_eq!(value["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"], "gpt-sonnet");
    assert_eq!(value["env"]["ANTHROPIC_DEFAULT_HAIKU_MODEL"], "gpt-haiku");
    assert_eq!(value["autoCompactWindow"], 272_000);
    assert_eq!(value["env"]["ANTHROPIC_CUSTOM_MODEL_OPTION_NAME"], "gpt-sonnet");

    let unmanaged = ClaudeDesktopModelMappings {
        manage_default_model: false,
        manage_subagent_model: false,
        ..ClaudeDesktopModelMappings::all("gpt-sonnet")
    };
    let (_, kept) = claude_cfg(
        Some(r#"{"model":"user-selected","env":{"ANTHROPIC_MODEL":"user-selected","CLAUDE_CODE_SUBAGENT_MODEL":"user-subagent"}}"#),
        BASE, "test-key", "gpt-sonnet", &test_agent_models(&["gpt-sonnet"]), Some(&unmanaged),
    );
    assert_eq!(kept["model"], "user-selected");
    assert_eq!(kept["env"]["ANTHROPIC_MODEL"], "user-selected");
    assert_eq!(kept["env"]["CLAUDE_CODE_SUBAGENT_MODEL"], "user-subagent");
    assert_eq!(kept["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"], "gpt-sonnet");
    assert_eq!(kept["env"]["EASYCLIPROXY_MANAGE_CLAUDE_CODE_DEFAULT_MODEL"], "0");
    assert_eq!(kept["env"]["EASYCLIPROXY_MANAGE_CLAUDE_CODE_SUBAGENT_MODEL"], "0");

    let (_, removed) = claude_cfg(
        Some(r#"{"model":"gpt-sonnet","env":{"ANTHROPIC_MODEL":"gpt-sonnet","CLAUDE_CODE_SUBAGENT_MODEL":"gpt-sonnet"}}"#),
        BASE, "test-key", "gpt-sonnet", &test_agent_models(&["gpt-sonnet"]), Some(&unmanaged),
    );
    assert!(removed.get("model").is_none());
    assert!(removed["env"].get("ANTHROPIC_MODEL").is_none());
    assert!(removed["env"].get("CLAUDE_CODE_SUBAGENT_MODEL").is_none());

    let mut m1m = role_mappings("custom-pro", "custom-pro", "custom-flash", (true, true, false));
    m1m.max_context_tokens = 1_000_000;
    m1m.auto_compact_pct = 75;
    m1m.disable_auto_compact = true;
    let m1m_models = vec![
        model_opt("custom-pro").alias("Custom Pro", false),
        model_opt("custom-flash").alias("Custom Flash", false),
    ];
    let (_, v) = claude_cfg(None, BASE, "test-key", "custom-pro", &m1m_models, Some(&m1m));
    assert_eq!(v["autoCompactWindow"], 1_000_000);
    assert_eq!(v["autoCompactEnabled"], false);
    assert_eq!(v["model"], "custom-pro[1m]");
    assert_eq!(v["modelSettings"]["custom-flash"]["autoCompactWindow"], 1_000_000);
    assert_eq!(v["modelSettings"]["custom-pro"]["autoCompactWindow"], 1_000_000);
    assert!(v["env"].get("CLAUDE_CODE_EFFORT_LEVEL").is_none());
    for (k, expected) in [
        ("CLAUDE_CODE_MAX_CONTEXT_TOKENS", "1000000"),
        ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "1000000"),
        ("ANTHROPIC_MODEL", "custom-pro[1m]"),
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", "custom-pro[1m]"),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", "custom-pro[1m]"),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", "custom-flash"),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL", "custom-pro[1m]"),
        ("CLAUDE_CODE_SUBAGENT_MODEL", "custom-flash"),
        ("ANTHROPIC_CUSTOM_MODEL_OPTION", "custom-pro[1m]"),
        ("ANTHROPIC_CUSTOM_MODEL_OPTION_NAME", "Custom Pro[1m]"),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL_NAME", "Fable · Custom Pro[1m]"),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL_DESCRIPTION", "1M enabled · Auto-compact window: 1M"),
        ("ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION", "1M enabled · Auto-compact window: 1M"),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL_DESCRIPTION", "1M enabled · Auto-compact window: 1M"),
    ] {
        assert_eq!(v["env"][k], expected, "{k}");
    }
}

#[test]
fn claude_desktop_inference_entries_tiers_and_behaves_as() {
    let models = vec![model_opt("runtime-model").ctx(Some(1_000_000))];
    let entry = claude_desktop_inference_model(CLAUDE_DESKTOP_SONNET_MODEL_ID, "runtime-model", false, &models);
    assert!(entry.get("contextWindow").is_none() && entry.get("supports1m").is_none() && entry.get("prefer1m").is_none());

    let mappings = role_mappings("upstream-large", "upstream-medium", "upstream-small", (false, false, false));
    let (_, profile) = desktop_profile(None, DEFAULT_API_KEY, "upstream-large", &[], Some(&mappings));
    let entries = profile["inferenceModels"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    for (entry, (name, tier, source)) in entries.iter().zip([
        ("claude-opus-5", "opus", "upstream-large"),
        ("claude-sonnet-5", "sonnet", "upstream-medium"),
        ("claude-haiku-4-5", "haiku", "upstream-small"),
    ]) {
        assert_eq!((&entry["name"], &entry["labelOverride"], &entry["anthropicFamilyTier"], &entry["isFamilyDefault"]), (&json!(name), &json!(source), &json!(tier), &json!(true)));
        assert!(entry.get("behavesAs").is_none());
    }

    for (route, source, name) in [
        (CLAUDE_DESKTOP_OPUS_MODEL_ID, "claude-opus-4-6", "claude-opus-4-6"),
        ("custom-route", "upstream-model", "custom-route"),
    ] {
        let entry = claude_desktop_inference_model(route, source, false, &[]);
        assert_eq!(entry["name"], name);
        assert!(entry.get("behavesAs").is_none());
    }

    for (id, tier) in [
        ("claude-fable-5-1", "fable"), ("claude-mythos-5", "mythos"),
        ("claude-sonnet-5-cc", "sonnet"), ("claude-opus-5", "opus"), ("claude-haiku-4-5", "haiku"),
    ] {
        assert_eq!(claude_desktop_family_tier(id), Some(tier));
        assert_eq!(claude_desktop_inference_model(id, "source-model", false, &[])["anthropicFamilyTier"], tier);
    }

    let home = TestHome::new("desktop-removed-model-fields");
    let paths = config_paths("claude-desktop", &home).unwrap();
    let path = paths[2].clone();
    let before = json!({"inferenceModels": [{
        "name": "claude-opus-5", "labelOverride": "old-source", "anthropicFamilyTier": "sonnet",
        "isFamilyDefault": false, "behavesAs": "claude-opus-5", "customExtension": {"keep": true}
    }]});
    let generated = json!({"inferenceModels": [claude_desktop_inference_model(CLAUDE_DESKTOP_OPUS_MODEL_ID, "new-source", false, &[])]});
    let after = prepare_config_updates(
        "claude-desktop", &paths, &vec![(path.clone(), Some(serde_json::to_vec(&before).unwrap()))],
        &[AgentFileUpdate { path, after: generated.to_string() }], false,
    ).unwrap();
    let actual: Value = serde_json::from_slice(after[0].1.as_ref().unwrap()).unwrap();
    let mut expected = generated;
    expected["inferenceModels"][0]["customExtension"] = before["inferenceModels"][0]["customExtension"].clone();
    assert_eq!(actual, expected);
}

#[test]
fn codex_config_oauth_catalog_and_transactions() {
    let rendered = build_codex_agent_config(Some("# keep this comment\napproval_policy = \"on-request\"\n"), BASE_V1, DEFAULT_API_KEY, "gpt-test").unwrap();
    let val = toml_val(&rendered);
    assert!(rendered.contains("# keep this comment"));
    assert_eq!(val["approval_policy"].as_str(), Some("on-request"));
    assert_eq!(val["model_provider"].as_str(), Some(MANAGED_AGENT_PROVIDER_ID));
    assert_eq!(val["openai_base_url"].as_str(), Some(BASE_V1));
    assert_eq!(val["model"].as_str(), Some("gpt-test"));
    assert_eq!(val["model_catalog_json"].as_str(), Some(CODEX_MODEL_CATALOG_FILE));
    assert_eq!(val["model_providers"][MANAGED_AGENT_PROVIDER_ID]["base_url"].as_str(), Some(BASE_V1));
    assert_eq!(val["model_providers"][MANAGED_AGENT_PROVIDER_ID]["experimental_bearer_token"].as_str(), Some(DEFAULT_API_KEY));
    assert_eq!(val["model_providers"][MANAGED_AGENT_PROVIDER_ID]["supports_standalone_web_search"].as_bool(), Some(true));

    let oauth_home = TestHome::new("codex-oauth-configuration");
    let oauth_rendered = build_codex_agent_config_with_oauth(
        Some("[model_providers.cpa-gui]\nexperimental_bearer_token = \"old-key\"\nsupports_standalone_web_search = false\n"), BASE_V1, DEFAULT_API_KEY, "gpt-test", true,
    ).unwrap();
    let oauth_val = toml_val(&oauth_rendered);
    let provider = oauth_val["model_providers"][MANAGED_AGENT_PROVIDER_ID].as_table().unwrap();
    assert_eq!(provider.get("requires_openai_auth").and_then(toml::Value::as_bool), Some(true));
    assert_eq!(provider.get("experimental_bearer_token").and_then(toml::Value::as_str), Some(DEFAULT_API_KEY));
    assert_eq!(provider.get("supports_standalone_web_search").and_then(toml::Value::as_bool), Some(true));
    let path = oauth_home.write(".codex/config.toml", &oauth_rendered);
    oauth_home.write(".codex/auth.json", r#"{"tokens":{"access_token":"oauth-access-token"}}"#);
    assert_eq!(inspect_codex_agent_config(&path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("gpt-test".into()), true));
    for disabled in [
        oauth_rendered.replace("supports_standalone_web_search = true", "supports_standalone_web_search = false"),
        oauth_rendered.replace("supports_standalone_web_search = true\n", ""),
    ] {
        oauth_home.write(".codex/config.toml", disabled);
        assert_eq!(inspect_codex_agent_config(&path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("gpt-test".into()), true));
    }
    let restored_none = build_restored_codex_agent_config_with_policy(Some(&rendered), Some("# keep this comment\napproval_policy = \"on-request\"\n"), false).unwrap().unwrap();
    assert!(!restored_none.contains("supports_standalone_web_search") && !restored_none.contains("model_providers"));
    let restored_false = build_restored_codex_agent_config_with_policy(
        Some(&oauth_rendered),
        Some("[model_providers.cpa-gui]\nsupports_standalone_web_search = false\n"),
        false,
    ).unwrap().unwrap();
    assert_eq!(
        toml_val(&restored_false)["model_providers"][MANAGED_AGENT_PROVIDER_ID]["supports_standalone_web_search"].as_bool(),
        Some(false),
    );

    let legacy_home = TestHome::new("codex-oauth-preserved-update");
    legacy_home.write(".codex/config.toml", "[model_providers.cpa-gui]\nrequires_openai_auth = true\n");
    legacy_home.write(".codex/auth.json", r#"{"tokens":{"access_token":"oauth-access-token"}}"#);
    let oauth_configuration = current_codex_oauth_configuration(&legacy_home).unwrap();
    assert!(oauth_configuration);
    let updates = codex_updates(&legacy_home, "gpt-test", &test_agent_models(&["gpt-test"]), &test_codex_models(&["gpt-test"]), oauth_configuration);
    assert!(updates[0].after.contains("requires_openai_auth = true"));
    assert!(parse_json(&updates[2].after)["tokens"]["access_token"].is_string());

    let mode_home = TestHome::new("codex-auth-mode-catalog");
    mode_home.write(".codex/auth.json", r#"{"tokens":{"access_token":"oauth-access-token"}}"#);
    let models = test_agent_models(&["gpt-5.5", "third-party-model"]);
    let catalog = test_codex_models(&["gpt-5.5", "third-party-model"]);
    let (api_u, oauth_u) = (codex_updates(&mode_home, "gpt-5.5", &models, &catalog, false), codex_updates(&mode_home, "gpt-5.5", &models, &catalog, true));
    assert_eq!(api_u[1].after, oauth_u[1].after);
    assert_eq!(parse_json(&api_u[2].after)["OPENAI_API_KEY"], DEFAULT_API_KEY);
    assert_eq!(parse_json(&api_u[2].after)["auth_mode"], "apikey");
    assert!(parse_json(&oauth_u[2].after)["tokens"]["access_token"].is_string());
    for u in [&api_u, &oauth_u] {
        assert!(u[0].after.contains("model_catalog_json"));
        assert!(!u[0].after.contains("service_tier"));
    }
    assert!(!api_u[0].after.contains("requires_openai_auth"));
    assert!(oauth_u[0].after.contains("requires_openai_auth = true"));

    let status_home = TestHome::new("codex-catalog-status");
    let catalog_path = codex_model_catalog_path(&status_home);
    status_home.write(".codex/config.toml", build_codex_agent_config(None, BASE_V1, DEFAULT_API_KEY, "gpt-test").unwrap());
    status_home.write(".codex/auth.json", build_codex_api_auth(DEFAULT_API_KEY).unwrap());
    for (content, expected) in [
        (None, false),
        (Some("not json".to_string()), false),
        (Some(test_codex_models(&["other-model"])), false),
        (Some(test_codex_models(&["gpt-test"])), true),
    ] {
        if let Some(raw) = content { write_file(&catalog_path, raw); }
        let st = inspect_agent_config_with_executables(AgentClient::Codex, &status_home, 8317, DEFAULT_API_KEY, None, None);
        assert_eq!((st.configured, st.config_valid), (expected, expected));
    }

    let txn_home = TestHome::new("invalid-codex-catalog-transaction");
    let (orig_cfg, orig_cat) = ("model = \"user-model\"\n", "{\"models\":[{\"slug\":\"user-model\"}]}\n");
    let cfg_path = txn_home.write(".codex/config.toml", orig_cfg);
    let cat_path = codex_model_catalog_path(&txn_home);
    write_file(&cat_path, orig_cat);
    assert!(apply_agent_configuration(AgentClient::Codex, &txn_home, 8317, DEFAULT_API_KEY, "gpt-test", &test_agent_models(&["gpt-test"]), Some("{invalid")).is_err());
    assert_eq!(read_text(&cfg_path), orig_cfg);
    assert_eq!(read_text(&cat_path), orig_cat);
    assert!(!agent_state_path(&[cfg_path]).unwrap().exists());
}

#[test]
fn claude_desktop_gateway_profiles_and_validation() {
    let (_, profile) = desktop_profile(Some(r#"{"keep":true,"coworkEgressAllowedHosts":["*"]}"#), DEFAULT_API_KEY, "claude-sonnet-test", &[], None);
    let meta = parse_json(&build_claude_desktop_meta(Some(&format!(
        r#"{{"entries":[{{"id":"other","name":"Other"}},{{"id":"{CLAUDE_DESKTOP_PROFILE_ID}","name":"Old","custom":true}},{{"id":"{CLAUDE_DESKTOP_PROFILE_ID}","name":"Duplicate"}},{{"name":"broken"}}]}}"#,
    ))).unwrap());
    assert_eq!(profile["keep"], true);
    assert_eq!(profile["coworkEgressAllowedHosts"], json!(["*"]));
    assert_eq!(profile["inferenceGatewayApiKey"], DEFAULT_API_KEY);
    assert_eq!(profile["inferenceCredentialKind"], "static");
    assert_eq!(profile["modelDiscoveryEnabled"], false);
    assert_eq!(profile["bootstrapEnabled"], false);
    assert_eq!(profile["inferenceGatewayBaseUrl"], BASE);
    assert_eq!(profile["inferenceModels"], json!([{"name": "claude-sonnet-test", "anthropicFamilyTier": "opus", "isFamilyDefault": true}]));
    assert_eq!(meta["appliedId"], CLAUDE_DESKTOP_PROFILE_ID);
    let entries = meta["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries.iter().find(|e| e["id"] == CLAUDE_DESKTOP_PROFILE_ID).unwrap()["custom"], true);

    let original = json!({
        "inferenceProvider": "gateway", "inferenceCredentialKind": "helper-script",
        "inferenceCredentialHelper": "/user/helper", "inferenceGatewayAuthScheme": "sso",
        "bootstrapUrl": "https://config.example.test/settings", "bootstrapEnabled": true,
        "selfHostedUrl": "https://sessions.example.test", "modelDiscoveryEnabled": true,
        "defaultModelEffort": "high", "coworkEgressAllowedHosts": ["example.test"]
    }).to_string();
    let (raw_competing, competing) = desktop_profile(Some(&original), "test-key", "claude-sonnet-5", &[], None);
    assert!(claude_desktop_profile_uses_local_gateway(&competing));
    assert!(competing.get("selfHostedUrl").is_none());
    assert_eq!(competing["inferenceCredentialHelper"], "/user/helper");
    assert_eq!(competing["defaultModelEffort"], "high");
    let restored = build_restored_claude_desktop_config(2, &raw_competing, Some(&original)).unwrap().unwrap();
    assert_eq!(parse_json(&restored), parse_json(&original));

    let (_, base_profile) = desktop_profile(None, "key", "claude-sonnet-5", &[], None);
    for (key, value) in [
        ("inferenceProvider", json!("anthropic")),
        ("inferenceCredentialKind", json!("interactive")),
        ("inferenceGatewayAuthScheme", json!("sso")),
        ("selfHostedUrl", json!("https://host.example.test")),
        ("inferenceModels", json!([])),
        ("inferenceModels", json!([{"labelOverride":"only a label"}])),
    ] {
        let mut changed = base_profile.clone();
        changed[key] = value;
        assert!(!claude_desktop_profile_uses_local_gateway(&changed), "{key}");
    }
    let mut bootstrap = base_profile.clone();
    bootstrap["bootstrapUrl"] = json!("https://config.example.test");
    assert!(claude_desktop_profile_uses_local_gateway(&bootstrap));
    bootstrap["bootstrapEnabled"] = json!(true);
    assert!(!claude_desktop_profile_uses_local_gateway(&bootstrap));
    let mut legacy = base_profile;
    legacy.as_object_mut().unwrap().remove("inferenceCredentialKind");
    assert!(claude_desktop_profile_uses_local_gateway(&legacy));

    let mappings = role_mappings("gpt-5.6-sol", "gpt-5.6", "gpt-5.6-mini", (true, false, true));
    let models = vec![
        model_opt("gpt-5.6-sol").ctx(Some(1_000_000)),
        model_opt("gpt-5.6").ctx(Some(272_000)),
        model_opt("gpt-5.6-mini").ctx(Some(1_000_000)),
    ];
    let (_, non_claude) = desktop_profile(None, DEFAULT_API_KEY, "gpt-5.6-sol", &models, Some(&mappings));
    assert_eq!(non_claude["inferenceModels"], json!([
        {"name": CLAUDE_DESKTOP_OPUS_MODEL_ID, "labelOverride": "gpt-5.6-sol", "anthropicFamilyTier": "opus", "isFamilyDefault": true, "supports1m": true, "prefer1m": true},
        {"name": CLAUDE_DESKTOP_SONNET_MODEL_ID, "labelOverride": "gpt-5.6", "anthropicFamilyTier": "sonnet", "isFamilyDefault": true},
        {"name": CLAUDE_DESKTOP_HAIKU_MODEL_ID, "labelOverride": "gpt-5.6-mini", "anthropicFamilyTier": "haiku", "isFamilyDefault": true, "supports1m": true, "prefer1m": true}
    ]));
}

#[cfg(target_os = "windows")]
#[test]
fn claude_desktop_detects_windows_variant_config_directories() {
    let home = TestHome::new("claude-desktop-windows-variant-paths");
    let local_app_data = home.join("AppData/Local");
    let normal = home.mkdir("AppData/Local/Claude-Canary");
    let threep = home.mkdir("AppData/Local/Claude-3p-Canary");
    let paths = claude_desktop_config_paths_from_local_app_data(&local_app_data);
    assert_eq!(paths, vec![
        normal.join("claude_desktop_config.json"),
        threep.join("claude_desktop_config.json"),
        threep.join("configLibrary").join(format!("{CLAUDE_DESKTOP_PROFILE_ID}.json")),
        threep.join("configLibrary/_meta.json"),
    ]);
}

#[cfg(target_os = "linux")]
#[test]
fn claude_desktop_uses_linux_beta_config_paths() {
    let home = TestHome::new("claude-desktop-linux-paths");
    let config_home = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    assert!(AgentClient::ClaudeDesktop.supported_platform());
    assert_eq!(claude_desktop_config_paths(&home), vec![
        config_home.join("Claude/claude_desktop_config.json"),
        config_home.join("Claude-3p/claude_desktop_config.json"),
        config_home.join("Claude-3p/configLibrary").join(format!("{CLAUDE_DESKTOP_PROFILE_ID}.json")),
        config_home.join("Claude-3p/configLibrary/_meta.json"),
    ]);
}

#[test]
fn opencode_config_modalities_heuristics_and_user_fields() {
    let val = opencode_cfg(
        Some(r#"{"theme":"dark","provider":{"other":{"npm":"other"},"cpa-gui":{"custom":"keep","options":{"timeout":30},"models":{"gpt-test":{"custom_field":"preserve_me","name":"old-name"}}}}}"#),
        DEFAULT_API_KEY, "gpt-test", &test_agent_models(&["gpt-test", "deepseek-test"]),
    );
    let prov = &val["provider"][MANAGED_AGENT_PROVIDER_ID];
    assert_eq!((&val["theme"], &val["provider"]["other"]["npm"], &val["model"]), (&json!("dark"), &json!("other"), &json!("cpa-gui/gpt-test")));
    assert_eq!((&prov["custom"], &prov["options"]["timeout"], &prov["options"]["baseURL"]), (&json!("keep"), &json!(30), &json!(BASE_V1)));
    assert_eq!((&prov["models"]["gpt-test"]["name"], &prov["models"]["gpt-test"]["custom_field"]), (&json!("gpt-test"), &json!("preserve_me")));
    assert!(prov["models"]["gpt-test"].get("attachment").is_none());
    assert_eq!(prov["models"]["gpt-test"]["modalities"], json!({"input": ["text"], "output": ["text"]}));
    assert!(prov["models"]["deepseek-test"].is_object());

    let models = vec![
        model_opt("custom-vision").modalities(&["text", "image"]),
        model_opt("gemini-3.1-flash-image"),
        model_opt("deepseek-chat"),
    ];
    let pm = &opencode_cfg(None, DEFAULT_API_KEY, "custom-vision", &models)["provider"][MANAGED_AGENT_PROVIDER_ID]["models"];
    for (id, attach, input, output) in [
        ("custom-vision", Some(true), json!(["text", "image", "pdf"]), json!(["text"])),
        ("gemini-3.1-flash-image", Some(true), json!(["text", "image", "pdf"]), json!(["text", "image"])),
        ("deepseek-chat", None, json!(["text"]), json!(["text"])),
    ] {
        assert_eq!(pm[id]["name"], id);
        assert_eq!(pm[id].get("attachment").and_then(Value::as_bool), attach);
        assert_eq!(pm[id]["modalities"], json!({"input": input, "output": output}));
    }

    let existing = json!({"provider": {MANAGED_AGENT_PROVIDER_ID: {"models": {
        "gpt-test": {"name": "Outdated Display", "customField": "preserved-value", "temperature": 0.3},
        "deepseek-chat": {"name": "Old deepseek", "customField": "preserved", "attachment": true}
    }}}}).to_string();
    let pm2 = &opencode_cfg(Some(&existing), DEFAULT_API_KEY, "gpt-test", &test_agent_models(&["gpt-test", "deepseek-chat"]))["provider"][MANAGED_AGENT_PROVIDER_ID]["models"];
    assert_eq!((&pm2["gpt-test"]["name"], &pm2["gpt-test"]["customField"], &pm2["gpt-test"]["temperature"]), (&json!("gpt-test"), &json!("preserved-value"), &json!(0.3)));
    assert_eq!((&pm2["deepseek-chat"]["name"], &pm2["deepseek-chat"]["customField"]), (&json!("deepseek-chat"), &json!("preserved")));
    for id in ["gpt-test", "deepseek-chat"] {
        assert!(pm2[id].get("attachment").is_none());
        assert_eq!(pm2[id]["modalities"], json!({"input": ["text"], "output": ["text"]}));
    }

    for (model, attach, expected_mods) in [
        (model_opt("claude-3-7-sonnet"), Some(true), json!({"input": ["text", "image", "pdf"], "output": ["text"]})),
        (model_opt("gpt-4o-mini"), Some(true), json!({"input": ["text", "image", "pdf"], "output": ["text"]})),
        (model_opt("gpt-4o").modalities(&["text"]), None, json!({"input": ["text"], "output": ["text"]})),
    ] {
        let entry = opencode_model_entry(&model, None);
        assert_eq!(entry.get("attachment").and_then(Value::as_bool), attach, "{}", model.name);
        assert_eq!(entry["modalities"], expected_mods, "{}", model.name);
    }
    for name in ["dall-e-3", "flux-1-schnell", "imagen-3.0-generate-002", "seedream-v1", "gpt-image-1"] {
        let entry = opencode_model_entry(&model_opt(name), None);
        assert_eq!(entry["attachment"], true, "{name}");
        assert_eq!(entry["modalities"]["output"], json!(["text", "image"]), "{name}");
    }
}

#[test]
fn opencode_limits_paths_jsonc_and_desktop_detection() {
    let models = vec![
        model_opt("gpt-test"),
        model_opt("large-context").ctx(Some(1_000_000)),
        model_opt("missing-context").ctx(None),
        model_opt("small-context").ctx(Some(32_000)),
    ];
    let pm = &opencode_cfg(None, DEFAULT_API_KEY, "gpt-test", &models)["provider"][MANAGED_AGENT_PROVIDER_ID]["models"];
    for (id, ctx, out) in [
        ("gpt-test", 200_000, 128_000),
        ("large-context", 1_000_000, 128_000),
        ("missing-context", 500_000, 128_000),
        ("small-context", 32_000, 32_000),
    ] {
        assert_eq!((&pm[id]["limit"]["context"], &pm[id]["limit"]["output"]), (&json!(ctx), &json!(out)), "{id}");
    }
    let existing = json!({"provider": {MANAGED_AGENT_PROVIDER_ID: {"models": {
        "gpt-test": {"limit": {"context": 512_000, "output": 32_768}},
        "large-context": {"limit": {"context": 0, "output": 65_536}},
        "missing-context": {"limit": {"context": 128_000}},
        "small-context": {"limit": {"context": 64_000}}
    }}}}).to_string();
    let pm2 = &opencode_cfg(Some(&existing), DEFAULT_API_KEY, "gpt-test", &models)["provider"][MANAGED_AGENT_PROVIDER_ID]["models"];
    for (id, ctx, out) in [
        ("gpt-test", 512_000, 32_768),
        ("large-context", 1_000_000, 65_536),
        ("missing-context", 128_000, 128_000),
        ("small-context", 64_000, 64_000),
    ] {
        assert_eq!((&pm2[id]["limit"]["context"], &pm2[id]["limit"]["output"]), (&json!(ctx), &json!(out)), "{id}");
    }

    let home = TestHome::new("opencode-paths-jsonc");
    let default_path = home.join(".config/opencode/opencode.json");
    let jsonc_path = home.join(".config/opencode/opencode.jsonc");
    assert_eq!(opencode_config_path_from_environment(&home, None, None), default_path);
    write_file(&jsonc_path, "{}\n");
    assert_eq!(opencode_config_path_from_environment(&home, None, None), jsonc_path);
    let custom_path = home.join("custom/opencode.jsonc");
    assert_eq!(opencode_config_path_from_environment(&home, Some(&custom_path), None), custom_path);

    for (cli, desktop, expected) in [(true, false, true), (false, true, true), (false, false, false)] {
        assert_eq!(agent_installation_detected(AgentClient::OpenCode, None, cli, desktop), expected);
    }

    let existing_jsonc = "{\n  // Keep this comment when CPA updates the file.\n  \"provider\": { \"cpa-gui\": { \"options\": { \"timeout\": 30, }, }, },\n}";
    write_file(&jsonc_path, existing_jsonc);
    let rendered = build_opencode_agent_config(Some(existing_jsonc), BASE_V1, DEFAULT_API_KEY, "gpt-test", &test_agent_models(&["gpt-test"])).unwrap();
    assert!(rendered.contains("// Keep this comment"));
    assert_eq!(json5::from_str::<Value>(&rendered).unwrap()["provider"][MANAGED_AGENT_PROVIDER_ID]["options"]["timeout"], 30);
    write_file(&jsonc_path, &rendered);
    assert_eq!(inspect_opencode_agent_config(&jsonc_path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("gpt-test".into())));

    let pkg_home = TestHome::new("opencode-linux-desktop");
    let pkg_bin = pkg_home.write("opt/OpenCode/ai.opencode.desktop", []);
    assert_eq!(find_linux_opencode_desktop_application_in_roots(&pkg_home, &[pkg_home.join("opt/OpenCode")], &[], &[]), Some(pkg_bin));
    let appimage = PathBuf::from(path_to_string(&pkg_home.write("Applications/opencode-desktop-linux-amd64.AppImage", [])).replace('\\', "/"));
    pkg_home.write("share/applications/ai.opencode.desktop.desktop", format!("[Desktop Entry]\nName=OpenCode\nExec=\"{}\" %U\nType=Application\n", path_to_string(&appimage)));
    assert_eq!(find_linux_opencode_desktop_application_in_roots(&pkg_home, &[], &[pkg_home.join("share")], &[]), Some(appimage));
    let unreg_home = TestHome::new("opencode-linux-appimage-dir");
    let unreg = unreg_home.write("Applications/opencode-desktop-linux-aarch64.AppImage", []);
    assert_eq!(find_linux_opencode_desktop_application_in_roots(&unreg_home, &[], &[], &[unreg_home.join("Applications")]), Some(unreg));

    for (p, expected) in [
        ("/home/tester/Applications/opencode-desktop-1.18.16-linux-amd64.AppImage", Some("1.18.16")),
        ("/nix/store/hash-opencode-desktop-1.18.16/bin/opencode-desktop", Some("1.18.16")),
        ("/home/tester.2026/Downloads/opencode-desktop-linux-amd64.AppImage", None),
    ] {
        assert_eq!(linux_opencode_desktop_version_from_path(Path::new(p)).as_deref(), expected);
    }
}

#[cfg(target_os = "windows")]
#[test]
fn opencode_windows_desktop_is_found_in_the_electron_installer_directory() {
    let home = TestHome::new("opencode-windows-desktop");
    let application = home.write("AppData/Local/Programs/@opencode-aidesktop/OpenCode.exe", []);
    assert_eq!(find_windows_opencode_desktop_application_in_roots(&home.join("AppData/Local"), &[]), Some(application));
}

#[test]
fn zcode_config_preserves_providers_rules_and_limits() {
    let home = TestHome::new("zcode-agent-config");
    let models = vec![model_opt("gpt-test").ctx(Some(372_000)), model_opt("deepseek-test").ctx(Some(272_000))];
    let existing = r#"{"schemaVersion":1,"config":{"providerConfigRules":{"providerRules":[{"providerId":"other","providerName":"Other","config":{"group":"standard-personal","personalModelIds":["other-model"]}},{"providerId":"cpa-gui","config":{"access":{"type":"api-key","apiKeyManagementUrl":"https://example.com/keys"}}}]},"modelConfigRules":{"providerModelRules":[{"providerId":"other","modelId":"other-model","config":{"enabled":true}},{"providerId":"cpa-gui","modelId":"gpt-test","config":{"properties":{"supportsToolCall":true}}}],"manualProviderModelRules":[]},"providerOrder":["other","cpa-gui"]}}"#;
    let (rendered, mut value) = zcode_cfg(Some(existing), BASE, "gpt-test", &models);
    let path = home.write(".zcode/v2/provider_config.json", &rendered);
    assert_eq!(value["schemaVersion"], 1);
    let rules = value["config"]["providerConfigRules"]["providerRules"].as_array().unwrap();
    assert_eq!(rules[0]["providerId"], "other");
    let managed = rules.iter().find(|r| r["providerId"] == MANAGED_AGENT_PROVIDER_ID).unwrap();
    assert_eq!(managed["config"]["access"]["apiKeyManagementUrl"], "https://example.com/keys");
    assert_eq!(managed["config"]["access"]["apiKey"], DEFAULT_API_KEY);
    assert_eq!(managed["config"]["api"]["type"], "anthropic-messages");
    assert_eq!(managed["config"]["api"]["baseUrl"], BASE);
    assert_eq!(managed["config"]["personalModelIds"], json!(["gpt-test", "deepseek-test"]));
    assert_eq!(value["config"]["defaultModelSelection"], json!({"providerId": MANAGED_AGENT_PROVIDER_ID, "modelId": "gpt-test"}));
    let mrules = value["config"]["modelConfigRules"]["providerModelRules"].as_array().unwrap();
    assert_eq!((&mrules[0]["providerId"], &mrules[1]["config"]["properties"]["supportsToolCall"], &mrules[1]["config"]["properties"]["contextWindow"], &mrules[2]["config"]["properties"]["contextWindow"]), (&json!("other"), &json!(true), &json!(372_000), &json!(272_000)));
    assert_eq!(inspect_zcode_agent_config(&path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("gpt-test".into())));
    value["config"]["defaultModelSelection"]["providerId"] = json!("other");
    write_json(&path, &value);
    assert_eq!(inspect_zcode_agent_config(&path, 8317, DEFAULT_API_KEY).unwrap(), (false, None));

    // Backfill missing maxOutputTokens on manual rules while preserving explicit values.
    let manual_existing = zcode_manual_fixture(
        &["custom-unknown-model", "custom-unknown-other"],
        &["custom-unknown-model", "custom-unknown-other"],
        json!([
            {"providerId":"cpa-gui","modelId":"custom-unknown-model","config":{"enabled":true,"optionSpecs":{"reasoningLevel":{"values":["low","high"],"map":"reasoningLevel == \"none\" ? {} : {}"}},"properties":{"contextWindow":128000}}},
            {"providerId":"cpa-gui","modelId":"custom-unknown-other","config":{"enabled":true,"optionSpecs":{"maxOutputTokens":{"max":96000},"reasoningLevel":{"values":["low"],"map":"reasoningLevel == \"none\" ? {} : {}"}},"properties":{"contextWindow":128000}}}
        ]),
    );
    let (_, backfilled) = zcode_cfg(Some(&manual_existing), BASE_V1, "custom-unknown-model", &test_agent_models(&["custom-unknown-model", "custom-unknown-other"]));
    assert_eq!(zcode_rule(&backfilled, "manualProviderModelRules", "custom-unknown-model")["config"]["optionSpecs"]["maxOutputTokens"], json!({"max": 128_000}));
    assert_eq!(zcode_rule(&backfilled, "manualProviderModelRules", "custom-unknown-other")["config"]["optionSpecs"]["maxOutputTokens"], json!({"max": 96_000}));
    assert!(backfilled["config"]["modelConfigRules"]["providerModelRules"].as_array().unwrap().is_empty());

    // Omit non-positive contextWindow/maxOutputTokens for smart provider rules.
    let (_, non_pos) = zcode_cfg(None, BASE_V1, "gpt-image-test", &[model_opt("gpt-image-test").ctx(Some(0))]);
    let img_rule = zcode_rule(&non_pos, "providerModelRules", "gpt-image-test");
    assert!(img_rule["config"]["properties"].get("contextWindow").is_none());
    assert!(img_rule["config"].get("optionSpecs").and_then(|s| s.get("maxOutputTokens")).is_none());

    // Repair zero token limits in manual rules.
    let zero_existing = zcode_manual_fixture(
        &["custom-image-model"], &["custom-image-model"],
        json!([{"providerId":"cpa-gui","modelId":"custom-image-model","config":{"enabled":true,"optionSpecs":{"maxOutputTokens":{"max":0},"reasoningLevel":{"values":["low"],"map":"reasoningLevel == \"none\" ? {} : {}"}},"properties":{"contextWindow":0}}}]),
    );
    let (_, repaired_zero) = zcode_cfg(Some(&zero_existing), BASE_V1, "custom-image-model", &test_agent_models(&["custom-image-model"]));
    let zrule = zcode_rule(&repaired_zero, "manualProviderModelRules", "custom-image-model");
    assert!(zrule["config"]["optionSpecs"]["maxOutputTokens"]["max"].as_u64().unwrap() > 0);
    assert!(zrule["config"]["properties"]["contextWindow"].as_u64().unwrap() > 0);

    // Sanitize reasoning levels, prune removed models without reordering, and fall back to available default.
    assert_eq!(crate::zcode::sanitize_reasoning_levels(&strs(&["low", " low ", "", "high", "low"])), strs(&["low", "high"]));
    let live = test_agent_models(&["live-a", "live-b"]);
    let prune_existing = zcode_manual_fixture(&["live-a", "gone-b", "live-a"], &["gone-b", "live-a"], json!([]));
    let (_, pruned) = zcode_cfg(Some(&prune_existing), BASE_V1, "live-a", &live);
    assert_eq!(zcode_provider_cfg(&pruned)["modelOrder"], json!(["live-a"]));
    assert_eq!(zcode_provider_cfg(&pruned)["personalModelIds"], json!(["live-a"]));
    let (_, fallback) = zcode_cfg(None, BASE_V1, "gone-c", &live);
    assert_eq!(fallback["config"]["defaultModelSelection"]["modelId"], "live-a");
}

#[test]
fn zcode_agent_config_backfills_empty_manual_reasoning_levels() {
    let existing = zcode_manual_fixture(
        &["manual-empty-reasoning"], &["manual-empty-reasoning"],
        json!([{"providerId":"cpa-gui","modelId":"manual-empty-reasoning","config":{"enabled":true,"optionSpecs":{"maxOutputTokens":{"max":128000},"reasoningLevel":{"values":[],"map":"reasoningLevel == \"none\" ? {} : {}"}},"properties":{"contextWindow":128000}}}]),
    );
    let (_, value) = zcode_cfg(Some(&existing), BASE_V1, "manual-empty-reasoning", &test_agent_models(&["manual-empty-reasoning"]));
    let levels = zcode_rule(&value, "manualProviderModelRules", "manual-empty-reasoning")["config"]["optionSpecs"]["reasoningLevel"]["values"].as_array().unwrap();
    assert!(!levels.is_empty(), "manual reasoningLevel.values must not be empty");
}

#[test]
fn zcode_paths_inspection_and_input_defaults() {
    let home = TestHome::new("zcode-shared-and-paths");
    let paths = agent_config_paths(AgentClient::ZCode, &home);
    assert_eq!(paths, vec![home.join(".zcode/v2/provider_config.json")]);
    let (config, mut changed) = zcode_cfg(None, BASE, "gpt-test", &test_agent_models(&["gpt-test", "deepseek-test"]));
    write_file(&paths[0], &config);
    assert_eq!(inspect_agent_managed_config(AgentClient::ZCode, &paths, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("gpt-test".into()), false));
    changed["config"]["defaultModelSelection"]["modelId"] = json!("deepseek-test");
    write_json(&paths[0], &changed);
    assert_eq!(inspect_agent_managed_config(AgentClient::ZCode, &paths, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("deepseek-test".into()), false));
    changed["config"]["defaultModelSelection"]["providerId"] = json!("other");
    write_json(&paths[0], &changed);
    assert_eq!(inspect_zcode_agent_config(&paths[0], 8317, DEFAULT_API_KEY).unwrap(), (false, None));

    // Custom dataBaseDir and fallback on missing/relative/blank values.
    let custom_root = home.join("custom-zcode-data");
    home.write_json(".zcode/v2/setting.json", &json!({"dataBaseDir": custom_root.to_string_lossy()}));
    assert_eq!(agent_config_paths(AgentClient::ZCode, &home), vec![custom_root.join(".zcode/v2/provider_config.json")]);
    for invalid in ["relative/path", "   "] {
        home.write_json(".zcode/v2/setting.json", &json!({"dataBaseDir": invalid}));
        assert_eq!(agent_config_paths(AgentClient::ZCode, &home), vec![home.join(".zcode/v2/provider_config.json")]);
    }

    // Defaults to image input and preserves explicit inputFormat settings.
    let input_models = vec![
        model_opt("custom-alias").ctx(None).modalities(&["text"]),
        model_opt("text-only").ctx(None).modalities(&["text"]),
    ];
    let (_, mut value) = zcode_cfg(None, BASE_V1, "custom-alias", &input_models);
    let rules = value["config"]["modelConfigRules"]["providerModelRules"].as_array_mut().unwrap();
    assert_eq!(rules.len(), 2);
    assert!(rules.iter().all(|r| r["config"]["properties"]["inputFormat"]["supportsImage"] == true));
    rules[1]["config"]["properties"]["inputFormat"] = json!({"supportsImage": false, "supportsVideo": true});
    let (updated, updated_val) = zcode_cfg(Some(&value.to_string()), BASE_V1, "custom-alias", &input_models);
    assert_eq!(updated_val["config"]["modelConfigRules"]["providerModelRules"][1]["config"]["properties"]["inputFormat"], json!({"supportsImage": false, "supportsVideo": true}));
    assert_eq!(zcode_cfg(Some(&updated), BASE_V1, "custom-alias", &input_models).0, updated);

    // Versioned API base URLs and legacy address detection.
    let vhome = TestHome::new("zcode-versioned-api");
    let vpaths = agent_config_paths(AgentClient::ZCode, &vhome);
    let updates = build_agent_updates(AgentClient::ZCode, &vhome, 8317, DEFAULT_API_KEY, "gpt-test", &test_agent_models(&["gpt-test"]), None).unwrap();
    let mut vval = parse_json(&updates[0].after);
    assert_eq!(zcode_provider_cfg(&vval)["api"]["baseUrl"], BASE_V1);
    let fresh = parse_json(&fresh_agent_contents(AgentClient::ZCode, 8317, DEFAULT_API_KEY, "gpt-test").unwrap()[0]);
    assert_eq!(zcode_provider_cfg(&fresh)["api"]["baseUrl"], BASE_V1);
    for base_url in [BASE_V1, "http://127.0.0.1:8317/v1/", BASE, "http://127.0.0.1:8317/", "http://127.0.0.1:8318/v1", "http://127.0.0.1:8317/other/v1"] {
        zcode_provider_cfg_mut(&mut vval)["api"]["baseUrl"] = json!(base_url);
        write_file(&vpaths[0], vval.to_string());
        let ok = matches!(base_url.trim_end_matches('/'), "http://127.0.0.1:8317" | "http://127.0.0.1:8317/v1");
        assert_eq!(inspect_zcode_agent_config(&vpaths[0], 8317, DEFAULT_API_KEY).unwrap(), (ok, Some("gpt-test".into())), "{base_url}");
    }
}

#[test]
fn zcode_catalog_editor_preserves_native_rule_fields_and_empty_visibility() {
    let home = TestHome::new("zcode-catalog-native-fields");
    let path = zcode_config_directory(&home).join(ZCODE_PROVIDER_CONFIG_FILE);
    let models = test_agent_models(&["custom-model"]);
    for section in ["providerModelRules", "manualProviderModelRules"] {
        let rule = json!({
            "providerId": "cpa-gui", "modelId": "custom-model", "nativeRuleField": "keep",
            "config": {
                "nativeSetting": true,
                "properties": {"supportsToolCall": false, "inputFormat": {"nativeFormat": true}},
                "optionSpecs": {"nativeOption": {"values": ["keep"]}, "maxOutputTokens": {"min": 1, "max": 32000}}
            }
        });
        let mut root = json!({
            "schemaVersion": 1,
            "config": {
                "providerConfigRules": {"providerRules": [{"providerId": "cpa-gui", "config": {}}]},
                "modelConfigRules": {"providerModelRules": [], "manualProviderModelRules": []}
            }
        });
        root["config"]["modelConfigRules"][section] = json!([rule]);
        write_file(&path, root.to_string());
        assert!(zcode_editor_snapshot(&home, &models).unwrap().models[0].enabled);
        zcode_provider_cfg_mut(&mut root)["personalModelIds"] = json!([]);
        write_file(&path, root.to_string());
        let mut snapshot = zcode_editor_snapshot(&home, &models).unwrap();
        assert!(!snapshot.models[0].enabled);
        snapshot.models[0].configuration.supports_image = false;
        snapshot.models[0].configuration.context_window = Some(300_000);
        let saved = save_zcode_editor(&home, &models, ZCodeCatalogEditorSaveRequest { models: snapshot.models, model_order: snapshot.model_order }).unwrap();
        assert!(!saved.models[0].enabled);
        let mut value = read_json(&path);
        let saved_rule = &value["config"]["modelConfigRules"][section][0];
        assert_eq!(saved_rule["nativeRuleField"], rule["nativeRuleField"]);
        assert_eq!(saved_rule["config"]["nativeSetting"], true);
        assert_eq!(saved_rule["config"]["properties"]["supportsToolCall"], false);
        assert_eq!(saved_rule["config"]["properties"]["inputFormat"]["nativeFormat"], true);
        assert_eq!(saved_rule["config"]["properties"]["inputFormat"]["supportsImage"], false);
        assert_eq!(saved_rule["config"]["properties"]["contextWindow"], 300_000);
        assert_eq!(saved_rule["config"]["optionSpecs"]["nativeOption"], rule["config"]["optionSpecs"]["nativeOption"]);
        assert_eq!(saved_rule["config"]["optionSpecs"]["maxOutputTokens"]["min"], 1);
        let mut absent_rule = rule.clone();
        absent_rule["modelId"] = json!("temporarily-unavailable");
        value["config"]["modelConfigRules"][section].as_array_mut().unwrap().push(absent_rule.clone());
        zcode_provider_cfg_mut(&mut value)["personalModelIds"] = json!(["temporarily-unavailable"]);
        write_file(&path, value.to_string());
        let mut models = saved.models;
        models[0].configuration.max_output_tokens = None;
        save_zcode_editor(&home, &[], ZCodeCatalogEditorSaveRequest { models, model_order: saved.model_order }).unwrap();
        let value = read_json(&path);
        let rules = value["config"]["modelConfigRules"][section].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules.iter().find(|r| r["modelId"] == "temporarily-unavailable"), Some(&absent_rule));
        let saved_rule = zcode_rule(&value, section, "custom-model");
        if section == "manualProviderModelRules" {
            assert_eq!(saved_rule["config"]["optionSpecs"]["maxOutputTokens"], json!({"max": 128_000}));
        } else {
            assert!(saved_rule["config"]["optionSpecs"].get("maxOutputTokens").is_none());
        }
        assert_eq!(zcode_provider_cfg(&value)["personalModelIds"], json!(["temporarily-unavailable"]));
    }
}

#[test]
fn zcode_visibility_order_repair_and_disable_default() {
    let home = TestHome::new("zcode-catalog-visibility");
    let path = home.join(".zcode/v2/provider_config.json");
    let models = test_agent_models(&["first", "second", "third"]);
    let (_, mut root) = zcode_cfg(None, BASE_V1, "first", &models);
    assert_eq!(zcode_provider_cfg(&root)["personalModelIds"], json!(["first", "second", "third"]));
    assert_eq!(zcode_provider_cfg(&root)["modelOrder"], json!(["first", "second", "third"]));

    zcode_provider_cfg_mut(&mut root)["personalModelIds"] = json!(["second"]);
    zcode_provider_cfg_mut(&mut root)["modelOrder"] = json!(["second", "first"]);
    let (preserved_text, preserved) = zcode_cfg(Some(&root.to_string()), BASE_V1, "second", &models);
    assert_eq!(zcode_provider_cfg(&preserved)["personalModelIds"], json!(["second"]));
    assert_eq!(zcode_provider_cfg(&preserved)["modelOrder"], json!(["second", "first"]));
    write_file(&path, &preserved_text);
    assert_eq!(inspect_zcode_agent_config(&path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("second".into())));

    for (visible, expected_visible) in [(json!(["second"]), json!(["second", "first"])), (json!([]), json!(["first"]))] {
        zcode_provider_cfg_mut(&mut root)["personalModelIds"] = visible;
        zcode_provider_cfg_mut(&mut root)["modelOrder"] = json!(["second", "first"]);
        let (updated_text, updated) = zcode_cfg(Some(&root.to_string()), BASE_V1, "first", &models);
        assert_eq!(zcode_provider_cfg(&updated)["personalModelIds"], expected_visible);
        assert_eq!(zcode_provider_cfg(&updated)["modelOrder"], json!(["second", "first"]));
        write_file(&path, &updated_text);
        assert_eq!(inspect_zcode_agent_config(&path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("first".into())));
    }

    // Repair missing selected default model into personalModelIds.
    let broken_models = test_agent_models(&["qwenwork/flash", "glm-5.3-flash", "hidden-model"]);
    let mut broken = parse_json(&zcode_manual_fixture(&["glm-5.3-flash"], &["glm-5.3-flash", "gone-model"], json!([])));
    zcode_provider_cfg_mut(&mut broken)["access"]["apiKey"] = json!(DEFAULT_API_KEY);
    broken["config"]["providerOrder"] = json!(["cpa-gui"]);
    broken["config"]["defaultModelSelection"] = json!({"providerId": "cpa-gui", "modelId": "qwenwork/flash"});
    let broken_str = broken.to_string();
    write_file(&path, &broken_str);
    assert_eq!(inspect_zcode_agent_config(&path, 8317, DEFAULT_API_KEY).unwrap(), (false, Some("qwenwork/flash".into())));
    let (repaired_str, repaired) = zcode_cfg(Some(&broken_str), BASE_V1, "qwenwork/flash", &broken_models);
    write_file(&path, &repaired_str);
    assert_eq!(zcode_provider_cfg(&repaired)["personalModelIds"], json!(["glm-5.3-flash", "qwenwork/flash"]));
    assert_eq!(zcode_provider_cfg(&repaired)["modelOrder"], json!(["glm-5.3-flash", "qwenwork/flash"]));
    assert_eq!(inspect_zcode_agent_config(&path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("qwenwork/flash".into())));

    // Disabling active default model via catalog editor promotes remaining enabled model.
    let editor_home = TestHome::new("zcode-catalog-disable-default");
    let epath = zcode_config_directory(&editor_home).join(ZCODE_PROVIDER_CONFIG_FILE);
    let emodels = test_agent_models(&["first", "second"]);
    write_file(&epath, zcode_cfg(None, BASE_V1, "first", &emodels).0);
    assert_eq!(inspect_zcode_agent_config(&epath, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("first".into())));
    let mut snap = zcode_editor_snapshot(&editor_home, &emodels).unwrap();
    snap.models.iter_mut().find(|m| m.id == "first").unwrap().enabled = false;
    let saved = save_zcode_editor(&editor_home, &emodels, ZCodeCatalogEditorSaveRequest { models: snap.models, model_order: snap.model_order }).unwrap();
    assert_eq!(saved.default_model.as_deref(), Some("second"));
    assert_eq!(inspect_zcode_agent_config(&epath, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("second".into())));
}

#[test]
fn zcode_catalog_preserves_explicit_context_and_reasoning_settings() {
    let home = TestHome::new("zcode-explicit-model-settings");
    let path = zcode_config_directory(&home).join(ZCODE_PROVIDER_CONFIG_FILE);
    let models = vec![model_opt("custom-model").ctx(Some(1_000_000)).reasoning(&["low", "high"])];
    for section in ["providerModelRules", "manualProviderModelRules"] {
        for reasoning in [
            None, Some(Value::Null), Some(json!({})), Some(json!("")), Some(json!(false)),
            Some(json!({"values": []})), Some(json!({"values": ["disabled"], "map": "native-map"})),
        ] {
            let mut rule = json!({"providerId": "cpa-gui", "modelId": "custom-model", "config": {"properties": {"contextWindow": 500000}, "optionSpecs": {}}});
            if let Some(ref val) = reasoning {
                rule["config"]["optionSpecs"]["reasoningLevel"] = val.clone();
            }
            let mut root = json!({"schemaVersion": 1, "config": {"modelConfigRules": {"providerModelRules": [], "manualProviderModelRules": []}}});
            root["config"]["modelConfigRules"][section] = json!([rule]);
            write_file(&path, root.to_string());
            let snapshot = zcode_editor_snapshot(&home, &models).unwrap();
            let cfg = &snapshot.models[0].configuration;
            assert_eq!(cfg.context_window, Some(500_000));
            let expected_levels = match reasoning.as_ref() {
                None => models[0].reasoning_levels.clone(),
                Some(v) => v.get("values").and_then(Value::as_array)
                    .map(|vs| vs.iter().filter_map(Value::as_str).map(String::from).collect())
                    .unwrap_or_default(),
            };
            assert_eq!(cfg.reasoning_levels, expected_levels);
            if expected_levels.is_empty() {
                assert_eq!(cfg.reasoning_map, None);
            } else if reasoning.is_some() {
                assert_eq!(cfg.reasoning_map.as_deref(), Some("native-map"));
            }
            let saved = save_zcode_editor(&home, &models, ZCodeCatalogEditorSaveRequest { models: snapshot.models, model_order: snapshot.model_order }).unwrap();
            let persisted = read_json(&path);
            let spec = &zcode_rule(&persisted, section, "custom-model")["config"]["optionSpecs"];
            if !expected_levels.is_empty() {
                assert_eq!(saved.models[0].configuration.reasoning_levels, expected_levels);
                assert_eq!(spec["reasoningLevel"]["values"], json!(expected_levels));
            } else if section == "manualProviderModelRules" {
                assert_eq!(spec["reasoningLevel"]["values"], json!(crate::zcode::ZCODE_MANUAL_REASONING_LEVELS_FALLBACK));
            } else {
                assert!(spec.get("reasoningLevel").is_none());
                assert_eq!(saved.models[0].configuration.reasoning_levels, models[0].reasoning_levels);
            }
            assert_eq!(saved.models[0].configuration.context_window, Some(500_000));
        }
    }
}

#[test]
fn zcode_fixture_manual_rules_reasoning_and_restore() {
    let original_val = parse_json(ZCODE_FIXTURE);

    // Runtime reasoning merge, legacy map upgrade, update & restore.
    let mut models = vec![model_opt("custom-alias").ctx(None), model_opt("unknown-model").ctx(None), model_opt("gpt-manual").ctx(None)];
    let runtime = codex_catalog::parse_runtime_models(&json!({"models": [
        {"slug": "custom-alias", "supported_reasoning_levels": [{"effort": "low"}, "medium", {"effort": " HIGH "}, "high", "xhigh", "invalid"]},
        {"slug": "gpt-manual", "supported_reasoning_levels": ["low", "high", "xhigh"]}
    ]})).unwrap();
    codex_catalog::merge_zcode_reasoning_levels(&mut models, &runtime);
    let (rendered, value) = zcode_cfg(Some(ZCODE_FIXTURE), BASE_V1, "custom-alias", &models);
    let alias_rule = zcode_rule(&value, "providerModelRules", "custom-alias");
    assert_eq!(alias_rule["config"]["optionSpecs"]["reasoningLevel"]["values"], json!(["low", "medium", "high", "xhigh"]));
    assert_eq!(alias_rule["config"]["optionSpecs"]["reasoningLevel"]["map"], "reasoningLevel == \"none\" || reasoningLevel == \"disabled\" ? {\"thinking\": {\"type\": \"disabled\"}} : {\"thinking\": {\"type\": \"adaptive\"}, \"output_config\": {\"effort\": reasoningLevel}}");
    let unknown = zcode_rule(&value, "providerModelRules", "unknown-model");
    assert_eq!(unknown["config"]["properties"]["inputFormat"]["supportsImage"], true);
    assert!(unknown["config"].get("optionSpecs").is_none());
    assert_eq!(value["config"]["modelConfigRules"]["manualProviderModelRules"], original_val["config"]["modelConfigRules"]["manualProviderModelRules"]);
    assert_eq!(zcode_cfg(Some(&rendered), BASE_V1, "custom-alias", &models).0, rendered);

    let mut legacy = value.clone();
    legacy["config"]["modelConfigRules"]["providerModelRules"].as_array_mut().unwrap()
        .iter_mut().find(|r| r["modelId"] == "custom-alias").unwrap()["config"]["optionSpecs"]["reasoningLevel"]["map"] =
        json!("reasoningLevel == \"none\" ? {\"thinking\": {\"type\": \"disabled\"}} : {\"thinking\": {\"type\": \"adaptive\"}, \"output_config\": {\"effort\": reasoningLevel}}");
    assert_eq!(zcode_cfg(Some(&legacy.to_string()), BASE_V1, "custom-alias", &models).0, rendered);
    models[0].reasoning_levels = strs(&["low", "high"]);
    let (_, updated) = zcode_cfg(Some(&rendered), BASE_V1, "custom-alias", &models);
    assert_eq!(zcode_rule(&updated, "providerModelRules", "custom-alias")["config"]["optionSpecs"]["reasoningLevel"]["values"], json!(["low", "high"]));
    let restored = build_restored_zcode_provider_config(&rendered, Some(ZCODE_FIXTURE)).unwrap().unwrap();
    assert_eq!(parse_json(&restored), original_val);

    // Manual rules preserved + reject unknown schemaVersion.
    let manual_only = json!({"schemaVersion": 1, "config": {
        "providerConfigRules": {"providerRules": []},
        "modelConfigRules": {"providerModelRules": [], "manualProviderModelRules": original_val["config"]["modelConfigRules"]["manualProviderModelRules"]}
    }}).to_string();
    let (_, mval) = zcode_cfg(Some(&manual_only), BASE_V1, "gpt-manual", &[model_opt("gpt-manual"), model_opt("without-context").ctx(None)]);
    let prules = mval["config"]["modelConfigRules"]["providerModelRules"].as_array().unwrap();
    assert_eq!(prules.len(), 1);
    assert_eq!(prules[0]["modelId"], "without-context");
    assert_eq!(prules[0]["config"]["properties"]["inputFormat"]["supportsImage"], true);
    assert_eq!(mval["config"]["modelConfigRules"]["manualProviderModelRules"][0]["config"]["properties"]["inputFormat"]["supportsImage"], true);
    assert_eq!(mval["config"]["modelConfigRules"]["manualProviderModelRules"][0]["config"]["properties"]["contextWindow"], 200_000);
    assert!(build_zcode_agent_config(Some(r#"{"schemaVersion":2,"config":{}}"#), BASE_V1, DEFAULT_API_KEY, "gpt-manual", &test_agent_models(&["gpt-manual"])).is_err());

    // Without runtime context, required manual fields stay intact and idempotent.
    let no_ctx = vec![model_opt("gpt-manual").ctx(None), model_opt("gpt-test").ctx(None)];
    let (no_ctx_raw, no_ctx_val) = zcode_cfg(Some(ZCODE_FIXTURE), BASE_V1, "gpt-manual", &no_ctx);
    assert_eq!(no_ctx_val["config"]["modelConfigRules"]["manualProviderModelRules"], original_val["config"]["modelConfigRules"]["manualProviderModelRules"]);
    assert_eq!(no_ctx_val["config"]["defaultModelSelection"], original_val["config"]["defaultModelSelection"]);
    let smart = &no_ctx_val["config"]["modelConfigRules"]["providerModelRules"][1];
    assert!(smart["config"]["properties"].get("contextWindow").is_none());
    assert_eq!(smart["config"]["properties"]["supportsToolCall"], true);
    assert_eq!(zcode_cfg(Some(&no_ctx_raw), BASE_V1, "gpt-manual", &no_ctx).0, no_ctx_raw);

    // Updating manual context preserves native options and restore keeps user edits to other providers.
    let (_, mut ctx_val) = zcode_cfg(Some(ZCODE_FIXTURE), BASE_V1, "gpt-manual", &[model_opt("gpt-manual").ctx(Some(372_000)), model_opt("gpt-test")]);
    let mut expected_manual = original_val["config"]["modelConfigRules"]["manualProviderModelRules"].clone();
    expected_manual[0]["config"]["properties"]["contextWindow"] = json!(372_000);
    assert_eq!(ctx_val["config"]["modelConfigRules"]["manualProviderModelRules"], expected_manual);
    assert_eq!(ctx_val["config"]["defaultModelSelection"], original_val["config"]["defaultModelSelection"]);
    assert_eq!(ctx_val["config"]["providerConfigRules"]["providerRules"][0], original_val["config"]["providerConfigRules"]["providerRules"][0]);
    assert_eq!(ctx_val["config"]["providerConfigRules"]["providerRules"][1]["config"]["api"]["headers"], original_val["config"]["providerConfigRules"]["providerRules"][1]["config"]["api"]["headers"]);
    ctx_val["config"]["providerConfigRules"]["providerRules"][0]["providerName"] = json!("Renamed in ZCode");
    let restored2 = parse_json(&build_restored_zcode_provider_config(&ctx_val.to_string(), Some(ZCODE_FIXTURE)).unwrap().unwrap());
    let mut expected_restored = original_val;
    expected_restored["config"]["providerConfigRules"]["providerRules"][0]["providerName"] = json!("Renamed in ZCode");
    assert_eq!(restored2, expected_restored);
}

#[test]
fn kimi_grok_openclaw_and_hermes_configs_and_restore() {
    use toml_edit::{value as tv, DocumentMut as Doc};

    let home = TestHome::new("kimi-grok-configs");
    let models = vec![model_opt("gpt-test").ctx(Some(1_048_576)), model_opt("deepseek-test").ctx(Some(131_072))];

    let kimi_raw = build_kimi_code_agent_config(
        Some("theme = \"dark\"\n\n[providers.other]\ntype = \"openai\"\nbase_url = \"https://example.com/v1\"\n\n[models.\"other/model\"]\nprovider = \"other\"\nmodel = \"model\"\n"),
        BASE_V1, DEFAULT_API_KEY, "gpt-test", &models,
    ).unwrap();
    let kimi_path = home.write(".kimi-code/config.toml", &kimi_raw);
    let kv = toml_val(&kimi_raw);
    assert_eq!(kv["theme"].as_str(), Some("dark"));
    assert_eq!(kv["providers"]["other"]["base_url"].as_str(), Some("https://example.com/v1"));
    assert_eq!(kv["default_model"].as_str(), Some("cpa-gui/gpt-test"));
    assert_eq!(kv["providers"][MANAGED_AGENT_PROVIDER_ID]["type"].as_str(), Some("openai"));
    assert_eq!(kv["providers"][MANAGED_AGENT_PROVIDER_ID]["base_url"].as_str(), Some(BASE_V1));
    assert_eq!(kv["models"]["cpa-gui/gpt-test"]["capabilities"].as_array().unwrap()[0].as_str(), Some("tool_use"));
    assert_eq!(kv["models"]["cpa-gui/gpt-test"]["max_context_size"].as_integer(), Some(1_048_576));
    assert_eq!(kv["models"]["cpa-gui/deepseek-test"]["max_context_size"].as_integer(), Some(131_072));
    assert_eq!(inspect_kimi_code_agent_config(&kimi_path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("gpt-test".into())));

    let grok_raw = build_grok_build_agent_config(
        Some("theme = \"dark\"\n\n[models]\ndefault = \"other\"\n\n[model.other]\nmodel = \"other-model\"\nbase_url = \"https://example.com/v1\"\napi_key = \"other-key\"\n"),
        BASE_V1, DEFAULT_API_KEY, "gpt-test", &models,
    ).unwrap();
    let grok_path = home.write(".grok/config.toml", &grok_raw);
    let gv = toml_val(&grok_raw);
    assert_eq!(gv["theme"].as_str(), Some("dark"));
    assert_eq!(gv["model"]["other"]["model"].as_str(), Some("other-model"));
    assert_eq!(gv["models"]["default"].as_str(), Some("cpa-gui/gpt-test"));
    assert_eq!(gv["model"]["cpa-gui/gpt-test"]["base_url"].as_str(), Some(BASE_V1));
    assert_eq!(gv["model"]["cpa-gui/gpt-test"]["api_backend"].as_str(), Some("chat_completions"));
    assert_eq!(gv["model"]["cpa-gui/gpt-test"]["context_window"].as_integer(), Some(1_048_576));
    assert_eq!(gv["model"]["cpa-gui/deepseek-test"]["context_window"].as_integer(), Some(131_072));
    assert_eq!(inspect_grok_build_agent_config(&grok_path, 8317, DEFAULT_API_KEY).unwrap(), (true, Some("gpt-test".into())));

    let restore_models = test_agent_models(&["gpt-test", "deepseek-test"]);
    let kimi_orig = "default_model = \"cpa-gui/original\"\n\n[providers.cpa-gui]\ntype = \"openai_responses\"\nbase_url = \"https://original.example/v1\"\napi_key = \"original-key\"\n\n[models.\"cpa-gui/original\"]\nprovider = \"cpa-gui\"\nmodel = \"original\"\n";
    let mut kimi_rt = build_kimi_code_agent_config(Some(kimi_orig), BASE_V1, DEFAULT_API_KEY, "gpt-test", &restore_models).unwrap().parse::<Doc>().unwrap();
    kimi_rt.as_table_mut().insert("runtime_added", tv(true));
    kimi_rt["providers"][MANAGED_AGENT_PROVIDER_ID].as_table_mut().unwrap().insert("runtime_custom", tv("keep"));
    let kr = toml_val(&build_restored_kimi_code_config(&kimi_rt.to_string(), Some(kimi_orig)).unwrap().unwrap());
    assert_eq!(kr["default_model"].as_str(), Some("cpa-gui/original"));
    assert_eq!(kr["runtime_added"].as_bool(), Some(true));
    assert_eq!(kr["providers"][MANAGED_AGENT_PROVIDER_ID]["type"].as_str(), Some("openai_responses"));
    assert_eq!(kr["providers"][MANAGED_AGENT_PROVIDER_ID]["runtime_custom"].as_str(), Some("keep"));
    assert!(kr["models"].get("cpa-gui/gpt-test").is_none());
    assert_eq!(kr["models"]["cpa-gui/original"]["model"].as_str(), Some("original"));

    let grok_orig = "[models]\ndefault = \"cpa-gui/original\"\n\n[model.\"cpa-gui/original\"]\nmodel = \"original\"\nbase_url = \"https://original.example/v1\"\napi_key = \"original-key\"\n";
    let mut grok_rt = build_grok_build_agent_config(Some(grok_orig), BASE_V1, DEFAULT_API_KEY, "gpt-test", &restore_models).unwrap().parse::<Doc>().unwrap();
    grok_rt.as_table_mut().insert("runtime_added", tv(true));
    let gr = toml_val(&build_restored_grok_build_config(&grok_rt.to_string(), Some(grok_orig)).unwrap().unwrap());
    assert_eq!(gr["models"]["default"].as_str(), Some("cpa-gui/original"));
    assert_eq!(gr["runtime_added"].as_bool(), Some(true));
    assert!(gr["model"].get("cpa-gui/gpt-test").is_none());
    assert_eq!(gr["model"]["cpa-gui/original"]["base_url"].as_str(), Some("https://original.example/v1"));

    // OpenClaw JSON5 + comments + maxTokens preservation.
    let mut oc_models = test_agent_models(&["gpt-test", "deepseek-test"]);
    oc_models[0].input_modalities = Some(strs(&["text", "image"]));
    oc_models[0].harness_metadata = Some(json!({"maxTokens": 65536}));
    oc_models[1].harness_metadata = Some(json!({"maxTokens": 32768}));
    let oc_raw = build_openclaw_agent_config(
        Some("// keep this comment\n{ theme: 'dark', models: { mode: 'merge', providers: { 'cpa-gui': { custom: 'keep', models: [{ id: 'deepseek-test', maxTokens: 16384 }] } } } }"),
        BASE_V1, DEFAULT_API_KEY, "gpt-test", &oc_models,
    ).unwrap();
    let ocv: Value = json5::from_str(&oc_raw).unwrap();
    assert!(oc_raw.contains("// keep this comment"));
    assert_eq!(ocv["theme"], "dark");
    assert_eq!(ocv["models"]["providers"][MANAGED_AGENT_PROVIDER_ID]["custom"], "keep");
    assert_eq!(ocv["models"]["providers"][MANAGED_AGENT_PROVIDER_ID]["api"], "openai-completions");
    assert_eq!(ocv["agents"]["defaults"]["model"]["primary"], "cpa-gui/gpt-test");
    let oc_list = ocv["models"]["providers"][MANAGED_AGENT_PROVIDER_ID]["models"].as_array().unwrap();
    assert_eq!(oc_list.len(), 2);
    assert_eq!(oc_list[0]["input"], json!(["text", "image"]));
    assert_eq!(oc_list[0]["maxTokens"], 65536);
    assert!(oc_list[1].get("input").is_none());
    assert_eq!(oc_list[1]["maxTokens"], 16384);
    assert!(ocv["agents"]["defaults"]["models"]["cpa-gui/gpt-test"].is_object());
    assert!(ocv["agents"]["defaults"]["models"]["cpa-gui/deepseek-test"].is_object());

    // Hermes YAML + comments + dedupe.
    let hermes_raw = build_hermes_agent_config(
        Some("# keep this comment\ntheme: dark\ncustom_providers:\n  - name: other\n    base_url: https://example.com\n  - name: cpa-gui\n    custom: keep\n  - name: cpa-gui\n    duplicate: true\n  - broken: true\n"),
        BASE_V1, DEFAULT_API_KEY, "gpt-test", &restore_models,
    ).unwrap();
    let hv = yaml_val(&hermes_raw);
    let providers = hv["custom_providers"].as_sequence().unwrap();
    let hmanaged = providers.iter().find(|p| p["name"].as_str() == Some(MANAGED_AGENT_PROVIDER_ID)).unwrap();
    assert_eq!(hv["theme"].as_str(), Some("dark"));
    assert!(hermes_raw.contains("# keep this comment"));
    assert_eq!(providers.len(), 2);
    assert_eq!(hmanaged["custom"].as_str(), Some("keep"));
    assert!(hmanaged.get("duplicate").is_none());
    assert_eq!(hmanaged["api_mode"].as_str(), Some("chat_completions"));
    assert_eq!(hmanaged["model"].as_str(), Some("gpt-test"));
    assert!(hmanaged["models"]["gpt-test"].is_mapping() && hmanaged["models"]["deepseek-test"].is_mapping());
    assert_eq!(hv["model"]["provider"].as_str(), Some(MANAGED_AGENT_PROVIDER_ID));
}

#[test]
fn agent_model_list_parser_exposes_aliases_and_rejects_bad_shape() {
    let models = parse_agent_model_options(&json!({
        "object": "list",
        "data": [
            {"id": "gpt-5", "display_name": "GPT 5", "context_length": 272000},
            {"name": "claude-sonnet", "alias": "claude-sonnet-xhigh", "fork": true, "contextLength": "1000000"},
            {"name": "hidden-original", "alias": "visible-alias", "ContextLength": 128000},
            "deepseek-chat",
            {"id": "GPT-5"},
            {"id": ""}
        ]
    })).unwrap();
    assert_eq!(models, vec![
        model_opt("gpt-5").alias("GPT 5", false).ctx(Some(272_000)),
        model_opt("claude-sonnet").ctx(Some(1_000_000)),
        model_opt("claude-sonnet-xhigh").alias("claude-sonnet", true).ctx(Some(1_000_000)),
        model_opt("visible-alias").alias("hidden-original", true).ctx(Some(128_000)),
        model_opt("deepseek-chat").ctx(None),
    ]);
    assert!(parse_agent_model_options(&json!({"data": null})).is_err());

    let mut yaml_models = test_agent_models(&["gpt-original", "gpt-high", "claude-opus-5", "oauth-original", "oauth-fast"]);
    mark_configured_agent_model_aliases(&mut yaml_models, "codex-api-key:\n  - api-key: test\n    models:\n      - name: gpt-original\n      - name: gpt-original\n        alias: gpt-high\n      - name: gpt-original\n        alias: claude-opus-5\noauth-model-alias:\n  codex:\n    - name: oauth-original\n      alias: oauth-fast\n      fork: true\n").unwrap();
    let find = |n: &str| yaml_models.iter().find(|m| m.name == n).unwrap();
    assert!(!find("gpt-original").is_alias);
    for (name, target) in [("gpt-high", "gpt-original"), ("claude-opus-5", "gpt-original"), ("oauth-fast", "oauth-original")] {
        assert_eq!((find(name).is_alias, find(name).alias.as_deref()), (true, Some(target)));
    }
}

#[tokio::test]
async fn codex_configuration_uses_public_v1_model_ids_for_selection_and_files() {
    let (port, server) = spawn_mock_http(3, |path, req| match path {
        "/v1/models" => {
            assert!(req.to_lowercase().contains("authorization: bearer public-test-key\r\n"));
            ("200 OK", r#"{"data":[{"id":"public-model","alias":"not-an-id","slug":"not-public"},{"id":"another-model"}]}"#)
        }
        p if p.starts_with("/v1/models?client_version=") => {
            assert!(req.to_lowercase().contains("authorization: bearer public-test-key\r\n"));
            ("200 OK", r#"{"models":[{"id":"public-model","context_window":1048576,"supported_reasoning_levels":["low","medium","high"],"default_reasoning_level":"medium"},{"id":"client-only-model","context_window":1048576}]}"#)
        }
        "/v8/management/config.yaml" => (
            "200 OK",
            "config-version: 8\napi-keys:\n  codex:\n    - name: test-provider\n      models:\n        - name: another-model\n          max-context-length: 64000\n      keys: [{api-key: upstream-test-key}]\n",
        ),
        other => panic!("unexpected path: {other}"),
    });
    let prepared = fetch_prepared_agent_models(AgentClient::Codex, &test_gui_config(port, "public-test-key")).await.unwrap();
    let paths = server.join().unwrap();
    assert!(paths.iter().any(|p| p == "/v1/models"));
    assert!(paths.iter().any(|p| p.starts_with("/v1/models?client_version=")));
    assert!(paths.iter().any(|p| p == "/v8/management/config.yaml"));

    let mut ids: Vec<_> = prepared.models.iter().map(|m| m.name.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["another-model", "public-model"]);
    let catalog = parse_json(prepared.codex_catalog.as_deref().unwrap());
    let mut written: Vec<_> = catalog["models"].as_array().unwrap().iter().map(|m| m["slug"].as_str().unwrap()).collect();
    written.sort();
    assert_eq!(ids, written);
    let find_slug = |s: &str| catalog["models"].as_array().unwrap().iter().find(|m| m["slug"] == s).unwrap();
    let pm = find_slug("public-model");
    assert_eq!((&pm["context_window"], &pm["max_context_window"], &pm["default_reasoning_level"]), (&json!(1_048_576), &json!(1_048_576), &json!("medium")));
    assert_eq!(pm["supported_reasoning_levels"].as_array().unwrap().len(), 3);
    let cm = find_slug("another-model");
    assert_eq!((&cm["context_window"], &cm["max_context_window"]), (&json!(64_000), &json!(64_000)));

    let home = TestHome::new("codex-manual-catalog-refresh");
    apply_agent_configuration(
        AgentClient::Codex, &home, port, "public-test-key", "public-model",
        &test_agent_models(&["public-model", "stale-model"]),
        Some(&test_codex_models(&["public-model", "stale-model"])),
    ).unwrap();
    assert!(sync_codex_model_catalog_if_configured(&home, port, "public-test-key", &prepared.models, prepared.codex_catalog.as_deref().unwrap()).unwrap());
    assert_eq!(read_json(codex_model_catalog_path(&home)), catalog);
    assert!(!sync_codex_model_catalog_if_configured(&home, port, "public-test-key", &prepared.models, prepared.codex_catalog.as_deref().unwrap()).unwrap());
}

#[test]
fn omp_configuration_migration_rotation_and_removal() {
    let home = TestHome::new("omp-provider");
    let models = build_omp_models_config(Some("providers:\n  other:\n    baseUrl: https://example.test/v1\n    apiKey: KEEP_OTHER\n"), BASE_V1, "secret-value").unwrap();
    let settings = build_omp_settings_config(Some("shellPath: E:/software/toolchain/w64devkit/bin/bash.exe\nmodelRoles:\n  tiny: local/lfm2.5-230m\n"), "gpt-test").unwrap();
    let (mv, sv) = (yaml_val(&models), yaml_val(&settings));
    let prov = &mv["providers"]["easy-cliproxyapi"];
    assert_eq!(prov["baseUrl"].as_str(), Some(BASE_V1));
    assert_eq!(prov["apiKey"].as_str(), Some("secret-value"));
    assert_eq!(prov["api"].as_str(), Some("openai-responses"));
    assert_eq!(prov["discovery"]["type"].as_str(), Some("openai-models-list"));
    assert!(prov.get("models").is_none());
    assert_eq!(mv["providers"]["other"]["apiKey"].as_str(), Some("KEEP_OTHER"));
    assert_eq!(sv["shellPath"].as_str(), Some("E:/software/toolchain/w64devkit/bin/bash.exe"));
    assert_eq!(sv["modelRoles"]["tiny"].as_str(), Some("local/lfm2.5-230m"));
    assert_eq!(sv["modelRoles"]["default"].as_str(), Some("easy-cliproxyapi/gpt-test"));

    let paths = agent_config_paths(AgentClient::Omp, &home);
    write_file(&paths[0], &models);
    write_file(&paths[1], &settings);
    assert_eq!(inspect_omp_agent_config(&paths, 8317, "secret-value").unwrap(), (true, Some("gpt-test".into())));
    assert!(omp_has_managed_marker(&paths).unwrap());
    for (p, bytes) in prepare_omp_managed_removal(&paths).unwrap() {
        write_file(&p, bytes.unwrap_or_default());
    }
    let (rm, rs) = (read_text(&paths[0]), read_text(&paths[1]));
    assert!(!rm.contains("easy-cliproxyapi") && rm.contains("KEEP_OTHER"));
    assert!(!rs.contains("easy-cliproxyapi") && rs.contains("shellPath") && rs.contains("local/lfm2.5-230m"));

    // Legacy env credential migration & restore.
    let original = "providers:\n  other:\n    apiKey: KEEP_OTHER\n  easy-cliproxyapi:\n    baseUrl: http://127.0.0.1:8317/v1\n    apiKey: EASYCLIPROXYAPI_API_KEY\n    api: openai-responses\n    discovery:\n      type: openai-models-list\n";
    write_file(&paths[0], original);
    write_file(&paths[1], build_omp_settings_config(None, "gpt-test").unwrap());
    let (configured, model) = inspect_omp_agent_config(&paths, 8317, "test-cpa-key").unwrap();
    assert_eq!((configured, model.as_deref()), (false, Some("gpt-test")));
    assert_eq!(agent_connection_state(configured, true, omp_has_managed_marker(&paths)), "needs-update");
    let updated = build_omp_models_config(Some(original), BASE_V1, "test-cpa-key").unwrap();
    write_file(&paths[0], &updated);
    assert!(inspect_omp_agent_config(&paths, 8317, "test-cpa-key").unwrap().0);
    assert!(!updated.contains("EASYCLIPROXYAPI_API_KEY") && updated.contains("KEEP_OTHER"));
    assert_eq!(build_omp_models_config(Some(&updated), BASE_V1, "test-cpa-key").unwrap(), updated);
    assert_eq!(yaml_val(&build_restored_omp_models(&updated, Some(original)).unwrap().unwrap()), yaml_val(original));

    // Credential rotation and YAML-sensitive keys.
    let mut rot = build_omp_models_config(None, BASE_V1, "old-test-key").unwrap();
    write_file(&paths[0], &rot);
    assert!(!inspect_omp_agent_config(&paths, 8317, "new-test-key").unwrap().0);
    for key in ["new-test-key", "test: key # with 'quotes' and \"double quotes\"", "true", "0123"] {
        rot = build_omp_models_config(Some(&rot), BASE_V1, key).unwrap();
        write_file(&paths[0], &rot);
        assert!(inspect_omp_agent_config(&paths, 8317, key).unwrap().0);
        assert!(!inspect_omp_agent_config(&paths, 8318, key).unwrap().0);
    }
}

#[test]
#[ignore = "requires an isolated live-test directory containing cpa-core/config.yaml"]
fn export_omp_live_configuration() {
    let root = PathBuf::from(env::var("EZCPA_OMP_LIVE_ROOT").expect("isolated test directory"));
    let config = yaml_val(&read_text(root.join("cpa-core/config.yaml")));
    let port = config["server"]["port"].as_u64().expect("test port") as u16;
    assert_eq!(port, 8320);
    let key = config["access"]["api-keys"][0].as_str().expect("configured test key");
    let rendered = build_omp_models_config(None, &format!("http://127.0.0.1:{port}/v1"), key).unwrap();
    write_file(root.join("omp-agent/models.yml"), rendered);
}

#[test]
fn agent_client_capabilities_context_windows_and_probes() {
    for client in [AgentClient::OpenCode, AgentClient::KimiCode, AgentClient::GrokBuild, AgentClient::ZCode] {
        assert!(agent_uses_cpa_runtime_context_windows(client));
    }
    for client in [AgentClient::ClaudeCode, AgentClient::ClaudeDesktop, AgentClient::Codex, AgentClient::OpenClaw, AgentClient::Hermes, AgentClient::DeepSeekHarness, AgentClient::Omp] {
        assert!(!agent_uses_cpa_runtime_context_windows(client));
    }
    for (client, expected) in [
        (AgentClient::ClaudeDesktop, false), (AgentClient::ZCode, false),
        (AgentClient::ClaudeCode, true), (AgentClient::Codex, true),
    ] {
        assert_eq!(should_probe_primary_agent_executable_version(client), expected);
    }
}

#[test]
fn deepseek_harness_settings_credentials_removal_and_inspection() {
    let existing = "# keep this comment\nui-onboarding:\n  welcomeNoticeVersion: 3\nllm-pi-ai:\n  providers:\n    existing:\n      api: openai-completions\n      baseURL: https://example.invalid/v1\nagent-default-model:\n  provider: existing\n  model: old-model\n  reasoningEffort: high\n";
    let models = vec![
        model_opt("gpt-selected").alias("Selected Model", false).ctx(Some(272_000)),
        model_opt("gpt-other").ctx(None),
    ];
    let rendered = build_deepseek_harness_settings(Some(existing), BASE_V1, "gpt-selected", &models).unwrap();
    let v = yaml_val(&rendered);
    assert!(rendered.contains("# keep this comment"));
    assert_eq!(v["ui-onboarding"]["welcomeNoticeVersion"].as_u64(), Some(3));
    assert_eq!(v["llm-pi-ai"]["providers"]["existing"]["baseURL"].as_str(), Some("https://example.invalid/v1"));
    let prov = &v["llm-pi-ai"]["providers"][DEEPSEEK_HARNESS_PROVIDER_ID];
    assert_eq!(prov["apiKeyEnv"].as_str(), Some(DEEPSEEK_HARNESS_CREDENTIAL));
    assert_eq!(prov["api"].as_str(), Some("openai-completions"));
    assert_eq!(prov["baseURL"].as_str(), Some(BASE_V1));
    assert_eq!(prov["models"][0]["id"].as_str(), Some("gpt-selected"));
    assert_eq!(prov["models"][0]["name"].as_str(), Some("Selected Model"));
    assert_eq!(prov["models"][0]["contextWindow"].as_u64(), Some(272_000));
    assert_eq!(prov["models"][1]["id"].as_str(), Some("gpt-other"));
    assert_eq!(v["agent-default-model"]["provider"].as_str(), Some(DEEPSEEK_HARNESS_PROVIDER_ID));
    assert_eq!(v["agent-default-model"]["model"].as_str(), Some("gpt-selected"));
    assert!(v["agent-default-model"].get("reasoningEffort").is_none());

    // Credentials preserve entries, reject flat layout, repair misplaced managed key.
    let creds = build_deepseek_harness_credentials(
        Some("# existing key\nversion: 1\nrefs:\n  OTHER_API_KEY: other-secret\nrecords:\n  plugin/account:\n    kind: api-key\n    key: record-secret\n"),
        "cpa-secret",
    ).unwrap();
    let cv = yaml_val(&creds);
    assert!(creds.contains("# existing key"));
    assert_eq!(cv["version"].as_u64(), Some(1));
    assert_eq!(cv["refs"]["OTHER_API_KEY"].as_str(), Some("other-secret"));
    assert_eq!(cv["refs"][DEEPSEEK_HARNESS_CREDENTIAL].as_str(), Some("cpa-secret"));
    assert_eq!(cv["records"]["plugin/account"]["key"].as_str(), Some("record-secret"));
    assert!(cv.get(DEEPSEEK_HARNESS_CREDENTIAL).is_none());

    let flat_err = build_deepseek_harness_credentials(Some("# legacy flat layout\nOTHER_API_KEY: other-secret\n"), "cpa-secret").unwrap_err();
    assert!(flat_err.contains("missing the version field"), "{flat_err}");

    let repaired = yaml_val(&build_deepseek_harness_credentials(
        Some("version: 1\nrefs:\n  OTHER_API_KEY: other-secret\nrecords: {}\nEASYCLIPROXYAPI_API_KEY: misplaced-secret\n"),
        "cpa-secret",
    ).unwrap());
    assert_eq!(repaired["refs"][DEEPSEEK_HARNESS_CREDENTIAL].as_str(), Some("cpa-secret"));
    assert!(repaired.get(DEEPSEEK_HARNESS_CREDENTIAL).is_none());

    // Removal preserves other versioned credentials and deletes semantically empty credentials file.
    let home = TestHome::new("deepseek-harness");
    let paths = vec![home.join("settings.yaml"), home.join(".credentials.yaml")];
    write_file(&paths[1], "version: 1\nrefs:\n  OTHER_API_KEY: other-secret\n  EASYCLIPROXYAPI_API_KEY: cpa-secret\nrecords:\n  plugin/account:\n    kind: api-key\n    key: record-secret\n");
    assert_eq!(remove_agent_managed_configuration(AgentClient::DeepSeekHarness, &paths).unwrap(), vec![path_to_string(&paths[1])]);
    let rem = yaml_val(&read_text(&paths[1]));
    assert_eq!(rem["version"].as_u64(), Some(1));
    assert_eq!(rem["refs"]["OTHER_API_KEY"].as_str(), Some("other-secret"));
    assert!(rem["refs"].get(DEEPSEEK_HARNESS_CREDENTIAL).is_none());
    assert_eq!(rem["records"]["plugin/account"]["key"].as_str(), Some("record-secret"));

    write_file(&paths[1], build_deepseek_harness_credentials(None, "cpa-secret").unwrap());
    assert_eq!(remove_agent_managed_configuration(AgentClient::DeepSeekHarness, &paths).unwrap(), vec![path_to_string(&paths[1])]);
    assert!(!paths[1].exists());

    // Inspection requires managed route selection, matching credential, and valid layout.
    write_file(&paths[0], build_deepseek_harness_settings(None, BASE_V1, "gpt-test", &test_agent_models(&["gpt-test"])).unwrap());
    write_file(&paths[1], build_deepseek_harness_credentials(None, "agent-key").unwrap());
    assert_eq!(inspect_deepseek_harness_config(&paths, 8317, "agent-key").unwrap(), (true, Some("gpt-test".into())));
    assert!(deepseek_harness_has_managed_marker(&paths).unwrap());
    assert!(!inspect_deepseek_harness_config(&paths, 8317, "different-key").unwrap().0);
    let invalid_creds = render_agent_yaml_mapping_update(Some(&read_text(&paths[1])), "test invalid Harness credentials", |root| {
        root.insert(yaml_key(DEEPSEEK_HARNESS_CREDENTIAL), serde_norway::Value::String("misplaced-key".into()));
        Ok(())
    }).unwrap();
    write_file(&paths[1], invalid_creds);
    assert!(!inspect_deepseek_harness_config(&paths, 8317, "agent-key").unwrap().0);
    assert!(deepseek_harness_has_managed_marker(&paths).unwrap());

    // Profile version comes from installed profile package.json.
    home.write(".dsh/profiles/node_modules/@deepseek-ai/dsh/package.json", r#"{"version":"0.1.0-rc.5"}"#);
    assert_eq!(read_deepseek_harness_profile_version(&home).as_deref(), Some("0.1.0-rc.5"));
}

#[test]
fn claude_desktop_aliases_routes_oauth_and_cleanup() {
    // Role routes only, formatting & idempotency.
    let input = "openai-compatibility:\n  - name: CPA\n    base-url: https://example.com/v1\n    models:\n      - name: gpt-5.6-sol\n";
    let mappings = role_mappings("gpt-5.6-sol", "gpt-5.6-sol", "gpt-5.6-sol", (false, false, false));
    let avail = test_agent_models(&["gpt-5.6-sol"]);
    let rendered = ensure_claude_desktop_model_aliases_in_yaml(input, &mappings, &avail).unwrap();
    let models = yaml_provider_models(&rendered, "openai-compatibility");
    assert_eq!(models.len(), 4);
    for (idx, (id, display)) in [
        (CLAUDE_DESKTOP_OPUS_MODEL_ID, MANAGED_CLAUDE_OPUS_ALIAS_DISPLAY_NAME),
        (CLAUDE_DESKTOP_SONNET_MODEL_ID, MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME),
        (CLAUDE_DESKTOP_HAIKU_MODEL_ID, MANAGED_CLAUDE_HAIKU_ALIAS_DISPLAY_NAME),
    ].into_iter().enumerate() {
        let ident = configured_model_identity(&models[idx + 1]).unwrap();
        assert_eq!((ident.1.as_str(), ident.2.as_deref()), (id, Some(display)));
    }
    assert!(!rendered.contains("models: [{"));
    assert!(models.iter().any(|m| { let i = configured_model_identity(m).unwrap(); i.1 == "gpt-5.6-sol" && i.2.is_none() }));
    assert!(rendered.contains(&format!("\"alias\":\"{CLAUDE_DESKTOP_OPUS_MODEL_ID}\"")));
    assert!(rendered.contains("\"display-name\":\"EasyCLIProxyAPI managed Claude Opus mapping\""));
    assert_eq!(ensure_claude_desktop_model_aliases_in_yaml(&rendered, &mappings, &avail).unwrap(), rendered);

    // Replace legacy -cpa suffixed routes.
    let mut legacy_in = "openai-compatibility:\n  - name: CPA\n    base-url: https://example.com/v1\n    models:\n      - name: upstream-model\n".to_string();
    for (alias, display) in [
        ("claude-opus-5-cpa", MANAGED_CLAUDE_OPUS_ALIAS_DISPLAY_NAME),
        ("claude-sonnet-5-cpa", MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME),
        ("claude-haiku-4-5-cpa", MANAGED_CLAUDE_HAIKU_ALIAS_DISPLAY_NAME),
    ] {
        legacy_in.push_str(&format!("      - name: upstream-model\n        alias: {alias}\n        display-name: {display}\n"));
    }
    let up_map = ClaudeDesktopModelMappings::all("upstream-model");
    let up_models = test_agent_models(&["upstream-model"]);
    let up_rendered = ensure_claude_desktop_model_aliases_in_yaml(&legacy_in, &up_map, &up_models).unwrap();
    let up_val = yaml_val(&up_rendered);
    let up_root = up_val.as_mapping().unwrap();
    for name in ["claude-opus-5", "claude-sonnet-5", "claude-haiku-4-5"] {
        assert_eq!(configured_model_client_identity(up_root, name), Some(("upstream-model".into(), name.into())));
        assert!(configured_model_client_identity(up_root, &format!("{name}-cpa")).is_none());
    }
    assert_eq!(ensure_claude_desktop_model_aliases_in_yaml(&up_rendered, &up_map, &up_models).unwrap(), up_rendered);

    // OAuth channels: codex (including cleanup), claude (no oauth-model-alias), xai.
    let codex_defs = vec![codex_def("gpt-5.6-sol", 372_000)];
    let codex_out = ensure_claude_desktop_model_aliases_with_codex_oauth_in_yaml("port: 8317\n", &mappings, &avail, &codex_defs).unwrap();
    let cv = yaml_val(&codex_out);
    let caliases = yaml_mapping_value(cv.as_mapping().unwrap(), "oauth-model-alias")
        .and_then(serde_norway::Value::as_mapping)
        .and_then(|c| yaml_mapping_value(c, "codex"))
        .and_then(serde_norway::Value::as_sequence).unwrap();
    assert_eq!(caliases.len(), 3);
    assert!(caliases.iter().all(|e| configured_model_identity(e).is_some_and(|(s, _, _)| s == "gpt-5.6-sol")));
    assert!(caliases.iter().all(|e| e.as_mapping().and_then(|m| yaml_mapping_value(m, "fork")) == Some(&serde_norway::Value::Bool(true))));
    assert_eq!(ensure_claude_desktop_model_aliases_with_codex_oauth_in_yaml(&codex_out, &mappings, &avail, &codex_defs).unwrap(), codex_out);
    let cleaned_val = yaml_val(&remove_managed_claude_model_aliases_in_yaml(&codex_out).unwrap());
    let cleaned = cleaned_val.as_mapping().unwrap();
    assert!(yaml_mapping_value(cleaned, "oauth-model-alias").is_none());
    assert_eq!(yaml_mapping_value(cleaned, "port").and_then(serde_norway::Value::as_i64), Some(8317));

    for (channel, model, ctx, expect_aliases) in [
        ("claude", "claude-sonnet-4-6", 200_000, false),
        ("xai", "grok-4", 131_072, true),
    ] {
        let defs = vec![OAuthModelDefinitions { channel: channel.into(), models: vec![codex_def(model, ctx)] }];
        let map = ClaudeDesktopModelMappings::all(model);
        let av = test_agent_models(&[model]);
        let out = ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml("port: 8317\n", &map, &av, &defs).unwrap();
        let val = yaml_val(&out);
        let root = val.as_mapping().unwrap();
        if !expect_aliases {
            assert!(yaml_mapping_value(root, "oauth-model-alias").is_none());
            assert_eq!(ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml(&out, &map, &av, &defs).unwrap(), out);
        } else {
            let aliases = yaml_mapping_value(root, "oauth-model-alias")
                .and_then(serde_norway::Value::as_mapping)
                .and_then(|c| yaml_mapping_value(c, channel))
                .and_then(serde_norway::Value::as_sequence).unwrap();
            assert_eq!(aliases.len(), 3);
            assert!(aliases.iter().all(|e| configured_model_identity(e).is_some_and(|(s, _, _)| s == model)));
            assert!(aliases.iter().all(|e| e.as_mapping().and_then(|m| yaml_mapping_value(m, "fork")) == Some(&serde_norway::Value::Bool(true))));
        }
    }

    // Management alias config changes (oauth-only, mixed, removal).
    let current = "port: 8317\nopenai-compatibility: []\n";
    let oauth_only = "port: 8317\nopenai-compatibility: []\noauth-model-alias:\n  codex:\n    - name: gpt-5.6-sol\n      alias: claude-opus-5\n      fork: true\n";
    let ch = management_alias_config_changes(current, oauth_only).unwrap();
    assert!(!ch.update_config_yaml);
    assert_eq!(ch.oauth_model_aliases, Some(json!({"codex": [{"name": "gpt-5.6-sol", "alias": "claude-opus-5", "fork": true}]})));
    let mixed = oauth_only.replace("openai-compatibility: []", "openai-compatibility:\n  - name: CPA\n    base-url: https://example.com/v1");
    let ch2 = management_alias_config_changes(current, &mixed).unwrap();
    assert!(ch2.update_config_yaml && ch2.oauth_model_aliases.is_some());
    let ch3 = management_alias_config_changes(oauth_only, current).unwrap();
    assert!(!ch3.update_config_yaml && ch3.oauth_model_aliases == Some(json!({})));

    // Flow YAML expansion + selective removal.
    let compact = "# keep this comment\ncodex-api-key: [{api-key: test, models: [{name: gpt-5.6-sol, alias: ''}]}]\ncredential-concurrency: {max-limit: 1000000, cleanup-interval: 5s}\n";
    let expanded = ensure_claude_desktop_model_aliases_in_yaml(compact, &mappings, &avail).unwrap();
    assert!(expanded.starts_with("# keep this comment\n"));
    assert!(!expanded.contains("codex-api-key: [") && !expanded.contains("credential-concurrency: {"));
    assert!(expanded.contains("codex-api-key:\n  - api-key: test\n") && expanded.contains("    models:\n      - name: gpt-5.6-sol\n"));
    let remaining = yaml_provider_models(&remove_managed_claude_model_aliases_in_yaml(&expanded).unwrap(), "codex-api-key");
    assert_eq!(remaining.len(), 1);
    assert_eq!(configured_model_identity(&remaining[0]).unwrap().0, "gpt-5.6-sol");

    // Cleanup preserves user-owned routes (API & OAuth) and adopts legacy aliases.
    for input in [
        format!("codex-api-key:\n  - api-key: test\n    models:\n      - name: user-opus\n        alias: {CLAUDE_DESKTOP_OPUS_MODEL_ID}\n        display-name: User managed route\n      - name: app-sonnet\n        alias: {CLAUDE_DESKTOP_SONNET_MODEL_ID}\n        display-name: {MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME}\n"),
        format!("oauth-model-alias:\n  codex:\n    - name: user-opus\n      alias: {CLAUDE_DESKTOP_OPUS_MODEL_ID}\n      fork: true\n    - name: app-sonnet\n      alias: {CLAUDE_DESKTOP_SONNET_MODEL_ID}\n      fork: true\n      display-name: {MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME}\n"),
    ] {
        let val = yaml_val(&remove_managed_claude_model_aliases_in_yaml(&input).unwrap());
        let root = val.as_mapping().unwrap();
        assert_eq!(configured_model_client_identity(root, CLAUDE_DESKTOP_OPUS_MODEL_ID).unwrap().0, "user-opus");
        assert!(configured_model_client_identity(root, CLAUDE_DESKTOP_SONNET_MODEL_ID).is_none());
    }
    let adopt_in = format!("codex-api-key:\n  - api-key: test\n    models:\n      - name: old-model\n      - name: new-model\n      - name: old-model\n        alias: {CLAUDE_DESKTOP_OPUS_MODEL_ID}\n");
    let adopted = ensure_claude_desktop_model_aliases_in_yaml(&adopt_in, &ClaudeDesktopModelMappings::all("new-model"), &test_agent_models(&["old-model", "new-model"])).unwrap();
    assert_eq!(configured_model_client_identity(yaml_val(&adopted).as_mapping().unwrap(), CLAUDE_DESKTOP_OPUS_MODEL_ID).unwrap().0, "new-model");
    assert!(adopted.contains(MANAGED_CLAUDE_OPUS_ALIAS_DISPLAY_NAME));

    // Selected alias directly with original context & different available models per role.
    let direct_in = "openai-compatibility:\n  - name: CPA\n    base-url: https://example.com/v1\n    models:\n      - name: gpt-original\n      - name: gpt-original\n        alias: gpt-high\n      - name: gpt-original\n        alias: claude-opus-5\n        display-name: EasyCLIProxyAPI managed Claude Opus mapping\n";
    let direct_map = role_mappings("gpt-high", "gpt-high", "gpt-high", (false, true, false));
    let direct_models = vec![model_opt("gpt-original").ctx(Some(1_000_000)), model_opt("gpt-high").alias("gpt-original", true).ctx(Some(128_000))];
    let direct_out = ensure_claude_desktop_model_aliases_in_yaml(direct_in, &direct_map, &direct_models).unwrap();
    let client_models: Vec<_> = yaml_provider_models(&direct_out, "openai-compatibility").iter().filter_map(configured_model_identity).map(|(_, c, _)| c).collect();
    assert_eq!(client_models, vec!["gpt-original", "gpt-high"]);
    let (_, direct_prof) = desktop_profile(None, DEFAULT_API_KEY, "gpt-high", &direct_models, Some(&direct_map));
    assert_eq!(direct_prof["inferenceModels"], json!([{"name": "gpt-high", "anthropicFamilyTier": "sonnet", "isFamilyDefault": true, "supports1m": true, "prefer1m": true}]));

    let multi = test_agent_models(&["gpt-5.6-sol", "deepseek-chat", "gemini-3-pro"]);
    let resolved = resolve_claude_desktop_model_mappings(AgentClient::ClaudeDesktop, &multi, "gpt-5.6-sol", Some(role_mappings("gpt-5.6-sol", "deepseek-chat", "gemini-3-pro", (true, false, true)))).unwrap().unwrap();
    assert_eq!((resolved.opus.as_str(), resolved.sonnet.as_str(), resolved.haiku.as_str(), resolved.opus_1m, resolved.sonnet_1m, resolved.haiku_1m), ("gpt-5.6-sol", "deepseek-chat", "gemini-3-pro", true, false, true));
    assert!(resolve_claude_desktop_model_mappings(AgentClient::ClaudeCode, &multi, "gpt-5.6-sol", None).unwrap().is_none());
}

#[test]
fn version_normalization_command_path_and_probes() {
    assert_eq!(normalize_detected_agent_version("  opencode 1.2.3  ").as_deref(), Some("opencode 1.2.3"));
    assert_eq!(normalize_detected_agent_version("Claude Code v4").as_deref(), Some("Claude Code v4"));
    for bad in ["", "version unknown", "1.2.3\0invalid", &"1".repeat(257)] {
        assert!(normalize_detected_agent_version(bad).is_none());
    }

    let home = TestHome::new("command-path");
    let exe_dir = home.mkdir("node-runtime/bin");
    let path = agent_command_path(&home, &exe_dir.join("pi")).unwrap();
    let dirs: Vec<_> = env::split_paths(&path).collect();
    assert_eq!(dirs.first(), Some(&exe_dir));
    assert!(dirs.contains(&home.join(".local/bin")));
    if let Some(inherited) = env::var_os("PATH") {
        for d in env::split_paths(&inherited) {
            assert!(dirs.contains(&d));
        }
    }

    let vhome = TestHome::new("version-path");
    #[cfg(target_os = "windows")]
    let executable = {
        let exe = vhome.write("node-runtime/bin/pi.cmd", "@echo off\r\nagent-version-helper.cmd\r\n");
        vhome.write("node-runtime/bin/agent-version-helper.cmd", "@echo off\r\necho pi 1.2.3\r\n");
        exe
    };
    #[cfg(not(target_os = "windows"))]
    let executable = {
        let exe = vhome.write_exec("node-runtime/bin/pi", "#!/usr/bin/env sh\nagent-version-helper\n");
        vhome.write_exec("node-runtime/bin/agent-version-helper", "#!/usr/bin/env sh\nprintf 'pi 1.2.3\\n'\n");
        exe
    };
    assert_eq!(read_agent_version(&executable, &vhome).as_deref(), Some("pi 1.2.3"));

    #[cfg(target_os = "windows")]
    let mut fast_cmd = {
        let mut c = Command::new(windows_command_processor());
        c.args(["/D", "/C", "echo agent 1.2.3"]);
        configure_background_command(&mut c);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let mut fast_cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", "printf 'agent 1.2.3\\n'"]);
        c
    };
    let out = command_output_with_timeout(&mut fast_cmd, Duration::from_secs(2)).unwrap().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "agent 1.2.3");

    #[cfg(target_os = "windows")]
    let mut slow_cmd = {
        let mut c = Command::new(windows_powershell_executable());
        c.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 5"]);
        configure_background_command(&mut c);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let mut slow_cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", "sleep 5"]);
        c
    };
    let started = Instant::now();
    assert!(command_output_with_timeout(&mut slow_cmd, Duration::from_millis(100)).unwrap().is_none());
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn codex_empty_models_validation_fable_capability_and_thinking_sources() {
    let prepared = prepare_codex_agent_models(&[]).unwrap();
    assert!(prepared.models.is_empty());
    assert_eq!(parse_json(prepared.codex_catalog.as_deref().unwrap()), json!({"models": []}));

    let models = vec![model_opt("gpt-5.4").alias("GPT 5.4", false).ctx(None)];
    assert_eq!(resolve_available_agent_model(&models, "GPT-5.4").unwrap(), "gpt-5.4");
    assert!(resolve_available_agent_model(&models, "removed-model").is_err());
    assert!(resolve_available_agent_model(&[], "gpt-5.4").is_err());

    let input = "codex-api-key:\n  - name: Codex API\n    api-key: test\n    models:\n      - name: config-only\nopenai-compatibility:\n  - name: DeepSeek\n    base-url: https://api.deepseek.com\n    api-key-entries:\n      - api-key: test\n    models:\n      - name: DeepSeek-Chat\n";
    let defs = parse_codex_model_definitions(&json!({"models": [
        {"id": "gpt-runtime", "thinking": {"levels": ["low", "high"]}},
        {"id": "gpt-built-in-only", "thinking": {"levels": ["low", "high"]}}
    ]})).unwrap();
    let sources = resolved_thinking_alias_sources(input, &defs, &test_agent_models(&["GPT-RUNTIME", "deepseek-chat"])).unwrap();
    let source_models: Vec<_> = sources.iter().map(|s| s.source.model.as_str()).collect();
    assert_eq!(source_models, vec!["DeepSeek-Chat", "gpt-runtime"]);
    assert!(!source_models.contains(&"gpt-built-in-only") && !source_models.contains(&"config-only"));

    // Claude Code fable mapping is independent and round-trips.
    let dir = TestHome::new("fable-mapping");
    let fmodels = test_agent_models(&["route-sonnet", "route-fable"]);
    let mut fm = ClaudeDesktopModelMappings::all("route-sonnet");
    fm.fable = "route-fable".into();
    fm.fable_1m = true;
    fm.startup_model = Some("fable".into());
    let resolved = resolve_claude_code_model_mappings(AgentClient::ClaudeCode, &fmodels, "route-sonnet", Some(fm)).unwrap().unwrap();
    let (rendered, val) = claude_cfg(None, BASE, "test-key", "route-sonnet", &fmodels, Some(&resolved));
    assert_eq!(val["env"]["ANTHROPIC_DEFAULT_FABLE_MODEL"], "route-fable[1m]");
    assert_eq!(val["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"], "route-sonnet");
    assert_eq!(val["model"], "fable");
    let path = dir.write("settings.json", rendered);
    let inspected = inspect_claude_code_model_mappings(&path).unwrap().unwrap();
    assert_eq!((inspected.fable.as_str(), inspected.fable_1m), ("route-fable", true));

    // Default Tauri capability grants app version.
    let perms = parse_json(include_str!("../../../../capabilities/default.json"))["permissions"].as_array().unwrap().clone();
    assert!(perms.iter().any(|e| e.as_str() == Some("core:app:allow-version")));
}

#[test]
fn thinking_alias_prefers_codex_api_key_model_over_same_named_oauth_definition() {
    let input = "codex-api-key:\n  - name: CPA\n    api-key: test\n    models:\n      - name: gpt-5.6-luna\n";
    let defs = parse_codex_model_definitions(&json!({"models": [{"id": "gpt-5.6-luna", "thinking": {"levels": ["low", "high", "xhigh"]}}]})).unwrap();
    let sources = resolved_thinking_alias_sources(input, &defs, &test_agent_models(&["gpt-5.6-luna"])).unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!((sources[0].source.model.as_str(), sources[0].source.kind.as_str()), ("gpt-5.6-luna", "codex-api"));
    assert!(matches!(sources[0].location, ThinkingAliasSourceLocation::ConfigModel { section: "codex-api-key", .. }));
    let rendered = add_model_alias_to_yaml(input, &sources[0], "gpt-5.6-luna-xhigh", "xhigh", false).unwrap();
    assert_eq!(serde_norway::from_str::<Value>(&rendered).unwrap()["codex-api-key"][0]["models"][1]["alias"], "gpt-5.6-luna-xhigh");
    assert!(!rendered.contains("oauth-model-alias"), "{rendered}");
}

#[cfg(target_os = "windows")]
#[test]
fn windows_batch_agent_commands_use_call_without_embedded_quotes() {
    let executable = Path::new(r"C:\工具 目录\opencode.cmd");
    let command = windows_command_for_executable(executable, true);
    let args: Vec<_> = command.get_args().take(3).map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(Path::new(command.get_program()).file_name().and_then(|n| n.to_str()), Some("cmd.exe"));
    assert_eq!(args, strs(&["/D", "/K", "call"]));
    assert_eq!(windows_batch_executable_argument(executable), r#""C:\工具 目录\opencode.cmd""#);
    let batch_args: Vec<_> = windows_command_for_executable(Path::new(r"C:\tools\agent.bat"), false).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!((batch_args[1].as_str(), batch_args[2].as_str()), ("/C", "call"));
    let native = windows_command_for_executable(Path::new(r"C:\tools\agent.exe"), true);
    assert_eq!(native.get_program().to_string_lossy(), r"C:\tools\agent.exe");
    assert_eq!(native.get_args().count(), 0);
}

#[test]
fn reasoning_levels_emitters_opencode_and_harness() {
    let mut models = parse_agent_model_options(&json!({"data": [
        {"id": "reasoning-model", "object": "model", "created": 0, "owned_by": "test"},
        {"id": "plain-model", "object": "model", "created": 0, "owned_by": "test"}
    ]})).unwrap();
    assert!(models.iter().all(|m| m.reasoning_levels.is_empty()));
    let runtime = codex_catalog::parse_runtime_models(&json!({"models": [{"slug": "REASONING-MODEL", "supported_reasoning_levels": [{"effort": "low"}, {"effort": "high"}]}]})).unwrap();
    codex_catalog::merge_runtime_reasoning_levels(&mut models, &runtime);
    assert_eq!(models[0].reasoning_levels, ["low", "high"]);
    assert!(models[1].reasoning_levels.is_empty());

    let wb = parse_workbuddy_config(Some(&build_workbuddy_agent_config(None, BASE_V1, "key", "reasoning-model", &models).unwrap())).unwrap();
    assert_eq!((&wb["models"][0]["name"], &wb["models"][0]["supportsReasoning"], &wb["models"][0]["onlyReasoning"], &wb["models"][0]["reasoning"]["defaultEffort"], &wb["models"][0]["reasoning"]["supportedEfforts"]), (&json!("CPA / reasoning-model"), &json!(true), &json!(true), &json!("high"), &json!(["low", "high"])));

    let oc = opencode_cfg(None, "key", "reasoning-model", &models);
    let oe = &oc["provider"]["cpa-gui"]["models"]["reasoning-model"];
    assert_eq!((&oe["reasoning"], &oe["variants"]["low"]["reasoning_effort"], &oe["variants"]["high"]["reasoning_effort"], &oe["request"]["variant"]), (&json!(true), &json!("low"), &json!("high"), &json!("high")));

    let h = build_deepseek_harness_models(&models, "reasoning-model").unwrap();
    assert_eq!((h[0]["reasoningEfforts"]["low"].as_str(), h[0]["reasoningEfforts"]["high"].as_str()), (Some("low"), Some("high")));
    assert!(h[1].get("reasoningEfforts").is_none());

    // Preserve custom fields & ignore empty levels.
    let levels = strs(&["low", "high"]);
    let mut wb_e = json!({"supportsReasoning": false, "onlyReasoning": false, "reasoning": {"canDisableThinking": true, "defaultEffort": "low", "supportedEfforts": ["low"]}});
    let orig_wb = wb_e.clone();
    let mut oc_e = json!({"reasoning": false, "variants": {"low": {"reasoning_effort": "minimal"}}, "request": {"variant": "low"}});
    let mut h_e = yaml_val("reasoningEfforts:\n  low: minimal\n");
    for _ in 0..2 {
        update_workbuddy_reasoning_fields(&mut wb_e, &levels);
        update_opencode_reasoning_fields(&mut oc_e, &levels);
        update_harness_reasoning_fields(&mut h_e, &levels);
    }
    assert_eq!(wb_e, orig_wb);
    assert_eq!((&oc_e["reasoning"], &oc_e["variants"]["low"]["reasoning_effort"], &oc_e["variants"]["high"]["reasoning_effort"], &oc_e["request"]["variant"]), (&json!(false), &json!("minimal"), &json!("high"), &json!("low")));
    assert_eq!((h_e["reasoningEfforts"]["low"].as_str(), h_e["reasoningEfforts"]["high"].as_str()), (Some("minimal"), Some("high")));
    for orig in [json!({}), wb_e] { let mut e = orig.clone(); update_workbuddy_reasoning_fields(&mut e, &[]); assert_eq!(e, orig); }
    for orig in [json!({}), oc_e] { let mut e = orig.clone(); update_opencode_reasoning_fields(&mut e, &[]); assert_eq!(e, orig); }
    for orig in [serde_norway::Value::Mapping(serde_norway::Mapping::new()), h_e] { let mut e = orig.clone(); update_harness_reasoning_fields(&mut e, &[]); assert_eq!(e, orig); }

    // OpenCode & Harness managed reasoning declarations vs plain models.
    let tiered = vec![model_opt("tc-glm-5.3-flash").ctx(Some(128_000)).reasoning(&["max", "xhigh", "high"])];
    let plain = vec![model_opt("plain-model").ctx(Some(128_000))];
    let o_tiered = &opencode_cfg(None, "key", "tc-glm-5.3-flash", &tiered)["provider"]["cpa-gui"]["models"]["tc-glm-5.3-flash"];
    assert_eq!(o_tiered["reasoning"], true);
    assert!(o_tiered.get("capabilities").is_none());
    for l in ["max", "xhigh", "high"] { assert_eq!(o_tiered["variants"][l]["reasoning_effort"], l); }
    assert_eq!(o_tiered["request"]["variant"], "xhigh");
    let o_plain = &opencode_cfg(None, "key", "plain-model", &plain)["provider"]["cpa-gui"]["models"]["plain-model"];
    assert!(o_plain.get("reasoning").is_none() && o_plain.get("variants").is_none() && o_plain.get("request").is_none());

    let h_tiered = build_deepseek_harness_models(&tiered, "tc-glm-5.3-flash").unwrap();
    assert_eq!(h_tiered[0].get("id").and_then(serde_norway::Value::as_str), Some("tc-glm-5.3-flash"));
    let efforts = h_tiered[0].get("reasoningEfforts").unwrap();
    for l in ["max", "xhigh", "high"] { assert_eq!(efforts.get(l).and_then(serde_norway::Value::as_str), Some(l)); }
    assert!(build_deepseek_harness_models(&plain, "plain-model").unwrap()[0].get("reasoningEfforts").is_none());
}

#[tokio::test]
async fn prepared_reasoning_metadata_uses_the_client_catalog_and_tolerates_optional_failures() {
    for client in [AgentClient::WorkBuddy, AgentClient::OpenCode, AgentClient::DeepSeekHarness] {
        for available in [true, false] {
            if client == AgentClient::WorkBuddy && !available { continue; }
            let count = if client == AgentClient::DeepSeekHarness { 3 } else { 2 };
            let (port, server) = spawn_mock_http(count, move |path, req| match path {
                "/v1/models" => ("200 OK", r#"{"data":[{"id":"reasoning-model","object":"model","created":0,"owned_by":"test"}]}"#),
                "/v1/models?client_version=0.162.1" => {
                    assert!(req.to_ascii_lowercase().contains("authorization: bearer reasoning-test-key\r\n"));
                    if available {
                        ("200 OK", r#"{"models":[{"slug":"REASONING-MODEL","context_window":128000,"supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]}]}"#)
                    } else {
                        ("503 Service Unavailable", r#"{"error":"catalog unavailable"}"#)
                    }
                }
                "/v8/management/config.yaml" => ("200 OK", "config-version: 8\n"),
                other => panic!("unexpected request path: {other}"),
            });
            let prepared = fetch_prepared_agent_models(client, &test_gui_config(port, "reasoning-test-key")).await;
            let paths = server.join().unwrap();
            assert_eq!(paths.iter().filter(|p| p.contains("client_version=")).count(), 1);
            let prepared = prepared.unwrap();
            assert_eq!(prepared.models.len(), 1);
            assert_eq!(prepared.models[0].name, "reasoning-model");
            assert_eq!(prepared.models[0].reasoning_levels, if available { vec!["low", "high"] } else { Vec::new() });
        }
    }
}
