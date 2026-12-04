
pub(crate) fn infer_zcode_model_knowledge(model_id: &str) -> (Option<u64>, Option<u64>, bool, bool, Vec<String>) {
    let lower = model_id.to_ascii_lowercase();

    // 1. Gemini: 1M context, 128K output, vision, pdf
    if lower.contains("gemini") {
        return (Some(1_048_576), Some(128_000), true, true, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into()]);
    }

    // 2. GLM 5.x / 4.x
    if lower.contains("glm-5") || lower.contains("xopglm5") {
        return (Some(1_000_000), Some(128_000), true, false, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into(), "max".into()]);
    }
    if lower.contains("glm-4-flash") {
        return (Some(128_000), Some(16_384), true, false, vec!["disabled".into()]);
    }
    if lower.contains("glm-4") {
        return (Some(200_000), Some(131_072), true, false, vec!["disabled".into()]);
    }

    // 3. Kimi / Moonshot
    if lower.contains("kimi-k3") || lower.contains("k3-1") {
        return (Some(1_048_576), Some(131_072), true, false, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into(), "max".into()]);
    }
    if lower.contains("kimi-k2") {
        return (Some(262_144), Some(98_304), true, false, vec!["disabled".into()]);
    }
    if lower.contains("moonshot") {
        return (Some(131_072), Some(32_000), true, false, vec!["disabled".into()]);
    }

    // 4. Qwen
    if lower.contains("qwen3.8") || lower.contains("qwen3.7") {
        return (Some(1_000_000), Some(131_072), true, false, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into()]);
    }
    if lower.contains("qwen3") {
        return (Some(262_144), Some(65_536), true, false, vec!["disabled".into(), "enabled".into()]);
    }
    if lower.contains("qwen") {
        return (Some(131_072), Some(32_768), true, false, vec!["disabled".into()]);
    }

    // 5. DeepSeek
    if lower.contains("deepseek-v4") || lower.contains("xopdeepseekv4") {
        return (Some(1_000_000), Some(384_000), true, false, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into()]);
    }
    if lower.contains("deepseek") {
        return (Some(128_000), Some(64_000), true, false, vec!["disabled".into(), "enabled".into(), "low".into(), "high".into()]);
    }

    // 6. Step
    if lower.contains("step-5") || lower.contains("step-3.7") {
        return (Some(1_000_000), Some(128_000), true, false, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into(), "max".into()]);
    }
    if lower.contains("step") {
        return (Some(128_000), Some(64_000), true, false, vec!["disabled".into()]);
    }

    // 7. Spark (Spark X2.6 / 4.0 Ultra supports 1M context)
    if lower.contains("spark") {
        return (Some(1_000_000), Some(128_000), true, false, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into(), "max".into()]);
    }

    // 8. MiniMax
    if lower.contains("minimax-m3") || lower.contains("minimax-3") {
        return (Some(1_000_000), Some(128_000), true, false, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into()]);
    }
    if lower.contains("minimax") {
        return (Some(204_800), Some(32_000), true, false, vec!["disabled".into()]);
    }

    // 9. Claude
    if lower.contains("claude-3") {
        return (Some(200_000), Some(64_000), true, true, vec!["disabled".into(), "enabled".into(), "low".into(), "medium".into(), "high".into()]);
    }

    // 10. OpenAI / GPT
    if lower.contains("o1") || lower.contains("o3") {
        return (Some(200_000), Some(64_000), true, false, vec!["low".into(), "medium".into(), "high".into()]);
    }
    if lower.contains("gpt-4") || lower.contains("gpt-5") {
        return (Some(128_000), Some(16_384), true, false, vec!["disabled".into()]);
    }

    (None, None, false, false, vec![])
}

use std::fs;
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use super::*;
use crate::GuiConfigState;


// Model defaults must not depend on request history: a routed response or a
// rejected request does not establish a model's context limit or capabilities.
pub(crate) fn infer_zcode_model_knowledge_with_catalog(
    model_id: &str,
    catalog: &[crate::usage::ModelCapabilities],
) -> (Option<u64>, Option<u64>, bool, bool, Vec<String>) {
    let (mut cw, mut mot, img, pdf, rl) = infer_zcode_model_knowledge(model_id);
    if let Some(capabilities) = crate::usage::find_model_capabilities(catalog, model_id) {
        // A context/output limit of 0 means "unknown". Never propagate a
        // non-positive value: ZCode validates both fields as positive integers and
        // discards the whole personal provider config when one rule is invalid.
        cw = cw.or(capabilities.context_window.filter(|value| *value > 0));
        mot = mot.or(capabilities.max_output_tokens.filter(|value| *value > 0));
    }
    (cw, mot, img, pdf, rl)
}

pub(crate) const ZCODE_CPA_REASONING_MAP: &str = "reasoningLevel == \"none\" || reasoningLevel == \"disabled\" ? {\"thinking\": {\"type\": \"disabled\"}} : {\"thinking\": {\"type\": \"adaptive\"}, \"output_config\": {\"effort\": reasoningLevel}}";

/// ZCode requires `optionSpecs.maxOutputTokens` on manual model rules. When the
/// value is unknown the writers fall back to this default instead of dropping the
/// field: an omitted `maxOutputTokens` fails Zod validation of the whole
/// provider config and makes ZCode discard every custom provider in memory.
pub(crate) const ZCODE_MANUAL_MAX_OUTPUT_TOKENS_FALLBACK: u64 = 128_000;

/// Manual model rules also require a positive `properties.contextWindow`. When the
/// upstream catalog reports no limit (0 or unknown) the writer keeps the manual
/// rule valid with this fallback instead of persisting a non-positive value.
pub(crate) const ZCODE_MANUAL_CONTEXT_WINDOW_FALLBACK: u64 = 200_000;

/// Manual model rules must carry a non-empty `reasoningLevel.values` list; this
/// generic ladder keeps the rule valid when the catalog reports no levels.
pub(crate) const ZCODE_MANUAL_REASONING_LEVELS_FALLBACK: [&str; 3] = ["low", "medium", "high"];

/// ZCode rejects `reasoningLevel.values` when the list is empty or repeats a
/// level, so trim, drop blanks and deduplicate before rendering a rule.
pub(crate) fn sanitize_reasoning_levels(levels: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut sanitized = Vec::with_capacity(levels.len());
    for level in levels {
        let level = level.trim();
        if level.is_empty() || !seen.insert(level.to_string()) {
            continue;
        }
        sanitized.push(level.to_string());
    }
    sanitized
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ZCodeModelConfig {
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
pub(crate) struct ZCodeCatalogEditorModel {
    pub id: String,
    pub enabled: bool,
    pub configuration: ZCodeModelConfig,
    pub defaults: ZCodeModelConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ZCodeCatalogEditorSnapshot {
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

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ZCodeSubagentConfigSaveRequest {
    pub default_subagent_model: Option<String>,
    pub default_thought_level: Option<String>,
    pub subagents: Vec<ZCodeSubagentItem>,
}

fn parse_zcode_rule_properties(rule: &Value) -> (Option<u64>, Option<u64>, bool, bool, bool, bool, bool, bool) {
    let properties = rule.get("config").and_then(|c| c.get("properties"));
    let context_window = properties.and_then(|p| p.get("contextWindow")).and_then(Value::as_u64);
    let max_output_tokens = rule.get("config").and_then(|c| c.get("optionSpecs"))
        .and_then(|o| o.get("maxOutputTokens"))
        .and_then(|m| m.get("max")).and_then(Value::as_u64)
        .or_else(|| properties.and_then(|p| p.get("maxOutputTokens"))
            .and_then(|m| m.get("max")).and_then(Value::as_u64))
        .or_else(|| properties.and_then(|p| p.get("maxOutputTokens")).and_then(Value::as_u64));
    let input_format = properties.and_then(|p| p.get("inputFormat"));
    let supports_image = input_format.and_then(|f| f.get("supportsImage")).and_then(Value::as_bool).unwrap_or(true);
    let supports_pdf = input_format.and_then(|f| f.get("supportsPdf")).and_then(Value::as_bool).unwrap_or(false);
    let supports_video = input_format.and_then(|f| f.get("supportsVideo")).and_then(Value::as_bool).unwrap_or(false);
    let supports_json = properties.and_then(|p| p.get("supportsJsonSchemaOutput")).and_then(Value::as_bool).unwrap_or(true);
    let supports_search = properties.and_then(|p| p.get("supportsNativeWebSearch")).and_then(Value::as_bool).unwrap_or(true);
    let supports_system = properties.and_then(|p| p.get("supportsMidConversationSystem")).and_then(Value::as_bool).unwrap_or(true);
    (context_window, max_output_tokens, supports_image, supports_pdf, supports_video, supports_json, supports_search, supports_system)
}

fn parse_zcode_rule_reasoning(rule: &Value) -> (Option<Vec<String>>, Option<String>) {
    let option_specs = rule.get("config").and_then(|c| c.get("optionSpecs"));
    let reasoning = option_specs.and_then(|o| o.get("reasoningLevel"));
    let values = reasoning.map(|r| {
        r.get("values").and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>())
            .unwrap_or_default()
    });
    let map = reasoning.and_then(|r| r.get("map")).and_then(Value::as_str)
        .filter(|_| values.as_ref().is_some_and(|levels| !levels.is_empty()))
        .map(String::from);
    (values, map)
}

fn build_zcode_rule_object(model_id: &str, config: &ZCodeModelConfig, existing: Option<&Value>) -> Value {
    let mut rule = existing.cloned().unwrap_or_else(|| serde_json::json!({}));
    let entry = rule.as_object_mut().expect("ZCode model rule must be an object");
    entry.insert("providerId".into(), serde_json::json!(MANAGED_AGENT_PROVIDER_ID));
    entry.insert("modelId".into(), serde_json::json!(model_id));
    let cfg = ensure_json_object_entry(entry, "config");
    let mut properties = cfg.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(cw) = config.context_window.filter(|value| *value > 0) {
        properties.insert("contextWindow".into(), serde_json::json!(cw));
    } else if config.is_manual {
        // Manual rules require a positive contextWindow in ZCode's schema.
        properties.insert(
            "contextWindow".into(),
            serde_json::json!(ZCODE_MANUAL_CONTEXT_WINDOW_FALLBACK),
        );
    } else {
        properties.remove("contextWindow");
    }
    let input_format = ensure_json_object_entry(&mut properties, "inputFormat");
    input_format.extend(serde_json::json!({
        "supportsImage": config.supports_image,
        "supportsPdf": config.supports_pdf,
        "supportsVideo": config.supports_video,
    }).as_object().unwrap().clone());
    properties.insert("supportsJsonSchemaOutput".into(), serde_json::json!(config.supports_json_schema_output));
    properties.insert("supportsNativeWebSearch".into(), serde_json::json!(config.supports_native_web_search));
    properties.insert("supportsMidConversationSystem".into(), serde_json::json!(config.supports_mid_conversation_system));

    let mut option_specs = cfg.get("optionSpecs").and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(mot) = config.max_output_tokens.filter(|value| *value > 0) {
        let mot_obj = ensure_json_object_entry(&mut option_specs, "maxOutputTokens");
        mot_obj.insert("max".into(), serde_json::json!(mot));
        mot_obj.remove("map");
    } else if config.is_manual {
        option_specs.insert(
            "maxOutputTokens".into(),
            serde_json::json!({ "max": ZCODE_MANUAL_MAX_OUTPUT_TOKENS_FALLBACK }),
        );
    } else {
        option_specs.remove("maxOutputTokens");
    }
    let mut reasoning_levels = sanitize_reasoning_levels(&config.reasoning_levels);
    if reasoning_levels.is_empty() && config.is_manual {
        reasoning_levels = ZCODE_MANUAL_REASONING_LEVELS_FALLBACK.iter().map(|level| (*level).to_string()).collect();
    }
    if reasoning_levels.is_empty() {
        option_specs.remove("reasoningLevel");
    } else {
        let mut rl = option_specs.get("reasoningLevel").and_then(Value::as_object).cloned().unwrap_or_default();
        rl.insert("values".into(), serde_json::json!(reasoning_levels));
        if let Some(ref m) = config.reasoning_map {
            rl.insert("map".into(), serde_json::json!(m));
        } else {
            rl.insert("map".into(), serde_json::json!(ZCODE_CPA_REASONING_MAP));
        }
        option_specs.insert("reasoningLevel".into(), Value::Object(rl));
    }

    cfg.insert("properties".into(), Value::Object(properties));
    if !option_specs.is_empty() {
        cfg.insert("optionSpecs".into(), Value::Object(option_specs));
    } else {
        cfg.remove("optionSpecs");
    }
    if config.is_manual {
        cfg.insert("enabled".into(), serde_json::json!(true));
    }

    rule
}

pub(crate) fn zcode_editor_snapshot(
    home: &Path,
    available_models: &[AgentModelOption],
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    let config_dir = zcode_config_directory(home);
    let path = config_dir.join(ZCODE_PROVIDER_CONFIG_FILE);

    let (root_opt, configured) = if path.is_file() {
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read ZCode provider configuration: {e}"))?;
        let root = parse_agent_json_object(Some(&text), "ZCode provider_config.json")?;
        let is_configured = root.get("config")
            .and_then(|c| c.get("providerConfigRules"))
            .and_then(|r| r.get("providerRules"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().any(|p| p.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)))
            .unwrap_or(false);
        (Some(root), is_configured)
    } else {
        (None, false)
    };

    let mut personal_model_ids: Vec<String> = Vec::new();
    let mut has_personal_model_ids = false;
    let mut model_order: Vec<String> = Vec::new();
    let mut default_model: Option<String> = None;
    let mut manual_rules: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    let mut provider_rules: std::collections::HashMap<String, Value> = std::collections::HashMap::new();

    if let Some(ref root) = root_opt {
        if let Some(cfg) = root.get("config") {
            if let Some(dm) = cfg.get("defaultModelSelection").and_then(|d| d.get("modelId")).and_then(Value::as_str) {
                default_model = Some(dm.to_string());
            }
            if let Some(rules) = cfg.get("providerConfigRules").and_then(|p| p.get("providerRules")).and_then(Value::as_array) {
                if let Some(managed) = rules.iter().find(|p| p.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)) {
                    if let Some(pcfg) = managed.get("config") {
                        if let Some(pids) = pcfg.get("personalModelIds").and_then(Value::as_array) {
                            has_personal_model_ids = true;
                            personal_model_ids = pids.iter().filter_map(Value::as_str).map(String::from).collect();
                        }
                        if let Some(morder) = pcfg.get("modelOrder").and_then(Value::as_array) {
                            model_order = morder.iter().filter_map(Value::as_str).map(String::from).collect();
                        }
                    }
                }
            }
            if let Some(mrules) = cfg.get("modelConfigRules") {
                if let Some(arr) = mrules.get("manualProviderModelRules").and_then(Value::as_array) {
                    for r in arr {
                        if r.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID) {
                            if let Some(mid) = r.get("modelId").and_then(Value::as_str) {
                                manual_rules.insert(mid.to_string(), r.clone());
                            }
                        }
                    }
                }
                if let Some(arr) = mrules.get("providerModelRules").and_then(Value::as_array) {
                    for r in arr {
                        if r.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID) {
                            if let Some(mid) = r.get("modelId").and_then(Value::as_str) {
                                provider_rules.insert(mid.to_string(), r.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    let mut editor_models = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    let (default_system_prompt, model_prompt_overrides) = zcode_model_system_prompts_for_editor(home);

    let catalog = crate::usage::load_model_capabilities_snapshot();
    for option in available_models {
        seen_ids.insert(option.name.clone());
        let (inferred_cw, inferred_mot, inferred_img, inferred_pdf, inferred_rl) = infer_zcode_model_knowledge_with_catalog(&option.name, &catalog);

        let effective_default_cw = match option.context_window {
            Some(500_000) | None => inferred_cw.or(option.context_window),
            Some(cw) => Some(cw).or(inferred_cw),
        };

        let model_system_prompt = model_prompt_overrides
            .get(&option.name)
            .cloned()
            .unwrap_or_else(|| default_system_prompt.clone());

        let default_config = ZCodeModelConfig {
            context_window: effective_default_cw,
            max_output_tokens: inferred_mot,
            supports_image: inferred_img,
            supports_pdf: inferred_pdf,
            supports_video: false,
            supports_json_schema_output: true,
            supports_native_web_search: true,
            supports_mid_conversation_system: true,
            reasoning_levels: if inferred_rl.is_empty() { option.reasoning_levels.clone() } else { inferred_rl },
            reasoning_map: Some(ZCODE_CPA_REASONING_MAP.to_string()),
            is_manual: false,
            system_prompt: default_system_prompt.clone(),
        };

        let configuration = if let Some(manual_rule) = manual_rules.get(&option.name) {
            let (cw, mot, img, pdf, vid, json_out, search, sys) = parse_zcode_rule_properties(manual_rule);
            let (rl, map) = parse_zcode_rule_reasoning(manual_rule);
            let effective_cw = cw.or(default_config.context_window);
            ZCodeModelConfig {
                context_window: effective_cw,
                max_output_tokens: mot.or(default_config.max_output_tokens),
                supports_image: img,
                supports_pdf: pdf,
                supports_video: vid,
                supports_json_schema_output: json_out,
                supports_native_web_search: search,
                supports_mid_conversation_system: sys,
                reasoning_map: if rl.is_some() { map } else { default_config.reasoning_map.clone() },
                reasoning_levels: rl.unwrap_or_else(|| default_config.reasoning_levels.clone()),
                is_manual: true,
                system_prompt: model_system_prompt,
            }
        } else if let Some(prov_rule) = provider_rules.get(&option.name) {
            let (cw, mot, img, pdf, vid, json_out, search, sys) = parse_zcode_rule_properties(prov_rule);
            let (rl, map) = parse_zcode_rule_reasoning(prov_rule);
            let effective_cw = cw.or(default_config.context_window);
            ZCodeModelConfig {
                context_window: effective_cw,
                max_output_tokens: mot.or(default_config.max_output_tokens),
                supports_image: img,
                supports_pdf: pdf,
                supports_video: vid,
                supports_json_schema_output: json_out,
                supports_native_web_search: search,
                supports_mid_conversation_system: sys,
                reasoning_map: if rl.is_some() { map } else { default_config.reasoning_map.clone() },
                reasoning_levels: rl.unwrap_or_else(|| default_config.reasoning_levels.clone()),
                is_manual: false,
                system_prompt: model_system_prompt,
            }
        } else {
            ZCodeModelConfig {
                system_prompt: model_system_prompt,
                ..default_config.clone()
            }
        };

        let enabled = if !has_personal_model_ids {
            true
        } else {
            personal_model_ids.contains(&option.name)
        };

        editor_models.push(ZCodeCatalogEditorModel {
            id: option.name.clone(),
            enabled,
            configuration,
            defaults: default_config,
        });
    }

    for (mid, manual_rule) in &manual_rules {
        if !seen_ids.contains(mid) {
            let (cw, mot, img, pdf, vid, json_out, search, sys) = parse_zcode_rule_properties(manual_rule);
            let (rl, map) = parse_zcode_rule_reasoning(manual_rule);
            let model_prompt = model_prompt_overrides
                .get(mid)
                .cloned()
                .unwrap_or_else(|| default_system_prompt.clone());
            let cfg = ZCodeModelConfig {
                context_window: cw,
                max_output_tokens: mot,
                supports_image: img,
                supports_pdf: pdf,
                supports_video: vid,
                supports_json_schema_output: json_out,
                supports_native_web_search: search,
                supports_mid_conversation_system: sys,
                reasoning_levels: rl.unwrap_or_default(),
                reasoning_map: map.clone(),
                is_manual: true,
                system_prompt: model_prompt,
            };
            let defaults_cfg = ZCodeModelConfig {
                system_prompt: default_system_prompt.clone(),
                ..cfg.clone()
            };
            let enabled = personal_model_ids.contains(mid);
            editor_models.push(ZCodeCatalogEditorModel {
                id: mid.clone(),
                enabled,
                configuration: cfg,
                defaults: defaults_cfg,
            });
        }
    }

    if !model_order.is_empty() {
        let order_map: std::collections::HashMap<&str, usize> = model_order
            .iter()
            .enumerate()
            .map(|(i, name)| (name.as_str(), i))
            .collect();
        editor_models.sort_by_key(|m| order_map.get(m.id.as_str()).copied().unwrap_or(usize::MAX));
    }

    let final_model_order = if model_order.is_empty() {
        editor_models.iter().map(|m| m.id.clone()).collect()
    } else {
        let mut order = model_order;
        for m in &editor_models {
            if !order.contains(&m.id) {
                order.push(m.id.clone());
            }
        }
        order
    };

    Ok(ZCodeCatalogEditorSnapshot {
        models: editor_models,
        model_order: final_model_order,
        default_model,
        configured,
    })
}

pub(crate) fn save_zcode_editor(
    home: &Path,
    available_models: &[AgentModelOption],
    request: ZCodeCatalogEditorSaveRequest,
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    let config_dir = zcode_config_directory(home);
    fs::create_dir_all(&config_dir)
        .map_err(|e| format!("Failed to create ZCode config directory: {e}"))?;
    let path = config_dir.join(ZCODE_PROVIDER_CONFIG_FILE);

    let mut root = if path.is_file() {
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read ZCode provider configuration: {e}"))?;
        parse_agent_json_object(Some(&text), "ZCode provider_config.json")?
    } else {
        let mut base = Map::new();
        base.insert("schemaVersion".into(), serde_json::json!(1));
        base.insert("config".into(), serde_json::json!({
            "providerOrder": [MANAGED_AGENT_PROVIDER_ID],
            "providerConfigRules": {
                "providerRules": []
            },
            "modelConfigRules": {
                "providerModelRules": [],
                "manualProviderModelRules": []
            }
        }));
        base
    };

    let config = ensure_json_object_entry(&mut root, "config");
    let provider_rules_sec = ensure_json_object_entry(config, "providerConfigRules");
    let rules = provider_rules_sec
        .entry("providerRules")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .ok_or("ZCode providerRules must be an array")?;

    let managed_index = rules.iter().position(|r| r.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID));
    let mut managed = managed_index.and_then(|idx| rules.get(idx)).cloned().unwrap_or_else(|| serde_json::json!({
        "providerId": MANAGED_AGENT_PROVIDER_ID,
        "providerName": "EasyCLIProxyAPI",
        "enabled": true,
        "config": {
            "group": "standard-personal",
            "access": { "type": "api-key", "apiKey": "" },
            "api": { "type": "anthropic-messages", "baseUrl": "" }
        }
    }));
    let managed_obj = managed.as_object_mut().ok_or("ZCode managed provider must be an object")?;
    let provider_cfg = ensure_json_object_entry(managed_obj, "config");

    let requested_ids = request.models.iter().map(|model| model.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    // The request carries the complete current catalog, so ids that are absent
    // from it are disabled or deleted models and must not be kept alive.
    let enabled_id_strings: Vec<String> = request
        .models
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.id.clone())
        .collect();
    let enabled_ids: Vec<Value> = enabled_id_strings
        .iter()
        .map(|id| serde_json::json!(id))
        .collect();
    provider_cfg.insert("personalModelIds".into(), Value::Array(enabled_ids));
    let order_ids: Vec<Value> = request.model_order.iter().map(|id| serde_json::json!(id)).collect();
    provider_cfg.insert("modelOrder".into(), Value::Array(order_ids));

    if let Some(idx) = managed_index {
        rules[idx] = managed;
    } else {
        rules.push(managed);
    }

    if !enabled_id_strings.is_empty() {
        let needs_default_fallback = config
            .get("defaultModelSelection")
            .is_some_and(|selection| {
                selection.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)
                    && selection
                        .get("modelId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| !enabled_id_strings.iter().any(|enabled| enabled == id))
            });
        if needs_default_fallback {
            let next_default = request
                .model_order
                .iter()
                .find(|id| enabled_id_strings.iter().any(|enabled| enabled == *id))
                .unwrap_or(&enabled_id_strings[0]);
            config.insert(
                "defaultModelSelection".into(),
                serde_json::json!({
                    "providerId": MANAGED_AGENT_PROVIDER_ID,
                    "modelId": next_default,
                }),
            );
        }
    }

    let mut new_provider_rules = Vec::new();
    let mut new_manual_rules = Vec::new();
    let existing_rules = config.get("modelConfigRules").into_iter()
        .flat_map(|section| ["providerModelRules", "manualProviderModelRules"].into_iter()
            .filter_map(|key| section.get(key).and_then(Value::as_array)))
        .flatten()
        .filter(|rule| rule.get("providerId").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID))
        .filter_map(|rule| Some((rule.get("modelId")?.as_str()?.to_string(), rule.clone())))
        .collect::<std::collections::HashMap<_, _>>();
    for model in &request.models {
        let rule_obj = build_zcode_rule_object(&model.id, &model.configuration, existing_rules.get(&model.id));
        if model.configuration.is_manual {
            new_manual_rules.push(rule_obj);
        } else {
            new_provider_rules.push(rule_obj);
        }
    }

    let model_rules_sec = ensure_json_object_entry(config, "modelConfigRules");
    {
        let provider_model_rules = model_rules_sec
            .entry("providerModelRules")
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .ok_or("providerModelRules must be an array")?;
        provider_model_rules.retain(|r| {
            r.get("providerId").and_then(Value::as_str) != Some(MANAGED_AGENT_PROVIDER_ID)
                || !r.get("modelId").and_then(Value::as_str).map(|id| requested_ids.contains(id)).unwrap_or(false)
        });
        provider_model_rules.extend(new_provider_rules);
    }
    {
        let manual_model_rules = model_rules_sec
            .entry("manualProviderModelRules")
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .ok_or("manualProviderModelRules must be an array")?;
        manual_model_rules.retain(|r| {
            r.get("providerId").and_then(Value::as_str) != Some(MANAGED_AGENT_PROVIDER_ID)
                || !r.get("modelId").and_then(Value::as_str).map(|id| requested_ids.contains(id)).unwrap_or(false)
        });
        manual_model_rules.extend(new_manual_rules);
    }

    let rendered = render_agent_json(root, "ZCode provider configuration")?;
    fs::write(&path, rendered)
        .map_err(|e| format!("Failed to save ZCode provider configuration: {e}"))?;

    zcode_editor_snapshot(home, available_models)
}

fn parse_subagent_markdown(file_path: &Path) -> Option<ZCodeSubagentItem> {
    let content = fs::read_to_string(file_path).ok()?;
    let prefix_len = if content.starts_with("---\r\n") {
        5
    } else if content.starts_with("---\n") {
        4
    } else {
        return None;
    };
    let rest = &content[prefix_len..];
    let (end_idx, sep_len) = if let Some(idx) = rest.find("\r\n---") {
        (idx, 5)
    } else if let Some(idx) = rest.find("\n---") {
        (idx, 4)
    } else {
        return None;
    };
    let frontmatter = &rest[..end_idx];
    let after_sep = &rest[end_idx + sep_len..];
    let body_text = after_sep
        .strip_prefix("\r\n")
        .or_else(|| after_sep.strip_prefix('\n'))
        .unwrap_or(after_sep)
        .trim()
        .to_string();

    let mut name = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let mut description = String::new();
    let mut model: Option<String> = None;
    let mut thought_level: Option<String> = None;
    let mut tools: Vec<String> = Vec::new();

    for line in frontmatter.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("name:") {
            let v = val.trim().trim_matches('"').trim_matches('\'');
            if !v.is_empty() { name = v.to_string(); }
        } else if let Some(val) = trimmed.strip_prefix("description:") {
            let v = val.trim().trim_matches('"').trim_matches('\'');
            description = v.to_string();
        } else if let Some(val) = trimmed.strip_prefix("model:") {
            let v = val.trim().trim_matches('"').trim_matches('\'');
            // Report the literal value: the editor needs to tell a pinned model apart from
            // "inherit", and the save path only writes when something actually changed.
            if !v.is_empty() { model = Some(v.to_string()); }
        } else if let Some(val) = trimmed.strip_prefix("thoughtLevel:") {
            let v = val.trim().trim_matches('"').trim_matches('\'');
            if !v.is_empty() { thought_level = Some(v.to_string()); }
        } else if let Some(val) = trimmed.strip_prefix("tools:") {
            let v = val.trim().trim_matches('[').trim_matches(']');
            tools = v.split(',').map(|s| s.trim().trim_matches('"').trim_matches('\'').to_string()).filter(|s| !s.is_empty()).collect();
        }
    }

    Some(ZCodeSubagentItem {
        name,
        description,
        file_path: file_path.to_string_lossy().to_string(),
        model,
        thought_level,
        tools,
        system_prompt: Some(body_text),
    })
}

pub(crate) fn zcode_subagent_snapshot(home: &Path) -> Result<ZCodeSubagentConfigSnapshot, String> {
    let config_dir = zcode_config_directory(home);
    let settings_path = config_dir.join("setting.json");

    let mut default_subagent_model = None;
    let mut default_thought_level = None;

    if settings_path.is_file() {
        if let Ok(content) = fs::read_to_string(&settings_path) {
            if let Ok(val) = serde_json::from_str::<Value>(&content) {
                if let Some(m) = val.get("defaultSubagentModel").and_then(Value::as_str) {
                    if !m.is_empty() { default_subagent_model = Some(m.to_string()); }
                }
                if let Some(tl) = val.get("defaultThoughtLevel").and_then(Value::as_str) {
                    if !tl.is_empty() { default_thought_level = Some(tl.to_string()); }
                }
            }
        }
    }

    let mut subagents = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();

    let mut candidate_dirs = Vec::new();
    if agent_config_directory("zcode").is_some() {
        let root = if config_dir.file_name().is_some_and(|name| name == "v2") {
            config_dir.parent().unwrap_or(&config_dir)
        } else {
            &config_dir
        };
        candidate_dirs.extend([root.join("agents"), root.join("cli/plugins/cache"), root.join("skills")]);
    } else {
        if let Some(base) = zcode_data_base_dir(home) {
            candidate_dirs.push(base.join(".zcode/agents"));
            candidate_dirs.push(base.join(".zcode/cli/plugins/cache"));
            candidate_dirs.push(base.join(".zcode/skills"));
        }
        candidate_dirs.push(home.join(".zcode/agents"));
        candidate_dirs.push(home.join(".zcode/cli/plugins/cache"));
        candidate_dirs.push(home.join(".zcode/skills"));
    }

    for dir in candidate_dirs {
        if !dir.is_dir() { continue; }
        if dir.ends_with("cache") || dir.ends_with("skills") {
            collect_subagents_from_cache(&dir, &mut subagents, &mut seen_paths);
        } else {
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("md") {
                        if seen_paths.insert(p.clone()) {
                            if let Some(item) = parse_subagent_markdown(&p) {
                                subagents.push(item);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(ZCodeSubagentConfigSnapshot {
        default_subagent_model,
        default_thought_level,
        subagents,
    })
}

fn collect_subagents_from_cache(
    dir: &Path,
    subagents: &mut Vec<ZCodeSubagentItem>,
    seen_paths: &mut std::collections::HashSet<PathBuf>,
) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        if let Ok(entries) = fs::read_dir(&current) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    if p.file_name().and_then(|s| s.to_str()) == Some("agents") {
                        if let Ok(agent_entries) = fs::read_dir(&p) {
                            for agent_entry in agent_entries.flatten() {
                                let ap = agent_entry.path();
                                if ap.extension().and_then(|s| s.to_str()) == Some("md") {
                                    if seen_paths.insert(ap.clone()) {
                                        if let Some(item) = parse_subagent_markdown(&ap) {
                                            subagents.push(item);
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        stack.push(p);
                    }
                }
            }
        }
    }
}

pub(crate) fn save_zcode_subagent_config_inner(
    home: &Path,
    request: ZCodeSubagentConfigSaveRequest,
) -> Result<ZCodeSubagentConfigSnapshot, String> {
    let config_dir = zcode_config_directory(home);
    let settings_path = config_dir.join("setting.json");

    let mut val = if settings_path.is_file() {
        let content = fs::read_to_string(&settings_path)
            .map_err(|e| format!("Failed to read ZCode settings: {e}"))?;
        serde_json::from_str::<Value>(&content)
            .map_err(|e| format!("Failed to parse ZCode settings: {e}"))?
    } else {
        fs::create_dir_all(&config_dir)
            .map_err(|e| format!("Failed to create ZCode config directory: {e}"))?;
        serde_json::json!({})
    };
    let obj = val.as_object_mut()
        .ok_or_else(|| "ZCode settings must be a JSON object".to_string())?;
    if let Some(ref m) = request.default_subagent_model {
        obj.insert("defaultSubagentModel".into(), serde_json::json!(m));
    } else {
        obj.remove("defaultSubagentModel");
    }
    if let Some(ref tl) = request.default_thought_level {
        obj.insert("defaultThoughtLevel".into(), serde_json::json!(tl));
    } else {
        obj.remove("defaultThoughtLevel");
    }
    let rendered = serde_json::to_string_pretty(&val)
        .map_err(|e| format!("Failed to serialize ZCode settings: {e}"))?;
    fs::write(&settings_path, rendered)
        .map_err(|e| format!("Failed to write ZCode settings: {e}"))?;

    let existing_snapshot = zcode_subagent_snapshot(home)?;
    let allowed_paths: std::collections::HashSet<PathBuf> = existing_snapshot
        .subagents
        .iter()
        .map(|item| PathBuf::from(&item.file_path))
        .collect();

    for sub in &request.subagents {
        let p = Path::new(&sub.file_path);
        if !allowed_paths.contains(p) || !p.is_file() {
            continue;
        }
        if let Ok(content) = fs::read_to_string(p) {
            if let Some(updated) = update_subagent_frontmatter(
                &content,
                sub.model.as_deref(),
                sub.thought_level.as_deref(),
                sub.system_prompt.as_deref(),
            ) {
                fs::write(p, updated)
                    .map_err(|e| format!("Failed to write ZCode subagent {}: {e}", p.display()))?;
            }
        }
    }

    zcode_subagent_snapshot(home)
}

fn update_subagent_frontmatter(
    content: &str,
    model: Option<&str>,
    thought_level: Option<&str>,
    system_prompt: Option<&str>,
) -> Option<String> {
    let prefix_len = if content.starts_with("---\r\n") {
        5
    } else if content.starts_with("---\n") {
        4
    } else {
        return None;
    };
    let rest = &content[prefix_len..];
    let (end_idx, _sep_len) = if let Some(idx) = rest.find("\r\n---") {
        (idx, 5)
    } else if let Some(idx) = rest.find("\n---") {
        (idx, 4)
    } else {
        return None;
    };
    let frontmatter = &rest[..end_idx];
    let original_tail = &rest[end_idx..];

    let original_lines: Vec<String> = frontmatter.lines().map(String::from).collect();
    let mut lines = original_lines.clone();
    let mut has_model = false;
    let mut has_thought = false;
    let newline = if content.starts_with("---\r\n") { "\r\n" } else { "\n" };

    // An absent value means "keep what the file already says"; only a real change rewrites
    // the line, so a plain refresh of the dialog cannot churn every subagent file.
    for line in lines.iter_mut() {
        let trimmed = line.trim();
        if trimmed.starts_with("model:") {
            has_model = true;
            match model.filter(|s| !s.trim().is_empty()) {
                Some(m) if trimmed != format!("model: {m}") => *line = format!("model: {m}"),
                Some(_) => {}
                None if !trimmed.starts_with("model: inherit") => *line = "model: inherit".into(),
                None => {}
            }
        } else if trimmed.starts_with("thoughtLevel:") {
            has_thought = true;
            match thought_level.filter(|s| !s.trim().is_empty()) {
                Some(tl) if trimmed != format!("thoughtLevel: {tl}") => {
                    *line = format!("thoughtLevel: {tl}")
                }
                Some(_) => {}
                None if !trimmed.starts_with("thoughtLevel: inherit") => {
                    *line = "thoughtLevel: inherit".into()
                }
                None => {}
            }
        }
    }

    if !has_model {
        if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
            lines.push(format!("model: {m}"));
        }
    }
    if !has_thought {
        if let Some(tl) = thought_level.filter(|s| !s.trim().is_empty()) {
            lines.push(format!("thoughtLevel: {tl}"));
        }
    }

    let Some(next_prompt) = system_prompt else {
        return Some(format!("---{newline}{}{}", lines.join(newline), original_tail));
    };
    let normalized = next_prompt.replace("\r\n", "\n");
    let body = normalized.trim();
    // The editor shows `body`, so an unchanged body means "keep the original tail verbatim",
    // including its trailing spaces and closing newline. Only an edit re-serializes the file.
    let prompt_unchanged = subagent_body_text(original_tail) == body;
    if prompt_unchanged && lines == original_lines {
        return None;
    }
    if prompt_unchanged {
        return Some(format!("---{newline}{}{}", lines.join(newline), original_tail));
    }
    if body.is_empty() {
        return Some(format!("---{newline}{}{newline}---{newline}", lines.join(newline)));
    }
    Some(format!(
        "---{newline}{}{newline}---{newline}{newline}{body}{newline}",
        lines.join(newline)
    ))
}

/// Body text after the closing `---` fence in the same form the editor shows it, so an
/// untouched body is not mistaken for an edited one.
fn subagent_body_text(tail: &str) -> String {
    let after_fence = if let Some(rest) = tail.strip_prefix("\r\n---") {
        rest
    } else if let Some(rest) = tail.strip_prefix("\n---") {
        rest
    } else {
        tail
    };
    after_fence
        .strip_prefix("\r\n")
        .or_else(|| after_fence.strip_prefix('\n'))
        .unwrap_or(after_fence)
        .trim()
        // The editor compares LF text; a CRLF file must not look edited just for its endings.
        .replace("\r\n", "\n")
}

#[cfg(test)]
mod subagent_frontmatter_tests {
    use super::update_subagent_frontmatter;

    const FILE: &str = "---\nname: reviewer\nmodel: inherit\ndescription: Reviews code\n---\n\nReview the diff.\n\nKeep the report short.  \n";

    #[test]
    fn unchanged_prompt_and_model_skip_the_write() {
        let updated =
            update_subagent_frontmatter(FILE, None, None, Some("Review the diff.\n\nKeep the report short."));
        assert!(updated.is_none(), "an unchanged subagent must not be rewritten, got {updated:?}");
    }

    #[test]
    fn model_only_change_keeps_the_body_byte_for_byte() {
        let updated = update_subagent_frontmatter(
            FILE,
            Some("cpa-gui/glm-5.3"),
            None,
            Some("Review the diff.\n\nKeep the report short."),
        )
        .expect("a model change must still update the frontmatter");
        assert_eq!(updated, FILE.replace("model: inherit", "model: cpa-gui/glm-5.3"));
    }

    #[test]
    fn edited_prompt_replaces_the_body() {
        let updated = update_subagent_frontmatter(FILE, None, None, Some("New instructions."))
            .expect("an edited prompt must be written");
        assert_eq!(
            updated,
            "---\nname: reviewer\nmodel: inherit\ndescription: Reviews code\n---\n\nNew instructions.\n"
        );
    }

    #[test]
    fn crlf_files_keep_their_line_endings() {
        let crlf = "---\r\nname: reviewer\r\nmodel: inherit\r\n---\r\n\r\nBody line.\r\n";
        let updated = update_subagent_frontmatter(crlf, None, Some("high"), Some("Body line."))
            .expect("a thought level change must be written");
        assert_eq!(
            updated,
            "---\r\nname: reviewer\r\nmodel: inherit\r\nthoughtLevel: high\r\n---\r\n\r\nBody line.\r\n"
        );
    }

    #[test]
    fn crlf_multiline_body_is_not_rewritten_when_unchanged() {
        let crlf = "---\r\nname: reviewer\r\nmodel: inherit\r\n---\r\n\r\nFirst paragraph.\r\n\r\nSecond paragraph.\r\n";
        // What the editor submits: the trimmed body as LF text.
        let edited = "First paragraph.\n\nSecond paragraph.";
        assert!(
            update_subagent_frontmatter(crlf, None, None, Some(edited)).is_none(),
            "a CRLF file whose body is unchanged must not be rewritten"
        );
        let updated = update_subagent_frontmatter(crlf, Some("glm-5.3"), None, Some(edited))
            .expect("a model change must still be written");
        assert_eq!(
            updated,
            "---\r\nname: reviewer\r\nmodel: glm-5.3\r\n---\r\n\r\nFirst paragraph.\r\n\r\nSecond paragraph.\r\n"
        );
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_zcode_model_catalog_editor(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES
        .scope(directories, async move {
            get_zcode_model_catalog_editor_in_directories(app, gui_config_state).await
        })
        .await
}

pub(crate) async fn get_zcode_model_catalog_editor_in_directories(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    let config = gui_config_state.snapshot()?;
    let models = fetch_prepared_agent_models(AgentClient::ZCode, &config).await?;
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    let _guard = crate::AGENT_CONFIG_FILE_LOCK
        .lock()
        .map_err(|_| "Agent configuration file lock is poisoned")?;
    zcode_editor_snapshot(&home, &models.models)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_zcode_model_catalog_editor(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    status_cache: crate::runtime::State<'_, AgentConfigStatusCache>,
    request: ZCodeCatalogEditorSaveRequest,
    config_directories: Option<AgentConfigDirectories>,
    preserve_system_prompts: Option<bool>,
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES
        .scope(directories, async move {
            save_zcode_model_catalog_editor_in_directories(
                app,
                gui_config_state,
                status_cache,
                request,
                preserve_system_prompts.unwrap_or(false),
            )
            .await
        })
        .await
}

pub(crate) async fn save_zcode_model_catalog_editor_in_directories(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    status_cache: crate::runtime::State<'_, AgentConfigStatusCache>,
    request: ZCodeCatalogEditorSaveRequest,
    preserve_system_prompts: bool,
) -> Result<ZCodeCatalogEditorSnapshot, String> {
    let config = gui_config_state.snapshot()?;
    let models = fetch_prepared_agent_models(AgentClient::ZCode, &config).await?;
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    // The model settings dialog no longer edits prompts. A stale catalog snapshot
    // (including a reset to recommended model settings) must not overwrite their rules.
    let model_prompts = (!preserve_system_prompts).then(|| {
        request
            .models
            .iter()
            .map(|m| {
                let prompt = m.configuration.system_prompt.trim();
                (
                    m.id.clone(),
                    (!prompt.is_empty()).then(|| m.configuration.system_prompt.clone()),
                )
            })
            .collect()
    });
    {
        let _guard = crate::AGENT_CONFIG_FILE_LOCK
            .lock()
            .map_err(|_| "Agent configuration file lock is poisoned")?;
        save_zcode_editor(&home, &models.models, request)?;
    }
    if let Some(model_prompts) = model_prompts {
        sync_zcode_catalog_model_prompts(&app, &home, config.port, model_prompts).await?;
    }
    let _ = status_cache.clear();
    let _guard = crate::AGENT_CONFIG_FILE_LOCK
        .lock()
        .map_err(|_| "Agent configuration file lock is poisoned")?;
    zcode_editor_snapshot(&home, &models.models)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_zcode_subagent_config(
    app: crate::runtime::AppHandle,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<ZCodeSubagentConfigSnapshot, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES
        .scope(directories, async move {
            get_zcode_subagent_config_in_directories(app).await
        })
        .await
}

pub(crate) async fn get_zcode_subagent_config_in_directories(
    app: crate::runtime::AppHandle,
) -> Result<ZCodeSubagentConfigSnapshot, String> {
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    let _guard = crate::AGENT_CONFIG_FILE_LOCK
        .lock()
        .map_err(|_| "Agent configuration file lock is poisoned")?;
    zcode_subagent_snapshot(&home)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_zcode_subagent_config(
    app: crate::runtime::AppHandle,
    request: ZCodeSubagentConfigSaveRequest,
    config_directories: Option<AgentConfigDirectories>,
) -> Result<ZCodeSubagentConfigSnapshot, String> {
    let directories = validate_agent_config_directories(config_directories)?;
    AGENT_CONFIG_DIRECTORIES
        .scope(directories, async move {
            save_zcode_subagent_config_in_directories(app, request).await
        })
        .await
}

pub(crate) async fn save_zcode_subagent_config_in_directories(
    app: crate::runtime::AppHandle,
    request: ZCodeSubagentConfigSaveRequest,
) -> Result<ZCodeSubagentConfigSnapshot, String> {
    let home = app.path().home_dir().map_err(|_| "Failed to get user directory")?;
    let _guard = crate::AGENT_CONFIG_FILE_LOCK
        .lock()
        .map_err(|_| "Agent configuration file lock is poisoned")?;
    save_zcode_subagent_config_inner(&home, request)
}
