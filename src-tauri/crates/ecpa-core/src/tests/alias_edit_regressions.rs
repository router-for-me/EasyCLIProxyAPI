use super::support::*;
use super::*;

const BASE: &str = "oauth-model-alias:\n  codex:\n    - name: gpt-test\n      alias: my-alias\n      fork: true\n";
const SHARED: &str = "openai-compatibility:\n  - name: Provider\n    models:\n      - {name: first, alias: shared}\n      - {name: second, alias: shared}\npayload:\n  override:\n    - models: [{name: shared, protocol: openai, headers: {X-Client: premium}}]\n      params: {reasoning_effort: high, service_tier: priority, temperature: 0.5}\n";

fn json(content: &str) -> serde_json::Value {
    serde_json::to_value(serde_norway::from_str::<serde_norway::Value>(content).unwrap()).unwrap()
}

fn arr_len(v: &serde_json::Value) -> usize {
    v.as_array().unwrap().len()
}

fn edit_selected(yaml: &str, alias: &str, entry: &ThinkingAliasEntry, new_alias: &str, effort: &str, fast: bool) -> String {
    let source = resolve_model_alias_edit_source_for_mapping(yaml, alias, &[], Some(entry)).unwrap();
    edit_model_alias_in_yaml_for_mapping(yaml, alias, &source, new_alias, effort, fast, Some(entry)).unwrap()
}

fn unchanged_save(content: &str) -> String {
    let ctx = model_alias_edit_context(content, "my-alias", &[]).unwrap();
    let source = resolve_model_alias_edit_source(content, "my-alias", &[]).unwrap();
    edit_model_alias_in_yaml(content, "my-alias", &source, "my-alias", ctx.effort.as_deref().unwrap_or(""), ctx.fast).unwrap()
}

fn assert_noop_preserves(suffix: &str, msg: &str) {
    let content = format!("{BASE}{suffix}");
    assert_eq!(json(&unchanged_save(&content)), json(&content), "{msg}");
}

#[test]
fn alias_shared_rename_keeps_the_other_mapping_and_its_rules() {
    let entries = thinking_aliases_from_yaml(SHARED).unwrap();
    assert_ne!(entries[0].source_model, entries[1].source_model);
    let selected = entries.iter().find(|e| e.source_model == "second").unwrap();
    let val = json(&edit_selected(SHARED, "shared", selected, "renamed", "low", false));
    assert_eq!((&val["openai-compatibility"][0]["models"][0]["alias"], &val["openai-compatibility"][0]["models"][1]["alias"]), (&serde_json::json!("shared"), &serde_json::json!("renamed")));
    let rules = val["payload"]["override"].as_array().unwrap();
    assert_eq!((rules.len(), &rules[0]), (2, &json(SHARED)["payload"]["override"][0]));
    assert_eq!((&rules[1]["models"][0]["name"], &rules[1]["models"][0]["headers"]["X-Client"]), (&serde_json::json!("renamed"), &serde_json::json!("premium")));
    assert_eq!((&rules[1]["params"]["reasoning_effort"], rules[1]["params"].get("service_tier"), &rules[1]["params"]["temperature"]), (&serde_json::json!("low"), None, &serde_json::json!(0.5)));
}

#[test]
fn alias_delete_last_mapping_keeps_an_editable_empty_channel() {
    let source = test_codex_oauth_thinking_source("gpt-test");
    for indent in ["  ", "    "] {
        let input = format!("oauth-model-alias:\n  codex:\n{indent}- name: gpt-test\n{indent}  alias: my-alias\n{indent}  fork: true\ndebug: true\n");
        let entry = thinking_aliases_from_yaml(&input).unwrap().remove(0);
        let deleted = remove_model_alias_mapping_from_yaml(&input, "my-alias", &entry).unwrap();
        assert_eq!(json(&deleted), serde_json::json!({"oauth-model-alias": {"codex": []}, "debug": true}));
        let recreated = add_model_alias_to_yaml(&deleted, &source, "my-alias", "", false).unwrap();
        assert_eq!(json(&recreated), json(&input));
    }
}

#[test]
fn alias_shared_delete_only_removes_the_selected_mapping() {
    let entry = thinking_aliases_from_yaml(SHARED).unwrap().remove(1);
    let val = json(&remove_model_alias_mapping_from_yaml(&format!("debug: true\n{SHARED}"), "shared", &entry).unwrap());
    assert_eq!((&val["debug"], arr_len(&val["openai-compatibility"][0]["models"]), &val["openai-compatibility"][0]["models"][0]["name"], &val["payload"]), (&serde_json::json!(true), 1, &serde_json::json!("first"), &json(SHARED)["payload"]));
}

#[test]
fn alias_shared_edit_follows_source_after_rows_are_reordered() {
    let entry = thinking_aliases_from_yaml(SHARED).unwrap().remove(1);
    let mut latest = json(SHARED);
    latest["openai-compatibility"][0]["models"].as_array_mut().unwrap().swap(0, 1);
    let val = json(&edit_selected(&serde_norway::to_string(&latest).unwrap(), "shared", &entry, "renamed", "high", true));
    let models = &val["openai-compatibility"][0]["models"];
    assert_eq!((&models[0]["name"], &models[0]["alias"], &models[1]["alias"]), (&serde_json::json!("second"), &serde_json::json!("renamed"), &serde_json::json!("shared")));
}

#[test]
fn alias_shared_delete_distinguishes_providers_with_the_same_model() {
    let input = "openai-compatibility:\n  - name: First\n    models: [{name: model, alias: shared}]\n  - name: Second\n    models: [{name: model, alias: shared}]\n";
    let entry = thinking_aliases_from_yaml(input).unwrap().into_iter().find(|e| e.provider == "Second").unwrap();
    let val = json(&remove_model_alias_mapping_from_yaml(input, "shared", &entry).unwrap());
    assert_eq!((arr_len(&val["openai-compatibility"][0]["models"]), arr_len(&val["openai-compatibility"][1]["models"])), (1, 0));
}

#[test]
fn alias_identical_entries_can_be_removed_one_at_a_time() {
    let input = "openai-compatibility:\n  - name: Provider\n    models: [{name: model, alias: shared}, {name: model, alias: shared}]\n";
    let entry = thinking_aliases_from_yaml(input).unwrap().remove(0);
    assert_eq!(thinking_aliases_from_yaml(&remove_model_alias_mapping_from_yaml(input, "shared", &entry).unwrap()).unwrap().len(), 1);
}

#[test]
fn alias_shared_can_use_an_existing_real_model_name() {
    let input = "openai-compatibility:\n  - name: Provider\n    models: [{name: real}, {name: source}]\n";
    let source = resolved_alias_sources(input, &[], &test_agent_models(&["real", "source"]), false)
        .unwrap().into_iter().find(|s| s.source.model == "source").unwrap();
    let updated = add_model_alias_to_yaml(input, &source, "real", "", false).unwrap();
    let entry = thinking_aliases_from_yaml(&updated).unwrap().remove(0);
    let renamed = edit_selected(&updated, "real", &entry, "renamed", "", false);
    assert_eq!(json(&renamed)["openai-compatibility"][0]["models"][0]["name"], "real");
    assert_eq!(thinking_aliases_from_yaml(&renamed).unwrap()[0].alias, "renamed");
}

#[test]
fn alias_shared_creation_preserves_existing_reasoning_and_fast() {
    let input = SHARED.replace("payload:", "      - {name: third}\npayload:");
    let source = resolved_alias_sources(&input, &[], &test_agent_models(&["shared", "third"]), false).unwrap().remove(0);
    let updated = add_model_alias_to_yaml(&input, &source, "shared", "", false).unwrap();
    assert_eq!(thinking_aliases_from_yaml(&updated).unwrap().len(), 3);
    assert_eq!(json(&updated)["payload"], json(SHARED)["payload"]);
}

#[test]
fn alias_shared_source_switch_preserves_rules_used_by_the_old_protocol() {
    let input = SHARED.replace(", protocol: openai", "");
    let selected = thinking_aliases_from_yaml(&input).unwrap().remove(1);
    let source = test_codex_oauth_thinking_source("gpt-test");
    let val = json(&edit_model_alias_in_yaml_for_mapping(&input, "shared", &source, "shared", "high", true, Some(&selected)).unwrap());
    assert_eq!((arr_len(&val["openai-compatibility"][0]["models"]), &val["openai-compatibility"][0]["models"][0]["name"], &val["oauth-model-alias"]["codex"][0]["alias"]), (1, &serde_json::json!("first"), &serde_json::json!("shared")));
    assert_eq!(val["payload"]["override"][0], json(&input)["payload"]["override"][0]);
    assert_eq!((&val["payload"]["override"][1]["models"][0]["protocol"], &val["payload"]["override"][1]["params"]["reasoning.effort"]), (&serde_json::json!("codex"), &serde_json::json!("high")));
}

#[test]
fn alias_regression_noop_preserves_raw_effort_and_fast() {
    assert_noop_preserves("payload:\n  override-raw:\n    - models: [{name: my-alias, protocol: codex}]\n      params: {reasoning.effort: '\"high\"', service_tier: '\"priority\"'}\n", "An unchanged save must preserve raw effort/Fast overrides");
}

#[test]
fn alias_regression_noop_preserves_rules_without_protocol() {
    assert_noop_preserves("payload:\n  override:\n    - models: [{name: my-alias}]\n      params: {reasoning.effort: high, service_tier: priority}\n", "Omitting protocol is a valid match-all selector, not an unset option");
}

#[test]
fn alias_regression_noop_preserves_conditional_effort_and_fast() {
    assert_noop_preserves("payload:\n  override:\n    - models:\n        - name: my-alias\n          protocol: codex\n          headers: {X-Client: premium}\n          from-protocol: responses\n      params: {reasoning.effort: high, service_tier: priority}\n", "An unchanged save must not broaden a conditional override to every request");
}

#[test]
fn alias_regression_rejects_collision_with_real_model() {
    let content = "codex-api-key:\n  - models:\n      - name: my-alias\n      - name: gpt-test\n        alias: my-alias\n";
    assert!(resolve_model_alias_edit_source(content, "my-alias", &[]).is_err());
    let source = resolve_model_alias_edit_source(&content.replace("      - name: my-alias\n", ""), "my-alias", &[]).unwrap();
    assert!(edit_model_alias_in_yaml(content, "my-alias", &source, "renamed", "", false).is_err());
}

#[test]
fn alias_regression_source_id_does_not_retarget_after_reordering() {
    let content = "openai-compatibility:\n  - name: original-provider\n    models: [{name: original-model, alias: my-alias}]\n  - name: intended-provider\n    models: [{name: intended-model}]\n  - name: other-provider\n    models: [{name: other-model}]\n";
    let avail = test_agent_models(&["my-alias", "intended-model", "other-model"]);
    let chosen = resolved_oauth_alias_sources(content, &[], &avail, AliasSourceCapability::Base).unwrap().into_iter().find(|s| s.source.model == "intended-model").unwrap();
    let mut changed = json(content);
    changed["openai-compatibility"].as_array_mut().unwrap().swap(1, 2);
    let resolved = resolved_oauth_alias_sources(&serde_norway::to_string(&changed).unwrap(), &[], &avail, AliasSourceCapability::Base).unwrap().into_iter().find(|s| s.source.id == chosen.source.id);
    assert!(resolved.is_none(), "A stale positional selection must be rejected");
}

#[test]
fn alias_regression_edit_uses_latest_config_after_unrelated_changes() {
    let entry = thinking_aliases_from_yaml(BASE).unwrap().remove(0);
    let latest = format!("debug: true\n{BASE}payload:\n  override:\n    - models: [{{name: unrelated}}]\n      params: {{temperature: 0.5}}\n");
    let updated = edit_selected(&latest, "my-alias", &entry, "renamed", "", false);
    assert_eq!((&json(&updated)["debug"], &json(&updated)["payload"]), (&serde_json::json!(true), &json(&latest)["payload"]));
    assert_eq!(thinking_aliases_from_yaml(&updated).unwrap()[0].alias, "renamed");
}

#[test]
fn alias_regression_readers_use_raw_and_last_override_values() {
    let content = format!("{BASE}payload:\n  override:\n    - models: [{{name: my-alias, protocol: codex}}]\n      params: {{reasoning.effort: high, service_tier: priority}}\n    - models: [{{name: my-alias, protocol: codex}}]\n      params: {{reasoning.effort: low}}\n  override-raw:\n    - models: [{{name: my-alias}}]\n      params: {{service_tier: '\"flex\"'}}\n");
    let ctx = model_alias_edit_context(&content, "my-alias", &[]).unwrap();
    assert_eq!((ctx.effort.as_deref(), ctx.fast), (Some("low"), false));
    assert_eq!(json(&unchanged_save(&content)), json(&content));
    assert_eq!(thinking_aliases_from_yaml(&content).unwrap()[0].effort.as_deref(), Some("low"));
    assert_eq!(speed_aliases_from_yaml(&content).unwrap()[0].service_tier, "flex");
}

#[test]
fn alias_regression_explicit_changes_keep_raw_conditions_and_other_fields() {
    let content = format!("{BASE}payload:\n  override-raw:\n    - models:\n        - name: my-alias\n          protocol: ''\n          headers: {{X-Client: premium}}\n          from-protocol: responses\n          match: [{{metadata.client: codex}}]\n        - name: other-alias\n      params: {{reasoning.effort: '\"high\"', service_tier: '\"priority\"', temperature: '0.2'}}\n");
    let source = resolve_model_alias_edit_source(&content, "my-alias", &[]).unwrap();
    let updated = edit_model_alias_in_yaml(&content, "my-alias", &source, "renamed", "low", true).unwrap();
    let (before, after) = (json(&content), json(&updated));
    assert!(after["payload"]["override"].is_null(), "Existing conditional settings must not produce unconditional rules");
    let rules = after["payload"]["override-raw"].as_array().unwrap();
    assert_eq!((rules.len(), &rules[0]["params"], &rules[0]["models"][0]["name"]), (2, &before["payload"]["override-raw"][0]["params"], &serde_json::json!("other-alias")));
    let mut expected_selector = before["payload"]["override-raw"][0]["models"][0].clone();
    expected_selector["name"] = serde_json::json!("renamed");
    assert_eq!(rules[1]["models"][0], expected_selector);
    assert_eq!(rules[1]["params"], serde_json::json!({"reasoning.effort": "\"low\"", "service_tier": "\"priority\"", "temperature": "0.2"}));
    let ctx = model_alias_edit_context(&updated, "renamed", &[]).unwrap();
    assert_eq!((ctx.effort.as_deref(), ctx.fast), (Some("low"), true));
}

#[test]
fn alias_regression_toggle_fast_preserves_distinct_conditional_efforts() {
    let content = format!("{BASE}payload:\n  override:\n    - models: [{{name: my-alias, protocol: codex, headers: {{X-Client: a}}}}]\n      params: {{reasoning.effort: low, service_tier: flex}}\n    - models: [{{name: my-alias, protocol: codex, headers: {{X-Client: b}}}}]\n      params: {{reasoning.effort: high, service_tier: flex}}\n");
    let source = resolve_model_alias_edit_source(&content, "my-alias", &[]).unwrap();
    let after = json(&edit_model_alias_in_yaml(&content, "my-alias", &source, "my-alias", "high", true).unwrap());
    let rules = after["payload"]["override"].as_array().unwrap();
    assert_eq!((rules.len(), &rules[0]["params"]["reasoning.effort"], &rules[1]["params"]["reasoning.effort"]), (2, &serde_json::json!("low"), &serde_json::json!("high")));
    for (i, rule) in rules.iter().enumerate() {
        assert_eq!((&rule["models"], &rule["params"]["service_tier"]), (&json(&content)["payload"]["override"][i]["models"], &serde_json::json!("priority")));
    }
}

#[test]
fn alias_regression_provider_change_with_same_model_invalidates_selection() {
    let content = "openai-compatibility:\n  - name: provider\n    base-url: https://one.example/v1\n    models: [{name: shared-model}]\n";
    let models = test_agent_models(&["shared-model"]);
    let orig = resolved_oauth_alias_sources(content, &[], &models, AliasSourceCapability::Base).unwrap();
    let changed = resolved_oauth_alias_sources(&content.replace("one.example", "two.example"), &[], &models, AliasSourceCapability::Base).unwrap();
    assert_eq!(orig[0].source.model, changed[0].source.model);
    assert_ne!(orig[0].source.id, changed[0].source.id);
}

#[test]
fn alias_regression_unchanged_save_keeps_comments_and_empty_rules_byte_for_byte() {
    let content = format!("# custom config\n{BASE}payload: {{override: []}} # keep placeholder\n");
    assert_eq!(unchanged_save(&content), content);
}

#[test]
fn codex_oauth_speed_alias_covers_responses_compaction() {
    let source = test_codex_oauth_thinking_source("gpt-6.3-astra");
    let created = add_model_alias_with_tier_to_yaml("{}\n", &source, "astra-ultra", "high", Some("ultrafast")).unwrap();
    let check = |content: &str, alias: &str, tier: &str| {
        let doc = json(content);
        let rules = doc["payload"]["override"].as_array().unwrap();
        let speed = rules.iter().find(|r| r["params"]["service_tier"] == tier).unwrap();
        assert_eq!(speed["models"], serde_json::json!([
            {"name": alias, "protocol": "codex"},
            {"name": alias, "protocol": "openai-response", "from-protocol": "responses"}
        ]));
        assert_eq!(speed["params"], serde_json::json!({"service_tier": tier}));
        let reasoning = rules.iter().find(|r| r["params"]["reasoning.effort"] == "high").unwrap();
        assert_eq!(reasoning["models"], serde_json::json!([{"name":alias, "protocol":"codex"}]));
    };
    check(&created, "astra-ultra", "ultrafast");
    let edit = |content: &str, alias: &str, new_alias: &str, tier: Option<&str>| {
        let resolved = resolve_model_alias_edit_source(content, alias, &[]).unwrap();
        edit_model_alias_with_tier_in_yaml_for_mapping(content, alias, &resolved, new_alias, "high", tier, None).unwrap()
    };
    assert_eq!(edit(&created, "astra-ultra", "astra-ultra", Some("ultrafast")), created);
    let renamed = edit(&created, "astra-ultra", "astra-fast", Some("priority"));
    check(&renamed, "astra-fast", "priority");
    assert!(!renamed.contains("astra-ultra"));
    let disabled = edit(&renamed, "astra-fast", "astra-fast", None);
    assert!(!disabled.contains("openai-response") && !disabled.contains("service_tier"));
    check(&edit(&disabled, "astra-fast", "astra-fast", Some("ultrafast")), "astra-fast", "ultrafast");
    check(&edit(BASE, "my-alias", "astra-ultra", Some("ultrafast")), "astra-ultra", "ultrafast");
    let removed = remove_speed_alias_from_yaml_for_channel(&created, "astra-ultra", Some("codex")).unwrap();
    assert!(!removed.contains("astra-ultra") && !removed.contains("service_tier"));
}

#[test]
fn codex_oauth_speed_alias_upgrades_legacy_tier_without_broadening_custom_rules() {
    let content = format!("{BASE}payload:\n  override:\n    - models: [{{name: my-alias, protocol: codex}}]\n      params: {{service_tier: priority}}\n    - models: [{{name: my-alias, protocol: codex, headers: {{X-Client: premium}}}}]\n      params: {{service_tier: priority}}\n");
    let source = resolve_model_alias_edit_source(&content, "my-alias", &[]).unwrap();
    let saved = unchanged_save(&content);
    assert_eq!(json(&saved)["payload"]["override"][0]["models"][1]["protocol"], "openai-response");
    assert_eq!(unchanged_save(&saved), saved);
    let updated = edit_model_alias_with_tier_in_yaml_for_mapping(&content, "my-alias", &source, "my-alias", "", Some("ultrafast"), None).unwrap();
    let doc = json(&updated);
    let rules = &doc["payload"]["override"];
    assert_eq!(rules[0]["models"][1]["protocol"], "openai-response");
    assert_eq!(rules[0]["params"]["service_tier"], "ultrafast");
    assert_eq!(rules[1]["models"], json(&content)["payload"]["override"][1]["models"]);
}

#[test]
fn codex_oauth_speed_alias_does_not_set_compact_tier_for_a_shared_openai_route() {
    let input = "openai-compatibility:\n  - name: Other\n    models: [{name: other-model, alias: shared}]\n";
    let source = test_codex_oauth_thinking_source("gpt-6.3-astra");
    let shared = add_model_alias_with_tier_to_yaml(input, &source, "shared", "", Some("ultrafast")).unwrap();
    assert!(!shared.contains("openai-response"));
    let entry = thinking_aliases_from_yaml(&shared).unwrap().into_iter().find(|e| e.provider == "Other").unwrap();
    let unique = remove_model_alias_mapping_from_yaml(&shared, "shared", &entry).unwrap();
    assert_eq!(json(&unique)["payload"]["override"][0]["models"][1]["protocol"], "openai-response");
}
