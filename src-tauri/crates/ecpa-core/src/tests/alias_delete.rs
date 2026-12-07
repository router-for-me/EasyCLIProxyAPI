use super::support::*;
use super::*;

fn json(content: &str) -> serde_json::Value {
    serde_json::to_value(serde_norway::from_str::<serde_norway::Value>(content).unwrap()).unwrap()
}

fn remove_for(yaml: &str, alias: &str, ch: Option<&str>, speed: bool) -> Result<String, String> {
    match (speed, ch) {
        (true, Some(c)) => remove_speed_alias_from_yaml_for_channel(yaml, alias, Some(c)),
        (false, Some(c)) => remove_thinking_alias_from_yaml_for_channel(yaml, alias, Some(c)),
        (true, None) => remove_speed_alias_from_yaml(yaml, alias),
        (false, None) => remove_thinking_alias_from_yaml(yaml, alias),
    }
}

fn base_source(yaml: &str, model: &str) -> ResolvedThinkingAliasSource {
    resolved_alias_sources(yaml, &[], &test_agent_models(&[model]), false)
        .unwrap()
        .into_iter()
        .find(|s| s.source.model == model)
        .unwrap()
}

#[test]
fn plain_api_aliases_can_be_deleted_for_every_provider() {
    for section in MODEL_ALIAS_CONFIG_SECTIONS {
        let original = format!("{section}:\n  - name: provider\n    models: [{{name: model-a}}, {{name: model-b, alias: keep}}]\n");
        let created = add_model_alias_to_yaml(&original, &base_source(&original, "model-a"), "plain", "", false).unwrap();
        assert!(thinking_aliases_from_yaml(&created).unwrap().iter().any(|e| e.alias == "plain" && e.effort.is_none()));
        assert_eq!(json(&remove_thinking_alias_from_yaml(&created, "plain").unwrap()), json(&original), "{section}");
    }
}

#[test]
fn api_alias_can_be_deleted_after_editing_away_all_options() {
    for section in MODEL_ALIAS_CONFIG_SECTIONS {
        let original = format!("{section}:\n  - name: provider\n    models: [{{name: model-a}}]\n");
        let source = base_source(&original, "model-a");
        let created = add_model_alias_to_yaml(&original, &source, "editable", "high", alias_source_supports_fast(&source)).unwrap();
        let edit_source = resolve_model_alias_edit_source(&created, "editable", &[]).unwrap();
        let edited = edit_model_alias_in_yaml(&created, "editable", &edit_source, "editable", "", false).unwrap();
        let ctx = model_alias_edit_context(&edited, "editable", &[]).unwrap();
        assert_eq!((ctx.effort, ctx.fast), (None, false));
        assert_eq!(json(&remove_thinking_alias_from_yaml(&edited, "editable").unwrap()), json(&original), "{section}");
    }
}

#[test]
fn plain_alias_deletion_preserves_real_models_with_the_same_name() {
    let original = "openai-compatibility:\n  - name: provider\n    models: [plain, {name: plain}, {name: plain, alias: plain}, {name: model-a, alias: plain}]\n";
    let deleted = remove_thinking_alias_from_yaml(original, "plain").unwrap();
    assert_eq!(json(&deleted)["openai-compatibility"][0]["models"], serde_json::json!(["plain", {"name": "plain"}, {"name": "plain", "alias": "plain"}]));
    assert!(remove_thinking_alias_from_yaml(&deleted, "plain").is_err());
}

#[test]
fn channel_deletion_preserves_other_protocols_and_shared_models() {
    let original = "oauth-model-alias:\n  codex: [{name: model-a, alias: shared}]\n  claude: [{name: model-b, alias: shared}]\npayload:\n  override:\n    - models: [{name: shared, protocol: codex}]\n      params: {reasoning.effort: high, service_tier: priority}\n    - models: [{name: shared, protocol: claude}, {name: other, protocol: codex}]\n      params: {output_config.effort: high}\n";
    for speed in [false, true] {
        let deleted = remove_for(original, "shared", Some("codex"), speed).unwrap();
        let entries = thinking_aliases_from_yaml(&deleted).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].oauth_channel.as_deref(), entries[0].effort.as_deref()), (Some("claude"), Some("high")));
        assert_eq!(json(&deleted)["payload"]["override"], serde_json::json!([json(original)["payload"]["override"][1]]));
    }
}

#[test]
fn channel_deletion_preserves_wildcard_rules_for_surviving_aliases() {
    for protocol in ["", ", protocol: ''"] {
        let original = format!("oauth-model-alias:\n  codex: [{{name: model-a, alias: shared}}]\n  claude: [{{name: model-b, alias: shared}}]\npayload:\n  override:\n    - models: [{{name: shared{protocol}}}]\n      params: {{reasoning.effort: high, output_config.effort: high, service_tier: priority}}\n");
        for speed in [false, true] {
            let deleted = remove_for(&original, "shared", Some("codex"), speed).unwrap();
            assert_eq!(json(&deleted)["payload"], json(&original)["payload"]);
            let deleted = remove_thinking_alias_from_yaml_for_channel(&deleted, "shared", Some("claude")).unwrap();
            assert!(json(&deleted).get("payload").is_none());
        }
    }
}

#[test]
fn channel_deletion_preserves_rules_used_by_same_protocol_mappings() {
    for surviving in [
        "  xai: [{name: model-b, alias: shared}]\n",
        "codex-api-key:\n  - models: [{name: model-b, alias: shared}]\n",
        "codex-api-key:\n  - models: [{name: shared}]\n",
    ] {
        let original = format!("oauth-model-alias:\n  codex: [{{name: model-a, alias: shared}}]\n{surviving}payload:\n  override:\n    - models: [{{name: shared, protocol: codex}}]\n      params: {{reasoning.effort: high, service_tier: priority}}\n");
        for speed in [false, true] {
            let deleted = remove_for(&original, "shared", Some("codex"), speed).unwrap();
            assert_eq!(json(&deleted)["payload"], json(&original)["payload"]);
            assert!(json(&deleted)["oauth-model-alias"].get("codex").is_none());
        }
    }
}

#[test]
fn raw_alias_options_do_not_survive_deletion_and_recreation() {
    let original = "oauth-model-alias:\n  codex: [{name: model-a, alias: reused, fork: true}]\npayload:\n  override-raw:\n    - models: [{name: reused, protocol: codex}]\n      params: {reasoning.effort: '\"high\"', service_tier: '\"priority\"'}\n";
    let source = test_codex_oauth_thinking_source("model-a");
    for speed in [false, true] {
        let deleted = remove_for(original, "reused", None, speed).unwrap();
        assert!(json(&deleted).get("payload").is_none());
        let recreated = add_model_alias_to_yaml(&deleted, &source, "reused", "low", false).unwrap();
        let ctx = model_alias_edit_context(&recreated, "reused", &[]).unwrap();
        assert_eq!((ctx.effort.as_deref(), ctx.fast), (Some("low"), false));
    }
}

#[test]
fn creation_cleans_orphaned_raw_options_for_model_and_speed_aliases() {
    let original = "payload:\n  override-raw:\n    - models: [{name: reused, protocol: codex}]\n      params: {reasoning.effort: '\"high\"', service_tier: '\"priority\"', temperature: '0.2'}\n    - models: [{name: reused, protocol: claude}]\n      params: {output_config.effort: '\"high\"'}\n";
    let source = test_codex_oauth_thinking_source("model-a");
    for speed in [false, true] {
        let created = if speed { add_speed_alias_to_yaml(original, &source, "reused") } else { add_model_alias_to_yaml(original, &source, "reused", "low", false) }.unwrap();
        let ctx = model_alias_edit_context(&created, "reused", &[]).unwrap();
        assert_eq!((ctx.effort.as_deref(), ctx.fast), (if speed { None } else { Some("low") }, speed));
        let rules = &json(&created)["payload"]["override-raw"];
        assert_eq!(rules[0]["params"], serde_json::json!({"temperature": "0.2"}));
        assert_eq!(rules[1], json(original)["payload"]["override-raw"][1]);
    }
}

#[test]
fn option_cleanup_preserves_shared_models_conditions_and_unrelated_parameters() {
    for (section, effort, tier, temp) in [("override", "high", "priority", "0.2"), ("override-raw", "'\"high\"'", "'\"priority\"'", "'0.2'")] {
        let original = format!("oauth-model-alias:\n  codex: [{{name: model-a, alias: shared}}]\n  claude: [{{name: model-b, alias: shared}}]\npayload:\n  {section}:\n    - models:\n        - name: shared\n          protocol: codex\n          headers: {{X-Client: premium}}\n          from-protocol: responses\n        - name: other\n          protocol: codex\n        - name: shared\n          protocol: claude\n      params: {{reasoning.effort: {effort}, service_tier: {tier}, temperature: {temp}}}\n      match: [{{metadata.client: codex}}]\n  default:\n    - models: [{{name: shared}}]\n      params: {{max_tokens: 4096}}\n  default-raw:\n    - models: [{{name: shared}}]\n      params: {{top_p: '0.9'}}\n  filter:\n    - models: [{{name: shared}}]\n      params: [metadata.internal]\n");
        let before = json(&original);
        let after = json(&remove_thinking_alias_from_yaml_for_channel(&original, "shared", Some("codex")).unwrap());
        let orig_rule = &before["payload"][section][0];
        let (mut shared, mut retained) = (orig_rule.clone(), orig_rule.clone());
        shared["models"].as_array_mut().unwrap().remove(0);
        retained["models"].as_array_mut().unwrap().truncate(1);
        for k in ["reasoning.effort", "service_tier"] { retained["params"].as_object_mut().unwrap().remove(k); }
        assert_eq!(after["payload"][section], serde_json::json!([shared, retained]));
        for k in ["default", "default-raw", "filter"] { assert_eq!(after["payload"][k], before["payload"][k]); }
        assert_eq!(after["oauth-model-alias"]["claude"], before["oauth-model-alias"]["claude"]);
    }
}

#[test]
fn raw_cleanup_removes_every_supported_effort_key_with_wildcard_protocols() {
    for key in ALIAS_EFFORT_KEYS {
        for protocol in ["", ", protocol: ''"] {
            let original = format!("oauth-model-alias:\n  codex: [{{name: model-a, alias: reused}}]\npayload:\n  override-raw:\n    - models: [{{name: reused{protocol}}}]\n      params: {{{key}: '\"high\"', service_tier: '\"priority\"'}}\n");
            assert!(json(&remove_thinking_alias_from_yaml(&original, "reused").unwrap()).get("payload").is_none(), "{key}");
        }
    }
}

/// Editing one alias must not depend on whether any other setting is present.
#[test]
fn deletion_succeeds_with_an_api_key_provider_and_trailing_comment_block() {
    let original = "port: 8317\nopenai-compatibility:\n  - name: provider\n    base-url: https://example.test/v1\n    models: [deepseek-v4-flash, {name: deepseek-v4.1-flash, alias: deepseek-flash-fl}]\n\n# region: keep [draft] comments verbatim\n";
    let deleted = remove_thinking_alias_from_yaml(original, "deepseek-flash-fl").unwrap();
    assert_eq!(json(&deleted)["openai-compatibility"][0]["models"], serde_json::json!(["deepseek-v4-flash"]));
    assert!(deleted.contains("# region: keep [draft] comments verbatim"), "{deleted}");
}
