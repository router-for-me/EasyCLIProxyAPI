use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

fn runtime_model(slug: &str) -> CodexRuntimeModel {
    CodexRuntimeModel {
        slug: slug.to_string(),
        display_name: None,
        description: None,
        context_window: None,
        max_context_window: None,
        context_source: "template",
        input_modalities: None,
        default_reasoning_level: None,
        reasoning_levels: None,
        hidden: false,
    }
}

fn temporary_path() -> std::path::PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "cpa-codex-model-customizations-{}-{}.json",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ))
}

#[test]
fn approval_model_persists_inherits_and_resets_without_template_override() {
    let mut state = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let runtime = vec![runtime_model("primary")];
    let path = temporary_path();
    let initial = snapshot_for_state(&runtime, &state).unwrap();
    let request = |snapshot: &CatalogEditorSnapshot, selection| CatalogEditorRequest {
        revision: snapshot.revision.clone(),
        review_model: selection,
        models: snapshot.models.iter().map(|model| CatalogEditorModelRequest {
            slug: model.slug.clone(), configuration: model.configuration.clone(),
        }).collect(),
    };
    let saved = save_for_state(&path, &runtime, request(&initial,
        Some(ReviewModelSelection { model: Some("review-alias".into()) })), &mut state).unwrap();
    assert_eq!(saved.default_auto_review_model.as_deref(), Some("review-alias"));
    assert_eq!(decode_customizations(&std::fs::read(&path).unwrap()).unwrap(), state.customizations);
    // A catalog-only edit preserves the global selection.
    let saved = save_for_state(&path, &runtime, request(&saved, None), &mut state).unwrap();
    assert_eq!(saved.default_auto_review_model.as_deref(), Some("review-alias"));
    let catalog = prepare_catalog_with_customizations(
        &[runtime_model("new-model")], &state.sources, &state.customizations).unwrap();
    let catalog: Value = serde_json::from_str(&catalog.json).unwrap();
    assert_eq!(catalog["models"][0]["auto_review_model_override"], "review-alias");
    assert!(save_for_state(&path, &runtime, request(&initial,
        Some(ReviewModelSelection { model: None })), &mut state).is_err());
    let saved = save_for_state(&path, &runtime, request(&saved,
        Some(ReviewModelSelection { model: None })), &mut state).unwrap();
    assert_eq!(saved.default_auto_review_model, None);
    let mut template = serde_json::json!({"slug": "primary", "auto_review_model_override": "template-review"})
        .as_object().unwrap().clone();
    apply_customizations(&mut template, &state.customizations).unwrap();
    assert!(!template.contains_key("auto_review_model_override"));
    assert_eq!(decode_customizations(br#"{"version":1,"models":{}}"#).unwrap(), ModelCustomizations::default());
    let _ = std::fs::remove_file(path);
}

#[test]
fn approval_model_validation_and_failed_write_preserve_state() {
    for id in ["", " padded", "line\nbreak"] {
        assert!(validate_review_model(Some(id)).is_err());
    }
    let mut state = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let snapshot = snapshot_for_state(&[], &state).unwrap();
    let directory = temporary_path();
    std::fs::create_dir(&directory).unwrap();
    let result = save_for_state(&directory, &[], CatalogEditorRequest {
        revision: snapshot.revision,
        models: vec![],
        review_model: Some(ReviewModelSelection { model: Some("review".into()) }),
    }, &mut state);
    assert!(result.is_err());
    assert_eq!(state.customizations, ModelCustomizations::default());
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn tool_search_overrides_survive_regeneration_and_restart_for_prefixed_and_unknown_models() {
    for (slug, enabled, official) in [
        ("Fy/gpt-6.1-sol", false, true),
        ("provider/custom-model", false, false),
        ("provider/opt-in-model", true, false),
    ] {
        let mut state = CatalogState {
            sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
            json: MODEL_CATALOG_JSON.to_string(),
            customizations: Default::default(),
        };
        let runtime = parse_public_models(&serde_json::json!({"data":[{"id":slug}]})).unwrap();
        let snapshot = snapshot_for_state(&runtime, &state).unwrap();
        assert_eq!(snapshot.models[0].has_official_template, official);
        assert_eq!(snapshot.models[0].defaults["supports_search_tool"], true, "{slug}");
        assert_eq!(snapshot.models[0].configuration["supports_search_tool"], true, "{slug}");
        let mut configuration = snapshot.models[0].configuration.clone();
        configuration.insert("supports_search_tool".into(), Value::Bool(enabled));
        let path = temporary_path();
        save_for_state(&path, &runtime, CatalogEditorRequest {
            review_model: None,
            revision: snapshot.revision,
            models: vec![CatalogEditorModelRequest { slug: slug.into(), configuration }],
        }, &mut state).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if !enabled {
            assert_eq!(saved["models"][normalize_id(slug)]["supports_search_tool"], false);
        }
        // A refreshed template must not replace the saved per-routing-ID override.
        let mut cloud: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
        cloud["catalog_revision"] = Value::from(state.sources.revision + 1);
        for model in cloud["models"].as_array_mut().unwrap() {
            model["description"] = Value::from("Refreshed template");
        }
        let cloud = cloud.to_string();
        assert!(state.activate(&cloud, parse_sources(&cloud).unwrap()));
        let restarted = CatalogState {
            sources: parse_sources(&cloud).unwrap(),
            json: cloud,
            customizations: decode_customizations(&std::fs::read(&path).unwrap()).unwrap(),
        };
        for current in [&state, &restarted] {
            let catalog = prepare_catalog_with_customizations(
                &runtime, &current.sources, &current.customizations,
            ).unwrap();
            let generated: Value = serde_json::from_str(&catalog.json).unwrap();
            assert_eq!(generated["models"][0]["supports_search_tool"], enabled);
            let snapshot = snapshot_for_state(&runtime, current).unwrap();
            assert_eq!(snapshot.models[0].configuration["supports_search_tool"], enabled);
        }
        let snapshot = snapshot_for_state(&runtime, &restarted).unwrap();
        assert_eq!(snapshot.models[0].customized, !enabled);
        let mut restored = restarted.clone();
        save_for_state(&path, &runtime, CatalogEditorRequest {
            review_model: None,
            revision: snapshot.revision,
            models: vec![CatalogEditorModelRequest {
                slug: slug.into(), configuration: snapshot.models[0].defaults.clone(),
            }],
        }, &mut restored).unwrap();
        let snapshot = snapshot_for_state(&runtime, &restored).unwrap();
        assert!(!snapshot.models[0].customized);
        assert_eq!(snapshot.models[0].defaults["supports_search_tool"], true);
        assert_eq!(snapshot.models[0].configuration["supports_search_tool"], true);
        std::fs::remove_file(path).unwrap();
    }
    assert!(validate_configuration(&serde_json::json!({"supports_search_tool":"true"})
        .as_object().unwrap()).is_err());
}

#[test]
fn editor_defaults_match_generated_tool_search_for_templates_missing_the_field() {
    let mut sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    sources.fallback.remove("supports_search_tool");
    let mut state = CatalogState {
        sources,
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let runtime = vec![runtime_model("missing-field-model")];
    let snapshot = snapshot_for_state(&runtime, &state).unwrap();
    assert_eq!(snapshot.models[0].defaults["supports_search_tool"], true);
    assert_eq!(snapshot.models[0].configuration["supports_search_tool"], true);
    assert!(!snapshot.models[0].customized);
    let mut configuration = snapshot.models[0].configuration.clone();
    configuration.insert("description".into(), Value::String("Edited".into()));
    let path = temporary_path();
    save_for_state(&path, &runtime, CatalogEditorRequest {
        review_model: None,
        revision: snapshot.revision,
        models: vec![CatalogEditorModelRequest {
            slug: "missing-field-model".into(), configuration,
        }],
    }, &mut state).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(saved["models"]["missing-field-model"].get("supports_search_tool").is_none());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn official_tool_search_defaults_remain_unchanged_in_generation_and_editor() {
    for expected in [Some(true), Some(false), None] {
        let mut state = CatalogState {
            sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
            json: MODEL_CATALOG_JSON.to_string(),
            customizations: Default::default(),
        };
        let template = &mut state.sources.templates.get_mut("gpt-6.1-sol").unwrap().value;
        if let Some(enabled) = expected {
            template.insert("supports_search_tool".into(), Value::Bool(enabled));
        } else {
            template.remove("supports_search_tool");
        }
        let runtime = vec![runtime_model("provider/gpt-6.1-sol")];
        let catalog = prepare_catalog_with_customizations(
            &runtime, &state.sources, &state.customizations,
        ).unwrap();
        let generated: Value = serde_json::from_str(&catalog.json).unwrap();
        assert_eq!(
            generated["models"][0].get("supports_search_tool"),
            expected.map(Value::Bool).as_ref()
        );
        let snapshot = snapshot_for_state(&runtime, &state).unwrap();
        assert!(snapshot.models[0].has_official_template);
        assert!(!snapshot.models[0].customized);
        assert_eq!(snapshot.models[0].defaults["supports_search_tool"], expected.unwrap_or(false));
        assert_eq!(snapshot.models[0].configuration["supports_search_tool"], expected.unwrap_or(false));
    }
}

#[test]
fn saved_tool_search_off_survives_the_new_third_party_default() {
    let runtime = parse_public_models(&serde_json::json!({"data":[{"id":"provider/custom-model"}]})).unwrap();
    let mut state = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let snapshot = snapshot_for_state(&runtime, &state).unwrap();
    assert_eq!(snapshot.models[0].defaults["supports_search_tool"], true);
    let path = temporary_path();
    std::fs::write(&path, br#"{"version":1,"models":{"provider/custom-model":{"supports_search_tool":false}}}"#).unwrap();
    state.customizations = decode_customizations(&std::fs::read(&path).unwrap()).unwrap();
    let restarted = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: decode_customizations(&std::fs::read(&path).unwrap()).unwrap(),
    };
    for current in [&state, &restarted] {
        let catalog = prepare_catalog_with_customizations(
            &runtime, &current.sources, &current.customizations,
        ).unwrap();
        let generated: Value = serde_json::from_str(&catalog.json).unwrap();
        assert_eq!(generated["models"][0]["supports_search_tool"], false, "restart");
    }
    let snapshot = snapshot_for_state(&runtime, &restarted).unwrap();
    assert!(snapshot.models[0].customized);
    assert_eq!(snapshot.models[0].defaults["supports_search_tool"], true);
    assert_eq!(snapshot.models[0].configuration["supports_search_tool"], false);
    let mut configuration = snapshot.models[0].configuration.clone();
    configuration.insert("description".into(), Value::String("Edited".into()));
    save_for_state(&path, &runtime, CatalogEditorRequest {
        review_model: None,
        revision: snapshot.revision,
        models: vec![CatalogEditorModelRequest { slug: "provider/custom-model".into(), configuration }],
    }, &mut state).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["models"]["provider/custom-model"]["supports_search_tool"], false);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn multi_agent_version_overrides_survive_regeneration_restart_and_reset() {
    let slug = "provider/custom-model";
    let runtime = parse_public_models(&serde_json::json!({"data":[{"id":slug}]})).unwrap();
    let mut state = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let snapshot = snapshot_for_state(&runtime, &state).unwrap();
    assert!(!snapshot.models[0].has_official_template);
    assert_eq!(snapshot.models[0].defaults["multi_agent_version"], Value::Null);
    assert_eq!(snapshot.models[0].configuration["multi_agent_version"], Value::Null);
    let mut configuration = snapshot.models[0].configuration.clone();
    configuration.insert("multi_agent_version".into(), Value::from("v2"));
    let path = temporary_path();
    save_for_state(&path, &runtime, CatalogEditorRequest {
        review_model: None,
        revision: snapshot.revision,
        models: vec![CatalogEditorModelRequest { slug: slug.into(), configuration }],
    }, &mut state).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["models"][slug], serde_json::json!({"multi_agent_version": "v2"}));
    let restarted = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: decode_customizations(&std::fs::read(&path).unwrap()).unwrap(),
    };
    for current in [&state, &restarted] {
        let catalog = prepare_catalog_with_customizations(
            &runtime, &current.sources, &current.customizations,
        ).unwrap();
        let generated: Value = serde_json::from_str(&catalog.json).unwrap();
        assert_eq!(generated["models"][0]["multi_agent_version"], "v2");
    }
    let snapshot = snapshot_for_state(&runtime, &restarted).unwrap();
    assert!(snapshot.models[0].customized);
    assert_eq!(snapshot.models[0].defaults["multi_agent_version"], Value::Null);
    assert_eq!(snapshot.models[0].configuration["multi_agent_version"], "v2");
    let mut restored = restarted.clone();
    save_for_state(&path, &runtime, CatalogEditorRequest {
        review_model: None,
        revision: snapshot.revision,
        models: vec![CatalogEditorModelRequest {
            slug: slug.into(), configuration: snapshot.models[0].defaults.clone(),
        }],
    }, &mut restored).unwrap();
    let catalog = prepare_catalog_with_customizations(
        &runtime, &restored.sources, &restored.customizations,
    ).unwrap();
    let generated: Value = serde_json::from_str(&catalog.json).unwrap();
    assert_eq!(generated["models"][0].get("multi_agent_version"), Some(&Value::Null));
    assert!(!snapshot_for_state(&runtime, &restored).unwrap().models[0].customized);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn multi_agent_version_accepts_disabled_or_numbered_versions_and_keeps_official_defaults() {
    for value in ["disabled", "v1", "v2", "v3", "v9", "v999"].map(Value::from).into_iter().chain([Value::Null]) {
        let model = serde_json::json!({"multi_agent_version": value});
        assert!(validate_configuration(model.as_object().unwrap()).is_ok(), "{value}");
    }
    for value in ["", "V2", "v", "v2x", "v1000", "v\u{0663}", "enabled"].map(Value::from)
        .into_iter()
        .chain([Value::from(2), Value::Bool(true)])
    {
        let model = serde_json::json!({"multi_agent_version": value});
        assert!(validate_configuration(model.as_object().unwrap()).is_err(), "{value}");
    }
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    for (slug, template) in &sources.templates {
        let version = template.value.get("multi_agent_version").cloned().unwrap_or(Value::Null);
        let model = serde_json::json!({"multi_agent_version": version});
        assert!(validate_configuration(model.as_object().unwrap()).is_ok(), "{slug}");
    }
    let state = CatalogState {
        sources,
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let runtime = vec![runtime_model("provider/gpt-6.1-sol")];
    let snapshot = snapshot_for_state(&runtime, &state).unwrap();
    assert!(snapshot.models[0].has_official_template);
    assert_eq!(snapshot.models[0].defaults["multi_agent_version"], "v2");
    assert_eq!(snapshot.models[0].configuration["multi_agent_version"], "v2");
}

#[test]
fn inherited_template_versions_do_not_block_editing_other_models() {
    let official = "provider/gpt-6.1-sol";
    let custom = "provider/custom-model";
    for version in ["v3", "v9"] {
        let mut sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
        sources.templates.get_mut("gpt-6.1-sol").unwrap().value
            .insert("multi_agent_version".into(), Value::from(version));
        let path = temporary_path();
        std::fs::write(&path, br#"{"version":1,"models":{"provider/gpt-6.1-sol":{"visibility":"hide"}}}"#).unwrap();
        let mut state = CatalogState {
            sources,
            json: MODEL_CATALOG_JSON.to_string(),
            customizations: decode_customizations(&std::fs::read(&path).unwrap()).unwrap(),
        };
        let runtime = parse_public_models(&serde_json::json!({"data":[{"id":official},{"id":custom}]})).unwrap();
        let snapshot = snapshot_for_state(&runtime, &state).unwrap();
        let row = |slug: &str| snapshot.models.iter().find(|model| model.slug == slug).unwrap();
        assert_eq!(row(official).defaults["multi_agent_version"], version);
        assert_eq!(row(official).configuration["multi_agent_version"], version);
        assert_eq!(row(official).configuration["visibility"], "hide");
        let models = snapshot.models.iter().map(|model| {
            let mut configuration = model.configuration.clone();
            if model.slug == custom {
                configuration.insert("description".into(), Value::from("Edited"));
            }
            CatalogEditorModelRequest { slug: model.slug.clone(), configuration }
        }).collect();
        save_for_state(&path, &runtime, CatalogEditorRequest {
            review_model: None,
            revision: snapshot.revision.clone(),
            models,
        }, &mut state).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["models"][official], serde_json::json!({"visibility": "hide"}), "{version}");
        assert_eq!(saved["models"][custom]["description"], "Edited");
        let customizations = decode_customizations(&std::fs::read(&path).unwrap()).unwrap();
        let catalog = prepare_catalog_with_customizations(&runtime, &state.sources, &customizations).unwrap();
        let generated: Value = serde_json::from_str(&catalog.json).unwrap();
        let entry = |slug: &str| generated["models"].as_array().unwrap().iter()
            .find(|model| model["slug"] == slug).unwrap().clone();
        assert_eq!(entry(official)["multi_agent_version"], version);
        assert_eq!(entry(official)["visibility"], "hide");
        assert_eq!(entry(custom)["description"], "Edited");
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn resetting_a_version_override_restores_an_absent_or_null_template_field() {
    let slug = "provider/gpt-6.1-sol";
    for template_value in [None, Some(Value::Null)] {
        let mut sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
        let template = &mut sources.templates.get_mut("gpt-6.1-sol").unwrap().value;
        template.remove("multi_agent_version");
        if let Some(value) = &template_value {
            template.insert("multi_agent_version".into(), value.clone());
        }
        let mut state = CatalogState {
            sources,
            json: MODEL_CATALOG_JSON.to_string(),
            customizations: Default::default(),
        };
        let runtime = vec![runtime_model(slug)];
        let path = temporary_path();
        for step in ["override", "reset"] {
            let snapshot = snapshot_for_state(&runtime, &state).unwrap();
            let configuration = if step == "override" {
                let mut configuration = snapshot.models[0].configuration.clone();
                configuration.insert("multi_agent_version".into(), Value::from("v2"));
                configuration
            } else {
                snapshot.models[0].defaults.clone()
            };
            save_for_state(&path, &runtime, CatalogEditorRequest {
                review_model: None,
                revision: snapshot.revision,
                models: vec![CatalogEditorModelRequest { slug: slug.into(), configuration }],
            }, &mut state).unwrap();
            let catalog = prepare_catalog_with_customizations(
                &runtime, &state.sources, &state.customizations,
            ).unwrap();
            let generated: Value = serde_json::from_str(&catalog.json).unwrap();
            let expected = if step == "override" { Some(Value::from("v2")) } else { template_value.clone() };
            assert_eq!(generated["models"][0].get("multi_agent_version"), expected.as_ref(), "{step}");
        }
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn cloud_catalog_refresh_and_restart_preserve_user_overrides() {
    let mut state = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let runtime = parse_public_models(&serde_json::json!({"data": [
        {"id": "gpt-6.1-sol"}
    ]})).unwrap();
    let snapshot = snapshot_for_state(&runtime, &state).unwrap();
    let mut configuration = snapshot.models[0].configuration.clone();
    configuration.insert("context_window".into(), serde_json::json!(128_000));
    configuration.insert("auto_compact_token_limit".into(), serde_json::json!(100_000));
    configuration.insert("default_reasoning_level".into(), serde_json::json!("high"));
    configuration.insert("base_instructions".into(), serde_json::json!("User instructions"));
    let path = temporary_path();
    save_for_state(&path, &runtime, CatalogEditorRequest {
            review_model: None,
            revision: snapshot.revision,
        models: vec![CatalogEditorModelRequest {
            slug: "gpt-6.1-sol".into(), configuration,
        }],
    }, &mut state).unwrap();

    let mut cloud: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
    cloud["catalog_revision"] = serde_json::json!(state.sources.revision + 1);
    let model = cloud["models"].as_array_mut().unwrap().iter_mut()
        .find(|model| model["slug"] == "gpt-6.1-sol").unwrap();
    model["context_window"] = serde_json::json!(600_000);
    model["description"] = serde_json::json!("Updated cloud description");
    let cloud = serde_json::to_string(&cloud).unwrap();
    assert!(state.activate(&cloud, parse_sources(&cloud).unwrap()));
    let restarted = CatalogState {
        sources: parse_sources(&cloud).unwrap(),
        json: cloud,
        customizations: decode_customizations(&std::fs::read(&path).unwrap()).unwrap(),
    };
    for current in [&state, &restarted] {
        let snapshot = snapshot_for_state(&runtime, current).unwrap();
        assert_eq!(snapshot.models[0].defaults["context_window"], 600_000);
        assert_eq!(snapshot.models[0].configuration["context_window"], 128_000);
        let catalog = prepare_catalog_with_customizations(
            &runtime, &current.sources, &current.customizations,
        ).unwrap();
        let generated: Value = serde_json::from_str(&catalog.json).unwrap();
        let model = &generated["models"][0];
        assert_eq!(model["context_window"], 128_000);
        assert_eq!(model["auto_compact_token_limit"], 100_000);
        assert_eq!(model["default_reasoning_level"], "high");
        assert_eq!(model["base_instructions"], "User instructions");
        assert_eq!(model["description"], "Updated cloud description");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn saving_visible_models_preserves_unavailable_models_and_allows_visible_reset() {
    let mut state = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let hidden = serde_json::json!({
        "base_instructions": "Saved prompt for temporarily unavailable A",
        "context_window": 131_072,
        "max_context_window": 262_144,
    }).as_object().unwrap().clone();
    state.customizations.models.insert("model-a".to_string(), hidden.clone());
    let runtime = vec![runtime_model("model-b")];
    let snapshot = snapshot_for_state(&runtime, &state).unwrap();
    let mut configuration = snapshot.models[0].configuration.clone();
    configuration.insert("display_name".to_string(), Value::String("Edited B".to_string()));
    let path = temporary_path();
    let saved = save_for_state(&path, &runtime, CatalogEditorRequest {
            review_model: None,
            revision: snapshot.revision,
        models: vec![CatalogEditorModelRequest { slug: "model-b".to_string(), configuration }],
    }, &mut state).unwrap();
    let persisted = decode_customizations(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(persisted.models.get("model-a"), Some(&hidden));
    assert_eq!(persisted.models["model-b"]["display_name"], "Edited B");

    save_for_state(&path, &runtime, CatalogEditorRequest {
            review_model: None,
            revision: saved.revision,
        models: vec![CatalogEditorModelRequest {
            slug: "model-b".to_string(), configuration: saved.models[0].defaults.clone(),
        }],
    }, &mut state).unwrap();
    assert!(!state.customizations.models.contains_key("model-b"));
    assert_eq!(state.customizations.models.get("model-a"), Some(&hidden));

    let empty = snapshot_for_state(&[], &state).unwrap();
    save_for_state(&path, &[], CatalogEditorRequest {
            review_model: None,
            revision: empty.revision, models: vec![],
    }, &mut state).unwrap();
    assert_eq!(decode_customizations(&std::fs::read(&path).unwrap()).unwrap().models.get("model-a"), Some(&hidden));
    let restored = snapshot_for_state(&[runtime_model("model-a")], &state).unwrap();
    assert_eq!(restored.models[0].configuration["base_instructions"], hidden["base_instructions"]);
    assert_eq!(restored.models[0].configuration["context_window"], 131_072);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn customizations_persist_apply_and_restore_to_the_current_template() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let mut state = CatalogState {
        sources,
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let runtime_models = vec![runtime_model("third-party-model")];
    let snapshot = snapshot_for_state(&runtime_models, &state).unwrap();
    let mut configuration = snapshot.models[0].configuration.clone();
    assert_eq!(configuration["supports_parallel_tool_calls"], true);
    let prompt = "请用中文回答。\nPreserve whitespace and newlines.\n";
    configuration.insert("base_instructions".to_string(), serde_json::json!(prompt));
    configuration.insert("supports_parallel_tool_calls".to_string(), Value::Bool(false));
    configuration.insert("context_window".to_string(), serde_json::json!(131_072));
    configuration.insert("max_context_window".to_string(), serde_json::json!(262_144));
    let path = temporary_path();

    let saved = save_for_state(
        &path,
        &runtime_models,
        CatalogEditorRequest {
            review_model: None,
            revision: snapshot.revision,
            models: vec![CatalogEditorModelRequest {
                slug: "third-party-model".to_string(),
                configuration,
            }],
        },
        &mut state,
    )
    .unwrap();

    assert!(saved.models[0].customized);
    assert_eq!(saved.models[0].configuration["context_window"], 131_072);
    assert_eq!(saved.models[0].configuration["max_context_window"], 262_144);
    let generated = prepare_catalog_with_customizations(
        &runtime_models,
        &state.sources,
        &state.customizations,
    )
    .unwrap();
    let generated: Value = serde_json::from_str(&generated.json).unwrap();
    assert_eq!(generated["models"][0]["context_window"], 131_072);
    assert_eq!(generated["models"][0]["base_instructions"], prompt);
    assert_eq!(generated["models"][0]["model_messages"]["instructions_template"], prompt);
    assert_eq!(generated["models"][0]["supports_parallel_tool_calls"], false);
    assert_eq!(generated["models"][0]["max_context_window"], 262_144);

    let loaded = decode_customizations(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(loaded, state.customizations);

    let restored = save_for_state(
        &path,
        &runtime_models,
        CatalogEditorRequest {
            review_model: None,
            revision: saved.revision,
            models: vec![CatalogEditorModelRequest {
                slug: "third-party-model".to_string(),
                configuration: saved.models[0].defaults.clone(),
            }],
        },
        &mut state,
    )
    .unwrap();
    assert!(!restored.models[0].customized);
    assert_eq!(restored.models[0].configuration["supports_parallel_tool_calls"], true);
    assert_eq!(restored.models[0].configuration["base_instructions"], restored.models[0].defaults["base_instructions"]);
    assert!(state.customizations.models.is_empty());
    let persisted: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(persisted["models"], serde_json::json!({}));

    let _ = std::fs::remove_file(path);
}

#[test]
fn editor_context_defaults_follow_api_updates_and_preserve_explicit_overrides() {
    let mut state = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let mut runtime = runtime_model("gpt-6-astra");
    runtime.context_window = Some(128_000);
    runtime.max_context_window = Some(256_000);
    let snapshot = snapshot_for_state(&[runtime.clone()], &state).unwrap();
    assert_eq!(snapshot.models[0].configuration["context_window"], 128_000);
    assert_eq!(snapshot.models[0].defaults["max_context_window"], 256_000);
    assert_eq!(
        snapshot.models[0].defaults["effective_context_window_percent"],
        95
    );
    let mut configuration = snapshot.models[0].configuration.clone();
    configuration.insert("context_window".to_string(), serde_json::json!(192_000));
    state.customizations = customizations_from_request(
        &snapshot,
        CatalogEditorRequest {
            review_model: None,
            revision: snapshot.revision.clone(),
            models: vec![CatalogEditorModelRequest {
                slug: runtime.slug.clone(),
                configuration,
            }],
        },
    )
    .unwrap();

    runtime.context_window = Some(512_000);
    runtime.max_context_window = Some(1_000_000);
    let updated = snapshot_for_state(&[runtime.clone()], &state).unwrap();
    assert_ne!(updated.revision, snapshot.revision);
    assert_eq!(updated.models[0].defaults["context_window"], 512_000);
    assert_eq!(updated.models[0].defaults["max_context_window"], 1_000_000);
    assert_eq!(updated.models[0].configuration["context_window"], 192_000);
    assert_eq!(
        updated.models[0].configuration["max_context_window"],
        256_000
    );

    state.customizations = customizations_from_request(
        &updated,
        CatalogEditorRequest {
            review_model: None,
            revision: updated.revision.clone(),
            models: vec![CatalogEditorModelRequest {
                slug: runtime.slug.clone(),
                configuration: updated.models[0].defaults.clone(),
            }],
        },
    )
    .unwrap();
    assert!(state.customizations.models.is_empty());
    let generated =
        prepare_catalog_with_customizations(&[runtime], &state.sources, &state.customizations)
            .unwrap();
    let model: Value = serde_json::from_str(&generated.json).unwrap();
    assert_eq!(model["models"][0]["context_window"], 512_000);
    assert_eq!(model["models"][0]["max_context_window"], 1_000_000);
}

#[test]
fn stale_editor_revision_is_rejected_without_changing_state() {
    let sources = parse_sources(MODEL_CATALOG_JSON).unwrap();
    let mut state = CatalogState {
        sources,
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let runtime_models = vec![runtime_model("third-party-model")];
    let snapshot = snapshot_for_state(&runtime_models, &state).unwrap();
    let path = temporary_path();
    let error = save_for_state(
        &path,
        &runtime_models,
        CatalogEditorRequest {
            review_model: None,
            revision: "stale".to_string(),
            models: vec![CatalogEditorModelRequest {
                slug: "third-party-model".to_string(),
                configuration: snapshot.models[0].configuration.clone(),
            }],
        },
        &mut state,
    )
    .unwrap_err();

    assert_eq!(error, "CODEX_MODEL_CATALOG_CHANGED");
    assert!(state.customizations.models.is_empty());
    assert!(!path.exists());
}

#[test]
fn model_order_roundtrips_and_reorders_the_public_catalog() {
    let mut state = CatalogState {
        sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
        json: MODEL_CATALOG_JSON.to_string(),
        customizations: Default::default(),
    };
    let runtime = vec![
        runtime_model("alpha"),
        runtime_model("beta"),
        runtime_model("gamma"),
    ];
    let path = temporary_path();
    let snapshot = snapshot_for_state(&runtime, &state).unwrap();
    let default_order = snapshot.default_order.clone();
    assert_eq!(default_order.len(), 3);
    let mut requests: Vec<CatalogEditorModelRequest> = snapshot
        .models
        .iter()
        .map(|model| CatalogEditorModelRequest {
            slug: model.slug.clone(),
            configuration: model.configuration.clone(),
        })
        .collect();
    requests.reverse();
    let expected: Vec<String> = default_order.iter().rev().cloned().collect();
    let saved = save_for_state(&path, &runtime, CatalogEditorRequest {
        revision: snapshot.revision,
        review_model: None,
        models: requests,
    }, &mut state).unwrap();
    assert_eq!(saved.models.iter().map(|model| model.slug.clone()).collect::<Vec<_>>(), expected);
    assert_eq!(saved.default_order, default_order);
    let decoded = decode_customizations(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(decoded.model_order, expected);
    let catalog = prepare_catalog_with_customizations(&runtime, &state.sources, &state.customizations).unwrap();
    let catalog: Value = serde_json::from_str(&catalog.json).unwrap();
    let slugs: Vec<String> = catalog["models"].as_array().unwrap().iter()
        .map(|model| model["slug"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(slugs, expected);
    let mut restore: Vec<CatalogEditorModelRequest> = saved.models.iter()
        .map(|model| CatalogEditorModelRequest {
            slug: model.slug.clone(),
            configuration: model.configuration.clone(),
        })
        .collect();
    restore.reverse();
    save_for_state(&path, &runtime, CatalogEditorRequest {
        revision: saved.revision,
        review_model: None,
        models: restore,
    }, &mut state).unwrap();
    assert!(decode_customizations(&std::fs::read(&path).unwrap()).unwrap().model_order.is_empty());
    let _ = std::fs::remove_file(path);
}
