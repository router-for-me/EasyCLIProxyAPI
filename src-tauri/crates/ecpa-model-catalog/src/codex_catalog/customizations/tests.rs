use super::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};

struct EditorFixture {
    state: CatalogState,
    path: std::path::PathBuf,
}

impl EditorFixture {
    fn new() -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "cpa-codex-model-customizations-{}-{}.json",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        Self {
            state: CatalogState {
                sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
                json: MODEL_CATALOG_JSON.to_string(),
                customizations: Default::default(),
            },
            path,
        }
    }

    fn snapshot(&self, runtime: &[CodexRuntimeModel]) -> CatalogEditorSnapshot {
        snapshot_for_state(runtime, &self.state).unwrap()
    }

    fn save_single(&mut self, runtime: &[CodexRuntimeModel], rev: String, slug: &str, cfg: Map<String, Value>) -> Result<CatalogEditorSnapshot, String> {
        save_for_state(&self.path, runtime, CatalogEditorRequest {
            review_model: None, revision: rev,
            models: vec![CatalogEditorModelRequest { slug: slug.into(), configuration: cfg }],
        }, &mut self.state)
    }

    fn generated(&self, runtime: &[CodexRuntimeModel]) -> Value {
        let cat = prepare_catalog_with_customizations(runtime, &self.state.sources, &self.state.customizations).unwrap();
        serde_json::from_str(&cat.json).unwrap()
    }

    fn read_json(&self) -> Value { serde_json::from_slice(&std::fs::read(&self.path).unwrap()).unwrap() }
    fn decode(&self) -> ModelCustomizations { decode_customizations(&std::fs::read(&self.path).unwrap()).unwrap() }
    fn restarted(&self, catalog_json: &str) -> CatalogState {
        CatalogState { sources: parse_sources(catalog_json).unwrap(), json: catalog_json.into(), customizations: self.decode() }
    }
}

impl Drop for EditorFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.path);
    }
}

fn runtime_model(slug: &str) -> CodexRuntimeModel {
    CodexRuntimeModel {
        slug: slug.into(), display_name: None, description: None, context_window: None, max_context_window: None,
        context_source: "template", input_modalities: None, default_reasoning_level: None, reasoning_levels: None,
        speed_tiers: None, hidden: false,
    }
}

fn req_from(snapshot: &CatalogEditorSnapshot, review_model: Option<ReviewModelSelection>) -> CatalogEditorRequest {
    CatalogEditorRequest {
        revision: snapshot.revision.clone(), review_model,
        models: snapshot.models.iter().map(|m| CatalogEditorModelRequest { slug: m.slug.clone(), configuration: m.configuration.clone() }).collect(),
    }
}

#[test]
fn editing_reasoning_levels_preserves_persistent_metadata() {
    let mut fx = EditorFixture::new();
    let slug = "gpt-6.3-astra";
    let runtime = [runtime_model(slug)];
    let initial = fx.snapshot(&runtime);
    let original = fx.generated(&runtime);
    let mut config = initial.models[0].configuration.clone();
    config.get_mut("supported_reasoning_levels").unwrap().as_array_mut().unwrap()
        .retain(|level| level["effort"] != "medium");

    fx.save_single(&runtime, initial.revision, slug, config).unwrap();
    fx.state = fx.restarted(MODEL_CATALOG_JSON);
    let generated = fx.generated(&runtime);
    let model = &generated["models"][0];
    let levels = model["supported_reasoning_levels"].as_array().unwrap();
    assert!(levels.iter().any(|level| level["effort"] == "persistent"));
    assert!(!levels.iter().any(|level| level["effort"] == "medium"));
    assert_eq!(model["input_modalities"], json!(["text", "image", "audio"]));
    assert_eq!(model["model_messages"], original["models"][0]["model_messages"]);
}

#[test]
fn approval_model_persists_inherits_validates_and_resets() {
    for id in ["", " padded", "line\nbreak"] { assert!(validate_review_model(Some(id)).is_err()); }
    let mut fx = EditorFixture::new();
    let runtime = vec![runtime_model("primary")];
    let initial = fx.snapshot(&runtime);

    let saved = save_for_state(&fx.path, &runtime, req_from(&initial, Some(ReviewModelSelection { model: Some("review-alias".into()) })), &mut fx.state).unwrap();
    assert_eq!(saved.default_auto_review_model.as_deref(), Some("review-alias"));
    assert_eq!(fx.decode(), fx.state.customizations);

    let saved = save_for_state(&fx.path, &runtime, req_from(&saved, None), &mut fx.state).unwrap();
    assert_eq!(saved.default_auto_review_model.as_deref(), Some("review-alias"));
    assert_eq!(fx.generated(&[runtime_model("new-model")])["models"][0]["auto_review_model_override"], "review-alias");
    assert!(save_for_state(&fx.path, &runtime, req_from(&initial, Some(ReviewModelSelection { model: None })), &mut fx.state).is_err());

    let saved = save_for_state(&fx.path, &runtime, req_from(&saved, Some(ReviewModelSelection { model: None })), &mut fx.state).unwrap();
    assert_eq!(saved.default_auto_review_model, None);
    let mut tpl = json!({"slug": "primary", "auto_review_model_override": "template-review"}).as_object().unwrap().clone();
    apply_customizations(&mut tpl, &fx.state.customizations).unwrap();
    assert!(!tpl.contains_key("auto_review_model_override"));
    assert_eq!(decode_customizations(br#"{"version":1,"models":{}}"#).unwrap(), ModelCustomizations::default());

    let mut dir_fx = EditorFixture::new();
    let empty = dir_fx.snapshot(&[]);
    std::fs::create_dir(&dir_fx.path).unwrap();
    assert!(save_for_state(&dir_fx.path, &[], CatalogEditorRequest {
        revision: empty.revision, models: vec![], review_model: Some(ReviewModelSelection { model: Some("review".into()) }),
    }, &mut dir_fx.state).is_err());
    assert_eq!(dir_fx.state.customizations, ModelCustomizations::default());
}

#[test]
fn tool_search_overrides_defaults_and_persistence() {
    for (slug, enabled, official) in [("Fy/gpt-6.1-sol", false, true), ("provider/custom-model", false, false), ("provider/opt-in-model", true, false)] {
        let mut fx = EditorFixture::new();
        let runtime = parse_public_models(&json!({"data":[{"id":slug}]})).unwrap();
        let snap = fx.snapshot(&runtime);
        assert_eq!((snap.models[0].has_official_template, &snap.models[0].defaults["supports_search_tool"], &snap.models[0].configuration["supports_search_tool"]), (official, &json!(true), &json!(true)));
        let mut cfg = snap.models[0].configuration.clone();
        cfg.insert("supports_search_tool".into(), Value::Bool(enabled));
        fx.save_single(&runtime, snap.revision, slug, cfg).unwrap();
        if !enabled { assert_eq!(fx.read_json()["models"][normalize_id(slug)]["supports_search_tool"], false); }

        let mut cloud: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
        cloud["catalog_revision"] = Value::from(fx.state.sources.revision + 1);
        for m in cloud["models"].as_array_mut().unwrap() { m["description"] = Value::from("Refreshed template"); }
        let cloud = cloud.to_string();
        assert!(fx.state.activate(&cloud, parse_sources(&cloud).unwrap()));
        let restarted = fx.restarted(&cloud);
        for cur in [&fx.state, &restarted] {
            let gen: Value = serde_json::from_str(&prepare_catalog_with_customizations(&runtime, &cur.sources, &cur.customizations).unwrap().json).unwrap();
            assert_eq!(gen["models"][0]["supports_search_tool"], enabled);
            assert_eq!(snapshot_for_state(&runtime, cur).unwrap().models[0].configuration["supports_search_tool"], enabled);
        }
        let snap = snapshot_for_state(&runtime, &restarted).unwrap();
        assert_eq!(snap.models[0].customized, !enabled);
        let mut restored = restarted;
        save_for_state(&fx.path, &runtime, CatalogEditorRequest {
            review_model: None, revision: snap.revision,
            models: vec![CatalogEditorModelRequest { slug: slug.into(), configuration: snap.models[0].defaults.clone() }],
        }, &mut restored).unwrap();
        let snap = snapshot_for_state(&runtime, &restored).unwrap();
        assert!(!snap.models[0].customized && snap.models[0].configuration["supports_search_tool"] == true);
    }
    assert!(validate_configuration(json!({"supports_search_tool":"true"}).as_object().unwrap()).is_err());

    // Missing fallback field still defaults to true without recording spurious override
    let mut fx = EditorFixture::new();
    fx.state.sources.fallback.remove("supports_search_tool");
    let rt = vec![runtime_model("missing-field-model")];
    let snap = fx.snapshot(&rt);
    assert!(!snap.models[0].customized && snap.models[0].defaults["supports_search_tool"] == true);
    let mut cfg = snap.models[0].configuration.clone();
    cfg.insert("description".into(), Value::from("Edited"));
    fx.save_single(&rt, snap.revision, "missing-field-model", cfg).unwrap();
    assert!(fx.read_json()["models"]["missing-field-model"].get("supports_search_tool").is_none());

    // Official template values remain untouched
    for expected in [Some(true), Some(false), None] {
        let mut fx = EditorFixture::new();
        let tpl = &mut fx.state.sources.templates.get_mut("gpt-6.1-sol").unwrap().value;
        match expected { Some(b) => { tpl.insert("supports_search_tool".into(), Value::Bool(b)); } None => { tpl.remove("supports_search_tool"); } }
        let rt = vec![runtime_model("provider/gpt-6.1-sol")];
        assert_eq!(fx.generated(&rt)["models"][0].get("supports_search_tool"), expected.map(Value::Bool).as_ref());
        let snap = fx.snapshot(&rt);
        assert!(snap.models[0].has_official_template && !snap.models[0].customized);
        assert_eq!(snap.models[0].defaults["supports_search_tool"], expected.unwrap_or(false));
    }

    // Saved explicit false survives third-party true default
    let mut fx = EditorFixture::new();
    let rt = parse_public_models(&json!({"data":[{"id":"provider/custom-model"}]})).unwrap();
    std::fs::write(&fx.path, br#"{"version":1,"models":{"provider/custom-model":{"supports_search_tool":false}}}"#).unwrap();
    fx.state.customizations = fx.decode();
    let restarted = fx.restarted(MODEL_CATALOG_JSON);
    for cur in [&fx.state, &restarted] {
        let gen: Value = serde_json::from_str(&prepare_catalog_with_customizations(&rt, &cur.sources, &cur.customizations).unwrap().json).unwrap();
        assert_eq!(gen["models"][0]["supports_search_tool"], false);
    }
    let snap = snapshot_for_state(&rt, &restarted).unwrap();
    assert!(snap.models[0].customized && snap.models[0].defaults["supports_search_tool"] == true && snap.models[0].configuration["supports_search_tool"] == false);
    let mut cfg = snap.models[0].configuration.clone();
    cfg.insert("description".into(), Value::from("Edited"));
    fx.save_single(&rt, snap.revision, "provider/custom-model", cfg).unwrap();
    assert_eq!(fx.read_json()["models"]["provider/custom-model"]["supports_search_tool"], false);
}

#[test]
fn multi_agent_version_validation_inheritance_override_and_reset() {
    for v in ["disabled", "v1", "v2", "v3", "v9", "v999"].map(Value::from).into_iter().chain([Value::Null]) {
        assert!(validate_configuration(json!({"multi_agent_version": v}).as_object().unwrap()).is_ok(), "{v}");
    }
    for v in ["", "V2", "v", "v2x", "v1000", "v\u{0663}", "enabled"].map(Value::from).into_iter().chain([Value::from(2), Value::Bool(true)]) {
        assert!(validate_configuration(json!({"multi_agent_version": v}).as_object().unwrap()).is_err(), "{v}");
    }
    let fx0 = EditorFixture::new();
    for (slug, tpl) in &fx0.state.sources.templates {
        let ver = tpl.value.get("multi_agent_version").cloned().unwrap_or(Value::Null);
        assert!(validate_configuration(json!({"multi_agent_version": ver}).as_object().unwrap()).is_ok(), "{slug}");
    }
    assert_eq!(fx0.snapshot(&[runtime_model("provider/gpt-6.1-sol")]).models[0].defaults["multi_agent_version"], "v2");

    // Override, restart, reset on custom model
    let mut fx = EditorFixture::new();
    let slug = "provider/custom-model";
    let rt = parse_public_models(&json!({"data":[{"id":slug}]})).unwrap();
    let snap = fx.snapshot(&rt);
    assert!(!snap.models[0].has_official_template && snap.models[0].defaults["multi_agent_version"].is_null());
    let mut cfg = snap.models[0].configuration.clone();
    cfg.insert("multi_agent_version".into(), Value::from("v2"));
    fx.save_single(&rt, snap.revision, slug, cfg).unwrap();
    assert_eq!(fx.read_json()["models"][slug], json!({"multi_agent_version": "v2"}));
    let mut restarted = fx.restarted(MODEL_CATALOG_JSON);
    assert_eq!(fx.generated(&rt)["models"][0]["multi_agent_version"], "v2");
    let snap = snapshot_for_state(&rt, &restarted).unwrap();
    assert!(snap.models[0].customized && snap.models[0].configuration["multi_agent_version"] == "v2");
    save_for_state(&fx.path, &rt, CatalogEditorRequest {
        review_model: None, revision: snap.revision,
        models: vec![CatalogEditorModelRequest { slug: slug.into(), configuration: snap.models[0].defaults.clone() }],
    }, &mut restarted).unwrap();
    let gen: Value = serde_json::from_str(&prepare_catalog_with_customizations(&rt, &restarted.sources, &restarted.customizations).unwrap().json).unwrap();
    assert_eq!(gen["models"][0].get("multi_agent_version"), Some(&Value::Null));
    assert!(!snapshot_for_state(&rt, &restarted).unwrap().models[0].customized);

    // Inherited template versions don't block editing other models
    let (official, custom) = ("provider/gpt-6.1-sol", "provider/custom-model");
    for version in ["v3", "v9"] {
        let mut fx = EditorFixture::new();
        fx.state.sources.templates.get_mut("gpt-6.1-sol").unwrap().value.insert("multi_agent_version".into(), Value::from(version));
        std::fs::write(&fx.path, br#"{"version":1,"models":{"provider/gpt-6.1-sol":{"visibility":"hide"}}}"#).unwrap();
        fx.state.customizations = fx.decode();
        let rt = parse_public_models(&json!({"data":[{"id":official},{"id":custom}]})).unwrap();
        let snap = fx.snapshot(&rt);
        let row = snap.models.iter().find(|m| m.slug == official).unwrap();
        assert_eq!((&row.defaults["multi_agent_version"], &row.configuration["visibility"]), (&json!(version), &json!("hide")));
        let models = snap.models.iter().map(|m| {
            let mut c = m.configuration.clone();
            if m.slug == custom { c.insert("description".into(), Value::from("Edited")); }
            CatalogEditorModelRequest { slug: m.slug.clone(), configuration: c }
        }).collect();
        save_for_state(&fx.path, &rt, CatalogEditorRequest { review_model: None, revision: snap.revision, models }, &mut fx.state).unwrap();
        assert_eq!(fx.read_json()["models"][official], json!({"visibility": "hide"}));
        assert_eq!(fx.read_json()["models"][custom]["description"], "Edited");
        let gen = fx.generated(&rt);
        let entry = |s: &str| gen["models"].as_array().unwrap().iter().find(|m| m["slug"] == s).unwrap();
        assert_eq!((&entry(official)["multi_agent_version"], &entry(official)["visibility"], &entry(custom)["description"]), (&json!(version), &json!("hide"), &json!("Edited")));
    }

    // Resetting restores absent or null template field
    for tpl_val in [None, Some(Value::Null)] {
        let mut fx = EditorFixture::new();
        let tpl = &mut fx.state.sources.templates.get_mut("gpt-6.1-sol").unwrap().value;
        tpl.remove("multi_agent_version");
        if let Some(v) = &tpl_val { tpl.insert("multi_agent_version".into(), v.clone()); }
        let rt = vec![runtime_model(official)];
        for step in ["override", "reset"] {
            let snap = fx.snapshot(&rt);
            let cfg = if step == "override" {
                let mut c = snap.models[0].configuration.clone();
                c.insert("multi_agent_version".into(), Value::from("v2"));
                c
            } else { snap.models[0].defaults.clone() };
            fx.save_single(&rt, snap.revision, official, cfg).unwrap();
            let exp = if step == "override" { Some(Value::from("v2")) } else { tpl_val.clone() };
            assert_eq!(fx.generated(&rt)["models"][0].get("multi_agent_version"), exp.as_ref(), "{step}");
        }
    }
}

#[test]
fn cloud_refresh_unavailable_models_stale_revision_context_and_ordering() {
    // Cloud catalog refresh preserves user overrides
    let mut fx = EditorFixture::new();
    let rt = parse_public_models(&json!({"data": [{"id": "gpt-6.1-sol"}]})).unwrap();
    let snap = fx.snapshot(&rt);
    let mut cfg = snap.models[0].configuration.clone();
    for (k, v) in [("context_window", json!(128_000)), ("auto_compact_token_limit", json!(100_000)), ("default_reasoning_level", json!("high")), ("base_instructions", json!("User instructions"))] {
        cfg.insert(k.into(), v);
    }
    fx.save_single(&rt, snap.revision, "gpt-6.1-sol", cfg).unwrap();
    let mut cloud: Value = serde_json::from_str(MODEL_CATALOG_JSON).unwrap();
    cloud["catalog_revision"] = json!(fx.state.sources.revision + 1);
    let target = cloud["models"].as_array_mut().unwrap().iter_mut().find(|m| m["slug"] == "gpt-6.1-sol").unwrap();
    target["context_window"] = json!(600_000);
    target["description"] = json!("Updated cloud description");
    let cloud = cloud.to_string();
    assert!(fx.state.activate(&cloud, parse_sources(&cloud).unwrap()));
    let restarted = fx.restarted(&cloud);
    for cur in [&fx.state, &restarted] {
        let s = snapshot_for_state(&rt, cur).unwrap();
        assert_eq!((&s.models[0].defaults["context_window"], &s.models[0].configuration["context_window"]), (&json!(600_000), &json!(128_000)));
        let gen: Value = serde_json::from_str(&prepare_catalog_with_customizations(&rt, &cur.sources, &cur.customizations).unwrap().json).unwrap();
        let m = &gen["models"][0];
        assert_eq!((&m["context_window"], &m["auto_compact_token_limit"], &m["default_reasoning_level"], &m["base_instructions"], &m["description"]), (&json!(128_000), &json!(100_000), &json!("high"), &json!("User instructions"), &json!("Updated cloud description")));
    }

    // Saving visible models preserves unavailable models + full persist/restore cycle + stale revision
    let mut fx = EditorFixture::new();
    let hidden = json!({"base_instructions": "Saved prompt for A", "context_window": 131_072, "max_context_window": 262_144}).as_object().unwrap().clone();
    fx.state.customizations.models.insert("model-a".into(), hidden.clone());
    let rt_b = vec![runtime_model("model-b")];
    let snap = fx.snapshot(&rt_b);
    assert_eq!(fx.save_single(&rt_b, "stale".into(), "model-b", snap.models[0].configuration.clone()).unwrap_err(), "CODEX_MODEL_CATALOG_CHANGED");
    assert!(!fx.path.exists());

    let prompt = "请用中文回答。\nPreserve whitespace and newlines.\n";
    let mut cfg = snap.models[0].configuration.clone();
    assert_eq!(cfg["supports_parallel_tool_calls"], true);
    for (k, v) in [("display_name", json!("Edited B")), ("base_instructions", json!(prompt)), ("supports_parallel_tool_calls", Value::Bool(false)), ("context_window", json!(131_072)), ("max_context_window", json!(262_144))] {
        cfg.insert(k.into(), v);
    }
    let saved = fx.save_single(&rt_b, snap.revision, "model-b", cfg).unwrap();
    assert!(saved.models[0].customized);
    assert_eq!(fx.decode().models.get("model-a"), Some(&hidden));
    let gen = fx.generated(&rt_b);
    assert_eq!((&gen["models"][0]["base_instructions"], &gen["models"][0]["model_messages"]["instructions_template"], &gen["models"][0]["supports_parallel_tool_calls"]), (&json!(prompt), &json!(prompt), &json!(false)));

    let restored = fx.save_single(&rt_b, saved.revision, "model-b", saved.models[0].defaults.clone()).unwrap();
    assert!(!restored.models[0].customized && !fx.state.customizations.models.contains_key("model-b"));
    assert_eq!(fx.state.customizations.models.get("model-a"), Some(&hidden));
    let empty = fx.snapshot(&[]);
    save_for_state(&fx.path, &[], CatalogEditorRequest { review_model: None, revision: empty.revision, models: vec![] }, &mut fx.state).unwrap();
    let restored_a = fx.snapshot(&[runtime_model("model-a")]);
    assert_eq!((&restored_a.models[0].configuration["base_instructions"], &restored_a.models[0].configuration["context_window"]), (&hidden["base_instructions"], &json!(131_072)));

    // Editor context defaults follow API updates and preserve explicit overrides
    let mut fx = EditorFixture::new();
    let mut api = runtime_model("gpt-6-astra");
    api.context_window = Some(128_000);
    api.max_context_window = Some(256_000);
    let snap = fx.snapshot(&[api.clone()]);
    assert_eq!((&snap.models[0].configuration["context_window"], &snap.models[0].defaults["max_context_window"], &snap.models[0].defaults["effective_context_window_percent"]), (&json!(128_000), &json!(256_000), &json!(95)));
    let mut cfg = snap.models[0].configuration.clone();
    cfg.insert("context_window".into(), json!(192_000));
    fx.state.customizations = customizations_from_request(&snap, CatalogEditorRequest {
        review_model: None, revision: snap.revision.clone(),
        models: vec![CatalogEditorModelRequest { slug: api.slug.clone(), configuration: cfg }],
    }).unwrap();
    api.context_window = Some(512_000);
    api.max_context_window = Some(1_000_000);
    let updated = fx.snapshot(&[api.clone()]);
    assert_ne!(updated.revision, snap.revision);
    assert_eq!((&updated.models[0].defaults["context_window"], &updated.models[0].defaults["max_context_window"], &updated.models[0].configuration["context_window"], &updated.models[0].configuration["max_context_window"]), (&json!(512_000), &json!(1_000_000), &json!(192_000), &json!(256_000)));
    fx.state.customizations = customizations_from_request(&updated, CatalogEditorRequest {
        review_model: None, revision: updated.revision.clone(),
        models: vec![CatalogEditorModelRequest { slug: api.slug.clone(), configuration: updated.models[0].defaults.clone() }],
    }).unwrap();
    assert!(fx.state.customizations.models.is_empty());
    assert_eq!((&fx.generated(&[api])["models"][0]["context_window"], &fx.generated(&[runtime_model("gpt-6-astra")])["models"][0]["max_context_window"]), (&json!(512_000), &json!(872_000)));

    // Model ordering round-trip
    let mut fx = EditorFixture::new();
    let rt = vec![runtime_model("alpha"), runtime_model("beta"), runtime_model("gamma")];
    let snap = fx.snapshot(&rt);
    let default_order = snap.default_order.clone();
    let mut req = req_from(&snap, None);
    req.models.reverse();
    let expected: Vec<String> = default_order.iter().rev().cloned().collect();
    let saved = save_for_state(&fx.path, &rt, req, &mut fx.state).unwrap();
    assert_eq!(saved.models.iter().map(|m| m.slug.clone()).collect::<Vec<_>>(), expected);
    assert_eq!(fx.decode().model_order, expected);
    let gen = fx.generated(&rt);
    assert_eq!(gen["models"].as_array().unwrap().iter().map(|m| m["slug"].as_str().unwrap()).collect::<Vec<_>>(), expected);
    let mut restore = req_from(&saved, None);
    restore.models.reverse();
    save_for_state(&fx.path, &rt, restore, &mut fx.state).unwrap();
    assert!(fx.decode().model_order.is_empty());

    // Mixed-case slugs matching default order should not persist a custom model_order.
    let mut mixed_fx = EditorFixture::new();
    let mixed_rt = vec![runtime_model("Alpha-Model"), runtime_model("Beta-Model")];
    let mixed_snap = mixed_fx.snapshot(&mixed_rt);
    let unchanged = req_from(&mixed_snap, None);
    let saved_unchanged = save_for_state(&mixed_fx.path, &mixed_rt, unchanged, &mut mixed_fx.state).unwrap();
    assert!(mixed_fx.decode().model_order.is_empty());
    assert_eq!(saved_unchanged.default_order, mixed_snap.default_order);

    let mut reordered = req_from(&saved_unchanged, None);
    reordered.models.reverse();
    let saved_reordered = save_for_state(&mixed_fx.path, &mixed_rt, reordered, &mut mixed_fx.state).unwrap();
    assert!(!mixed_fx.decode().model_order.is_empty());

    let mut restored_mixed = req_from(&saved_reordered, None);
    restored_mixed.models.reverse();
    save_for_state(&mixed_fx.path, &mixed_rt, restored_mixed, &mut mixed_fx.state).unwrap();
    assert!(mixed_fx.decode().model_order.is_empty());
}
