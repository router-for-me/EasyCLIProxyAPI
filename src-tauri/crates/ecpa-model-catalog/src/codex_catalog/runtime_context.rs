use super::*;
use serde_norway::Value as YamlValue;

fn yaml_get<'a>(mapping: &'a serde_norway::Mapping, key: &str) -> Option<&'a YamlValue> {
    mapping.get(YamlValue::String(key.to_string()))
}

fn yaml_str<'a>(mapping: &'a serde_norway::Mapping, key: &str) -> Option<&'a str> {
    yaml_get(mapping, key).and_then(YamlValue::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn configured_model_public_name(model: &YamlValue) -> Option<String> {
    if let Some(name) = model.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(name.to_string());
    }
    let map = model.as_mapping()?;
    let name = yaml_str(map, "name")?;
    Some(yaml_str(map, "alias").unwrap_or(name).to_string())
}

const ZAI_LEVELS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

fn matches_exclusion(rule: &str, id: &str) -> bool {
    let mut parts = rule.split('*');
    let Some(prefix) = parts.next() else { return false };
    let Some(suffix) = parts.next_back() else { return rule == id };
    let Some(mut rest) = id.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) else { return false };
    for part in parts {
        let Some((_, remaining)) = rest.split_once(part) else { return false };
        rest = remaining;
    }
    true
}

fn zai_coding_plan_models(root: &serde_norway::Mapping) -> HashMap<String, Vec<String>> {
    let mut names = HashMap::new();
    let Some(entries) = yaml_get(root, "codex-api-key").and_then(YamlValue::as_sequence) else {
        return names;
    };
    let force_prefix = yaml_get(root, "routing").and_then(YamlValue::as_mapping)
        .and_then(|routing| yaml_get(routing, "force-model-prefix"))
        .or_else(|| yaml_get(root, "force-model-prefix")).and_then(YamlValue::as_bool).unwrap_or(false);
    for entry in entries.iter().filter_map(YamlValue::as_mapping) {
        let Some(base) = yaml_str(entry, "base-url") else { continue };
        if !matches!(normalize_id(base).trim_end_matches('/'), "https://api.z.ai/api/v1" | "https://open.bigmodel.cn/api/v1")
            || yaml_get(entry, "disabled").and_then(YamlValue::as_bool) == Some(true)
        {
            continue;
        }
        let exclusions: Vec<_> = yaml_get(entry, "excluded-models").and_then(YamlValue::as_sequence)
            .into_iter().flatten().filter_map(YamlValue::as_str).map(normalize_id).collect();
        let prefix = yaml_str(entry, "prefix").unwrap_or("").trim_matches('/');
        for model in yaml_get(entry, "models").and_then(YamlValue::as_sequence).into_iter().flatten() {
            let Some(map) = model.as_mapping() else { continue };
            let Some(source) = yaml_str(map, "name") else { continue };
            let name = normalize_id(source);
            if !matches!(name.as_str(), "glm-5.2" | "glm-5.3" | "glm-5.3-flash" | "glm-5.3-flashx" | "glm-5.4") {
                continue;
            }
            let alias = yaml_str(map, "alias").unwrap_or(source);
            let public = normalize_id(alias);
            if exclusions.iter().any(|rule| matches_exclusion(rule, &public) || matches_exclusion(rule, &name)) {
                continue;
            }
            let Some(raw) = yaml_get(map, "thinking").and_then(YamlValue::as_mapping)
                .and_then(|thinking| yaml_get(thinking, "levels")).and_then(YamlValue::as_sequence) else { continue };
            let mut levels = Vec::new();
            for level in raw.iter().filter_map(YamlValue::as_str).map(normalize_id) {
                if ZAI_LEVELS.contains(&level.as_str()) && !levels.contains(&level) { levels.push(level); }
            }
            if levels.is_empty() { continue; }
            if prefix.is_empty() || !force_prefix || prefix == alias {
                names.insert(public.clone(), levels.clone());
            }
            if !prefix.is_empty() { names.insert(format!("{}/{}", normalize_id(prefix), public), levels); }
        }
    }
    names
}

// A generic catalog template can omit none and minimal and default to medium.
pub(super) fn apply_zai_reasoning(model: &mut Map<String, Value>, levels: &[String], preferred: Option<&str>) {
    let supported = levels.iter().map(|effort| serde_json::json!({
        "effort": effort, "description": format!("{effort} reasoning effort")
    })).collect();
    let default = if levels.len() == ZAI_LEVELS.len() { "max" } else {
        preferred.filter(|p| levels.iter().any(|level| level == p))
            .or_else(|| levels.iter().find(|l| *l == "max").map(String::as_str))
            .unwrap_or(&levels[0])
    };
    model.insert("supported_reasoning_levels".into(), Value::Array(supported));
    model.insert("default_reasoning_level".into(), Value::from(default));
}

pub fn apply_configured_context_limits(
    runtime_models: &mut [CodexRuntimeModel],
    content: &str,
) -> Result<(), String> {
    let document: YamlValue = serde_norway::from_str(content)
        .map_err(|error| format!("Failed to parse kernel model context configuration: {error}"))?;
    let root = document.as_mapping().ok_or("Kernel configuration root must be a YAML mapping")?;
    let mut limits: HashMap<String, u64> = HashMap::new();

    for section in ecpa_runtime::MODEL_ALIAS_CONFIG_SECTIONS {
        let Some(providers) = yaml_get(root, section).and_then(YamlValue::as_sequence) else {
            continue;
        };
        for model in providers
            .iter()
            .filter_map(|p| yaml_get(p.as_mapping()?, "models")?.as_sequence())
            .flatten()
        {
            let (Some(public_name), Some(limit)) = (
                configured_model_public_name(model),
                model
                    .as_mapping()
                    .and_then(|m| yaml_get(m, "max-context-length"))
                    .and_then(YamlValue::as_u64)
                    .filter(|v| *v > 0),
            ) else {
                continue;
            };
            limits
                .entry(normalize_id(&public_name))
                .and_modify(|existing| *existing = (*existing).min(limit))
                .or_insert(limit);
        }
    }

    let zai_models = zai_coding_plan_models(root);
    for runtime in runtime_models {
        runtime.zai_reasoning_levels = zai_models.get(&normalize_id(&runtime.slug)).cloned();
        if let Some(&limit) = limits.get(&normalize_id(&runtime.slug)) {
            runtime.context_window = Some(limit);
            runtime.max_context_window = Some(limit);
            runtime.context_source = "configuration";
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_client_context_defaults_are_preserved_in_editor_and_generated_catalog() {
        let runtime = parse_runtime_models(&serde_json::json!({"models":[
            {"slug":"gpt-5.6-sol","context_window":272000,"max_context_window":872000},
            {"slug":"fast-alias","context_window":128000,"max_context_window":256000},
            {"slug":"missing-context"}
        ]}))
        .unwrap();
        let state = CatalogState {
            sources: parse_sources(MODEL_CATALOG_JSON).unwrap(),
            json: MODEL_CATALOG_JSON.to_string(),
            customizations: Default::default(),
        };
        let snapshot = serde_json::to_value(customizations::snapshot_for_state(&runtime, &state).unwrap()).unwrap();
        let prepared = prepare_catalog_with_customizations(&runtime, &state.sources, &state.customizations).unwrap();
        let catalog: Value = serde_json::from_str(&prepared.json).unwrap();
        for (slug, context, maximum, source) in [
            ("gpt-5.6-sol", 272_000, 872_000, "client"),
            ("fast-alias", 128_000, 256_000, "client"),
            ("missing-context", 272_000, 272_000, "template"),
        ] {
            let model = snapshot["models"].as_array().unwrap().iter().find(|m| m["slug"] == slug).unwrap();
            for field in ["configuration", "defaults"] {
                assert_eq!(model[field]["context_window"], context);
                assert_eq!(model[field]["max_context_window"], maximum);
            }
            assert_eq!(model["contextSource"], source);
            let generated = catalog["models"].as_array().unwrap().iter().find(|m| m["slug"] == slug).unwrap();
            assert_eq!(generated["context_window"], context);
            assert_eq!(generated["max_context_window"], maximum);
        }
    }

    #[test]
    fn zai_responses_preset_survives_catalog_templates_and_respects_custom_levels() {
        let mut runtime = parse_runtime_models(&serde_json::json!({"models":[
            {"slug":"cn/fast","default_reasoning_level":"medium","supported_reasoning_levels":["low","medium","high"]},
            {"slug":"glm-5.2"}, {"slug":"glm-5.4"}, {"slug":"glm-5.3"}
        ]})).unwrap();
        apply_configured_context_limits(&mut runtime, r#"
codex-api-key:
  - base-url: https://open.bigmodel.cn/api/v1/
    prefix: cn
    models:
      - name: GLM-5.3-FlashX
        alias: fast
        thinking: &full {levels: [none, minimal, low, medium, high, xhigh, max]}
      - name: glm-5.2
        thinking: {levels: [minimal, none, high]}
  - base-url: https://api.z.ai/api/v1
    models: [{name: glm-5.4, thinking: *full}]
openai-compatibility:
  - base-url: https://api.z.ai/api/coding/paas/v4
    models: [{name: glm-5.3, thinking: *full}]
"#).unwrap();
        let prepared = prepare_catalog_with_sources(&runtime, &parse_sources(MODEL_CATALOG_JSON).unwrap()).unwrap();
        let catalog: Value = serde_json::from_str(&prepared.json).unwrap();
        for model in catalog["models"].as_array().unwrap() {
            let expected = matches!(model["slug"].as_str(), Some("cn/fast" | "glm-5.4"));
            assert_eq!(model["default_reasoning_level"] == "max", expected);
            if expected {
                let levels = model["supported_reasoning_levels"].as_array().unwrap();
                assert!(levels.iter().map(|v| v["effort"].as_str().unwrap()).eq(ZAI_LEVELS));
            } else if model["slug"] == "glm-5.2" {
                let levels = model["supported_reasoning_levels"].as_array().unwrap();
                assert!(levels.iter().map(|v| v["effort"].as_str().unwrap()).eq(["minimal", "none", "high"]));
                assert_eq!(model["default_reasoning_level"], "minimal");
            }
        }
    }

    #[test]
    fn zai_reasoning_only_applies_to_published_routes() {
        for routing in ["routing: {force-model-prefix: true}", "force-model-prefix: true"] {
            let config = r#"
codex-api-key:
  - base-url: https://api.z.ai/api/v1
    prefix: team
    excluded-models: ["OLD-*", "glm-5.*-flash*"]
    models:
      - {name: glm-5.4, alias: fast, thinking: &full {levels: [max, xhigh, high, medium, low, minimal, none]}}
      - {name: glm-5.3, alias: old-model, thinking: *full}
      - {name: glm-5.3-flashx, alias: quick, thinking: *full}
  - base-url: https://api.z.ai/api/v1
    disabled: true
    models: [{name: glm-5.2, thinking: *full}]
"#;
            let mut runtime = parse_runtime_models(&serde_json::json!({"models":[
                {"slug":"team/fast"}, {"slug":"fast"}, {"slug":"team/old-model"},
                {"slug":"team/quick"}, {"slug":"glm-5.2"}
            ]})).unwrap();
            apply_configured_context_limits(&mut runtime, &format!("{routing}\n{config}")).unwrap();
            for model in &runtime {
                assert_eq!(model.zai_reasoning_levels.is_some(), model.slug == "team/fast", "{}", model.slug);
            }
        }
    }

    #[test]
    fn core_configured_context_limit_takes_precedence_over_client_defaults() {
        let mut runtime = parse_runtime_models(&serde_json::json!({"models":[
            {"slug":"custom-alias","context_window":921000,"max_context_window":921000},
            {"slug":"unmodified","context_window":128000,"max_context_window":128000}
        ]}))
        .unwrap();
        apply_configured_context_limits(
            &mut runtime,
            "codex-api-key:\n  - models:\n      - name: upstream-model\n        alias: custom-alias\n        max-context-length: 64000\n",
        )
        .unwrap();
        assert_eq!((runtime[0].context_window, runtime[0].max_context_window, runtime[0].context_source), (Some(64_000), Some(64_000), "configuration"));
        assert_eq!(runtime[1].context_window, Some(128_000));
    }
}
