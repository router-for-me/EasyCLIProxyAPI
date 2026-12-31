use super::*;
use serde_json::{json, Map as JsonMap, Value as JsonValue};
use serde_norway::{Mapping as YamlMap, Value as YamlValue};
use std::collections::{BTreeSet, HashMap};
use toml_edit::{value as toml_val, Array as TomlArray, DocumentMut as TomlDoc, Item as TomlItem, Table as TomlTable};

const OPENCODE_FALLBACK_CONTEXT_WINDOW: u64 = 500_000;
const OPENCODE_FALLBACK_OUTPUT_TOKENS: u64 = 128_000;
const ZCODE_CPA_REASONING_MAP: &str = super::zcode::ZCODE_CPA_REASONING_MAP;
const DEEPSEEK_HARNESS_CORDIS_PATCH_HEADER: &str = "\
# Your patch layer for this dsh profile, applied after every bundle layer:
# a top-level YAML array of loader patch entries (id-targeted config
# overrides, disables, and insert lists; `!!js` expressions allowed).
";

const CLAUDE_DESKTOP_PROFILE_KEYS: &[&str] = &[
    "disableDeploymentModeChooser", "inferenceGatewayApiKey", "inferenceGatewayAuthScheme",
    "inferenceGatewayBaseUrl", "inferenceProvider", "inferenceCredentialKind", "inferenceModels",
    "modelDiscoveryEnabled", "bootstrapEnabled", "selfHostedUrl",
];

const CLAUDE_CODE_MANAGED_ENV_KEYS: &[&str] = &[
    "ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_FABLE_MODEL",
    "EASYCLIPROXY_MANAGE_CLAUDE_CODE_DEFAULT_MODEL",
    "EASYCLIPROXY_MANAGE_CLAUDE_CODE_SUBAGENT_MODEL",
    CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV, CLAUDE_CODE_MAX_CONTEXT_TOKENS_ENV,
    CLAUDE_CODE_AUTO_COMPACT_WINDOW_ENV,
    CLAUDE_AUTOCOMPACT_PCT_OVERRIDE_ENV, DISABLE_AUTO_COMPACT_ENV,
    CLAUDE_CODE_MANAGED_MODEL_SETTINGS_ENV, CLAUDE_CODE_MANAGED_STARTUP_MODEL_ENV,
    "CLAUDE_CODE_SUBAGENT_MODEL", "CLAUDE_CODE_EFFORT_LEVEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME", "ANTHROPIC_DEFAULT_OPUS_MODEL_DESCRIPTION",
    "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME", "ANTHROPIC_DEFAULT_SONNET_MODEL_DESCRIPTION",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME", "ANTHROPIC_DEFAULT_HAIKU_MODEL_DESCRIPTION",
    "ANTHROPIC_DEFAULT_FABLE_MODEL_NAME", "ANTHROPIC_DEFAULT_FABLE_MODEL_DESCRIPTION",
    "ANTHROPIC_CUSTOM_MODEL_OPTION", "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME",
    "ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION",
];

const CODEX_MANAGED_ROOT_KEYS: [&str; 6] = [
    "model_provider", "model", "model_catalog_json",
    "forced_login_method", "profile", "cli_auth_credentials_store",
];
const CODEX_MANAGED_PROVIDER_KEYS: [&str; 8] = [
    "name", "base_url", "wire_api", "experimental_bearer_token",
    "requires_openai_auth", "supports_standalone_web_search",
    "env_key", "env_key_instructions",
];

struct TomlClientSpec {
    label: &'static str,
    provider_section: Option<(&'static str, &'static [&'static str])>,
    model_section: &'static str,
    default_section: Option<&'static str>,
    default_key: &'static str,
}

const KIMI_CODE_SPEC: TomlClientSpec = TomlClientSpec {
    label: "Kimi Code",
    provider_section: Some(("providers", &["type", "base_url", "api_key"])),
    model_section: "models",
    default_section: None,
    default_key: "default_model",
};
const GROK_BUILD_SPEC: TomlClientSpec = TomlClientSpec {
    label: "Grok Build",
    provider_section: None,
    model_section: "model",
    default_section: Some("models"),
    default_key: "default",
};

// ── Shared primitives (reasoning, JSON/JSON5, YAML, TOML) ──────────────────

fn default_reasoning_effort(levels: &[String]) -> Option<String> {
    ["xhigh", "max", "high"]
        .iter()
        .find_map(|p| levels.iter().find(|l| l.eq_ignore_ascii_case(p)).cloned())
        .or_else(|| levels.first().cloned())
}

pub(crate) fn update_workbuddy_reasoning_fields(entry: &mut JsonValue, levels: &[String]) {
    if levels.is_empty() { return; }
    let entry = entry.as_object_mut().expect("model entry must be an object");
    entry.entry("supportsReasoning").or_insert_with(|| json!(true));
    entry.entry("onlyReasoning").or_insert_with(|| json!(true));
    let mut obj = entry.remove("reasoning").and_then(|v| v.as_object().cloned()).unwrap_or_default();
    obj.entry("canDisableThinking").or_insert_with(|| json!(false));
    obj.entry("defaultEffort").or_insert_with(|| json!(default_reasoning_effort(levels)));
    obj.entry("supportedEfforts").or_insert_with(|| json!(levels));
    entry.insert("reasoning".into(), JsonValue::Object(obj));
}

pub(crate) fn update_opencode_reasoning_fields(entry: &mut JsonValue, levels: &[String]) {
    if levels.is_empty() { return; }
    let obj = entry.as_object_mut().expect("model entry must be an object");
    obj.entry("reasoning").or_insert_with(|| json!(true));
    let variants = obj.entry("variants").or_insert_with(|| json!({})).as_object_mut().expect("variants must be an object");
    for level in levels {
        variants.entry(level.clone()).or_insert_with(|| json!({}))
            .as_object_mut().expect("variant must be an object")
            .entry("reasoning_effort").or_insert_with(|| json!(level));
    }
    obj.entry("request").or_insert_with(|| json!({})).as_object_mut().expect("request must be an object")
        .entry("variant").or_insert_with(|| json!(default_reasoning_effort(levels)));
}

pub(crate) fn update_harness_reasoning_fields(entry: &mut YamlValue, levels: &[String]) {
    if levels.is_empty() { return; }
    let efforts = entry.as_mapping_mut().expect("harness model entry must be a mapping")
        .entry(yaml_key("reasoningEfforts"))
        .or_insert_with(|| YamlValue::Mapping(YamlMap::new()))
        .as_mapping_mut().expect("reasoningEfforts must be a mapping");
    for level in levels {
        efforts.entry(yaml_key(level)).or_insert_with(|| YamlValue::String(level.clone()));
    }
}

pub(crate) fn read_optional_text(path: &Path) -> Result<Option<String>, String> {
    read_agent_bytes(path)?.map(|bytes| String::from_utf8(bytes)
        .map_err(|_| "Configuration is not UTF-8 text. Restore it from a manual backup or repair it with the base configuration template".to_string())).transpose()
}

fn read_text_with_label(path: &Path, label: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("Failed to read {label} {}: {e}", path_to_string(path)))
}

fn parse_json_map(existing: Option<&str>, label: &str, json5_mode: bool) -> Result<JsonMap<String, JsonValue>, String> {
    let value = match existing.map(str::trim).filter(|v| !v.is_empty()) {
        Some(raw) if json5_mode => json5::from_str::<JsonValue>(raw).map_err(|e| format!("Invalid {label} format: {e}"))?,
        Some(raw) => serde_json::from_str::<JsonValue>(raw).map_err(|e| format!("Invalid {label} format: {e}"))?,
        None => json!({}),
    };
    value.as_object().cloned().ok_or_else(|| format!("{label} root must be an object"))
}

pub(crate) fn parse_agent_json_object(existing: Option<&str>, label: &str) -> Result<JsonMap<String, JsonValue>, String> {
    parse_json_map(existing, label, false)
}

fn parse_agent_json5_object(existing: Option<&str>, label: &str) -> Result<JsonMap<String, JsonValue>, String> {
    parse_json_map(existing, label, true)
}

fn ensure_json_array_entry<'a>(root: &'a mut JsonMap<String, JsonValue>, key: &str) -> &'a mut Vec<JsonValue> {
    if !root.get(key).is_some_and(JsonValue::is_array) {
        root.insert(key.to_string(), json!([]));
    }
    root.get_mut(key).and_then(JsonValue::as_array_mut).expect("array entry was just normalized")
}

pub(crate) fn render_agent_json(root: JsonMap<String, JsonValue>, label: &str) -> Result<String, String> {
    let mut out = serde_json::to_string_pretty(&JsonValue::Object(root))
        .map_err(|e| format!("Failed to generate {label}: {e}"))?;
    out.push('\n');
    Ok(out)
}

fn prepend_json5_comments(rendered: String, source: Option<&str>) -> String {
    let comments = source.map(extract_json5_comments).unwrap_or_default();
    if comments.is_empty() { rendered } else { format!("{}\n{rendered}", comments.join("\n")) }
}

fn render_restored_json(
    root: JsonMap<String, JsonValue>,
    original_existed: bool,
    label: &str,
) -> Result<Option<String>, String> {
    if root.is_empty() && !original_existed { Ok(None) } else { render_agent_json(root, label).map(Some) }
}

fn restore_json_key(current: &mut JsonMap<String, JsonValue>, original: Option<&JsonMap<String, JsonValue>>, key: &str) {
    if let Some(val) = original.and_then(|o| o.get(key)).cloned() {
        current.insert(key.to_string(), val);
    } else {
        current.remove(key);
    }
}

fn restore_json_child(
    parent: &mut JsonMap<String, JsonValue>,
    original_parent: Option<&JsonMap<String, JsonValue>>,
    key: &str,
    remove_if_non_object: bool,
    f: impl FnOnce(&mut JsonMap<String, JsonValue>, Option<&JsonMap<String, JsonValue>>),
) {
    let orig_child = original_parent.and_then(|o| o.get(key)).and_then(JsonValue::as_object);
    if let Some(child) = parent.get_mut(key).and_then(JsonValue::as_object_mut) {
        f(child, orig_child);
        if child.is_empty() && orig_child.is_none() {
            parent.remove(key);
        }
    } else if remove_if_non_object {
        restore_json_key(parent, original_parent, key);
    } else if let Some(orig) = original_parent.and_then(|o| o.get(key)).cloned() {
        parent.insert(key.to_string(), orig);
    }
}

fn prepare_json_removal(
    path: &Path,
    label: &str,
    json5_mode: bool,
    update: impl FnOnce(&mut JsonMap<String, JsonValue>) -> bool,
) -> Result<Option<FileSnapshot>, String> {
    if !path.is_file() { return Ok(None); }
    let content = read_text_with_label(path, label)?;
    let mut root = parse_json_map(Some(&content), label, json5_mode)?;
    if !update(&mut root) { return Ok(None); }
    let bytes = if root.is_empty() {
        None
    } else {
        let rendered = render_agent_json(root, label)?;
        Some(if json5_mode { prepend_json5_comments(rendered, Some(&content)) } else { rendered }.into_bytes())
    };
    Ok(Some((path.to_path_buf(), bytes)))
}

fn yaml_str(s: &str) -> YamlValue { YamlValue::String(s.to_string()) }

fn yaml_child_map_mut<'a>(parent: &'a mut YamlMap, key: &str, err: &str) -> Result<&'a mut YamlMap, String> {
    parent.entry(yaml_key(key))
        .or_insert_with(|| YamlValue::Mapping(YamlMap::new()))
        .as_mapping_mut()
        .ok_or_else(|| err.to_string())
}

fn ensure_yaml_mapping_entry<'a>(root: &'a mut YamlMap, key: &str) -> &'a mut YamlMap {
    let k = yaml_key(key);
    if !root.get(&k).is_some_and(YamlValue::is_mapping) {
        root.insert(k.clone(), YamlValue::Mapping(YamlMap::new()));
    }
    root.get_mut(&k).and_then(YamlValue::as_mapping_mut).expect("mapping entry was just normalized")
}

fn ensure_yaml_sequence_entry<'a>(root: &'a mut YamlMap, key: &str) -> &'a mut Vec<YamlValue> {
    let k = yaml_key(key);
    if !root.get(&k).is_some_and(YamlValue::is_sequence) {
        root.insert(k.clone(), YamlValue::Sequence(Vec::new()));
    }
    root.get_mut(&k).and_then(YamlValue::as_sequence_mut).expect("sequence entry was just normalized")
}

fn restore_yaml_key(current: &mut YamlMap, original: Option<&YamlMap>, key: &str) {
    if let Some(val) = original.and_then(|o| o.get(yaml_key(key))).cloned() {
        current.insert(yaml_key(key), val);
    } else {
        current.remove(yaml_key(key));
    }
}

fn parse_agent_yaml_mapping(content: Option<&str>, label: &str) -> Result<YamlMap, String> {
    let Some(raw) = content.map(str::trim).filter(|c| !c.is_empty()) else {
        return Ok(YamlMap::new());
    };
    serde_norway::from_str::<YamlValue>(raw)
        .map_err(|e| format!("Invalid {label} YAML format: {e}"))?
        .as_mapping().cloned()
        .ok_or_else(|| format!("{label} root must be a YAML mapping"))
}

fn parse_agent_yaml_sequence(content: Option<&str>, label: &str) -> Result<Vec<YamlValue>, String> {
    let Some(raw) = content.map(str::trim).filter(|c| !c.is_empty()) else {
        return Ok(Vec::new());
    };
    serde_norway::from_str::<YamlValue>(raw)
        .map_err(|e| format!("Invalid {label} YAML format: {e}"))?
        .as_sequence().cloned()
        .ok_or_else(|| format!("{label} root must be a YAML sequence"))
}

pub(crate) fn render_agent_yaml_mapping_update<F>(existing: Option<&str>, label: &str, update: F) -> Result<String, String>
where
    F: FnOnce(&mut YamlMap) -> Result<(), String>,
{
    let original_map = parse_agent_yaml_mapping(existing, label)?;
    let original = YamlValue::Mapping(original_map.clone());
    let mut updated_map = original_map;
    update(&mut updated_map)?;
    let updated = YamlValue::Mapping(updated_map);
    if updated == original {
        return Ok(existing.unwrap_or("{}\n").to_string());
    }
    let source = existing.filter(|c| !c.trim().is_empty()).unwrap_or("{}\n");
    render_updated_core_yaml(source, updated).map_err(|e| format!("Failed to update {label}: {e}"))
}

pub(crate) fn render_agent_yaml_sequence_update<F>(existing: Option<&str>, label: &str, update: F) -> Result<String, String>
where
    F: FnOnce(&mut Vec<YamlValue>) -> Result<(), String>,
{
    let original_seq = parse_agent_yaml_sequence(existing, label)?;
    let original = YamlValue::Sequence(original_seq.clone());
    let mut updated_seq = original_seq;
    update(&mut updated_seq)?;
    let updated = YamlValue::Sequence(updated_seq);
    if updated == original {
        return Ok(existing.unwrap_or("[]\n").to_string());
    }
    let source = existing.filter(|c| !c.trim().is_empty()).unwrap_or("[]\n");
    if let (Ok(file), YamlValue::Sequence(values)) = (source.parse::<yaml_edit::YamlFile>(), &updated) {
        if let Some(sequence) = file.document().and_then(|d| d.as_sequence()) {
            if let Ok(nodes) = values.iter().map(yaml_edit_node_from_value).collect::<Result<Vec<_>, _>>() {
                for (i, node) in nodes.into_iter().enumerate() {
                    if i < sequence.len() {
                        if original[i] != values[i] { sequence.set(i, node); }
                    } else {
                        sequence.push(node);
                    }
                }
                for i in (values.len()..sequence.len()).rev() { sequence.remove(i); }
                let rendered = file.to_string();
                if serde_norway::from_str::<YamlValue>(&rendered).ok().as_ref() == Some(&updated) {
                    return Ok(rendered);
                }
            }
        }
    }
    serde_norway::to_string(&updated).map_err(|e| format!("Failed to update {label}: {e}"))
}

pub(crate) fn parse_codex_document(content: Option<&str>, label: &str) -> Result<TomlDoc, String> {
    match content.filter(|v| !v.trim().is_empty()) {
        Some(v) => v.parse::<TomlDoc>().map_err(|e| format!("Invalid {label} format: {e}")),
        None => Ok(TomlDoc::new()),
    }
}

pub(crate) fn ensure_toml_child_table<'a>(parent: &'a mut TomlTable, key: &str) -> &'a mut TomlTable {
    if !parent.get(key).is_some_and(TomlItem::is_table) {
        parent.remove(key);
        parent.insert(key, TomlItem::Table(TomlTable::new()));
    }
    parent.get_mut(key).and_then(TomlItem::as_table_mut).expect("inserted TOML table must remain a table")
}

fn validate_toml_doc(doc: &TomlDoc, label: &str) -> Result<String, String> {
    let rendered = doc.to_string();
    toml::from_str::<toml::Value>(&rendered).map_err(|e| format!("Failed to validate {label} configuration: {e}"))?;
    Ok(rendered)
}

fn remove_prefixed_toml_keys(table: &mut dyn toml_edit::TableLike, prefix: &str) -> bool {
    let keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).filter(|k| k.starts_with(prefix)).collect();
    for k in &keys { table.remove(k); }
    !keys.is_empty()
}

fn managed_model_alias(model: &str) -> String { format!("{MANAGED_AGENT_PROVIDER_ID}/{model}") }

pub(crate) fn ordered_agent_models(models: &[AgentModelOption], selected_model: &str) -> Vec<AgentModelOption> {
    let mut ordered = Vec::with_capacity(models.len().max(1));
    if let Some(selected) = models.iter().find(|m| m.name.eq_ignore_ascii_case(selected_model)) {
        ordered.push(selected.clone());
    } else {
        ordered.push(AgentModelOption {
            input_modalities: None, reasoning_levels: Vec::new(), harness_metadata: None,
            name: selected_model.to_string(), alias: None, is_alias: false, context_window: None,
        });
    }
    for model in models {
        if !ordered.iter().any(|e| e.name.eq_ignore_ascii_case(&model.name)) {
            ordered.push(model.clone());
        }
    }
    ordered
}

pub(crate) fn write_agent_configuration_file(client: AgentClient, path: &Path, content: &[u8]) -> Result<(), String> {
    let fname = path.file_name().and_then(|n| n.to_str());
    let private = matches!(client, AgentClient::AntigravityCli | AgentClient::CopilotCli)
        || (client == AgentClient::Codex && matches!(fname, Some(CODEX_NATIVE_OAUTH_STATE_FILE | "auth.json")))
        || (client == AgentClient::StepCode && path.ends_with("models.json"));
    if private {
        return write_codex_private_file(path, content);
    }
    if client == AgentClient::DeepSeekHarness && fname == Some(DEEPSEEK_HARNESS_CREDENTIALS_FILE) {
        write_bytes_directly(path, content)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| {
                format!("Failed to set DeepSeek Harness credential permissions {}: {e}", path_to_string(path))
            })?;
        }
        return Ok(());
    }
    write_bytes_directly(path, content)
}

// ── Top-level update builder dispatch ──────────────────────────────────────

#[cfg(test)]
pub(crate) fn build_agent_updates(
    client: AgentClient,
    home: &Path,
    port: u16,
    api_key: &str,
    model: &str,
    models: &[AgentModelOption],
    codex_catalog: Option<&str>,
) -> Result<Vec<AgentFileUpdate>, String> {
    build_agent_updates_with_oauth(
        client, home, port, api_key, model,
        AgentConfigurationOptions {
            models, codex_catalog, oauth_configuration: false,
            claude_code_model_mappings: None, claude_desktop_model_mappings: None,
        },
    )
}

fn single_file_update(
    path: &Path,
    build: impl FnOnce(Option<&str>) -> Result<String, String>,
) -> Result<Vec<AgentFileUpdate>, String> {
    let before = read_optional_text(path)?;
    Ok(vec![AgentFileUpdate { path: path.to_path_buf(), after: build(before.as_deref())? }])
}

pub(crate) fn build_agent_updates_with_oauth(
    client: AgentClient,
    home: &Path,
    port: u16,
    api_key: &str,
    model: &str,
    options: AgentConfigurationOptions<'_>,
) -> Result<Vec<AgentFileUpdate>, String> {
    let AgentConfigurationOptions {
        models, codex_catalog, oauth_configuration,
        claude_code_model_mappings, claude_desktop_model_mappings,
    } = options;
    let paths = agent_config_paths(client, home);
    let root_base = agent_effective_loopback_origin(client.id(), port);
    let openai_base = format!("{root_base}/v1");
    match client {
        AgentClient::ClaudeCode => single_file_update(&paths[0], |b| {
            build_claude_agent_config(b, &root_base, api_key, model, models, claude_code_model_mappings)
        }),
        AgentClient::ClaudeDesktop => {
            if paths.len() != 4 {
                return Err("Claude Desktop configuration path is unavailable on the current platform".into());
            }
            let b: Vec<_> = paths.iter().map(|p| read_optional_text(p)).collect::<Result<_, _>>()?;
            Ok(vec![
                AgentFileUpdate { path: paths[0].clone(), after: build_claude_desktop_deployment_config(b[0].as_deref())? },
                AgentFileUpdate { path: paths[1].clone(), after: build_claude_desktop_deployment_config(b[1].as_deref())? },
                AgentFileUpdate { path: paths[2].clone(), after: build_claude_desktop_profile(b[2].as_deref(), &root_base, api_key, model, models, claude_desktop_model_mappings)? },
                AgentFileUpdate { path: paths[3].clone(), after: build_claude_desktop_meta(b[3].as_deref())? },
            ])
        }
        AgentClient::Codex => {
            let mut updates = single_file_update(&paths[0], |b| {
                build_codex_agent_config_with_oauth(b, &openai_base, api_key, model, oauth_configuration)
            })?;
            let catalog = codex_catalog.ok_or_else(|| "Unable to generate Codex model catalog".to_string())?;
            validate_codex_catalog(catalog, model)?;
            updates.push(AgentFileUpdate { path: codex_model_catalog_path(home), after: catalog.to_string() });
            updates.push(build_codex_auth_update(home, api_key, oauth_configuration)?);
            Ok(updates)
        }
        AgentClient::OpenCode => single_file_update(&paths[0], |b| build_opencode_agent_config(b, &openai_base, api_key, model, models)),
        AgentClient::OpenClaw => single_file_update(&paths[0], |b| build_openclaw_agent_config(b, &openai_base, api_key, model, models)),
        AgentClient::Hermes => single_file_update(&paths[0], |b| build_hermes_agent_config(b, &openai_base, api_key, model, models)),
        AgentClient::DeepSeekHarness => {
            if paths.len() != 2 { return Err("Invalid number of DeepSeek Harness configuration paths".into()); }
            let s_before = read_optional_text(&paths[0])?;
            let c_before = read_optional_text(&paths[1])?;
            Ok(vec![
                AgentFileUpdate { path: paths[0].clone(), after: build_deepseek_harness_settings(s_before.as_deref(), &openai_base, model, models)? },
                AgentFileUpdate { path: paths[1].clone(), after: build_deepseek_harness_credentials(c_before.as_deref(), api_key)? },
            ])
        }
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => build_copilot_updates(client, home, &openai_base, api_key, model, models, false),
        AgentClient::AntigravityCli => build_antigravity_updates(client, home, &root_base, api_key, model, models, false),
        AgentClient::StepCode => build_stepcode_updates(&paths, &openai_base, api_key, model, models),
        AgentClient::WorkBuddy => single_file_update(&paths[0], |b| build_workbuddy_agent_config(b, &openai_base, api_key, model, models)),
        AgentClient::ZCode => single_file_update(&paths[0], |b| build_zcode_agent_config(b, &openai_base, api_key, model, models)),
        AgentClient::KimiCode => single_file_update(&paths[0], |b| build_kimi_code_agent_config(b, &openai_base, api_key, model, models)),
        AgentClient::GrokBuild => single_file_update(&paths[0], |b| build_grok_build_agent_config(b, &openai_base, api_key, model, models)),
        AgentClient::Omp => {
            if paths.len() != 2 { return Err("Invalid number of Oh My Pi configuration paths".into()); }
            let m_before = read_optional_text(&paths[0])?;
            let s_before = read_optional_text(&paths[1])?;
            Ok(vec![
                AgentFileUpdate { path: paths[0].clone(), after: build_omp_models_config(m_before.as_deref(), &openai_base, api_key)? },
                AgentFileUpdate { path: paths[1].clone(), after: build_omp_settings_config(s_before.as_deref(), model)? },
            ])
        }
    }
}

// ── DeepSeek Harness (Cordis patch & legacy settings.yaml + credentials) ───

pub(crate) fn is_cordis_patch_path(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("cordis.patch."))
}

pub(crate) fn is_cordis_patch_content(content: &str) -> bool {
    let content = content.trim();
    content.starts_with('-') || content.starts_with("[]")
        || serde_norway::from_str::<YamlValue>(content).is_ok_and(|v| v.is_sequence())
}

fn is_cordis_patch(path: &Path, content: Option<&str>) -> bool {
    is_cordis_patch_path(path) || content.is_some_and(is_cordis_patch_content)
}

fn cordis_entry_has_id(item: &YamlValue, id: &str) -> bool {
    item.get("id").and_then(YamlValue::as_str) == Some(id)
}

fn find_or_push_cordis_entry<'a>(seq: &'a mut Vec<YamlValue>, id: &str, name: &str) -> &'a mut YamlValue {
    if let Some(pos) = seq.iter().position(|item| cordis_entry_has_id(item, id)) {
        return &mut seq[pos];
    }
    let mut m = YamlMap::new();
    m.insert(yaml_key("id"), yaml_str(id));
    m.insert(yaml_key("name"), yaml_str(name));
    m.insert(yaml_key("config"), YamlValue::Mapping(YamlMap::new()));
    seq.push(YamlValue::Mapping(m));
    seq.last_mut().unwrap()
}

fn write_dsh_provider_fields(provider: &mut YamlMap, base_url: &str, published_models: YamlValue) {
    for (k, v) in [
        ("displayName", "EasyCLIProxyAPI"), ("apiKeyEnv", DEEPSEEK_HARNESS_CREDENTIAL),
        ("api", "openai-completions"), ("baseURL", base_url),
    ] {
        provider.insert(yaml_key(k), yaml_str(v));
    }
    provider.insert(yaml_key("models"), published_models);
}

fn write_dsh_default_model(selection: &mut YamlMap, model: &str) {
    let same = selection.get(yaml_key("provider")).and_then(YamlValue::as_str) == Some(DEEPSEEK_HARNESS_PROVIDER_ID)
        && selection.get(yaml_key("model")).and_then(YamlValue::as_str) == Some(model);
    selection.insert(yaml_key("provider"), yaml_str(DEEPSEEK_HARNESS_PROVIDER_ID));
    selection.insert(yaml_key("model"), yaml_str(model));
    if !same { selection.remove(yaml_key("reasoningEffort")); }
}

pub(crate) fn update_cordis_subagent_allowed_models(seq: &mut Vec<YamlValue>, model_ids: &[String]) -> Result<(), String> {
    let item = find_or_push_cordis_entry(
        seq, "subagent-model-selection-settings", "@deepseek-ai/dsh-tool-subagent/model-selection-settings",
    );
    let item_map = item.as_mapping_mut()
        .ok_or_else(|| "Cordis patch subagent-model-selection-settings must be a mapping".to_string())?;
    let config = yaml_child_map_mut(item_map, "config", "Cordis patch subagent-model-selection-settings.config must be a mapping")?;
    if !config.get(yaml_key("enabled")).is_some_and(YamlValue::is_bool) {
        config.insert(yaml_key("enabled"), YamlValue::Bool(true));
    }
    let mut seen = HashSet::new();
    let mut allowed = Vec::new();
    if let Some(existing) = config.get(yaml_key("allowedModels")).and_then(YamlValue::as_sequence) {
        for entry in existing {
            if let Some(map) = entry.as_mapping() {
                let provider = map.get(yaml_key("provider")).and_then(YamlValue::as_str).unwrap_or("");
                let model = map.get(yaml_key("model")).and_then(YamlValue::as_str).unwrap_or("");
                if provider != DEEPSEEK_HARNESS_PROVIDER_ID && seen.insert((provider.to_string(), model.to_string())) {
                    allowed.push(entry.clone());
                }
            }
        }
    }
    for model_id in model_ids {
        if seen.insert((DEEPSEEK_HARNESS_PROVIDER_ID.to_string(), model_id.clone())) {
            let mut e = YamlMap::new();
            e.insert(yaml_key("provider"), yaml_str(DEEPSEEK_HARNESS_PROVIDER_ID));
            e.insert(yaml_key("model"), yaml_str(model_id));
            allowed.push(YamlValue::Mapping(e));
        }
    }
    config.insert(yaml_key("allowedModels"), YamlValue::Sequence(allowed));
    Ok(())
}

fn render_deepseek_harness_cordis_patch(
    existing: Option<&str>,
    base_url: &str,
    model: &str,
    published_models: YamlValue,
) -> Result<String, String> {
    render_agent_yaml_sequence_update(existing, "DeepSeek Harness Cordis patch", |seq| {
        let llm_map = find_or_push_cordis_entry(seq, "llm-pi-ai", "@deepseek-ai/dsh-llm-pi-ai")
            .as_mapping_mut().ok_or_else(|| "Cordis patch llm-pi-ai must be a mapping".to_string())?;
        let config = yaml_child_map_mut(llm_map, "config", "Cordis patch llm-pi-ai.config must be a mapping")?;
        let providers = yaml_child_map_mut(config, "providers", "Cordis patch llm-pi-ai.config.providers must be a mapping")?;
        let provider = yaml_child_map_mut(providers, DEEPSEEK_HARNESS_PROVIDER_ID, "Cordis patch easy-cliproxyapi provider must be a mapping")?;
        write_dsh_provider_fields(provider, base_url, published_models.clone());

        let default_index = seq.iter().position(|item| cordis_entry_has_id(item, "agent-default-model"));
        let manage_default = default_index.map_or(true, |idx| {
            seq[idx].get("config").and_then(|c| c.get("provider")).and_then(YamlValue::as_str)
                == Some(DEEPSEEK_HARNESS_PROVIDER_ID)
        });
        if manage_default {
            let default_map = find_or_push_cordis_entry(seq, "agent-default-model", "@deepseek-ai/dsh-agent-default-model")
                .as_mapping_mut().ok_or_else(|| "Cordis patch agent-default-model must be a mapping".to_string())?;
            let default_cfg = yaml_child_map_mut(default_map, "config", "Cordis patch agent-default-model.config must be a mapping")?;
            write_dsh_default_model(default_cfg, model);
        }

        let model_ids: Vec<String> = published_models.as_sequence().into_iter().flatten()
            .filter_map(|m| m.as_mapping()?.get(yaml_key("id"))?.as_str().map(str::to_string))
            .collect();
        update_cordis_subagent_allowed_models(seq, &model_ids)
    })
}

pub(crate) fn build_deepseek_harness_models(models: &[AgentModelOption], selected_model: &str) -> Result<YamlValue, String> {
    let entries = ordered_agent_models(models, selected_model).into_iter().map(|model| {
        let mut entry = YamlMap::new();
        entry.insert(yaml_key("id"), YamlValue::String(model.name));
        if let Some(name) = model.alias.filter(|n| !n.trim().is_empty()) {
            entry.insert(yaml_key("name"), YamlValue::String(name));
        }
        if let Some(cw) = model.context_window {
            entry.insert(yaml_key("contextWindow"), serde_norway::to_value(cw)
                .map_err(|e| format!("Failed to serialize Harness model context: {e}"))?);
        }
        if let Some(input) = model.input_modalities {
            entry.insert(yaml_key("input"), serde_norway::to_value(input)
                .map_err(|_| "Failed to serialize Harness model input types")?);
        }
        let mut entry = YamlValue::Mapping(entry);
        update_harness_reasoning_fields(&mut entry, &model.reasoning_levels);
        Ok(entry)
    }).collect::<Result<Vec<_>, String>>()?;
    Ok(YamlValue::Sequence(entries))
}

pub(crate) fn build_deepseek_harness_settings(
    existing: Option<&str>, base_url: &str, model: &str, models: &[AgentModelOption],
) -> Result<String, String> {
    build_deepseek_harness_catalog_settings(existing, base_url, model, models, &mut DeepSeekHarnessCatalogState::default())
}

pub(crate) fn build_deepseek_harness_cordis_patch_template(
    base_url: &str, model: &str, models: &[AgentModelOption],
) -> Result<String, String> {
    let settings = build_deepseek_harness_settings(Some("[]\n"), base_url, model, models)?;
    Ok(if settings.trim_start().starts_with("# Your patch layer for this dsh profile") {
        settings
    } else {
        format!("{DEEPSEEK_HARNESS_CORDIS_PATCH_HEADER}{settings}")
    })
}

pub(crate) fn render_deepseek_harness_settings(
    existing: Option<&str>, base_url: &str, model: &str, published_models: YamlValue,
) -> Result<String, String> {
    if existing.is_some_and(is_cordis_patch_content) {
        return render_deepseek_harness_cordis_patch(existing, base_url, model, published_models);
    }
    render_agent_yaml_mapping_update(existing, "DeepSeek Harness settings", |root| {
        let llm = yaml_child_map_mut(root, "llm-pi-ai", "DeepSeek Harness llm-pi-ai must be a mapping")?;
        let providers = yaml_child_map_mut(llm, "providers", "DeepSeek Harness llm-pi-ai.providers must be a mapping")?;
        let provider = yaml_child_map_mut(providers, DEEPSEEK_HARNESS_PROVIDER_ID, "DeepSeek Harness EasyCLIProxyAPI provider must be a mapping")?;
        write_dsh_provider_fields(provider, base_url, published_models);
        let selection = yaml_child_map_mut(root, "agent-default-model", "DeepSeek Harness agent-default-model must be a mapping")?;
        write_dsh_default_model(selection, model);
        Ok(())
    })
}

fn dsh_creds_version_ok(v: &YamlValue) -> bool {
    v.as_u64() == Some(DEEPSEEK_HARNESS_CREDENTIALS_VERSION)
        || v.as_i64() == Some(DEEPSEEK_HARNESS_CREDENTIALS_VERSION as i64)
}

fn validate_dsh_creds(root: &YamlMap, label: &str) -> Result<(), String> {
    let ver = yaml_mapping_value(root, "version").ok_or_else(|| format!("{label} is missing the version field"))?;
    if !dsh_creds_version_ok(ver) {
        return Err(format!("{label} version must be {DEEPSEEK_HARNESS_CREDENTIALS_VERSION}"));
    }
    if root.keys().any(|k| k.as_str().is_none()) {
        return Err(format!("Top-level field names in {label} must be strings"));
    }
    for section in ["refs", "records"] {
        if yaml_mapping_value(root, section).is_some_and(|v| !v.is_mapping()) {
            return Err(format!("{label} {section} must be a mapping"));
        }
    }
    Ok(())
}

fn dsh_creds_refs_mut<'a>(root: &'a mut YamlMap, label: &str) -> Result<&'a mut YamlMap, String> {
    if root.is_empty() {
        root.insert(yaml_key("version"), YamlValue::Number(DEEPSEEK_HARNESS_CREDENTIALS_VERSION.into()));
    } else {
        validate_dsh_creds(root, label)?;
        root.remove(yaml_key(DEEPSEEK_HARNESS_CREDENTIAL));
    }
    yaml_child_map_mut(root, "refs", &format!("{label} refs must be a mapping"))
}

fn dsh_creds_is_empty(root: &YamlMap) -> bool {
    root.iter().all(|(k, v)| match k.as_str() {
        Some("version") => dsh_creds_version_ok(v),
        Some("refs" | "records") => v.as_mapping().is_some_and(YamlMap::is_empty),
        _ => false,
    })
}

pub(crate) fn build_deepseek_harness_credentials(existing: Option<&str>, api_key: &str) -> Result<String, String> {
    render_agent_yaml_mapping_update(existing, "DeepSeek Harness credentials", |root| {
        dsh_creds_refs_mut(root, "DeepSeek Harness credentials")?
            .insert(yaml_key(DEEPSEEK_HARNESS_CREDENTIAL), yaml_str(api_key));
        Ok(())
    })
}

// ── Claude Code & Claude Desktop builders ──────────────────────────────────

pub(crate) fn build_claude_agent_config(
    existing: Option<&str>,
    base_url: &str,
    api_key: &str,
    model: &str,
    models: &[AgentModelOption],
    mappings: Option<&ClaudeDesktopModelMappings>,
) -> Result<String, String> {
    let mut root = parse_agent_json_object(existing, "Claude Code settings.json")?;
    let previous_managed_models = root.get("env").and_then(JsonValue::as_object)
        .and_then(|env| env.get(CLAUDE_CODE_MANAGED_MODEL_SETTINGS_ENV)?.as_str())
        .and_then(|v| serde_json::from_str::<Vec<String>>(v).ok())
        .unwrap_or_default();
    let mappings = mappings.cloned().unwrap_or_else(|| ClaudeDesktopModelMappings::all(model));
    let max_ctx = mappings.max_context_tokens;
    if let Some(lang) = &mappings.response_language {
        if lang.trim().is_empty() { root.remove("language"); } else { root.insert("language".into(), json!(lang)); }
    }
    let ms = claude_code_model_settings(&mappings);
    let matches_role = |v: &str| v == ms.opus || v == ms.sonnet || v == ms.haiku;
    let effort_level = if mappings.startup_model.is_none() && mappings.subagent_model.is_none() {
        claude_code_model_effort_level(models, &mappings.sonnet)?
    } else { None };
    let presentation_env = claude_code_model_presentation_environment(&mappings, models)?;
    let manage_default = mappings.startup_model.as_ref().map_or(mappings.manage_default_model, |v| !v.trim().is_empty());
    let manage_subagent = mappings.subagent_model.as_ref().map_or(mappings.manage_subagent_model, |v| !v.trim().is_empty());

    let fable_model = if mappings.fable.trim().is_empty() { mappings.sonnet.as_str() } else { mappings.fable.as_str() };
    let mut model_ids = BTreeSet::<String>::new();
    for id in [fable_model, mappings.opus.as_str(), mappings.sonnet.as_str(), mappings.haiku.as_str()] {
        let trimmed = strip_claude_code_context_suffix(id).trim();
        if !trimmed.is_empty() { model_ids.insert(trimmed.to_string()); }
    }
    for m in [&mappings.startup_model, &mappings.subagent_model] {
        let Some(m) = m.as_deref().map(str::trim).filter(|v| !v.is_empty()) else { continue };
        let resolved = match strip_claude_code_context_suffix(m).trim().to_ascii_lowercase().as_str() {
            "opus" => mappings.opus.as_str(), "sonnet" => mappings.sonnet.as_str(),
            "haiku" => mappings.haiku.as_str(), "fable" => fable_model, _ => m,
        };
        let trimmed = strip_claude_code_context_suffix(resolved).trim();
        if !trimmed.is_empty() { model_ids.insert(trimmed.to_string()); }
    }
    let managed_model_ids: Vec<String> = model_ids.iter().cloned().collect();

    if let Some(m) = mappings.startup_model.as_deref().map(str::trim) {
        if m.is_empty() { root.remove("model"); } else { root.insert("model".into(), json!(m)); }
    } else if mappings.manage_default_model {
        root.insert("model".into(), json!(ms.sonnet));
    } else if root.get("model").and_then(JsonValue::as_str).is_some_and(matches_role) {
        root.remove("model");
    }
    let managed_startup = root.get("model").and_then(JsonValue::as_str).filter(|_| manage_default).map(str::to_string);

    root.insert("autoCompactWindow".into(), json!(max_ctx));
    root.insert("autoCompactEnabled".into(), json!(!mappings.disable_auto_compact));
    let model_settings_json = ensure_json_object_entry(&mut root, "modelSettings");
    for old in previous_managed_models {
        if !model_ids.contains(&old) {
            if let Some(entry) = model_settings_json.get_mut(&old).and_then(JsonValue::as_object_mut) {
                entry.remove("autoCompactWindow");
                if entry.is_empty() { model_settings_json.remove(&old); }
            }
        }
    }
    for id in model_ids {
        ensure_json_object_entry(model_settings_json, &id).insert("autoCompactWindow".into(), json!(max_ctx));
    }

    let env = ensure_json_object_entry(&mut root, "env");
    for k in ["ANTHROPIC_API_KEY", "CLAUDE_CODE_EFFORT_LEVEL"] { env.remove(k); }
    let window_text = max_ctx.to_string();
    let compact_pct = mappings.auto_compact_pct.to_string();
    let managed_models_json = serde_json::to_string(&managed_model_ids)
        .map_err(|_| "Failed to record managed Claude Code models".to_string())?;
    for (k, v) in [
        ("ANTHROPIC_BASE_URL", base_url), ("ANTHROPIC_AUTH_TOKEN", api_key),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", ms.haiku.as_str()),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", ms.sonnet.as_str()),
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", ms.opus.as_str()),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL", ms.fable.as_str()),
        ("EASYCLIPROXY_MANAGE_CLAUDE_CODE_DEFAULT_MODEL", if manage_default { "1" } else { "0" }),
        ("EASYCLIPROXY_MANAGE_CLAUDE_CODE_SUBAGENT_MODEL", if manage_subagent { "1" } else { "0" }),
        (CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV, "1"),
        (CLAUDE_AUTOCOMPACT_PCT_OVERRIDE_ENV, compact_pct.as_str()),
        (DISABLE_AUTO_COMPACT_ENV, if mappings.disable_auto_compact { "1" } else { "0" }),
        (CLAUDE_CODE_MAX_CONTEXT_TOKENS_ENV, window_text.as_str()),
        (CLAUDE_CODE_AUTO_COMPACT_WINDOW_ENV, window_text.as_str()),
        (CLAUDE_CODE_MANAGED_MODEL_SETTINGS_ENV, managed_models_json.as_str()),
    ] {
        env.insert(k.to_string(), json!(v));
    }
    if mappings.startup_model.is_some() {
        env.remove("ANTHROPIC_MODEL");
    } else if mappings.manage_default_model {
        env.insert("ANTHROPIC_MODEL".into(), json!(ms.sonnet));
    } else if env.get("ANTHROPIC_MODEL").and_then(JsonValue::as_str).is_some_and(matches_role) {
        env.remove("ANTHROPIC_MODEL");
    }
    if let Some(m) = mappings.subagent_model.as_deref().map(str::trim) {
        if m.is_empty() { env.remove("CLAUDE_CODE_SUBAGENT_MODEL"); } else { env.insert("CLAUDE_CODE_SUBAGENT_MODEL".into(), json!(m)); }
    } else if mappings.manage_subagent_model {
        env.entry("CLAUDE_CODE_SUBAGENT_MODEL").or_insert_with(|| json!(ms.haiku));
    } else if env.get("CLAUDE_CODE_SUBAGENT_MODEL").and_then(JsonValue::as_str).is_some_and(matches_role) {
        env.remove("CLAUDE_CODE_SUBAGENT_MODEL");
    }
    for (k, v) in presentation_env { env.insert(k, json!(v)); }
    if let Some(effort) = effort_level { env.insert("CLAUDE_CODE_EFFORT_LEVEL".into(), json!(effort)); }
    if let Some(m) = managed_startup { env.insert(CLAUDE_CODE_MANAGED_STARTUP_MODEL_ENV.into(), json!(m)); }
    else { env.remove(CLAUDE_CODE_MANAGED_STARTUP_MODEL_ENV); }
    render_agent_json(root, "Claude Code configuration")
}

pub(crate) fn build_claude_desktop_deployment_config(existing: Option<&str>) -> Result<String, String> {
    let mut root = parse_agent_json_object(existing, "Claude Desktop configuration")?;
    root.insert("deploymentMode".into(), json!("3p"));
    render_agent_json(root, "Claude Desktop configuration")
}

pub(crate) fn build_claude_desktop_profile(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str,
    models: &[AgentModelOption], mappings: Option<&ClaudeDesktopModelMappings>,
) -> Result<String, String> {
    let mut root = parse_agent_json_object(existing, "Claude Desktop gateway configuration")?;
    root.remove("selfHostedUrl");
    for (k, v) in [
        ("inferenceCredentialKind", json!("static")), ("modelDiscoveryEnabled", json!(false)),
        ("bootstrapEnabled", json!(false)), ("disableDeploymentModeChooser", json!(true)),
        ("inferenceGatewayApiKey", json!(api_key)), ("inferenceGatewayAuthScheme", json!("bearer")),
        ("inferenceGatewayBaseUrl", json!(base_url)), ("inferenceProvider", json!("gateway")),
    ] {
        root.insert(k.to_string(), v);
    }
    let mappings = mappings.cloned().unwrap_or_else(|| ClaudeDesktopModelMappings::all(model));
    let inference_models: Vec<JsonValue> = if let Some(entries) = &mappings.desktop_models {
        validate_claude_desktop_entries(entries)?;
        let mut families = HashSet::new();
        entries.iter().map(|entry| {
            let mut val = claude_desktop_inference_model(entry.model_id(), entry.source_or_alias(), entry.context_1m, models);
            val["name"] = json!(entry.model_id());
            val["labelOverride"] = json!(entry.source_or_alias());
            if let Some(tier) = claude_desktop_family_tier(entry.model_id()) {
                val["isFamilyDefault"] = json!(families.insert(tier));
            }
            val
        }).collect()
    } else {
        [
            (CLAUDE_DESKTOP_OPUS_MODEL_ID, &mappings.opus, mappings.opus_1m),
            (CLAUDE_DESKTOP_SONNET_MODEL_ID, &mappings.sonnet, mappings.sonnet_1m),
            (CLAUDE_DESKTOP_HAIKU_MODEL_ID, &mappings.haiku, mappings.haiku_1m),
        ].into_iter().map(|(id, src, c1m)| claude_desktop_inference_model(id, src, c1m, models)).collect()
    };
    let mut deduped = Vec::<JsonValue>::with_capacity(inference_models.len());
    for entry in inference_models {
        let Some(name) = entry.get("name").and_then(JsonValue::as_str) else { continue };
        if let Some(existing) = deduped.iter_mut().find(|e| e.get("name").and_then(JsonValue::as_str).is_some_and(|n| n.eq_ignore_ascii_case(name))) {
            if entry.get("supports1m").and_then(JsonValue::as_bool) == Some(true) { *existing = entry; }
        } else {
            deduped.push(entry);
        }
    }
    root.insert("inferenceModels".into(), JsonValue::Array(deduped));
    render_agent_json(root, "Claude Desktop gateway configuration")
}

pub(crate) fn claude_desktop_inference_model(
    route_model: &str, source_model: &str, enable_1m: bool, models: &[AgentModelOption],
) -> JsonValue {
    let use_source = claude_desktop_uses_source_directly(source_model, models);
    let mut entry = JsonMap::new();
    entry.insert("name".into(), json!(if use_source { source_model } else { route_model }));
    if !use_source { entry.insert("labelOverride".into(), json!(source_model)); }
    if let Some(tier) = claude_desktop_family_tier(route_model) {
        entry.insert("anthropicFamilyTier".into(), json!(tier));
        entry.insert("isFamilyDefault".into(), json!(true));
    }
    if enable_1m {
        entry.insert("supports1m".into(), json!(true));
        entry.insert("prefer1m".into(), json!(true));
    }
    JsonValue::Object(entry)
}

pub(crate) fn claude_desktop_family_tier(route_model: &str) -> Option<&'static str> {
    let lowered = route_model.to_ascii_lowercase();
    for (tier, extra) in [
        ("opus", Some((CLAUDE_DESKTOP_OPUS_MODEL_ID, LEGACY_CLAUDE_DESKTOP_MODEL_IDS[0]))),
        ("sonnet", Some((CLAUDE_DESKTOP_SONNET_MODEL_ID, LEGACY_CLAUDE_DESKTOP_MODEL_IDS[1]))),
        ("haiku", Some((CLAUDE_DESKTOP_HAIKU_MODEL_ID, LEGACY_CLAUDE_DESKTOP_MODEL_IDS[2]))),
        ("fable", None), ("mythos", None),
    ] {
        if lowered.starts_with(&format!("claude-{tier}-")) || lowered.contains(&format!("-{tier}-"))
            || extra.is_some_and(|(cur, leg)| route_model.eq_ignore_ascii_case(cur) || route_model.eq_ignore_ascii_case(leg))
        {
            return Some(tier);
        }
    }
    None
}

pub(crate) fn build_claude_desktop_meta(existing: Option<&str>) -> Result<String, String> {
    let mut root = parse_agent_json_object(existing, "Claude Desktop configuration index")?;
    root.remove("hybridPointer");
    repair_claude_desktop_meta_names(&mut root);
    let entries = ensure_json_array_entry(&mut root, "entries");
    let mut managed_entry = None;
    let mut retained = Vec::with_capacity(entries.len());
    for entry in std::mem::take(entries) {
        match entry.get("id").and_then(JsonValue::as_str) {
            Some(CLAUDE_DESKTOP_PROFILE_ID) if managed_entry.is_none() => managed_entry = entry.as_object().cloned(),
            Some(CLAUDE_DESKTOP_PROFILE_ID) | None => {}
            Some(_) => retained.push(entry),
        }
    }
    let mut managed = managed_entry.unwrap_or_default();
    managed.insert("id".into(), json!(CLAUDE_DESKTOP_PROFILE_ID));
    managed.insert("name".into(), json!("EasyCLIProxyAPI"));
    retained.push(JsonValue::Object(managed));
    *entries = retained;
    root.insert("appliedId".into(), json!(CLAUDE_DESKTOP_PROFILE_ID));
    render_agent_json(root, "Claude Desktop configuration index")
}

pub(crate) fn repair_claude_desktop_meta_names(root: &mut JsonMap<String, JsonValue>) {
    let Some(entries) = root.get_mut("entries").and_then(JsonValue::as_array_mut) else { return };
    for entry in entries {
        if let Some(id) = entry.get("id").and_then(JsonValue::as_str).map(str::to_string) {
            if entry.get("name").and_then(JsonValue::as_str).is_none() {
                entry["name"] = json!(format!("Configuration {id}"));
            }
        }
    }
}

// ── Managed configuration removal (clear integration) ──────────────────────

pub fn clear_agent_managed_configuration(client: AgentClient, home: &Path, port: u16) -> Result<AgentConfigActionResult, String> {
    if client == AgentClient::Codex {
        return close_codex_configuration(home);
    }
    let paths = config_paths(client.id(), home)?;
    let before = config_images(&paths)?;
    validate_client_config_images(client.id(), &before)?;
    let after = if let Some(after) = prepare_recorded_integration_restore(client, &paths, &before)? {
        after
    } else {
        let mut after = before.clone();
        for (path, bytes) in prepare_agent_managed_removal(client, &paths, port)? {
            let entry = after.iter_mut().find(|(c, _)| c == &path).ok_or("Configuration cleanup path mismatch")?;
            entry.1 = bytes;
        }
        after
    };
    let mut result = commit_config(client.id(), &paths, &before, &after, "clear-integration", None)?;
    result.enabled = false;
    Ok(result)
}

#[cfg(test)]
pub(crate) fn remove_agent_managed_configuration(client: AgentClient, paths: &[PathBuf]) -> Result<Vec<String>, String> {
    let updates = prepare_agent_managed_removal(client, paths, GuiConfigFile::default().port)?;
    write_config_images(client.id(), &updates)?;
    Ok(updates.iter().map(|(p, _)| path_to_string(p)).collect())
}

fn prepare_agent_managed_removal(client: AgentClient, paths: &[PathBuf], port: u16) -> Result<Images, String> {
    match client {
        AgentClient::ClaudeCode => prepare_claude_code_managed_removal(paths, &agent_effective_loopback_origin("claude-code", port)),
        AgentClient::ClaudeDesktop => prepare_claude_desktop_managed_removal(paths),
        AgentClient::Codex => prepare_codex_managed_removal(paths),
        AgentClient::OpenCode => prepare_opencode_managed_removal(paths),
        AgentClient::OpenClaw => prepare_openclaw_managed_removal(paths),
        AgentClient::Hermes => prepare_hermes_managed_removal(paths),
        AgentClient::DeepSeekHarness => prepare_deepseek_harness_managed_removal(paths),
        AgentClient::ZCode => prepare_zcode_managed_removal(paths),
        AgentClient::WorkBuddy => prepare_workbuddy_managed_removal(paths),
        AgentClient::StepCode => prepare_stepcode_removal(paths),
        AgentClient::AntigravityCli => prepare_antigravity_removal(client, paths),
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => prepare_copilot_removal(client, paths),
        AgentClient::KimiCode => prepare_toml_client_removal(paths, &KIMI_CODE_SPEC),
        AgentClient::GrokBuild => prepare_toml_client_removal(paths, &GROK_BUILD_SPEC),
        AgentClient::Omp => prepare_omp_managed_removal(paths),
    }
}

fn prepare_claude_desktop_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    if paths.len() != 4 {
        return Err("Claude Desktop configuration path is unavailable on the current platform".into());
    }
    let meta = read_agent_json_or_empty(&paths[3], "Claude Desktop configuration index")?;
    let applied_id = meta.get("appliedId").and_then(JsonValue::as_str);
    let managed_active = !claude_desktop_has_hybrid_pointer(&meta)
        && (applied_id == Some(CLAUDE_DESKTOP_PROFILE_ID)
            || (applied_id.is_none() && agent_has_managed_marker(AgentClient::ClaudeDesktop, paths)?));
    let mut changed = Vec::new();
    for (path, label) in [(&paths[0], "Claude Desktop main configuration"), (&paths[1], "Claude Desktop 3P configuration")] {
        if let Some(u) = prepare_json_removal(path, label, false, |root| {
            if managed_active && root.get("deploymentMode").and_then(JsonValue::as_str) == Some("3p") {
                root.remove("deploymentMode");
                true
            } else { false }
        })? { changed.push(u); }
    }
    if let Some(u) = prepare_json_removal(&paths[2], "Claude Desktop gateway configuration", false, |root| {
        CLAUDE_DESKTOP_PROFILE_KEYS.iter().fold(false, |acc, k| acc | root.remove(*k).is_some())
    })? { changed.push(u); }
    if let Some(u) = prepare_json_removal(&paths[3], "Claude Desktop configuration index", false, |root| {
        let mut updated = false;
        if root.get("appliedId").and_then(JsonValue::as_str) == Some(CLAUDE_DESKTOP_PROFILE_ID) {
            root.remove("appliedId");
            updated = true;
        }
        let empty = root.get_mut("entries").and_then(JsonValue::as_array_mut).is_some_and(|entries| {
            let old = entries.len();
            entries.retain(|e| e.get("id").and_then(JsonValue::as_str) != Some(CLAUDE_DESKTOP_PROFILE_ID));
            updated |= entries.len() != old;
            entries.is_empty()
        });
        if empty { root.remove("entries"); }
        updated
    })? { changed.push(u); }
    Ok(changed)
}

pub(crate) fn prepare_claude_code_managed_removal(paths: &[PathBuf], expected_base_url: &str) -> Result<Images, String> {
    let path = paths.first().ok_or("Claude Code configuration path is unavailable on the current platform")?;
    let expected = reqwest::Url::parse(expected_base_url).map_err(|_| "Invalid CPA access URL".to_string())?;
    let updated = prepare_json_removal(path, "Claude Code configuration", false, |root| {
        let env_obj = root.get("env").and_then(JsonValue::as_object);
        let managed = env_obj.and_then(|e| e.get("ANTHROPIC_BASE_URL")?.as_str())
            .is_some_and(|u| reqwest::Url::parse(u.trim()).is_ok_and(|u| u == expected));
        if !managed { return false; }
        let managed_model = env_obj
            .and_then(|e| e.get(CLAUDE_CODE_MANAGED_STARTUP_MODEL_ENV).or_else(|| e.get("ANTHROPIC_MODEL"))?.as_str())
            .map(str::to_string);
        let has_record = env_obj.is_some_and(|e| e.contains_key(CLAUDE_CODE_MANAGED_STARTUP_MODEL_ENV));
        let managed_role = !has_record && root.get("model").and_then(JsonValue::as_str).is_some_and(|model| {
            let base = strip_claude_code_context_suffix(model);
            matches!(base.to_ascii_lowercase().as_str(), "opus" | "sonnet" | "haiku" | "fable")
                || env_obj.is_some_and(|e| [
                    "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL",
                    "ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_DEFAULT_FABLE_MODEL",
                ].iter().any(|k| e.get(*k).and_then(JsonValue::as_str).is_some_and(|r| strip_claude_code_context_suffix(r) == base)))
        });
        restore_claude_code_compaction_settings(root, None);
        if managed_role || root.get("model").and_then(JsonValue::as_str) == managed_model.as_deref() {
            root.remove("model");
        }
        let env_empty = root.get_mut("env").and_then(JsonValue::as_object_mut).is_some_and(|env| {
            for k in CLAUDE_CODE_MANAGED_ENV_KEYS { env.remove(*k); }
            env.is_empty()
        });
        if env_empty { root.remove("env"); }
        true
    })?;
    Ok(updated.into_iter().collect())
}

fn prepare_codex_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    let path = paths.first().ok_or("Codex configuration path is unavailable on the current platform")?;
    if !path.is_file() { return Ok(Vec::new()); }
    let mut doc = parse_codex_document(Some(&read_text_with_label(path, "Codex configuration")?), "Codex configuration")?;
    restore_codex_proxy_identity_for_removal(&mut doc, path)?;
    let sel = doc.get("model_provider").and_then(TomlItem::as_str) == Some(MANAGED_AGENT_PROVIDER_ID);
    let cat = doc.get("model_catalog_json").and_then(TomlItem::as_str) == Some(CODEX_MODEL_CATALOG_FILE);
    let prov = doc.get("model_providers").and_then(TomlItem::as_table).is_some_and(|p| p.contains_key(MANAGED_AGENT_PROVIDER_ID));
    if !sel && !cat && !prov { return Ok(Vec::new()); }
    if sel { doc.remove("model_provider"); doc.remove("model"); }
    if cat { doc.remove("model_catalog_json"); }
    let rendered = validate_toml_doc(&doc, "restored Codex")?;
    let mut changed = vec![(path.clone(), (!rendered.trim().is_empty()).then(|| rendered.into_bytes()))];
    if cat { changed.push((path.with_file_name(CODEX_MODEL_CATALOG_FILE), None)); }
    Ok(changed)
}

fn prepare_opencode_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    let path = paths.first().ok_or("OpenCode configuration path is unavailable on the current platform")?;
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    Ok(prepare_json_removal(path, "OpenCode configuration", true, |root| {
        let mut changed = false;
        if root.get("model").and_then(JsonValue::as_str).is_some_and(|m| m.starts_with(&prefix)) {
            root.remove("model");
            changed = true;
        }
        let empty = root.get_mut("provider").and_then(JsonValue::as_object_mut).is_some_and(|p| {
            changed |= p.remove(MANAGED_AGENT_PROVIDER_ID).is_some();
            p.is_empty()
        });
        if empty { root.remove("provider"); }
        changed
    })?.into_iter().collect())
}

fn prepare_zcode_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    let path = paths.first().ok_or("ZCode provider configuration path is unavailable")?;
    Ok(prepare_json_removal(path, "ZCode provider configuration", false, |root| {
        let Some(cfg) = root.get_mut("config").and_then(JsonValue::as_object_mut) else { return false };
        let mut changed = false;
        if cfg.get("defaultModelSelection").and_then(|s| s.get("providerId")?.as_str()) == Some(MANAGED_AGENT_PROVIDER_ID) {
            cfg.remove("defaultModelSelection");
            changed = true;
        }
        if let Some(order) = cfg.get_mut("providerOrder").and_then(JsonValue::as_array_mut) {
            let old = order.len();
            order.retain(|i| i.as_str() != Some(MANAGED_AGENT_PROVIDER_ID));
            changed |= order.len() != old;
        }
        for (parent_key, arr_key) in [
            ("providerConfigRules", "providerRules"),
            ("modelConfigRules", "providerModelRules"),
            ("modelConfigRules", "manualProviderModelRules"),
        ] {
            if let Some(arr) = cfg.get_mut(parent_key).and_then(|v| v.get_mut(arr_key)?.as_array_mut()) {
                let old = arr.len();
                arr.retain(|r| r.get("providerId").and_then(JsonValue::as_str) != Some(MANAGED_AGENT_PROVIDER_ID));
                changed |= arr.len() != old;
            }
        }
        changed
    })?.into_iter().collect())
}

fn prepare_toml_client_removal(paths: &[PathBuf], spec: &TomlClientSpec) -> Result<Images, String> {
    let path = paths.first().ok_or_else(|| format!("{} configuration path is unavailable on the current platform", spec.label))?;
    if !path.is_file() { return Ok(Vec::new()); }
    let mut doc = parse_codex_document(Some(&read_text_with_label(path, &format!("{} configuration", spec.label))?), &format!("{} configuration", spec.label))?;
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let mut changed = false;

    let default_tbl: Option<&mut dyn toml_edit::TableLike> = match spec.default_section {
        Some(sec) => doc.as_table_mut().get_mut(sec).and_then(TomlItem::as_table_like_mut),
        None => Some(doc.as_table_mut()),
    };
    if let Some(t) = default_tbl {
        if t.get(spec.default_key).and_then(TomlItem::as_str).is_some_and(|m| m.starts_with(&prefix)) {
            t.remove(spec.default_key);
            changed = true;
        }
    }
    if let Some((sec, _)) = spec.provider_section {
        if let Some(p) = doc.as_table_mut().get_mut(sec).and_then(TomlItem::as_table_like_mut) {
            changed |= p.remove(MANAGED_AGENT_PROVIDER_ID).is_some();
        }
    }
    if let Some(m) = doc.as_table_mut().get_mut(spec.model_section).and_then(TomlItem::as_table_like_mut) {
        changed |= remove_prefixed_toml_keys(m, &prefix);
    }
    for sec in spec.provider_section.map(|(s, _)| s).into_iter().chain([spec.model_section]).chain(spec.default_section) {
        if doc.as_table().get(sec).and_then(TomlItem::as_table_like).is_some_and(|t| t.is_empty()) {
            doc.as_table_mut().remove(sec);
        }
    }
    if !changed { return Ok(Vec::new()); }
    let rendered = validate_toml_doc(&doc, &format!("restored {}", spec.label))?;
    Ok(vec![(path.clone(), (!rendered.trim().is_empty()).then(|| rendered.into_bytes()))])
}

fn prepare_openclaw_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    let path = paths.first().ok_or("OpenClaw configuration path is unavailable on the current platform")?;
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    Ok(prepare_json_removal(path, "OpenClaw configuration", true, |root| {
        let mut changed = false;
        if let Some(models) = root.get_mut("models").and_then(JsonValue::as_object_mut) {
            let empty = models.get_mut("providers").and_then(JsonValue::as_object_mut).is_some_and(|p| {
                changed |= p.remove(MANAGED_AGENT_PROVIDER_ID).is_some();
                p.is_empty()
            });
            if empty { models.remove("providers"); }
        }
        if let Some(defaults) = root.get_mut("agents").and_then(JsonValue::as_object_mut)
            .and_then(|a| a.get_mut("defaults")?.as_object_mut())
        {
            let m_empty = defaults.get_mut("model").and_then(JsonValue::as_object_mut).is_some_and(|m| {
                if m.get("primary").and_then(JsonValue::as_str).is_some_and(|v| v.starts_with(&prefix)) {
                    m.remove("primary");
                    changed = true;
                }
                m.is_empty()
            });
            if m_empty { defaults.remove("model"); }
            let c_empty = defaults.get_mut("models").and_then(JsonValue::as_object_mut).is_some_and(|c| {
                let old = c.len();
                c.retain(|k, _| !k.starts_with(&prefix));
                changed |= c.len() != old;
                c.is_empty()
            });
            if c_empty { defaults.remove("models"); }
        }
        changed
    })?.into_iter().collect())
}

fn prepare_hermes_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    let path = paths.first().ok_or("Hermes configuration path is unavailable on the current platform")?;
    if !path.is_file() { return Ok(Vec::new()); }
    let content = read_text_with_label(path, "Hermes configuration")?;
    let mut updated: YamlValue = serde_norway::from_str(&content).map_err(|e| format!("Failed to parse Hermes configuration: {e}"))?;
    let root = updated.as_mapping_mut().ok_or("Hermes configuration root must be a mapping")?;
    let mut changed = false;
    let p_empty = root.get_mut(yaml_key("custom_providers")).and_then(YamlValue::as_sequence_mut).is_some_and(|p| {
        let old = p.len();
        p.retain(|v| v.get("name").and_then(YamlValue::as_str) != Some(MANAGED_AGENT_PROVIDER_ID));
        changed |= p.len() != old;
        p.is_empty()
    });
    if p_empty { root.remove(yaml_key("custom_providers")); }
    let m_empty = root.get_mut(yaml_key("model")).and_then(YamlValue::as_mapping_mut).is_some_and(|m| {
        if m.get(yaml_key("provider")).and_then(YamlValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID) {
            m.remove(yaml_key("provider"));
            m.remove(yaml_key("default"));
            changed = true;
        }
        m.is_empty()
    });
    if m_empty { root.remove(yaml_key("model")); }
    if !changed { return Ok(Vec::new()); }
    let bytes = (!root.is_empty()).then(|| render_updated_core_yaml(&content, updated)).transpose()?.map(String::into_bytes);
    Ok(vec![(path.clone(), bytes)])
}

fn remove_dsh_settings_fields(root: &mut YamlMap) -> bool {
    let mut changed = false;
    let remove_llm = root.get_mut(yaml_key("llm-pi-ai")).and_then(YamlValue::as_mapping_mut).is_some_and(|llm| {
        let remove_p = llm.get_mut(yaml_key("providers")).and_then(YamlValue::as_mapping_mut).is_some_and(|p| {
            changed |= p.remove(yaml_key(DEEPSEEK_HARNESS_PROVIDER_ID)).is_some();
            p.is_empty()
        });
        if remove_p { llm.remove(yaml_key("providers")); }
        llm.is_empty()
    });
    if remove_llm { root.remove(yaml_key("llm-pi-ai")); }
    if root.get(yaml_key("agent-default-model")).and_then(YamlValue::as_mapping)
        .and_then(|s| yaml_mapping_value(s, "provider")?.as_str()) == Some(DEEPSEEK_HARNESS_PROVIDER_ID)
    {
        root.remove(yaml_key("agent-default-model"));
        changed = true;
    }
    changed
}

fn remove_dsh_cordis_patch_fields(seq: &mut Vec<YamlValue>) -> bool {
    let mut changed = false;
    let mut remove_indices = Vec::new();
    for (i, item) in seq.iter_mut().enumerate() {
        match item.get("id").and_then(YamlValue::as_str) {
            Some("llm-pi-ai") => if let Some(cfg) = item.get_mut("config").and_then(YamlValue::as_mapping_mut) {
                if cfg.get_mut(yaml_key("providers")).and_then(YamlValue::as_mapping_mut).is_some_and(|p| {
                    let removed = p.remove(yaml_key(DEEPSEEK_HARNESS_PROVIDER_ID)).is_some();
                    changed |= removed;
                    removed && p.is_empty()
                }) { cfg.remove(yaml_key("providers")); }
                if cfg.is_empty() { remove_indices.push(i); }
            },
            Some("agent-default-model") => if item.get("config").and_then(YamlValue::as_mapping)
                .and_then(|c| c.get(yaml_key("provider"))?.as_str()) == Some(DEEPSEEK_HARNESS_PROVIDER_ID)
            {
                changed = true;
                remove_indices.push(i);
            },
            Some("subagent-model-selection-settings") => if let Some(cfg) = item.get_mut("config").and_then(YamlValue::as_mapping_mut) {
                if cfg.get_mut(yaml_key("allowedModels")).and_then(YamlValue::as_sequence_mut).is_some_and(|allowed| {
                    let old = allowed.len();
                    allowed.retain(|e| e.as_mapping().and_then(|m| m.get(yaml_key("provider"))?.as_str()) != Some(DEEPSEEK_HARNESS_PROVIDER_ID));
                    changed |= allowed.len() != old;
                    allowed.is_empty()
                }) { cfg.remove(yaml_key("allowedModels")); }
                if cfg.is_empty() || (cfg.len() == 1 && cfg.contains_key(yaml_key("enabled"))) { remove_indices.push(i); }
            },
            _ => {}
        }
    }
    for &i in remove_indices.iter().rev() { seq.remove(i); changed = true; }
    changed
}

pub(crate) fn prepare_deepseek_harness_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    if paths.len() != 2 { return Err("Invalid number of DeepSeek Harness configuration paths".into()); }
    let mut changed_paths = Vec::new();
    if paths[0].is_file() {
        let current = fs::read_to_string(&paths[0]).map_err(|e| format!("Failed to read DeepSeek Harness settings: {e}"))?;
        let (mut changed, mut empty) = (false, false);
        let rendered = if is_cordis_patch(&paths[0], Some(&current)) {
            render_agent_yaml_sequence_update(Some(&current), "DeepSeek Harness Cordis patch", |seq| {
                changed = remove_dsh_cordis_patch_fields(seq);
                empty = seq.is_empty();
                Ok(())
            })?
        } else {
            render_agent_yaml_mapping_update(Some(&current), "DeepSeek Harness settings", |root| {
                changed = remove_dsh_settings_fields(root);
                empty = root.is_empty();
                Ok(())
            })?
        };
        if changed {
            changed_paths.push((paths[0].clone(), (!empty).then(|| rendered.into_bytes())));
        }
    }
    if paths[1].is_file() {
        let current = fs::read_to_string(&paths[1]).map_err(|e| format!("Failed to read DeepSeek Harness credentials: {e}"))?;
        let (mut changed, mut empty) = (false, false);
        let rendered = render_agent_yaml_mapping_update(Some(&current), "DeepSeek Harness credentials", |root| {
            if !root.is_empty() {
                validate_dsh_creds(root, "DeepSeek Harness credentials")?;
                changed = root.remove(yaml_key(DEEPSEEK_HARNESS_CREDENTIAL)).is_some();
                let remove_refs = root.get_mut(yaml_key("refs")).and_then(YamlValue::as_mapping_mut).is_some_and(|refs| {
                    changed |= refs.remove(yaml_key(DEEPSEEK_HARNESS_CREDENTIAL)).is_some();
                    refs.is_empty()
                });
                if remove_refs { root.remove(yaml_key("refs")); }
            }
            empty = dsh_creds_is_empty(root);
            Ok(())
        })?;
        if changed {
            changed_paths.push((paths[1].clone(), (!empty).then(|| rendered.into_bytes())));
        }
    }
    Ok(changed_paths)
}

pub(crate) fn prepare_omp_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    if paths.len() != 2 { return Err("Invalid number of Oh My Pi configuration paths".into()); }
    let mut updates = Vec::new();
    if paths[0].is_file() {
        let content = read_text_with_label(&paths[0], "Oh My Pi models.yml")?;
        let mut empty = false;
        let rendered = render_agent_yaml_mapping_update(Some(&content), "Oh My Pi models.yml", |root| {
            if root.get_mut(yaml_key("providers")).and_then(YamlValue::as_mapping_mut).is_some_and(|p| {
                p.remove(yaml_key(OMP_AGENT_PROVIDER_ID));
                p.is_empty()
            }) { root.remove(yaml_key("providers")); }
            empty = root.is_empty();
            Ok(())
        })?;
        updates.push((paths[0].clone(), (!empty).then(|| rendered.into_bytes())));
    }
    if paths[1].is_file() {
        let content = read_text_with_label(&paths[1], "Oh My Pi config.yml")?;
        let prefix = format!("{OMP_AGENT_PROVIDER_ID}/");
        let mut empty = false;
        let rendered = render_agent_yaml_mapping_update(Some(&content), "Oh My Pi config.yml", |root| {
            if root.get_mut(yaml_key("modelRoles")).and_then(YamlValue::as_mapping_mut).is_some_and(|r| {
                if r.get(yaml_key("default")).and_then(YamlValue::as_str).is_some_and(|v| v.starts_with(&prefix)) {
                    r.remove(yaml_key("default"));
                }
                r.is_empty()
            }) { root.remove(yaml_key("modelRoles")); }
            empty = root.is_empty();
            Ok(())
        })?;
        updates.push((paths[1].clone(), (!empty).then(|| rendered.into_bytes())));
    }
    Ok(updates)
}

// ── Selective restoration from recorded backups ────────────────────────────

fn restore_claude_code_compaction_settings(root: &mut JsonMap<String, JsonValue>, original: Option<&JsonMap<String, JsonValue>>) {
    let env = root.get("env").and_then(JsonValue::as_object);
    let mut managed_models: Vec<String> = env
        .and_then(|e| e.get(CLAUDE_CODE_MANAGED_MODEL_SETTINGS_ENV)?.as_str())
        .and_then(|v| serde_json::from_str::<Vec<String>>(v).ok())
        .unwrap_or_else(|| {
            [
                "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_DEFAULT_FABLE_MODEL",
                "ANTHROPIC_MODEL", "CLAUDE_CODE_SUBAGENT_MODEL",
            ].iter().filter_map(|k| env?.get(*k)?.as_str())
                .chain(root.get("model").and_then(JsonValue::as_str))
                .map(|m| strip_claude_code_context_suffix(m).to_string())
                .collect()
        });
    managed_models.sort();
    managed_models.dedup();
    for k in ["autoCompactWindow", "autoCompactEnabled"] { restore_json_key(root, original, k); }
    let orig_models = original.and_then(|o| o.get("modelSettings"));
    if orig_models.is_some_and(|v| !v.is_object()) {
        restore_json_key(root, original, "modelSettings");
        return;
    }
    let orig_models = orig_models.and_then(JsonValue::as_object);
    if let Some(models) = root.get_mut("modelSettings").and_then(JsonValue::as_object_mut) {
        for model in managed_models {
            let orig_entry = orig_models.and_then(|m| m.get(&model));
            if let Some(entry) = models.get_mut(&model).and_then(JsonValue::as_object_mut) {
                restore_json_key(entry, orig_entry.and_then(JsonValue::as_object), "autoCompactWindow");
                if entry.is_empty() && orig_entry.is_none() { models.remove(&model); }
            }
        }
        if models.is_empty() && orig_models.is_none() { root.remove("modelSettings"); }
    }
}

pub(crate) fn build_restored_claude_code_config(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let mut root = parse_agent_json_object(Some(current), "Current Claude Code configuration")?;
    let orig = original.map(|c| parse_agent_json_object(Some(c), "Original Claude Code configuration")).transpose()?;
    restore_claude_code_compaction_settings(&mut root, orig.as_ref());
    restore_json_key(&mut root, orig.as_ref(), "model");
    restore_json_child(&mut root, orig.as_ref(), "env", true, |env, orig_env| {
        for k in CLAUDE_CODE_MANAGED_ENV_KEYS { restore_json_key(env, orig_env, k); }
        // Older connections forced "0". The recorded original includes subsequent user edits.
        if env.get(CLAUDE_CODE_AUTO_MODE_SERVER_ENV).and_then(JsonValue::as_str) == Some("0") {
            restore_json_key(env, orig_env, CLAUDE_CODE_AUTO_MODE_SERVER_ENV);
        }
    });
    render_restored_json(root, original.is_some(), "Restored Claude Code configuration")
}

pub(crate) fn build_restored_claude_desktop_config(index: usize, current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let mut root = parse_agent_json_object(Some(current), "Current Claude Desktop configuration")?;
    let orig = original.map(|c| parse_agent_json_object(Some(c), "Original Claude Desktop configuration")).transpose()?;
    match index {
        0 | 1 => restore_json_key(&mut root, orig.as_ref(), "deploymentMode"),
        2 => for k in CLAUDE_DESKTOP_PROFILE_KEYS { restore_json_key(&mut root, orig.as_ref(), k); },
        3 => {
            restore_json_key(&mut root, orig.as_ref(), "appliedId");
            restore_json_key(&mut root, orig.as_ref(), "hybridPointer");
            let mut entries = root.remove("entries").and_then(|v| v.as_array().cloned()).unwrap_or_default();
            entries.retain(|e| e.get("id").and_then(JsonValue::as_str) != Some(CLAUDE_DESKTOP_PROFILE_ID));
            entries.extend(orig.as_ref().and_then(|o| o.get("entries")?.as_array()).into_iter().flatten()
                .filter(|e| e.get("id").and_then(JsonValue::as_str) == Some(CLAUDE_DESKTOP_PROFILE_ID)).cloned());
            if !entries.is_empty() || orig.as_ref().and_then(|o| o.get("entries")).is_some() {
                root.insert("entries".into(), JsonValue::Array(entries));
            }
        }
        _ => return Err("Invalid Claude Desktop configuration file index".into()),
    }
    render_restored_json(root, original.is_some(), "Restored Claude Desktop configuration")
}

fn build_restored_opencode_config(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let mut root = parse_agent_json5_object(Some(current), "Current OpenCode configuration")?;
    let orig = original.map(|c| parse_agent_json5_object(Some(c), "Original OpenCode configuration")).transpose()?;
    for k in ["$schema", "model"] { restore_json_key(&mut root, orig.as_ref(), k); }
    restore_json_child(&mut root, orig.as_ref(), "provider", true, |providers, orig_p| {
        restore_json_child(providers, orig_p, MANAGED_AGENT_PROVIDER_ID, false, |managed, orig_m| {
            for k in ["npm", "name", "models"] { restore_json_key(managed, orig_m, k); }
            restore_json_child(managed, orig_m, "options", true, |opts, orig_o| {
                for k in ["baseURL", "apiKey"] { restore_json_key(opts, orig_o, k); }
            });
        });
    });
    Ok(render_restored_json(root, original.is_some(), "Restored OpenCode configuration")?
        .map(|r| prepend_json5_comments(r, Some(current))))
}

pub(crate) fn build_restored_zcode_provider_config(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let mut root = JsonValue::Object(parse_agent_json_object(Some(current), "Current ZCode provider configuration")?);
    let orig = original.map(|c| parse_agent_json_object(Some(c), "Original ZCode provider configuration")).transpose()?.map(JsonValue::Object);
    if root.pointer("/config").is_none() {
        return render_restored_json(root.as_object().cloned().ok_or("Invalid ZCode provider configuration")?, original.is_some(), "Restored ZCode provider configuration");
    }
    let cfg = root.pointer_mut("/config").and_then(JsonValue::as_object_mut).ok_or("ZCode provider configuration has invalid config")?;
    let orig_cfg = orig.as_ref().and_then(|v| v.pointer("/config"));
    if original.is_none() || cfg.get("defaultModelSelection").and_then(|s| s.get("providerId")?.as_str()) == Some(MANAGED_AGENT_PROVIDER_ID) {
        restore_json_key(cfg, orig_cfg.and_then(JsonValue::as_object), "defaultModelSelection");
    }
    if let Some(order) = cfg.get_mut("providerOrder").and_then(JsonValue::as_array_mut) {
        order.retain(|i| i.as_str() != Some(MANAGED_AGENT_PROVIDER_ID));
        if let Some(idx) = orig_cfg.and_then(|v| v.get("providerOrder")?.as_array())
            .and_then(|o| o.iter().position(|i| i.as_str() == Some(MANAGED_AGENT_PROVIDER_ID)))
        {
            order.insert(idx.min(order.len()), json!(MANAGED_AGENT_PROVIDER_ID));
        }
    }
    for ptr in ["/providerConfigRules/providerRules", "/modelConfigRules/providerModelRules", "/modelConfigRules/manualProviderModelRules"] {
        let full = format!("/config{ptr}");
        let Some(rules) = root.pointer(&full).and_then(JsonValue::as_array).cloned() else { continue };
        let mut retained: Vec<_> = rules.into_iter()
            .filter(|r| r.get("providerId").and_then(JsonValue::as_str) != Some(MANAGED_AGENT_PROVIDER_ID)).collect();
        if let Some(orig_rules) = orig_cfg.and_then(|v| v.pointer(ptr)?.as_array()) {
            for (idx, rule) in orig_rules.iter().enumerate() {
                if rule.get("providerId").and_then(JsonValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID) {
                    retained.insert(idx.min(retained.len()), rule.clone());
                }
            }
        }
        if let Some(target) = root.pointer_mut(&full) { *target = JsonValue::Array(retained); }
    }
    if original.is_none() {
        let empty_scaffold = root.get("config").and_then(JsonValue::as_object).is_some_and(|c| {
            c.get("defaultModelSelection").is_none()
                && c.get("providerOrder").and_then(JsonValue::as_array).is_none_or(Vec::is_empty)
                && ["/config/providerConfigRules/providerRules", "/config/modelConfigRules/providerModelRules", "/config/modelConfigRules/manualProviderModelRules"]
                    .iter().all(|p| root.pointer(p).and_then(JsonValue::as_array).is_some_and(Vec::is_empty))
                && c.len() <= 3
        });
        if empty_scaffold && root.as_object().is_some_and(|r| r.len() <= 2) { return Ok(None); }
    }
    render_agent_json(root.as_object().cloned().ok_or("Invalid ZCode provider configuration")?, "Restored ZCode provider configuration").map(Some)
}

pub(crate) fn build_restored_kimi_code_config(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    build_restored_toml_client(current, original, &KIMI_CODE_SPEC)
}

pub(crate) fn build_restored_grok_build_config(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    build_restored_toml_client(current, original, &GROK_BUILD_SPEC)
}

fn build_restored_toml_client(current: &str, original: Option<&str>, spec: &TomlClientSpec) -> Result<Option<String>, String> {
    let mut doc = parse_codex_document(Some(current), &format!("Current {} configuration", spec.label))?;
    let orig = original.map(|c| parse_codex_document(Some(c), &format!("Original {} configuration", spec.label))).transpose()?;
    if let Some(o) = orig.as_ref() { merge_missing_codex_table_items(doc.as_table_mut(), o.as_table()); }

    if let Some(sec) = spec.default_section {
        let orig_tbl = orig.as_ref().and_then(|d| d.as_table().get(sec)?.as_table());
        if let Some(cur_tbl) = doc.as_table_mut().get_mut(sec).and_then(TomlItem::as_table_mut) {
            restore_codex_table_item(cur_tbl, orig_tbl, spec.default_key);
        }
    } else {
        restore_codex_table_item(doc.as_table_mut(), orig.as_ref().map(TomlDoc::as_table), spec.default_key);
    }
    if let Some((sec, managed_keys)) = spec.provider_section {
        let orig_p = orig.as_ref().and_then(|d| d.as_table().get(sec)?.as_table()?.get(MANAGED_AGENT_PROVIDER_ID)?.as_table()).cloned();
        if let Some(ps) = doc.as_table_mut().get_mut(sec).and_then(TomlItem::as_table_mut) {
            if let Some(cur_p) = ps.get_mut(MANAGED_AGENT_PROVIDER_ID).and_then(TomlItem::as_table_mut) {
                for k in managed_keys { restore_codex_table_item(cur_p, orig_p.as_ref(), k); }
                if cur_p.is_empty() { ps.remove(MANAGED_AGENT_PROVIDER_ID); }
            }
        }
    }
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let orig_models: Vec<_> = orig.as_ref().and_then(|d| d.as_table().get(spec.model_section)?.as_table())
        .map(|m| m.iter().filter(|(k, _)| k.starts_with(&prefix)).map(|(k, v)| (k.to_string(), v.clone())).collect())
        .unwrap_or_default();
    if let Some(models) = doc.as_table_mut().get_mut(spec.model_section).and_then(TomlItem::as_table_mut) {
        remove_prefixed_toml_keys(models, &prefix);
        for (k, v) in &orig_models { models.insert(k, v.clone()); }
    } else if !orig_models.is_empty() {
        let models = ensure_toml_child_table(doc.as_table_mut(), spec.model_section);
        for (k, v) in &orig_models { models.insert(k, v.clone()); }
    }
    for sec in spec.provider_section.map(|(s, _)| s).into_iter().chain([spec.model_section]).chain(spec.default_section) {
        if doc.as_table().get(sec).and_then(TomlItem::as_table).is_some_and(TomlTable::is_empty) {
            doc.as_table_mut().remove(sec);
        }
    }
    let rendered = validate_toml_doc(&doc, &format!("restored {}", spec.label))?;
    Ok((!(original.is_none() && rendered.trim().is_empty())).then_some(rendered))
}

pub(crate) fn build_restored_openclaw_config(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let mut root = parse_agent_json5_object(Some(current), "current OpenClaw configuration")?;
    let orig = original.map(|c| parse_agent_json5_object(Some(c), "original OpenClaw configuration")).transpose()?;
    restore_json_child(&mut root, orig.as_ref(), "models", true, |models, orig_m| {
        restore_json_key(models, orig_m, "mode");
        restore_json_child(models, orig_m, "providers", true, |providers, orig_p| {
            restore_json_child(providers, orig_p, MANAGED_AGENT_PROVIDER_ID, false, |managed, orig_man| {
                for k in ["baseUrl", "apiKey", "api", "models"] { restore_json_key(managed, orig_man, k); }
            });
        });
    });
    let orig_agents = orig.as_ref().and_then(|o| o.get("agents")?.as_object());
    if let Some(agents) = root.get_mut("agents").and_then(JsonValue::as_object_mut) {
        let orig_defaults = orig_agents.and_then(|a| a.get("defaults")?.as_object());
        if let Some(defaults) = agents.get_mut("defaults").and_then(JsonValue::as_object_mut) {
            restore_json_child(defaults, orig_defaults, "model", true, |m, om| restore_json_key(m, om, "primary"));
            let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
            restore_json_child(defaults, orig_defaults, "models", true, |cat, orig_cat| {
                cat.retain(|n, _| !n.starts_with(&prefix));
                if let Some(oc) = orig_cat {
                    cat.extend(oc.iter().filter(|(n, _)| n.starts_with(&prefix)).map(|(k, v)| (k.clone(), v.clone())));
                }
            });
            if defaults.is_empty() && orig_defaults.is_none() { agents.remove("defaults"); }
        }
        if agents.is_empty() && orig_agents.is_none() { root.remove("agents"); }
    }
    Ok(render_restored_json(root, original.is_some(), "Restored OpenClaw configuration")?
        .map(|r| prepend_json5_comments(r, Some(current))))
}

pub(crate) fn build_restored_hermes_config(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let mut updated: YamlValue = serde_norway::from_str(current).map_err(|e| format!("Invalid current Hermes configuration format: {e}"))?;
    let root = updated.as_mapping_mut().ok_or("Current Hermes configuration root must be a mapping")?;
    let orig_val = original.map(|c| serde_norway::from_str::<YamlValue>(c).map_err(|e| format!("Invalid original Hermes configuration format: {e}"))).transpose()?;
    let orig_root = orig_val.as_ref().and_then(YamlValue::as_mapping);
    let orig_managed = orig_root.and_then(|r| r.get(yaml_key("custom_providers"))?.as_sequence())
        .and_then(|p| p.iter().find(|v| v.get("name").and_then(YamlValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)))
        .and_then(YamlValue::as_mapping);

    if let Some(providers) = root.get_mut(yaml_key("custom_providers")).and_then(YamlValue::as_sequence_mut) {
        let cur_managed = providers.iter()
            .find(|v| v.get("name").and_then(YamlValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID))
            .and_then(YamlValue::as_mapping).cloned();
        providers.retain(|v| v.get("name").and_then(YamlValue::as_str) != Some(MANAGED_AGENT_PROVIDER_ID));
        let mut managed = cur_managed.unwrap_or_default();
        for k in ["name", "base_url", "api_key", "api_mode", "model", "models"] {
            restore_yaml_key(&mut managed, orig_managed, k);
        }
        if orig_managed.is_some() {
            providers.push(YamlValue::Mapping(managed));
        } else if !managed.is_empty() {
            managed.insert(yaml_key("name"), yaml_str(MANAGED_AGENT_PROVIDER_ID));
            providers.push(YamlValue::Mapping(managed));
        }
        if providers.is_empty() && orig_root.and_then(|r| r.get(yaml_key("custom_providers"))).is_none() {
            root.remove(yaml_key("custom_providers"));
        }
    } else {
        restore_yaml_key(root, orig_root, "custom_providers");
    }
    let orig_model = orig_root.and_then(|r| r.get(yaml_key("model"))?.as_mapping());
    if let Some(model) = root.get_mut(yaml_key("model")).and_then(YamlValue::as_mapping_mut) {
        for k in ["default", "provider"] { restore_yaml_key(model, orig_model, k); }
        if model.is_empty() && orig_model.is_none() { root.remove(yaml_key("model")); }
    } else {
        restore_yaml_key(root, orig_root, "model");
    }
    if root.is_empty() && original.is_none() { Ok(None) } else { render_updated_core_yaml(current, updated).map(Some) }
}

pub(crate) fn build_restored_deepseek_harness_settings(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    if is_cordis_patch_content(current) {
        let orig_seq = parse_agent_yaml_sequence(original, "Original DeepSeek Harness Cordis patch")?;
        let orig_cfg = |id: &str| orig_seq.iter().find(|i| cordis_entry_has_id(i, id)).and_then(|i| i.get("config"));
        let orig_prov = orig_cfg("llm-pi-ai").and_then(|c| c.get("providers")?.get(DEEPSEEK_HARNESS_PROVIDER_ID)).cloned();
        let orig_def = orig_cfg("agent-default-model").cloned();
        let orig_allowed = orig_cfg("subagent-model-selection-settings").and_then(|c| c.get("allowedModels")).cloned();
        let mut empty = false;
        let rendered = render_agent_yaml_sequence_update(Some(current), "Current DeepSeek Harness Cordis patch", |seq| {
            if let Some(entry) = seq.iter_mut().find(|i| cordis_entry_has_id(i, "llm-pi-ai")) {
                let m = entry.as_mapping_mut().unwrap();
                let cfg = yaml_child_map_mut(m, "config", "llm-pi-ai.config")?;
                let ps = yaml_child_map_mut(cfg, "providers", "llm-pi-ai.config.providers")?;
                if let Some(orig) = &orig_prov { ps.insert(yaml_key(DEEPSEEK_HARNESS_PROVIDER_ID), orig.clone()); }
                else { ps.remove(yaml_key(DEEPSEEK_HARNESS_PROVIDER_ID)); }
            } else if let Some(orig) = &orig_prov {
                let m = find_or_push_cordis_entry(seq, "llm-pi-ai", "@deepseek-ai/dsh-llm-pi-ai").as_mapping_mut().unwrap();
                let cfg = yaml_child_map_mut(m, "config", "llm-pi-ai.config")?;
                yaml_child_map_mut(cfg, "providers", "llm-pi-ai.config.providers")?
                    .insert(yaml_key(DEEPSEEK_HARNESS_PROVIDER_ID), orig.clone());
            }
            let def_pos = seq.iter().position(|i| cordis_entry_has_id(i, "agent-default-model"));
            if let Some(od) = &orig_def {
                find_or_push_cordis_entry(seq, "agent-default-model", "@deepseek-ai/dsh-agent-default-model")
                    .as_mapping_mut().unwrap().insert(yaml_key("config"), od.clone());
            } else if let Some(pos) = def_pos {
                seq.remove(pos);
            }
            if let Some(entry) = seq.iter_mut().find(|i| cordis_entry_has_id(i, "subagent-model-selection-settings")) {
                let cfg = yaml_child_map_mut(entry.as_mapping_mut().unwrap(), "config", "subagent.config")?;
                if let Some(oa) = &orig_allowed { cfg.insert(yaml_key("allowedModels"), oa.clone()); }
                else { cfg.remove(yaml_key("allowedModels")); }
            }
            empty = seq.is_empty();
            Ok(())
        })?;
        return Ok((!empty || original.is_some()).then_some(rendered));
    }

    let orig_root = parse_agent_yaml_mapping(original, "Original DeepSeek Harness settings")?;
    let mut empty = false;
    let rendered = render_agent_yaml_mapping_update(Some(current), "Current DeepSeek Harness settings", |root| {
        let orig_llm = yaml_mapping_value(&orig_root, "llm-pi-ai").and_then(YamlValue::as_mapping);
        let orig_provs = orig_llm.and_then(|l| yaml_mapping_value(l, "providers")?.as_mapping());
        if let Some(orig_p) = orig_provs.and_then(|p| yaml_mapping_value(p, DEEPSEEK_HARNESS_PROVIDER_ID)).cloned() {
            let llm = yaml_child_map_mut(root, "llm-pi-ai", "Current DeepSeek Harness llm-pi-ai must be a mapping")?;
            yaml_child_map_mut(llm, "providers", "Current DeepSeek Harness llm-pi-ai.providers must be a mapping")?
                .insert(yaml_key(DEEPSEEK_HARNESS_PROVIDER_ID), orig_p);
        } else if root.get_mut(yaml_key("llm-pi-ai")).and_then(YamlValue::as_mapping_mut).is_some_and(|llm| {
            if llm.get_mut(yaml_key("providers")).and_then(YamlValue::as_mapping_mut).is_some_and(|p| {
                p.remove(yaml_key(DEEPSEEK_HARNESS_PROVIDER_ID));
                p.is_empty() && orig_provs.is_none()
            }) { llm.remove(yaml_key("providers")); }
            llm.is_empty() && orig_llm.is_none()
        }) {
            root.remove(yaml_key("llm-pi-ai"));
        }
        restore_yaml_key(root, Some(&orig_root), "agent-default-model");
        empty = root.is_empty();
        Ok(())
    })?;
    Ok((!empty || original.is_some()).then_some(rendered))
}

fn build_restored_deepseek_harness_credentials(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let orig_root = parse_agent_yaml_mapping(original, "Original DeepSeek Harness credentials")?;
    let orig_cred = yaml_mapping_value(&orig_root, "refs").and_then(YamlValue::as_mapping)
        .and_then(|r| yaml_mapping_value(r, DEEPSEEK_HARNESS_CREDENTIAL)).cloned();
    let orig_had_refs = yaml_mapping_value(&orig_root, "refs").is_some();
    let mut doc_empty = false;
    let rendered = render_agent_yaml_mapping_update(Some(current), "Current DeepSeek Harness credentials", |root| {
        let refs = dsh_creds_refs_mut(root, "Current DeepSeek Harness credentials")?;
        if let Some(val) = orig_cred { refs.insert(yaml_key(DEEPSEEK_HARNESS_CREDENTIAL), val); }
        else { refs.remove(yaml_key(DEEPSEEK_HARNESS_CREDENTIAL)); }
        if refs.is_empty() && !orig_had_refs { root.remove(yaml_key("refs")); }
        doc_empty = dsh_creds_is_empty(root);
        Ok(())
    })?;
    if doc_empty {
        if let Some(orig) = original.filter(|_| orig_root.is_empty()) { return Ok(Some(orig.to_string())); }
        if original.is_none() { return Ok(None); }
    }
    Ok(Some(rendered))
}

pub(crate) fn build_restored_omp_models(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let orig_root = parse_agent_yaml_mapping(original, "Original Oh My Pi models.yml")?;
    let mut empty = false;
    let rendered = render_agent_yaml_mapping_update(Some(current), "Current Oh My Pi models.yml", |root| {
        let orig_p = yaml_mapping_value(&orig_root, "providers").and_then(YamlValue::as_mapping)
            .and_then(|p| yaml_mapping_value(p, OMP_AGENT_PROVIDER_ID)).cloned();
        let providers = yaml_child_map_mut(root, "providers", "Oh My Pi providers must be a YAML mapping")?;
        if let Some(p) = orig_p { providers.insert(yaml_key(OMP_AGENT_PROVIDER_ID), p); }
        else { providers.remove(yaml_key(OMP_AGENT_PROVIDER_ID)); }
        if providers.is_empty() && yaml_mapping_value(&orig_root, "providers").is_none() {
            root.remove(yaml_key("providers"));
        }
        empty = root.is_empty();
        Ok(())
    })?;
    Ok((!empty || original.is_some()).then_some(rendered))
}

fn build_restored_omp_settings(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let orig_root = parse_agent_yaml_mapping(original, "Original Oh My Pi config.yml")?;
    let mut empty = false;
    let rendered = render_agent_yaml_mapping_update(Some(current), "Current Oh My Pi config.yml", |root| {
        restore_yaml_key(root, Some(&orig_root), "modelRoles");
        empty = root.is_empty();
        Ok(())
    })?;
    Ok((!empty || original.is_some()).then_some(rendered))
}

fn agent_config_semantically_equal(client: AgentClient, actual: &str, expected: &str) -> bool {
    match client {
        AgentClient::Codex | AgentClient::KimiCode | AgentClient::GrokBuild => {
            toml::from_str::<toml::Value>(actual).ok() == toml::from_str::<toml::Value>(expected).ok()
        }
        AgentClient::OpenCode | AgentClient::OpenClaw => {
            json5::from_str::<JsonValue>(actual).ok() == json5::from_str::<JsonValue>(expected).ok()
        }
        AgentClient::Hermes | AgentClient::Omp | AgentClient::DeepSeekHarness => {
            serde_norway::from_str::<YamlValue>(actual).ok() == serde_norway::from_str::<YamlValue>(expected).ok()
        }
        _ => serde_json::from_str::<JsonValue>(actual).ok() == serde_json::from_str::<JsonValue>(expected).ok(),
    }
}

pub(crate) fn build_agent_session_restored_bytes(
    client: AgentClient, paths: &[PathBuf], path: &Path, current: Option<&[u8]>, original: Option<&[u8]>,
) -> Result<Option<Vec<u8>>, String> {
    build_agent_session_restored_bytes_with_preference(client, paths, path, current, original, true)
}

pub(crate) fn build_agent_session_restored_bytes_with_preference(
    client: AgentClient, paths: &[PathBuf], path: &Path,
    current: Option<&[u8]>, original: Option<&[u8]>, prefer_exact_original: bool,
) -> Result<Option<Vec<u8>>, String> {
    let Some(current) = current else { return Ok(original.map(ToOwned::to_owned)); };
    if client == AgentClient::Codex && paths.first().is_none_or(|c| c != path) {
        return Ok(original.map(ToOwned::to_owned));
    }
    let current = std::str::from_utf8(current)
        .map_err(|_| format!("Current agent configuration is not UTF-8 text: {}", path_to_string(path)))?;
    let orig_bytes = original;
    let orig = orig_bytes.map(|b| std::str::from_utf8(b)
        .map_err(|_| format!("Original agent configuration is not UTF-8 text: {}", path_to_string(path)))).transpose()?;
    let path_idx = |err: &str| paths.iter().position(|c| c == path).ok_or_else(|| err.to_string());
    let restored = match client {
        AgentClient::ClaudeCode => build_restored_claude_code_config(current, orig)?,
        AgentClient::ClaudeDesktop => build_restored_claude_desktop_config(path_idx("Claude Desktop restoration path mismatch")?, current, orig)?,
        AgentClient::Codex => build_restored_codex_agent_config(Some(current), orig)?,
        AgentClient::OpenCode => build_restored_opencode_config(current, orig)?,
        AgentClient::OpenClaw => build_restored_openclaw_config(current, orig)?,
        AgentClient::Hermes => build_restored_hermes_config(current, orig)?,
        AgentClient::DeepSeekHarness => match path_idx("DeepSeek Harness restoration path mismatch")? {
            0 => build_restored_deepseek_harness_settings(current, orig)?,
            1 => build_restored_deepseek_harness_credentials(current, orig)?,
            _ => return Err("Invalid DeepSeek Harness restoration path index".into()),
        },
        AgentClient::ZCode => build_restored_zcode_provider_config(current, orig)?,
        AgentClient::WorkBuddy => build_restored_workbuddy_config(current, orig)?,
        AgentClient::StepCode => restore_stepcode_config(path, current, orig)?,
        AgentClient::AntigravityCli => restore_antigravity_config(client, path, current, orig)?,
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => restore_copilot_config(client, path, current, orig)?,
        AgentClient::KimiCode => build_restored_kimi_code_config(current, orig)?,
        AgentClient::GrokBuild => build_restored_grok_build_config(current, orig)?,
        AgentClient::Omp => match path_idx("Oh My Pi restoration path mismatch")? {
            0 => build_restored_omp_models(current, orig)?,
            1 => build_restored_omp_settings(current, orig)?,
            _ => return Err("Invalid Oh My Pi restoration path index".into()),
        },
    };
    if prefer_exact_original {
        if let (Some(r), Some(o), Some(ob)) = (restored.as_deref(), orig, orig_bytes) {
            if agent_config_semantically_equal(client, r, o) {
                return Ok(Some(ob.to_vec()));
            }
        }
    }
    Ok(restored.map(String::into_bytes))
}

// ── Codex builders & TOML restoration helpers ──────────────────────────────

#[cfg(test)]
pub(crate) fn build_codex_agent_config(existing: Option<&str>, base_url: &str, api_key: &str, model: &str) -> Result<String, String> {
    build_codex_agent_config_with_oauth(existing, base_url, api_key, model, false)
}

pub(crate) fn build_codex_agent_config_with_oauth(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str, oauth_configuration: bool,
) -> Result<String, String> {
    let mut doc = parse_codex_document(existing, "Codex config.toml")?;
    if let Some(settings) = codex_selected_profile_settings(&doc) {
        for (k, item) in settings.iter() { set_codex_table_item(doc.as_table_mut(), k, item.clone()); }
    }
    if doc.contains_key("forced_login_method") {
        set_codex_table_item(doc.as_table_mut(), "forced_login_method", toml_val(if oauth_configuration { "chatgpt" } else { "api" }));
    }
    doc.remove("profile");
    if doc.contains_key("cli_auth_credentials_store") {
        set_codex_table_item(doc.as_table_mut(), "cli_auth_credentials_store", toml_val("file"));
    }
    for (k, v) in [("model_provider", MANAGED_AGENT_PROVIDER_ID), ("model", model), ("model_catalog_json", CODEX_MODEL_CATALOG_FILE)] {
        set_codex_table_item(doc.as_table_mut(), k, toml_val(v));
    }
    // Older openai threads still read auth.json and need the same CPA endpoint.
    if !oauth_configuration {
        set_codex_table_item(doc.as_table_mut(), "openai_base_url", toml_val(base_url));
    }
    let providers = ensure_toml_child_table(doc.as_table_mut(), "model_providers");
    let provider = ensure_toml_child_table(providers, MANAGED_AGENT_PROVIDER_ID);
    let name = if provider.get("name").and_then(TomlItem::as_str) == Some("OpenAI") { "OpenAI" } else { "EasyCLIProxyAPI" };
    for (k, v) in [("name", name), ("base_url", base_url), ("wire_api", "responses"), ("experimental_bearer_token", api_key)] {
        set_codex_table_item(provider, k, toml_val(v));
    }
    provider.remove("env_key");
    provider.remove("env_key_instructions");
    if oauth_configuration { set_codex_table_item(provider, "requires_openai_auth", toml_val(true)); }
    else { provider.remove("requires_openai_auth"); }
    set_codex_table_item(provider, "supports_standalone_web_search", toml_val(true));
    validate_toml_doc(&doc, "Codex")
}

pub(crate) fn build_codex_api_auth(api_key: &str) -> Result<String, String> {
    let mut root = JsonMap::new();
    root.insert("auth_mode".into(), json!("apikey"));
    root.insert("OPENAI_API_KEY".into(), json!(api_key));
    render_agent_json(root, "Codex auth.json")
}

pub(crate) fn build_codex_auth_update(home: &Path, api_key: &str, oauth_configuration: bool) -> Result<AgentFileUpdate, String> {
    let path = codex_configuration_directory(home).join("auth.json");
    let after = if oauth_configuration {
        available_codex_oauth_auth(home)?
    } else {
        let mut root = parse_agent_json_object(read_optional_text(&path)?.as_deref(), "Codex auth.json")?;
        for k in ["tokens", "last_refresh"] { root.remove(k); }
        root.insert("auth_mode".into(), json!("apikey"));
        root.insert("OPENAI_API_KEY".into(), json!(api_key));
        render_agent_json(root, "Codex auth.json")?
    };
    Ok(AgentFileUpdate { path, after })
}

pub(crate) fn restore_codex_table_item(current: &mut TomlTable, original: Option<&TomlTable>, key: &str) {
    if let Some(item) = original.and_then(|t| t.get(key)).cloned() {
        let existed = current.contains_key(key);
        let orig_decor = original.and_then(|t| t.key(key)).map(|k| k.leaf_decor().clone());
        set_codex_table_item(current, key, item);
        if !existed {
            if let (Some(mut ck), Some(decor)) = (current.key_mut(key), orig_decor) {
                *ck.leaf_decor_mut() = decor;
            }
        }
    } else {
        current.remove(key);
    }
}

pub(crate) fn codex_provider_table(doc: &TomlDoc) -> Option<&TomlTable> {
    doc.as_table().get("model_providers")?.as_table()?.get(MANAGED_AGENT_PROVIDER_ID)?.as_table()
}

pub(crate) fn ensure_codex_provider_table(doc: &mut TomlDoc) -> Result<&mut TomlTable, String> {
    let root = doc.as_table_mut();
    if !root.contains_key("model_providers") { root.insert("model_providers", TomlItem::Table(TomlTable::new())); }
    let providers = root.get_mut("model_providers").and_then(TomlItem::as_table_mut)
        .ok_or("Codex model_providers must be a TOML table")?;
    if !providers.contains_key(MANAGED_AGENT_PROVIDER_ID) {
        providers.insert(MANAGED_AGENT_PROVIDER_ID, TomlItem::Table(TomlTable::new()));
    }
    providers.get_mut(MANAGED_AGENT_PROVIDER_ID).and_then(TomlItem::as_table_mut)
        .ok_or_else(|| "Codex cpa-gui provider must be a TOML table".into())
}

fn merge_missing_codex_table_items(current: &mut TomlTable, original: &TomlTable) {
    for (k, orig_item) in original.iter() {
        if !current.contains_key(k) {
            current.insert(k, orig_item.clone());
        } else if let (Some(ct), Some(ot)) = (current.get_mut(k).and_then(TomlItem::as_table_mut), orig_item.as_table()) {
            merge_missing_codex_table_items(ct, ot);
        }
    }
}

pub(crate) fn codex_selected_profile_settings(doc: &TomlDoc) -> Option<TomlDoc> {
    let profile = doc.get("profiles")?.as_table()?.get(doc.get("profile")?.as_str()?)?.as_table()?;
    let mut settings = TomlDoc::new();
    for (k, item) in profile.iter() {
        let mut item = item.clone();
        if let (Some(sel), Some(root)) = (item.as_table_mut(), doc.get(k).and_then(TomlItem::as_table)) {
            merge_missing_codex_table_items(sel, root);
        }
        settings.as_table_mut().insert(k, item);
    }
    Some(settings)
}

pub(crate) fn build_restored_codex_agent_config(current: Option<&str>, original: Option<&str>) -> Result<Option<String>, String> {
    build_restored_codex_agent_config_with_policy(current, original, true)
}

pub(crate) fn build_restored_codex_agent_config_with_policy(
    current: Option<&str>, original: Option<&str>, retain_dormant_provider: bool,
) -> Result<Option<String>, String> {
    let mut doc = parse_codex_document(current, "Current Codex config.toml")?;
    let orig = original.map(|c| parse_codex_document(Some(c), "Original Codex config.toml")).transpose()?;
    if let Some(o) = orig.as_ref() {
        if let Some(settings) = codex_selected_profile_settings(o) {
            let selected: toml::Value = toml::from_str(&settings.to_string()).map_err(|e| format!("Invalid Codex profile settings: {e}"))?;
            let cur_val: toml::Value = toml::from_str(&doc.to_string()).map_err(|e| format!("Invalid current Codex configuration: {e}"))?;
            for (k, _) in settings.iter() {
                if !CODEX_MANAGED_ROOT_KEYS.contains(&k) && cur_val.get(k) == selected.get(k) {
                    restore_codex_table_item(doc.as_table_mut(), Some(o.as_table()), k);
                }
            }
        }
        merge_missing_codex_table_items(doc.as_table_mut(), o.as_table());
    }
    for k in CODEX_MANAGED_ROOT_KEYS {
        restore_codex_table_item(doc.as_table_mut(), orig.as_ref().map(TomlDoc::as_table), k);
    }
    let orig_prov = orig.as_ref().and_then(codex_provider_table);
    let needs_provider = orig_prov.is_some_and(|p| CODEX_MANAGED_PROVIDER_KEYS.iter().any(|k| p.contains_key(k)));
    if needs_provider {
        let provider = ensure_codex_provider_table(&mut doc)?;
        for k in CODEX_MANAGED_PROVIDER_KEYS { restore_codex_table_item(provider, orig_prov, k); }
    } else if !retain_dormant_provider {
        if let Some(ps) = doc.as_table_mut().get_mut("model_providers").and_then(TomlItem::as_table_mut) {
            if let Some(p) = ps.get_mut(MANAGED_AGENT_PROVIDER_ID).and_then(TomlItem::as_table_mut) {
                for k in CODEX_MANAGED_PROVIDER_KEYS { p.remove(k); }
                if p.is_empty() { ps.remove(MANAGED_AGENT_PROVIDER_ID); }
            }
        }
    }
    if doc.as_table().get("model_providers").and_then(TomlItem::as_table).is_some_and(TomlTable::is_empty) {
        doc.as_table_mut().remove("model_providers");
    }
    let rendered = validate_toml_doc(&doc, "restored Codex")?;
    Ok((!(original.is_none() && rendered.trim().is_empty())).then_some(rendered))
}

pub(crate) fn validate_codex_catalog(catalog: &str, model: &str) -> Result<(), String> {
    let root: JsonValue = serde_json::from_str(catalog).map_err(|e| format!("Invalid Codex model catalog format: {e}"))?;
    let models = root.get("models").and_then(JsonValue::as_array).filter(|m| !m.is_empty())
        .ok_or("Codex model catalog must contain a non-empty models array")?;
    if !models.iter().any(|e| e.get("slug").and_then(JsonValue::as_str).is_some_and(|s| s.eq_ignore_ascii_case(model))) {
        return Err(format!("Default model {model} is not in the generated Codex model catalog"));
    }
    Ok(())
}

// ── OpenCode, ZCode, OMP, KimiCode, GrokBuild, OpenClaw, Hermes builders ──

pub(crate) fn opencode_model_entry(model: &AgentModelOption, existing: Option<&JsonValue>) -> JsonValue {
    let mut entry = existing.and_then(JsonValue::as_object).cloned().unwrap_or_default();
    entry.insert("name".into(), json!(model.alias.as_deref().unwrap_or(&model.name)));
    let lower = model.name.to_ascii_lowercase();
    let supports_image = model.input_modalities.as_ref()
        .map(|m| m.iter().any(|v| v.eq_ignore_ascii_case("image")))
        .unwrap_or_else(|| [
            "claude", "gemini", "gpt-4o", "gpt-4.1", "gpt-5", "o3", "o4", "qwen-vl", "qwen2.5-vl",
            "qwen3-vl", "glm-4v", "glm-4.5v", "pixtral", "llama-4", "kimi-vl", "doubao-vision",
            "step-1v", "internvl", "phi-4-multimodal",
        ].iter().any(|k| lower.contains(k)));
    let image_output = ["-image", "dall-e", "gpt-image", "seedream", "flux"].iter().any(|k| lower.contains(k))
        || lower.starts_with("imagen");
    if image_output || supports_image {
        entry.insert("attachment".into(), json!(true));
        entry.insert("modalities".into(), json!({
            "input": ["text", "image", "pdf"],
            "output": if image_output { vec!["text", "image"] } else { vec!["text"] },
        }));
    } else {
        entry.remove("attachment");
        entry.insert("modalities".into(), json!({ "input": ["text"], "output": ["text"] }));
    }
    let ctx_limit = model.context_window.filter(|&v| v > 0).unwrap_or(OPENCODE_FALLBACK_CONTEXT_WINDOW);
    let limit = ensure_json_object_entry(&mut entry, "limit");
    let eff_ctx = limit.get("context").and_then(JsonValue::as_u64).filter(|&v| v > 0).unwrap_or_else(|| {
        limit.insert("context".into(), json!(ctx_limit));
        ctx_limit
    });
    if !limit.get("output").and_then(JsonValue::as_u64).is_some_and(|v| v > 0) {
        limit.insert("output".into(), json!(OPENCODE_FALLBACK_OUTPUT_TOKENS.min(eff_ctx)));
    }
    let mut entry = JsonValue::Object(entry);
    update_opencode_reasoning_fields(&mut entry, &model.reasoning_levels);
    entry
}

pub(crate) fn build_opencode_agent_config(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str, available_models: &[AgentModelOption],
) -> Result<String, String> {
    let mut root = parse_agent_json5_object(existing, "OpenCode opencode.json")?;
    root.entry("$schema").or_insert_with(|| json!("https://opencode.ai/config.json"));
    let providers = ensure_json_object_entry(&mut root, "provider");
    let managed = ensure_json_object_entry(providers, MANAGED_AGENT_PROVIDER_ID);
    let existing_models = managed.get("models").and_then(JsonValue::as_object).cloned();
    let models: JsonMap<_, _> = ordered_agent_models(available_models, model).into_iter().map(|m| {
        let prev = existing_models.as_ref().and_then(|em| em.get(&m.name));
        let entry = opencode_model_entry(&m, prev);
        (m.name, entry)
    }).collect();
    managed.insert("npm".into(), json!("@ai-sdk/openai-compatible"));
    managed.insert("name".into(), json!("EasyCLIProxyAPI"));
    let opts = ensure_json_object_entry(managed, "options");
    opts.insert("baseURL".into(), json!(base_url));
    opts.insert("apiKey".into(), json!(api_key));
    managed.insert("models".into(), JsonValue::Object(models));
    root.insert("model".into(), json!(managed_model_alias(model)));
    Ok(prepend_json5_comments(render_agent_json(root, "OpenCode configuration")?, existing))
}

pub(crate) fn build_zcode_agent_config(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str, available_models: &[AgentModelOption],
) -> Result<String, String> {
    let mut root = parse_agent_json_object(existing, "ZCode provider_config.json")?;
    if root.get("schemaVersion").is_some_and(|v| v != 1) {
        return Err("Unsupported ZCode provider configuration schemaVersion".into());
    }
    root.insert("schemaVersion".into(), json!(1));
    let config = ensure_json_object_entry(&mut root, "config");
    let rules = ensure_json_object_entry(config, "providerConfigRules")
        .entry("providerRules").or_insert_with(|| json!([]))
        .as_array_mut().ok_or("ZCode providerRules must be an array")?;
    let managed_idx = rules.iter().position(|r| r.get("providerId").and_then(JsonValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID));
    let mut managed = managed_idx.and_then(|i| rules.get(i)).cloned().unwrap_or_else(|| json!({}));
    let managed_obj = managed.as_object_mut().ok_or("ZCode managed provider must be an object")?;
    for (k, v) in [("providerId", json!(MANAGED_AGENT_PROVIDER_ID)), ("providerName", json!("EasyCLIProxyAPI")), ("enabled", json!(true))] {
        managed_obj.insert(k.to_string(), v);
    }
    let p_cfg = ensure_json_object_entry(managed_obj, "config");
    p_cfg.insert("group".into(), json!("standard-personal"));
    let access = ensure_json_object_entry(p_cfg, "access");
    access.insert("type".into(), json!("api-key"));
    access.insert("apiKey".into(), json!(api_key));
    let api = ensure_json_object_entry(p_cfg, "api");
    api.insert("type".into(), json!("anthropic-messages"));
    api.insert("baseUrl".into(), json!(base_url));

    let selection_model = if available_models.is_empty() {
        model.to_string()
    } else if let Some(m) = available_models.iter().find(|o| o.name.eq_ignore_ascii_case(model)) {
        m.name.clone()
    } else {
        available_models[0].name.clone()
    };
    let ordered = ordered_agent_models(available_models, &selection_model);
    let model_names: Vec<String> = ordered.iter().map(|o| o.name.clone()).collect();
    if !model_names.is_empty() {
        let avail: HashSet<&str> = model_names.iter().map(String::as_str).collect();
        for list_key in ["personalModelIds", "modelOrder"] {
            let mut list = match p_cfg.get(list_key).and_then(JsonValue::as_array) {
                Some(entries) => {
                    let mut seen = HashSet::new();
                    entries.iter().filter_map(JsonValue::as_str)
                        .filter(|n| avail.contains(*n) && seen.insert(*n))
                        .map(String::from).collect()
                }
                None => model_names.clone(),
            };
            if !selection_model.is_empty() && !list.iter().any(|n| n == &selection_model) {
                list.push(selection_model.clone());
            }
            p_cfg.insert(list_key.to_string(), json!(list));
        }
    }
    rules.retain(|r| r.get("providerId").and_then(JsonValue::as_str) != Some(MANAGED_AGENT_PROVIDER_ID));
    rules.insert(managed_idx.unwrap_or(rules.len()).min(rules.len()), managed);

    let model_rules = ensure_json_object_entry(config, "modelConfigRules");
    let extract_managed = |arr: &[JsonValue]| -> (HashMap<String, JsonValue>, usize) {
        let idx = arr.iter().position(|r| r.get("providerId").and_then(JsonValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)).unwrap_or(arr.len());
        let map = arr.iter().filter_map(|r| {
            (r.get("providerId").and_then(JsonValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID))
                .then(|| Some((r.get("modelId")?.as_str()?.to_string(), r.clone()))).flatten()
        }).collect();
        (map, idx)
    };
    let (existing_manual, first_manual_idx) = extract_managed(
        model_rules.entry("manualProviderModelRules").or_insert_with(|| json!([])).as_array()
            .ok_or("ZCode manualProviderModelRules must be an array")?,
    );
    let (existing_rules, first_managed_idx) = extract_managed(
        model_rules.entry("providerModelRules").or_insert_with(|| json!([])).as_array()
            .ok_or("ZCode providerModelRules must be an array")?,
    );

    let catalog = ecpa_model_catalog::load_model_capabilities_snapshot();
    let (mut normal_updates, mut manual_updates) = (Vec::new(), Vec::new());
    for option in ordered {
        let manual = existing_manual.get(&option.name);
        let mut rule = manual.or_else(|| existing_rules.get(&option.name)).cloned().unwrap_or_else(|| json!({}));
        let entry = rule.as_object_mut().ok_or("ZCode model rule must be an object")?;
        entry.insert("providerId".into(), json!(MANAGED_AGENT_PROVIDER_ID));
        entry.insert("modelId".into(), json!(option.name));
        let (inferred_cw, inferred_mot, _, _, _) = zcode::infer_zcode_model_knowledge_with_catalog(&option.name, &catalog);
        let cfg_obj = ensure_json_object_entry(entry, "config");
        {
            let props = ensure_json_object_entry(cfg_obj, "properties");
            ensure_json_object_entry(props, "inputFormat").entry("supportsImage").or_insert(json!(true));
            props.remove("maxOutputTokens");
            let eff_cw = match option.context_window {
                Some(500_000) | None => manual.and_then(|r| r.pointer("/config/properties/contextWindow")?.as_u64()).filter(|&v| v > 0)
                    .or(inferred_cw).or(option.context_window),
                Some(cw) => Some(cw),
            };
            if let Some(cw) = eff_cw.filter(|&v| v > 0) { props.insert("contextWindow".into(), json!(cw)); }
            else if manual.is_some() { props.insert("contextWindow".into(), json!(zcode::ZCODE_MANUAL_CONTEXT_WINDOW_FALLBACK)); }
            else { props.remove("contextWindow"); }
        }
        let specs = ensure_json_object_entry(cfg_obj, "optionSpecs");
        if let Some(mot) = inferred_mot.filter(|&v| v > 0) {
            specs.entry("maxOutputTokens").or_insert_with(|| json!({ "max": mot }));
        }
        if !specs.get("maxOutputTokens").and_then(|v| v.get("max")?.as_u64()).is_some_and(|v| v > 0) {
            specs.remove("maxOutputTokens");
        }
        if let Some(mot) = specs.get_mut("maxOutputTokens").and_then(JsonValue::as_object_mut) { mot.remove("map"); }
        if manual.is_some() && !specs.contains_key("maxOutputTokens") {
            specs.insert("maxOutputTokens".into(), json!({ "max": zcode::ZCODE_MANUAL_MAX_OUTPUT_TOKENS_FALLBACK }));
        }
        let mut reasoning = zcode::sanitize_reasoning_levels(&option.reasoning_levels);
        if reasoning.is_empty() && manual.is_some() {
            reasoning = zcode::ZCODE_MANUAL_REASONING_LEVELS_FALLBACK.iter().map(|l| (*l).to_string()).collect();
        }
        let generated = manual.is_none() && specs.get("reasoningLevel").and_then(|s| s.get("map")?.as_str()).is_some_and(|m| {
            m == ZCODE_CPA_REASONING_MAP || m == "reasoningLevel == \"none\" ? {\"thinking\": {\"type\": \"disabled\"}} : {\"thinking\": {\"type\": \"adaptive\"}, \"output_config\": {\"effort\": reasoningLevel}}"
        });
        if !reasoning.is_empty() {
            let invalid_manual = manual.is_some() && !specs.get("reasoningLevel")
                .and_then(|r| r.get("values")?.as_array())
                .is_some_and(|v| v.iter().any(|s| s.as_str().is_some_and(|s| !s.trim().is_empty())));
            if generated || invalid_manual || !specs.contains_key("reasoningLevel") {
                specs.insert("reasoningLevel".into(), json!({ "values": reasoning, "map": ZCODE_CPA_REASONING_MAP }));
            }
        } else if generated {
            specs.remove("reasoningLevel");
        }
        if specs.is_empty() { cfg_obj.remove("optionSpecs"); }
        if manual.is_some() { manual_updates.push(rule); } else { normal_updates.push(rule); }
    }
    for (key, first_idx, updates) in [
        ("providerModelRules", first_managed_idx, normal_updates),
        ("manualProviderModelRules", first_manual_idx, manual_updates),
    ] {
        let arr = model_rules.get_mut(key).and_then(JsonValue::as_array_mut).unwrap();
        arr.retain(|r| r.get("providerId").and_then(JsonValue::as_str) != Some(MANAGED_AGENT_PROVIDER_ID));
        for (offset, rule) in updates.into_iter().enumerate() {
            arr.insert((first_idx + offset).min(arr.len()), rule);
        }
    }
    if let Some(po) = config.get_mut("providerOrder") {
        let po = po.as_array_mut().ok_or("ZCode providerOrder must be an array")?;
        if !po.iter().any(|v| v.as_str() == Some(MANAGED_AGENT_PROVIDER_ID)) { po.push(json!(MANAGED_AGENT_PROVIDER_ID)); }
    }
    let mut selection = json!({ "providerId": MANAGED_AGENT_PROVIDER_ID, "modelId": &selection_model });
    if let Some(prev) = config.get("defaultModelSelection") {
        if prev.get("providerId").and_then(JsonValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)
            && prev.get("modelId").and_then(JsonValue::as_str) == Some(selection_model.as_str())
        {
            if let Some(opts) = prev.get("options") { selection["options"] = opts.clone(); }
        }
    }
    config.insert("defaultModelSelection".into(), selection);
    render_agent_json(root, "ZCode provider configuration")
}

pub(crate) fn build_omp_models_config(existing: Option<&str>, base_url: &str, api_key: &str) -> Result<String, String> {
    render_agent_yaml_mapping_update(existing, "Oh My Pi models.yml", |root| {
        let providers = yaml_child_map_mut(root, "providers", "Oh My Pi providers must be a YAML mapping")?;
        let mut discovery = YamlMap::new();
        discovery.insert(yaml_key("type"), yaml_str("openai-models-list"));
        let mut provider = YamlMap::new();
        for (k, v) in [("baseUrl", base_url), ("apiKey", api_key), ("api", OMP_AGENT_API)] {
            provider.insert(yaml_key(k), yaml_str(v));
        }
        provider.insert(yaml_key("discovery"), YamlValue::Mapping(discovery));
        providers.insert(yaml_key(OMP_AGENT_PROVIDER_ID), YamlValue::Mapping(provider));
        Ok(())
    })
}

pub(crate) fn build_omp_settings_config(existing: Option<&str>, model: &str) -> Result<String, String> {
    render_agent_yaml_mapping_update(existing, "Oh My Pi config.yml", |root| {
        yaml_child_map_mut(root, "modelRoles", "Oh My Pi modelRoles must be a YAML mapping")?
            .insert(yaml_key("default"), yaml_str(&format!("{OMP_AGENT_PROVIDER_ID}/{model}")));
        Ok(())
    })
}

fn build_toml_client_models(
    existing: Option<&str>, spec: &TomlClientSpec, model: &str, available_models: &[AgentModelOption],
    setup: impl FnOnce(&mut TomlDoc),
    build_entry: impl Fn(&AgentModelOption, i64) -> TomlTable,
) -> Result<String, String> {
    let mut doc = parse_codex_document(existing, &format!("{} config.toml", spec.label))?;
    let default_tbl = match spec.default_section {
        Some(sec) => ensure_toml_child_table(doc.as_table_mut(), sec),
        None => doc.as_table_mut(),
    };
    set_codex_table_item(default_tbl, spec.default_key, toml_val(managed_model_alias(model)));
    setup(&mut doc);
    let models = ensure_toml_child_table(doc.as_table_mut(), spec.model_section);
    remove_prefixed_toml_keys(models, &format!("{MANAGED_AGENT_PROVIDER_ID}/"));
    for opt in ordered_agent_models(available_models, model) {
        let ctx = opt.context_window.unwrap_or(200_000).min(i64::MAX as u64) as i64;
        models.insert(&managed_model_alias(&opt.name), TomlItem::Table(build_entry(&opt, ctx)));
    }
    validate_toml_doc(&doc, spec.label)
}

pub(crate) fn build_kimi_code_agent_config(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str, available_models: &[AgentModelOption],
) -> Result<String, String> {
    build_toml_client_models(existing, &KIMI_CODE_SPEC, model, available_models, |doc| {
        let ps = ensure_toml_child_table(doc.as_table_mut(), "providers");
        let p = ensure_toml_child_table(ps, MANAGED_AGENT_PROVIDER_ID);
        for (k, v) in [("type", "openai"), ("base_url", base_url), ("api_key", api_key)] {
            set_codex_table_item(p, k, toml_val(v));
        }
    }, |opt, ctx| {
        let mut e = TomlTable::new();
        e.insert("provider", toml_val(MANAGED_AGENT_PROVIDER_ID));
        e.insert("model", toml_val(opt.name.as_str()));
        e.insert("display_name", toml_val(opt.alias.as_deref().unwrap_or(&opt.name)));
        e.insert("max_context_size", toml_val(ctx));
        let mut caps = TomlArray::new();
        caps.push("tool_use");
        e.insert("capabilities", toml_val(caps));
        e
    })
}

pub(crate) fn build_grok_build_agent_config(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str, available_models: &[AgentModelOption],
) -> Result<String, String> {
    build_toml_client_models(existing, &GROK_BUILD_SPEC, model, available_models, |_| {}, |opt, ctx| {
        let mut e = TomlTable::new();
        e.insert("model", toml_val(opt.name.as_str()));
        e.insert("base_url", toml_val(base_url));
        e.insert("name", toml_val(opt.alias.as_deref().unwrap_or(&opt.name)));
        e.insert("api_key", toml_val(api_key));
        e.insert("api_backend", toml_val("chat_completions"));
        e.insert("context_window", toml_val(ctx));
        e
    })
}

pub(crate) fn build_openclaw_agent_config(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str, available_models: &[AgentModelOption],
) -> Result<String, String> {
    let mut root = parse_agent_json5_object(existing, "OpenClaw openclaw.json")?;
    let ordered = ordered_agent_models(available_models, model);
    let models = ensure_json_object_entry(&mut root, "models");
    models.entry("mode").or_insert_with(|| json!("merge"));
    let providers = ensure_json_object_entry(models, "providers");
    let managed = ensure_json_object_entry(providers, MANAGED_AGENT_PROVIDER_ID);
    let existing_by_id: HashMap<String, JsonMap<String, JsonValue>> = managed.get("models")
        .and_then(JsonValue::as_array).into_iter().flatten()
        .filter_map(|e| Some((e.get("id")?.as_str()?.to_string(), e.as_object()?.clone()))).collect();
    managed.insert("baseUrl".into(), json!(base_url));
    managed.insert("apiKey".into(), json!(api_key));
    managed.insert("api".into(), json!("openai-completions"));
    managed.insert("models".into(), JsonValue::Array(ordered.iter().map(|m| {
        let mut e = existing_by_id.get(&m.name).cloned().unwrap_or_default();
        e.insert("id".into(), json!(m.name));
        e.insert("name".into(), json!(m.alias.as_deref().unwrap_or(&m.name)));
        if let Some(cw) = m.context_window { e.insert("contextWindow".into(), json!(cw)); }
        if let Some(inp) = m.input_modalities.as_ref() { e.insert("input".into(), json!(inp)); }
        if let Some(max) = m.harness_metadata.as_ref().and_then(|md| md.get("maxTokens")) {
            e.entry("maxTokens").or_insert_with(|| max.clone());
        }
        JsonValue::Object(e)
    }).collect()));

    let agents = ensure_json_object_entry(&mut root, "agents");
    let defaults = ensure_json_object_entry(agents, "defaults");
    ensure_json_object_entry(defaults, "model").insert("primary".into(), json!(managed_model_alias(model)));
    let catalog = ensure_json_object_entry(defaults, "models");
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let prev_catalog = catalog.clone();
    catalog.retain(|n, _| !n.starts_with(&prefix));
    for m in &ordered {
        let name = managed_model_alias(&m.name);
        let mut e = prev_catalog.get(&name).and_then(JsonValue::as_object).cloned().unwrap_or_default();
        if let Some(alias) = m.alias.as_deref() { e.insert("alias".into(), json!(alias)); } else { e.remove("alias"); }
        catalog.insert(name, JsonValue::Object(e));
    }
    Ok(prepend_json5_comments(render_agent_json(root, "OpenClaw configuration")?, existing))
}

fn extract_json5_comments(content: &str) -> Vec<String> {
    let bytes = content.as_bytes();
    let (mut comments, mut i, mut quote, mut escaped) = (Vec::new(), 0, None, false);
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if escaped { escaped = false; } else if b == b'\\' { escaped = true; } else if b == q { quote = None; }
            i += 1;
            continue;
        }
        if matches!(b, b'\'' | b'"') { quote = Some(b); i += 1; continue; }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            i += 2;
            while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') { i += 1; }
            comments.push(content[start..i].to_string());
        } else if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') { i += 1; }
            i = (i + 2).min(bytes.len());
            comments.push(content[start..i].to_string());
        } else {
            i += 1;
        }
    }
    comments
}

pub(crate) fn build_hermes_agent_config(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str, available_models: &[AgentModelOption],
) -> Result<String, String> {
    let original = match existing.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => serde_norway::from_str::<YamlValue>(v).map_err(|e| format!("Invalid Hermes config.yaml format: {e}"))?,
        None => YamlValue::Mapping(YamlMap::new()),
    };
    let mut root = original.clone();
    let mapping = root.as_mapping_mut().ok_or("Hermes config.yaml root must be a mapping")?;
    let dict_provider = mapping.get("providers").and_then(YamlValue::as_mapping).and_then(|ps| {
        ps.iter().find(|(k, p)| k.as_str() == Some(MANAGED_AGENT_PROVIDER_ID)
            || p.get("name").and_then(YamlValue::as_str) == Some(MANAGED_AGENT_PROVIDER_ID))
            .and_then(|(_, p)| p.as_mapping().cloned())
    });
    let providers = ensure_yaml_sequence_entry(mapping, "custom_providers");
    let mut managed_opt = None;
    let mut retained = Vec::with_capacity(providers.len());
    for p in std::mem::take(providers) {
        match p.get("name").and_then(YamlValue::as_str) {
            Some(MANAGED_AGENT_PROVIDER_ID) if managed_opt.is_none() => managed_opt = p.as_mapping().cloned(),
            Some(MANAGED_AGENT_PROVIDER_ID) | None => {}
            Some(_) => retained.push(p),
        }
    }
    let mut managed = managed_opt.or(dict_provider).unwrap_or_default();
    for (legacy, cur) in [
        ("baseUrl", "base_url"), ("apiKey", "api_key"), ("apiMode", "api_mode"),
        ("maxTokens", "max_tokens"), ("contextLength", "context_length"),
    ] {
        if managed.contains_key(yaml_key(cur)) { managed.remove(yaml_key(legacy)); }
        else if let Some(v) = managed.remove(yaml_key(legacy)) { managed.insert(yaml_key(cur), v); }
    }
    let prev_models = managed.get("models").and_then(YamlValue::as_mapping).cloned();
    let mut prov_models = YamlMap::new();
    for m in ordered_agent_models(available_models, model) {
        let mk = YamlValue::String(m.name);
        let mut meta = prev_models.as_ref().and_then(|pm| pm.get(&mk)?.as_mapping()).cloned().unwrap_or_default();
        if let Some(cw) = m.context_window {
            meta.insert(yaml_key("context_length"), serde_norway::to_value(cw)
                .map_err(|e| format!("Failed to generate Hermes model metadata: {e}"))?);
        }
        prov_models.insert(mk, YamlValue::Mapping(meta));
    }
    for (k, v) in [
        ("name", MANAGED_AGENT_PROVIDER_ID), ("base_url", base_url),
        ("api_key", api_key), ("api_mode", "chat_completions"), ("model", model),
    ] {
        managed.insert(yaml_key(k), yaml_str(v));
    }
    managed.insert(yaml_key("models"), YamlValue::Mapping(prov_models));
    retained.push(YamlValue::Mapping(managed));
    *providers = retained;

    let model_cfg = ensure_yaml_mapping_entry(mapping, "model");
    model_cfg.insert(yaml_key("default"), yaml_str(model));
    model_cfg.insert(yaml_key("provider"), yaml_str(MANAGED_AGENT_PROVIDER_ID));

    let rendered = if let Some(ex) = existing.filter(|v| !v.trim().is_empty()) {
        render_yaml_value_changes(ex, &original, &root)
            .or_else(|_| serde_norway::to_string(&root).map_err(|_| "Failed to generate Hermes configuration".to_string()))?
    } else {
        serde_norway::to_string(&root).map_err(|e| format!("Failed to generate Hermes configuration: {e}"))?
    };
    serde_norway::from_str::<YamlValue>(&rendered).map_err(|e| format!("Failed to validate Hermes configuration: {e}"))?;
    Ok(rendered)
}
