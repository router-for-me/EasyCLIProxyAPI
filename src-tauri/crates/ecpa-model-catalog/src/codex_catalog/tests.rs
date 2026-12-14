use super::*;
use serde_json::json;

fn model_option(name: &str, context_window: Option<u64>) -> AgentModelOption {
    AgentModelOption {
        name: name.to_string(),
        alias: None,
        is_alias: false,
        context_window,
        input_modalities: None,
        harness_metadata: None,
        reasoning_levels: Vec::new(),
    }
}

fn reasoning_efforts(model: &Map<String, Value>) -> Vec<String> {
    model
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|level| level.get("effort").and_then(Value::as_str))
        .map(str::to_ascii_lowercase)
        .collect()
}

fn stub_model(slug: Option<&str>, display_name: &str, instructions: &str, ctx: u64, priority: i64) -> Map<String, Value> {
    let mut map = json!({
        "display_name": display_name,
        "base_instructions": instructions,
        "context_window": ctx,
        "max_context_window": ctx,
        "priority": priority,
        "supported_reasoning_levels": [],
        "shell_type": "shell_command",
        "visibility": "list",
        "supported_in_api": true,
        "default_reasoning_summary": "none",
        "support_verbosity": false,
        "truncation_policy": {"mode": "tokens", "limit": 10000},
        "supports_parallel_tool_calls": true,
        "experimental_supported_tools": []
    })
    .as_object()
    .unwrap()
    .clone();
    if let Some(slug) = slug {
        map.insert("slug".into(), Value::from(slug));
    }
    map
}

fn test_sources() -> CatalogSources {
    let mut fallback = stub_model(None, "Compatible Model", "You are Codex, a model-neutral coding agent.", 128_000, 100);
    for (k, v) in [
        ("description", json!("Conservative fallback")),
        ("input_modalities", json!(["text"])),
        ("default_reasoning_level", Value::Null),
        ("prefer_websockets", json!(false)),
        ("supports_search_tool", json!(false)),
        ("service_tiers", json!([])),
        ("additional_speed_tiers", json!([])),
    ] {
        fallback.insert(k.into(), v);
    }
    let mut a = stub_model(Some("A"), "Known A", "Known A", 200_000, 10);
    a.insert("service_tiers".into(), json!([{"id": "priority"}]));
    a.insert("additional_speed_tiers".into(), json!(["fast"]));
    a.insert("nested".into(), json!({"unknown": true}));
    let b = stub_model(Some("B"), "Known B", "Known B", 300_000, 20);
    parse_combined_sources_for_test(&json!({ "fallback_model": fallback, "models": [a, b] }).to_string()).unwrap()
}

fn runtime(payload: Value) -> Vec<CodexRuntimeModel> {
    parse_runtime_models(&payload).unwrap()
}

fn output_models(catalog: &PreparedCodexCatalog) -> Vec<Map<String, Value>> {
    let root = serde_json::from_str::<Value>(&catalog.json).unwrap();
    assert!(root.get("fallback_model").is_none());
    root["models"].as_array().unwrap().iter().map(|v| v.as_object().unwrap().clone()).collect()
}

fn first_generated(payload: Value, sources: &CatalogSources) -> Map<String, Value> {
    output_models(&prepare_catalog_with_sources(&runtime(payload), sources).unwrap()).into_iter().next().unwrap()
}

fn default_ultrafast_tier() -> Value {
    json!({
        "id": "ultrafast",
        "name": "Ultrafast",
        "description": speed_tiers::DEFAULT_ULTRAFAST_DESCRIPTION,
    })
}

fn default_speed_tiers() -> Value {
    json!([
        { "id": "priority", "name": "Fast", "description": "1.5x speed, increased usage" },
        default_ultrafast_tier(),
    ])
}

#[test]
fn external_capabilities_replace_the_codex_default_template_placeholder() {
    let mut entry = crate::ModelCapabilities::default();
    entry.model = "GLM-5.3-Flash".to_string();
    entry.context_window = Some(1_000_000);
    entry.input_modalities = vec!["text".into(), "image".into()];
    let mut models = vec![
        model_option("GLM-5.3-Flash", Some(CPA_RUNTIME_CONTEXT_PLACEHOLDER)),
        model_option("gemini-3.8-flash", Some(1_048_576)),
        model_option("SCNet-Max", Some(CPA_RUNTIME_CONTEXT_PLACEHOLDER)),
        model_option("glm-5.3-flash", None),
    ];
    apply_model_capabilities(&mut models, &[entry]);
    assert_eq!(models[0].context_window, Some(1_000_000));
    assert_eq!(models[0].input_modalities, Some(vec!["text".into(), "image".into()]));
    assert_eq!(models[1].context_window, Some(1_048_576));
    assert_eq!(models[2].context_window, Some(CPA_RUNTIME_CONTEXT_PLACEHOLDER));
    assert_eq!(models[3].context_window, Some(1_000_000));
}

#[test]
fn embedded_catalog_is_valid() {
    validate_embedded_catalog().unwrap();
    let state = catalog_state().unwrap().read().unwrap();
    let sources = &state.sources;
    assert_eq!((sources.templates.len(), sources.revision), (17, 11));
    assert!(serde_json::from_str::<Value>(MODEL_CATALOG_JSON).unwrap().get("fallback_model").is_none());
    let fallback: Value = serde_json::from_str(FALLBACK_MODEL_JSON).unwrap();
    assert!(fallback.get("fallback_model").is_none());
    assert_eq!(fallback.as_object(), Some(&sources.fallback));

    let prompt = string_value(&sources.fallback, "base_instructions");
    assert!(prompt.starts_with("You are a coding agent running in the Codex CLI, a terminal-based coding assistant."));
    assert!(!prompt.contains("GPT-5"));
    for (field, expected) in [
        ("context_window", json!(272_000)), ("max_context_window", json!(272_000)),
        ("input_modalities", json!(["text", "image"])), ("default_reasoning_level", json!("medium")),
        ("shell_type", json!("unified_exec")), ("visibility", json!("none")),
        ("default_reasoning_summary", json!("auto")), ("supports_parallel_tool_calls", json!(false)),
        ("supports_search_tool", json!(true)),
    ] {
        assert_eq!(sources.fallback[field], expected, "{field}");
    }
    assert_eq!(sources.fallback["truncation_policy"]["mode"], "bytes");
    assert_eq!(reasoning_efforts(&sources.fallback), ["low", "medium", "high", "xhigh", "max", "ultra"]);

    for slug in [
        "gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.1-terra", "gpt-6-astra", "gpt-6.1-sol",
        "gpt-6-sol", "gpt-6-luna", "gpt-reserve", "gpt-5.6-sol", "gpt-5.6-terra",
        "gpt-5.6-luna", "gpt-daybreak-blue-latest", "gpt-daybreak-red-latest", "gpt-5.5",
        "gpt-oss-120b-medium", "codex-auto-review",
    ] {
        assert!(sources.templates.contains_key(slug), "{slug}");
    }
    let astra = &sources.templates["gpt-6-astra"].value;
    assert!(astra["model_messages"]["instructions_template"].as_str().is_some_and(|p| p.starts_with("You are Codex, an agent based on GPT-6.")));
    for (slug, expected_default, expected_efforts) in [
        ("gpt-6-astra", "low", &["low", "medium", "high", "xhigh", "max", "ultra"][..]),
        ("gpt-6-sol", "medium", &["low", "medium", "high", "xhigh", "max", "ultra"][..]),
        ("gpt-6-luna", "medium", &["low", "medium", "high", "xhigh", "max"][..]),
    ] {
        let model = &sources.templates[slug].value;
        assert_eq!((&model["context_window"], &model["max_context_window"], &model["default_reasoning_level"]), (&json!(272_000), &json!(872_000), &json!(expected_default)));
        assert_eq!(model["base_instructions"], model["model_messages"]["instructions_template"].as_str().unwrap().replace("{{ personality }}", ""));
        assert_eq!(reasoning_efforts(model), expected_efforts);
    }
    for slug in ["gpt-5.3-codex-spark", "deepseek-v4-flash", "deepseek-v4-pro"] {
        assert!(!sources.templates.contains_key(slug));
    }
}

#[test]
fn runtime_parser_handles_priority_duplicates_empty_invalid_and_aliases() {
    let models = runtime(json!({
        "models": [{"slug":"Model-A","context_window":"200000"}, {"id":"model-a","context_window":1}, {"slug":"  ","id":"Model-B"}, {"id":""}],
        "data": [{"id":"ignored"}]
    }));
    assert_eq!(models.len(), 2);
    assert_eq!((models[0].slug.as_str(), models[0].context_window, models[1].slug.as_str()), ("Model-A", Some(200_000), "Model-B"));

    for payload in [json!({"models": []}), json!({"data": []}), json!([])] {
        assert!(parse_runtime_models(&payload).unwrap().is_empty());
    }
    for payload in [json!({"error": "unavailable"}), json!({"models": null}), json!({"models": [null, {}, {"id": " "}]})] {
        assert!(parse_runtime_models(&payload).is_err());
    }

    let aliased = runtime(json!({"models": [
        {"id": "gpt-5.5", "alias": "gpt-5.5-xhigh", "fork": true, "context_window": 200000},
        {"id": "hidden-source", "alias": "visible-alias"}
    ]}));
    assert_eq!(aliased.iter().map(|m| m.slug.as_str()).collect::<Vec<_>>(), ["gpt-5.5", "gpt-5.5-xhigh", "visible-alias"]);
    assert_eq!((aliased[1].display_name.as_deref(), aliased[1].context_window, aliased[2].display_name.as_deref()), (None, Some(200_000), None));
    let catalog = prepare_catalog_with_sources(&aliased, &test_sources()).unwrap();
    assert_eq!(catalog.models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["gpt-5.5", "gpt-5.5-xhigh", "visible-alias"]);
    assert_eq!(catalog.models[1].alias, None);
}

#[test]
fn catalog_state_revision_and_fallback_protection() {
    let mut current = test_sources();
    assert_eq!(current.revision, 0);
    current.revision = 2;
    let mut state = CatalogState { sources: current, json: "revision-two".into(), customizations: Default::default() };

    let mut older = test_sources();
    older.revision = 1;
    assert!(!state.activate("older", older));
    assert_eq!((state.json.as_str(), state.sources.revision), ("revision-two", 2));

    let mut replacement = test_sources();
    replacement.revision = 2;
    assert!(state.activate("replacement", replacement));
    assert_eq!((state.json.as_str(), state.sources.revision), ("replacement", 2));
    assert!(!state.activate("replacement", test_sources()));

    for revision in [json!(-1), json!(1.5), json!("1")] {
        let mut value: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
        value["catalog_revision"] = revision;
        assert!(parse_sources(&value.to_string()).is_err());
    }

    let mut catalog: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
    catalog["fallback_model"] = json!({"base_instructions": "Untrusted remote fallback", "context_window": 1, "max_context_window": 1});
    let sources = parse_sources(&catalog.to_string()).unwrap();
    assert_ne!(sources.fallback["base_instructions"], "Untrusted remote fallback");
    assert_eq!((&sources.fallback["context_window"], &sources.fallback["max_context_window"]), (&json!(272_000), &json!(272_000)));
}

#[test]
fn runtime_context_windows_and_reasoning_levels_merge_by_slug() {
    let mut models = vec![
        model_option("GPT-Test", Some(200_000)),
        model_option("unmatched", Some(128_000)),
        model_option("max-only", None),
    ];
    let runtime_models = runtime(json!({"models":[
        {"id":"gpt-test","context_window":372000,"supported_reasoning_levels":["low","high"]},
        {"id":"max-only","max_context_window":272000}
    ]}));
    merge_runtime_context_windows(&mut models, &runtime_models);
    merge_zcode_reasoning_levels(&mut models, &runtime_models);
    assert_eq!((models[0].context_window, models[1].context_window, models[2].context_window), (Some(372_000), Some(128_000), Some(272_000)));
    assert_eq!(models[0].reasoning_levels, ["low", "high"]);
    assert!(models[2].reasoning_levels.is_empty());
}

#[test]
fn fast_capabilities_and_template_speed_tiers() {
    let catalog = prepare_catalog_with_sources(&runtime(json!({"models":[{"id":"B"},{"id":"remote-model-alias"}]})), &test_sources()).unwrap();
    for model in output_models(&catalog) {
        assert_eq!(model["service_tiers"], default_speed_tiers());
        assert_eq!(model["additional_speed_tiers"], json!(["fast", "ultrafast"]));
    }

    let mut sources = test_sources();
    let template = &mut sources.templates.get_mut("a").unwrap().value;
    template.insert("service_tiers".into(), json!([
        {"id": "priority", "name": "Fast", "description": "2x speed"},
        {"id": "ultrafast"},
        {"id": "ultrafast", "name": "Ultrafast", "description": "Highest speed"},
        {"id": "ultrafast", "name": "Duplicate", "description": "Duplicate"},
        {"id": "incomplete"}
    ]));
    template.insert("additional_speed_tiers".into(), json!(["fast", "ultrafast", "ultrafast"]));
    let models = output_models(&prepare_catalog_with_sources(&runtime(json!({"models":[{"id":"A"},{"id":"B"}]})), &sources).unwrap());
    assert_eq!(models[0]["service_tiers"], json!([
        {"id": "priority", "name": "Fast", "description": "2x speed"},
        {"id": "ultrafast", "name": "Ultrafast", "description": "Highest speed"}
    ]));
    assert_eq!(models[0]["additional_speed_tiers"], json!(["fast", "ultrafast"]));
    assert_eq!(models[1]["service_tiers"], default_speed_tiers());
    assert_eq!(models[1]["additional_speed_tiers"], json!(["fast", "ultrafast"]));
}

#[test]
fn client_speed_tiers_follow_public_ids_without_changing_reasoning_or_prompts() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let mut public = parse_public_models(&json!({"data": [
        {"id": "gpt-6.2-sol"}, {"id": "work/gpt-6.2-astra"}, {"id": "other/gpt-6.2-astra"},
        {"id": "private", "service_tiers": [], "additional_speed_tiers": ["ultrafast"]}
    ]})).unwrap();
    let tiers = json!([
        {"id":"priority", "name":"Fast", "description":"2x speed"},
        {"id":"ultrafast", "name":"Ultrafast", "description":"Highest speed"}
    ]);
    let client = runtime(json!({"models": [
        {"slug":"GPT-6.2-SOL", "service_tiers":tiers, "additional_speed_tiers":["fast","ultrafast"],
         "default_service_tier":null, "supported_reasoning_levels":["low"], "base_instructions":"untrusted"},
        {"slug":"work/gpt-6.2-astra", "serviceTiers":tiers, "defaultServiceTier":"priority"},
        {"slug":"private", "service_tiers":tiers}, {"slug":"client-only", "service_tiers":tiers}
    ]}));
    merge_codex_client_metadata(&mut public, &client);
    let models = output_models(&prepare_catalog_with_sources(&public, &sources).unwrap());
    assert_eq!(models.len(), 4);
    let find = |slug: &str| models.iter().find(|model| model["slug"] == slug).unwrap();
    for slug in ["gpt-6.2-sol", "work/gpt-6.2-astra"] {
        let model = find(slug);
        let template = &sources.template_for_slug(slug).unwrap().value;
        assert_eq!(model["service_tiers"], tiers);
        assert_eq!(model["additional_speed_tiers"], json!(["fast", "ultrafast"]));
        assert_eq!(model["supported_reasoning_levels"], template["supported_reasoning_levels"]);
        assert_eq!(model["base_instructions"], template["base_instructions"]);
    }
    assert!(find("gpt-6.2-sol")["default_service_tier"].is_null());
    assert_eq!(find("work/gpt-6.2-astra")["default_service_tier"], "priority");
    assert_eq!(find("other/gpt-6.2-astra")["additional_speed_tiers"], json!(["fast", "ultrafast"]));
    assert_eq!(find("private")["service_tiers"], default_speed_tiers());
    assert_eq!(find("private")["additional_speed_tiers"], json!(["fast", "ultrafast"]));
}

#[test]
fn fallback_speeds_validate_deduplicate_and_support_legacy_aliases() {
    let sources = test_sources();
    let models = runtime(json!({"models":[
        {"slug":"remote", "alias":"alias", "fork":true, "default_service_tier":"ultrafast",
         "service_tiers":[null, {"id":"ultrafast"}, {"id":" priority ", "name":"Fast", "description":"2x", "extra":"untrusted"},
                          {"id":"priority", "name":"Duplicate", "description":"1x"}],
         "additional_speed_tiers":["fast", "ultrafast"]}
    ]}));
    assert_eq!(models.len(), 2);
    for model in output_models(&prepare_catalog_with_sources(&models, &sources).unwrap()) {
        assert_eq!(model["service_tiers"], json!([{"id":"priority", "name":"Fast", "description":"2x"}, default_ultrafast_tier()]));
        assert_eq!(model["additional_speed_tiers"], json!(["fast", "ultrafast"]));
        assert!(model["default_service_tier"].is_null());
    }
    let legacy = first_generated(json!([{"slug":"remote", "additionalSpeedTiers":["fast", "ultrafast", "ultrafast", null]}]), &sources);
    assert_eq!(legacy["service_tiers"][0]["id"], "priority");
    assert_eq!(legacy["service_tiers"][1]["id"], "ultrafast");
    assert_eq!(legacy["additional_speed_tiers"], json!(["fast", "ultrafast"]));
    let malformed = first_generated(json!([{"slug":"remote", "service_tiers":[{}, false, {"id":"ultrafast"}]}]), &sources);
    assert_eq!(malformed["service_tiers"], default_speed_tiers());
    assert_eq!(malformed["additional_speed_tiers"], json!(["fast", "ultrafast"]));
}

#[test]
fn known_and_unknown_models_compose_and_preserve_template_fields() {
    let sources = test_sources();
    let models = output_models(&prepare_catalog_with_sources(
        &runtime(json!({"models":[{"id":"b","display_name":"Runtime B","context_window":1},{"id":"C","display_name":"Runtime C","context_window":200000}]})),
        &sources,
    ).unwrap());
    assert_eq!(models.iter().map(|m| string_value(m, "slug")).collect::<Vec<_>>(), ["b", "C"]);
    assert_eq!((&models[0]["base_instructions"], &models[0]["context_window"], &models[0]["max_context_window"]), (&json!("Known B"), &json!(1), &json!(1)));
    assert_eq!((&models[1]["base_instructions"], &models[1]["context_window"], &models[1]["max_context_window"]), (&json!("You are Codex, a model-neutral coding agent."), &json!(200_000), &json!(200_000)));
    assert!(models[1]["priority"].as_i64().unwrap() > 20);

    let model = first_generated(json!({"data":[{"id":"a","display_name":"Overwrite","context_window":1,"service_tiers":[]}]}), &sources);
    for (key, expected) in &sources.templates["a"].value {
        if !matches!(key.as_str(), "slug" | "display_name" | "context_window" | "max_context_window" | "service_tiers" | "additional_speed_tiers") {
            assert_eq!(model.get(key), Some(expected), "changed field {key}");
        }
    }
    assert_eq!((&model["slug"], &model["display_name"], &model["nested"]["unknown"]), (&json!("a"), &json!("a"), &json!(true)));
    assert_eq!((&model["service_tiers"], &model["additional_speed_tiers"]), (&default_speed_tiers(), &json!(["fast", "ultrafast"])));

    let known = first_generated(json!({"models":[{"id":"A","display_name":"Friendly A"}]}), &sources);
    assert_eq!((&known["slug"], &known["display_name"]), (&json!("A"), &json!("A")));

    let mut sources = test_sources();
    let t = &mut sources.templates.get_mut("a").unwrap().value;
    t.insert("default_reasoning_level".into(), json!("medium"));
    t.insert("supported_reasoning_levels".into(), json!([
        {"effort":"low","description":"Low"}, {"effort":"medium","description":"Medium"}, {"effort":"max","description":"Max"}
    ]));
    let kept = first_generated(json!({"models":[{"id":"A","default_reasoning_level":"high","supported_reasoning_levels":["low","high"]}]}), &sources);
    assert_eq!(kept["default_reasoning_level"], "medium");
    assert_eq!(reasoning_efforts(&kept), ["low", "medium", "max"]);
}

#[test]
fn api_context_defaults_and_max_only_runtime_context() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let pub_runtime = parse_public_models(&json!({"data": [{"id": "gpt-6.1-sol", "object": "model"}]})).unwrap();
    let pub_cat = prepare_catalog_with_sources(&pub_runtime, &sources).unwrap();
    let pub_out = output_models(&pub_cat);
    assert_eq!((&pub_out[0]["context_window"], &pub_out[0]["max_context_window"], pub_cat.models[0].context_window), (&json!(500_000), &json!(872_000), Some(500_000)));
    assert!(pub_out[0]["auto_compact_token_limit"].is_null());

    let rt = runtime(json!({"models":[
        {"slug":"gpt-6-astra","context_window":372000,"max_context_window":872000},
        {"slug":"gpt-5.6-sol","context_window":921000,"max_context_window":1000000},
        {"slug":"deepseek-v4-flash","context_length":1000000,"max_context_length":1048576},
        {"slug":"other-model","context_window":128000}
    ]}));
    let catalog = prepare_catalog_with_sources(&rt, &sources).unwrap();
    let output = output_models(&catalog);
    for (slug, ctx, max_ctx) in [
        ("gpt-6-astra", 372_000, 872_000),
        ("gpt-5.6-sol", 921_000, 1_000_000),
        ("deepseek-v4-flash", 1_000_000, 1_048_576),
        ("other-model", 128_000, 128_000),
    ] {
        let m = output.iter().find(|m| m["slug"] == slug).unwrap();
        assert_eq!((&m["context_window"], &m["max_context_window"]), (&json!(ctx), &json!(max_ctx)), "{slug}");
        assert_eq!(catalog.models.iter().find(|m| m.name == slug).unwrap().context_window, Some(ctx));
    }

    for (slug, max_ctx) in [("gpt-6-astra", 64_000), ("gpt-6-astra", 1_000_000), ("max-only", 64_000), ("max-only", 1_000_000)] {
        let model = first_generated(json!({"models":[{"slug": slug, "max_context_window": max_ctx}]}), &sources);
        assert_eq!((&model["context_window"], &model["max_context_window"]), (&json!(max_ctx), &json!(max_ctx)));
    }
}

#[test]
fn prefixed_models_inherit_official_capabilities_and_exact_lookup_wins() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    for (slug, base) in [
        ("Fy/gpt-6.1-sol", "gpt-6.1-sol"),
        ("Plus-Yf/gpt-6.1-sol", "gpt-6.1-sol"),
        ("Any-Test/gpt-6-astra", "gpt-6-astra"),
        ("team/provider/GPT-6.1-SOL", "gpt-6.1-sol"),
    ] {
        let prefixed = first_generated(json!({"data":[{"id":slug}]}), &sources);
        let original = first_generated(json!({"data":[{"id":base}]}), &sources);
        assert_eq!((&prefixed["slug"], &prefixed["display_name"]), (&json!(slug), &json!(slug)));
        for (field, value) in &original {
            if !matches!(field.as_str(), "slug" | "display_name") {
                assert_eq!(prefixed.get(field), Some(value), "{slug}: {field}");
            }
        }
    }

    let mut custom = test_sources();
    let mut exact = custom.templates["a"].clone();
    exact.order = 99;
    custom.templates.insert("provider/a".into(), exact);
    assert_eq!(custom.template_for_slug("provider/a").unwrap().order, 99);
    assert_eq!(custom.template_for_slug("team/provider/a").unwrap().order, 99);
    for slug in ["provider/unknown", "provider/a-fast", "provider/not-a", "a/"] {
        assert!(custom.template_for_slug(slug).is_none(), "{slug}");
        assert_eq!(first_generated(json!({"data":[{"id":slug}]}), &custom)["supports_search_tool"], true);
    }
}

#[test]
fn official_gpt_6_models_rank_and_preserve_templates() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let models = output_models(&prepare_catalog_with_sources(&runtime(json!({"models":[
        {"id": "gpt-6-astra"}, {"id": "gpt-6.1-sol"}, {"id": "gpt-6.1-terra"},
        {"id": "gpt-6.2-astra", "default_reasoning_level": "high"},
        {"id": "gpt-6.2-sol", "default_reasoning_level": "high"}
    ]})), &sources).unwrap());
    let ordered: Vec<&str> = models.iter().map(|m| m["slug"].as_str().unwrap()).collect();
    assert_eq!(ordered, ["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.1-terra", "gpt-6.1-sol", "gpt-6-astra"]);

    for (index, (slug, expected_ctx, expected_prio)) in [("gpt-6.2-sol", 500_000_u64, 2_i64), ("gpt-6.2-astra", 272_000_u64, 3_i64)].into_iter().enumerate() {
        let model = &models[index];
        let template = &sources.templates[slug].value;
        assert_eq!((&model["slug"], &model["display_name"], &model["priority"]), (&json!(slug), &json!(slug), &json!(expected_prio)));
        assert_eq!((&model["context_window"], &model["max_context_window"], &model["default_reasoning_level"]), (&json!(expected_ctx), &json!(872_000), &json!("low")));
        assert_eq!(model["minimal_client_version"], "0.166.0");
        assert_eq!(reasoning_efforts(model), ["low", "medium", "high", "xhigh", "max", "ultra"]);
        for field in [
            "model_messages", "base_instructions", "shell_type", "tool_mode", "experimental_supported_tools",
            "supports_reasoning_effort_updates", "supports_parallel_tool_calls", "supports_image_detail_original",
            "allow_only_codex_cloud_agent_orchestrator", "allow_only_chatgpt_workspace_executor",
        ] {
            assert_eq!(model[field], template[field], "{slug}: {field}");
        }
        assert_eq!((&model["shell_type"], &model["tool_mode"], &model["supports_reasoning_effort_updates"]), (&json!("shell_command"), &json!("code_mode_only"), &json!(true)));
        assert_eq!(model["service_tiers"], json!([
            {"id": "priority", "name": "Fast", "description": "2x speed, increased usage"},
            default_ultrafast_tier(),
        ]));
        assert_eq!(model["additional_speed_tiers"], json!(["fast", "ultrafast"]));
        assert_eq!(model["base_instructions"], model["model_messages"]["instructions_template"].as_str().unwrap().replace("{{ personality }}", ""));
    }

    let sol = first_generated(json!({"models":[{"id":"gpt-6.1-sol","default_reasoning_level":"high"}]}), &sources);
    let sol_tpl = &sources.templates["gpt-6.1-sol"].value;
    let mut expected_sol_tiers = sol_tpl["service_tiers"].as_array().unwrap().clone();
    expected_sol_tiers.push(default_ultrafast_tier());
    assert_eq!((&sol["context_window"], &sol["max_context_window"], &sol["default_reasoning_level"]), (&json!(500_000), &json!(872_000), &json!("low")));
    assert_eq!((&sol["shell_type"], &sol["service_tiers"], &sol["additional_speed_tiers"]), (&json!("shell_command"), &Value::Array(expected_sol_tiers), &json!(["fast", "ultrafast"])));

    let astra = first_generated(json!({"models":[{"id":"gpt-6-astra","context_window":1048576,"max_context_window":1048576,"default_reasoning_level":"high"}]}), &sources);
    let mut expected_astra_tiers = sources.templates["gpt-6-astra"].value["service_tiers"].as_array().unwrap().clone();
    expected_astra_tiers.push(default_ultrafast_tier());
    assert_eq!((&astra["context_window"], &astra["max_context_window"], &astra["default_reasoning_level"]), (&json!(1_048_576), &json!(1_048_576), &json!("low")));
    assert_eq!(astra["service_tiers"], Value::Array(expected_astra_tiers));
}

#[test]
fn gpt_6_3_astra_preserves_persistent_template_metadata() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let models = runtime(json!({"models": [{"id": "proxy/gpt-6.3-astra", "supported_reasoning_levels": ["persistent"]}]}));
    assert_eq!(models[0].reasoning_levels.as_deref(), Some(["persistent".to_string()].as_slice()));

    let prepared = prepare_catalog_with_sources(&models, &sources).unwrap();
    let output = output_models(&prepared);
    let model = &output[0];
    let template = &sources.templates["gpt-6.3-astra"].value;
    assert_eq!(model["slug"], "proxy/gpt-6.3-astra");
    assert_eq!(model["default_reasoning_level"], "low");
    assert_eq!(reasoning_efforts(model), ["low", "medium", "high", "xhigh", "max", "ultra", "persistent"]);
    assert!(model["model_messages"]["persistent_instructions"].is_string());
    assert!(model["model_messages"]["persistent_turn_budget"].is_object());
    assert_eq!(model["model_messages"], template["model_messages"]);

    let fallback = first_generated(json!({"models": [{"id": "third-party", "supported_reasoning_levels": ["persistent"]}]}), &sources);
    assert!(!reasoning_efforts(&fallback).iter().any(|effort| effort == "persistent"));
}

#[test]
fn fallback_defaults_safety_and_capability_handling() {
    let sources = test_sources();
    let model = first_generated(json!({"models":[{
        "id":"C", "display_name":"Third Party", "description":"Detailed",
        "context_window":200000, "max_context_window":100000,
        "input_modalities":["image","IMAGE","audio"],
        "supported_reasoning_levels":["low", {"effort":"high"}],
        "default_reasoning_level":"high", "visibility":"hide",
        "base_instructions":"unsafe", "supports_search_tool":true,
        "service_tiers":[{"id":"priority"}]
    }]}), &sources);
    assert_eq!((&model["display_name"], &model["context_window"], &model["max_context_window"]), (&json!("C"), &json!(200_000), &json!(200_000)));
    assert_eq!((&model["input_modalities"], &model["supports_image_detail_original"], &model["default_reasoning_level"]), (&json!(["image"]), &json!(false), &Value::Null));
    assert_eq!((&model["visibility"], &model["supports_search_tool"], &model["base_instructions"]), (&json!("hide"), &json!(true), &json!("You are Codex, a model-neutral coding agent.")));
    assert!(reasoning_efforts(&model).is_empty());

    let legacy = first_generated(json!({"models":[{"id":"C"}]}), &sources);
    assert_eq!((&legacy["shell_type"], &legacy["include_apps_usage_instructions"], &legacy["node_repl_disabled"]), (&json!("unified_exec"), &json!(false), &json!(false)));
    assert_eq!(legacy["model_messages"]["instructions_template"], sources.fallback["base_instructions"]);

    let fast_slug = prepare_catalog_with_sources(&runtime(json!({"models":[{"id":"gpt-5.6-sol-fast","display_name":"gpt-5.6-sol"}]})), &sources).unwrap();
    let fast_m = &output_models(&fast_slug)[0];
    assert_eq!((&fast_m["slug"], &fast_m["display_name"], fast_slug.models[0].name.as_str(), fast_slug.models[0].alias.as_deref()), (&json!("gpt-5.6-sol-fast"), &json!("gpt-5.6-sol-fast"), "gpt-5.6-sol-fast", None));

    let untrusted = first_generated(json!({"models":[{"id":"C","supported_reasoning_levels":["xhigh"],"default_reasoning_level":"invalid"}]}), &sources);
    assert_eq!((&untrusted["context_window"], &untrusted["visibility"], &untrusted["web_search_tool_type"], &untrusted["default_reasoning_level"]), (&json!(128_000), &json!("list"), &json!("text"), &Value::Null));
    assert!(reasoning_efforts(&untrusted).is_empty());

    let mut no_search = test_sources();
    no_search.fallback.remove("supports_search_tool");
    assert_eq!(first_generated(json!({"models":[{"id":"C"}]}), &no_search)["supports_search_tool"], true);

    let mut custom_fb = test_sources();
    custom_fb.fallback.insert("model_messages".into(), json!({"instructions_template": "Custom {{ personality }} instructions", "instructions_variables": {"personality_default": "pragmatic"}, "tools": {"custom": "Keep this"}}));
    custom_fb.fallback.insert("default_reasoning_level".into(), json!("low"));
    custom_fb.fallback.insert("supported_reasoning_levels".into(), json!([{"effort": "low", "description": "Low"}]));
    custom_fb.fallback.insert("supports_image_detail_original".into(), Value::Bool(true));
    let preserved = first_generated(json!({"models":[{"id":"C","default_reasoning_level":"high","model_messages":{"instructions_template":"Untrusted instructions"}}]}), &custom_fb);
    assert_eq!((&preserved["default_reasoning_level"], &preserved["supports_image_detail_original"]), (&json!("low"), &json!(true)));
    assert_eq!(reasoning_efforts(&preserved), ["low"]);
    for field in ["instructions_template", "instructions_variables", "tools"] {
        assert_eq!(preserved["model_messages"][field], custom_fb.fallback["model_messages"][field]);
    }
}

#[test]
fn generated_fallback_uses_official_defaults_with_reasoning_and_fast_available() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let model = first_generated(json!({"models":[{"id":"unknown-model"}]}), &sources);
    let expected: Value = serde_json::from_str(r#"{
        "slug": "unknown-model", "display_name": "unknown-model", "description": null,
        "context_window": 272000, "max_context_window": 272000, "auto_compact_token_limit": null,
        "comp_hash": null, "effective_context_window_percent": 95, "default_reasoning_level": "medium",
        "supported_reasoning_levels": [
            {"effort": "low", "description": "Low reasoning effort"},
            {"effort": "medium", "description": "Medium reasoning effort"},
            {"effort": "high", "description": "High reasoning effort"},
            {"effort": "xhigh", "description": "Extra high reasoning effort"},
            {"effort": "max", "description": "Maximum reasoning effort"},
            {"effort": "ultra", "description": "Ultra reasoning effort"}
        ],
        "shell_type": "unified_exec", "input_modalities": ["text", "image"],
        "supports_image_detail_original": false, "supports_reasoning_summary_parameter": true,
        "default_reasoning_summary": "auto", "support_verbosity": false, "default_verbosity": null,
        "apply_patch_tool_type": null, "web_search_tool_type": "text",
        "truncation_policy": {"mode": "bytes", "limit": 10000}, "experimental_supported_tools": [],
        "supported_in_api": true, "include_skills_usage_instructions": false,
        "include_plugin_usage_instructions": false, "include_apps_usage_instructions": false,
        "supports_search_tool": true, "use_responses_lite": false, "guardian": null,
        "node_repl_auto_review_required": false, "node_repl_disabled": false,
        "model_specialty": null, "tool_mode": null, "multi_agent_version": null,
        "multi_agent_reasoning_effort": null, "availability_nux": null, "upgrade": null,
        "default_service_tier": null, "visibility": "list", "additional_speed_tiers": ["fast", "ultrafast"],
        "service_tiers": [
            {"id": "priority", "name": "Fast", "description": "1.5x speed, increased usage"},
            {"id": "ultrafast", "name": "Ultrafast", "description": "The fastest available responses for latency-sensitive work."}
        ]
    }"#).unwrap();
    for (field, value) in expected.as_object().unwrap() {
        assert_eq!(model.get(field), Some(value), "field: {field}");
    }
    let messages = model["model_messages"].as_object().unwrap();
    assert_eq!(messages["instructions_template"], sources.fallback["base_instructions"]);
    assert_eq!(messages.len(), 12);
    assert!(messages.iter().all(|(field, value)| field == "instructions_template" || value.is_null()));
}

#[test]
fn invalid_catalogs_and_empty_runtime_are_rejected() {
    let mut invalid_fallback = test_sources().fallback;
    invalid_fallback.remove("experimental_supported_tools");
    assert!(validate_model(&invalid_fallback, "fallback_model", false).is_err());
    for raw in [
        r#"{"fallback_model":{},"models":[]}"#,
        r#"{"fallback_model":{"base_instructions":"x","context_window":2,"max_context_window":1},"models":[{"slug":"A","base_instructions":"A","context_window":1,"max_context_window":1}]}"#,
        r#"{"fallback_model":{"base_instructions":"x","context_window":1,"max_context_window":1},"models":[{"slug":"A","context_window":1,"max_context_window":1},{"slug":"a","context_window":1,"max_context_window":1}]}"#,
    ] {
        assert!(parse_sources(raw).is_err());
    }
    assert!(prepare_catalog_with_sources(&[], &test_sources()).is_err());
}

#[test]
fn client_catalog_merge_configured_limits_and_fallback_reasoning() {
    let mut public = parse_public_models(&json!({"data": [
        {"id": "gemini-4-argon-high", "object": "model"},
        {"id": "gpt-6.1-sol", "object": "model", "context_window": 500_000}
    ]})).unwrap();
    let client = runtime(json!({"models": [
        {
            "slug": "gemini-4-argon-high", "description": "Gemini 4 Argon",
            "context_window": 1_048_576, "max_context_window": 1_048_576,
            "input_modalities": ["text", "image"],
            "supported_reasoning_levels": [{"effort": "low", "description": "Low"}, {"effort": "medium", "description": "Medium"}, {"effort": "high", "description": "High"}],
            "default_reasoning_level": "medium"
        },
        {"slug": "gpt-6.1-sol", "context_window": 1, "max_context_window": 1}
    ]}));
    merge_codex_client_metadata(&mut public, &client);

    let argon = &public[0];
    assert_eq!((argon.slug.as_str(), argon.context_window, argon.max_context_window, argon.context_source), ("gemini-4-argon-high", Some(1_048_576), Some(1_048_576), "client"));
    assert_eq!(argon.description.as_deref(), Some("Gemini 4 Argon"));
    assert_eq!(argon.input_modalities.as_deref(), Some(&["text".into(), "image".into()][..]));
    assert_eq!(argon.reasoning_levels.as_deref(), Some(&["low".into(), "medium".into(), "high".into()][..]));
    assert_eq!(argon.default_reasoning_level.as_deref(), Some("medium"));
    assert_eq!(public[1].context_window, Some(500_000));

    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let generated = output_models(&prepare_catalog_with_sources(&public[..1], &sources).unwrap());
    assert_eq!((&generated[0]["context_window"], &generated[0]["default_reasoning_level"]), (&json!(1_048_576), &json!("medium")));
    assert_eq!(reasoning_efforts(&generated[0]), ["low", "medium", "high"]);
    let fallback_high = sources.fallback["supported_reasoning_levels"].as_array().unwrap().iter().find(|l| l["effort"] == "high").unwrap();
    let generated_high = generated[0]["supported_reasoning_levels"].as_array().unwrap().iter().find(|l| l["effort"] == "high").unwrap();
    assert_eq!(generated_high["description"], fallback_high["description"]);

    apply_configured_context_limits(&mut public[..1], "codex-api-key:\n  - models:\n      - name: gemini-4-argon-high\n        max-context-length: 200000\n").unwrap();
    assert_eq!((public[0].context_window, public[0].context_source), (Some(200_000), "configuration"));
}

#[test]
fn third_party_tool_search_default_and_fallback_reasoning_narrowing() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let mut models: Vec<Value> = sources.templates.keys().map(|s| json!({"id": s})).collect();
    models.extend([json!({"id":"third-party-model","supports_search_tool":false}), json!({"id":"vendor/third-party-model"})]);
    for model in output_models(&prepare_catalog_with_sources(&runtime(json!({"models": models})), &sources).unwrap()) {
        let slug = model["slug"].as_str().unwrap();
        if let Some(template) = sources.template_for_slug(slug) {
            assert_eq!(model.get("supports_search_tool"), template.value.get("supports_search_tool"), "{slug}");
        } else {
            assert_eq!(model["supports_search_tool"], true, "{slug}");
        }
    }

    let mut narrow_src = test_sources();
    narrow_src.fallback.insert("default_reasoning_level".into(), json!("medium"));
    narrow_src.fallback.insert("supported_reasoning_levels".into(), json!([
        {"effort": "low", "description": "Low"}, {"effort": "medium", "description": "Medium"}, {"effort": "high", "description": "High"}
    ]));
    for (entry, expected_efforts, expected_default) in [
        (json!({"id": "limited", "supported_reasoning_levels": ["high", "xhigh"], "default_reasoning_level": "medium"}), &["high"][..], json!("high")),
        (json!({"id": "disjoint", "supported_reasoning_levels": ["ultra"]}), &[][..], Value::Null),
        (json!({"id": "absent"}), &["low", "medium", "high"][..], json!("medium")),
        (json!({"id": "empty", "supported_reasoning_levels": []}), &[][..], Value::Null),
    ] {
        let m = first_generated(json!({"models": [entry]}), &narrow_src);
        assert_eq!(reasoning_efforts(&m), expected_efforts);
        assert_eq!(m["default_reasoning_level"], expected_default);
    }
}
