use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(super) struct ModelCustomizations {
    default_auto_review_model: Option<String>,
    models: BTreeMap<String, Map<String, Value>>,
    model_order: Vec<String>,
}

impl ModelCustomizations {
    pub(super) fn model_order(&self) -> &[String] { &self.model_order }
}

#[derive(Clone, Copy)]
enum DefaultVal { Null, BoolFalse, Int95 }

#[derive(Clone, Copy)]
enum FieldRule {
    NonEmptyPrompt,
    BoundedText { nullable: bool, allow_empty: bool },
    PositiveJsInt { nullable: bool },
    Percent1To100,
    Bool,
    Visibility,
    MultiAgentVersion,
    Modalities,
    DefaultReasoning,
    SupportedReasoning,
}

const FIELD_SPECS: &[(&str, DefaultVal, FieldRule)] = &[
    ("display_name", DefaultVal::Null, FieldRule::BoundedText { nullable: false, allow_empty: false }),
    ("description", DefaultVal::Null, FieldRule::BoundedText { nullable: true, allow_empty: true }),
    ("base_instructions", DefaultVal::Null, FieldRule::NonEmptyPrompt),
    ("context_window", DefaultVal::Null, FieldRule::PositiveJsInt { nullable: false }),
    ("max_context_window", DefaultVal::Null, FieldRule::PositiveJsInt { nullable: false }),
    ("effective_context_window_percent", DefaultVal::Int95, FieldRule::Percent1To100),
    ("auto_compact_token_limit", DefaultVal::Null, FieldRule::PositiveJsInt { nullable: true }),
    ("default_reasoning_level", DefaultVal::Null, FieldRule::DefaultReasoning),
    ("supported_reasoning_levels", DefaultVal::Null, FieldRule::SupportedReasoning),
    ("input_modalities", DefaultVal::Null, FieldRule::Modalities),
    ("visibility", DefaultVal::Null, FieldRule::Visibility),
    ("supports_parallel_tool_calls", DefaultVal::Null, FieldRule::Bool),
    ("supports_search_tool", DefaultVal::BoolFalse, FieldRule::Bool),
    ("multi_agent_version", DefaultVal::Null, FieldRule::MultiAgentVersion),
];

pub(super) fn editable_field_names() -> impl Iterator<Item = &'static str> {
    FIELD_SPECS.iter().map(|&(name, _, _)| name)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedCustomizations {
    version: u32,
    #[serde(default)]
    default_auto_review_model: Option<String>,
    models: BTreeMap<String, Map<String, Value>>,
    #[serde(default)]
    model_order: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEditorSnapshot {
    default_auto_review_model: Option<String>,
    revision: String,
    default_order: Vec<String>,
    models: Vec<CatalogEditorModel>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogEditorModel {
    slug: String,
    has_official_template: bool,
    context_source: &'static str,
    customized: bool,
    configuration: Map<String, Value>,
    defaults: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEditorRequest {
    #[serde(default)]
    review_model: Option<ReviewModelSelection>,
    revision: String,
    models: Vec<CatalogEditorModelRequest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogEditorModelRequest {
    slug: String,
    configuration: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewModelSelection {
    model: Option<String>,
}

fn ensure(ok: bool, msg: impl Into<String>) -> Result<(), String> {
    if ok { Ok(()) } else { Err(msg.into()) }
}

fn validate_review_model(model: Option<&str>) -> Result<(), String> {
    ensure(
        !model.is_some_and(|id| id.is_empty() || id.len() > 4000 || id.trim() != id || id.chars().any(char::is_control)),
        "Invalid approval model ID",
    )
}

fn editable_configuration(model: &Map<String, Value>) -> Map<String, Value> {
    FIELD_SPECS.iter().map(|&(name, default, _)| {
        let val = model.get(name).cloned().unwrap_or_else(|| match default {
            DefaultVal::Null => Value::Null,
            DefaultVal::BoolFalse => Value::Bool(false),
            DefaultVal::Int95 => Value::from(95),
        });
        (name.to_string(), val)
    }).collect()
}

fn is_multi_agent_version(value: &str) -> bool {
    value == "disabled"
        || value.strip_prefix('v').is_some_and(|d| (1..=3).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit()))
}

fn validate_field(name: &str, rule: FieldRule, value: &Value) -> Result<(), String> {
    match rule {
        FieldRule::NonEmptyPrompt => ensure(value.as_str().is_some_and(|t| !t.trim().is_empty()), "System prompt must be non-empty text"),
        FieldRule::BoundedText { nullable, allow_empty } => ensure(
            (nullable && value.is_null()) || value.as_str().is_some_and(|t| t.len() <= 4_000 && (allow_empty || !t.trim().is_empty())),
            format!("{name} must be valid text"),
        ),
        FieldRule::PositiveJsInt { nullable } => ensure(
            (nullable && value.is_null()) || value.as_u64().is_some_and(|v| (1..=9_007_199_254_740_991).contains(&v)),
            format!("{name} must be a valid positive integer"),
        ),
        FieldRule::Percent1To100 => ensure(
            value.as_u64().is_some_and(|v| (1..=100).contains(&v)),
            "Effective context percentage must be an integer from 1 to 100",
        ),
        FieldRule::Bool => ensure(value.is_boolean(), format!("{name} must be a boolean")),
        FieldRule::Visibility => ensure(matches!(value.as_str(), Some("list" | "hide" | "none")), "Invalid model display status"),
        FieldRule::MultiAgentVersion => ensure(value.is_null() || value.as_str().is_some_and(is_multi_agent_version), "Invalid multi-agent version"),
        FieldRule::DefaultReasoning => ensure(value.is_null() || value.as_str().is_some_and(is_allowed_reasoning_level), "Invalid default reasoning level"),
        FieldRule::Modalities => {
            let mods = value.as_array().ok_or("Input types must be an array")?;
            let mut seen = HashSet::new();
            ensure(
                !mods.is_empty() && mods.iter().all(|v| matches!(v.as_str(), Some("text" | "image" | "audio")) && seen.insert(v.as_str())),
                "Input types may contain only unique text, image, and audio values, with at least one selected",
            )
        }
        FieldRule::SupportedReasoning => {
            let levels = value.as_array().ok_or("Reasoning levels must be an array")?;
            let mut seen = HashSet::new();
            for level in levels {
                let effort = level.get("effort").and_then(Value::as_str).ok_or("Reasoning level is missing effort")?;
                ensure(is_allowed_reasoning_level(effort) && seen.insert(effort), format!("Invalid or duplicate reasoning level: {effort}"))?;
                ensure(level.get("description").and_then(Value::as_str).is_some_and(|t| t.len() <= 4_000), "Reasoning level description must be valid text")?;
            }
            Ok(())
        }
    }
}

fn validate_configuration(model: &Map<String, Value>) -> Result<(), String> {
    for (field, value) in model {
        let &(_, _, rule) = FIELD_SPECS
            .iter()
            .find(|&&(name, _, _)| name == field.as_str())
            .ok_or_else(|| format!("Model field {field} cannot be modified"))?;
        validate_field(field, rule, value)?;
    }
    if let (Some(context), Some(maximum)) = (model.get("context_window").and_then(Value::as_u64), model.get("max_context_window").and_then(Value::as_u64)) {
        ensure(maximum >= context, "Maximum context window cannot be smaller than the context window")?;
        ensure(!model.get("auto_compact_token_limit").and_then(Value::as_u64).is_some_and(|l| l > context), "Automatic compaction threshold cannot exceed the context window")?;
    }
    if let (Some(default_effort), Some(levels)) = (model.get("default_reasoning_level").and_then(Value::as_str), model.get("supported_reasoning_levels").and_then(Value::as_array)) {
        ensure(levels.iter().any(|l| l.get("effort").and_then(Value::as_str) == Some(default_effort)), "Default reasoning level must be included in the available levels")?;
    }
    Ok(())
}

pub(super) fn apply_customizations(model: &mut Map<String, Value>, customizations: &ModelCustomizations) -> Result<(), String> {
    model.remove("auto_review_model_override");
    if let Some(id) = &customizations.default_auto_review_model {
        model.insert("auto_review_model_override".into(), Value::String(id.clone()));
    }
    let slug = string_value(model, "slug");
    if let Some(customization) = customizations.models.get(&normalize_id(&slug)) {
        model.extend(customization.clone());
        if let Some(prompt) = customization.get("base_instructions") {
            let messages = model.entry("model_messages").or_insert_with(|| Value::Object(Map::new()));
            if !messages.is_object() { *messages = Value::Object(Map::new()); }
            messages.as_object_mut().unwrap().insert("instructions_template".into(), prompt.clone());
        }
        validate_configuration(&editable_configuration(model))
            .map_err(|e| format!("Invalid custom configuration for model {slug}: {e}"))?;
        enable_fast_mode(model);
    }
    Ok(())
}

pub(super) fn snapshot_for_state(runtime_models: &[CodexRuntimeModel], state: &CatalogState) -> Result<CatalogEditorSnapshot, String> {
    let baseline = if runtime_models.is_empty() {
        "{\"models\":[]}".to_string()
    } else {
        prepare_catalog_with_customizations(runtime_models, &state.sources, &Default::default())?.json
    };
    let root: Value = serde_json::from_str(&baseline).map_err(|e| e.to_string())?;
    let mut ctx_sources: HashMap<String, &'static str> = HashMap::with_capacity(runtime_models.len());
    for r in runtime_models { ctx_sources.entry(normalize_id(&r.slug)).or_insert(r.context_source); }

    let raw = root["models"].as_array().ok_or("Model catalog is missing a models array")?;
    let mut models = Vec::with_capacity(raw.len());
    for value in raw {
        let mut model = value.as_object().cloned().ok_or("Model catalog entry must be an object")?;
        let slug = string_value(&model, "slug");
        let key = normalize_id(&slug);
        let defaults = editable_configuration(&model);
        apply_customizations(&mut model, &state.customizations)?;
        models.push(CatalogEditorModel {
            has_official_template: state.sources.template_for_slug(&slug).is_some(),
            context_source: ctx_sources.get(&key).copied().unwrap_or("template"),
            customized: state.customizations.models.contains_key(&key),
            configuration: editable_configuration(&model),
            defaults,
            slug,
        });
    }
    let default_order: Vec<String> = models.iter().map(|m| m.slug.clone()).collect();
    sort_by_model_order(&mut models, state.customizations.model_order(), |m| &m.slug);
    let mut digest = Sha256::new();
    digest.update(baseline.as_bytes());
    digest.update(serde_json::to_vec(&state.customizations).map_err(|e| e.to_string())?);
    Ok(CatalogEditorSnapshot {
        default_auto_review_model: state.customizations.default_auto_review_model.clone(),
        revision: format!("{:x}", digest.finalize()),
        default_order,
        models,
    })
}

pub fn editor_snapshot(runtime_models: &[CodexRuntimeModel]) -> Result<CatalogEditorSnapshot, String> {
    snapshot_for_state(runtime_models, &*read_state()?)
}

const COUPLED_GROUPS: &[&[&str]] = &[
    &["context_window", "max_context_window", "auto_compact_token_limit", "effective_context_window_percent"],
    &["default_reasoning_level", "supported_reasoning_levels"],
];

fn customizations_from_request(snapshot: &CatalogEditorSnapshot, request: CatalogEditorRequest) -> Result<ModelCustomizations, String> {
    ensure(request.revision == snapshot.revision, "CODEX_MODEL_CATALOG_CHANGED")?;
    ensure(request.models.len() == snapshot.models.len(), "Model list has changed. Reload it before editing")?;
    let default_auto_review_model = request.review_model.map_or_else(|| snapshot.default_auto_review_model.clone(), |s| s.model);
    validate_review_model(default_auto_review_model.as_deref())?;

    let by_key: HashMap<String, &CatalogEditorModel> = snapshot.models.iter().map(|m| (normalize_id(&m.slug), m)).collect();
    let requested_order: Vec<String> = request.models.iter().map(|m| normalize_id(&m.slug)).collect();
    let (mut seen, mut models) = (HashSet::with_capacity(request.models.len()), BTreeMap::new());
    for req in request.models {
        let key = normalize_id(&req.slug);
        let current = by_key.get(&key).copied().ok_or_else(|| format!("Model {} is no longer in the current list", req.slug))?;
        ensure(seen.insert(key.clone()), format!("Duplicate model {}", req.slug))?;
        ensure(req.configuration.len() == FIELD_SPECS.len(), format!("Model {} has incomplete configuration fields", req.slug))?;
        validate_configuration(&req.configuration).map_err(|e| format!("Model {}: {e}", req.slug))?;
        let mut changes: Map<String, Value> = req.configuration.iter()
            .filter(|(f, v)| current.defaults.get(*f) != Some(*v))
            .map(|(f, v)| (f.clone(), v.clone())).collect();
        for group in COUPLED_GROUPS {
            if group.iter().any(|f| changes.contains_key(*f)) {
                for &f in *group { changes.insert(f.into(), req.configuration[f].clone()); }
            }
        }
        if !changes.is_empty() { models.insert(key, changes); }
    }
    let is_default_order = requested_order.len() == snapshot.default_order.len()
        && requested_order
            .iter()
            .zip(&snapshot.default_order)
            .all(|(req, def)| req == &normalize_id(def));
    let model_order = if is_default_order { Vec::new() } else { requested_order };
    Ok(ModelCustomizations { default_auto_review_model, models, model_order })
}

fn decode_customizations(content: &[u8]) -> Result<ModelCustomizations, String> {
    ensure(content.len() <= ecpa_runtime::MAX_CODEX_MODEL_CATALOG_BYTES, "Codex custom model configuration exceeds the size limit")?;
    let saved: SavedCustomizations = serde_json::from_slice(content).map_err(|e| e.to_string())?;
    ensure(saved.version == 1, "Unsupported Codex custom model configuration version")?;
    let mut normalized = BTreeMap::new();
    for (slug, model) in saved.models {
        let key = normalize_id(&slug);
        ensure(!key.is_empty() && !normalized.contains_key(&key), "Custom model ID is empty or duplicated")?;
        validate_configuration(&model)?;
        normalized.insert(key, model);
    }
    validate_review_model(saved.default_auto_review_model.as_deref())?;
    let model_order = saved.model_order.iter().map(|s| normalize_id(s)).filter(|s| !s.is_empty()).collect();
    Ok(ModelCustomizations { default_auto_review_model: saved.default_auto_review_model, models: normalized, model_order })
}

pub fn load_customizations(path: &Path) -> Result<(), String> {
    let customizations = match std::fs::read(path) {
        Ok(content) => decode_customizations(&content)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(format!("Failed to read Codex custom model configuration: {e}")),
    };
    write_state()?.customizations = customizations;
    Ok(())
}

fn save_for_state(
    path: &Path, runtime_models: &[CodexRuntimeModel], request: CatalogEditorRequest, state: &mut CatalogState,
) -> Result<CatalogEditorSnapshot, String> {
    let snapshot = snapshot_for_state(runtime_models, state)?;
    let mut customizations = customizations_from_request(&snapshot, request)?;
    let visible: HashSet<String> = snapshot.models.iter().map(|m| normalize_id(&m.slug)).collect();
    for (slug, cfg) in &state.customizations.models {
        if !visible.contains(slug) { customizations.models.insert(slug.clone(), cfg.clone()); }
    }
    let saved = SavedCustomizations {
        version: 1,
        default_auto_review_model: customizations.default_auto_review_model.clone(),
        models: customizations.models.clone(),
        model_order: customizations.model_order.clone(),
    };
    let content = serde_json::to_vec_pretty(&saved).map_err(|e| e.to_string())?;
    ensure(content.len() <= ecpa_runtime::MAX_CODEX_MODEL_CATALOG_BYTES, "Codex custom model configuration exceeds the size limit")?;
    ecpa_runtime::write_bytes_atomically(path, &content)?;
    state.customizations = customizations;
    snapshot_for_state(runtime_models, state)
}

pub fn save_customizations(
    path: &Path, runtime_models: &[CodexRuntimeModel], request: CatalogEditorRequest,
) -> Result<CatalogEditorSnapshot, String> {
    save_for_state(path, runtime_models, request, &mut *write_state()?)
}

#[cfg(test)]
mod tests;
