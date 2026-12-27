use super::support::*;
use super::*;
use serde_json::{json, Value};

const MANAGED: &str = "EasyCLIProxyAPI managed Claude Desktop mapping";
const ROUTES: [&str; 3] = [CLAUDE_DESKTOP_OPUS_MODEL_ID, CLAUDE_DESKTOP_SONNET_MODEL_ID, CLAUDE_DESKTOP_HAIKU_MODEL_ID];

fn cm(e: &[(&str, &str)]) -> ClaudeDesktopModelMappings { custom_desktop_mappings(e) }
fn all(m: &str) -> ClaudeDesktopModelMappings { ClaudeDesktopModelMappings::all(m) }
fn tm(n: &[&str]) -> Vec<AgentModelOption> { test_agent_models(n) }
fn codex(models: &str) -> String { format!("codex-api-key:\n  - models: [{models}]\n") }
fn sync(yaml: &str, m: &ClaudeDesktopModelMappings, models: &[AgentModelOption]) -> Result<String, String> {
    ensure_claude_desktop_model_aliases_in_yaml(yaml, m, models)
}
fn sync_doc(yaml: &str, m: &ClaudeDesktopModelMappings, models: &[AgentModelOption]) -> Value {
    yaml_json(&sync(yaml, m, models).unwrap())
}
fn profile(model: &str, models: &[AgentModelOption], m: &ClaudeDesktopModelMappings) -> Value {
    parse_json(&build_claude_desktop_profile(None, "http://localhost:8317", "key", model, models, Some(m)).unwrap())
}
fn resolve_m(models: &[AgentModelOption], sel: &str, m: ClaudeDesktopModelMappings) -> Result<Option<ClaudeDesktopModelMappings>, String> {
    resolve_claude_desktop_model_mappings(AgentClient::ClaudeDesktop, models, sel, Some(m))
}
fn models_of<'a>(doc: &'a Value, section: &str, idx: usize) -> &'a [Value] {
    doc[section][idx]["models"].as_array().unwrap()
}
fn has_alias(entries: &[Value], name: &str, alias: &str) -> bool {
    entries.iter().any(|e| e["name"] == name && e["alias"] == alias)
}

#[test]
fn desktop_alias_validation_and_normalization() {
    for alias in [
        "claude-grok-4.6", "claude-opus-gpt-5", "claude-gemini", "claude-deepseek", "claude-opus-phi4",
        "claude-opus-k2.5", "claude-m2.1", "claude-ling", "claude-unic", "claude-ds-test",
    ] {
        assert!(!valid_claude_desktop_alias(alias) && !is_claude_native_model_id(alias), "{alias}");
        assert!(validate_claude_desktop_entries(cm(&[("gpt-one", alias)]).desktop_models.as_ref().unwrap()).is_err());
    }
    for alias in [
        "claude-opus-5", "claude-sonnet-5", "claude-haiku-4-5", "claude-fable-5-1",
        "claude-opus-personal", "claude-linguist", "claude-unicorn", "claude-ranking2.1",
    ] {
        assert!(valid_claude_desktop_alias(alias), "{alias}");
    }

    let models = tm(&["gpt-one"]);
    let resolved = resolve_m(&models, "gpt-one", cm(&[("gpt-one", " claude-sonnet-4-6 ")])).unwrap().unwrap();
    assert_eq!((resolved.sonnet.as_str(), resolved.desktop_models.as_ref().unwrap()[0].alias.as_str()), ("gpt-one", "claude-sonnet-4-6"));
    for entries in [
        vec![], vec![("", "")], vec![("gpt-one", "gpt-alias")], vec![("two words", "claude-sonnet-4-6")],
        vec![("claude-sonnet-4-6", ""), ("gpt-one", "claude-sonnet-4-6")],
        vec![("gpt-one", "claude-sonnet-4-6"), ("gpt-one", "claude-sonnet-4-6")],
    ] {
        assert!(resolve_m(&models, "gpt-one", cm(&entries)).is_err());
    }

    for (raw_model, raw_alias, expected, check_profile) in [
        (" claude-sonnet-custom-7 ", "  ", "claude-sonnet-custom-7", true),
        ("", "claude-sonnet-custom-7", "claude-sonnet-custom-7", false),
        ("anthropic/claude-opus-5", " ANTHROPIC/CLAUDE-OPUS-5 ", "anthropic/claude-opus-5", false),
    ] {
        let m = cm(&[(raw_model, raw_alias)]);
        let model = if raw_model == "anthropic/claude-opus-5" {
            String::new()
        } else {
            let rm = resolve_agent_configuration_model(AgentClient::ClaudeDesktop, &[], "", Some(&m)).unwrap();
            assert_eq!(rm, expected);
            rm
        };
        let resolved = resolve_m(&[], &model, m).unwrap().unwrap();
        let entry = &resolved.desktop_models.as_ref().unwrap()[0];
        assert!(entry.model == expected && entry.alias.is_empty());
        if check_profile {
            assert_eq!(resolved.sonnet, expected);
            let p = profile(&model, &[], &resolved);
            assert_eq!((&p["inferenceModels"][0]["name"], &p["inferenceModels"][0]["labelOverride"]), (&json!(expected), &json!(expected)));
            let input = codex("{name: gpt-one}");
            assert_eq!(sync_doc(&input, &resolved, &[]), yaml_json(&input));
            assert!(resolve_agent_configuration_model(AgentClient::ClaudeCode, &[], &model, Some(&resolved)).is_err());
        }
    }
}

#[test]
fn desktop_custom_routing_replaces_clears_and_preserves_yaml() {
    let old = format!("codex-api-key:\n  - models:\n      - name: gpt-one\n      - name: gpt-one\n        alias: claude-grok-4.6\n        display-name: {MANAGED}\n");
    let entries = models_of(&sync_doc(&old, &cm(&[("gpt-one", "claude-opus-personal")]), &[]), "codex-api-key", 0).to_vec();
    assert_eq!((entries.len(), &entries[1]["alias"]), (2, &json!("claude-opus-personal")));

    let verbatim = format!("# Existing core configuration\nrouting:\n  strategy: round-robin\n# Retention duration\n\n  session-affinity-ttl: ''\n# Inherit parent sessions\n\n  session-affinity-subagents: true\ncodex-api-key:\n  - api-key: preserved-key\n    models:\n      - name: model-a\n      - name: model-a\n        alias: claude-opus-custom\n        display-name: {MANAGED}\n");
    for m in [cm(&[("model-a", "claude-opus-custom")]), cm(&[("claude-opus-custom", "")]), all("claude-opus-custom")] {
        assert_eq!(sync(&verbatim, &m, &[]).unwrap(), verbatim);
    }

    let input = codex("{name: gpt-one}, {name: gpt-two}, {name: claude-opus-4-6}");
    let models = tm(&["gpt-one", "gpt-two", "claude-opus-4-6"]);
    let before = sync(&input, &cm(&[("gpt-one", "claude-sonnet-4-6"), ("gpt-two", "claude-haiku-4-5")]), &models).unwrap();
    let direct = cm(&[("gpt-one", ""), ("gpt-two", "claude-haiku-4-5"), ("claude-opus-4-6", "")]);
    let after = sync_doc(&before, &direct, &models);
    let entries = models_of(&after, "codex-api-key", 0);
    assert_eq!(entries.len(), 4);
    assert!(!entries.iter().any(|e| e["alias"] == "claude-sonnet-4-6"));
    assert!(entries.iter().any(|e| e["name"] == "gpt-one" && e.get("alias").is_none()));
    assert!(has_alias(entries, "gpt-two", "claude-haiku-4-5") && entries.iter().any(|e| e["name"] == "claude-opus-4-6"));
    let p = profile("gpt-one", &models, &direct);
    assert_eq!(
        (&p["inferenceModels"][0]["name"], &p["inferenceModels"][0]["labelOverride"], &p["inferenceModels"][1]["name"], &p["inferenceModels"][2]["name"]),
        (&json!("gpt-one"), &json!("gpt-one"), &json!("claude-haiku-4-5"), &json!("claude-opus-4-6"))
    );

    let list_m = cm(&[("gpt-one", "claude-opus-4-6"), ("gpt-two", "claude-sonnet-4-6"), ("gpt-one", "claude-haiku-4-5"), ("gpt-two", "claude-sonnet-4-5")]);
    let two = tm(&["gpt-one", "gpt-two"]);
    let p = profile("gpt-one", &two, &list_m);
    let pe = p["inferenceModels"].as_array().unwrap();
    assert_eq!((pe.len(), &pe[0]["name"], &pe[0]["labelOverride"], &pe[1]["isFamilyDefault"], &pe[3]["isFamilyDefault"]), (4, &json!("claude-opus-4-6"), &json!("gpt-one"), &json!(true), &json!(false)));
    let routed = sync_doc(&codex("{name: gpt-one}, {name: gpt-two}"), &list_m, &two);
    let re = models_of(&routed, "codex-api-key", 0);
    assert_eq!(re.len(), 6);
    for e in list_m.desktop_models.unwrap() {
        assert!(has_alias(re, &e.model, &e.alias));
    }

    let user_yaml = codex("{name: gpt-one}, {name: gpt-two}, {name: gpt-one, alias: claude-user-model}");
    let user_models = tm(&["gpt-one", "gpt-two", "claude-user-model"]);
    let first = sync(&user_yaml, &cm(&[("gpt-one", "claude-opus-4-6"), ("gpt-two", "claude-sonnet-4-6")]), &user_models).unwrap();
    let second = sync_doc(&first, &cm(&[("gpt-two", "claude-haiku-4-5")]), &user_models);
    let entries = models_of(&second, "codex-api-key", 0);
    assert_eq!(entries.len(), 4);
    assert!(entries.iter().any(|m| m["alias"] == "claude-user-model"));
    assert!(!entries.iter().any(|m| m["alias"] == "claude-opus-4-6" || m["alias"] == "claude-sonnet-4-6"));
    assert!(sync(&user_yaml, &cm(&[("gpt-two", "claude-user-model")]), &user_models).unwrap_err().contains("already used by another model"));
    assert!(sync(&user_yaml, &cm(&[("gpt-two", "claude-native-model")]), &tm(&["gpt-two", "claude-native-model"])).is_err());
    let dup = format!("{first}openai-compatibility:\n  - models: [{{name: claude-opus-4-6}}]\n");
    assert!(sync(&dup, &cm(&[("gpt-two", "claude-opus-4-6")]), &user_models).is_err());
}

#[test]
fn desktop_occupied_alias_manual_source_and_alias_options() {
    let input = codex("{name: gemini-3.8-flash-high}, {name: claude-opus-5}");
    let mut m = cm(&[("gemini-3.8-flash-high", "claude-opus-5")]);
    assign_available_claude_desktop_aliases(&mut m, &[], &input).unwrap();
    assert_eq!(m.desktop_models.as_ref().unwrap()[0].alias, "claude-opus-5-cc");
    assert!(has_alias(models_of(&sync_doc(&input, &m, &[]), "codex-api-key", 0), "gemini-3.8-flash-high", "claude-opus-5-cc"));
    assert_eq!(profile("gemini-3.8-flash-high", &[], &m)["inferenceModels"][0]["name"], "claude-opus-5-cc");

    let managed = format!("codex-api-key:\n  - models:\n      - name: gemini-3.8-flash-high\n      - name: gemini-3.8-flash-high\n        alias: claude-fable-5\n        display-name: {MANAGED}\n");
    for (yaml, list, alias, expected) in [
        (codex("{name: gemini-3.8-flash-high}"), &["gemini-3.8-flash-high", "claude-fable-5"][..], "claude-fable-5", Some("claude-fable-5-cc")),
        (managed, &[][..], "claude-fable-5", Some("claude-fable-5")),
        (codex("{name: claude-opus-5}, {name: claude-opus-5-cc}, {name: gemini-3.8-flash-high}"), &[][..], "claude-opus-5", None),
    ] {
        let mut mm = cm(&[("gemini-3.8-flash-high", alias)]);
        let res = assign_available_claude_desktop_aliases(&mut mm, &tm(list), &yaml);
        match expected {
            Some(exp) => { res.unwrap(); assert_eq!(mm.desktop_models.as_ref().unwrap()[0].alias, exp); }
            None => assert!(res.unwrap_err().contains("already used by another model")),
        }
    }

    let raw = cm(&[(" manual-model ", "claude-opus-5")]);
    let model = resolve_agent_configuration_model(AgentClient::ClaudeDesktop, &[], "", Some(&raw)).unwrap();
    assert_eq!(model, "manual-model");
    let resolved = resolve_m(&[], &model, raw).unwrap().unwrap();
    let routed = sync_doc("openai-compatibility:\n  - name: manual-provider\n    models: [{name: manual-model}]\n", &resolved, &[]);
    assert!(has_alias(models_of(&routed, "openai-compatibility", 0), &model, "claude-opus-5"));
    assert!(sync("{}", &resolved, &[]).unwrap_err().contains("CPA configuration source for model manual-model"));

    let models = vec![model_opt("gpt-high").alias("gpt-one", true)];
    let mut ctx_m = cm(&[("gpt-high", "claude-opus-4-6")]);
    ctx_m.desktop_models.as_mut().unwrap()[0].context_1m = true;
    let entry = &sync_doc(&codex("{name: gpt-one, alias: gpt-high, reasoning-effort: high}"), &ctx_m, &models)["codex-api-key"][0]["models"][1];
    assert_eq!((&entry["name"], &entry["reasoning-effort"]), (&json!("gpt-one"), &json!("high")));
    let p = profile("gpt-high", &models, &ctx_m);
    assert_eq!((&p["inferenceModels"][0]["name"], &p["inferenceModels"][0]["labelOverride"], &p["inferenceModels"][0]["supports1m"]), (&json!("claude-opus-4-6"), &json!("gpt-high"), &json!(true)));
}

#[test]
fn desktop_routes_switching_collisions_and_provider_placement() {
    let input = "codex-api-key:\n  - api-key: codex-test-key\n    base-url: https://codex.example.test\n    proxy-url: socks5://127.0.0.1:1080\n    models: [{name: model-a}, {name: model-b}]\nopenai-compatibility:\n  - name: other\n    disabled: true\n    api-key-entries: [{api-key: other-test-key}]\n    models: [{name: other-model}]\npayload:\n  override:\n    - models: [{name: other-model}]\n      params: {custom: retained}\n";
    let before = yaml_json(input);
    let mut content = input.to_string();
    let models = tm(&["model-a", "model-b"]);
    for selected in ["model-a", "model-b", "model-b"] {
        content = sync(&content, &all(selected), &models).unwrap();
        let mut after = yaml_json(&content);
        let list = after["codex-api-key"][0]["models"].as_array_mut().unwrap();
        assert_eq!(list.len(), 5);
        for route in ROUTES { assert!(has_alias(list, selected, route)); }
        list.retain(|m| m.get("display-name").is_none());
        assert_eq!(after, before);
    }

    for (name, m, list) in [
        (ROUTES[0], ClaudeDesktopModelMappings { opus: ROUTES[0].into(), sonnet: ROUTES[1].into(), haiku: ROUTES[2].into(), ..all("") }, &ROUTES[..]),
        (LEGACY_CLAUDE_DESKTOP_MODEL_IDS[0], all(LEGACY_CLAUDE_DESKTOP_MODEL_IDS[0]), &LEGACY_CLAUDE_DESKTOP_MODEL_IDS[..1]),
    ] {
        let after = sync_doc(&codex(&format!("{{name: {name}}}")), &m, &tm(list));
        let entries = models_of(&after, "codex-api-key", 0);
        assert_eq!((entries.len(), &entries[0]["name"], entries[0].get("alias").is_none()), (1, &json!(name), true));
    }

    for (yaml, section, model, alias) in [
        ("codex-api-key:\n  - api-key: test-key\nopenai-compatibility:\n  - name: test-openai\n", "codex-api-key", "gpt-5-preview", "claude-opus-5"),
        ("openai-compatibility:\n  - name: my-custom-endpoint\n    api-key: my-key\n", "openai-compatibility", "my-custom-llm", "claude-sonnet-5"),
    ] {
        assert!(has_alias(models_of(&sync_doc(yaml, &cm(&[(model, alias)]), &[]), section, 0), model, alias));
    }

    let stable = format!("gemini-api-key:\n  - api-key: gemini-key\n    models: [{{name: shared-model}}]\ncodex-api-key:\n  - api-key: codex-key\n    models:\n      - name: shared-model\n      - name: shared-model\n        alias: claude-sonnet-5-cc\n        display-name: {MANAGED}\n");
    assert_eq!(sync_doc(&stable, &cm(&[("shared-model", "claude-sonnet-5-cc")]), &[]), yaml_json(&stable), "A valid existing route changed provider during an unchanged save");
}

#[test]
fn desktop_routes_exclusions_disabled_providers_and_oauth_repair() {
    for section in ["xai-api-key", "meta-api-key", "vertex-api-key", "interactions-api-key"] {
        let initial = format!("{section}:\n  - api-key: test-key\n    models: [{{name: source-model}}]\noauth-model-alias:\n  xai:\n    - name: source-model\n      alias: claude-sonnet-5-cc\n      fork: true\n      display-name: {MANAGED}\n");
        let m = cm(&[("source-model", "claude-sonnet-5-cc")]);
        let rendered = sync(&initial, &m, &[]).unwrap();
        let parsed = yaml_json(&rendered);
        assert!(models_of(&parsed, section, 0).iter().any(|e| e["alias"] == "claude-sonnet-5-cc"));
        assert!(!parsed["oauth-model-alias"]["xai"].as_array().is_some_and(|es| es.iter().any(|e| e["alias"] == "claude-sonnet-5-cc")));
        assert_eq!(sync(&rendered, &m, &[]).unwrap(), rendered);
    }

    let m = cm(&[("model-a", "claude-opus-5")]);
    for excluded in ["*", "model-a", "model-*", "claude-opus-5", " CLAUDE-* ", "*-opus-*", "claude-*-5"] {
        let input = format!("codex-api-key:\n  - api-key: excluded-key\n    excluded-models: ['{excluded}']\n    models: [{{name: model-a}}]\n  - api-key: active-key\n    models: [{{name: model-a, context-length: 123456}}]\n");
        let after = sync_doc(&input, &m, &[]);
        assert_eq!(after["codex-api-key"][0], yaml_json(&input)["codex-api-key"][0], "{excluded}");
        assert_eq!((&after["codex-api-key"][1]["models"][1]["alias"], &after["codex-api-key"][1]["models"][1]["context-length"]), (&json!("claude-opus-5"), &json!(123456)), "{excluded}");
    }

    let skip_disabled = "openai-compatibility:\n  - name: disabled-provider\n    disabled: true\n    models: [{name: model-a}]\n  - name: enabled-provider\n    models: [{name: model-a}]\n";
    let after = sync_doc(skip_disabled, &all("model-a"), &tm(&["model-a"]));
    assert_eq!(after["openai-compatibility"][0], yaml_json(skip_disabled)["openai-compatibility"][0]);
    assert_eq!(models_of(&after, "openai-compatibility", 1).len(), 4);

    for entry in ["{name: model-a}".to_string(), format!("{{name: model-a, alias: {}}}", ROUTES[0])] {
        let input = format!("openai-compatibility:\n  - name: disabled-provider\n    disabled: true\n    models: [{entry}]\n");
        assert!(sync(&input, &all("model-a"), &tm(&["model-a"])).is_err());
    }

    for exclusions in ["disabled: true", "excluded-models: ['*']", "excluded-models: ['MODEL-*']"] {
        let input = format!("codex-api-key:\n  - {exclusions}\n    models: [{{name: other-model, alias: model-a}}]\n  - models: [{{name: model-a}}]\n");
        let mut models = tm(&["model-a"]);
        mark_configured_agent_model_aliases(&mut models, &input).unwrap();
        assert!(!models[0].is_alias, "{exclusions}");
    }

    let grok_m = cm(&[("grok-4.6", "claude-opus-4-5")]);
    for input in [
        format!("xai-api-key:\n  - api-key: key\n    excluded-models: [grok-4.6]\n    models: [{{name: grok-4.6}}]\noauth-model-alias:\n  xai:\n    - name: grok-4.6\n      alias: claude-opus-4-5\n      fork: true\n      display-name: {MANAGED}\n"),
        format!("xai-api-key:\n  - excluded-models: [grok-4.6]\n    models:\n      - name: grok-4.6\n      - name: grok-4.6\n        alias: claude-opus-4-5\n        display-name: {MANAGED}\n"),
    ] {
        let res = sync(&input, &grok_m, &[]);
        assert!(res.is_err(), "Excluded source was accepted as usable: {res:?}");
    }

    let defs = [OAuthModelDefinitions {
        channel: "xai".into(),
        models: vec![CodexModelDefinition { id: "grok-4.6".into(), display_name: None, description: None, context_window: None, reasoning_levels: vec![], supports_tools: None }],
    }];
    for restriction in ["disabled: true", "excluded-models: ['grok-*']"] {
        let input = format!("xai-api-key:\n  - {restriction}\n    models: [{{name: grok-4.6}}]\noauth-model-alias:\n  xai:\n    - name: grok-4.6\n      alias: claude-opus-4-5\n      fork: true\n      display-name: {MANAGED}\n");
        assert!(sync(&input, &grok_m, &[]).is_err());
        let updated = ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml(&input, &grok_m, &[], &defs).unwrap();
        assert_eq!(yaml_json(&updated), yaml_json(&input));
    }
}

#[test]
fn legacy_desktop_alias_reconfiguration_and_fallbacks() {
    let opus = ROUTES[0];
    let alias_only = format!("codex-api-key:\n  - api-key: preserved-key\n    base-url: https://example.test\n    models:\n      - name: model-a\n        alias: {opus}\n        context-length: 123456\n");
    let (m_a, models_a) = (all("model-a"), tm(&["model-a"]));
    let updated = sync(&alias_only, &m_a, &models_a).unwrap();
    let after = yaml_json(&updated);
    let mut provider = after["codex-api-key"][0].clone();
    let entries = provider.as_object_mut().unwrap().remove("models").unwrap();
    let mut original = yaml_json(&alias_only)["codex-api-key"][0].clone();
    original.as_object_mut().unwrap().remove("models");
    assert_eq!(provider, original);
    for route in ROUTES {
        let entry = entries.as_array().unwrap().iter().find(|m| m["alias"] == route).unwrap();
        assert_eq!((&entry["name"], &entry["context-length"]), (&json!("model-a"), &json!(123456)));
    }
    assert_eq!(sync_doc(&updated, &m_a, &models_a), after);

    let after = sync_doc(&format!("codex-api-key:\n  - api-key: preserved-key\n    models: [{{name: model-a, alias: {opus}}}]\n"), &all(opus), &tm(&[opus]));
    let entries = models_of(&after, "codex-api-key", 0);
    assert!(entries.iter().all(|m| m["name"] == "model-a") && entries.iter().any(|m| m["alias"] == opus));

    for channel in ["codex", "antigravity"] {
        let input = format!("oauth-model-alias:\n  {channel}:\n    - name: old-model\n      alias: {opus}\n      fork: true\n      custom: {{retained: true}}\n");
        let after = sync_doc(&input, &all("old-model"), &tm(&["old-model"]));
        let entries = after["oauth-model-alias"][channel].as_array().unwrap();
        assert_eq!(entries.len(), 3);
        assert!(entries.iter().all(|e| e["name"] == "old-model" && e["fork"] == true && e["custom"]["retained"] == true));
        if channel == "antigravity" { assert!(entries.iter().all(|e| e["force-mapping"] == true)); }
    }

    let after = sync_doc(
        &codex(&format!("{{name: old-model, alias: {opus}}}, {{name: new-model}}")),
        &ClaudeDesktopModelMappings { sonnet: "old-model".into(), ..all("new-model") },
        &tm(&["old-model", "new-model"]),
    );
    let entries = models_of(&after, "codex-api-key", 0);
    for (alias, source) in [(ROUTES[0], "new-model"), (ROUTES[1], "old-model"), (ROUTES[2], "new-model")] {
        assert!(has_alias(entries, source, alias));
    }

    let fallback = "codex-api-key:\n  - models: [{name: chosen-model, alias: unrelated-alias}]\noauth-model-alias:\n  codex:\n    - name: actual-upstream\n      alias: chosen-model\n      fork: true\n";
    let after = sync_doc(fallback, &all("chosen-model"), &tm(&["chosen-model"]));
    assert_eq!(after["codex-api-key"], yaml_json(fallback)["codex-api-key"]);
    let entries = after["oauth-model-alias"]["codex"].as_array().unwrap();
    assert!(entries.len() == 4 && entries.iter().all(|e| e["name"] == "actual-upstream"));
}

#[test]
fn desktop_routes_repair_managed_aliases_on_excluded_providers() {
    for mappings in [cm(&[("model-a", "claude-opus-5")]), all("model-a")] {
        let initial = "codex-api-key:\n  - api-key: old-key\n    models: [{name: model-a}]\n";
        let configured = sync(initial, &mappings, &[]).unwrap();
        for excluded in ["*", "claude-*"] {
            let mut blocked = yaml_json(&configured);
            blocked["codex-api-key"][0]["excluded-models"] = json!([excluded]);
            assert!(sync(&serde_norway::to_string(&blocked).unwrap(), &mappings, &[]).is_err());
            blocked["codex-api-key"].as_array_mut().unwrap().push(json!({"api-key":"active-key","models":[{"name":"model-a"}]}));
            let input = serde_norway::to_string(&blocked).unwrap();
            let repaired = sync(&input, &mappings, &[]).unwrap();
            let after = yaml_json(&repaired);
            assert_eq!((&after["codex-api-key"][0]["excluded-models"], &after["codex-api-key"][0]["models"]), (&json!([excluded]), &json!([{"name": "model-a"}])));
            assert_eq!(models_of(&after, "codex-api-key", 1).len(), if mappings.desktop_models.is_some() { 2 } else { 4 });
            assert_eq!(sync(&repaired, &mappings, &[]).unwrap(), repaired);
        }
    }
}

#[test]
fn desktop_routes_move_from_disabled_provider_to_enabled_source() {
    let (models, mappings) = (tm(&["grok-4.6"]), all("grok-4.6"));
    let configured = sync("openai-compatibility:\n  - name: disabled-provider\n    models: [{name: grok-4.6}]\n", &mappings, &models).unwrap();
    let mut disabled = yaml_json(&configured);
    disabled["openai-compatibility"][0]["disabled"] = json!(true);
    disabled["codex-api-key"] = json!([{"models":[{"name":"grok-4.6"}]}]);
    let restored = sync(&serde_norway::to_string(&disabled).unwrap(), &mappings, &models).unwrap();
    let after = yaml_json(&restored);
    assert_eq!(after["openai-compatibility"][0]["disabled"], true);
    assert_eq!(after["openai-compatibility"][0]["models"], json!([{"name": "grok-4.6"}]));
    for route in ROUTES { assert!(has_alias(models_of(&after, "codex-api-key", 0), "grok-4.6", route)); }
    assert_eq!(sync_doc(&restored, &mappings, &models), after);
}

#[test]
#[cfg(target_os = "linux")]
fn desktop_linux_executable_version_probe() {
    let home = TestHome::new("claude-desktop-linux-probe");
    home.write_exec(".local/bin/claude-desktop", "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'Claude Desktop 0.10.1'; exit 0; fi\n");
    assert_eq!(read_claude_desktop_version(&home).as_deref(), Some("Claude Desktop 0.10.1"));
}
