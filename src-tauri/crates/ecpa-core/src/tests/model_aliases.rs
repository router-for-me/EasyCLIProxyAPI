use super::support::*;
use super::*;
use crate::core_config::aliases::normalize_oauth_model_provider;
use crate::management_api::normalize_oauth_request_provider;

fn test_oauth_definition_set(channel: &str, models: &[&str]) -> OAuthModelDefinitions {
    test_oauth_defs_with_levels(channel, models, &[])
}

fn test_oauth_defs_with_levels(channel: &str, models: &[&str], levels: &[&str]) -> OAuthModelDefinitions {
    OAuthModelDefinitions {
        channel: channel.into(),
        models: models.iter().map(|m| CodexModelDefinition {
            id: (*m).into(), display_name: None, description: None, context_window: None,
            reasoning_levels: levels.iter().map(|l| (*l).into()).collect(), supports_tools: None,
        }).collect(),
    }
}

fn test_oauth_thinking_source(channel: &str, model: &str) -> ResolvedThinkingAliasSource {
    let ch = oauth_alias_channel(channel).unwrap();
    ResolvedThinkingAliasSource {
        source: ThinkingAliasSource {
            id: format!("{}:{model}", ch.kind), model: model.into(), display_name: None,
            provider: ch.provider.into(), kind: ch.kind.into(), protocol: ch.protocol.into(),
            reasoning_levels: vec!["low".into(), "high".into()],
        },
        location: ThinkingAliasSourceLocation::Oauth { channel: ch.key.into(), force_mapping: ch.force_mapping },
    }
}

fn yaml_doc(s: &str) -> serde_norway::Value { serde_norway::from_str(s).unwrap() }
fn codex_api_yaml(model: &str) -> String { format!("codex-api-key:\n  - api-key: test\n    base-url: https://example.com/v1\n    models:\n      - name: {model}\n") }
fn codex_entry(src: &str, alias: &str, effort: Option<&str>) -> ThinkingAliasEntry {
    ThinkingAliasEntry {
        position: ModelAliasPosition { section: "oauth-model-alias".into(), provider_index: None, model_index: 0 },
        source_model: src.into(), alias: alias.into(), effort: effort.map(str::to_string),
        provider: "Codex OAuth".into(), kind: "codex-oauth".into(), oauth_channel: Some("codex".into()),
    }
}
fn has_yaml_field(doc: &serde_norway::Value, key: &str, expected: &str) -> bool {
    match doc {
        serde_norway::Value::Mapping(map) =>
            map.get(key).is_some_and(|v| expected.is_empty() || v == &yaml_doc(expected))
                || map.values().any(|v| has_yaml_field(v, key, expected)),
        serde_norway::Value::Sequence(items) => items.iter().any(|v| has_yaml_field(v, key, expected)),
        _ => false,
    }
}

fn contains_fragment(rendered: &str, needle: &str) -> bool {
    match needle.split_once(':') {
        Some((key, value)) => has_yaml_field(&yaml_doc(rendered), key, value.trim()),
        None => rendered.contains(needle),
    }
}

fn assert_contains(rendered: &str, needles: &[&str]) {
    for n in needles { assert!(contains_fragment(rendered, n), "missing `{n}` in:\n{rendered}"); }
}

fn assert_not_contains(rendered: &str, needles: &[&str]) {
    for n in needles { assert!(!contains_fragment(rendered, n), "unexpected `{n}` in:\n{rendered}"); }
}

struct OAuthProviderTestServer {
    config: GuiConfigFile,
    paths: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl OAuthProviderTestServer {
    async fn new(credentials: serde_json::Value, plugins: serde_json::Value, models: serde_json::Value) -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let paths = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let requests = paths.clone();
        let task = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let (mut req, mut buf) = (Vec::new(), [0; 2048]);
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let count = socket.read(&mut buf).await.unwrap();
                    assert!(count > 0);
                    req.extend_from_slice(&buf[..count]);
                }
                let req = String::from_utf8(req).unwrap();
                assert!(req.to_ascii_lowercase().contains("authorization: bearer oauth-provider-test-key\r\n"));
                let path = req.split_whitespace().nth(1).unwrap();
                requests.lock().unwrap().push(path.to_string());
                let payload = match path {
                    "/v8/management/credentials" => Some(&credentials),
                    "/v8/management/plugins" => Some(&plugins),
                    _ => path.strip_prefix("/v8/management/routing/model-definitions/").and_then(|p| models.get(p)),
                }.filter(|p| !p.is_null());
                let (status, body) = if path == "/v8/management/config.yaml" { ("200 OK", "config-version: 8\n".to_string()) }
                    else if let Some(p) = payload { ("200 OK", p.to_string()) } else { ("404 Not Found", "{}".to_string()) };
                socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        });
        Self { config: GuiConfigFile { port, management_secret_key: "oauth-provider-test-key".into(), ..GuiConfigFile::default() }, paths, task }
    }
}
impl Drop for OAuthProviderTestServer { fn drop(&mut self) { self.task.abort(); } }

#[tokio::test]
async fn oauth_plugin_providers_from_credentials_and_plugins_reach_definitions() {
    let server = OAuthProviderTestServer::new(
        serde_json::json!({"files": [{"provider": " DouBao ", "type": " DOLA "}]}),
        serde_json::json!({"plugins_enabled": true, "plugins": [{"id": "doujie-oauth", "enabled": true, "effective_enabled": true, "supports_oauth": true, "oauth_provider": " SINGLE ", "oauth_providers": ["DOUBAO", "dola", "doubao"], "oauth_provider_entries": [{"identifier": " ENTRIES "}]}]}),
        serde_json::json!({"doubao": {"models": [{"id": "doubao-pro"}, {"id": "doubao"}]}, "dola": {"models": [{"id": "dola-model"}]}, "single": {"models": [{"id": "single-model"}]}, "entries": {"models": [{"id": "entries-model"}]}}),
    ).await;
    assert_eq!(fetch_oauth_model_definitions(&server.config).await, vec![
        test_oauth_definition_set("dola", &["dola-model"]), test_oauth_definition_set("doubao", &["doubao-pro", "doubao"]),
        test_oauth_definition_set("entries", &["entries-model"]), test_oauth_definition_set("single", &["single-model"]),
    ]);
    assert_eq!(server.paths.lock().unwrap().iter().filter(|p| p.ends_with("/model-definitions/doubao")).count(), 1);
}

#[tokio::test]
async fn oauth_builtin_only_definitions_and_alias_yaml_remain_identical() {
    let credentials = serde_json::json!({"files": OAUTH_ALIAS_CHANNELS.iter().map(|c| serde_json::json!({"provider": c.key})).collect::<Vec<_>>()});
    let models = OAUTH_ALIAS_CHANNELS.iter().map(|c| (c.key.to_string(), serde_json::json!({"models": [{"id": format!("{}-model", c.key)}]}))).collect();
    let server = OAuthProviderTestServer::new(credentials, serde_json::json!({"plugins": []}), serde_json::Value::Object(models)).await;
    let expected: Vec<_> = OAUTH_ALIAS_CHANNELS.iter().map(|c| test_oauth_definition_set(c.key, &[&format!("{}-model", c.key)])).collect();
    let definitions = fetch_oauth_model_definitions(&server.config).await;
    assert_eq!(definitions, expected);
    for def in &expected {
        let (mappings, available) = (ClaudeDesktopModelMappings::all(&def.models[0].id), test_agent_models(&[&def.models[0].id]));
        assert_eq!(
            ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml("config-version: 8\n", &mappings, &available, &definitions).unwrap(),
            ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml("config-version: 8\n", &mappings, &available, &expected).unwrap(),
        );
    }
}

#[tokio::test]
async fn oauth_builtin_active_filter_and_discovery_failure_fallback_are_preserved() {
    for credentials in [serde_json::json!({"files": [{"provider": "anthropic"}, {"type": "anti-gravity"}]}), serde_json::Value::Null] {
        let unavailable = credentials.is_null();
        let server = OAuthProviderTestServer::new(credentials, serde_json::Value::Null,
            serde_json::json!({"claude": {"models": [{"id": "claude-model"}]}, "antigravity": {"models": [{"id": "antigravity-model"}]}})).await;
        assert_eq!(fetch_oauth_model_definitions(&server.config).await, vec![
            test_oauth_definition_set("antigravity", &["antigravity-model"]), test_oauth_definition_set("claude", &["claude-model"]),
        ]);
        assert_eq!(server.paths.lock().unwrap().iter().filter(|p| p.contains("/model-definitions/")).count(), if unavailable { OAUTH_ALIAS_CHANNELS.len() } else { 2 });
    }
}

#[tokio::test]
async fn oauth_unknown_provider_404_is_skipped_without_error() {
    let server = OAuthProviderTestServer::new(
        serde_json::json!({"files": [{"provider": "missing"}, {"provider": "doubao"}]}),
        serde_json::json!({"plugins": []}), serde_json::json!({"doubao": {"models": [{"id": "doubao-pro"}]}}),
    ).await;
    assert_eq!(fetch_oauth_model_definitions(&server.config).await, vec![test_oauth_definition_set("doubao", &["doubao-pro"])]);
    assert!(server.paths.lock().unwrap().iter().any(|p| p.ends_with("/model-definitions/missing")));
}

#[tokio::test]
async fn oauth_disabled_unavailable_credentials_and_inactive_plugins_are_excluded() {
    let server = OAuthProviderTestServer::new(
        serde_json::json!({"files": [{"provider": "disabled", "disabled": true}, {"type": "unavailable", "unavailable": true}, {"provider": "", "type": " Active "}, {"provider": "../unsafe"}, {"provider": "not safe"}]}),
        serde_json::json!({"plugins": [{"enabled": false, "supports_oauth": true, "oauth_providers": ["disabled-plugin"]}, {"enabled": true, "effective_enabled": false, "oauth_provider": "inactive-plugin"}, {"enabled": true, "supports_oauth": false, "oauth_provider": "non-oauth"}, {"enabled": true, "oauth_providers": ["", "../unsafe", "not safe", "bad?query", "bad#fragment"]}]}),
        serde_json::json!({"active": {"models": [{"id": "active-model"}]}}),
    ).await;
    assert_eq!(fetch_oauth_model_definitions(&server.config).await, vec![test_oauth_definition_set("active", &["active-model"])]);
    assert_eq!(*server.paths.lock().unwrap(), ["/v8/management/credentials", "/v8/management/plugins", "/v8/management/routing/model-definitions/active"]);
}

#[test]
fn oauth_plugin_alias_sources_and_editing_keep_runtime_channels_and_force_mapping() {
    let (definitions, available) = ([test_oauth_definition_set("doubao", &["doubao-pro"])], test_agent_models(&["doubao-pro"]));
    for force_mapping in [false, true] {
        let input = format!("oauth-model-alias:\n  doubao:\n    - name: other\n      alias: existing\n      force-mapping: {force_mapping}\n");
        let sources = resolved_oauth_alias_sources(&input, &definitions, &available, AliasSourceCapability::Base).unwrap();
        assert_eq!((sources.len(), &sources[0].location), (1, &ThinkingAliasSourceLocation::Oauth { channel: "doubao".into(), force_mapping }));
        assert!(resolved_oauth_alias_sources(&input, &definitions, &available, AliasSourceCapability::Fast).unwrap().is_empty());
        let rendered = add_model_alias_to_yaml(&input, &sources[0], "plugin-alias", "", false).unwrap();
        let entries = thinking_aliases_from_yaml(&rendered).unwrap();
        let entry = entries.iter().find(|e| e.alias == "plugin-alias").unwrap();
        for sel in [None, Some(entry)] {
            assert_eq!(resolve_model_alias_edit_source_for_mapping(&rendered, "plugin-alias", &definitions, sel).unwrap().location, sources[0].location);
        }
        let edited = edit_model_alias_in_yaml(&rendered, "plugin-alias", &sources[0], "renamed-plugin-alias", "", false).unwrap();
        let alias = yaml_doc(&edited)["oauth-model-alias"]["doubao"].as_sequence().unwrap().iter().find(|e| e["alias"].as_str() == Some("renamed-plugin-alias")).unwrap().clone();
        assert_eq!(alias["force-mapping"].as_bool().unwrap_or(false), force_mapping);
        let desktop = ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml(&input, &ClaudeDesktopModelMappings::all("doubao-pro"), &available, &definitions).unwrap();
        assert!(yaml_doc(&desktop)["oauth-model-alias"]["doubao"].as_sequence().unwrap().iter().filter(|e| e["name"].as_str() == Some("doubao-pro")).all(|e| e["force-mapping"].as_bool().unwrap_or(false) == force_mapping));
    }
}

#[test]
fn oauth_discovered_provider_ids_match_the_oauth_submission_contract() {
    for p in ["doubao", "custom-sso", "plugin2", "a"] { assert_eq!(normalize_oauth_model_provider(p).as_deref(), Some(p)); }
    assert_eq!(normalize_oauth_model_provider(" Custom-SSO ").as_deref(), Some("custom-sso"));
    for p in ["", "   ", "custom_sso", "custom.sso", "custom sso", "custom/sso"] { assert_eq!(normalize_oauth_model_provider(p), None, "{p:?}"); }
    for p in ["doubao", "custom-sso", "plugin2"] { assert_eq!(normalize_oauth_request_provider(p, true).unwrap(), normalize_oauth_model_provider(p).unwrap()); }
}

#[test]
fn oauth_plugin_alias_force_mapping_is_channel_level_and_built_ins_use_the_table() {
    let plugin: serde_norway::Mapping = serde_norway::from_str("oauth-model-alias:\n  doubao: [{name: other, alias: existing, force-mapping: true}]\n").unwrap();
    assert_eq!((oauth_alias_force_mapping(&plugin, "doubao"), oauth_alias_force_mapping(&plugin, "dola")), (true, false));
    let builtin: serde_norway::Mapping = serde_norway::from_str("oauth-model-alias:\n  antigravity: [{name: other, alias: existing, force-mapping: false}]\n").unwrap();
    assert_eq!(oauth_alias_force_mapping(&builtin, "antigravity"), oauth_alias_channel("antigravity").unwrap().force_mapping);
}

#[test]
fn oauth_credential_plugin_provider_field_is_discovered() {
    let files = serde_json::json!({"files": [{"oauth_provider": "doubao"}, {"provider": "dola"}, {"type": "codex"}, {"provider": "claude", "oauth_provider": "doubao"}, {"provider": "ignored", "disabled": true}]});
    let mut discovered = std::collections::BTreeSet::new();
    for file in files["files"].as_array().unwrap().iter().filter(|f| f.get("disabled").and_then(serde_json::Value::as_bool) != Some(true)) {
        discovered.extend(["provider", "oauth_provider", "type"].into_iter().filter_map(|k| file.get(k).and_then(serde_json::Value::as_str)).filter_map(normalize_oauth_model_provider));
    }
    for p in ["doubao", "dola", "codex", "claude"] { assert!(discovered.contains(p)); }
    assert!(!discovered.contains("ignored"));
}

#[test]
fn oauth_auth_provider_names_map_to_alias_channels() {
    for (input, expected) in [("anti-gravity", "antigravity"), ("anthropic", "claude"), ("gemini-cli", "aistudio"), ("grok", "xai"), ("meta", "meta"), (" Muse ", "meta"), ("copilot", "copilot"), (" GitHub_Copilot ", "copilot")] {
        assert_eq!(normalize_oauth_alias_channel(input), Some(expected));
    }
}

#[test]
fn oauth_reasoning_sources_follow_each_model_definition() {
    let sets: Vec<_> = ["vertex", "aistudio", "antigravity", "claude", "codex", "kimi", "xai"].into_iter()
        .map(|c| test_oauth_defs_with_levels(c, &[&format!("{c}-model")], &["low", "high"])).collect();
    let avail: Vec<_> = sets.iter().map(|d| d.models[0].id.as_str()).collect();
    let sources = resolved_oauth_alias_sources("{}\n", &sets, &test_agent_models(&avail), AliasSourceCapability::Reasoning).unwrap();
    assert_eq!(sources.len(), sets.len());
    assert!(sources.iter().all(|s| s.source.reasoning_levels == ["low", "high"]));
    assert_eq!(sources.iter().find(|s| s.source.kind == "xai-oauth").unwrap().source.protocol, "codex");
}

#[test]
fn thinking_alias_uses_source_native_override_parameters() {
    for (channel, model, effort, expected) in [
        ("codex", "gpt-5.6-sol", "high", &["reasoning.effort: high"][..]),
        ("claude", "claude-opus-4-6", "high", &["thinking.type: adaptive", "output_config.effort: high"][..]),
        ("claude", "claude-opus-4-6", "auto", &["thinking.type: adaptive"][..]),
        ("claude", "claude-opus-4-6", "none", &["thinking.type: disabled"][..]),
        ("aistudio", "gemini-3.1-pro", "high", &["generationConfig.thinkingConfig.thinkingLevel: high"][..]),
        ("antigravity", "gemini-3.1-pro", "high", &["generationConfig.thinkingConfig.thinkingLevel: high"][..]),
        ("kimi", "kimi-k2.5", "high", &["thinking.type: enabled", "thinking.effort: high"][..]),
        ("kimi", "kimi-k2.5", "none", &["thinking.type: disabled"][..]),
        ("xai", "grok-4", "high", &["reasoning.effort: high"][..]),
    ] {
        let alias = format!("{model}-{effort}");
        let rendered = add_model_alias_to_yaml("{}\n", &test_oauth_thinking_source(channel, model), &alias, effort, false).unwrap();
        for p in expected { assert!(contains_fragment(&rendered, p), "{channel}: missing {p}\n{rendered}"); }
        assert_eq!(thinking_aliases_from_yaml(&rendered).unwrap()[0].effort.as_deref(), Some(effort));
        assert!(!remove_thinking_alias_from_yaml(&rendered, &alias).unwrap().contains(&alias), "{channel}");
    }
}

#[test]
fn alias_sources_exclude_blocked_providers_even_when_another_provider_serves_the_model() {
    let m = "[{name: upstream, alias: gpt-test, thinking: {levels: [low, high]}}]";
    for section in ["codex-api-key", "openai-compatibility", "claude-api-key", "gemini-api-key"] {
        let input = format!("{section}:\n  - {{name: disabled, disabled: true, models: {m}}}\n  - {{name: disabled-with-wildcard, excluded-models: ['*'], models: {m}}}\n  - {{name: excluded-exactly, excluded-models: [' GPT-TEST '], models: {m}}}\n  - {{name: excluded-by-pattern, excluded-models: ['gpt-*'], models: {m}}}\n  - {{name: active, excluded-models: [unrelated], models: {m}}}\n");
        for cap in [AliasSourceCapability::Base, AliasSourceCapability::Reasoning, AliasSourceCapability::Fast] {
            if cap == AliasSourceCapability::Fast && !matches!(section, "codex-api-key" | "openai-compatibility") { continue; }
            let sources = resolved_oauth_alias_sources(&input, &[], &test_agent_models(&["gpt-test"]), cap).unwrap();
            assert_eq!((sources.len(), sources[0].source.provider.as_str()), (1, "active"), "{section}");
            assert!(matches!(sources[0].location, ThinkingAliasSourceLocation::ConfigModel { provider_index: 4, model_index: 0, .. }));
        }
    }
}

#[test]
fn alias_sources_do_not_offer_entries_that_are_already_aliases() {
    let input = "codex-api-key:\n  - name: active\n    models:\n      - name: gpt-test\n        thinking: {levels: [low, high]}\n      - name: gpt-test\n        alias: gpt-test-high\n        thinking: {levels: [low, high]}\n      - {name: GPT-Test, alias: gpt-test-fast}\n";
    let avail = test_agent_models(&["gpt-test", "gpt-test-high", "gpt-test-fast"]);
    for cap in [AliasSourceCapability::Base, AliasSourceCapability::Reasoning, AliasSourceCapability::Fast] {
        let sources = resolved_oauth_alias_sources(input, &[], &avail, cap).unwrap();
        assert_eq!((sources.len(), sources[0].source.model.as_str()), (1, "gpt-test"), "{cap:?}");
        assert!(matches!(sources[0].location, ThinkingAliasSourceLocation::ConfigModel { model_index: 0, .. }));
    }
    let plain = resolved_oauth_alias_sources(input, &[], &avail, AliasSourceCapability::Base).unwrap();
    assert_contains(&add_model_alias_to_yaml(input, &plain[0], "gpt-test-again", "high", false).unwrap(), &["alias: gpt-test-again"]);
    assert_eq!(model_alias_edit_context(input, "gpt-test-high", &[]).unwrap().source.model, "gpt-test");
}

#[test]
fn v8_alias_creation_uses_the_enabled_source_and_keeps_disabled_aliases_editable() {
    let input = "config-version: 8\napi-keys:\n  codex:\n    - name: disabled-luna\n      excluded-models: ['*']\n      models: [{name: gpt-5.6-luna}, {name: gpt-5.6-luna, alias: gpt-5.6-luna-max-fast-fp}]\n      keys: [{api-key: disabled-test-key}]\n    - name: active-luna\n      models: [{name: gpt-5.6-luna}]\n      keys: [{api-key: active-test-key}]\n";
    let content = management_v8_yaml_to_legacy_view(input).unwrap();
    let sources = resolved_oauth_alias_sources(&content, &[], &test_agent_models(&["gpt-5.6-luna"]), AliasSourceCapability::Base).unwrap();
    assert_eq!((sources.len(), sources[0].source.provider.as_str()), (1, "active-luna"));
    let updated = add_model_alias_to_yaml(&content, &sources[0], "luna-active-max-fast", "max", true).unwrap();
    let (before, after) = (yaml_doc(&content), yaml_doc(&updated));
    assert_eq!((&before["codex-api-key"][0], after["codex-api-key"][1]["models"][1]["alias"].as_str()), (&after["codex-api-key"][0], Some("luna-active-max-fast")));
    let ctx = model_alias_edit_context(&updated, "luna-active-max-fast", &[]).unwrap();
    assert_eq!((ctx.effort.as_deref(), ctx.fast), (Some("max"), true));
    assert_eq!(model_alias_edit_context(&updated, "gpt-5.6-luna-max-fast-fp", &[]).unwrap().source.provider, "disabled-luna");
}

#[test]
fn configured_claude_and_gemini_models_use_native_overrides() {
    let input = "claude-api-key:\n  - api-key: claude-key\n    models: [{name: claude-opus-4-6, thinking: {levels: [low, high]}}]\ngemini-api-key:\n  - api-key: gemini-key\n    models: [{name: gemini-3.1-pro, thinking: {levels: [low, high]}}]\n";
    let avail = test_agent_models(&["claude-opus-4-6", "gemini-3.1-pro"]);
    let find_src = |yaml: &str, kind: &str| resolved_oauth_alias_sources(yaml, &[], &avail, AliasSourceCapability::Reasoning).unwrap().into_iter().find(|s| s.source.kind == kind).unwrap();
    let with_claude = add_model_alias_to_yaml(input, &find_src(input, "claude-api"), "claude-fixed", "high", false).unwrap();
    assert_contains(&with_claude, &["output_config.effort: high"]);
    let rendered = add_model_alias_to_yaml(&with_claude, &find_src(&with_claude, "gemini-api"), "gemini-fixed", "low", false).unwrap();
    assert_contains(&rendered, &["generationConfig.thinkingConfig.thinkingLevel: low"]);
    let entries = thinking_aliases_from_yaml(&rendered).unwrap();
    for a in ["claude-fixed", "gemini-fixed"] { assert!(entries.iter().any(|e| e.alias == a)); }
    let doc = yaml_doc(&rendered);
    for (section, alias, protocol) in [("claude-api-key", "claude-fixed", "claude"), ("gemini-api-key", "gemini-fixed", "gemini")] {
        let model = doc[section][0]["models"].as_sequence().unwrap().iter().find(|m| configured_model_identity(m).is_some_and(|(_, a, _)| a == alias)).unwrap();
        assert_eq!(configured_model_reasoning_levels(model, protocol), ["low", "high"]);
    }
}

#[test]
fn antigravity_alias_uses_its_own_oauth_channel_and_force_mapping() {
    let defs = [test_oauth_definition_set("antigravity", &["gemini-pro-agent"])];
    let sources = resolved_oauth_alias_sources("{}\n", &defs, &test_agent_models(&["gemini-pro-agent"]), AliasSourceCapability::Base).unwrap();
    assert_eq!((sources.len(), sources[0].source.kind.as_str()), (1, "antigravity-oauth"));
    let rendered = add_model_alias_to_yaml("{}\n", &sources[0], "gemini-3.1-pro-preview", "", false).unwrap();
    assert_contains(&rendered, &["antigravity:", "name: gemini-pro-agent", "alias: gemini-3.1-pro-preview", "force-mapping: true"]);
    assert_not_contains(&rendered, &["codex:"]);
}

#[test]
fn oauth_alias_reader_and_delete_preserve_the_exact_channel() {
    let input = "oauth-model-alias:\n  antigravity: [{name: gemini-pro-agent, alias: shared-alias, force-mapping: true}]\n  codex: [{name: gpt-5.5, alias: shared-alias, fork: true}]\n";
    let entries = thinking_aliases_from_yaml(input).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|e| e.oauth_channel.as_deref() == Some("antigravity") && e.kind == "antigravity-oauth"));
    let rendered = remove_thinking_alias_from_yaml_for_channel(input, "shared-alias", Some("antigravity")).unwrap();
    assert_not_contains(&rendered, &["antigravity:"]);
    assert_contains(&rendered, &["codex:", "name: gpt-5.5"]);
}

#[test]
fn fast_is_only_available_for_supported_model_sources() {
    let input = "openai-compatibility:\n  - name: Relay\n    base-url: https://example.com/v1\n    models: [{name: gpt-test}, {name: deepseek-chat}]\n";
    let sources = resolved_oauth_alias_sources(input, &[], &test_agent_models(&["gpt-test", "deepseek-chat"]), AliasSourceCapability::Fast).unwrap();
    assert_eq!(sources.len(), 2);
    for m in ["gpt-test", "deepseek-chat"] { assert!(sources.iter().any(|s| s.source.model == m)); }
    let deepseek = sources.iter().find(|s| s.source.model == "deepseek-chat").unwrap();
    assert_contains(&add_speed_alias_to_yaml(input, deepseek, "deepseek-fast").unwrap(), &["service_tier: priority"]);
    assert!(resolved_oauth_alias_sources("{}\n", &[test_oauth_definition_set("antigravity", &["gpt-test"])], &test_agent_models(&["gpt-test"]), AliasSourceCapability::Fast).unwrap().is_empty());
    assert!(add_speed_alias_to_yaml("{}\n", &test_oauth_thinking_source("antigravity", "gpt-test"), "gpt-fast").is_err());
}

#[test]
fn thinking_alias_adds_fork_and_matching_payload_rule() {
    let input = "# Keep this comment\ndebug: true\npayload:\n  override:\n    - models: [{name: existing-fast, protocol: codex}]\n      params: {service_tier: priority}\n";
    let rendered = add_model_alias_to_yaml(input, &test_codex_oauth_thinking_source("gpt-5.5"), "gpt-5.5-xhigh", "xhigh", false).unwrap();
    assert_contains(&rendered, &["# Keep this comment", "service_tier: priority"]);
    assert_eq!(thinking_aliases_from_yaml(&rendered).unwrap(), vec![codex_entry("gpt-5.5", "gpt-5.5-xhigh", Some("xhigh"))]);
}

#[test]
fn model_alias_can_be_created_without_overrides() {
    let rendered = add_model_alias_to_yaml("{}\n", &test_codex_oauth_thinking_source("gpt-5.5"), "gpt-5.5-alias", "", false).unwrap();
    assert_contains(&rendered, &["alias: gpt-5.5-alias"]);
    assert_not_contains(&rendered, &["payload:"]);
    assert_eq!(thinking_aliases_from_yaml(&rendered).unwrap(), vec![codex_entry("gpt-5.5", "gpt-5.5-alias", None)]);
}

#[test]
fn configured_model_alias_can_be_created_without_overrides() {
    let input = codex_api_yaml("gpt-custom");
    let sources = resolved_alias_sources(&input, &[], &test_agent_models(&["gpt-custom"]), false).unwrap();
    let rendered = add_model_alias_to_yaml(&input, sources.iter().find(|s| s.source.model == "gpt-custom").unwrap(), "gpt-custom-alias", "", false).unwrap();
    assert_contains(&rendered, &["alias: gpt-custom-alias"]);
    assert_not_contains(&rendered, &["thinking:", "payload:"]);
    let entries = thinking_aliases_from_yaml(&rendered).unwrap();
    assert_eq!((entries.len(), &entries[0].effort), (1, &None));
}

#[test]
fn thinking_alias_removal_cleans_legacy_combined_rules() {
    let legacy = "oauth-model-alias:\n  codex: [{name: gpt-5.6-sol, alias: legacy-combined, fork: true}]\npayload:\n  override:\n    - models: [{name: legacy-combined, protocol: codex}]\n      params: {reasoning.effort: high}\n    - models: [{name: legacy-combined, protocol: codex}]\n      params: {service_tier: priority}\n";
    assert_not_contains(&remove_thinking_alias_from_yaml(legacy, "legacy-combined").unwrap(), &["legacy-combined", "service_tier: priority"]);
}

#[test]
fn model_alias_combines_reasoning_and_fast_as_independent_overrides() {
    let alias = "gpt-5.6-sol-high-fast";
    let rendered = add_model_alias_to_yaml("{}\n", &test_codex_oauth_thinking_source("gpt-5.6-sol"), alias, "high", true).unwrap();
    assert_contains(&rendered, &["reasoning.effort: high", "service_tier: priority"]);
    let doc = yaml_doc(&rendered);
    let alias_rules: Vec<_> = doc["payload"]["override"].as_sequence().unwrap().iter().filter_map(serde_norway::Value::as_mapping)
        .filter(|r| r.get("models").and_then(serde_norway::Value::as_sequence).is_some_and(|ms| ms.iter().any(|m| thinking_payload_model_matches(m, alias, "codex")))).collect();
    assert_eq!(alias_rules.len(), 2, "{rendered}");
    assert!(alias_rules.iter().any(|r| r.get("params").and_then(serde_norway::Value::as_mapping).is_some_and(|p| p.contains_key("reasoning.effort") && !p.contains_key("service_tier"))));
    assert!(alias_rules.iter().any(|r| r.get("params").and_then(serde_norway::Value::as_mapping).is_some_and(|p| p.contains_key("service_tier") && !p.contains_key("reasoning.effort"))));
    assert_eq!((thinking_aliases_from_yaml(&rendered).unwrap().len(), speed_aliases_from_yaml(&rendered).unwrap().len()), (1, 1));
    assert_not_contains(&remove_thinking_alias_from_yaml(&rendered, alias).unwrap(), &[alias]);
}

#[test]
fn speed_alias_adds_fast_service_tier_and_removes_only_its_rule() {
    let input = "payload:\n  override:\n    - models: [{name: existing-thinker, protocol: codex}]\n      params: {reasoning.effort: xhigh}\n";
    let rendered = add_speed_alias_to_yaml(input, &test_codex_oauth_thinking_source("gpt-5.6-sol"), "gpt-5.6-sol-fast").unwrap();
    assert_contains(&rendered, &["alias: gpt-5.6-sol-fast", "service_tier: priority"]);
    assert_not_contains(&rendered, &["reasoning.effort: fast"]);
    assert_eq!(speed_aliases_from_yaml(&rendered).unwrap(), vec![SpeedAliasEntry {
        position: ModelAliasPosition { section: "oauth-model-alias".into(), provider_index: None, model_index: 0 },
        source_model: "gpt-5.6-sol".into(), alias: "gpt-5.6-sol-fast".into(), service_tier: "priority".into(),
        provider: "Codex OAuth".into(), kind: "codex-oauth".into(), oauth_channel: Some("codex".into()),
    }]);
    let restored = remove_speed_alias_from_yaml(&rendered, "gpt-5.6-sol-fast").unwrap();
    assert_not_contains(&restored, &["gpt-5.6-sol-fast"]);
    assert_contains(&restored, &["reasoning.effort: xhigh"]);
}

#[test]
fn speed_alias_supports_openai_compatible_model_entries() {
    let input = "openai-compatibility:\n  - name: Relay\n    base-url: https://example.com/v1\n    api-key-entries: [{api-key: test}]\n    models: [{name: gpt-5.6-terra, display-name: Terra}]\n";
    let sources = resolved_thinking_alias_sources(input, &[], &test_agent_models(&["gpt-5.6-terra"])).unwrap();
    let rendered = add_speed_alias_to_yaml(input, sources.iter().find(|s| s.source.model == "gpt-5.6-terra").unwrap(), "gpt-5.6-terra-fast").unwrap();
    assert_contains(&rendered, &["alias: gpt-5.6-terra-fast", "display-name: Terra (Fast)", "protocol: openai", "service_tier: priority"]);
    assert_eq!(speed_aliases_from_yaml(&rendered).unwrap().len(), 1);
    assert_not_contains(&remove_speed_alias_from_yaml(&rendered, "gpt-5.6-terra-fast").unwrap(), &["gpt-5.6-terra-fast"]);
}

#[test]
fn speed_alias_sources_include_codex_models_without_reasoning_levels() {
    let (defs, avail) = (test_oauth_definition_set("codex", &["gpt-speed-only"]).models, test_agent_models(&["gpt-speed-only"]));
    assert!(resolved_thinking_alias_sources("{}", &defs, &avail).unwrap().is_empty());
    let sources = resolved_speed_alias_sources("{}", &defs, &avail).unwrap();
    assert_eq!((sources.len(), sources[0].source.model.as_str()), (1, "gpt-speed-only"));
}

#[test]
fn thinking_alias_effort_accepts_provider_defined_levels() {
    for (input, ok) in [(" AUTO ", Some("auto")), ("ultra", Some("ultra")), ("vendor_level-2.1", Some("vendor_level-2.1")), ("", None), ("high value", None), ("32768", None)] {
        assert_eq!(validate_thinking_alias_effort(input).ok().as_deref(), ok);
    }
}

#[test]
fn existing_aliases_with_spaces_can_be_loaded_and_deleted() {
    assert_eq!(existing_thinking_alias_model_id(" Codex Auto Review ", "Alias model").unwrap(), "Codex Auto Review");
    assert!(validate_thinking_alias_model_id("Codex Auto Review", "Alias model").is_err());
    let content = "codex-api-key:\n  - name: provider\n    base-url: https://www.loomex.cc\n    models:\n      - name: codex-auto-review\n        alias: Codex Auto Review\n      - name: keep-me\n";
    let entries = thinking_aliases_from_yaml(content).unwrap();
    assert_eq!((entries.len(), entries[0].alias.as_str(), entries[0].source_model.as_str()), (1, "Codex Auto Review", "codex-auto-review"));
    assert_eq!(model_alias_edit_context(content, "Codex Auto Review", &[]).unwrap().source.model, "codex-auto-review");
    let deleted = remove_thinking_alias_from_yaml(content, "Codex Auto Review").unwrap();
    assert!(thinking_aliases_from_yaml(&deleted).unwrap().is_empty());
    assert_contains(&deleted, &["name: keep-me"]);
    assert_not_contains(&deleted, &["Codex Auto Review"]);
    let source = resolve_model_alias_edit_source(content, "Codex Auto Review", &[]).unwrap();
    let entries = thinking_aliases_from_yaml(&edit_model_alias_in_yaml(content, "Codex Auto Review", &source, "codex-auto-review-alias", "", false).unwrap()).unwrap();
    assert_eq!((entries.len(), entries[0].alias.as_str()), (1, "codex-auto-review-alias"));
}

#[test]
fn thinking_alias_removal_keeps_other_models_in_grouped_rule() {
    let input = "oauth-model-alias:\n  codex:\n    - {name: gpt-5.5, alias: gpt-5.5-xhigh, fork: true}\n    - {name: gpt-5.4, alias: gpt-5.4-xhigh, fork: true}\npayload:\n  override:\n    - models: [{name: gpt-5.5-xhigh, protocol: codex}, {name: gpt-5.4-xhigh, protocol: codex}]\n      params: {reasoning.effort: xhigh}\n";
    let rendered = remove_thinking_alias_from_yaml(input, "gpt-5.5-xhigh").unwrap();
    let aliases = thinking_aliases_from_yaml(&rendered).unwrap();
    assert_eq!((aliases.len(), aliases[0].alias.as_str()), (1, "gpt-5.4-xhigh"));
    assert_not_contains(&rendered, &["gpt-5.5-xhigh"]);
    assert_contains(&rendered, &["gpt-5.4-xhigh", "reasoning.effort: xhigh"]);
}

#[test]
fn thinking_alias_allows_duplicate_client_visible_name() {
    let input = "oauth-model-alias:\n  codex: [{name: gpt-5.5, alias: gpt-5.5-high, fork: true}]\n";
    let updated = add_model_alias_to_yaml(input, &test_codex_oauth_thinking_source("gpt-5.4"), "GPT-5.5-HIGH", "high", false).unwrap();
    assert_eq!(thinking_aliases_from_yaml(&updated).unwrap().len(), 2);
}

#[test]
fn thinking_alias_supports_openai_compatible_model_entries() {
    let input = "openai-compatibility:\n  - name: DeepSeek\n    base-url: https://api.deepseek.com\n    api-key-entries: [{api-key: test}]\n    models: [{name: deepseek-chat, display-name: DeepSeek Chat, thinking: {levels: [low, medium, high]}}]\n";
    let sources = resolved_thinking_alias_sources(input, &[], &test_agent_models(&["deepseek-chat"])).unwrap();
    let rendered = add_model_alias_to_yaml(input, sources.iter().find(|s| s.source.model == "deepseek-chat").unwrap(), "deepseek-chat-high", "high", false).unwrap();
    let doc = yaml_doc(&rendered);
    let models = doc["openai-compatibility"][0]["models"].as_sequence().unwrap();
    assert_eq!((models.len(), models[1]["name"].as_str(), models[1]["alias"].as_str()), (2, Some("deepseek-chat"), Some("deepseek-chat-high")));
    assert_contains(&rendered, &["protocol: openai", "reasoning_effort: high", "thinking.type: enabled"]);
    assert_not_contains(&rendered, &["oauth-model-alias"]);
    let entries = thinking_aliases_from_yaml(&rendered).unwrap();
    assert_eq!((entries.len(), entries[0].provider.as_str(), entries[0].kind.as_str()), (1, "DeepSeek", "openai-compatible"));
    assert_not_contains(&remove_thinking_alias_from_yaml(&rendered, "deepseek-chat-high").unwrap(), &["deepseek-chat-high", "reasoning_effort"]);
}

#[test]
fn thinking_alias_supports_codex_api_model_entries() {
    let input = codex_api_yaml("gpt-custom");
    let sources = resolved_thinking_alias_sources(&input, &[], &test_agent_models(&["gpt-custom"])).unwrap();
    let rendered = add_model_alias_to_yaml(&input, sources.iter().find(|s| s.source.kind == "codex-api").unwrap(), "gpt-custom-xhigh", "xhigh", false).unwrap();
    assert_contains(&rendered, &["alias: gpt-custom-xhigh", "protocol: codex", "reasoning.effort: xhigh"]);
    assert_not_contains(&rendered, &["oauth-model-alias"]);
    let entries = thinking_aliases_from_yaml(&rendered).unwrap();
    assert_eq!((entries.len(), entries[0].kind.as_str()), (1, "codex-api"));
}

#[test]
fn speed_alias_supports_codex_api_model_entries() {
    let input = codex_api_yaml("codex-custom");
    let sources = resolved_speed_alias_sources(&input, &[], &test_agent_models(&["codex-custom"])).unwrap();
    let rendered = add_speed_alias_to_yaml(&input, sources.iter().find(|s| s.source.kind == "codex-api").unwrap(), "codex-custom-fast").unwrap();
    assert_contains(&rendered, &["alias: codex-custom-fast", "protocol: codex", "service_tier: priority"]);
    assert_not_contains(&rendered, &["oauth-model-alias"]);
    let entries = speed_aliases_from_yaml(&rendered).unwrap();
    assert_eq!((entries.len(), entries[0].kind.as_str()), (1, "codex-api"));
}

#[test]
fn edit_model_alias_replaces_name_effort_and_fast_in_memory() {
    let source = test_oauth_thinking_source("codex", "gpt-test");
    let original = add_model_alias_to_yaml("port: 8317\n", &source, "old-alias", "high", true).unwrap();
    let updated = edit_model_alias_in_yaml(&original, "old-alias", &source, "new-alias", "low", false).unwrap();
    let entries = thinking_aliases_from_yaml(&updated).unwrap();
    assert_eq!((entries.len(), entries[0].alias.as_str(), entries[0].effort.as_deref()), (1, "new-alias", Some("low")));
    assert!(speed_aliases_from_yaml(&updated).unwrap().is_empty());
    assert_contains(&updated, &["port: 8317"]);
    assert_not_contains(&updated, &["old-alias"]);
    assert_eq!(thinking_aliases_from_yaml(&edit_model_alias_in_yaml(&original, "old-alias", &source, "old-alias", "", false).unwrap()).unwrap()[0].effort, None);
}

#[test]
fn edit_model_alias_rejects_missing_and_ambiguous_aliases() {
    assert!(resolve_model_alias_edit_source("port: 8317\n", "missing", &[]).is_err());
    let content = "oauth-model-alias:\n  codex: [{name: model-a, alias: shared}]\n  claude: [{name: model-b, alias: shared}]\n";
    assert!(resolve_model_alias_edit_source(content, "shared", &[]).is_err());
}

#[test]
fn devin_aliases_use_the_devin_channel_without_unsupported_overrides() {
    assert_eq!(normalize_oauth_alias_channel("cognition"), Some("devin"));
    let (avail, defs) = (test_agent_models(&["devin/swe-2"]), [test_oauth_defs_with_levels("devin", &["devin/swe-2"], &["medium", "high"])]);
    let sources = resolved_oauth_alias_sources("{}\n", &defs, &avail, AliasSourceCapability::Base).unwrap();
    assert_eq!((sources.len(), sources[0].source.kind.as_str()), (1, "devin-oauth"));
    let rendered = add_model_alias_to_yaml("{}\n", &sources[0], "swe-2", "", false).unwrap();
    assert_contains(&rendered, &["devin:", "name: devin/swe-2", "alias: swe-2"]);
    assert_not_contains(&rendered, &["payload:"]);
    assert!(model_alias_edit_context(&rendered, "swe-2", &defs).unwrap().source.reasoning_levels.is_empty());
    for cap in [AliasSourceCapability::Reasoning, AliasSourceCapability::Fast] {
        assert!(resolved_oauth_alias_sources("{}\n", &defs, &avail, cap).unwrap().is_empty());
    }
}

#[test]
fn ultrafast_alias_round_trip_preserves_effort_and_can_switch_tiers() {
    let source = test_codex_oauth_thinking_source("gpt-6.1-sol");
    let created = add_model_alias_with_tier_to_yaml("debug: true\n", &source, "sol-ultrafast", "high", Some("ultrafast")).unwrap();
    assert_eq!(speed_aliases_from_yaml(&created).unwrap()[0].service_tier, "ultrafast");
    let ctx = model_alias_edit_context(&created, "sol-ultrafast", &[]).unwrap();
    assert_eq!((ctx.service_tier.as_deref(), ctx.effort.as_deref()), (Some("ultrafast"), Some("high")));
    let resolved = resolve_model_alias_edit_source_for_mapping(&created, "sol-ultrafast", &[], None).unwrap();
    assert_eq!(created, edit_model_alias_with_tier_in_yaml_for_mapping(&created, "sol-ultrafast", &resolved, "sol-ultrafast", "high", Some("ultrafast"), None).unwrap());
    assert_eq!(speed_aliases_from_yaml(&edit_model_alias_with_tier_in_yaml_for_mapping(&created, "sol-ultrafast", &resolved, "sol-fast", "high", Some("priority"), None).unwrap()).unwrap()[0].service_tier, "priority");
    let disabled = edit_model_alias_with_tier_in_yaml_for_mapping(&created, "sol-ultrafast", &resolved, "sol-high", "high", None, None).unwrap();
    assert!(speed_aliases_from_yaml(&disabled).unwrap().is_empty());
    assert_eq!(thinking_aliases_from_yaml(&disabled).unwrap()[0].effort.as_deref(), Some("high"));
    assert!(add_model_alias_with_tier_to_yaml("{}", &source, "invalid", "", Some("invalid")).is_err());
    let removed = remove_thinking_alias_from_yaml(&created, "sol-ultrafast").unwrap();
    assert_not_contains(&removed, &["ultrafast"]);
    assert_contains(&removed, &["debug: true"]);
}

#[test]
fn ultrafast_alias_edits_raw_tier_without_changing_unrelated_params() {
    let input = "oauth-model-alias:\n  codex: [{name: gpt-6.1-sol, alias: sol, fork: true}]\npayload:\n  override-raw:\n    - models: [{name: sol, protocol: codex}]\n      params: {service_tier: '\"priority\"', temperature: '0.2'}\n";
    let source = resolve_model_alias_edit_source_for_mapping(input, "sol", &[], None).unwrap();
    let value: serde_json::Value = serde_norway::from_str(&edit_model_alias_with_tier_in_yaml_for_mapping(input, "sol", &source, "sol", "", Some("ultrafast"), None).unwrap()).unwrap();
    assert_eq!((&value["payload"]["override-raw"][0]["params"]["service_tier"], &value["payload"]["override-raw"][0]["params"]["temperature"]), (&serde_json::json!("\"ultrafast\""), &serde_json::json!("0.2")));
}
