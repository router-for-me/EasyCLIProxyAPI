use super::*;
use crate::runtime::State;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

type Profile = Map<String, Value>;

static HARNESS_SCHEMA: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../src/services/deepSeekHarnessSchema.json")).unwrap()
});

pub(crate) fn harness_fields(group: &str) -> impl Iterator<Item = &str> {
    HARNESS_SCHEMA[group].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap())
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct DeepSeekHarnessCatalogState {
    models: BTreeMap<String, Profile>,
    provider: Profile,
    generated_models: BTreeMap<String, Profile>,
    generated_provider: Option<Profile>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct HarnessEditorModel {
    pub id: String,
    pub defaults: Profile,
    pub configuration: Profile,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HarnessEditorSnapshot {
    pub revision: String,
    pub models: Vec<HarnessEditorModel>,
    pub provider: Profile,
    pub base_url: String,
    pub default_model: Option<String>,
    pub configured: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HarnessEditorRequest {
    pub revision: String,
    pub models: Vec<HarnessEditorModel>,
    pub provider: Profile,
}

fn harness_paths(home: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = config_paths("deepseek-harness", home)?;
    paths.push(deepseek_harness_catalog_state_path(&paths)?);
    Ok(paths)
}

fn harness_base_url(port: u16) -> String { format!("{}/v1", agent_effective_loopback_origin("deepseek-harness", port)) }
fn harness_api(state: &DeepSeekHarnessCatalogState) -> &str { state.provider.get("api").and_then(Value::as_str).unwrap_or("openai-completions") }
fn encode_harness_state(state: &DeepSeekHarnessCatalogState) -> Result<Vec<u8>, String> {
    serde_json::to_vec(state).map_err(|_| "Failed to generate DSH model configuration state".into())
}
fn cordis_or_existing_text<'a>(path: &Path, raw: Option<&'a [u8]>) -> Result<Option<&'a str>, String> {
    let existing = text(raw)?;
    Ok(if is_cordis_patch_path(path) && existing.is_none_or(|s| s.trim().is_empty()) { Some("[]\n") } else { existing })
}
fn read_harness_state(bytes: Option<&[u8]>) -> Result<DeepSeekHarnessCatalogState, String> {
    bytes.map(|b| serde_json::from_slice(b).map_err(|_| "Failed to read DSH model configuration state. Check catalog-state.json".into()))
        .unwrap_or_else(|| Ok(Default::default()))
}
fn harness_provider(root: &Value) -> Option<&Value> { root.pointer(&format!("/llm-pi-ai/providers/{DEEPSEEK_HARNESS_PROVIDER_ID}")) }
fn provider_models(provider: &Value) -> impl Iterator<Item = (&str, &Value)> {
    provider.get("models").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|m| Some((m.get("id")?.as_str()?, m)))
}

fn harness_root(existing: Option<&str>) -> Result<Value, String> {
    let Some(s) = existing.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Value::Object(Map::new()));
    };
    let parsed: serde_norway::Value = serde_norway::from_str(s).map_err(|e| format!("Invalid DSH settings YAML format: {e}"))?;
    if let Some(seq) = parsed.as_sequence() {
        let mut root = Map::new();
        for item in seq {
            if let (Some(id), Some(cfg)) = (item.get("id").and_then(serde_norway::Value::as_str), item.get("config")) {
                root.insert(id.into(), serde_json::to_value(cfg).map_err(|_| "Failed to convert DSH patch config to JSON")?);
            }
        }
        Ok(Value::Object(root))
    } else if let Some(map) = parsed.as_mapping() {
        serde_json::to_value(map).map_err(|_| "DSH settings must be a valid configuration mapping".into())
    } else {
        Err("DSH settings root must be a valid configuration mapping or sequence".into())
    }
}

fn selected_fields(value: &Value, group: &str) -> Profile {
    harness_fields(group).filter_map(|k| value.get(k).map(|v| (k.into(), v.clone()))).collect()
}

fn diff_profile_keys<'a>(
    current: &Profile, previous: Option<&Profile>, overrides: &mut Profile, keys: impl Iterator<Item = &'a str>, merge_compat: bool,
) {
    for key in keys {
        let (cur, prev) = (current.get(key), previous.and_then(|p| p.get(key)));
        if cur == prev { continue; }
        let Some(val) = cur else { overrides.remove(key); continue; };
        if merge_compat && key == "compat" {
            if let Some(fields) = val.as_object() {
                let prev_obj = prev.and_then(Value::as_object);
                let mut imported = overrides.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
                let subkeys: BTreeSet<&str> = fields.keys().chain(prev_obj.into_iter().flat_map(|p| p.keys())).map(String::as_str).collect();
                diff_profile_keys(fields, prev_obj, &mut imported, subkeys.into_iter(), false);
                if imported.is_empty() { overrides.remove(key); } else { overrides.insert(key.into(), Value::Object(imported)); }
                continue;
            }
        }
        overrides.insert(key.into(), val.clone());
    }
}

fn import_harness_configuration(root: &Value, state: &mut DeepSeekHarnessCatalogState) {
    let Some(provider) = harness_provider(root) else { return; };
    diff_profile_keys(&selected_fields(provider, "provider"), state.generated_provider.as_ref(), &mut state.provider, harness_fields("provider"), true);
    for (id, model) in provider_models(provider) {
        diff_profile_keys(&selected_fields(model, "model"), state.generated_models.get(id), state.models.entry(id.into()).or_default(), harness_fields("model"), true);
    }
    state.models.retain(|_, profile| !profile.is_empty());
}

pub(crate) fn harness_api_metadata(item: &Value) -> Option<Value> {
    let mut fields = Profile::new();
    let defs = HARNESS_SCHEMA["model"].as_array().unwrap();
    for (field, keys) in [
        ("maxTokens", &["maxTokens", "max_tokens", "max_output_tokens", "maxOutputTokens", "max_completion_tokens", "maxCompletionTokens"][..]),
        ("reasoningEfforts", &["reasoningEfforts", "reasoning_efforts"][..]),
        ("compat", &["compat"][..]),
    ] {
        if let Some(value) = keys.iter().find_map(|k| item.get(k)) {
            let def = defs.iter().find(|d| d["name"] == field).unwrap();
            if validate_harness_field(value, def, "", field).is_ok() {
                fields.insert(field.into(), value.clone());
            }
        }
    }
    (!fields.is_empty()).then_some(Value::Object(fields))
}

pub(crate) fn enrich_harness_context_windows(
    models: &mut [AgentModelOption], runtime: &[codex_catalog::CodexRuntimeModel], configuration: Option<&str>,
) -> Result<(), String> {
    codex_catalog::merge_runtime_context_windows(models, runtime);
    if let Some(configuration) = configuration {
        let data: Vec<_> = models.iter().map(|m| json!({"id": m.name, "context_window": m.context_window})).collect();
        let mut configured = codex_catalog::parse_runtime_models(&json!({"data": data}))?;
        codex_catalog::apply_configured_context_limits(&mut configured, configuration)?;
        codex_catalog::merge_runtime_context_windows(models, &configured);
    }
    Ok(())
}

pub(crate) async fn fetch_deepseek_harness_models(config: &GuiConfigFile) -> Result<Vec<AgentModelOption>, String> {
    let api_key = effective_agent_api_key(config);
    let (models, runtime, configuration) = tokio::join!(
        fetch_agent_models(config.port, api_key),
        fetch_codex_runtime_models(config.port, api_key),
        fetch_management_config_yaml(config),
    );
    let mut models = models?;
    let runtime = runtime.unwrap_or_else(|e| {
        eprintln!("DeepSeek Harness reasoning metadata unavailable, using model defaults: {e}");
        Vec::new()
    });
    codex_catalog::merge_runtime_reasoning_levels(&mut models, &runtime);
    enrich_harness_context_windows(&mut models, &runtime, configuration.as_deref().ok())?;
    Ok(models)
}

fn harness_model_defaults(model: &AgentModelOption, api: &str) -> Profile {
    let mut fields = model.harness_metadata.as_ref().and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(compat) = fields.get_mut("compat").and_then(Value::as_object_mut) {
        let defs = HARNESS_SCHEMA["compat"].as_array().unwrap();
        compat.retain(|k, _| defs.iter().find(|f| f["name"] == k.as_str()).is_some_and(|f| f["apis"].as_array().unwrap().contains(&json!(api))));
        if compat.is_empty() { fields.remove("compat"); }
    }
    if let Some(name) = &model.alias { fields.insert("name".into(), json!(name)); }
    if let Some(ctx) = model.context_window { fields.insert("contextWindow".into(), json!(ctx)); }
    // Enable image attachments for every CPA model, including aliases without vision metadata.
    fields.insert("input".into(), json!(["text", "image"]));
    fields
}

fn merge_profile(mut defaults: Profile, config: &Profile) -> Profile {
    for (k, v) in config {
        if k == "compat" {
            if let (Some(old), Some(new)) = (defaults.get_mut(k).and_then(Value::as_object_mut), v.as_object()) {
                old.extend(new.clone());
                continue;
            }
        }
        defaults.insert(k.clone(), v.clone());
    }
    defaults
}

fn validate_harness_profile(profile: &Profile, group: &str, api: &str, path: &str) -> Result<(), String> {
    let defs = HARNESS_SCHEMA[group].as_array().unwrap();
    for (k, v) in profile {
        let field = defs.iter().find(|f| f["name"] == k.as_str())
            .ok_or_else(|| format!("{path}.{k}: unsupported configuration field"))?;
        validate_harness_field(v, field, api, &format!("{path}.{k}"))?;
    }
    for field in defs {
        let name = field["name"].as_str().unwrap();
        if field["required"] == true && !profile.contains_key(name) {
            return Err(format!("{path}.{name}: required"));
        }
    }
    if group == "backoff"
        && profile.get("initialDelayMs").and_then(Value::as_f64).unwrap_or(500.0)
            > profile.get("maxDelayMs").and_then(Value::as_f64).unwrap_or(10000.0)
    {
        return Err(format!("{path}: initialDelayMs cannot be greater than maxDelayMs"));
    }
    Ok(())
}

fn validate_harness_field(value: &Value, field: &Value, api: &str, path: &str) -> Result<(), String> {
    let invalid = || format!("{path}: configuration value does not meet DSH documentation requirements");
    if !api.is_empty() && field.get("apis").and_then(Value::as_array).is_some_and(|a| !a.contains(&json!(api))) {
        return Err(format!("{path}: not applicable to {api}; restore automatic selection or choose the matching protocol"));
    }
    let valid = match field["kind"].as_str().unwrap() {
        "group" => return validate_harness_profile(value.as_object().ok_or_else(invalid)?, field["group"].as_str().unwrap(), api, path),
        "string" => value.as_str().is_some_and(|s| !s.trim().is_empty()),
        "boolean" => value.is_boolean(),
        "integer" | "number" => value.as_f64().is_some_and(|n| {
            n.is_finite() && n.abs() <= 9007199254740991.0
                && (field["kind"] != "integer" || n.fract() == 0.0)
                && field["min"].as_f64().is_none_or(|min| n >= min)
                && field["exclusiveMin"].as_f64().is_none_or(|min| n > min)
                && field["max"].as_f64().is_none_or(|max| n <= max)
        }),
        "enum" => field["values"].as_array().unwrap().contains(value),
        "modalities" | "strings" => value.as_array().is_some_and(|vals| {
            (!vals.is_empty() || field["name"] == "input")
                && vals.iter().enumerate().all(|(i, v)| {
                    v.as_str().is_some_and(|s| !s.trim().is_empty() && (field["kind"] != "modalities" || matches!(s, "text" | "image")))
                        && !vals[..i].contains(v)
                })
        }),
        "reasoning" => value == &json!(false) || value.as_object().is_some_and(|vals| {
            vals.keys().any(|k| k != "off") && vals.iter().all(|(k, v)| {
                ["off", "minimal", "low", "medium", "high", "xhigh", "max"].contains(&k.as_str())
                    && ((k == "off" && v.is_null()) || v.as_str().is_some_and(|s| !s.trim().is_empty()))
            })
        }),
        "headers" => value.as_object().is_some_and(|vals| vals.iter().all(|(k, v)| {
            reqwest::header::HeaderName::from_bytes(k.as_bytes()).is_ok()
                && v.as_str().is_some_and(|s| s.chars().all(|c| (c as u32) <= 255) && reqwest::header::HeaderValue::from_str(s).is_ok())
        })),
        "kwargs" => value.as_object().is_some_and(|vals| vals.values().all(|v| {
            !v.is_array() && (!v.is_object() || v.as_object().is_some_and(|o| {
                o.keys().all(|k| matches!(k.as_str(), "$var" | "omitWhenOff"))
                    && v["$var"].as_str().is_some_and(|s| ["thinking.enabled", "thinking.effort", "thinking.budget"].contains(&s))
                    && v.get("omitWhenOff").is_none_or(Value::is_boolean)
            }))
        })),
        _ => false,
    };
    if valid { Ok(()) } else { Err(invalid()) }
}

fn ensure_yaml_map<'a>(parent: &'a mut serde_norway::Mapping, key: &str, err: &str) -> Result<&'a mut serde_norway::Mapping, String> {
    parent
        .entry(yaml_key(key))
        .or_insert_with(|| serde_norway::Value::Mapping(serde_norway::Mapping::new()))
        .as_mapping_mut()
        .ok_or_else(|| err.to_string())
}

fn write_managed_provider_yaml(
    managed: &mut serde_norway::Mapping, api: &str, base_url: &str, provider: &Profile, published: &[Profile],
) -> Result<(), String> {
    let url = if api == "anthropic-messages" { base_url.trim_end_matches("/v1") } else { base_url };
    managed.insert(yaml_key("baseURL"), serde_norway::Value::String(url.into()));
    for key in harness_fields("provider") { managed.remove(yaml_key(key)); }
    for (k, v) in provider {
        managed.insert(yaml_key(k), serde_norway::to_value(v).map_err(|_| "Failed to serialize DSH provider")?);
    }
    managed.insert(yaml_key("models"), serde_norway::to_value(published).map_err(|_| "Failed to serialize DSH model")?);
    Ok(())
}

fn render_harness_profiles(
    existing: Option<&str>, base_url: &str, models: &[AgentModelOption], state: &mut DeepSeekHarnessCatalogState,
) -> Result<String, String> {
    if models.is_empty() {
        return Err("DSH model list is empty. Existing configuration was preserved; refresh and try again".into());
    }
    let root = harness_root(existing)?;
    let old_models = harness_provider(&root).and_then(|p| p.get("models")).and_then(Value::as_array);
    let api = harness_api(state).to_string();
    validate_harness_profile(&state.provider, "provider", &api, "provider")?;
    let (mut published, mut generated) = (Vec::with_capacity(models.len()), BTreeMap::new());
    let empty = Profile::new();
    for model in models {
        let profile = merge_profile(harness_model_defaults(model, &api), state.models.get(&model.name).unwrap_or(&empty));
        validate_harness_profile(&profile, "model", &api, &model.name)?;
        let mut entry = old_models
            .and_then(|arr| arr.iter().find(|e| e["id"] == model.name))
            .and_then(Value::as_object).cloned().unwrap_or_default();
        for key in harness_fields("model") { entry.remove(key); }
        entry.extend(profile.clone());
        entry.insert("id".into(), json!(model.name));
        generated.insert(model.name.clone(), profile);
        published.push(entry);
    }
    let mut provider = state.provider.clone();
    provider.entry("displayName").or_insert(json!("EasyCLIProxyAPI"));
    provider.entry("api").or_insert(json!("openai-completions"));

    let rendered = if existing.is_some_and(is_cordis_patch_content) {
        render_agent_yaml_sequence_update(existing, "DeepSeek Harness Cordis patch", |seq| {
            let pos = seq.iter().position(|i| i.get("id").and_then(serde_norway::Value::as_str) == Some("llm-pi-ai"));
            let llm = match pos {
                Some(i) => &mut seq[i],
                None => {
                    let mut m = serde_norway::Mapping::new();
                    m.insert(yaml_key("id"), serde_norway::Value::String("llm-pi-ai".into()));
                    m.insert(yaml_key("name"), serde_norway::Value::String("@deepseek-ai/dsh-llm-pi-ai".into()));
                    m.insert(yaml_key("config"), serde_norway::Value::Mapping(serde_norway::Mapping::new()));
                    seq.push(serde_norway::Value::Mapping(m));
                    seq.last_mut().unwrap()
                }
            };
            let llm_map = llm.as_mapping_mut().ok_or("Cordis patch llm-pi-ai must be a mapping")?;
            let config = ensure_yaml_map(llm_map, "config", "Cordis patch llm-pi-ai.config must be a mapping")?;
            let providers = ensure_yaml_map(config, "providers", "Cordis patch llm-pi-ai.config.providers must be a mapping")?;
            let managed = ensure_yaml_map(providers, DEEPSEEK_HARNESS_PROVIDER_ID, "DSH provider configuration is missing")?;
            write_managed_provider_yaml(managed, &api, base_url, &provider, &published)?;
            let ids: Vec<String> = models.iter().map(|m| m.name.clone()).collect();
            update_cordis_subagent_allowed_models(seq, &ids)
        })?
    } else {
        render_agent_yaml_mapping_update(existing, "DeepSeek Harness settings", |root| {
            let managed = root
                .get_mut(yaml_key("llm-pi-ai"))
                .and_then(|v| v.get_mut("providers"))
                .and_then(|v| v.get_mut(DEEPSEEK_HARNESS_PROVIDER_ID))
                .and_then(serde_norway::Value::as_mapping_mut)
                .ok_or("DSH provider configuration is missing")?;
            write_managed_provider_yaml(managed, &api, base_url, &provider, &published)
        })?
    };
    state.generated_models = generated;
    state.generated_provider = Some(provider);
    Ok(rendered)
}

pub(crate) fn deepseek_harness_template_catalog_state(images: &Images) -> Result<Vec<u8>, String> {
    let root = harness_root(text(images.first().ok_or("DSH settings are missing")?.1.as_deref())?)?;
    let mut state = DeepSeekHarnessCatalogState::default();
    if let Some(provider) = harness_provider(&root) {
        state.generated_provider = Some(selected_fields(provider, "provider"));
        for (id, model) in provider_models(provider) {
            state.generated_models.insert(id.into(), selected_fields(model, "model"));
        }
    }
    encode_harness_state(&state)
}

pub(crate) fn build_deepseek_harness_catalog_settings(
    existing: Option<&str>, base_url: &str, selected: &str, models: &[AgentModelOption], state: &mut DeepSeekHarnessCatalogState,
) -> Result<String, String> {
    import_harness_configuration(&harness_root(existing)?, state);
    let ordered = ordered_agent_models(models, selected);
    let settings = render_deepseek_harness_settings(existing, base_url, selected, build_deepseek_harness_models(models, selected)?)?;
    render_harness_profiles(Some(&settings), base_url, &ordered, state)
}

pub(crate) fn prepare_deepseek_harness_configuration(
    home: &Path, port: u16, api_key: &str, selected: &str, models: &[AgentModelOption],
) -> Result<(Vec<PathBuf>, Images, Images), String> {
    let paths = harness_paths(home)?;
    let before = config_images(&paths)?;
    let mut state = read_harness_state(before[2].1.as_deref())?;
    let existing_text = cordis_or_existing_text(&paths[0], before[0].1.as_deref())?;
    let settings = build_deepseek_harness_catalog_settings(existing_text, &harness_base_url(port), selected, models, &mut state)?;
    let updates = vec![
        AgentFileUpdate { path: paths[0].clone(), after: settings },
        AgentFileUpdate { path: paths[1].clone(), after: build_deepseek_harness_credentials(text(before[1].1.as_deref())?, api_key)? },
    ];
    let mut after = prepare_config_updates("deepseek-harness", &paths[..2], &before[..2].to_vec(), &updates, false)?;
    after.push((paths[2].clone(), Some(encode_harness_state(&state)?)));
    Ok((paths, before, after))
}

pub(crate) fn apply_deepseek_harness_configuration(
    home: &Path, port: u16, api_key: &str, selected: &str, models: &[AgentModelOption],
) -> Result<AgentConfigActionResult, String> {
    let (paths, before, after) = prepare_deepseek_harness_configuration(home, port, api_key, selected, models)?;
    commit_config("deepseek-harness", &paths, &before, &after, "update", Some(selected.into()))
}

fn harness_editor_from_images(
    before: &Images, models: &[AgentModelOption], port: u16,
) -> Result<(HarnessEditorSnapshot, DeepSeekHarnessCatalogState), String> {
    let root = harness_root(text(before[0].1.as_deref())?)?;
    let mut state = read_harness_state(before[2].1.as_deref())?;
    import_harness_configuration(&root, &mut state);
    let api = harness_api(&state);
    let editor_models: Vec<_> = models.iter().map(|m| HarnessEditorModel {
        id: m.name.clone(),
        defaults: harness_model_defaults(m, api),
        configuration: state.models.get(&m.name).cloned().unwrap_or_default(),
    }).collect();
    let base_url = harness_base_url(port);
    let revision = sha256_bytes(&serde_json::to_vec(&(image_revision(before), &editor_models, &base_url))
        .map_err(|_| "Failed to generate DSH configuration version")?);
    Ok((HarnessEditorSnapshot {
        revision,
        models: editor_models,
        provider: state.provider.clone(),
        base_url,
        default_model: root.get("agent-default-model")
            .filter(|s| s["provider"] == DEEPSEEK_HARNESS_PROVIDER_ID)
            .and_then(|s| s.get("model")).and_then(Value::as_str).map(str::to_string),
        configured: harness_provider(&root).is_some(),
    }, state))
}

pub(crate) fn harness_editor_snapshot(home: &Path, models: &[AgentModelOption], port: u16) -> Result<HarnessEditorSnapshot, String> {
    let paths = harness_paths(home)?;
    harness_editor_from_images(&config_images(&paths)?, models, port).map(|(s, _)| s)
}

pub(crate) fn save_harness_editor(
    home: &Path, models: &[AgentModelOption], port: u16, request: HarnessEditorRequest,
) -> Result<HarnessEditorSnapshot, String> {
    let paths = harness_paths(home)?;
    let before = config_images(&paths)?;
    let (snapshot, mut state) = harness_editor_from_images(&before, models, port)?;
    if request.revision != snapshot.revision {
        return Err("DSH_MODEL_CATALOG_CHANGED: Model list or configuration has changed. Reload it".into());
    }
    if request.models.len() != models.len() {
        return Err("DSH model list is incomplete. Reload it".into());
    }
    let mut seen = HashSet::new();
    for model in request.models {
        if !seen.insert(model.id.clone()) || !models.iter().any(|m| m.name == model.id) {
            return Err("DSH model list contains duplicate or unavailable IDs".into());
        }
        state.models.insert(model.id, model.configuration);
    }
    state.provider = request.provider;
    let api = harness_api(&state).to_string();
    validate_harness_profile(&state.provider, "provider", &api, "provider")?;
    for model in models {
        validate_harness_profile(&merge_profile(harness_model_defaults(model, &api), &state.models[&model.name]), "model", &api, &model.name)?;
    }
    let mut after = before.clone();
    if snapshot.configured {
        if snapshot.default_model.as_ref().is_some_and(|id| !models.iter().any(|m| &m.name == id)) {
            return Err("The current default model is no longer available. Update the default model first".into());
        }
        let existing_text = cordis_or_existing_text(&paths[0], before[0].1.as_deref())?;
        let settings = render_harness_profiles(existing_text, &harness_base_url(port), models, &mut state)?;
        let updates = vec![AgentFileUpdate { path: paths[0].clone(), after: settings }];
        after[0] = prepare_config_updates("deepseek-harness", &paths[..2], &before[..2].to_vec(), &updates, false)?[0].clone();
    }
    state.models.retain(|_, profile| !profile.is_empty());
    after[2].1 = Some(encode_harness_state(&state)?);
    commit_config("deepseek-harness", &paths, &before, &after, "catalog", snapshot.default_model.clone())?;
    harness_editor_snapshot(home, models, port)
}

async fn with_harness_editor(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
    action: impl FnOnce(&Path, &[AgentModelOption], u16) -> Result<HarnessEditorSnapshot, String>,
) -> Result<HarnessEditorSnapshot, String> {
    let config = gui_config_state.snapshot()?;
    let models = fetch_deepseek_harness_models(&config).await?;
    let home = home_dir(&app)?;
    let _guard = lock_agent_config_files()?;
    action(&home, &models, config.port)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_deepseek_harness_model_catalog_editor(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>,
) -> Result<HarnessEditorSnapshot, String> {
    with_harness_editor(app, gui_config_state, harness_editor_snapshot).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_deepseek_harness_model_catalog_editor(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>, request: HarnessEditorRequest,
) -> Result<HarnessEditorSnapshot, String> {
    with_harness_editor(app, gui_config_state, |home, models, port| save_harness_editor(home, models, port, request)).await
}
