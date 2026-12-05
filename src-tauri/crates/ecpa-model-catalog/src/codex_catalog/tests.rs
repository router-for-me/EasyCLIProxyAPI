use super::*;

#[test]
fn external_capabilities_replace_the_codex_default_template_placeholder() {
    let mut entry = crate::ModelCapabilities::default();
    entry.model = "GLM-5.3-Flash".to_string();
    entry.context_window = Some(1_000_000);
    entry.input_modalities = vec!["text".to_string(), "image".to_string()];
    let capabilities = vec![entry];
    let option = |name: &str, context_window: Option<u64>| AgentModelOption {
        name: name.to_string(),
        alias: None,
        is_alias: false,
        context_window,
        input_modalities: None,
        harness_metadata: None,
        reasoning_levels: Vec::new(),
    };
    let mut models = vec![
        // Placeholder cloned from the Codex client catalog default template.
        option("GLM-5.3-Flash", Some(CPA_RUNTIME_CONTEXT_PLACEHOLDER)),
        // A real runtime value must survive untouched.
        option("gemini-3.8-flash", Some(1_048_576)),
        // Models missing from the external catalog keep the placeholder.
        option("SCNet-Max", Some(CPA_RUNTIME_CONTEXT_PLACEHOLDER)),
        // A missing context window is also filled when the catalog knows it.
        option("glm-5.3-flash", None),
    ];

    apply_model_capabilities(&mut models, &capabilities);

    assert_eq!(models[0].context_window, Some(1_000_000));
    assert_eq!(
        models[0].input_modalities,
        Some(vec!["text".to_string(), "image".to_string()])
    );
    assert_eq!(models[1].context_window, Some(1_048_576));
    assert_eq!(models[2].context_window, Some(CPA_RUNTIME_CONTEXT_PLACEHOLDER));
    assert_eq!(models[3].context_window, Some(1_000_000));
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

fn test_sources() -> CatalogSources {
    parse_combined_sources_for_test(
        r#"{
              "fallback_model": {
                "base_instructions": "You are Codex, a model-neutral coding agent.",
                "display_name": "Compatible Model",
                "description": "Conservative fallback",
                "context_window": 128000,
                "max_context_window": 128000,
                "input_modalities": ["text"],
                "default_reasoning_level": null,
                "supported_reasoning_levels": [],
                "shell_type": "shell_command",
                "supported_in_api": true,
                "default_reasoning_summary": "none",
                "support_verbosity": false,
                "truncation_policy": {"mode":"tokens","limit":10000},
                "prefer_websockets": false,
                "supports_search_tool": false,
                "supports_parallel_tool_calls": true,
                "experimental_supported_tools": [],
                "service_tiers": [],
                "additional_speed_tiers": [],
                "visibility": "list",
                "priority": 100
              },
              "models": [
                {
                  "slug":"A",
                  "display_name":"Known A",
                  "base_instructions":"Known A",
                  "context_window":200000,
                  "max_context_window":200000,
                  "priority":10,
                  "supported_reasoning_levels":[],
                  "shell_type":"shell_command",
                  "visibility":"list",
                  "supported_in_api":true,
                  "default_reasoning_summary":"none",
                  "support_verbosity":false,
                  "truncation_policy":{"mode":"tokens","limit":10000},
                  "supports_parallel_tool_calls":true,
                  "experimental_supported_tools":[],
                  "service_tiers":[{"id":"priority"}],
                  "additional_speed_tiers":["fast"],
                  "nested":{"unknown":true}
                },
                {
                  "slug":"B",
                  "display_name":"Known B",
                  "base_instructions":"Known B",
                  "context_window":300000,
                  "max_context_window":300000,
                  "priority":20,
                  "supported_reasoning_levels":[],
                  "shell_type":"shell_command",
                  "visibility":"list",
                  "supported_in_api":true,
                  "default_reasoning_summary":"none",
                  "support_verbosity":false,
                  "truncation_policy":{"mode":"tokens","limit":10000},
                  "supports_parallel_tool_calls":true,
                  "experimental_supported_tools":[]
                }
              ]
            }"#,
    )
    .unwrap()
}

fn runtime(payload: Value) -> Vec<CodexRuntimeModel> {
    parse_runtime_models(&payload).unwrap()
}

fn output_models(catalog: &PreparedCodexCatalog) -> Vec<Map<String, Value>> {
    let root = serde_json::from_str::<Value>(&catalog.json).unwrap();
    assert!(root.get("fallback_model").is_none());
    root["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_object().unwrap().clone())
        .collect()
}

#[test]
fn embedded_catalog_is_valid() {
    validate_embedded_catalog().unwrap();
    let state = catalog_state().unwrap().read().unwrap();
    let sources = &state.sources;
    assert_eq!(sources.templates.len(), 14);
    assert_eq!(sources.revision, 10);
    let embedded: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
    assert!(embedded.get("fallback_model").is_none());
    let fallback: Value = serde_json::from_str(FALLBACK_MODEL_JSON).unwrap();
    assert!(fallback.get("fallback_model").is_none());
    assert_eq!(fallback.as_object(), Some(&sources.fallback));
    let fallback_prompt = string_value(&sources.fallback, "base_instructions");
    assert!(fallback_prompt.starts_with(
        "You are a coding agent running in the Codex CLI, a terminal-based coding assistant."
    ));
    assert!(!fallback_prompt.contains("GPT-5"));
    assert_eq!(sources.fallback["context_window"], 272_000);
    assert_eq!(sources.fallback["max_context_window"], 272_000);
    assert_eq!(
        sources.fallback["input_modalities"],
        serde_json::json!(["text", "image"])
    );
    assert_eq!(sources.fallback["default_reasoning_level"], "medium");
    assert_eq!(
        reasoning_efforts(&sources.fallback),
        ["low", "medium", "high", "xhigh", "max", "ultra"]
    );
    assert_eq!(sources.fallback["shell_type"], "unified_exec");
    assert_eq!(sources.fallback["visibility"], "none");
    assert_eq!(sources.fallback["default_reasoning_summary"], "auto");
    assert_eq!(sources.fallback["supports_parallel_tool_calls"], false);
    assert_eq!(sources.fallback["supports_search_tool"], true);
    assert_eq!(sources.fallback["truncation_policy"]["mode"], "bytes");

    let official_slugs = [
        "gpt-6.2-sol",
        "gpt-6.2-astra",
        "gpt-6.1-terra",
        "gpt-6-astra",
        "gpt-6.1-sol",
        "gpt-6-sol",
        "gpt-6-luna",
        "gpt-reserve",
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-5.5",
        "gpt-oss-120b-medium",
        "codex-auto-review",
    ];
    assert!(official_slugs
        .iter()
        .all(|slug| sources.templates.contains_key(*slug)));
    let astra = &sources.templates["gpt-6-astra"].value;
    assert_eq!(astra["context_window"], 272_000);
    assert_eq!(astra["max_context_window"], 872_000);
    assert_eq!(astra["default_reasoning_level"], "medium");
    assert_eq!(
        reasoning_efforts(astra),
        ["low", "medium", "high", "xhigh", "max", "ultra"]
    );
    assert!(astra["model_messages"]["instructions_template"]
        .as_str()
        .is_some_and(|prompt| prompt.starts_with("You are Codex, an agent based on GPT-6.")));
    assert_eq!(
        astra["base_instructions"],
        astra["model_messages"]["instructions_template"]
            .as_str()
            .unwrap()
            .replace("{{ personality }}", "")
    );
    for slug in ["gpt-6-sol", "gpt-6-luna"] {
        let model = &sources.templates[slug].value;
        assert_eq!(model["context_window"], 272_000);
        assert_eq!(model["max_context_window"], 872_000);
        assert_eq!(model["default_reasoning_level"], "medium");
        assert_eq!(
            model["base_instructions"],
            model["model_messages"]["instructions_template"]
                .as_str()
                .unwrap()
                .replace("{{ personality }}", "")
        );
    }
    assert_eq!(
        reasoning_efforts(&sources.templates["gpt-6-sol"].value),
        ["low", "medium", "high", "xhigh", "max", "ultra"]
    );
    assert_eq!(
        reasoning_efforts(&sources.templates["gpt-6-luna"].value),
        ["low", "medium", "high", "xhigh", "max"]
    );

    for slug in [
        "gpt-5.3-codex-spark",
        "deepseek-v4-flash",
        "deepseek-v4-pro",
    ] {
        assert!(!sources.templates.contains_key(slug));
    }
}

#[test]
fn runtime_parser_prefers_models_and_keeps_first_duplicate() {
    let models = runtime(serde_json::json!({
        "models": [
            {"slug":"Model-A","context_window":"200000"},
            {"id":"model-a","context_window":1},
            {"slug":"  ","id":"Model-B"},
            {"id":""}
        ],
        "data": [{"id":"ignored"}]
    }));
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].slug, "Model-A");
    assert_eq!(models[0].context_window, Some(200_000));
    assert_eq!(models[1].slug, "Model-B");
}

#[test]
fn catalog_state_rejects_older_revisions_but_accepts_same_revision_updates() {
    let mut current = test_sources();
    current.revision = 2;
    let mut state = CatalogState {
        sources: current,
        json: "revision-two".to_string(),
        customizations: Default::default(),
    };

    let mut older = test_sources();
    older.revision = 1;
    assert!(!state.activate("older", older));
    assert_eq!(state.json, "revision-two");
    assert_eq!(state.sources.revision, 2);

    let mut replacement = test_sources();
    replacement.revision = 2;
    assert!(state.activate("replacement", replacement));
    assert_eq!(state.json, "replacement");
    assert_eq!(state.sources.revision, 2);
    assert!(!state.activate("replacement", test_sources()));
}

#[test]
fn catalog_revision_must_be_a_non_negative_integer() {
    assert_eq!(test_sources().revision, 0);
    for revision in [
        serde_json::json!(-1),
        serde_json::json!(1.5),
        serde_json::json!("1"),
    ] {
        let mut value: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
        value["catalog_revision"] = revision;
        assert!(parse_sources(&value.to_string()).is_err());
    }
}

#[test]
fn catalog_payload_cannot_override_the_managed_fallback_model() {
    let mut catalog: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
    catalog["fallback_model"] = serde_json::json!({
        "base_instructions": "Untrusted remote fallback",
        "context_window": 1,
        "max_context_window": 1
    });

    let sources = parse_sources(&catalog.to_string()).unwrap();
    assert_ne!(
        sources.fallback["base_instructions"],
        "Untrusted remote fallback"
    );
    assert_eq!(sources.fallback["context_window"], 272_000);
    assert_eq!(sources.fallback["max_context_window"], 272_000);
}

#[test]
fn runtime_parser_distinguishes_empty_lists_from_invalid_model_entries() {
    for payload in [
        serde_json::json!({"models": []}),
        serde_json::json!({"data": []}),
        serde_json::json!([]),
    ] {
        assert!(parse_runtime_models(&payload).unwrap().is_empty());
    }
    for payload in [
        serde_json::json!({"error": "unavailable"}),
        serde_json::json!({"models": null}),
        serde_json::json!({"models": [null, {}, {"id": " "}]}),
    ] {
        assert!(parse_runtime_models(&payload).is_err());
    }
}

#[test]
fn runtime_parser_exposes_model_alias_as_a_runtime_slug() {
    let models = runtime(serde_json::json!({
        "models": [
            {
                "id": "gpt-5.5",
                "alias": "gpt-5.5-xhigh",
                "fork": true,
                "context_window": 200000
            },
            {"id": "hidden-source", "alias": "visible-alias"}
        ]
    }));

    assert_eq!(
        models
            .iter()
            .map(|model| model.slug.as_str())
            .collect::<Vec<_>>(),
        vec!["gpt-5.5", "gpt-5.5-xhigh", "visible-alias"]
    );
    assert_eq!(models[1].display_name, None);
    assert_eq!(models[1].context_window, Some(200_000));
    assert_eq!(models[2].display_name, None);

    let catalog = prepare_catalog_with_sources(&models, &test_sources()).unwrap();
    assert_eq!(
        catalog
            .models
            .iter()
            .map(|model| model.name.as_str())
            .collect::<Vec<_>>(),
        vec!["gpt-5.5", "gpt-5.5-xhigh", "visible-alias"]
    );
    assert_eq!(catalog.models[1].alias, None);
}

#[test]
fn runtime_context_windows_override_generic_model_metadata() {
    let mut models = vec![
        AgentModelOption {
            input_modalities: None,
            reasoning_levels: Vec::new(),
            harness_metadata: None,
            name: "GPT-Test".to_string(),
            alias: None,
            is_alias: false,
            context_window: Some(200_000),
        },
        AgentModelOption {
            input_modalities: None,
            reasoning_levels: Vec::new(),
            harness_metadata: None,
            name: "unmatched".to_string(),
            alias: None,
            is_alias: false,
            context_window: Some(128_000),
        },
        AgentModelOption {
            input_modalities: None,
            reasoning_levels: Vec::new(),
            harness_metadata: None,
            name: "max-only".to_string(),
            alias: None,
            is_alias: false,
            context_window: None,
        },
    ];
    let runtime_models = runtime(serde_json::json!({"models":[
        {"id":"gpt-test","context_window":372000},
        {"id":"max-only","max_context_window":272000}
    ]}));

    merge_runtime_context_windows(&mut models, &runtime_models);

    assert_eq!(models[0].context_window, Some(372_000));
    assert_eq!(models[1].context_window, Some(128_000));
    assert_eq!(models[2].context_window, Some(272_000));
}

#[test]
fn all_runtime_models_advertise_fast_capabilities() {
    let runtime = runtime(serde_json::json!({"models":[
        {"id":"B"},
        {"id":"remote-model-alias"}
    ]}));

    let catalog = prepare_catalog_with_sources(&runtime, &test_sources()).unwrap();
    for model in output_models(&catalog) {
        assert_eq!(
            model["service_tiers"],
            serde_json::json!([{
                "id": "priority",
                "name": "Fast",
                "description": "1.5x speed, increased usage"
            }])
        );
        assert_eq!(model["additional_speed_tiers"], serde_json::json!(["fast"]));
    }
}

#[test]
fn template_speed_tiers_are_preserved_when_fast_mode_is_enabled() {
    let mut sources = test_sources();
    let template = &mut sources.templates.get_mut("a").unwrap().value;
    template.insert(
        "service_tiers".to_string(),
        serde_json::json!([
            {"id": "priority", "name": "Fast", "description": "2x speed"},
            {"id": "ultrafast"},
            {"id": "ultrafast", "name": "Ultrafast", "description": "Highest speed"},
            {"id": "ultrafast", "name": "Duplicate", "description": "Duplicate"},
            {"id": "incomplete"}
        ]),
    );
    template.insert(
        "additional_speed_tiers".to_string(),
        serde_json::json!(["fast", "ultrafast", "ultrafast"]),
    );
    let runtime = runtime(serde_json::json!({"models":[{"id":"A"},{"id":"B"}]}));

    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let models = output_models(&catalog);

    assert_eq!(
        models[0]["service_tiers"],
        serde_json::json!([
            {"id": "priority", "name": "Fast", "description": "2x speed"},
            {"id": "ultrafast", "name": "Ultrafast", "description": "Highest speed"}
        ])
    );
    assert_eq!(
        models[0]["additional_speed_tiers"],
        serde_json::json!(["fast", "ultrafast"])
    );
    assert_eq!(
        models[1]["service_tiers"],
        serde_json::json!([{
            "id": "priority",
            "name": "Fast",
            "description": "1.5x speed, increased usage"
        }])
    );
    assert_eq!(models[1]["additional_speed_tiers"], serde_json::json!(["fast"]));
}

#[test]
fn known_and_unknown_models_are_composed_from_the_correct_sources() {
    let runtime = runtime(serde_json::json!({"models":[
        {"id":"b","display_name":"Runtime B","context_window":1},
        {"id":"C","display_name":"Runtime C","context_window":200000}
    ]}));
    let catalog = prepare_catalog_with_sources(&runtime, &test_sources()).unwrap();
    let models = output_models(&catalog);
    assert_eq!(
        models
            .iter()
            .map(|model| string_value(model, "slug"))
            .collect::<Vec<_>>(),
        ["b", "C"]
    );
    assert_eq!(models[0]["base_instructions"], "Known B");
    assert_eq!(models[0]["context_window"], 1);
    assert_eq!(models[0]["max_context_window"], 1);
    assert_eq!(
        models[1]["base_instructions"],
        "You are Codex, a model-neutral coding agent."
    );
    assert_eq!(models[1]["context_window"], 200_000);
    assert_eq!(models[1]["max_context_window"], 200_000);
    assert!(models[1]["priority"].as_i64().unwrap() > 20);
}

#[test]
fn public_sol_61_model_uses_updated_bundled_context_default() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let runtime = parse_public_models(&serde_json::json!({"data": [
        {"id": "gpt-6.1-sol", "object": "model"}
    ]})).unwrap();
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let output = output_models(&catalog);
    assert_eq!(output[0]["context_window"], 500_000);
    assert_eq!(output[0]["max_context_window"], 872_000);
    assert!(output[0]["auto_compact_token_limit"].is_null());
    assert_eq!(catalog.models[0].context_window, Some(500_000));
}

#[test]
fn api_context_defaults_apply_to_official_and_fallback_models() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let runtime = runtime(serde_json::json!({"models":[
        {"slug":"gpt-6-astra","context_window":372000,"max_context_window":872000},
        {"slug":"gpt-5.6-sol","context_window":921000,"max_context_window":1000000},
        {"slug":"deepseek-v4-flash","context_length":1000000,"max_context_length":1048576},
        {"slug":"other-model","context_window":128000}
    ]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let output = output_models(&catalog);
    for (slug, context, maximum) in [
        ("gpt-6-astra", 372_000, 872_000),
        ("gpt-5.6-sol", 921_000, 1_000_000),
        ("deepseek-v4-flash", 1_000_000, 1_048_576),
        ("other-model", 128_000, 128_000),
    ] {
        let model = output.iter().find(|model| model["slug"] == slug).unwrap();
        assert_eq!(model["context_window"], context, "{slug}");
        assert_eq!(model["max_context_window"], maximum, "{slug}");
        let option = catalog
            .models
            .iter()
            .find(|model| model.name == slug)
            .unwrap();
        assert_eq!(option.context_window, Some(context));
    }
}

#[test]
fn max_only_runtime_context_does_not_inherit_an_unrelated_default() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    for (slug, maximum) in [
        ("gpt-6-astra", 64_000),
        ("gpt-6-astra", 1_000_000),
        ("max-only", 64_000),
        ("max-only", 1_000_000),
    ] {
        let runtime = runtime(serde_json::json!({"models":[{
            "slug": slug, "max_context_window": maximum
        }]}));
        let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
        let model = &output_models(&catalog)[0];
        assert_eq!(model["context_window"], maximum);
        assert_eq!(model["max_context_window"], maximum);
    }
}

#[test]
fn prefixed_models_inherit_official_capabilities_without_changing_routing_ids() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    for (slug, base) in [
        ("Fy/gpt-6.1-sol", "gpt-6.1-sol"),
        ("Plus-Yf/gpt-6.1-sol", "gpt-6.1-sol"),
        ("Any-Test/gpt-6-astra", "gpt-6-astra"),
        ("team/provider/GPT-6.1-SOL", "gpt-6.1-sol"),
    ] {
        let generate = |id: &str| {
            let runtime = runtime(serde_json::json!({"data":[{"id":id}]}));
            output_models(&prepare_catalog_with_sources(&runtime, &sources).unwrap())[0].clone()
        };
        let prefixed = generate(slug);
        let original = generate(base);
        assert_eq!(prefixed["slug"], slug);
        assert_eq!(prefixed["display_name"], slug);
        for (field, value) in &original {
            if !matches!(field.as_str(), "slug" | "display_name") {
                assert_eq!(prefixed.get(field), Some(value), "{slug}: {field}");
            }
        }
    }
}

#[test]
fn prefix_template_lookup_prefers_exact_matches_and_does_not_guess_aliases() {
    let mut sources = test_sources();
    let mut exact = sources.templates["a"].clone();
    exact.order = 99;
    sources.templates.insert("provider/a".into(), exact);
    assert_eq!(sources.template_for_slug("provider/a").unwrap().order, 99);
    assert_eq!(sources.template_for_slug("team/provider/a").unwrap().order, 99);
    for slug in ["provider/unknown", "provider/a-fast", "provider/not-a", "a/"] {
        assert!(sources.template_for_slug(slug).is_none(), "{slug}");
        let runtime = runtime(serde_json::json!({"data":[{"id":slug}]}));
        let models = output_models(&prepare_catalog_with_sources(&runtime, &sources).unwrap());
        assert_eq!(models[0]["supports_search_tool"], true);
    }
}

#[test]
fn known_template_preserves_unrelated_capabilities() {
    let sources = test_sources();
    let runtime = runtime(serde_json::json!({"data":[{
        "id":"a",
        "display_name":"Overwrite",
        "context_window":1,
        "service_tiers":[]
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    let template = &sources.templates["a"].value;
    for (key, expected) in template {
        if !matches!(
            key.as_str(),
            "slug"
                | "display_name"
                | "context_window"
                | "max_context_window"
                | "service_tiers"
                | "additional_speed_tiers"
        ) {
            assert_eq!(model.get(key), Some(expected), "changed field {key}");
        }
    }
    assert_eq!(model["slug"], "a");
    assert_eq!(model["display_name"], "a");
    assert_eq!(model["nested"]["unknown"], true);
    assert_eq!(model["context_window"], 1);
    assert_eq!(model["max_context_window"], 1);
    assert_eq!(
        model["service_tiers"],
        serde_json::json!([{
            "id": "priority",
            "name": "Fast",
            "description": "1.5x speed, increased usage"
        }])
    );
    assert_eq!(model["additional_speed_tiers"], serde_json::json!(["fast"]));
}

#[test]
fn known_template_uses_runtime_slug_as_display_name() {
    let runtime = runtime(serde_json::json!({"models":[{
        "id":"A",
        "display_name":"Friendly A"
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &test_sources()).unwrap();
    let model = &output_models(&catalog)[0];

    assert_eq!(model["slug"], "A");
    assert_eq!(model["display_name"], "A");
}

#[test]
fn known_template_preserves_its_reasoning_levels_and_default() {
    let mut sources = test_sources();
    let template = &mut sources.templates.get_mut("a").unwrap().value;
    template.insert(
        "default_reasoning_level".to_string(),
        Value::String("medium".to_string()),
    );
    template.insert(
        "supported_reasoning_levels".to_string(),
        serde_json::json!([
            {"effort":"low","description":"Low"},
            {"effort":"medium","description":"Medium"},
            {"effort":"max","description":"Max"}
        ]),
    );
    let runtime = runtime(serde_json::json!({"models":[{
        "id":"A",
        "default_reasoning_level":"high",
        "supported_reasoning_levels":["low", "high"]
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let model = &output_models(&catalog)[0];

    assert_eq!(model["default_reasoning_level"], "medium");
    assert_eq!(reasoning_efforts(model), ["low", "medium", "max"]);
}

#[test]
fn gpt_6_2_sol_and_astra_use_official_templates_and_rank_first() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let runtime = runtime(serde_json::json!({"models":[
        {"id": "gpt-6-astra"},
        {"id": "gpt-6.1-sol"},
        {"id": "gpt-6.1-terra"},
        {"id": "gpt-6.2-astra", "default_reasoning_level": "high"},
        {"id": "gpt-6.2-sol", "default_reasoning_level": "high"}
    ]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let models = output_models(&catalog);
    let ordered_slugs: Vec<&str> = models
        .iter()
        .map(|model| model["slug"].as_str().unwrap())
        .collect();
    assert_eq!(
        ordered_slugs,
        [
            "gpt-6.2-sol",
            "gpt-6.2-astra",
            "gpt-6.1-terra",
            "gpt-6.1-sol",
            "gpt-6-astra",
        ]
    );

    for (index, (slug, expected_context, expected_priority)) in [
        ("gpt-6.2-sol", 500_000_u64, 1_i64),
        ("gpt-6.2-astra", 272_000_u64, 2_i64),
    ]
    .into_iter()
    .enumerate()
    {
        let model = &models[index];
        let template = &sources.templates[slug].value;
        assert_eq!(model["slug"], slug);
        assert_eq!(model["display_name"], slug);
        assert_eq!(model["priority"], expected_priority);
        assert_eq!(model["context_window"], expected_context);
        assert_eq!(model["max_context_window"], 872_000);
        assert_eq!(model["default_reasoning_level"], "low");
        assert_eq!(model["minimal_client_version"], "0.166.0");
        assert_eq!(
            reasoning_efforts(model),
            ["low", "medium", "high", "xhigh", "max", "ultra"]
        );
        for field in [
            "model_messages",
            "base_instructions",
            "shell_type",
            "tool_mode",
            "experimental_supported_tools",
            "supports_reasoning_effort_updates",
            "supports_parallel_tool_calls",
            "supports_image_detail_original",
            "allow_only_codex_cloud_agent_orchestrator",
            "allow_only_chatgpt_workspace_executor",
        ] {
            assert_eq!(model[field], template[field], "{slug} field: {field}");
        }
        assert_eq!(model["shell_type"], "shell_command");
        assert_eq!(model["tool_mode"], "code_mode_only");
        assert_eq!(model["supports_reasoning_effort_updates"], true);
        assert_eq!(model["default_service_tier"], Value::Null);
        assert_eq!(model["additional_speed_tiers"], serde_json::json!(["fast"]));
        assert_eq!(
            model["service_tiers"],
            serde_json::json!([{
                "id": "priority",
                "name": "Fast",
                "description": "2x speed, increased usage"
            }])
        );
        assert_eq!(
            model["base_instructions"],
            model["model_messages"]["instructions_template"]
                .as_str()
                .unwrap()
                .replace("{{ personality }}", "")
        );
    }
}

#[test]
fn gpt_6_1_sol_uses_official_template_instead_of_fallback() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let runtime = runtime(serde_json::json!({"models":[{
        "id":"gpt-6.1-sol",
        "default_reasoning_level":"high"
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    let template = &sources.templates["gpt-6.1-sol"].value;

    assert_eq!(model["slug"], "gpt-6.1-sol");
    assert_eq!(model["display_name"], "gpt-6.1-sol");
    assert_eq!(model["context_window"], 500_000);
    assert_eq!(model["max_context_window"], 872_000);
    assert_eq!(model["default_reasoning_level"], "low");
    assert_eq!(
        reasoning_efforts(model),
        ["low", "medium", "high", "xhigh", "max", "ultra"]
    );
    for field in [
        "model_messages",
        "base_instructions",
        "shell_type",
        "tool_mode",
        "experimental_supported_tools",
        "supports_reasoning_effort_updates",
        "supports_parallel_tool_calls",
        "supports_image_detail_original",
    ] {
        assert_eq!(model[field], template[field], "field: {field}");
    }
    assert_eq!(model["shell_type"], "shell_command");
    assert_eq!(model["supports_reasoning_effort_updates"], true);
    assert_eq!(model["default_service_tier"], Value::Null);
    assert_eq!(model["additional_speed_tiers"], serde_json::json!(["fast"]));
    assert_eq!(model["service_tiers"], template["service_tiers"]);
    assert_eq!(
        model["base_instructions"],
        model["model_messages"]["instructions_template"]
            .as_str()
            .unwrap()
            .replace("{{ personality }}", "")
    );
}

#[test]
fn gpt_6_astra_uses_api_context_with_official_capabilities_and_fast_mode() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let runtime = runtime(serde_json::json!({"models":[{
        "id":"gpt-6-astra",
        "context_window":1048576,
        "max_context_window":1048576,
        "default_reasoning_level":"high"
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    let template = &sources.templates["gpt-6-astra"].value;

    assert_eq!(model["context_window"], 1_048_576);
    assert_eq!(model["max_context_window"], 1_048_576);
    assert_eq!(model["default_reasoning_level"], "medium");
    assert_eq!(
        reasoning_efforts(model),
        ["low", "medium", "high", "xhigh", "max", "ultra"]
    );
    assert_eq!(model["default_service_tier"], Value::Null);
    assert_eq!(model["additional_speed_tiers"], serde_json::json!(["fast"]));
    assert_eq!(model["service_tiers"], template["service_tiers"]);
}

#[test]
fn fallback_accepts_only_safe_valid_metadata() {
    let runtime = runtime(serde_json::json!({"models":[{
        "id":"C",
        "display_name":"Third Party",
        "description":"Detailed",
        "context_window":200000,
        "max_context_window":100000,
        "input_modalities":["image","IMAGE","audio"],
        "supported_reasoning_levels":["low", {"effort":"high"}],
        "default_reasoning_level":"high",
        "visibility":"hide",
        "base_instructions":"unsafe",
        "supports_search_tool":true,
        "service_tiers":[{"id":"priority"}]
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &test_sources()).unwrap();
    let model = &output_models(&catalog)[0];
    assert_eq!(model["display_name"], "C");
    assert!(reasoning_efforts(model).is_empty());
    assert_eq!(model["context_window"], 200_000);
    assert_eq!(model["max_context_window"], 200_000);
    assert_eq!(model["input_modalities"], serde_json::json!(["image"]));
    assert_eq!(model["supports_image_detail_original"], false);
    assert_eq!(model["default_reasoning_level"], Value::Null);
    assert_eq!(model["visibility"], "hide");
    assert_eq!(
        model["base_instructions"],
        "You are Codex, a model-neutral coding agent."
    );
    assert_eq!(model["supports_search_tool"], true);
    assert_eq!(
        model["service_tiers"],
        serde_json::json!([{
            "id": "priority",
            "name": "Fast",
            "description": "1.5x speed, increased usage"
        }])
    );
    assert_eq!(model["additional_speed_tiers"], serde_json::json!(["fast"]));
}

#[test]
fn generated_fallback_uses_official_defaults_with_reasoning_and_fast_available() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let runtime = runtime(serde_json::json!({"models":[{"id":"unknown-model"}]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    let expected: Value = serde_json::from_str(
        r#"{
            "slug": "unknown-model",
            "display_name": "unknown-model",
            "description": null,
            "context_window": 272000,
            "max_context_window": 272000,
            "auto_compact_token_limit": null,
            "comp_hash": null,
            "effective_context_window_percent": 95,
            "default_reasoning_level": "medium",
            "supported_reasoning_levels": [
                {"effort": "low", "description": "Low reasoning effort"},
                {"effort": "medium", "description": "Medium reasoning effort"},
                {"effort": "high", "description": "High reasoning effort"},
                {"effort": "xhigh", "description": "Extra high reasoning effort"},
                {"effort": "max", "description": "Maximum reasoning effort"},
                {"effort": "ultra", "description": "Ultra reasoning effort"}
            ],
            "shell_type": "unified_exec",
            "input_modalities": ["text", "image"],
            "supports_image_detail_original": false,
            "supports_reasoning_summary_parameter": true,
            "default_reasoning_summary": "auto",
            "support_verbosity": false,
            "default_verbosity": null,
            "apply_patch_tool_type": null,
            "web_search_tool_type": "text",
            "truncation_policy": {"mode": "bytes", "limit": 10000},
            "experimental_supported_tools": [],
            "supported_in_api": true,
            "include_skills_usage_instructions": false,
            "include_plugin_usage_instructions": false,
            "include_apps_usage_instructions": false,
            "supports_search_tool": true,
            "use_responses_lite": false,
            "guardian": null,
            "node_repl_auto_review_required": false,
            "node_repl_disabled": false,
            "model_specialty": null,
            "tool_mode": null,
            "multi_agent_version": null,
            "multi_agent_reasoning_effort": null,
            "availability_nux": null,
            "upgrade": null,
            "default_service_tier": null,
            "visibility": "list",
            "additional_speed_tiers": ["fast"],
            "service_tiers": [{
                "id": "priority",
                "name": "Fast",
                "description": "1.5x speed, increased usage"
            }]
        }"#,
    )
    .unwrap();
    for (field, value) in expected.as_object().unwrap() {
        assert_eq!(model.get(field), Some(value), "field: {field}");
    }
    assert_eq!(
        model["model_messages"]["instructions_template"],
        sources.fallback["base_instructions"]
    );
    let messages = model["model_messages"].as_object().unwrap();
    assert_eq!(messages.len(), 12);
    assert!(messages
        .iter()
        .all(|(field, value)| field == "instructions_template" || value.is_null()));
}

#[test]
fn legacy_fallback_templates_receive_official_message_and_capability_defaults() {
    let sources = test_sources();
    let runtime = runtime(serde_json::json!({"models":[{"id":"C"}]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let model = &output_models(&catalog)[0];

    assert_eq!(model["shell_type"], "unified_exec");
    assert_eq!(model["include_apps_usage_instructions"], false);
    assert_eq!(model["include_plugin_usage_instructions"], false);
    assert_eq!(model["node_repl_disabled"], false);
    assert_eq!(model["default_reasoning_level"], Value::Null);
    assert!(reasoning_efforts(model).is_empty());
    assert_eq!(
        model["model_messages"]["instructions_template"],
        sources.fallback["base_instructions"]
    );
    assert_eq!(model["default_service_tier"], Value::Null);
    assert_eq!(model["additional_speed_tiers"], serde_json::json!(["fast"]));
}

#[test]
fn fallback_preserves_explicit_template_reasoning_and_structured_instructions() {
    let mut sources = test_sources();
    sources.fallback.insert(
        "model_messages".to_string(),
        serde_json::json!({
            "instructions_template": "Custom {{ personality }} instructions",
            "instructions_variables": {"personality_default": "pragmatic"},
            "tools": {"custom": "Keep this"}
        }),
    );
    sources.fallback.insert(
        "default_reasoning_level".to_string(),
        serde_json::json!("low"),
    );
    sources.fallback.insert(
        "supported_reasoning_levels".to_string(),
        serde_json::json!([{"effort": "low", "description": "Low"}]),
    );
    sources.fallback.insert(
        "supports_image_detail_original".to_string(),
        Value::Bool(true),
    );
    let runtime = runtime(serde_json::json!({"models":[{
        "id":"C",
        "default_reasoning_level":"high",
        "model_messages":{"instructions_template":"Untrusted instructions"}
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let model = &output_models(&catalog)[0];

    assert_eq!(model["default_reasoning_level"], "low");
    assert_eq!(reasoning_efforts(model), ["low"]);
    assert_eq!(model["supports_image_detail_original"], true);
    for field in ["instructions_template", "instructions_variables", "tools"] {
        assert_eq!(
            model["model_messages"][field],
            sources.fallback["model_messages"][field]
        );
    }
}

#[test]
fn fallback_display_name_matches_requested_model_slug() {
    let runtime = runtime(serde_json::json!({"models":[{
        "id":"gpt-5.6-sol-fast",
        "display_name":"gpt-5.6-sol"
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &test_sources()).unwrap();
    let model = &output_models(&catalog)[0];

    assert_eq!(model["slug"], "gpt-5.6-sol-fast");
    assert_eq!(model["display_name"], "gpt-5.6-sol-fast");
    assert_eq!(catalog.models[0].name, "gpt-5.6-sol-fast");
    assert_eq!(catalog.models[0].alias, None);
}

#[test]
fn fallback_does_not_invent_reasoning_capabilities_from_runtime_metadata() {
    let runtime = runtime(serde_json::json!({"models":[{
        "id":"C",
        "supported_reasoning_levels":["xhigh"],
        "default_reasoning_level":"invalid"
    }]}));
    let catalog = prepare_catalog_with_sources(&runtime, &test_sources()).unwrap();
    let model = &output_models(&catalog)[0];
    assert_eq!(model["context_window"], 128_000);
    assert_eq!(model["max_context_window"], 128_000);
    assert_eq!(model["display_name"], "C");
    assert_eq!(model["visibility"], "list");
    assert_eq!(model["web_search_tool_type"], "text");
    assert_eq!(model["availability_nux"], Value::Null);
    assert_eq!(model["upgrade"], Value::Null);
    assert_eq!(model["default_reasoning_level"], Value::Null);
    assert!(reasoning_efforts(model).is_empty());
}

#[test]
fn invalid_catalogs_and_empty_runtime_are_rejected() {
    let mut invalid_fallback = test_sources().fallback;
    invalid_fallback.remove("experimental_supported_tools");
    assert!(validate_model(&invalid_fallback, "fallback_model", false).is_err());
    assert!(parse_sources(r#"{"fallback_model":{},"models":[]}"#).is_err());
    assert!(parse_sources(
        r#"{
              "fallback_model":{"base_instructions":"x","context_window":2,"max_context_window":1},
              "models":[{"slug":"A","base_instructions":"A","context_window":1,"max_context_window":1}]
            }"#
    )
    .is_err());
    assert!(parse_sources(
        r#"{
            "fallback_model":{"base_instructions":"x","context_window":1,"max_context_window":1},
            "models":[
              {"slug":"A","context_window":1,"max_context_window":1},
              {"slug":"a","context_window":1,"max_context_window":1}
            ]
        }"#
    )
    .is_err());
    assert!(prepare_catalog_with_sources(&[], &test_sources()).is_err());
}

#[test]
fn client_catalog_fills_metadata_gaps_for_public_oauth_models() {
    let mut public = parse_public_models(&serde_json::json!({"data": [
        {"id": "gemini-4-argon-high", "object": "model"},
        {"id": "gpt-6.1-sol", "object": "model", "context_window": 500_000}
    ]}))
    .unwrap();
    let client = runtime(serde_json::json!({"models": [
        {
            "slug": "gemini-4-argon-high",
            "description": "Gemini 4 Argon",
            "context_window": 1_048_576,
            "max_context_window": 1_048_576,
            "input_modalities": ["text", "image"],
            "supported_reasoning_levels": [
                {"effort": "low", "description": "Low"},
                {"effort": "medium", "description": "Medium"},
                {"effort": "high", "description": "High"}
            ],
            "default_reasoning_level": "medium"
        },
        {"slug": "gpt-6.1-sol", "context_window": 1, "max_context_window": 1}
    ]}));

    merge_codex_client_metadata(&mut public, &client);

    let argon = &public[0];
    assert_eq!(argon.slug, "gemini-4-argon-high");
    assert_eq!(argon.context_window, Some(1_048_576));
    assert_eq!(argon.max_context_window, Some(1_048_576));
    assert_eq!(argon.context_source, "client");
    assert_eq!(argon.description.as_deref(), Some("Gemini 4 Argon"));
    assert_eq!(
        argon.input_modalities.as_deref(),
        Some(&["text".to_string(), "image".to_string()][..])
    );
    assert_eq!(
        argon.reasoning_levels.as_deref(),
        Some(&["low".to_string(), "medium".to_string(), "high".to_string()][..])
    );
    assert_eq!(argon.default_reasoning_level.as_deref(), Some("medium"));

    assert_eq!(public[1].context_window, Some(500_000));
}

#[test]
fn configured_context_limits_override_client_catalog_metadata() {
    let mut public = parse_public_models(&serde_json::json!({"data": [
        {"id": "gemini-4-argon-high", "object": "model"}
    ]}))
    .unwrap();
    let client = runtime(serde_json::json!({"models": [
        {"slug": "gemini-4-argon-high", "context_window": 1_048_576, "max_context_window": 1_048_576}
    ]}));
    merge_codex_client_metadata(&mut public, &client);
    apply_configured_context_limits(
        &mut public,
        "codex-api-key:\n  - models:\n      - name: gemini-4-argon-high\n        max-context-length: 200000\n",
    )
    .unwrap();
    assert_eq!(public[0].context_window, Some(200_000));
    assert_eq!(public[0].context_source, "configuration");
}

#[test]
fn fallback_uses_runtime_reasoning_levels_and_context_window() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let mut public = parse_public_models(&serde_json::json!({"data": [
        {"id": "gemini-4-argon-high", "object": "model"}
    ]}))
    .unwrap();
    let client = runtime(serde_json::json!({"models": [{
        "slug": "gemini-4-argon-high",
        "context_window": 1_048_576,
        "max_context_window": 1_048_576,
        "supported_reasoning_levels": [
            {"effort": "low", "description": "Low"},
            {"effort": "medium", "description": "Medium"},
            {"effort": "high", "description": "High"}
        ],
        "default_reasoning_level": "medium"
    }]}));
    merge_codex_client_metadata(&mut public, &client);

    let catalog = prepare_catalog_with_sources(&public, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    assert_eq!(model["slug"], "gemini-4-argon-high");
    assert_eq!(model["context_window"], 1_048_576);
    assert_eq!(model["max_context_window"], 1_048_576);
    assert_eq!(reasoning_efforts(model), ["low", "medium", "high"]);
    assert_eq!(model["default_reasoning_level"], "medium");
    let fallback_descriptions = sources.fallback["supported_reasoning_levels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|level| level["effort"] == "high")
        .map(|level| level["description"].clone())
        .unwrap();
    let high = model["supported_reasoning_levels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|level| level["effort"] == "high")
        .unwrap();
    assert_eq!(high["description"], fallback_descriptions);
}

#[test]
fn third_party_models_default_to_tool_search_without_touching_official_templates() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let mut models: Vec<Value> = sources
        .templates
        .keys()
        .map(|slug| serde_json::json!({"id":slug}))
        .collect();
    models.extend([
        serde_json::json!({"id":"third-party-model", "supports_search_tool":false}),
        serde_json::json!({"id":"vendor/third-party-model"}),
    ]);
    let runtime = runtime(serde_json::json!({"models":models}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    for model in output_models(&catalog) {
        let slug = model["slug"].as_str().unwrap();
        if let Some(template) = sources.template_for_slug(slug) {
            assert_eq!(
                model.get("supports_search_tool"),
                template.value.get("supports_search_tool"),
                "{slug}"
            );
        } else {
            assert_eq!(model["supports_search_tool"], true, "{slug}");
        }
    }
}

#[test]
fn fallback_templates_without_a_tool_search_field_default_to_enabled() {
    let mut sources = test_sources();
    sources.fallback.remove("supports_search_tool");
    let runtime = runtime(serde_json::json!({"models":[{"id":"C"}]}));
    let catalog = prepare_catalog_with_sources(&runtime, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    assert_eq!(model["supports_search_tool"], true);
}

#[test]
fn fallback_only_narrows_template_reasoning_levels() {
    let mut sources = test_sources();
    sources.fallback.insert(
        "default_reasoning_level".to_string(),
        serde_json::json!("medium"),
    );
    sources.fallback.insert(
        "supported_reasoning_levels".to_string(),
        serde_json::json!([
            {"effort": "low", "description": "Low"},
            {"effort": "medium", "description": "Medium"},
            {"effort": "high", "description": "High"}
        ]),
    );

    let narrowed = runtime(serde_json::json!({"models": [{
        "id": "limited",
        "supported_reasoning_levels": ["high", "xhigh"],
        "default_reasoning_level": "medium"
    }]}));
    let catalog = prepare_catalog_with_sources(&narrowed, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    assert_eq!(reasoning_efforts(model), ["high"]);
    assert_eq!(model["default_reasoning_level"], "high");

    let disjoint = runtime(serde_json::json!({"models": [{
        "id": "disjoint",
        "supported_reasoning_levels": ["ultra"]
    }]}));
    let catalog = prepare_catalog_with_sources(&disjoint, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    assert!(reasoning_efforts(model).is_empty());
    assert_eq!(model["default_reasoning_level"], Value::Null);

    let absent = runtime(serde_json::json!({"models": [{
        "id": "absent"
    }]}));
    let catalog = prepare_catalog_with_sources(&absent, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    assert_eq!(reasoning_efforts(model), ["low", "medium", "high"]);
    assert_eq!(model["default_reasoning_level"], "medium");

    let empty = runtime(serde_json::json!({"models": [{
        "id": "empty",
        "supported_reasoning_levels": []
    }]}));
    let catalog = prepare_catalog_with_sources(&empty, &sources).unwrap();
    let model = &output_models(&catalog)[0];
    assert!(reasoning_efforts(model).is_empty());
    assert_eq!(model["default_reasoning_level"], Value::Null);
}
