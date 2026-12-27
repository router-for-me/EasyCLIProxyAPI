use super::*;
use crate::runtime::State;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const RL_OFF: &[&str] = &["disabled"];
const RL_TOGGLE: &[&str] = &["disabled", "enabled"];
const RL_DEEPSEEK: &[&str] = &["disabled", "enabled", "low", "high"];
const RL_OAI_REASON: &[&str] = &["low", "medium", "high"];
const RL_HIGH: &[&str] = &["disabled", "enabled", "low", "medium", "high"];
const RL_MAX: &[&str] = &["disabled", "enabled", "low", "medium", "high", "max"];

const MODEL_KNOWLEDGE: &[(&[&str], u64, u64, bool, bool, &[&str])] = &[
    (&["gemini"], 1_048_576, 128_000, true, true, RL_HIGH),
    (&["glm-5", "xopglm5"], 1_000_000, 128_000, true, false, RL_MAX),
    (&["glm-4-flash"], 128_000, 16_384, true, false, RL_OFF),
    (&["glm-4"], 200_000, 131_072, true, false, RL_OFF),
    (&["kimi-k3", "k3-1"], 1_048_576, 131_072, true, false, RL_MAX),
    (&["kimi-k2"], 262_144, 98_304, true, false, RL_OFF),
    (&["moonshot"], 131_072, 32_000, true, false, RL_OFF),
    (&["qwen3.8", "qwen3.7"], 1_000_000, 131_072, true, false, RL_HIGH),
    (&["qwen3"], 262_144, 65_536, true, false, RL_TOGGLE),
    (&["qwen"], 131_072, 32_768, true, false, RL_OFF),
    (&["deepseek-v4", "xopdeepseekv4"], 1_000_000, 384_000, true, false, RL_HIGH),
    (&["deepseek"], 128_000, 64_000, true, false, RL_DEEPSEEK),
    (&["step-5", "step-3.7"], 1_000_000, 128_000, true, false, RL_MAX),
    (&["step"], 128_000, 64_000, true, false, RL_OFF),
    (&["spark"], 1_000_000, 128_000, true, false, RL_MAX),
    (&["minimax-m3", "minimax-3"], 1_000_000, 128_000, true, false, RL_HIGH),
    (&["minimax"], 204_800, 32_000, true, false, RL_OFF),
    (&["claude-3"], 200_000, 64_000, true, true, RL_HIGH),
    (&["o1", "o3"], 200_000, 64_000, true, false, RL_OAI_REASON),
    (&["gpt-4", "gpt-5"], 128_000, 16_384, true, false, RL_OFF),
];

pub(crate) fn infer_zcode_model_knowledge(model_id: &str) -> (Option<u64>, Option<u64>, bool, bool, Vec<String>) {
    let lower = model_id.to_ascii_lowercase();
    for &(patterns, cw, mot, img, pdf, levels) in MODEL_KNOWLEDGE {
        if patterns.iter().any(|p| lower.contains(p)) {
            return (Some(cw), Some(mot), img, pdf, levels.iter().map(|s| (*s).into()).collect());
        }
    }
    (None, None, false, false, Vec::new())
}

// Model defaults must not depend on request history; only positive catalog limits are propagated.
pub(crate) fn infer_zcode_model_knowledge_with_catalog(
    model_id: &str,
    catalog: &[ecpa_model_catalog::ModelCapabilities],
) -> (Option<u64>, Option<u64>, bool, bool, Vec<String>) {
    let (mut cw, mut mot, img, pdf, rl) = infer_zcode_model_knowledge(model_id);
    if let Some(cap) = ecpa_model_catalog::find_model_capabilities(catalog, model_id) {
        cw = cw.or(cap.context_window.filter(|v| *v > 0));
        mot = mot.or(cap.max_output_tokens.filter(|v| *v > 0));
    }
    (cw, mot, img, pdf, rl)
}

pub(crate) const ZCODE_CPA_REASONING_MAP: &str = "reasoningLevel == \"none\" || reasoningLevel == \"disabled\" ? {\"thinking\": {\"type\": \"disabled\"}} : {\"thinking\": {\"type\": \"adaptive\"}, \"output_config\": {\"effort\": reasoningLevel}}";
pub(crate) const ZCODE_MANUAL_MAX_OUTPUT_TOKENS_FALLBACK: u64 = 128_000;
pub(crate) const ZCODE_MANUAL_CONTEXT_WINDOW_FALLBACK: u64 = 200_000;
pub(crate) const ZCODE_MANUAL_REASONING_LEVELS_FALLBACK: [&str; 3] = ["low", "medium", "high"];
const MAX_SUBAGENT_SCAN_DEPTH: usize = 8;

/// ZCode rejects empty or duplicate `reasoningLevel.values`, so trim, drop blanks, and deduplicate.
pub(crate) fn sanitize_reasoning_levels(levels: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    levels
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .map(str::to_string)
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ZCodeModelConfig {
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub supports_image: bool,
    pub supports_pdf: bool,
    pub supports_video: bool,
    pub supports_json_schema_output: bool,
    pub supports_native_web_search: bool,
    pub supports_mid_conversation_system: bool,
    pub reasoning_levels: Vec<String>,
    pub reasoning_map: Option<String>,
    pub is_manual: bool,
    #[serde(default)]
    pub system_prompt: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZCodeCatalogEditorModel {
    pub id: String,
    pub enabled: bool,
    pub configuration: ZCodeModelConfig,
    pub defaults: ZCodeModelConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZCodeCatalogEditorSnapshot {
    pub models: Vec<ZCodeCatalogEditorModel>,
    pub model_order: Vec<String>,
    pub default_model: Option<String>,
    pub configured: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ZCodeCatalogEditorSaveRequest {
    pub models: Vec<ZCodeCatalogEditorModel>,
    pub model_order: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ZCodeSubagentItem {
    pub name: String,
    pub description: String,
    pub file_path: String,
    pub model: Option<String>,
    pub thought_level: Option<String>,
    pub tools: Vec<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ZCodeSubagentConfigSnapshot {
    pub default_subagent_model: Option<String>,
    pub default_thought_level: Option<String>,
    pub subagents: Vec<ZCodeSubagentItem>,
}

type ZCodeSubagentConfigSaveRequest = ZCodeSubagentConfigSnapshot;

fn str_list(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
}

fn is_managed_rule(rule: &Value) -> bool {
    rule.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)
}

fn config_from_zcode_rule(rule: &Value, fallback: Option<&ZCodeModelConfig>, is_manual: bool, system_prompt: String) -> ZCodeModelConfig {
    let (props, specs) = (rule.pointer("/config/properties"), rule.pointer("/config/optionSpecs"));
    let input = props.and_then(|p| p.get("inputFormat"));
    let flag = |obj: Option<&Value>, k: &str, d: bool| obj.and_then(|o| o.get(k)).and_then(Value::as_bool).unwrap_or(d);
    let mot = specs.and_then(|o| o.pointer("/maxOutputTokens/max")).and_then(Value::as_u64)
        .or_else(|| props.and_then(|p| p.pointer("/maxOutputTokens/max")).and_then(Value::as_u64))
        .or_else(|| props.and_then(|p| p.get("maxOutputTokens")).and_then(Value::as_u64));
    let reasoning = specs.and_then(|o| o.get("reasoningLevel"));
    let rl = reasoning.map(|r| str_list(r.get("values")));
    let map = reasoning.and_then(|r| r.get("map")).and_then(Value::as_str)
        .filter(|_| rl.as_ref().is_some_and(|l| !l.is_empty())).map(String::from);
    ZCodeModelConfig {
        context_window: props.and_then(|p| p.get("contextWindow")).and_then(Value::as_u64).or_else(|| fallback.and_then(|d| d.context_window)),
        max_output_tokens: mot.or_else(|| fallback.and_then(|d| d.max_output_tokens)),
        supports_image: flag(input, "supportsImage", true),
        supports_pdf: flag(input, "supportsPdf", false),
        supports_video: flag(input, "supportsVideo", false),
        supports_json_schema_output: flag(props, "supportsJsonSchemaOutput", true),
        supports_native_web_search: flag(props, "supportsNativeWebSearch", true),
        supports_mid_conversation_system: flag(props, "supportsMidConversationSystem", true),
        reasoning_map: if rl.is_some() { map } else { fallback.and_then(|d| d.reasoning_map.clone()) },
        reasoning_levels: rl.unwrap_or_else(|| fallback.map(|d| d.reasoning_levels.clone()).unwrap_or_default()),
        is_manual,
        system_prompt,
    }
}

fn build_zcode_rule_object(model_id: &str, config: &ZCodeModelConfig, existing: Option<&Value>) -> Value {
    let mut rule = existing.cloned().unwrap_or_else(|| json!({}));
    let entry = rule.as_object_mut().expect("ZCode model rule must be an object");
    entry.insert("providerId".into(), json!(MANAGED_AGENT_PROVIDER_ID));
    entry.insert("modelId".into(), json!(model_id));
    let cfg = ensure_json_object_entry(entry, "config");
    let mut props = cfg.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    match config.context_window.filter(|v| *v > 0) {
        Some(cw) => { props.insert("contextWindow".into(), json!(cw)); }
        None if config.is_manual => { props.insert("contextWindow".into(), json!(ZCODE_MANUAL_CONTEXT_WINDOW_FALLBACK)); }
        None => { props.remove("contextWindow"); }
    }
    let input = ensure_json_object_entry(&mut props, "inputFormat");
    for (k, v) in [("supportsImage", config.supports_image), ("supportsPdf", config.supports_pdf), ("supportsVideo", config.supports_video)] {
        input.insert(k.into(), json!(v));
    }
    for (k, v) in [
        ("supportsJsonSchemaOutput", config.supports_json_schema_output),
        ("supportsNativeWebSearch", config.supports_native_web_search),
        ("supportsMidConversationSystem", config.supports_mid_conversation_system),
    ] {
        props.insert(k.into(), json!(v));
    }
    let mut specs = cfg.get("optionSpecs").and_then(Value::as_object).cloned().unwrap_or_default();
    match config.max_output_tokens.filter(|v| *v > 0) {
        Some(mot) => {
            let m = ensure_json_object_entry(&mut specs, "maxOutputTokens");
            m.insert("max".into(), json!(mot));
            m.remove("map");
        }
        None if config.is_manual => { specs.insert("maxOutputTokens".into(), json!({ "max": ZCODE_MANUAL_MAX_OUTPUT_TOKENS_FALLBACK })); }
        None => { specs.remove("maxOutputTokens"); }
    }
    let mut levels = sanitize_reasoning_levels(&config.reasoning_levels);
    if levels.is_empty() && config.is_manual {
        levels = ZCODE_MANUAL_REASONING_LEVELS_FALLBACK.iter().map(|s| (*s).into()).collect();
    }
    if levels.is_empty() {
        specs.remove("reasoningLevel");
    } else {
        let rl = ensure_json_object_entry(&mut specs, "reasoningLevel");
        rl.insert("values".into(), json!(levels));
        rl.insert("map".into(), json!(config.reasoning_map.as_deref().unwrap_or(ZCODE_CPA_REASONING_MAP)));
    }
    cfg.insert("properties".into(), Value::Object(props));
    if specs.is_empty() { cfg.remove("optionSpecs"); } else { cfg.insert("optionSpecs".into(), Value::Object(specs)); }
    if config.is_manual { cfg.insert("enabled".into(), json!(true)); }
    rule
}

fn extract_managed_rules(model_rules: &Value, key: &str) -> HashMap<String, Value> {
    model_rules.get(key).and_then(Value::as_array).into_iter().flatten()
        .filter(|r| is_managed_rule(r))
        .filter_map(|r| Some((r.get("modelId")?.as_str()?.to_string(), r.clone())))
        .collect()
}

pub fn zcode_editor_snapshot(
    home: &Path,
    available_models: &[AgentModelOption],
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    let path = zcode_config_directory(home).join(ZCODE_PROVIDER_CONFIG_FILE);
    let root_opt = if path.is_file() {
        let text = fs::read_to_string(&path).map_err(|e| format!("Failed to read ZCode provider configuration: {e}"))?;
        Some(parse_agent_json_object(Some(&text), "ZCode provider_config.json")?)
    } else {
        None
    };

    let cfg = root_opt.as_ref().and_then(|r| r.get("config"));
    let managed_provider = cfg
        .and_then(|c| c.get("providerConfigRules"))
        .and_then(|r| r.get("providerRules"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find(|p| is_managed_rule(p)));
    let configured = managed_provider.is_some();
    let default_model = cfg
        .and_then(|c| c.get("defaultModelSelection"))
        .and_then(|d| d.get("modelId"))
        .and_then(Value::as_str)
        .map(String::from);
    let pcfg = managed_provider.and_then(|m| m.get("config"));
    let has_personal_model_ids = pcfg.and_then(|c| c.get("personalModelIds")).and_then(Value::as_array).is_some();
    let personal_model_ids = str_list(pcfg.and_then(|c| c.get("personalModelIds")));
    let mut model_order = str_list(pcfg.and_then(|c| c.get("modelOrder")));
    let mrules = cfg.and_then(|c| c.get("modelConfigRules"));
    let manual_rules = mrules.map(|m| extract_managed_rules(m, "manualProviderModelRules")).unwrap_or_default();
    let provider_rules = mrules.map(|m| extract_managed_rules(m, "providerModelRules")).unwrap_or_default();

    let (default_prompt, prompt_overrides) = zcode_model_system_prompts_for_editor(home);
    let catalog = ecpa_model_catalog::load_model_capabilities_snapshot();
    let mut seen_ids = HashSet::new();
    let mut editor_models = Vec::new();

    for option in available_models {
        seen_ids.insert(option.name.clone());
        let (inferred_cw, inferred_mot, img, pdf, inferred_rl) =
            infer_zcode_model_knowledge_with_catalog(&option.name, &catalog);
        let cw = match option.context_window {
            Some(500_000) | None => inferred_cw.or(option.context_window),
            some => some,
        };
        let prompt = prompt_overrides.get(&option.name).cloned().unwrap_or_else(|| default_prompt.clone());
        let defaults = ZCodeModelConfig {
            context_window: cw,
            max_output_tokens: inferred_mot,
            supports_image: img,
            supports_pdf: pdf,
            supports_video: false,
            supports_json_schema_output: true,
            supports_native_web_search: true,
            supports_mid_conversation_system: true,
            reasoning_levels: if inferred_rl.is_empty() { option.reasoning_levels.clone() } else { inferred_rl },
            reasoning_map: Some(ZCODE_CPA_REASONING_MAP.to_string()),
            is_manual: false,
            system_prompt: default_prompt.clone(),
        };
        let configuration = if let Some(rule) = manual_rules.get(&option.name) {
            config_from_zcode_rule(rule, Some(&defaults), true, prompt)
        } else if let Some(rule) = provider_rules.get(&option.name) {
            config_from_zcode_rule(rule, Some(&defaults), false, prompt)
        } else {
            ZCodeModelConfig { system_prompt: prompt, ..defaults.clone() }
        };
        let enabled = !has_personal_model_ids || personal_model_ids.contains(&option.name);
        editor_models.push(ZCodeCatalogEditorModel { id: option.name.clone(), enabled, configuration, defaults });
    }

    for (mid, rule) in &manual_rules {
        if seen_ids.contains(mid) { continue; }
        let prompt = prompt_overrides.get(mid).cloned().unwrap_or_else(|| default_prompt.clone());
        let configuration = config_from_zcode_rule(rule, None, true, prompt);
        let defaults = ZCodeModelConfig { system_prompt: default_prompt.clone(), ..configuration.clone() };
        editor_models.push(ZCodeCatalogEditorModel {
            id: mid.clone(),
            enabled: personal_model_ids.contains(mid),
            configuration,
            defaults,
        });
    }

    if !model_order.is_empty() {
        let order_map: HashMap<&str, usize> = model_order.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
        editor_models.sort_by_key(|m| order_map.get(m.id.as_str()).copied().unwrap_or(usize::MAX));
    }
    if model_order.is_empty() {
        model_order = editor_models.iter().map(|m| m.id.clone()).collect();
    } else {
        for m in &editor_models {
            if !model_order.contains(&m.id) { model_order.push(m.id.clone()); }
        }
    }

    Ok(ZCodeCatalogEditorSnapshot { models: editor_models, model_order, default_model, configured })
}

fn replace_managed_model_rules(
    sec: &mut Map<String, Value>,
    key: &str,
    requested_ids: &HashSet<&str>,
    additions: Vec<Value>,
) -> Result<(), String> {
    let arr = sec
        .entry(key)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| format!("{key} must be an array"))?;
    arr.retain(|r| {
        !is_managed_rule(r) || !r.get("modelId").and_then(Value::as_str).is_some_and(|id| requested_ids.contains(id))
    });
    arr.extend(additions);
    Ok(())
}

pub(crate) fn save_zcode_editor(
    home: &Path,
    available_models: &[AgentModelOption],
    request: ZCodeCatalogEditorSaveRequest,
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    let config_dir = zcode_config_directory(home);
    fs::create_dir_all(&config_dir).map_err(|e| format!("Failed to create ZCode config directory: {e}"))?;
    let path = config_dir.join(ZCODE_PROVIDER_CONFIG_FILE);

    let mut root = if path.is_file() {
        let text = fs::read_to_string(&path).map_err(|e| format!("Failed to read ZCode provider configuration: {e}"))?;
        parse_agent_json_object(Some(&text), "ZCode provider_config.json")?
    } else {
        json!({
            "schemaVersion": 1,
            "config": {
                "providerOrder": [MANAGED_AGENT_PROVIDER_ID],
                "providerConfigRules": { "providerRules": [] },
                "modelConfigRules": { "providerModelRules": [], "manualProviderModelRules": [] }
            }
        })
        .as_object()
        .unwrap()
        .clone()
    };

    let config = ensure_json_object_entry(&mut root, "config");
    let rules = ensure_json_object_entry(config, "providerConfigRules")
        .entry("providerRules")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("ZCode providerRules must be an array")?;
    let managed_idx = rules.iter().position(is_managed_rule);
    let mut managed = managed_idx.and_then(|i| rules.get(i)).cloned().unwrap_or_else(|| json!({
        "providerId": MANAGED_AGENT_PROVIDER_ID,
        "providerName": "EasyCLIProxyAPI",
        "enabled": true,
        "config": {
            "group": "standard-personal",
            "access": { "type": "api-key", "apiKey": "" },
            "api": { "type": "anthropic-messages", "baseUrl": "" }
        }
    }));
    let pcfg = ensure_json_object_entry(
        managed.as_object_mut().ok_or("ZCode managed provider must be an object")?,
        "config",
    );

    let requested_ids: HashSet<&str> = request.models.iter().map(|m| m.id.as_str()).collect();
    let enabled_ids: Vec<String> = request.models.iter().filter(|m| m.enabled).map(|m| m.id.clone()).collect();
    // A partial catalog refresh must retain models outside the edited selection.
    for (field, mut ids) in [("personalModelIds", enabled_ids.clone()), ("modelOrder", request.model_order.clone())] {
        for id in str_list(pcfg.get(field)) {
            if !requested_ids.contains(id.as_str()) && !ids.contains(&id) { ids.push(id); }
        }
        pcfg.insert(field.into(), json!(ids));
    }
    match managed_idx {
        Some(idx) => rules[idx] = managed,
        None => rules.push(managed),
    }

    if !enabled_ids.is_empty()
        && config.get("defaultModelSelection").is_some_and(|sel| {
            is_managed_rule(sel)
                && sel.get("modelId").and_then(Value::as_str).is_some_and(|id| requested_ids.contains(id) && !enabled_ids.iter().any(|e| e == id))
        })
    {
        let next = request.model_order.iter().find(|id| enabled_ids.contains(id)).unwrap_or(&enabled_ids[0]);
        config.insert("defaultModelSelection".into(), json!({ "providerId": MANAGED_AGENT_PROVIDER_ID, "modelId": next }));
    }

    let existing_rules: HashMap<String, Value> = config
        .get("modelConfigRules")
        .into_iter()
        .flat_map(|s| ["providerModelRules", "manualProviderModelRules"].into_iter().flat_map(|k| extract_managed_rules(s, k)))
        .collect();
    let (mut new_provider, mut new_manual) = (Vec::new(), Vec::new());
    for model in &request.models {
        let obj = build_zcode_rule_object(&model.id, &model.configuration, existing_rules.get(&model.id));
        if model.configuration.is_manual { new_manual.push(obj); } else { new_provider.push(obj); }
    }
    let model_rules_sec = ensure_json_object_entry(config, "modelConfigRules");
    replace_managed_model_rules(model_rules_sec, "providerModelRules", &requested_ids, new_provider)?;
    replace_managed_model_rules(model_rules_sec, "manualProviderModelRules", &requested_ids, new_manual)?;

    let rendered = render_agent_json(root, "ZCode provider configuration")?;
    fs::write(&path, rendered).map_err(|e| format!("Failed to save ZCode provider configuration: {e}"))?;
    zcode_editor_snapshot(home, available_models)
}

fn split_frontmatter(content: &str) -> Option<(&'static str, &str, &str)> {
    let (nl, rest) = if let Some(r) = content.strip_prefix("---\r\n") {
        ("\r\n", r)
    } else if let Some(r) = content.strip_prefix("---\n") {
        ("\n", r)
    } else {
        return None;
    };
    let end_idx = rest.find("\r\n---").or_else(|| rest.find("\n---"))?;
    Some((nl, &rest[..end_idx], &rest[end_idx..]))
}

fn subagent_body_text(tail: &str) -> String {
    let after_fence = tail.strip_prefix("\r\n---").or_else(|| tail.strip_prefix("\n---")).unwrap_or(tail);
    after_fence
        .strip_prefix("\r\n")
        .or_else(|| after_fence.strip_prefix('\n'))
        .unwrap_or(after_fence)
        .trim()
        .replace("\r\n", "\n")
}

fn unquote_fm(s: &str) -> &str {
    s.trim().trim_matches('"').trim_matches('\'')
}

fn parse_subagent_markdown_str(file_path: &Path, content: &str) -> Option<ZCodeSubagentItem> {
    let (_, frontmatter, tail) = split_frontmatter(content)?;
    let mut name = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let (mut description, mut model, mut thought_level, mut tools) = (String::new(), None, None, Vec::new());
    for line in frontmatter.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("name:").map(unquote_fm).filter(|v| !v.is_empty()) {
            name = v.into();
        } else if let Some(v) = t.strip_prefix("description:") {
            description = unquote_fm(v).into();
        } else if let Some(v) = t.strip_prefix("model:").map(unquote_fm).filter(|v| !v.is_empty()) {
            model = Some(v.into());
        } else if let Some(v) = t.strip_prefix("thoughtLevel:").map(unquote_fm).filter(|v| !v.is_empty()) {
            thought_level = Some(v.into());
        } else if let Some(v) = t.strip_prefix("tools:") {
            tools = v.trim().trim_matches(['[', ']']).split(',').map(unquote_fm).filter(|s| !s.is_empty()).map(String::from).collect();
        }
    }
    Some(ZCodeSubagentItem {
        name, description, file_path: file_path.to_string_lossy().to_string(),
        model, thought_level, tools, system_prompt: Some(subagent_body_text(tail)),
    })
}

fn collect_md_subagents(dir: &Path, out: &mut Vec<ZCodeSubagentItem>, seen: &mut HashSet<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return; };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue; };
        if ft.is_symlink() || !ft.is_file() { continue; }
        let p = entry.path();
        if p.extension().and_then(|s| s.to_str()) == Some("md") && seen.insert(p.clone()) {
            if let Some(item) = fs::read_to_string(&p).ok().and_then(|c| parse_subagent_markdown_str(&p, &c)) {
                out.push(item);
            }
        }
    }
}

fn collect_subagents_from_cache(dir: &Path, out: &mut Vec<ZCodeSubagentItem>, seen: &mut HashSet<PathBuf>) {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
        return;
    }
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((current, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else { continue; };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue; };
            if ft.is_symlink() || !ft.is_dir() { continue; }
            let p = entry.path();
            if p.file_name().and_then(|s| s.to_str()) == Some("agents") {
                collect_md_subagents(&p, out, seen);
            } else if depth < MAX_SUBAGENT_SCAN_DEPTH {
                stack.push((p, depth + 1));
            }
        }
    }
}

pub(crate) fn zcode_subagent_snapshot(home: &Path) -> Result<ZCodeSubagentConfigSnapshot, String> {
    let config_dir = zcode_config_directory(home);
    let settings_val = fs::read_to_string(config_dir.join("setting.json"))
        .ok()
        .and_then(|c| serde_json::from_str::<Value>(&c).ok());
    let read_setting = |key: &str| {
        settings_val.as_ref().and_then(|v| v.get(key)).and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from)
    };

    let mut roots = Vec::new();
    if agent_config_directory("zcode").is_some() {
        let root = if config_dir.file_name().is_some_and(|n| n == "v2") {
            config_dir.parent().unwrap_or(&config_dir)
        } else {
            &config_dir
        };
        roots.push(root.to_path_buf());
    } else {
        if let Some(base) = zcode_data_base_dir(home) { roots.push(base.join(".zcode")); }
        roots.push(home.join(".zcode"));
    }

    let (mut subagents, mut seen) = (Vec::new(), HashSet::new());
    for root in roots {
        let agents = root.join("agents");
        if fs::symlink_metadata(&agents).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
            collect_md_subagents(&agents, &mut subagents, &mut seen);
        }
        for sub in ["cli/plugins/cache", "skills"] {
            collect_subagents_from_cache(&root.join(sub), &mut subagents, &mut seen);
        }
    }

    Ok(ZCodeSubagentConfigSnapshot {
        default_subagent_model: read_setting("defaultSubagentModel"),
        default_thought_level: read_setting("defaultThoughtLevel"),
        subagents,
    })
}

pub(crate) fn save_zcode_subagent_config_inner(
    home: &Path,
    request: ZCodeSubagentConfigSaveRequest,
) -> Result<ZCodeSubagentConfigSnapshot, String> {
    let config_dir = zcode_config_directory(home);
    let settings_path = config_dir.join("setting.json");
    let mut val = if settings_path.is_file() {
        let content = fs::read_to_string(&settings_path).map_err(|e| format!("Failed to read ZCode settings: {e}"))?;
        serde_json::from_str::<Value>(&content).map_err(|e| format!("Failed to parse ZCode settings: {e}"))?
    } else {
        fs::create_dir_all(&config_dir).map_err(|e| format!("Failed to create ZCode config directory: {e}"))?;
        json!({})
    };
    let obj = val.as_object_mut().ok_or("ZCode settings must be a JSON object")?;
    for (key, value) in [
        ("defaultSubagentModel", request.default_subagent_model.as_deref()),
        ("defaultThoughtLevel", request.default_thought_level.as_deref()),
    ] {
        match value {
            Some(v) => { obj.insert(key.into(), json!(v)); }
            None => { obj.remove(key); }
        }
    }
    let rendered = serde_json::to_string_pretty(&val).map_err(|e| format!("Failed to serialize ZCode settings: {e}"))?;
    fs::write(&settings_path, rendered).map_err(|e| format!("Failed to write ZCode settings: {e}"))?;

    let mut snapshot = zcode_subagent_snapshot(home)?;
    let path_index: HashMap<PathBuf, usize> = snapshot
        .subagents
        .iter()
        .enumerate()
        .map(|(i, item)| (PathBuf::from(&item.file_path), i))
        .collect();
    for sub in &request.subagents {
        let p = Path::new(&sub.file_path);
        let Some(&idx) = path_index.get(p) else { continue; };
        if !fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink()) {
            continue;
        }
        if let Ok(content) = fs::read_to_string(p) {
            if let Some(updated) = update_subagent_frontmatter(
                &content,
                sub.model.as_deref(),
                sub.thought_level.as_deref(),
                sub.system_prompt.as_deref(),
            ) {
                fs::write(p, &updated).map_err(|e| format!("Failed to write ZCode subagent {}: {e}", p.display()))?;
                if let Some(parsed) = parse_subagent_markdown_str(p, &updated) {
                    snapshot.subagents[idx] = parsed;
                }
            }
        }
    }
    snapshot.default_subagent_model = request.default_subagent_model.filter(|s| !s.is_empty());
    snapshot.default_thought_level = request.default_thought_level.filter(|s| !s.is_empty());
    Ok(snapshot)
}

fn update_subagent_frontmatter(
    content: &str,
    model: Option<&str>,
    thought_level: Option<&str>,
    system_prompt: Option<&str>,
) -> Option<String> {
    let (nl, frontmatter, original_tail) = split_frontmatter(content)?;
    let original_lines: Vec<String> = frontmatter.lines().map(String::from).collect();
    let mut lines = original_lines.clone();
    let fields = [("model", model.filter(|s| !s.trim().is_empty())), ("thoughtLevel", thought_level.filter(|s| !s.trim().is_empty()))];
    let mut present = [false; 2];

    for line in &mut lines {
        let replacement = {
            let trimmed = line.trim();
            fields.iter().enumerate().find_map(|(i, &(key, value))| {
                trimmed.strip_prefix(key)?.strip_prefix(':')?;
                present[i] = true;
                match value {
                    Some(v) if trimmed != format!("{key}: {v}") => Some(format!("{key}: {v}")),
                    None if !trimmed.starts_with(&format!("{key}: inherit")) => Some(format!("{key}: inherit")),
                    _ => None,
                }
            })
        };
        if let Some(next) = replacement { *line = next; }
    }
    for (i, &(key, value)) in fields.iter().enumerate() {
        if !present[i] {
            if let Some(v) = value { lines.push(format!("{key}: {v}")); }
        }
    }

    let Some(next_prompt) = system_prompt else {
        return Some(format!("---{nl}{}{original_tail}", lines.join(nl)));
    };
    let normalized = next_prompt.replace("\r\n", "\n");
    let body = normalized.trim();
    let prompt_unchanged = subagent_body_text(original_tail) == body;
    if prompt_unchanged && lines == original_lines { return None; }
    if prompt_unchanged { return Some(format!("---{nl}{}{original_tail}", lines.join(nl))); }
    if body.is_empty() { return Some(format!("---{nl}{}{nl}---{nl}", lines.join(nl))); }
    Some(format!("---{nl}{}{nl}---{nl}{nl}{body}{nl}", lines.join(nl)))
}

#[cfg(test)]
mod subagent_frontmatter_tests {
    use super::update_subagent_frontmatter;

    const FILE: &str = "---\nname: reviewer\nmodel: inherit\ndescription: Reviews code\n---\n\nReview the diff.\n\nKeep the report short.  \n";

    #[test]
    fn unchanged_prompt_and_model_skip_the_write() {
        let updated = update_subagent_frontmatter(FILE, None, None, Some("Review the diff.\n\nKeep the report short."));
        assert!(updated.is_none(), "an unchanged subagent must not be rewritten, got {updated:?}");
    }

    #[test]
    fn model_only_change_keeps_the_body_byte_for_byte() {
        let updated = update_subagent_frontmatter(FILE, Some("cpa-gui/glm-5.3"), None, Some("Review the diff.\n\nKeep the report short."))
            .expect("a model change must still update the frontmatter");
        assert_eq!(updated, FILE.replace("model: inherit", "model: cpa-gui/glm-5.3"));
    }

    #[test]
    fn edited_prompt_replaces_the_body() {
        let updated = update_subagent_frontmatter(FILE, None, None, Some("New instructions."))
            .expect("an edited prompt must be written");
        assert_eq!(updated, "---\nname: reviewer\nmodel: inherit\ndescription: Reviews code\n---\n\nNew instructions.\n");
    }

    #[test]
    fn crlf_files_keep_their_line_endings() {
        let crlf = "---\r\nname: reviewer\r\nmodel: inherit\r\n---\r\n\r\nBody line.\r\n";
        let updated = update_subagent_frontmatter(crlf, None, Some("high"), Some("Body line."))
            .expect("a thought level change must be written");
        assert_eq!(updated, "---\r\nname: reviewer\r\nmodel: inherit\r\nthoughtLevel: high\r\n---\r\n\r\nBody line.\r\n");
    }

    #[test]
    fn crlf_multiline_body_is_not_rewritten_when_unchanged() {
        let crlf = "---\r\nname: reviewer\r\nmodel: inherit\r\n---\r\n\r\nFirst paragraph.\r\n\r\nSecond paragraph.\r\n";
        let edited = "First paragraph.\n\nSecond paragraph.";
        assert!(update_subagent_frontmatter(crlf, None, None, Some(edited)).is_none(), "a CRLF file whose body is unchanged must not be rewritten");
        let updated = update_subagent_frontmatter(crlf, Some("glm-5.3"), None, Some(edited))
            .expect("a model change must still be written");
        assert_eq!(updated, "---\r\nname: reviewer\r\nmodel: glm-5.3\r\n---\r\n\r\nFirst paragraph.\r\n\r\nSecond paragraph.\r\n");
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_zcode_model_catalog_editor(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>, config_directories: Option<AgentConfigDirectories>,
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    with_agent_dirs(config_directories, async move {
        let models = fetch_prepared_agent_models(AgentClient::ZCode, &gui_config_state.snapshot()?).await?;
        let home = home_dir(&app)?;
        let _guard = lock_agent_config_files()?;
        zcode_editor_snapshot(&home, &models.models)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_zcode_model_catalog_editor(
    app: AppHandle, gui_config_state: State<'_, GuiConfigState>, status_cache: State<'_, AgentConfigStatusCache>,
    request: ZCodeCatalogEditorSaveRequest, config_directories: Option<AgentConfigDirectories>,
    preserve_system_prompts: Option<bool>,
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    with_agent_dirs(config_directories, async move {
        let config = gui_config_state.snapshot()?;
        let models = fetch_prepared_agent_models(AgentClient::ZCode, &config).await?;
        let home = home_dir(&app)?;
        let model_prompts = (!preserve_system_prompts.unwrap_or(false)).then(|| {
            request.models.iter().map(|m| {
                let p = m.configuration.system_prompt.trim();
                (m.id.clone(), (!p.is_empty()).then(|| m.configuration.system_prompt.clone()))
            }).collect()
        });
        let snapshot = {
            let _guard = lock_agent_config_files()?;
            save_zcode_editor(&home, &models.models, request)?
        };
        let _ = status_cache.clear();
        if let Some(model_prompts) = model_prompts {
            sync_zcode_catalog_model_prompts(&app, &home, config.port, model_prompts).await?;
            let _guard = lock_agent_config_files()?;
            return zcode_editor_snapshot(&home, &models.models);
        }
        Ok(snapshot)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_zcode_subagent_config(
    app: AppHandle, config_directories: Option<AgentConfigDirectories>,
) -> Result<ZCodeSubagentConfigSnapshot, String> {
    with_agent_dirs(config_directories, async move {
        let home = home_dir(&app)?;
        let _guard = lock_agent_config_files()?;
        zcode_subagent_snapshot(&home)
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_zcode_subagent_config(
    app: AppHandle, request: ZCodeSubagentConfigSaveRequest, config_directories: Option<AgentConfigDirectories>,
) -> Result<ZCodeSubagentConfigSnapshot, String> {
    with_agent_dirs(config_directories, async move {
        let home = home_dir(&app)?;
        let _guard = lock_agent_config_files()?;
        save_zcode_subagent_config_inner(&home, request)
    }).await
}
