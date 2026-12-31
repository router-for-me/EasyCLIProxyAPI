use ecpa_runtime::AgentModelOption;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

mod customizations;
mod runtime_context;
mod speed_tiers;
pub use customizations::{
    editor_snapshot, load_customizations, save_customizations, CatalogEditorRequest,
    CatalogEditorSnapshot,
};
pub use runtime_context::apply_configured_context_limits;
pub use speed_tiers::SpeedTiers;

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
    zai_reasoning_levels: Option<Vec<String>>,
    pub speed_tiers: Option<SpeedTiers>,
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
        std::iter::once(key.as_str())
            .chain(key.match_indices('/').map(|(i, _)| &key[i + 1..]))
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

fn read_state() -> Result<RwLockReadGuard<'static, CatalogState>, String> {
    catalog_state()?.read().map_err(|_| "Codex model catalog memory lock is poisoned".into())
}

fn write_state() -> Result<RwLockWriteGuard<'static, CatalogState>, String> {
    catalog_state()?.write().map_err(|_| "Codex model catalog memory lock is poisoned".into())
}

pub fn validate_embedded_catalog() -> Result<(), String> {
    catalog_state().map(|_| ())
}

pub fn is_managed_model_field(field: &str) -> bool {
    static FIELDS: OnceLock<HashSet<String>> = OnceLock::new();
    FIELDS
        .get_or_init(|| {
            let sources = parse_sources(MODEL_CATALOG_JSON).expect("embedded Codex model catalog must be valid");
            sources
                .fallback
                .keys()
                .chain(sources.templates.values().flat_map(|t| t.value.keys()))
                .cloned()
                .chain(customizations::editable_field_names().map(str::to_string))
                .collect()
        })
        .contains(field)
}

pub fn activate_catalog_json(catalog_json: &str) -> Result<bool, String> {
    Ok(write_state()?.activate(catalog_json, parse_sources(catalog_json)?))
}

pub fn reset_to_embedded_catalog() -> Result<bool, String> {
    let parsed = parse_sources(MODEL_CATALOG_JSON)?;
    let mut state = write_state()?;
    if state.json == MODEL_CATALOG_JSON {
        return Ok(false);
    }
    state.sources = parsed;
    state.json = MODEL_CATALOG_JSON.to_string();
    Ok(true)
}

pub fn validate_catalog_json(catalog_json: &str) -> Result<u64, String> {
    parse_sources(catalog_json).map(|s| s.revision)
}

pub fn current_catalog_revision() -> Result<u64, String> {
    Ok(read_state()?.sources.revision)
}

pub fn current_catalog_json() -> Result<String, String> {
    Ok(read_state()?.json.clone())
}

pub fn parse_public_models(payload: &Value) -> Result<Vec<CodexRuntimeModel>, String> {
    let values = payload
        .get("data")
        .and_then(Value::as_array)
        .ok_or("Public model list response is missing a data array")?;
    parse_models_slice(values, true)
}

pub fn parse_runtime_models(payload: &Value) -> Result<Vec<CodexRuntimeModel>, String> {
    let values = payload
        .get("models")
        .or_else(|| payload.get("data"))
        .and_then(Value::as_array)
        .or_else(|| payload.as_array())
        .ok_or("Codex model list response is missing a models or data array")?;
    parse_models_slice(values, false)
}

fn parse_models_slice(values: &[Value], public_mode: bool) -> Result<Vec<CodexRuntimeModel>, String> {
    let mut seen = HashSet::with_capacity(values.len());
    let mut models = Vec::with_capacity(values.len());
    for value in values {
        let slug = if public_mode {
            value.get("id").and_then(Value::as_str).map(str::trim).filter(|id| !id.is_empty())
                .ok_or("Public model list entry is missing a model ID")?
        } else if let Some(s) = value.as_str() {
            s.trim()
        } else {
            ["slug", "id", "name", "model", "value"].into_iter()
                .filter_map(|k| value.get(k).and_then(Value::as_str).map(str::trim))
                .find(|s| !s.is_empty())
                .unwrap_or_default()
        };
        if slug.is_empty() { continue; }

        let display_name = optional_string(value, &["display_name", "displayName"]);
        let (model_alias, keep_original) = if public_mode {
            (None, false)
        } else {
            (optional_string(value, &["alias"]).filter(|a| !a.eq_ignore_ascii_case(slug)),
             value.get("fork").and_then(Value::as_bool).unwrap_or(false))
        };
        let description = optional_string(value, &["description"]);
        let context_window = positive_u64_field(value, &["context_window", "contextWindow", "context_length", "contextLength"]);
        let max_context_window = positive_u64_field(value, &["max_context_window", "maxContextWindow", "max_context_length", "maxContextLength"]);
        let input_modalities = parse_modalities(value);
        let default_reasoning_level = optional_string(value, &["default_reasoning_level", "defaultReasoningLevel"])
            .map(|v| v.to_ascii_lowercase())
            .filter(|v| is_allowed_reasoning_level(v));
        let reasoning_levels = parse_reasoning_levels(value);
        let speed_tiers = SpeedTiers::from_model(value);
        let hidden = optional_string(value, &["visibility"]).is_some_and(|v| v.eq_ignore_ascii_case("hide"));

        let make = |slug: &str, display_name: Option<String>| CodexRuntimeModel {
            slug: slug.to_string(),
            display_name,
            description: description.clone(),
            context_window,
            max_context_window,
            context_source: if context_window.or(max_context_window).is_some() { "client" } else { "template" },
            input_modalities: input_modalities.clone(),
            default_reasoning_level: default_reasoning_level.clone(),
            reasoning_levels: reasoning_levels.clone(),
            zai_reasoning_levels: None,
            speed_tiers: speed_tiers.clone(),
            hidden,
        };
        if let Some(alias) = model_alias {
            if keep_original && seen.insert(normalize_id(slug)) { models.push(make(slug, display_name)); }
            if seen.insert(normalize_id(&alias)) { models.push(make(&alias, None)); }
        } else if seen.insert(normalize_id(slug)) {
            models.push(make(slug, display_name));
        }
    }
    if !values.is_empty() && models.is_empty() {
        return Err("Codex model list response contains no valid model ID".into());
    }
    Ok(models)
}

pub fn visible_agent_model_options(runtime_models: &[CodexRuntimeModel]) -> Vec<AgentModelOption> {
    runtime_models.iter().filter(|m| !m.hidden).map(|m| AgentModelOption {
        name: m.slug.clone(),
        alias: m.display_name.clone().filter(|n| !n.eq_ignore_ascii_case(&m.slug)),
        is_alias: false,
        context_window: m.context_window.or(m.max_context_window),
        input_modalities: m.input_modalities.clone(),
        harness_metadata: None,
        reasoning_levels: Vec::new(),
    }).collect()
}

fn merge_by_slug<T>(
    targets: &mut [T],
    target_slug: impl Fn(&T) -> &str,
    sources: &[CodexRuntimeModel],
    mut apply: impl FnMut(&mut T, &CodexRuntimeModel),
) {
    if targets.is_empty() || sources.is_empty() { return; }
    let mut by_slug: HashMap<String, &CodexRuntimeModel> = HashMap::with_capacity(sources.len());
    for source in sources {
        by_slug.entry(normalize_id(&source.slug)).or_insert(source);
    }
    for target in targets {
        if let Some(source) = by_slug.get(&normalize_id(target_slug(target))) {
            apply(target, source);
        }
    }
}

pub fn merge_runtime_context_windows(models: &mut [AgentModelOption], runtime_models: &[CodexRuntimeModel]) {
    merge_by_slug(models, |m| &m.name, runtime_models, |model, runtime| {
        if let Some(window) = runtime.context_window.or(runtime.max_context_window) {
            model.context_window = Some(window);
        }
    });
}

pub fn merge_runtime_reasoning_levels(models: &mut [AgentModelOption], runtime_models: &[CodexRuntimeModel]) {
    merge_by_slug(models, |m| &m.name, runtime_models, |model, runtime| {
        model.reasoning_levels = runtime.reasoning_levels.clone().unwrap_or_default();
    });
}

#[doc(hidden)]
pub fn merge_zcode_reasoning_levels(models: &mut [AgentModelOption], runtime_models: &[CodexRuntimeModel]) {
    merge_runtime_reasoning_levels(models, runtime_models);
}

pub const CPA_RUNTIME_CONTEXT_PLACEHOLDER: u64 = 500_000;

pub fn merge_external_model_capabilities(models: &mut [AgentModelOption]) {
    let capabilities = crate::load_model_capabilities_snapshot();
    if !capabilities.is_empty() {
        apply_model_capabilities(models, &capabilities);
    }
}

pub fn apply_model_capabilities(models: &mut [AgentModelOption], capabilities: &[crate::ModelCapabilities]) {
    for model in models.iter_mut() {
        if !model.context_window.is_none_or(|w| w == CPA_RUNTIME_CONTEXT_PLACEHOLDER) { continue; }
        let Some(caps) = crate::find_model_capabilities(capabilities, &model.name) else { continue };
        if let Some(window) = caps.context_window { model.context_window = Some(window); }
        if model.input_modalities.is_none() && !caps.input_modalities.is_empty() {
            model.input_modalities = Some(caps.input_modalities.clone());
        }
    }
}

pub fn merge_codex_client_metadata(public_models: &mut [CodexRuntimeModel], client_models: &[CodexRuntimeModel]) {
    merge_by_slug(public_models, |m| &m.slug, client_models, |model, client| {
        if model.context_window.or(model.max_context_window).is_none() {
            if let Some(window) = client.context_window.or(client.max_context_window) {
                model.context_window = Some(window);
                model.max_context_window = Some(client.max_context_window.unwrap_or(window).max(window));
                model.context_source = "client";
            }
        }
        if model.description.is_none() { model.description = client.description.clone(); }
        if model.input_modalities.is_none() { model.input_modalities = client.input_modalities.clone(); }
        if model.reasoning_levels.is_none() { model.reasoning_levels = client.reasoning_levels.clone(); }
        if model.default_reasoning_level.is_none() { model.default_reasoning_level = client.default_reasoning_level.clone(); }
        if model.speed_tiers.is_none() { model.speed_tiers = client.speed_tiers.clone(); }
    });
}

pub fn prepare_catalog(runtime_models: &[CodexRuntimeModel]) -> Result<PreparedCodexCatalog, String> {
    let state = read_state()?;
    prepare_catalog_with_customizations(runtime_models, &state.sources, &state.customizations)
}

fn catalog_state() -> Result<&'static RwLock<CatalogState>, String> {
    CATALOG_STATE
        .get_or_init(|| {
            parse_sources(MODEL_CATALOG_JSON).map(|sources| {
                RwLock::new(CatalogState { sources, json: MODEL_CATALOG_JSON.to_string(), customizations: Default::default() })
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn parse_sources(catalog_json: &str) -> Result<CatalogSources, String> {
    let fallback: Value = serde_json::from_str(FALLBACK_MODEL_JSON)
        .map_err(|e| format!("Failed to parse bundled fallback-model.json: {e}"))?;
    let fallback = fallback.as_object().cloned().ok_or("Bundled fallback-model.json root must be an object")?;
    validate_model(&fallback, "fallback-model.json", false)?;
    parse_catalog_sources(catalog_json, fallback)
}

fn parse_catalog_sources(catalog_json: &str, fallback: Map<String, Value>) -> Result<CatalogSources, String> {
    let root: Value = serde_json::from_str(catalog_json)
        .map_err(|e| format!("Failed to parse bundled model-catalog.json: {e}"))?;
    let root = root.as_object().ok_or("Bundled model-catalog.json root must be an object")?;
    let revision = match root.get("catalog_revision") {
        Some(v) => v.as_u64().ok_or("Codex model catalog catalog_revision must be a non-negative integer")?,
        None => 0,
    };
    let values = root.get("models").and_then(Value::as_array).filter(|m| !m.is_empty())
        .ok_or("Bundled model-catalog.json must contain a non-empty models array")?;
    let mut templates = HashMap::with_capacity(values.len());
    let mut max_template_priority = 0;
    for (order, value) in values.iter().enumerate() {
        let model = value.as_object().cloned()
            .ok_or_else(|| format!("Model {} in bundled model-catalog.json must be an object", order + 1))?;
        validate_model(&model, &format!("Official template {}", order + 1), true)?;
        let slug = string_value(&model, "slug");
        let key = normalize_id(&slug);
        if templates.contains_key(&key) {
            return Err(format!("Bundled model-catalog.json contains duplicate model slugs differing only by case: {slug}"));
        }
        max_template_priority = max_template_priority.max(priority_value(&model));
        templates.insert(key, Template { value: model, order });
    }
    Ok(CatalogSources { revision, fallback, templates, max_template_priority })
}

#[cfg(test)]
fn parse_combined_sources_for_test(catalog_json: &str) -> Result<CatalogSources, String> {
    let mut root: Value = serde_json::from_str(catalog_json)
        .map_err(|e| format!("Failed to parse test model-catalog.json: {e}"))?;
    let fallback = root.as_object_mut().and_then(|r| r.remove("fallback_model")).and_then(|f| f.as_object().cloned())
        .ok_or("Test model-catalog.json is missing a fallback_model object")?;
    validate_model(&fallback, "Test fallback_model", false)?;
    parse_catalog_sources(&root.to_string(), fallback)
}

#[derive(Clone, Copy)]
enum RequiredFieldKind { NonEmptyStr, Str, Array, Bool, Int }

const REQUIRED_CODEX_FIELDS: &[(&str, RequiredFieldKind)] = &[
    ("display_name", RequiredFieldKind::NonEmptyStr),
    ("shell_type", RequiredFieldKind::NonEmptyStr),
    ("visibility", RequiredFieldKind::NonEmptyStr),
    ("supported_reasoning_levels", RequiredFieldKind::Array),
    ("experimental_supported_tools", RequiredFieldKind::Array),
    ("supported_in_api", RequiredFieldKind::Bool),
    ("support_verbosity", RequiredFieldKind::Bool),
    ("supports_parallel_tool_calls", RequiredFieldKind::Bool),
    ("priority", RequiredFieldKind::Int),
    ("default_reasoning_summary", RequiredFieldKind::Str),
];

fn validate_model(model: &Map<String, Value>, label: &str, require_slug: bool) -> Result<(), String> {
    if require_slug && string_value(model, "slug").is_empty() {
        return Err(format!("The slug of {label} in bundled model-catalog.json cannot be empty"));
    }
    if string_value(model, "base_instructions").is_empty() {
        return Err(format!("The base_instructions of {label} in bundled model-catalog.json cannot be empty"));
    }
    validate_required_codex_fields(model, label)?;
    let context = positive_u64_value(model.get("context_window"))
        .ok_or_else(|| format!("The context_window of {label} in bundled model-catalog.json must be positive"))?;
    let maximum = positive_u64_value(model.get("max_context_window"))
        .ok_or_else(|| format!("The max_context_window of {label} in bundled model-catalog.json must be positive"))?;
    if maximum < context {
        return Err(format!("The max_context_window of {label} in bundled model-catalog.json cannot be less than context_window"));
    }
    Ok(())
}

fn validate_required_codex_fields(model: &Map<String, Value>, label: &str) -> Result<(), String> {
    for &(field, kind) in REQUIRED_CODEX_FIELDS {
        let (ok, expected) = match kind {
            RequiredFieldKind::NonEmptyStr => (!string_value(model, field).is_empty(), "a non-empty string"),
            RequiredFieldKind::Str => (model.get(field).is_some_and(Value::is_string), "a string"),
            RequiredFieldKind::Array => (model.get(field).is_some_and(Value::is_array), "an array"),
            RequiredFieldKind::Bool => (model.get(field).is_some_and(Value::is_boolean), "a boolean"),
            RequiredFieldKind::Int => (model.get(field).is_some_and(|v| v.as_i64().is_some() || v.as_u64().is_some()), "an integer"),
        };
        if !ok {
            return Err(format!("Required field {field} of Codex model {label} must be {expected}"));
        }
    }
    let trunc = model.get("truncation_policy").and_then(Value::as_object)
        .ok_or_else(|| format!("Codex model {label} is missing a truncation_policy object"))?;
    if string_value(trunc, "mode").is_empty() || !trunc.get("limit").is_some_and(|v| v.as_i64().is_some() || v.as_u64().is_some()) {
        return Err(format!("Invalid truncation_policy for Codex model {label}"));
    }
    Ok(())
}

fn sort_by_model_order<T>(items: &mut [T], order: &[String], slug_of: impl Fn(&T) -> &str) {
    if order.is_empty() { return; }
    let rank: HashMap<&str, usize> = order.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
    items.sort_by_key(|item| rank.get(normalize_id(slug_of(item)).as_str()).copied().unwrap_or(usize::MAX));
}

#[cfg(test)]
fn prepare_catalog_with_sources(runtime_models: &[CodexRuntimeModel], sources: &CatalogSources) -> Result<PreparedCodexCatalog, String> {
    prepare_catalog_with_customizations(runtime_models, sources, &Default::default())
}

fn prepare_catalog_with_customizations(
    runtime_models: &[CodexRuntimeModel],
    sources: &CatalogSources,
    customizations: &customizations::ModelCustomizations,
) -> Result<PreparedCodexCatalog, String> {
    if runtime_models.is_empty() {
        return Err("CPA currently has no models that can be written to Codex".into());
    }
    let mut entries = Vec::with_capacity(runtime_models.len());
    for runtime in runtime_models {
        if normalize_id(&runtime.slug).is_empty() { continue; }
        let (mut value, template_order) = if let Some(template) = sources.template_for_slug(&runtime.slug) {
            let mut value = template.value.clone();
            value.insert("slug".into(), Value::String(runtime.slug.clone()));
            value.insert("display_name".into(), Value::String(runtime.slug.clone()));
            apply_runtime_context_windows(&mut value, runtime);
            (value, Some(template.order))
        } else {
            let mut value = sources.fallback.clone();
            normalize_fallback_model(&mut value);
            apply_runtime_metadata(&mut value, runtime);
            disable_fallback_capabilities(&mut value);
            (value, None)
        };
        if let Some(levels) = &runtime.zai_reasoning_levels {
            runtime_context::apply_zai_reasoning(&mut value, levels, runtime.default_reasoning_level.as_deref());
        }
        if let Some(tiers) = runtime.speed_tiers.as_ref().filter(|tiers| !tiers.is_empty()) {
            tiers.apply(&mut value);
        }
        enable_fast_mode(&mut value);
        value.insert("supports_parallel_tool_calls".into(), Value::Bool(true));
        customizations::apply_customizations(&mut value, customizations)?;
        let slug = string_value(&value, "slug");
        validate_required_codex_fields(&value, &slug)?;
        entries.push(CatalogEntry { value, template_order });
    }
    if entries.is_empty() {
        return Err("CPA currently has no valid Codex model ID".into());
    }

    let mut fallback_indexes: Vec<_> = entries.iter().enumerate()
        .filter(|(_, e)| e.template_order.is_none())
        .map(|(i, e)| (i, string_value(&e.value, "display_name").to_ascii_lowercase(), string_value(&e.value, "slug").to_ascii_lowercase()))
        .collect();
    fallback_indexes.sort_by(|l, r| l.1.cmp(&r.1).then_with(|| l.2.cmp(&r.2)));
    for (rank, (idx, _, _)) in fallback_indexes.into_iter().enumerate() {
        entries[idx].value.insert("priority".into(), Value::from(sources.max_template_priority + 100 * (rank as i64 + 1)));
    }
    entries.sort_by(|l, r| match (l.template_order, r.template_order) {
        (Some(lo), Some(ro)) => priority_value(&l.value).cmp(&priority_value(&r.value)).then_with(|| lo.cmp(&ro)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => priority_value(&l.value).cmp(&priority_value(&r.value)),
    });
    if !customizations.model_order().is_empty() {
        sort_by_model_order(&mut entries, customizations.model_order(), |e| e.value.get("slug").and_then(Value::as_str).unwrap_or_default());
        for (pos, entry) in entries.iter_mut().enumerate() {
            entry.value.insert("priority".into(), Value::from(pos as i64 + 1));
        }
    }

    let models = entries.iter().map(|e| {
        let slug = string_value(&e.value, "slug");
        AgentModelOption {
            input_modalities: None, reasoning_levels: Vec::new(), harness_metadata: None, is_alias: false,
            alias: optional_map_string(&e.value, "display_name").filter(|d| !d.eq_ignore_ascii_case(&slug)),
            name: slug,
            context_window: positive_u64_value(e.value.get("context_window")),
        }
    }).collect();
    let values: Vec<Value> = entries.into_iter().map(|e| Value::Object(e.value)).collect();
    let mut json = serde_json::to_string_pretty(&serde_json::json!({ "models": values }))
        .map_err(|e| format!("Failed to generate Codex model catalog: {e}"))?;
    json.push('\n');
    Ok(PreparedCodexCatalog { models, json })
}

fn normalize_fallback_model(model: &mut Map<String, Value>) {
    if matches!(string_value(model, "shell_type").as_str(), "default" | "local" | "shell_command") {
        model.insert("shell_type".into(), Value::from("unified_exec"));
    }
    for f in [
        "include_skills_usage_instructions", "include_plugin_usage_instructions", "include_apps_usage_instructions",
        "node_repl_auto_review_required", "node_repl_disabled", "supports_image_detail_original",
    ] {
        model.entry(f).or_insert(Value::Bool(false));
    }
    for f in ["guardian", "auto_review_model_override", "model_specialty", "tool_mode", "multi_agent_version", "multi_agent_reasoning_effort"] {
        model.entry(f).or_insert(Value::Null);
    }
    let base = model.get("base_instructions").and_then(Value::as_str).unwrap_or_default().to_string();
    let messages = model.entry("model_messages").or_insert(Value::Null);
    if !messages.is_object() { *messages = Value::Object(Map::new()); }
    if let Some(messages) = messages.as_object_mut() {
        if !messages.get("instructions_template").is_some_and(Value::is_string) {
            messages.insert("instructions_template".into(), Value::String(base));
        }
        for f in [
            "persistent_instructions", "tools", "instructions_variables", "approvals", "collaboration_modes",
            "auto_review", "permissions", "multi_agent", "token_budget", "confirmation_policies", "guardian_v2",
        ] {
            messages.entry(f).or_insert(Value::Null);
        }
    }
}

fn apply_runtime_context_windows(model: &mut Map<String, Value>, runtime: &CodexRuntimeModel) {
    if let Some(window) = runtime.context_window.or(runtime.max_context_window) {
        let max_ctx = runtime.max_context_window.unwrap_or(window).max(window);
        model.insert("context_window".into(), Value::from(window));
        model.insert("max_context_window".into(), Value::from(max_ctx));
    }
}

fn apply_runtime_metadata(model: &mut Map<String, Value>, runtime: &CodexRuntimeModel) {
    model.insert("slug".into(), Value::String(runtime.slug.clone()));
    model.insert("display_name".into(), Value::String(runtime.slug.clone()));
    model.insert("visibility".into(), Value::from(if runtime.hidden { "hide" } else { "list" }));
    if let Some(desc) = &runtime.description { model.insert("description".into(), Value::String(desc.clone())); }
    apply_runtime_context_windows(model, runtime);
    if let Some(mods) = &runtime.input_modalities {
        model.insert("input_modalities".into(), Value::Array(mods.iter().cloned().map(Value::String).collect()));
    }
    apply_runtime_reasoning_levels(model, runtime);
}

fn apply_runtime_reasoning_levels(model: &mut Map<String, Value>, runtime: &CodexRuntimeModel) {
    let Some(levels) = runtime.reasoning_levels.as_ref() else { return };
    let mut supported = Vec::new();
    let mut kept = Vec::new();
    for level in model.get("supported_reasoning_levels").and_then(Value::as_array).into_iter().flatten() {
        if let Some(effort) = level.get("effort").and_then(Value::as_str).map(|e| e.trim().to_ascii_lowercase()) {
            if levels.contains(&effort) {
                kept.push(effort);
                supported.push(level.clone());
            }
        }
    }
    let default_val = if kept.is_empty() {
        Value::Null
    } else {
        Value::String(
            runtime.default_reasoning_level.clone().filter(|l| kept.contains(l))
                .or_else(|| model.get("default_reasoning_level").and_then(Value::as_str).map(str::to_ascii_lowercase).filter(|l| kept.contains(l)))
                .unwrap_or_else(|| kept[0].clone()),
        )
    };
    model.insert("supported_reasoning_levels".into(), Value::Array(supported));
    model.insert("default_reasoning_level".into(), default_val);
}

fn disable_fallback_capabilities(model: &mut Map<String, Value>) {
    model.insert("prefer_websockets".into(), Value::Bool(false));
    model.insert("supports_search_tool".into(), Value::Bool(true));
    model.insert("web_search_tool_type".into(), Value::from("text"));
    for key in ["default_service_tier", "upgrade", "availability_nux"] { model.insert(key.into(), Value::Null); }
    model.remove("minimal_client_version");
}

fn enable_fast_mode(model: &mut Map<String, Value>) {
    let (mut seen, mut tiers) = (HashSet::new(), Vec::new());
    for tier in model.get("service_tiers").and_then(Value::as_array).into_iter().flatten() {
        let Some(mut tier) = tier.as_object().cloned() else { continue };
        let id = string_value(&tier, "id");
        if id.is_empty() || seen.contains(&id) { continue; }
        if id == "priority" {
            if string_value(&tier, "name").is_empty() { tier.insert("name".into(), Value::from("Fast")); }
            if !tier.get("description").is_some_and(Value::is_string) {
                tier.insert("description".into(), Value::from("1.5x speed, increased usage"));
            }
        } else if string_value(&tier, "name").is_empty() || !tier.get("description").is_some_and(Value::is_string) {
            continue;
        }
        seen.insert(id);
        tiers.push(Value::Object(tier));
    }
    if !seen.contains("priority") {
        tiers.insert(0, serde_json::json!({ "id": "priority", "name": "Fast", "description": "1.5x speed, increased usage" }));
    }
    if !seen.contains("ultrafast") {
        let pos = tiers.iter().position(|t| t.get("id").and_then(Value::as_str) == Some("priority")).map_or(0, |i| i + 1);
        tiers.insert(pos, serde_json::json!({
            "id": "ultrafast",
            "name": "Ultrafast",
            "description": speed_tiers::DEFAULT_ULTRAFAST_DESCRIPTION,
        }));
    }
    model.insert("service_tiers".into(), Value::Array(tiers));

    let mut seen_speed = HashSet::new();
    let mut speed_tiers: Vec<Value> = model.get("additional_speed_tiers").and_then(Value::as_array)
        .into_iter().flatten().filter_map(Value::as_str).map(str::trim)
        .filter(|t| !t.is_empty() && seen_speed.insert((*t).to_string()))
        .map(|t| Value::String(t.to_string())).collect();
    if !seen_speed.contains("fast") { speed_tiers.insert(0, Value::from("fast")); }
    if !seen_speed.contains("ultrafast") {
        let pos = speed_tiers.iter().position(|v| v.as_str() == Some("fast")).map_or(0, |i| i + 1);
        speed_tiers.insert(pos, Value::from("ultrafast"));
    }
    model.insert("additional_speed_tiers".into(), Value::Array(speed_tiers));
}

fn first_array<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Vec<Value>> {
    keys.iter().find_map(|k| value.get(*k).and_then(Value::as_array))
}

pub fn parse_modalities(value: &Value) -> Option<Vec<String>> {
    let raw = first_array(value, &["input_modalities", "inputModalities", "supported_input_modalities", "supportedInputModalities"])?;
    let mut seen = HashSet::new();
    let mods: Vec<String> = raw.iter().filter_map(Value::as_str).map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| matches!(v.as_str(), "text" | "image") && seen.insert(v.clone())).collect();
    (!mods.is_empty()).then_some(mods)
}

pub fn parse_reasoning_levels(value: &Value) -> Option<Vec<String>> {
    let raw = first_array(value, &["supported_reasoning_levels", "supportedReasoningLevels", "reasoning_levels", "reasoningLevels"])?;
    let mut seen = HashSet::new();
    Some(raw.iter().filter_map(|l| l.as_str().or_else(|| l.get("effort").and_then(Value::as_str)).or_else(|| l.get("level").and_then(Value::as_str)))
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| is_allowed_reasoning_level(v) && seen.insert(v.clone())).collect())
}

fn optional_string(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().filter_map(|k| value.get(*k).and_then(Value::as_str).map(str::trim)).find(|v| !v.is_empty()).map(str::to_string)
}

fn positive_u64_field(value: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| positive_u64_value(value.get(*k)))
}

fn positive_u64_value(value: Option<&Value>) -> Option<u64> {
    value.and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())).filter(|v| *v > 0)
}

fn optional_map_string(model: &Map<String, Value>, key: &str) -> Option<String> {
    model.get(key).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}

fn string_value(model: &Map<String, Value>, key: &str) -> String {
    optional_map_string(model, key).unwrap_or_default()
}

fn priority_value(model: &Map<String, Value>) -> i64 {
    model.get("priority").and_then(|v| v.as_i64().or_else(|| v.as_u64().map(|n| n as i64))).unwrap_or(100)
}

fn normalize_id(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn is_allowed_reasoning_level(level: &str) -> bool {
    matches!(level, "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra" | "persistent")
}

#[cfg(test)]
mod tests;
