use ecpa_runtime::AgentModelOption;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};

mod customizations;
mod runtime_context;
pub use customizations::{
    editor_snapshot, load_customizations, save_customizations, CatalogEditorRequest,
    CatalogEditorSnapshot,
};
pub use runtime_context::apply_configured_context_limits;

const MODEL_CATALOG_JSON: &str = include_str!("../../../resources/codex_models/model-catalog.json");
const FALLBACK_MODEL_JSON: &str = include_str!("../../../resources/codex_models/fallback-model.json");

static CATALOG_STATE: OnceLock<Result<RwLock<CatalogState>, String>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexRuntimeModel {
    pub slug: String,
    display_name: Option<String>,
    description: Option<String>,
    context_window: Option<u64>,
    max_context_window: Option<u64>,
    context_source: &'static str,
    input_modalities: Option<Vec<String>>,
    default_reasoning_level: Option<String>,
    reasoning_levels: Option<Vec<String>>,
    hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCodexCatalog {
    pub models: Vec<AgentModelOption>,
    pub json: String,
}

#[derive(Clone, Debug)]
struct CatalogSources {
    revision: u64,
    fallback: Map<String, Value>,
    templates: HashMap<String, Template>,
    max_template_priority: i64,
}

impl CatalogSources {
    fn template_for_slug(&self, slug: &str) -> Option<&Template> {
        let key = normalize_id(slug);
        // Keep the public routing ID intact; strip slash-delimited prefixes only
        // for template lookup, preferring the most specific exact match.
        std::iter::once(key.as_str())
            .chain(key.match_indices('/').map(|(index, _)| &key[index + 1..]))
            .find_map(|candidate| self.templates.get(candidate))
    }
}

#[derive(Clone, Debug)]
struct CatalogState {
    sources: CatalogSources,
    json: String,
    customizations: customizations::ModelCustomizations,
}

impl CatalogState {
    fn activate(&mut self, catalog_json: &str, sources: CatalogSources) -> bool {
        if sources.revision < self.sources.revision || self.json == catalog_json {
            return false;
        }
        self.sources = sources;
        self.json = catalog_json.to_string();
        true
    }
}

#[derive(Clone, Debug)]
struct Template {
    value: Map<String, Value>,
    order: usize,
}

#[derive(Clone, Debug)]
struct CatalogEntry {
    value: Map<String, Value>,
    template_order: Option<usize>,
}

pub fn validate_embedded_catalog() -> Result<(), String> {
    catalog_state().map(|_| ())
}

pub fn is_managed_model_field(field: &str) -> bool {
    static FIELDS: OnceLock<HashSet<String>> = OnceLock::new();
    FIELDS
        .get_or_init(|| {
            let sources = parse_sources(MODEL_CATALOG_JSON)
                .expect("embedded Codex model catalog must be valid");
            sources
                .fallback
                .keys()
                .chain(
                    sources
                        .templates
                        .values()
                        .flat_map(|template| template.value.keys()),
                )
                .map(String::as_str)
                .chain(customizations::EDITABLE_FIELDS)
                .map(str::to_string)
                .collect()
        })
        .contains(field)
}

pub fn activate_catalog_json(catalog_json: &str) -> Result<bool, String> {
    let parsed = parse_sources(catalog_json)?;
    let mut state = catalog_state()?
        .write()
        .map_err(|_| "Codex model catalog memory lock is poisoned".to_string())?;
    Ok(state.activate(catalog_json, parsed))
}

pub fn reset_to_embedded_catalog() -> Result<bool, String> {
    let parsed = parse_sources(MODEL_CATALOG_JSON)?;
    let mut state = catalog_state()?
        .write()
        .map_err(|_| "Codex model catalog memory lock is poisoned".to_string())?;
    if state.json == MODEL_CATALOG_JSON {
        return Ok(false);
    }
    state.sources = parsed;
    state.json = MODEL_CATALOG_JSON.to_string();
    Ok(true)
}

pub fn validate_catalog_json(catalog_json: &str) -> Result<u64, String> {
    parse_sources(catalog_json).map(|sources| sources.revision)
}

pub fn current_catalog_revision() -> Result<u64, String> {
    let state = catalog_state()?
        .read()
        .map_err(|_| "Codex model catalog memory lock is poisoned".to_string())?;
    Ok(state.sources.revision)
}

pub fn current_catalog_json() -> Result<String, String> {
    let state = catalog_state()?
        .read()
        .map_err(|_| "Codex model catalog memory lock is poisoned".to_string())?;
    Ok(state.json.clone())
}

pub fn parse_public_models(payload: &Value) -> Result<Vec<CodexRuntimeModel>, String> {
    let values = payload.get("data").and_then(Value::as_array)
        .ok_or("Public model list response is missing a data array")?;
    let mut entries = Vec::with_capacity(values.len());
    for value in values {
        let id = value.get("id").and_then(Value::as_str).map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or("Public model list entry is missing a model ID")?;
        let mut entry = value.as_object().cloned().unwrap_or_default();
        entry.insert("slug".into(), Value::String(id.to_string()));
        // Public IDs are already resolved by the core. Never reinterpret them
        // using configuration mapping fields or generate additional IDs.
        entry.remove("alias");
        entry.remove("fork");
        entries.push(Value::Object(entry));
    }
    parse_runtime_models(&serde_json::json!({"data": entries}))
}

pub fn parse_runtime_models(payload: &Value) -> Result<Vec<CodexRuntimeModel>, String> {
    let values = payload
        .get("models")
        .and_then(Value::as_array)
        .or_else(|| payload.get("data").and_then(Value::as_array))
        .or_else(|| payload.as_array())
        .ok_or_else(|| "Codex model list response is missing a models or data array".to_string())?;

    let mut seen = HashSet::with_capacity(values.len());
    let mut models = Vec::with_capacity(values.len());
    for value in values {
        let slug = if let Some(value) = value.as_str() {
            value.trim()
        } else {
            ["slug", "id", "name", "model", "value"]
                .into_iter()
                .filter_map(|key| value.get(key).and_then(Value::as_str).map(str::trim))
                .find(|value| !value.is_empty())
                .unwrap_or_default()
        };
        if slug.is_empty() {
            continue;
        }

        let display_name = optional_string(value, &["display_name", "displayName"]);
        let model_alias =
            optional_string(value, &["alias"]).filter(|alias| !alias.eq_ignore_ascii_case(slug));
        let keep_original = value.get("fork").and_then(Value::as_bool).unwrap_or(false);
        let description = optional_string(value, &["description"]);
        let context_window = positive_u64_field(
            value,
            &[
                "context_window",
                "contextWindow",
                "context_length",
                "contextLength",
            ],
        );
        let max_context_window = positive_u64_field(
            value,
            &[
                "max_context_window",
                "maxContextWindow",
                "max_context_length",
                "maxContextLength",
            ],
        );
        let input_modalities = parse_modalities(value);
        let default_reasoning_level =
            optional_string(value, &["default_reasoning_level", "defaultReasoningLevel"])
                .map(|value| value.to_ascii_lowercase())
                .filter(|value| is_allowed_reasoning_level(value));
        let reasoning_levels = parse_reasoning_levels(value);
        let hidden = optional_string(value, &["visibility"])
            .is_some_and(|value| value.eq_ignore_ascii_case("hide"));

        let make_runtime_model = |slug: &str, display_name: Option<String>| CodexRuntimeModel {
            slug: slug.to_string(),
            display_name,
            description: description.clone(),
            context_window,
            max_context_window,
            context_source: if context_window.or(max_context_window).is_some() {
                "client"
            } else {
                "template"
            },
            input_modalities: input_modalities.clone(),
            default_reasoning_level: default_reasoning_level.clone(),
            reasoning_levels: reasoning_levels.clone(),
            hidden,
        };

        if let Some(model_alias) = model_alias {
            if keep_original && seen.insert(normalize_id(slug)) {
                models.push(make_runtime_model(slug, display_name));
            }
            if seen.insert(normalize_id(&model_alias)) {
                models.push(make_runtime_model(&model_alias, None));
            }
        } else if seen.insert(normalize_id(slug)) {
            models.push(make_runtime_model(slug, display_name));
        }
    }
    if !values.is_empty() && models.is_empty() {
        return Err("Codex model list response contains no valid model ID".to_string());
    }
    Ok(models)
}

pub fn visible_agent_model_options(runtime_models: &[CodexRuntimeModel]) -> Vec<AgentModelOption> {
    runtime_models
        .iter()
        .filter(|model| !model.hidden)
        .map(|model| AgentModelOption {
            name: model.slug.clone(),
            alias: model
                .display_name
                .clone()
                .filter(|name| !name.eq_ignore_ascii_case(&model.slug)),
            is_alias: false,
            context_window: model.context_window.or(model.max_context_window),
            input_modalities: model.input_modalities.clone(),
            harness_metadata: None,
            reasoning_levels: Vec::new(),
        })
        .collect()
}

pub fn merge_runtime_context_windows(
    models: &mut [AgentModelOption],
    runtime_models: &[CodexRuntimeModel],
) {
    for model in models {
        let Some(runtime_model) = runtime_models
            .iter()
            .find(|runtime_model| runtime_model.slug.eq_ignore_ascii_case(&model.name))
        else {
            continue;
        };
        if let Some(context_window) = runtime_model
            .context_window
            .or(runtime_model.max_context_window)
        {
            model.context_window = Some(context_window);
        }
    }
}

pub fn merge_runtime_reasoning_levels(
    models: &mut [AgentModelOption],
    runtime_models: &[CodexRuntimeModel],
) {
    for model in models {
        if let Some(runtime) = runtime_models.iter()
            .find(|runtime| runtime.slug.eq_ignore_ascii_case(&model.name))
        {
            model.reasoning_levels = runtime.reasoning_levels.clone().unwrap_or_default();
        }
    }
}

#[doc(hidden)]
pub fn merge_zcode_reasoning_levels(
    models: &mut [AgentModelOption],
    runtime_models: &[CodexRuntimeModel],
) {
    merge_runtime_reasoning_levels(models, runtime_models);
}

/// The Codex client catalog clones its default template onto every model it does
/// not know, so custom openai-compatibility providers inherit this context window
/// instead of their real limit.
pub const CPA_RUNTIME_CONTEXT_PLACEHOLDER: u64 = 500_000;

/// Replaces unknown context windows with authoritative values imported from the
/// external model capability catalogs.
pub fn merge_external_model_capabilities(models: &mut [AgentModelOption]) {
    let capabilities = crate::load_model_capabilities_snapshot();
    if capabilities.is_empty() {
        return;
    }
    apply_model_capabilities(models, &capabilities);
}

pub fn apply_model_capabilities(
    models: &mut [AgentModelOption],
    capabilities: &[crate::ModelCapabilities],
) {
    for model in models.iter_mut() {
        let unknown = model
            .context_window
            .is_none_or(|context_window| context_window == CPA_RUNTIME_CONTEXT_PLACEHOLDER);
        if !unknown {
            continue;
        }
        let Some(capabilities) = crate::find_model_capabilities(capabilities, &model.name)
        else {
            continue;
        };
        if let Some(context_window) = capabilities.context_window {
            model.context_window = Some(context_window);
        }
        if model.input_modalities.is_none() && !capabilities.input_modalities.is_empty() {
            model.input_modalities = Some(capabilities.input_modalities.clone());
        }
    }
}

/// Fills metadata gaps in the public model list from the Codex client catalog
/// served by the core (`/v1/models?client_version=`).
///
/// The public `/v1/models` list only carries IDs for OAuth-backed models, so
/// without this merge every non-template model (Antigravity, Claude, Gemini,
/// Kimi, ...) is written to Codex with the fallback context window and
/// reasoning levels. Public IDs stay authoritative; the client catalog only
/// supplies the missing context window, modalities and reasoning metadata for
/// a slug that exists in both lists.
pub fn merge_codex_client_metadata(
    public_models: &mut [CodexRuntimeModel],
    client_models: &[CodexRuntimeModel],
) {
    if client_models.is_empty() {
        return;
    }
    let by_slug = client_models
        .iter()
        .map(|model| (normalize_id(&model.slug), model))
        .collect::<HashMap<_, _>>();
    for model in public_models {
        let Some(client) = by_slug.get(&normalize_id(&model.slug)) else {
            continue;
        };
        if model.context_window.or(model.max_context_window).is_none() {
            if let Some(context_window) = client.context_window.or(client.max_context_window) {
                model.context_window = Some(context_window);
                model.max_context_window = Some(
                    client
                        .max_context_window
                        .unwrap_or(context_window)
                        .max(context_window),
                );
                model.context_source = "client";
            }
        }
        if model.description.is_none() {
            model.description = client.description.clone();
        }
        if model.input_modalities.is_none() {
            model.input_modalities = client.input_modalities.clone();
        }
        if model.reasoning_levels.is_none() {
            model.reasoning_levels = client.reasoning_levels.clone();
        }
        if model.default_reasoning_level.is_none() {
            model.default_reasoning_level = client.default_reasoning_level.clone();
        }
    }
}

pub fn prepare_catalog(
    runtime_models: &[CodexRuntimeModel],
) -> Result<PreparedCodexCatalog, String> {
    let state = catalog_state()?
        .read()
        .map_err(|_| "Codex model catalog memory lock is poisoned".to_string())?;
    prepare_catalog_with_customizations(runtime_models, &state.sources, &state.customizations)
}

fn catalog_state() -> Result<&'static RwLock<CatalogState>, String> {
    CATALOG_STATE
        .get_or_init(|| {
            parse_sources(MODEL_CATALOG_JSON).map(|sources| {
                RwLock::new(CatalogState {
                    sources,
                    json: MODEL_CATALOG_JSON.to_string(),
                    customizations: Default::default(),
                })
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn parse_sources(catalog_json: &str) -> Result<CatalogSources, String> {
    let fallback = parse_fallback_model(FALLBACK_MODEL_JSON)?;
    parse_catalog_sources(catalog_json, fallback)
}

fn parse_fallback_model(fallback_json: &str) -> Result<Map<String, Value>, String> {
    let fallback: Value = serde_json::from_str(fallback_json)
        .map_err(|error| format!("Failed to parse bundled fallback-model.json: {error}"))?;
    let fallback = fallback
        .as_object()
        .cloned()
        .ok_or_else(|| "Bundled fallback-model.json root must be an object".to_string())?;
    validate_model(&fallback, "fallback-model.json", false)?;
    Ok(fallback)
}

fn parse_catalog_sources(
    catalog_json: &str,
    fallback: Map<String, Value>,
) -> Result<CatalogSources, String> {
    let root: Value = serde_json::from_str(catalog_json)
        .map_err(|error| format!("Failed to parse bundled model-catalog.json: {error}"))?;
    let root = root
        .as_object()
        .ok_or_else(|| "Bundled model-catalog.json root must be an object".to_string())?;

    let revision = match root.get("catalog_revision") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| "Codex model catalog catalog_revision must be a non-negative integer".to_string())?,
        None => 0,
    };

    let values = root
        .get("models")
        .and_then(Value::as_array)
        .filter(|models| !models.is_empty())
        .ok_or_else(|| "Bundled model-catalog.json must contain a non-empty models array".to_string())?;
    let mut templates = HashMap::with_capacity(values.len());
    let mut max_template_priority = 0;
    for (order, value) in values.iter().enumerate() {
        let model = value
            .as_object()
            .cloned()
            .ok_or_else(|| format!("Model {} in bundled model-catalog.json must be an object", order + 1))?;
        validate_model(&model, &format!("Official template {}", order + 1), true)?;
        let slug = string_value(&model, "slug");
        let key = normalize_id(&slug);
        if templates.contains_key(&key) {
            return Err(format!(
                "Bundled model-catalog.json contains duplicate model slugs differing only by case: {slug}"
            ));
        }
        max_template_priority = max_template_priority.max(priority_value(&model));
        templates.insert(
            key,
            Template {
                value: model,
                order,
            },
        );
    }

    Ok(CatalogSources {
        revision,
        fallback,
        templates,
        max_template_priority,
    })
}

#[cfg(test)]
fn parse_combined_sources_for_test(catalog_json: &str) -> Result<CatalogSources, String> {
    let mut root: Value = serde_json::from_str(catalog_json)
        .map_err(|error| format!("Failed to parse test model-catalog.json: {error}"))?;
    let fallback = root
        .as_object_mut()
        .and_then(|root| root.remove("fallback_model"))
        .and_then(|fallback| fallback.as_object().cloned())
        .ok_or_else(|| "Test model-catalog.json is missing a fallback_model object".to_string())?;
    validate_model(&fallback, "Test fallback_model", false)?;
    parse_catalog_sources(&root.to_string(), fallback)
}

fn validate_model(
    model: &Map<String, Value>,
    label: &str,
    require_slug: bool,
) -> Result<(), String> {
    if require_slug && string_value(model, "slug").is_empty() {
        return Err(format!("The slug of {label} in bundled model-catalog.json cannot be empty"));
    }
    if string_value(model, "base_instructions").is_empty() {
        return Err(format!(
            "The base_instructions of {label} in bundled model-catalog.json cannot be empty"
        ));
    }
    validate_required_codex_fields(model, label)?;
    let context_window = positive_u64_value(model.get("context_window"))
        .ok_or_else(|| format!("The context_window of {label} in bundled model-catalog.json must be positive"))?;
    let max_context_window =
        positive_u64_value(model.get("max_context_window")).ok_or_else(|| {
            format!("The max_context_window of {label} in bundled model-catalog.json must be positive")
        })?;
    if max_context_window < context_window {
        return Err(format!(
            "The max_context_window of {label} in bundled model-catalog.json cannot be less than context_window"
        ));
    }
    Ok(())
}

fn validate_required_codex_fields(model: &Map<String, Value>, label: &str) -> Result<(), String> {
    for field in ["display_name", "shell_type", "visibility"] {
        if string_value(model, field).is_empty() {
            return Err(format!(
                "Required field {field} of Codex model {label} must be a non-empty string"
            ));
        }
    }
    for field in ["supported_reasoning_levels", "experimental_supported_tools"] {
        if !model.get(field).is_some_and(Value::is_array) {
            return Err(format!("Required field {field} of Codex model {label} must be an array"));
        }
    }
    for field in [
        "supported_in_api",
        "support_verbosity",
        "supports_parallel_tool_calls",
    ] {
        if !model.get(field).is_some_and(Value::is_boolean) {
            return Err(format!(
                "Required field {field} of Codex model {label} must be a boolean"
            ));
        }
    }
    if !model
        .get("priority")
        .is_some_and(|value| value.as_i64().is_some() || value.as_u64().is_some())
    {
        return Err(format!("Required field priority of Codex model {label} must be an integer"));
    }
    if !model
        .get("default_reasoning_summary")
        .is_some_and(Value::is_string)
    {
        return Err(format!(
            "Required field default_reasoning_summary of Codex model {label} must be a string"
        ));
    }
    let truncation = model
        .get("truncation_policy")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("Codex model {label} is missing a truncation_policy object"))?;
    if string_value(truncation, "mode").is_empty()
        || !truncation
            .get("limit")
            .is_some_and(|value| value.as_i64().is_some() || value.as_u64().is_some())
    {
        return Err(format!("Invalid truncation_policy for Codex model {label}"));
    }
    Ok(())
}

#[cfg(test)]
fn prepare_catalog_with_sources(
    runtime_models: &[CodexRuntimeModel],
    sources: &CatalogSources,
) -> Result<PreparedCodexCatalog, String> {
    prepare_catalog_with_customizations(runtime_models, sources, &Default::default())
}

fn prepare_catalog_with_customizations(
    runtime_models: &[CodexRuntimeModel],
    sources: &CatalogSources,
    customizations: &customizations::ModelCustomizations,
) -> Result<PreparedCodexCatalog, String> {
    if runtime_models.is_empty() {
        return Err("CPA currently has no models that can be written to Codex".to_string());
    }

    let mut entries = Vec::with_capacity(runtime_models.len());
    for runtime in runtime_models {
        let key = normalize_id(&runtime.slug);
        if key.is_empty() {
            continue;
        }
        if let Some(template) = sources.template_for_slug(&runtime.slug) {
            let mut value = template.value.clone();
            value.insert("slug".to_string(), Value::String(runtime.slug.clone()));
            value.insert(
                "display_name".to_string(),
                Value::String(runtime.slug.clone()),
            );
            apply_runtime_context_windows(&mut value, runtime);
            enable_fast_mode(&mut value);
            entries.push(CatalogEntry {
                value,
                template_order: Some(template.order),
            });
        } else {
            let mut value = sources.fallback.clone();
            normalize_fallback_model(&mut value);
            apply_runtime_metadata(&mut value, runtime);
            disable_fallback_capabilities(&mut value);
            enable_fast_mode(&mut value);
            entries.push(CatalogEntry {
                value,
                template_order: None,
            });
        }
    }
    if entries.is_empty() {
        return Err("CPA currently has no valid Codex model ID".to_string());
    }

    for entry in &mut entries {
        entry.value.insert("supports_parallel_tool_calls".to_string(), Value::Bool(true));
        customizations::apply_customizations(&mut entry.value, customizations)?;
    }

    for entry in &entries {
        let slug = string_value(&entry.value, "slug");
        validate_required_codex_fields(&entry.value, &slug)?;
    }

    let mut fallback_indexes = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.template_order.is_none())
        .map(|(index, entry)| {
            (
                index,
                string_value(&entry.value, "display_name").to_ascii_lowercase(),
                string_value(&entry.value, "slug").to_ascii_lowercase(),
            )
        })
        .collect::<Vec<_>>();
    fallback_indexes.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.2.cmp(&right.2)));
    for (rank, (index, _, _)) in fallback_indexes.into_iter().enumerate() {
        entries[index].value.insert(
            "priority".to_string(),
            Value::Number((sources.max_template_priority + 100 * (rank as i64 + 1)).into()),
        );
    }

    entries.sort_by(
        |left, right| match (left.template_order, right.template_order) {
            (Some(left_order), Some(right_order)) => priority_value(&left.value)
                .cmp(&priority_value(&right.value))
                .then_with(|| left_order.cmp(&right_order)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => priority_value(&left.value).cmp(&priority_value(&right.value)),
        },
    );

    if !customizations.model_order().is_empty() {
        let rank: std::collections::HashMap<String, usize> = customizations
            .model_order()
            .iter()
            .enumerate()
            .map(|(index, slug)| (slug.clone(), index))
            .collect();
        entries.sort_by_key(|entry| {
            rank.get(&normalize_id(&string_value(&entry.value, "slug")))
                .copied()
                .unwrap_or(usize::MAX)
        });
        for (position, entry) in entries.iter_mut().enumerate() {
            entry.value.insert(
                "priority".to_string(),
                Value::Number((position as i64 + 1).into()),
            );
        }
    }

    let models = entries
        .iter()
        .map(|entry| AgentModelOption {
            input_modalities: None,
            reasoning_levels: Vec::new(),
            harness_metadata: None,
            name: string_value(&entry.value, "slug"),
            alias: optional_map_string(&entry.value, "display_name").filter(|display| {
                !display.eq_ignore_ascii_case(&string_value(&entry.value, "slug"))
            }),
            is_alias: false,
            context_window: positive_u64_value(entry.value.get("context_window")),
        })
        .collect::<Vec<_>>();
    let values = entries
        .into_iter()
        .map(|entry| Value::Object(entry.value))
        .collect::<Vec<_>>();
    let mut json = serde_json::to_string_pretty(&serde_json::json!({ "models": values }))
        .map_err(|error| format!("Failed to generate Codex model catalog: {error}"))?;
    json.push('\n');
    Ok(PreparedCodexCatalog { models, json })
}

fn normalize_fallback_model(model: &mut Map<String, Value>) {
    if matches!(
        string_value(model, "shell_type").as_str(),
        "default" | "local" | "shell_command"
    ) {
        model.insert(
            "shell_type".to_string(),
            Value::String("unified_exec".to_string()),
        );
    }
    for field in [
        "include_skills_usage_instructions",
        "include_plugin_usage_instructions",
        "include_apps_usage_instructions",
        "node_repl_auto_review_required",
        "node_repl_disabled",
        "supports_image_detail_original",
    ] {
        model.entry(field.to_string()).or_insert(Value::Bool(false));
    }
    for field in [
        "guardian",
        "auto_review_model_override",
        "model_specialty",
        "tool_mode",
        "multi_agent_version",
        "multi_agent_reasoning_effort",
    ] {
        model.entry(field.to_string()).or_insert(Value::Null);
    }
    let base_instructions = model
        .get("base_instructions")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let messages = model
        .entry("model_messages".to_string())
        .or_insert(Value::Null);
    if !messages.is_object() {
        *messages = Value::Object(Map::new());
    }
    if let Some(messages) = messages.as_object_mut() {
        if !messages
            .get("instructions_template")
            .is_some_and(Value::is_string)
        {
            messages.insert(
                "instructions_template".to_string(),
                Value::String(base_instructions),
            );
        }
        for field in [
            "persistent_instructions",
            "tools",
            "instructions_variables",
            "approvals",
            "collaboration_modes",
            "auto_review",
            "permissions",
            "multi_agent",
            "token_budget",
            "confirmation_policies",
            "guardian_v2",
        ] {
            messages.entry(field.to_string()).or_insert(Value::Null);
        }
    }
}

fn apply_runtime_context_windows(model: &mut Map<String, Value>, runtime: &CodexRuntimeModel) {
    if let Some(context_window) = runtime.context_window.or(runtime.max_context_window) {
        let max_context_window = runtime
            .max_context_window
            .unwrap_or(context_window)
            .max(context_window);
        model.insert(
            "context_window".to_string(),
            Value::Number(context_window.into()),
        );
        model.insert(
            "max_context_window".to_string(),
            Value::Number(max_context_window.into()),
        );
    }
}

fn apply_runtime_metadata(model: &mut Map<String, Value>, runtime: &CodexRuntimeModel) {
    model.insert("slug".to_string(), Value::String(runtime.slug.clone()));
    model.insert(
        "display_name".to_string(),
        Value::String(runtime.slug.clone()),
    );
    model.insert("visibility".to_string(), Value::String("list".to_string()));
    if let Some(description) = runtime.description.as_ref() {
        model.insert(
            "description".to_string(),
            Value::String(description.clone()),
        );
    }

    apply_runtime_context_windows(model, runtime);

    if let Some(modalities) = runtime.input_modalities.as_ref() {
        model.insert(
            "input_modalities".to_string(),
            Value::Array(modalities.iter().cloned().map(Value::String).collect()),
        );
    }

    apply_runtime_reasoning_levels(model, runtime);

    if runtime.hidden {
        model.insert("visibility".to_string(), Value::String("hide".to_string()));
    }
}

/// Restricts the fallback reasoning levels to the ones the core reports for the
/// model. Levels missing from the fallback template are never added, so an
/// untrusted runtime cannot grant capabilities; it can only narrow them. A
/// default level outside a non-empty narrowed list is replaced by the first
/// kept level. An explicit empty list or empty intersection clears the default.
fn apply_runtime_reasoning_levels(model: &mut Map<String, Value>, runtime: &CodexRuntimeModel) {
    let Some(levels) = runtime.reasoning_levels.as_ref() else {
        return;
    };
    let supported = model
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|level| {
            level
                .get("effort")
                .and_then(Value::as_str)
                .map(|effort| effort.trim().to_ascii_lowercase())
                .is_some_and(|effort| levels.contains(&effort))
        })
        .cloned()
        .collect::<Vec<_>>();
    if supported.is_empty() {
        model.insert("supported_reasoning_levels".to_string(), Value::Array(Vec::new()));
        model.insert("default_reasoning_level".to_string(), Value::Null);
        return;
    }
    let kept = supported
        .iter()
        .filter_map(|level| level.get("effort").and_then(Value::as_str))
        .map(|effort| effort.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    let default_level = runtime
        .default_reasoning_level
        .clone()
        .filter(|level| kept.contains(level))
        .or_else(|| {
            model
                .get("default_reasoning_level")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
                .filter(|level| kept.contains(level))
        })
        .unwrap_or_else(|| kept[0].clone());
    model.insert("supported_reasoning_levels".to_string(), Value::Array(supported));
    model.insert("default_reasoning_level".to_string(), Value::String(default_level));
}

fn disable_fallback_capabilities(model: &mut Map<String, Value>) {
    model.insert("prefer_websockets".to_string(), Value::Bool(false));
    model.insert("supports_search_tool".to_string(), Value::Bool(true));
    model.insert(
        "web_search_tool_type".to_string(),
        Value::String("text".to_string()),
    );
    model.insert("default_service_tier".to_string(), Value::Null);
    model.insert("upgrade".to_string(), Value::Null);
    model.insert("availability_nux".to_string(), Value::Null);
    model.remove("minimal_client_version");
}

fn enable_fast_mode(model: &mut Map<String, Value>) {
    let mut seen = HashSet::new();
    let mut tiers = Vec::new();
    for tier in model
        .get("service_tiers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(mut tier) = tier.as_object().cloned() else {
            continue;
        };
        let id = string_value(&tier, "id");
        if id.is_empty() || seen.contains(&id) {
            continue;
        }
        if id == "priority" {
            if string_value(&tier, "name").is_empty() {
                tier.insert("name".to_string(), Value::String("Fast".to_string()));
            }
            if !tier.get("description").is_some_and(Value::is_string) {
                tier.insert(
                    "description".to_string(),
                    Value::String("1.5x speed, increased usage".to_string()),
                );
            }
        } else if string_value(&tier, "name").is_empty()
            || !tier.get("description").is_some_and(Value::is_string)
        {
            continue;
        }
        seen.insert(id);
        tiers.push(Value::Object(tier));
    }
    if !seen.contains("priority") {
        tiers.insert(
            0,
            serde_json::json!({
                "id": "priority",
                "name": "Fast",
                "description": "1.5x speed, increased usage"
            }),
        );
    }
    model.insert("service_tiers".to_string(), Value::Array(tiers));

    let mut seen = HashSet::new();
    let mut speed_tiers = model
        .get("additional_speed_tiers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|tier| !tier.is_empty() && seen.insert(tier.to_string()))
        .map(|tier| Value::String(tier.to_string()))
        .collect::<Vec<_>>();
    if !seen.contains("fast") {
        speed_tiers.insert(0, Value::String("fast".to_string()));
    }
    model.insert(
        "additional_speed_tiers".to_string(),
        Value::Array(speed_tiers),
    );
}

pub fn parse_modalities(value: &Value) -> Option<Vec<String>> {
    let raw = value
        .get("input_modalities")
        .or_else(|| value.get("inputModalities"))
        .or_else(|| value.get("supported_input_modalities"))
        .or_else(|| value.get("supportedInputModalities"))
        .and_then(Value::as_array)?;
    let mut seen = HashSet::new();
    let modalities = raw
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .filter(|value| matches!(value.as_str(), "text" | "image"))
        .filter(|value| seen.insert(value.clone()))
        .collect::<Vec<_>>();
    (!modalities.is_empty()).then_some(modalities)
}

fn optional_string(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| value.get(*key).and_then(Value::as_str).map(str::trim))
        .find(|value| !value.is_empty())
        .map(str::to_string)
}

fn positive_u64_field(value: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|key| positive_u64_value(value.get(*key)))
}

fn positive_u64_value(value: Option<&Value>) -> Option<u64> {
    value
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str()?.trim().parse().ok())
        })
        .filter(|value| *value > 0)
}

fn optional_map_string(model: &Map<String, Value>, key: &str) -> Option<String> {
    model
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn string_value(model: &Map<String, Value>, key: &str) -> String {
    optional_map_string(model, key).unwrap_or_default()
}

fn priority_value(model: &Map<String, Value>) -> i64 {
    model
        .get("priority")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|value| value as i64))
        })
        .unwrap_or(100)
}

fn normalize_id(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

pub fn parse_reasoning_levels(value: &Value) -> Option<Vec<String>> {
    let raw = value
        .get("supported_reasoning_levels")
        .or_else(|| value.get("supportedReasoningLevels"))
        .or_else(|| value.get("reasoning_levels"))
        .or_else(|| value.get("reasoningLevels"))
        .and_then(Value::as_array)?;
    let mut seen = HashSet::new();
    let levels = raw
        .iter()
        .filter_map(|level| {
            level
                .as_str()
                .or_else(|| level.get("effort").and_then(Value::as_str))
                .or_else(|| level.get("level").and_then(Value::as_str))
        })
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .filter(|level| is_allowed_reasoning_level(level))
        .filter(|level| seen.insert(level.clone()))
        .collect::<Vec<_>>();
    Some(levels)
}

fn is_allowed_reasoning_level(level: &str) -> bool {
    matches!(
        level,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    )
}

#[cfg(test)]
mod tests;
