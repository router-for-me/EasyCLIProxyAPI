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
    pub(super) fn model_order(&self) -> &[String] {
        &self.model_order
    }
}

pub(super) const EDITABLE_FIELDS: [&str; 14] = [
    "display_name",
    "description",
    "base_instructions",
    "context_window",
    "max_context_window",
    "effective_context_window_percent",
    "auto_compact_token_limit",
    "default_reasoning_level",
    "supported_reasoning_levels",
    "input_modalities",
    "visibility",
    "supports_parallel_tool_calls",
    "supports_search_tool",
    "multi_agent_version",
];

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

fn validate_review_model(model: Option<&str>) -> Result<(), String> {
    if model.is_some_and(|id| id.is_empty() || id.len() > 4000 || id.trim() != id || id.chars().any(char::is_control)) {
        return Err("Invalid approval model ID".to_string());
    }
    Ok(())
}

fn editable_configuration(model: &Map<String, Value>) -> Map<String, Value> {
    EDITABLE_FIELDS
        .iter()
        .map(|field| {
            (
                field.to_string(),
                model.get(*field).cloned().unwrap_or_else(|| {
                    if *field == "supports_search_tool" {
                        Value::Bool(false)
                    } else if *field == "effective_context_window_percent" {
                        Value::from(95)
                    } else {
                        Value::Null
                    }
                }),
            )
        })
        .collect()
}

fn is_multi_agent_version(value: &str) -> bool {
    value == "disabled"
        || value.strip_prefix('v').is_some_and(|digits| {
            (1..=3).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn validate_configuration(model: &Map<String, Value>) -> Result<(), String> {
    if let Some(value) = model.get("base_instructions") {
        if !value.as_str().is_some_and(|text| !text.trim().is_empty()) {
            return Err("System prompt must be non-empty text".to_string());
        }
    }
    for field in model.keys() {
        if !EDITABLE_FIELDS.contains(&field.as_str()) {
            return Err(format!("Model field {field} cannot be modified"));
        }
    }
    for field in [
        "context_window",
        "max_context_window",
        "auto_compact_token_limit",
    ] {
        if let Some(value) = model.get(field) {
            if field == "auto_compact_token_limit" && value.is_null() {
                continue;
            }
            if !value
                .as_u64()
                .is_some_and(|value| (1..=9_007_199_254_740_991).contains(&value))
            {
                return Err(format!("{field} must be a valid positive integer"));
            }
        }
    }
    if let (Some(context), Some(maximum)) = (
        model.get("context_window").and_then(Value::as_u64),
        model.get("max_context_window").and_then(Value::as_u64),
    ) {
        if maximum < context {
            return Err("Maximum context window cannot be smaller than the context window".to_string());
        }
        if model
            .get("auto_compact_token_limit")
            .and_then(Value::as_u64)
            .is_some_and(|limit| limit > context)
        {
            return Err("Automatic compaction threshold cannot exceed the context window".to_string());
        }
    }
    if let Some(value) = model.get("effective_context_window_percent") {
        if !value
            .as_u64()
            .is_some_and(|value| (1..=100).contains(&value))
        {
            return Err("Effective context percentage must be an integer from 1 to 100".to_string());
        }
    }
    for field in ["display_name", "description"] {
        if let Some(value) = model.get(field) {
            if field == "description" && value.is_null() {
                continue;
            }
            if !value.as_str().is_some_and(|text| {
                text.len() <= 4_000 && (field == "description" || !text.trim().is_empty())
            }) {
                return Err(format!("{field} must be valid text"));
            }
        }
    }
    if let Some(value) = model.get("visibility") {
        if !matches!(value.as_str(), Some("list" | "hide" | "none")) {
            return Err("Invalid model display status".to_string());
        }
    }
    if let Some(value) = model.get("multi_agent_version") {
        if !value.is_null() && !value.as_str().is_some_and(is_multi_agent_version) {
            return Err("Invalid multi-agent version".to_string());
        }
    }
    for field in ["supports_parallel_tool_calls", "supports_search_tool"] {
        if let Some(value) = model.get(field) {
            if !value.is_boolean() {
                return Err(format!("{field} must be a boolean"));
            }
        }
    }
    if let Some(value) = model.get("input_modalities") {
        let modalities = value.as_array().ok_or("Input types must be an array")?;
        let mut seen = HashSet::new();
        if modalities.is_empty()
            || modalities.iter().any(|value| {
                !matches!(value.as_str(), Some("text" | "image")) || !seen.insert(value.as_str())
            })
        {
            return Err("Input types may contain only unique text and image values, with at least one selected".to_string());
        }
    }
    let default = model.get("default_reasoning_level");
    if let Some(value) = default {
        if !value.is_null() && !value.as_str().is_some_and(is_allowed_reasoning_level) {
            return Err("Invalid default reasoning level".to_string());
        }
    }
    if let Some(value) = model.get("supported_reasoning_levels") {
        let levels = value.as_array().ok_or("Reasoning levels must be an array")?;
        let mut seen = HashSet::new();
        for level in levels {
            let effort = level
                .get("effort")
                .and_then(Value::as_str)
                .ok_or("Reasoning level is missing effort")?;
            if !is_allowed_reasoning_level(effort) || !seen.insert(effort) {
                return Err(format!("Invalid or duplicate reasoning level: {effort}"));
            }
            if !level
                .get("description")
                .and_then(Value::as_str)
                .is_some_and(|text| text.len() <= 4_000)
            {
                return Err("Reasoning level description must be valid text".to_string());
            }
        }
        if default
            .and_then(Value::as_str)
            .is_some_and(|effort| !seen.contains(effort))
        {
            return Err("Default reasoning level must be included in the available levels".to_string());
        }
    }
    Ok(())
}

pub(super) fn apply_customizations(
    model: &mut Map<String, Value>,
    customizations: &ModelCustomizations,
) -> Result<(), String> {
    // Codex default must omit even an override inherited from a source template.
    model.remove("auto_review_model_override");
    if let Some(id) = &customizations.default_auto_review_model {
        model.insert("auto_review_model_override".to_string(), Value::String(id.clone()));
    }
    let slug = string_value(model, "slug");
    if let Some(customization) = customizations.models.get(&normalize_id(&slug)) {
        model.extend(customization.clone());
        // Codex clients can prefer the message template over base_instructions.
        // Keep both paths consistent when the user replaces the system prompt.
        if let Some(prompt) = customization.get("base_instructions") {
            let messages = model.entry("model_messages".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if !messages.is_object() {
                *messages = Value::Object(Map::new());
            }
            messages.as_object_mut().unwrap()
                .insert("instructions_template".to_string(), prompt.clone());
        }
        validate_configuration(&editable_configuration(model))
            .map_err(|error| format!("Invalid custom configuration for model {slug}: {error}"))?;
        enable_fast_mode(model);
    }
    Ok(())
}

pub(super) fn snapshot_for_state(
    runtime_models: &[CodexRuntimeModel],
    state: &CatalogState,
) -> Result<CatalogEditorSnapshot, String> {
    let baseline = if runtime_models.is_empty() {
        "{\"models\":[]}".to_string()
    } else {
        prepare_catalog_with_customizations(runtime_models, &state.sources, &Default::default())?
            .json
    };
    let root: Value = serde_json::from_str(&baseline).map_err(|error| error.to_string())?;
    let mut models = Vec::new();
    for value in root["models"]
        .as_array()
        .ok_or("Model catalog is missing a models array")?
    {
        let mut model = value.as_object().cloned().ok_or("Model catalog entry must be an object")?;
        let slug = string_value(&model, "slug");
        let key = normalize_id(&slug);
        let defaults = editable_configuration(&model);
        apply_customizations(&mut model, &state.customizations)?;
        models.push(CatalogEditorModel {
            has_official_template: state.sources.template_for_slug(&slug).is_some(),
            slug,
            context_source: runtime_models
                .iter()
                .find(|runtime| normalize_id(&runtime.slug) == key)
                .map_or("template", |runtime| runtime.context_source),
            customized: state.customizations.models.contains_key(&key),
            configuration: editable_configuration(&model),
            defaults,
        });
    }
    let default_order: Vec<String> = models.iter().map(|model| model.slug.clone()).collect();
    if !state.customizations.model_order.is_empty() {
        let rank: std::collections::HashMap<String, usize> = state
            .customizations
            .model_order
            .iter()
            .enumerate()
            .map(|(index, slug)| (slug.clone(), index))
            .collect();
        models.sort_by_key(|model| {
            rank.get(&normalize_id(&model.slug))
                .copied()
                .unwrap_or(usize::MAX)
        });
    }
    let mut digest = Sha256::new();
    digest.update(baseline.as_bytes());
    digest.update(serde_json::to_vec(&state.customizations).map_err(|error| error.to_string())?);
    Ok(CatalogEditorSnapshot {
        default_auto_review_model: state.customizations.default_auto_review_model.clone(),
        revision: format!("{:x}", digest.finalize()),
        default_order,
        models,
    })
}

pub fn editor_snapshot(
    runtime_models: &[CodexRuntimeModel],
) -> Result<CatalogEditorSnapshot, String> {
    let state = catalog_state()?
        .read()
        .map_err(|_| "Codex model catalog memory lock is poisoned")?;
    snapshot_for_state(runtime_models, &state)
}

fn customizations_from_request(
    snapshot: &CatalogEditorSnapshot,
    request: CatalogEditorRequest,
) -> Result<ModelCustomizations, String> {
    if request.revision != snapshot.revision {
        return Err("CODEX_MODEL_CATALOG_CHANGED".to_string());
    }
    if request.models.len() != snapshot.models.len() {
        return Err("Model list has changed. Reload it before editing".to_string());
    }
    let mut seen = HashSet::new();
    let default_auto_review_model = request.review_model.map_or_else(
        || snapshot.default_auto_review_model.clone(), |selection| selection.model);
    validate_review_model(default_auto_review_model.as_deref())?;
    let mut customizations = ModelCustomizations {
        default_auto_review_model,
        models: BTreeMap::new(),
        model_order: Vec::new(),
    };
    let requested_order: Vec<String> = request
        .models
        .iter()
        .map(|model| normalize_id(&model.slug))
        .collect();
    for requested in request.models {
        let key = normalize_id(&requested.slug);
        let current = snapshot
            .models
            .iter()
            .find(|model| normalize_id(&model.slug) == key)
            .ok_or_else(|| format!("Model {} is no longer in the current list", requested.slug))?;
        if !seen.insert(key.clone()) {
            return Err(format!("Duplicate model {}", requested.slug));
        }
        if requested.configuration.len() != EDITABLE_FIELDS.len() {
            return Err(format!("Model {} has incomplete configuration fields", requested.slug));
        }
        validate_configuration(&requested.configuration)
            .map_err(|error| format!("Model {}: {error}", requested.slug))?;
        let mut changes: Map<String, Value> = requested
            .configuration
            .iter()
            .filter(|(field, value)| current.defaults.get(*field) != Some(*value))
            .map(|(field, value)| (field.clone(), value.clone()))
            .collect();
        for group in [
            &[
                "context_window",
                "max_context_window",
                "auto_compact_token_limit",
                "effective_context_window_percent",
            ][..],
            &["default_reasoning_level", "supported_reasoning_levels"][..],
        ] {
            if group.iter().any(|field| changes.contains_key(*field)) {
                for field in group {
                    changes.insert(field.to_string(), requested.configuration[*field].clone());
                }
            }
        }
        if !changes.is_empty() {
            customizations.models.insert(key, changes);
        }
    }
    if requested_order != snapshot.default_order {
        customizations.model_order = requested_order;
    }
    Ok(customizations)
}

fn decode_customizations(content: &[u8]) -> Result<ModelCustomizations, String> {
    if content.len() > ecpa_runtime::MAX_CODEX_MODEL_CATALOG_BYTES {
        return Err("Codex custom model configuration exceeds the size limit".to_string());
    }
    let saved: SavedCustomizations =
        serde_json::from_slice(content).map_err(|error| error.to_string())?;
    if saved.version != 1 {
        return Err("Unsupported Codex custom model configuration version".to_string());
    }
    let mut normalized = BTreeMap::new();
    for (slug, model) in saved.models {
        let key = normalize_id(&slug);
        if key.is_empty() || normalized.contains_key(&key) {
            return Err("Custom model ID is empty or duplicated".to_string());
        }
        validate_configuration(&model)?;
        normalized.insert(key, model);
    }
    validate_review_model(saved.default_auto_review_model.as_deref())?;
    let model_order = saved
        .model_order
        .iter()
        .map(|slug| normalize_id(slug))
        .filter(|slug| !slug.is_empty())
        .collect();
    Ok(ModelCustomizations {
        default_auto_review_model: saved.default_auto_review_model,
        models: normalized,
        model_order,
    })
}

pub fn load_customizations(path: &Path) -> Result<(), String> {
    let customizations = match std::fs::read(path) {
        Ok(content) => decode_customizations(&content)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(error) => return Err(format!("Failed to read Codex custom model configuration: {error}")),
    };
    let mut state = catalog_state()?
        .write()
        .map_err(|_| "Codex model catalog memory lock is poisoned")?;
    state.customizations = customizations;
    Ok(())
}

fn save_for_state(
    path: &Path,
    runtime_models: &[CodexRuntimeModel],
    request: CatalogEditorRequest,
    state: &mut CatalogState,
) -> Result<CatalogEditorSnapshot, String> {
    let snapshot = snapshot_for_state(runtime_models, state)?;
    let mut customizations = customizations_from_request(&snapshot, request)?;
    // The public catalog can temporarily omit disabled or unavailable models.
    // Editing visible models must not erase the saved settings for those IDs.
    let visible: HashSet<String> = snapshot.models.iter()
        .map(|model| normalize_id(&model.slug))
        .collect();
    for (slug, configuration) in &state.customizations.models {
        if !visible.contains(slug) {
            customizations.models.insert(slug.clone(), configuration.clone());
        }
    }
    let saved = SavedCustomizations {
        version: 1,
        default_auto_review_model: customizations.default_auto_review_model.clone(),
        models: customizations.models.clone(),
        model_order: customizations.model_order.clone(),
    };
    let content = serde_json::to_vec_pretty(&saved).map_err(|error| error.to_string())?;
    if content.len() > ecpa_runtime::MAX_CODEX_MODEL_CATALOG_BYTES {
        return Err("Codex custom model configuration exceeds the size limit".to_string());
    }
    ecpa_runtime::write_bytes_atomically(path, &content)?;
    state.customizations = customizations;
    snapshot_for_state(runtime_models, state)
}

pub fn save_customizations(
    path: &Path,
    runtime_models: &[CodexRuntimeModel],
    request: CatalogEditorRequest,
) -> Result<CatalogEditorSnapshot, String> {
    let mut state = catalog_state()?
        .write()
        .map_err(|_| "Codex model catalog memory lock is poisoned")?;
    save_for_state(path, runtime_models, request, &mut state)
}

#[cfg(test)]
mod tests;
