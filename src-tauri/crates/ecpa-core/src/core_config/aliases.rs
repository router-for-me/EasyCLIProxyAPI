use super::*;
mod compact_tier;
pub(super) use compact_tier::{detach_codex_compact_tier, sync_codex_compact_tier};
use serde_norway::{Mapping as YamlMap, Value as Yaml};
use std::collections::BTreeSet;

const PARSE_YAML_ERR: &str = "Failed to parse kernel YAML configuration";
const ROOT_MAP_ERR: &str = "Kernel configuration root must be a YAML mapping";

pub(super) fn parse_yaml_doc(content: &str) -> Result<Yaml, String> {
    serde_norway::from_str(content).map_err(|e| format!("{PARSE_YAML_ERR}: {e}"))
}
pub(super) fn yaml_root(doc: &Yaml) -> Result<&YamlMap, String> { doc.as_mapping().ok_or_else(|| ROOT_MAP_ERR.to_string()) }
pub(super) fn yaml_root_mut(doc: &mut Yaml) -> Result<&mut YamlMap, String> { doc.as_mapping_mut().ok_or_else(|| ROOT_MAP_ERR.to_string()) }
pub(super) fn parse_yaml_root(content: &str) -> Result<YamlMap, String> { yaml_root(&parse_yaml_doc(content)?).cloned() }
pub(super) fn yaml_trimmed(value: &Yaml) -> Option<&str> { value.as_str().map(str::trim).filter(|s| !s.is_empty()) }
pub(super) fn yaml_str<'a>(map: &'a YamlMap, key: &str) -> Option<&'a str> { map.get(key).and_then(yaml_trimmed) }
pub(super) fn set_str(map: &mut YamlMap, key: &str, value: impl Into<String>) { map.insert(yaml_key(key), Yaml::String(value.into())); }

pub(super) fn edit_yaml_doc(content: &str, edit: impl FnOnce(&mut YamlMap) -> Result<bool, String>) -> Result<String, String> {
    let mut updated = parse_yaml_doc(content)?;
    if !edit(yaml_root_mut(&mut updated)?)? { return Ok(content.to_string()); }
    render_updated_core_yaml(content, updated)
}
pub(super) fn ensure_map_mut<'a>(map: &'a mut YamlMap, key: &str, err: &str) -> Result<&'a mut YamlMap, String> {
    map.entry(yaml_key(key)).or_insert_with(|| Yaml::Mapping(YamlMap::new())).as_mapping_mut().ok_or_else(|| err.to_string())
}
pub(super) fn ensure_seq_mut<'a>(map: &'a mut YamlMap, key: &str, err: &str) -> Result<&'a mut Vec<Yaml>, String> {
    map.entry(yaml_key(key)).or_insert_with(|| Yaml::Sequence(Vec::new())).as_sequence_mut().ok_or_else(|| err.to_string())
}
pub(super) fn provider_models<'a>(root: &'a YamlMap, section: &str, idx: usize) -> Option<&'a Vec<Yaml>> {
    root.get(section)?.as_sequence()?.get(idx)?.as_mapping()?.get("models")?.as_sequence()
}
pub(super) fn provider_models_mut<'a>(root: &'a mut YamlMap, section: &str, idx: usize) -> Option<&'a mut Vec<Yaml>> {
    root.get_mut(section)?.as_sequence_mut()?.get_mut(idx)?.as_mapping_mut()?.get_mut("models")?.as_sequence_mut()
}
pub(super) fn oauth_channel_models_mut<'a>(root: &'a mut YamlMap, channel: &str) -> Option<&'a mut Vec<Yaml>> {
    root.get_mut("oauth-model-alias")?.as_mapping_mut()?.get_mut(channel)?.as_sequence_mut()
}
pub(super) fn ensure_oauth_channel_models_mut<'a>(root: &'a mut YamlMap, channel: &str) -> Result<&'a mut Vec<Yaml>, String> {
    let aliases = ensure_map_mut(root, "oauth-model-alias", "oauth-model-alias must be a YAML mapping")?;
    ensure_seq_mut(aliases, channel, &format!("oauth-model-alias.{channel} must be an array"))
}
pub(super) fn for_each_provider_models(
    root: &YamlMap,
    section: &str,
    mut on_model: impl FnMut(usize, &YamlMap, usize, &Yaml),
) -> Result<(), String> {
    let Some(providers) = root.get(section) else { return Ok(()); };
    for (pi, p) in providers.as_sequence().ok_or_else(|| format!("{section} must be an array"))?.iter().enumerate() {
        let Some(p) = p.as_mapping() else { continue };
        let Some(models) = p.get("models") else { continue };
        for (mi, m) in models.as_sequence().ok_or_else(|| format!("{section}.models must be an array"))?.iter().enumerate() {
            on_model(pi, p, mi, m);
        }
    }
    Ok(())
}
pub(super) fn retain_provider_models(root: &mut YamlMap, section: &str, mut keep: impl FnMut(&Yaml) -> bool) -> Result<bool, String> {
    let Some(providers) = root.get_mut(section) else { return Ok(false); };
    let mut changed = false;
    for p in providers.as_sequence_mut().ok_or_else(|| format!("{section} must be an array"))? {
        let Some(models) = p.as_mapping_mut().and_then(|p| p.get_mut("models")) else { continue };
        let models = models.as_sequence_mut().ok_or_else(|| format!("{section}.models must be an array"))?;
        let before = models.len();
        models.retain(|m| keep(m));
        changed |= models.len() != before;
    }
    Ok(changed)
}
pub(super) fn iter_section_models<'a>(root: &'a YamlMap, section: &str) -> impl Iterator<Item = &'a Yaml> {
    root.get(section).and_then(Yaml::as_sequence).into_iter().flatten()
        .filter_map(Yaml::as_mapping).filter_map(|p| p.get("models").and_then(Yaml::as_sequence)).flatten()
}
pub(super) fn iter_oauth_channels<'a>(root: &'a YamlMap) -> impl Iterator<Item = (&'a str, &'a [Yaml])> {
    root.get("oauth-model-alias").and_then(Yaml::as_mapping).into_iter().flatten()
        .filter_map(|(ch, list)| Some((ch.as_str()?, list.as_sequence()?.as_slice())))
}
pub(super) fn rewrite_payload_sections(
    root: &mut YamlMap,
    sections: &[&str],
    mut rewrite: impl FnMut(&str, &Yaml, &mut Vec<Yaml>) -> Result<(), String>,
) -> Result<(), String> {
    let Some(payload) = root.get_mut("payload") else { return Ok(()); };
    let payload = payload.as_mapping_mut().ok_or("payload must be a YAML mapping")?;
    for &section in sections {
        let Some(rules) = payload.get_mut(section) else { continue };
        let rules = rules.as_sequence_mut().ok_or_else(|| format!("payload.{section} must be an array"))?;
        let mut next = Vec::with_capacity(rules.len());
        for rule in rules.iter() { rewrite(section, rule, &mut next)?; }
        *rules = next;
        if rules.is_empty() { payload.remove(section); }
    }
    if payload.is_empty() { root.remove("payload"); }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OAuthAliasChannel {
    pub key: &'static str,
    pub provider: &'static str,
    pub kind: &'static str,
    pub protocol: &'static str,
    pub supports_reasoning: bool,
    pub supports_fast: bool,
    pub force_mapping: bool,
}

const fn ch(key: &'static str, provider: &'static str, kind: &'static str, protocol: &'static str, supports_reasoning: bool, supports_fast: bool, force_mapping: bool) -> OAuthAliasChannel {
    OAuthAliasChannel { key, provider, kind, protocol, supports_reasoning, supports_fast, force_mapping }
}

pub const OAUTH_ALIAS_CHANNELS: [OAuthAliasChannel; 10] = [
    ch("vertex", "Vertex OAuth", "vertex-oauth", "gemini", true, false, false),
    ch("aistudio", "AI Studio OAuth", "aistudio-oauth", "gemini", true, false, false),
    ch("antigravity", "Antigravity OAuth", "antigravity-oauth", "antigravity", true, false, true),
    ch("claude", "Claude OAuth", "claude-oauth", "claude", true, false, false),
    ch("codex", "Codex OAuth", "codex-oauth", "codex", true, true, false),
    ch("kimi", "Kimi OAuth", "kimi-oauth", "openai", true, false, false),
    ch("devin", "Devin OAuth", "devin-oauth", "interactions", false, false, false),
    ch("xai", "xAI OAuth", "xai-oauth", "codex", true, false, false),
    ch("meta", "Meta OAuth", "meta-oauth", "openai", false, false, false),
    ch("copilot", "GitHub Copilot OAuth", "copilot-oauth", "openai", false, false, false),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthModelDefinitions { pub channel: String, pub models: Vec<CodexModelDefinition> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AliasSourceCapability { Base, Reasoning, Fast }

pub fn oauth_alias_channel(channel: &str) -> Option<OAuthAliasChannel> {
    OAUTH_ALIAS_CHANNELS.iter().copied().find(|c| c.key.eq_ignore_ascii_case(channel))
}

pub fn oauth_alias_channel_details(channel: &str) -> (String, String, String) {
    oauth_alias_channel(channel)
        .map(|d| (d.provider.to_string(), d.kind.to_string(), d.protocol.to_string()))
        .unwrap_or_else(|| { let c = channel.trim().to_ascii_lowercase(); (format!("{c} OAuth"), format!("{c}-oauth"), c) })
}

pub fn normalize_oauth_alias_channel(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "vertex" | "vertex-ai" => Some("vertex"),
        "aistudio" | "ai-studio" | "gemini" | "gemini-cli" => Some("aistudio"),
        "antigravity" | "anti-gravity" => Some("antigravity"),
        "claude" | "anthropic" => Some("claude"),
        "codex" => Some("codex"),
        "kimi" | "moonshot" => Some("kimi"),
        "devin" | "cognition" => Some("devin"),
        "xai" | "x-ai" | "grok" => Some("xai"),
        "meta" | "muse" => Some("meta"),
        "copilot" | "github-copilot" => Some("copilot"),
        _ => None,
    }
}

pub fn normalize_oauth_model_provider(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    (!value.is_empty() && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')).then_some(value)
}

async fn management_request(
    config: &GuiConfigFile,
    method: reqwest::Method,
    path: &str,
    accept: Option<&str>,
    body: Option<&serde_json::Value>,
    error_label: &str,
) -> Result<reqwest::Response, String> {
    let mut req = management_http_client()?
        .request(method, management_endpoint(config, path)?)
        .header("Authorization", management_authorization(config)?);
    if let Some(accept) = accept { req = req.header(reqwest::header::ACCEPT, accept); }
    if let Some(body) = body { req = req.json(body); }
    req.send().await.map_err(|e| format_management_request_error(error_label, &e))
}

async fn fetch_management_json(config: &GuiConfigFile, path: &str, error_label: &str) -> Result<serde_json::Value, String> {
    read_management_value(management_request(config, reqwest::Method::GET, path, Some("application/json"), None, error_label).await?).await
}

pub async fn fetch_active_oauth_alias_channels(config: &GuiConfigFile) -> Result<HashSet<String>, String> {
    let payload = fetch_management_json(config, "credentials", "Failed to read OAuth credential sources").await?;
    let files = payload.get("files").and_then(serde_json::Value::as_array)
        .or_else(|| payload.as_array())
        .ok_or_else(|| "OAuth credential source response is missing a files array".to_string())?;
    Ok(files.iter()
        .filter(|f| !f.get("disabled").and_then(serde_json::Value::as_bool).unwrap_or(false)
            && !f.get("unavailable").and_then(serde_json::Value::as_bool).unwrap_or(false))
        .flat_map(|f| {
            ["provider", "oauth_provider", "type"].into_iter()
                .filter_map(|k| f.get(k).and_then(serde_json::Value::as_str))
                .filter_map(|v| normalize_oauth_alias_channel(v).map(str::to_string).or_else(|| normalize_oauth_model_provider(v)))
        })
        .collect())
}

pub(crate) const CONFIG_ALIAS_PROVIDERS: [(&str, &str, &str, &str); 4] = [
    ("codex-api-key", "Codex API", "codex-api", "codex"),
    ("openai-compatibility", "OpenAI-compatible", "openai-compatible", "openai"),
    ("claude-api-key", "Claude API", "claude-api", "claude"),
    ("gemini-api-key", "Gemini API", "gemini-api", "gemini"),
];

pub async fn discover_oauth_model_providers(config: &GuiConfigFile) -> Vec<String> {
    let mut providers: Vec<String> = OAUTH_ALIAS_CHANNELS.iter().map(|c| c.key.to_string()).collect();
    let mut discovered = BTreeSet::new();
    let (active, plugins) = tokio::join!(
        fetch_active_oauth_alias_channels(config),
        fetch_management_json(config, "plugins", "Failed to read plugins"),
    );
    if let Ok(active) = active {
        providers.retain(|p| active.contains(p));
        discovered.extend(active);
    }
    if let Ok(payload) = plugins {
        if payload.get("plugins_enabled").and_then(serde_json::Value::as_bool) != Some(false) {
            for plugin in payload.get("plugins").and_then(serde_json::Value::as_array).into_iter().flatten() {
                let enabled = plugin.get("enabled").and_then(serde_json::Value::as_bool);
                let effective = plugin.get("effective_enabled").and_then(serde_json::Value::as_bool).or(enabled);
                if enabled == Some(false) || effective != Some(true)
                    || plugin.get("supports_oauth").and_then(serde_json::Value::as_bool) == Some(false)
                { continue; }
                let declared = plugin.get("oauth_provider").and_then(serde_json::Value::as_str).into_iter()
                    .chain(plugin.get("oauth_providers").and_then(serde_json::Value::as_array).into_iter().flatten().filter_map(serde_json::Value::as_str))
                    .chain(plugin.get("oauth_provider_entries").and_then(serde_json::Value::as_array).into_iter().flatten().filter_map(|e| e.get("identifier").and_then(serde_json::Value::as_str)));
                discovered.extend(declared.filter_map(normalize_oauth_model_provider));
            }
        }
    }
    for provider in discovered {
        if !providers.contains(&provider) { providers.push(provider); }
    }
    providers
}

pub fn oauth_alias_force_mapping(root: &YamlMap, channel: &str) -> bool {
    oauth_alias_channel(channel).map(|d| d.force_mapping).unwrap_or_else(|| {
        root.get("oauth-model-alias").and_then(|a| a.get(channel)).and_then(Yaml::as_sequence)
            .into_iter().flatten().any(|m| m.get("force-mapping").and_then(Yaml::as_bool) == Some(true))
    })
}

pub fn existing_thinking_alias_model_id(value: &str, label: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() { return Err(format!("{label} cannot be empty")); }
    if value.len() > 240 || value.chars().any(char::is_control) { return Err(format!("Invalid {label} format")); }
    Ok(value.to_string())
}

pub fn validate_thinking_alias_model_id(value: &str, label: &str) -> Result<String, String> {
    let value = existing_thinking_alias_model_id(value, label)?;
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("Invalid {label} format; whitespace is not allowed"));
    }
    Ok(value)
}

pub fn validate_thinking_alias_effort(value: &str) -> Result<String, String> {
    let effort = value.trim().to_ascii_lowercase();
    if effort.is_empty() { return Err("Reasoning effort cannot be empty".to_string()); }
    if effort.chars().all(|c| c.is_ascii_digit()) {
        return Err("Fixed reasoning aliases do not support numeric-only budgets. Enter a reasoning level name".to_string());
    }
    if effort.len() > 64 || !effort.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err("Invalid reasoning effort format. Only letters, numbers, hyphens, underscores, and periods are allowed".to_string());
    }
    Ok(effort)
}

pub async fn fetch_management_config_yaml(config: &GuiConfigFile) -> Result<String, String> {
    management_v8_yaml_to_legacy_view(&fetch_management_raw_config_yaml(config).await?)
}

pub async fn fetch_management_raw_config_yaml(config: &GuiConfigFile) -> Result<String, String> {
    read_management_text(management_request(
        config, reqwest::Method::GET, "config.yaml", Some("application/yaml,text/yaml,text/plain"), None,
        "Failed to read kernel YAML configuration",
    ).await?).await
}

pub async fn put_management_config_yaml(config: &GuiConfigFile, content: &str) -> Result<(), String> {
    put_management_legacy_alias_view_changes(config, &fetch_management_config_yaml(config).await?, content).await
}

async fn send_management_config_request(
    config: &GuiConfigFile,
    method: reqwest::Method,
    endpoint_path: &str,
    json_body: Option<&serde_json::Value>,
    error_label: &str,
) -> Result<(), String> {
    read_management_value(management_request(config, method, endpoint_path, None, json_body, error_label).await?).await.map(|_| ())
}

pub async fn put_management_oauth_model_aliases(config: &GuiConfigFile, aliases: &serde_json::Value) -> Result<(), String> {
    send_management_config_request(config, reqwest::Method::PUT, "config/oauth/model-alias", Some(aliases), "Failed to save OAuth model alias").await
}

pub const V8_PROVIDER_FAMILIES: [(&str, &str); 8] = [
    ("gemini-api-key", "gemini"), ("interactions-api-key", "interactions"),
    ("vertex-api-key", "vertex"), ("codex-api-key", "codex"),
    ("claude-api-key", "claude"), ("xai-api-key", "xai"),
    ("meta-api-key", "meta"), ("openai-compatibility", "openai-compatibility"),
];

fn is_v8_shared_provider_field(field: &str) -> bool {
    matches!(field, "priority" | "prefix" | "proxy-url" | "headers" | "models" | "excluded-models"
        | "disable-cooling" | "request-retry" | "request-scoped-errors" | "base-url")
}

fn normalize_v8_provider_record(provider: &str, record: &YamlMap) -> YamlMap {
    let mut record = record.clone();
    if provider == "openai-compatibility" {
        record.remove("test-model");
        record.remove("testModel");
        if let Some(proxy_url) = record.get("proxy-url").cloned() {
            let key_field = if record.contains_key("keys") { "keys" } else { "api-key-entries" };
            if let Some(keys) = record.get_mut(key_field).and_then(Yaml::as_sequence_mut) {
                for key in keys.iter_mut().filter_map(Yaml::as_mapping_mut) {
                    key.entry(yaml_key("proxy-url")).or_insert_with(|| proxy_url.clone());
                }
                record.remove("proxy-url");
            }
        }
    }
    if let Some(models) = record.get_mut("models").and_then(Yaml::as_sequence_mut) {
        for thinking in models.iter_mut().filter_map(|m| m.as_mapping_mut()?.get_mut("thinking")?.as_mapping_mut()) {
            for (json, yaml) in [("zero_allowed", "zero-allowed"), ("dynamic_allowed", "dynamic-allowed")] {
                if let Some(value) = thinking.remove(json) { thinking.entry(yaml_key(yaml)).or_insert(value); }
            }
        }
    }
    record
}

pub fn flatten_v8_provider_groups(provider: &str, groups: &Yaml) -> Result<Yaml, String> {
    let groups = groups.as_sequence().ok_or_else(|| format!("api-keys.{provider} must be an array"))?;
    let mut records = Vec::new();
    let gen_prefix = format!("{provider}-");
    for (gi, group) in groups.iter().enumerate() {
        let group = group.as_mapping().ok_or_else(|| format!("api-keys.{provider}[{gi}] must be an object"))?;
        let keys = group.get("keys").and_then(Yaml::as_sequence)
            .ok_or_else(|| format!("api-keys.{provider}[{gi}].keys must be an array"))?;
        if provider == "openai-compatibility" {
            let mut record = group.clone();
            record.remove("keys");
            if !keys.is_empty() { record.insert(yaml_key("api-key-entries"), Yaml::Sequence(keys.clone())); }
            records.push(Yaml::Mapping(normalize_v8_provider_record(provider, &record)));
            continue;
        }
        let preserved_name = yaml_str(group, "name")
            .filter(|n| !n.strip_prefix(&gen_prefix).is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())));
        for (ki, key) in keys.iter().enumerate() {
            let key = key.as_mapping().ok_or_else(|| format!("api-keys.{provider}[{gi}].keys[{ki}] must be an object"))?;
            let mut record = YamlMap::new();
            if let Some(name) = preserved_name { set_str(&mut record, "name", name); }
            for (f, v) in group { if f.as_str().is_some_and(is_v8_shared_provider_field) { record.insert(f.clone(), v.clone()); } }
            for (f, v) in key { if !v.is_null() { record.insert(f.clone(), v.clone()); } }
            records.push(Yaml::Mapping(normalize_v8_provider_record(provider, &record)));
        }
    }
    Ok(Yaml::Sequence(records))
}

pub fn group_legacy_provider_records(provider: &str, records: &Yaml) -> Result<Yaml, String> {
    let records = records.as_sequence().ok_or_else(|| format!("{provider} provider configuration must be an array"))?;
    let mut groups = Vec::with_capacity(records.len());
    for (i, record) in records.iter().enumerate() {
        let record = normalize_v8_provider_record(provider, record.as_mapping().ok_or_else(|| format!("{provider} provider entry {i} must be an object"))?);
        if provider == "openai-compatibility" {
            let mut group = record;
            let keys = group.remove("api-key-entries").unwrap_or_else(|| Yaml::Sequence(Vec::new()));
            group.insert(yaml_key("keys"), keys);
            groups.push(Yaml::Mapping(group));
            continue;
        }
        let mut group = YamlMap::new();
        set_str(&mut group, "name", yaml_str(&record, "name").map(str::to_string).unwrap_or_else(|| format!("{provider}-{}", i + 1)));
        let mut key = YamlMap::new();
        for (f, v) in record {
            if f.as_str() == Some("name") { continue; }
            if f.as_str().is_some_and(is_v8_shared_provider_field) { group.insert(f, v); } else { key.insert(f, v); }
        }
        group.insert(yaml_key("keys"), Yaml::Sequence(vec![Yaml::Mapping(key)]));
        groups.push(Yaml::Mapping(group));
    }
    Ok(Yaml::Sequence(groups))
}

pub fn management_v8_yaml_to_legacy_view(content: &str) -> Result<String, String> {
    let mut doc = parse_yaml_doc(content)?;
    let root = yaml_root_mut(&mut doc)?;
    if root.get("config-version").and_then(Yaml::as_i64) != Some(8) { return Ok(content.to_string()); }
    let upstreams = root.get("api-keys").and_then(Yaml::as_mapping).cloned().unwrap_or_default();
    let take_nested = |root: &mut YamlMap, parent: &str, child: &str| -> Option<Yaml> {
        let sec = root.get_mut(parent)?.as_mapping_mut()?;
        let val = sec.remove(child);
        if sec.is_empty() { root.remove(parent); }
        val
    };
    let client_keys = take_nested(root, "access", "api-keys").or_else(|| root.get("api-keys").filter(|v| v.is_sequence()).cloned());
    let oauth_aliases = take_nested(root, "oauth", "model-alias");
    let payload = take_nested(root, "requests", "payload");
    root.remove("api-keys");
    for (k, v) in [("api-keys", client_keys), ("oauth-model-alias", oauth_aliases), ("payload", payload)] {
        if let Some(v) = v { root.insert(yaml_key(k), v); }
    }
    for (legacy, provider) in V8_PROVIDER_FAMILIES {
        if let Some(groups) = upstreams.get(provider) {
            root.insert(yaml_key(legacy), flatten_v8_provider_groups(provider, groups)?);
        } else {
            root.entry(yaml_key(legacy)).or_insert_with(|| Yaml::Sequence(Vec::new()));
        }
    }
    serde_norway::to_string(&doc).map_err(|e| format!("Failed to serialize kernel YAML configuration: {e}"))
}

pub async fn put_management_config_value(config: &GuiConfigFile, path: &str, value: &Yaml) -> Result<(), String> {
    let normalized = if path == "api-keys/openai-compatibility" {
        let groups = value.as_sequence().ok_or("OpenAI compatibility provider groups must be an array")?;
        Some(Yaml::Sequence(groups.iter().map(|g| {
            Ok(Yaml::Mapping(normalize_v8_provider_record("openai-compatibility", g.as_mapping().ok_or("Invalid OpenAI compatibility provider group")?)))
        }).collect::<Result<Vec<_>, String>>()?))
    } else { None };
    let json = serde_json::to_value(normalized.as_ref().unwrap_or(value))
        .map_err(|e| format!("Failed to serialize kernel configuration value: {e}"))?;
    send_management_config_request(config, reqwest::Method::PUT, &format!("config/{path}"), Some(&json), "Failed to save kernel configuration").await
}

async fn delete_management_config_value(config: &GuiConfigFile, path: &str) -> Result<(), String> {
    send_management_config_request(config, reqwest::Method::DELETE, &format!("config/{path}"), None, "Failed to delete kernel configuration").await
}

async fn put_management_legacy_alias_view_changes(config: &GuiConfigFile, current: &str, updated: &str) -> Result<(), String> {
    let (mut current, mut updated) = (parse_yaml_root(current)?, parse_yaml_root(updated)?);
    let v8 = current.get("config-version").and_then(Yaml::as_i64) == Some(8);
    let (cur_payload, upd_payload) = (current.remove("payload"), updated.remove("payload"));
    let provider_changes: Vec<_> = V8_PROVIDER_FAMILIES.into_iter().filter_map(|(legacy, provider)| {
        let (before, after) = (current.remove(legacy), updated.remove(legacy));
        (before != after).then_some((provider, before, after))
    }).collect();
    let native = if v8 && !provider_changes.is_empty() {
        Some(parse_yaml_root(&fetch_management_raw_config_yaml(config).await?)?)
    } else { None };
    let provider_changes: Vec<_> = provider_changes.into_iter().map(|(provider, before, after)| {
        let groups = after.map(|after| {
            if let Some(native) = &native {
                let before = before.unwrap_or_else(|| Yaml::Sequence(Vec::new()));
                let groups = match nested_yaml_value(native, &["api-keys", provider]) {
                    Some(g) => g.clone(),
                    None => group_legacy_provider_records(provider, &before)?,
                };
                update_v8_provider_group_models(provider, &groups, &before, &after)
            } else {
                group_legacy_provider_records(provider, &after)
            }
        }).transpose()?;
        Ok::<_, String>((provider, groups))
    }).collect::<Result<_, _>>()?;
    if cur_payload != upd_payload {
        match upd_payload.as_ref() {
            Some(v) => put_management_config_value(config, "requests/payload", v).await?,
            None => delete_management_config_value(config, "requests/payload").await?,
        }
    }
    for (provider, groups) in provider_changes {
        let path = format!("api-keys/{provider}");
        match groups.as_ref() {
            Some(g) => put_management_config_value(config, &path, g).await?,
            None => delete_management_config_value(config, &path).await?,
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub struct ManagementAliasConfigChanges { pub oauth_model_aliases: Option<serde_json::Value>, pub update_config_yaml: bool }

pub fn management_alias_config_changes(current: &str, updated: &str) -> Result<ManagementAliasConfigChanges, String> {
    let split = |s: &str| -> Result<(Yaml, Yaml), String> {
        let mut doc = parse_yaml_doc(s)?;
        let oauth = yaml_root_mut(&mut doc)?.remove("oauth-model-alias").unwrap_or_else(|| Yaml::Mapping(YamlMap::new()));
        Ok((doc, oauth))
    };
    let ((cur_rest, cur_oauth), (upd_rest, upd_oauth)) = (split(current)?, split(updated)?);
    let oauth_model_aliases = (cur_oauth != upd_oauth)
        .then(|| serde_json::to_value(upd_oauth).map_err(|e| format!("Failed to serialize OAuth model alias: {e}")))
        .transpose()?;
    Ok(ManagementAliasConfigChanges { oauth_model_aliases, update_config_yaml: cur_rest != upd_rest })
}

const CLAUDE_DESKTOP_ROUTES: [(&str, &str, &str); 3] = [
    (CLAUDE_DESKTOP_OPUS_MODEL_ID, LEGACY_CLAUDE_DESKTOP_MODEL_IDS[0], MANAGED_CLAUDE_OPUS_ALIAS_DISPLAY_NAME),
    (CLAUDE_DESKTOP_SONNET_MODEL_ID, LEGACY_CLAUDE_DESKTOP_MODEL_IDS[1], MANAGED_CLAUDE_SONNET_ALIAS_DISPLAY_NAME),
    (CLAUDE_DESKTOP_HAIKU_MODEL_ID, LEGACY_CLAUDE_DESKTOP_MODEL_IDS[2], MANAGED_CLAUDE_HAIKU_ALIAS_DISPLAY_NAME),
];

pub fn ensure_claude_desktop_model_aliases_in_yaml(content: &str, mappings: &ClaudeDesktopModelMappings, models: &[AgentModelOption]) -> Result<String, String> {
    ensure_claude_desktop_model_aliases_with_codex_oauth_in_yaml(content, mappings, models, &[])
}

pub fn ensure_claude_desktop_model_aliases_with_codex_oauth_in_yaml(
    content: &str, mappings: &ClaudeDesktopModelMappings, models: &[AgentModelOption], codex_oauth_models: &[CodexModelDefinition],
) -> Result<String, String> {
    let ch = oauth_alias_channel("codex").ok_or("Codex OAuth alias channel definition is missing")?;
    let defs = [OAuthModelDefinitions { channel: ch.key.to_string(), models: codex_oauth_models.to_vec() }];
    ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml(content, mappings, models, &defs)
}

pub fn ensure_claude_desktop_model_aliases_with_oauth_definitions_in_yaml(
    content: &str, mappings: &ClaudeDesktopModelMappings, models: &[AgentModelOption], oauth_model_definitions: &[OAuthModelDefinitions],
) -> Result<String, String> {
    ensure_claude_desktop_model_aliases_with_oauth_definitions_and_routes_in_yaml(
        content, mappings, models, oauth_model_definitions,
        [CLAUDE_DESKTOP_OPUS_MODEL_ID, CLAUDE_DESKTOP_SONNET_MODEL_ID, CLAUDE_DESKTOP_HAIKU_MODEL_ID],
    )
}

pub fn assign_available_claude_desktop_aliases(mappings: &mut ClaudeDesktopModelMappings, models: &[AgentModelOption], content: &str) -> Result<(), String> {
    let Some(entries) = mappings.desktop_models.as_mut().filter(|e| !e.is_empty()) else { return Ok(()); };
    let sources = parse_yaml_root(content)?;
    let managed = managed_claude_desktop_aliases(&sources);
    let mut planned = entries.clone();
    for i in 0..planned.len() {
        if !planned[i].has_mapping() { continue; }
        let alias = planned[i].alias.trim().to_string();
        if !claude_desktop_alias_conflicts(&sources, models, &alias, &managed) { continue; }
        let suffixed = format!("{alias}-cc");
        let clash = planned.iter().enumerate().any(|(j, e)| j != i && e.model_id().eq_ignore_ascii_case(&suffixed));
        if clash || !valid_claude_desktop_alias(&suffixed) || claude_desktop_alias_conflicts(&sources, models, &suffixed, &managed) {
            return Err(format!("Alias {alias} is already used by another model. Choose a different alias"));
        }
        planned[i].alias = suffixed;
    }
    *entries = planned;
    Ok(())
}

fn claude_desktop_alias_conflicts(sources: &YamlMap, models: &[AgentModelOption], alias: &str, managed: &[String]) -> bool {
    let occupied = configured_model_client_identity(sources, alias).is_some() || thinking_alias_model_is_available(models, alias);
    let unmanaged = claude_desktop_configured_models(sources).into_iter().any(|m| {
        configured_model_identity(m).is_some_and(|(_, existing, _)| existing.eq_ignore_ascii_case(alias) && !is_managed_claude_model_alias(m, &existing))
    });
    unmanaged || (occupied && !managed.iter().any(|e| e.eq_ignore_ascii_case(alias)))
}

pub fn ensure_claude_desktop_model_aliases_with_oauth_definitions_and_routes_in_yaml(
    content: &str, mappings: &ClaudeDesktopModelMappings, models: &[AgentModelOption],
    oauth_model_definitions: &[OAuthModelDefinitions], routes: [&str; 3],
) -> Result<String, String> {
    edit_yaml_doc(content, |root| {
        let sources = root.clone();
        if let Some(entries) = &mappings.desktop_models {
            validate_claude_desktop_entries(entries)?;
            let managed = managed_claude_desktop_aliases(&sources);
            for e in entries.iter().filter(|e| e.has_mapping()) {
                if claude_desktop_alias_conflicts(&sources, models, &e.alias, &managed) {
                    return Err(format!("Alias {} is already used by another model. Choose a different alias", e.alias));
                }
            }
            for alias in managed {
                if !entries.iter().any(|e| e.source_or_alias().eq_ignore_ascii_case(&alias) || e.model_id().eq_ignore_ascii_case(&alias)) {
                    remove_managed_claude_model_alias(root, &alias)?;
                }
            }
            for e in entries.iter().filter(|e| e.has_mapping()) {
                ensure_claude_desktop_model_alias(root, &sources, &e.model, &e.alias, oauth_model_definitions)?;
            }
            return Ok(*root != sources);
        }
        for alias in managed_claude_desktop_aliases(&sources) {
            if !is_claude_desktop_route_id(&alias) && ![&mappings.opus, &mappings.sonnet, &mappings.haiku].iter().any(|m| m.eq_ignore_ascii_case(&alias)) {
                remove_managed_claude_model_alias(root, &alias)?;
            }
        }
        for (alias, src) in [(routes[0], mappings.opus.as_str()), (routes[1], mappings.sonnet.as_str()), (routes[2], mappings.haiku.as_str())] {
            if let Some(paired) = paired_claude_desktop_alias(alias) { remove_managed_claude_model_alias(root, paired)?; }
            if claude_desktop_uses_source_directly(src, models) {
                if !src.eq_ignore_ascii_case(alias) { remove_managed_claude_model_alias(root, alias)?; }
            } else {
                ensure_claude_desktop_model_alias(root, &sources, src, alias, oauth_model_definitions)?;
            }
        }
        Ok(*root != sources)
    })
}

pub fn validate_claude_desktop_entries(entries: &[ClaudeDesktopModelMapping]) -> Result<(), String> {
    if entries.is_empty() { return Err("Add at least one Claude Desktop model".into()); }
    let mut ids = HashSet::new();
    for entry in entries {
        validate_agent_model(entry.source_or_alias())?;
        if entry.source_or_alias().chars().any(char::is_whitespace) { return Err("Source model ID cannot contain whitespace".into()); }
        let alias = entry.alias.trim();
        if !alias.is_empty() && !alias.eq_ignore_ascii_case(entry.source_or_alias()) && !valid_claude_desktop_alias(alias) {
            return Err(format!("Claude Desktop alias {alias} must start with claude-, may contain only lowercase letters, numbers, hyphens, and periods, and cannot contain other model family names such as gpt, grok, gemini, or deepseek"));
        }
        let id = entry.model_id();
        if !ids.insert(id.to_ascii_lowercase()) { return Err(format!("Duplicate Claude Desktop model ID: {id}")); }
    }
    Ok(())
}

pub fn valid_claude_desktop_alias(alias: &str) -> bool {
    claude_desktop_alias_has_valid_syntax(alias) && !claude_desktop_has_other_model_family(alias)
}

fn claude_desktop_alias_has_valid_syntax(alias: &str) -> bool {
    alias.len() <= 128 && alias.strip_prefix("claude-").is_some_and(|rest| {
        !rest.is_empty() && rest.split(['-', '.']).all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
    })
}

fn claude_desktop_has_other_model_family(name: &str) -> bool {
    static OTHER_MODEL_FAMILY: LazyLock<regex::Regex> = LazyLock::new(|| {
        let rules: serde_json::Value = serde_json::from_str(include_str!("../../../../../src/services/claudeDesktopModelRules.json"))
            .expect("valid bundled Claude Desktop model rules");
        regex::RegexBuilder::new(rules["otherModelFamilyPattern"].as_str().expect("Claude Desktop model-family pattern"))
            .unicode(false).build().expect("valid Claude Desktop model-family pattern")
    });
    OTHER_MODEL_FAMILY.is_match(&name.to_ascii_lowercase())
}

fn claude_desktop_configured_models(root: &YamlMap) -> Vec<&Yaml> {
    V8_PROVIDER_FAMILIES.iter().flat_map(|(s, _)| iter_section_models(root, s))
        .chain(iter_oauth_channels(root).flat_map(|(_, list)| list.iter())).collect()
}

pub fn managed_claude_desktop_aliases(root: &YamlMap) -> Vec<String> {
    claude_desktop_configured_models(root).into_iter()
        .filter_map(|m| { let (_, a, _) = configured_model_identity(m)?; is_managed_claude_model_alias(m, &a).then_some(a) })
        .collect::<BTreeSet<_>>().into_iter().collect()
}

#[doc(hidden)]
pub fn remove_managed_claude_model_aliases_in_yaml(content: &str) -> Result<String, String> {
    edit_yaml_doc(content, |root| {
        let mut changed = false;
        for (cur, leg, _) in CLAUDE_DESKTOP_ROUTES {
            changed |= remove_managed_claude_model_alias(root, cur)? | remove_managed_claude_model_alias(root, leg)?;
        }
        Ok(changed)
    })
}

fn claude_alias_matches(model: &Yaml, alias: &str, managed_only: bool) -> bool {
    if managed_only { is_managed_claude_model_alias(model, alias) } else {
        configured_model_identity(model).is_some_and(|(s, c, _)| c.eq_ignore_ascii_case(alias) && !s.eq_ignore_ascii_case(&c))
    }
}

fn remove_claude_model_alias_inner(root: &mut YamlMap, alias: &str, managed_only: bool) -> Result<bool, String> {
    let mut changed = false;
    for (section, _) in V8_PROVIDER_FAMILIES {
        changed |= retain_provider_models(root, section, |m| !claude_alias_matches(m, alias, managed_only))?;
    }
    Ok(changed | remove_oauth_claude_model_alias(root, alias, managed_only)?)
}

pub fn remove_managed_claude_model_alias(root: &mut YamlMap, alias: &str) -> Result<bool, String> { remove_claude_model_alias_inner(root, alias, true) }
pub fn remove_existing_claude_model_alias(root: &mut YamlMap, alias: &str) -> Result<bool, String> { remove_claude_model_alias_inner(root, alias, false) }

fn retain_oauth_model_aliases(root: &mut YamlMap, target: Option<&str>, prune_if_changed: bool, mut should_remove: impl FnMut(&Yaml) -> bool) -> Result<bool, String> {
    let Some(oauth) = root.get_mut("oauth-model-alias") else { return Ok(false); };
    let oauth = oauth.as_mapping_mut().ok_or("oauth-model-alias must be a YAML mapping")?;
    let (mut changed, mut empty) = (false, Vec::new());
    for (ch, entries) in oauth.iter_mut() {
        let name = ch.as_str().unwrap_or("unknown");
        if target.is_some_and(|t| !t.eq_ignore_ascii_case(name)) { continue; }
        let entries = entries.as_sequence_mut().ok_or_else(|| format!("oauth-model-alias.{name} must be an array"))?;
        let before = entries.len();
        entries.retain(|e| !should_remove(e));
        let removed_here = entries.len() != before;
        changed |= removed_here;
        if entries.is_empty() && (!prune_if_changed || removed_here) { empty.push(ch.clone()); }
    }
    for ch in empty { oauth.remove(&ch); }
    if oauth.is_empty() && (!prune_if_changed || changed) { root.remove("oauth-model-alias"); }
    Ok(changed)
}

pub fn remove_oauth_claude_model_alias(root: &mut YamlMap, alias: &str, managed_only: bool) -> Result<bool, String> {
    retain_oauth_model_aliases(root, None, true, |e| claude_alias_matches(e, alias, managed_only))
}

pub fn managed_claude_alias_display_name(alias: &str) -> Option<&'static str> {
    CLAUDE_DESKTOP_ROUTES.iter()
        .find_map(|&(c, l, d)| (alias.eq_ignore_ascii_case(c) || alias.eq_ignore_ascii_case(l)).then_some(d))
        .or_else(|| claude_desktop_alias_has_valid_syntax(alias).then_some("EasyCLIProxyAPI managed Claude Desktop mapping"))
}

pub fn claude_desktop_uses_source_directly(source_model: &str, models: &[AgentModelOption]) -> bool {
    models.iter().any(|m| m.name.eq_ignore_ascii_case(source_model) && m.is_alias) || is_claude_native_model_id(source_model)
}

pub fn is_claude_native_model_id(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || claude_desktop_has_other_model_family(name) { return false; }
    let lowered = name.to_ascii_lowercase();
    lowered.starts_with("claude-") || lowered.starts_with("anthropic.") || lowered.contains("anthropic/")
        || ["opus", "sonnet", "haiku", "fable", "mythos"].into_iter().any(|f| {
            lowered == f || lowered.strip_prefix(f).and_then(|r| r.strip_prefix('-'))
                .is_some_and(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_digit() || c == b'.'))
        })
}

pub fn is_claude_desktop_route_id(name: &str) -> bool {
    CLAUDE_DESKTOP_ROUTES.iter().any(|&(c, l, _)| c.eq_ignore_ascii_case(name) || l.eq_ignore_ascii_case(name))
}

fn paired_claude_desktop_alias(alias: &str) -> Option<&'static str> {
    CLAUDE_DESKTOP_ROUTES.iter().find_map(|&(c, l, _)| {
        if alias.eq_ignore_ascii_case(c) { Some(l) } else if alias.eq_ignore_ascii_case(l) { Some(c) } else { None }
    })
}

pub fn is_managed_claude_model_alias(model: &Yaml, alias: &str) -> bool {
    managed_claude_alias_display_name(alias).is_some_and(|exp| {
        configured_model_identity(model).is_some_and(|(_, c, d)| c.eq_ignore_ascii_case(alias) && d.as_deref() == Some(exp))
    })
}

fn configured_managed_claude_provider_alias_matches(root: &YamlMap, alias: &str, source_model: &str) -> bool {
    V8_PROVIDER_FAMILIES.iter().any(|(s, _)| {
        root.get(*s).and_then(Yaml::as_sequence).into_iter().flatten().filter_map(Yaml::as_mapping)
            .filter(|p| configured_provider_model_is_enabled(p, alias) && configured_provider_model_is_enabled(p, source_model))
            .filter_map(|p| p.get("models").and_then(Yaml::as_sequence)).flatten()
            .any(|m| is_managed_claude_model_alias(m, alias) && configured_model_identity(m).is_some_and(|(src, _, _)| src.eq_ignore_ascii_case(source_model)))
    })
}

pub fn ensure_claude_desktop_model_alias(
    root: &mut YamlMap, sources: &YamlMap, source_model: &str, alias: &str, oauth_model_definitions: &[OAuthModelDefinitions],
) -> Result<(), String> {
    if configured_managed_claude_provider_alias_matches(root, alias, source_model) { return Ok(()); }
    if let Some(source) = resolve_claude_desktop_alias_source(sources, source_model, alias, oauth_model_definitions)? {
        remove_existing_claude_model_alias(root, alias)?;
        return append_claude_desktop_model_alias(root, source, alias);
    }
    if let Some(def) = oauth_model_definitions.iter().find(|d| d.models.iter().any(|m| m.id.eq_ignore_ascii_case(source_model))) {
        remove_existing_claude_model_alias(root, alias)?;
        return append_managed_oauth_model_alias(root, &def.channel, source_model, alias, oauth_alias_force_mapping(sources, &def.channel));
    }
    if let Some(source) = resolve_claude_desktop_fallback_source(sources, source_model, alias)? {
        remove_existing_claude_model_alias(root, alias)?;
        return append_claude_desktop_model_alias(root, source, alias);
    }
    Err(format!("Unable to determine the CPA configuration source for model {source_model}; cannot create Claude Desktop alias {alias}"))
}

pub fn configured_model_client_identity(root: &YamlMap, client_model: &str) -> Option<(String, String)> {
    claude_desktop_configured_models(root).into_iter().filter_map(configured_model_identity)
        .find(|(_, id, _)| id.eq_ignore_ascii_case(client_model)).map(|(src, id, _)| (src, id))
}

enum ClaudeDesktopAliasSource {
    Provider { section: &'static str, provider_index: usize, model: YamlMap },
    OAuth { channel: String, model: YamlMap },
}

pub fn configured_provider_model_is_enabled(provider: &YamlMap, model: &str) -> bool {
    if provider.get("disabled") == Some(&Yaml::Bool(true)) { return false; }
    let model = model.trim().to_lowercase();
    !provider.get("excluded-models").and_then(Yaml::as_sequence).into_iter().flatten().filter_map(Yaml::as_str).any(|pat| {
        let pat = pat.trim().to_lowercase();
        if pat.is_empty() { return false; }
        let Some((prefix, rest)) = pat.split_once('*') else { return pat == model; };
        let Some(mut rem) = model.strip_prefix(prefix) else { return false; };
        let mut parts = rest.rsplitn(2, '*');
        let Some(mid) = rem.strip_suffix(parts.next().unwrap_or_default()) else { return false; };
        rem = mid;
        parts.next().into_iter().flat_map(|s| s.split('*')).filter(|p| !p.is_empty()).all(|p| {
            let Some(i) = rem.find(p) else { return false; };
            rem = &rem[i + p.len()..];
            true
        })
    })
}

fn provider_family_matches_model(family: &str, model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    match family {
        "claude" => is_claude_native_model_id(&m) || m.contains("claude") || m.contains("anthropic"),
        "codex" => ["gpt", "o1", "o3", "o4"].iter().any(|p| m.starts_with(p)) || m.contains("openai") || m.contains("chatgpt"),
        "xai" => m.contains("grok") || m.contains("xai"),
        "gemini" | "vertex" | "interactions" => m.contains("gemini") || m.contains("learnlm"),
        "meta" => m.contains("llama") || m.contains("meta"),
        _ => false,
    }
}

fn resolve_claude_desktop_fallback_source(root: &YamlMap, source_model: &str, alias: &str) -> Result<Option<ClaudeDesktopAliasSource>, String> {
    let mut best: Option<(u8, &'static str, usize)> = None;
    for (section, family) in V8_PROVIDER_FAMILIES {
        let Some(providers) = root.get(section) else { continue };
        for (pi, p) in providers.as_sequence().ok_or_else(|| format!("{section} must be an array"))?.iter().enumerate() {
            let Some(p) = p.as_mapping() else { continue };
            if !configured_provider_model_is_enabled(p, alias) || !configured_provider_model_is_enabled(p, source_model) { continue; }
            let prio = if provider_family_matches_model(family, source_model) { 0 } else if section == "openai-compatibility" { 1 } else { 2 };
            if best.is_none_or(|(b, ..)| prio < b) { best = Some((prio, section, pi)); }
        }
    }
    Ok(best.map(|(_, section, provider_index)| {
        let mut model = YamlMap::new();
        set_str(&mut model, "name", source_model);
        ClaudeDesktopAliasSource::Provider { section, provider_index, model }
    }))
}

fn resolve_claude_desktop_alias_source(
    root: &YamlMap, source_model: &str, alias: &str, oauth_model_definitions: &[OAuthModelDefinitions],
) -> Result<Option<ClaudeDesktopAliasSource>, String> {
    for upstream in [false, true] {
        let matching = |model: &Yaml| -> Option<(String, String, YamlMap)> {
            let (name, client, _) = configured_model_identity(model)?;
            if !(if upstream { &name } else { &client }).eq_ignore_ascii_case(source_model) { return None; }
            let mut map = model.as_mapping().cloned().unwrap_or_default();
            set_str(&mut map, "name", &name);
            Some((name, client, map))
        };
        for (section, _) in V8_PROVIDER_FAMILIES {
            let mut found = None;
            for_each_provider_models(root, section, |pi, provider, _, model| {
                if found.is_some() || !configured_provider_model_is_enabled(provider, alias) { return; }
                if let Some((up, cl, map)) = matching(model) {
                    if configured_provider_model_is_enabled(provider, &cl) && configured_provider_model_is_enabled(provider, &up) {
                        found = Some(ClaudeDesktopAliasSource::Provider { section, provider_index: pi, model: map });
                    }
                }
            })?;
            if found.is_some() { return Ok(found); }
        }
        for (channel, models) in iter_oauth_channels(root) {
            if let Some(model) = models.iter().find_map(|m| {
                let (up, cl, resolved) = matching(m)?;
                let stale_managed = is_managed_claude_model_alias(m, &cl)
                    && !oauth_model_definitions.iter().any(|d| d.channel == channel && d.models.iter().any(|e| e.id.eq_ignore_ascii_case(&up)))
                    && V8_PROVIDER_FAMILIES.iter().flat_map(|(s, _)| iter_section_models(root, s))
                        .filter_map(configured_model_identity).any(|(n, id, _)| n.eq_ignore_ascii_case(&up) || id.eq_ignore_ascii_case(source_model));
                (!stale_managed).then_some(resolved)
            }) {
                return Ok(Some(ClaudeDesktopAliasSource::OAuth { channel: channel.to_string(), model }));
            }
        }
    }
    Ok(None)
}

fn append_claude_desktop_model_alias(root: &mut YamlMap, source: ClaudeDesktopAliasSource, alias: &str) -> Result<(), String> {
    let (models, mut model) = match source {
        ClaudeDesktopAliasSource::Provider { section, provider_index, model } => {
            let provider = root.get_mut(section).and_then(Yaml::as_sequence_mut)
                .and_then(|p| p.get_mut(provider_index)).and_then(Yaml::as_mapping_mut)
                .ok_or("Model source configuration changed. Refresh and try again")?;
            (ensure_seq_mut(provider, "models", &format!("{section}.models must be an array"))?, model)
        }
        ClaudeDesktopAliasSource::OAuth { channel, mut model } => {
            let models = ensure_oauth_channel_models_mut(root, &channel)?;
            model.insert(yaml_key("fork"), Yaml::Bool(true));
            if oauth_alias_channel(&channel).is_some_and(|c| c.force_mapping) { model.insert(yaml_key("force-mapping"), Yaml::Bool(true)); }
            (models, model)
        }
    };
    set_str(&mut model, "alias", alias);
    set_str(&mut model, "display-name", managed_claude_alias_display_name(alias).ok_or_else(|| format!("Unsupported Claude managed alias: {alias}"))?);
    models.push(Yaml::Mapping(model));
    Ok(())
}

pub fn append_managed_oauth_model_alias(root: &mut YamlMap, channel: &str, source_model: &str, alias: &str, force_mapping: bool) -> Result<(), String> {
    let display = managed_claude_alias_display_name(alias).ok_or_else(|| format!("Unsupported Claude managed alias: {alias}"))?;
    append_oauth_model_alias_with_display(root, channel, source_model, alias, force_mapping, Some(display))
}

pub async fn fetch_oauth_channel_model_definitions(config: &GuiConfigFile, channel: &str) -> Result<Vec<CodexModelDefinition>, String> {
    parse_codex_model_definitions(&fetch_management_json(
        config, &format!("routing/model-definitions/{channel}"), &format!("Failed to read {channel} OAuth model definition"),
    ).await?)
}

pub async fn fetch_oauth_model_definitions(config: &GuiConfigFile) -> Vec<OAuthModelDefinitions> {
    let providers = discover_oauth_model_providers(config).await;
    futures_util::future::join_all(providers.into_iter().map(|channel| async move {
        fetch_oauth_channel_model_definitions(config, &channel).await.ok().map(|models| OAuthModelDefinitions { channel, models })
    })).await.into_iter().flatten().collect()
}

#[doc(hidden)]
pub fn resolved_thinking_alias_sources(content: &str, definitions: &[CodexModelDefinition], available_models: &[AgentModelOption]) -> Result<Vec<ResolvedThinkingAliasSource>, String> {
    resolved_oauth_alias_sources(content, &codex_oauth_definition_set(definitions), available_models, AliasSourceCapability::Reasoning)
}
#[cfg(test)]
pub fn resolved_speed_alias_sources(content: &str, definitions: &[CodexModelDefinition], available_models: &[AgentModelOption]) -> Result<Vec<ResolvedThinkingAliasSource>, String> {
    resolved_oauth_alias_sources(content, &codex_oauth_definition_set(definitions), available_models, AliasSourceCapability::Fast)
}
#[cfg(test)]
pub fn resolved_alias_sources(content: &str, definitions: &[CodexModelDefinition], available_models: &[AgentModelOption], require_reasoning_levels: bool) -> Result<Vec<ResolvedThinkingAliasSource>, String> {
    let cap = if require_reasoning_levels { AliasSourceCapability::Reasoning } else { AliasSourceCapability::Base };
    resolved_oauth_alias_sources(content, &codex_oauth_definition_set(definitions), available_models, cap)
}
#[doc(hidden)]
pub fn codex_oauth_definition_set(definitions: &[CodexModelDefinition]) -> Vec<OAuthModelDefinitions> {
    vec![OAuthModelDefinitions { channel: "codex".to_string(), models: definitions.to_vec() }]
}

pub fn resolved_oauth_alias_sources(
    content: &str, definition_sets: &[OAuthModelDefinitions], available_models: &[AgentModelOption], capability: AliasSourceCapability,
) -> Result<Vec<ResolvedThinkingAliasSource>, String> {
    let doc = parse_yaml_doc(content)?;
    let root = yaml_root(&doc)?;
    let mut sources = Vec::new();
    for (section, fallback, kind, protocol) in CONFIG_ALIAS_PROVIDERS {
        collect_config_thinking_alias_sources(root, section, fallback, kind, protocol, available_models, &mut sources)?;
    }
    match capability {
        AliasSourceCapability::Reasoning => sources.retain(|s| !s.source.reasoning_levels.is_empty()),
        AliasSourceCapability::Fast => sources.retain(alias_source_supports_fast),
        AliasSourceCapability::Base => {}
    }
    let configured_codex_api: HashSet<String> = sources.iter()
        .filter(|s| s.source.kind == "codex-api").map(|s| s.source.model.to_ascii_lowercase()).collect();
    for set in definition_sets {
        let ch = &set.channel;
        let details = oauth_alias_channel(ch);
        let supported = match capability {
            AliasSourceCapability::Base => true,
            AliasSourceCapability::Reasoning => details.map(|d| d.supports_reasoning).unwrap_or(true),
            AliasSourceCapability::Fast => details.is_some_and(|d| d.supports_fast),
        };
        if !supported { continue; }
        let (provider, kind, protocol) = oauth_alias_channel_details(ch);
        let force_mapping = oauth_alias_force_mapping(root, ch);
        sources.extend(set.models.iter()
            .filter(|d| (capability != AliasSourceCapability::Reasoning || !d.reasoning_levels.is_empty())
                && thinking_alias_model_is_available(available_models, &d.id)
                && (ch != "codex" || !configured_codex_api.contains(&d.id.to_ascii_lowercase())))
            .map(|d| ResolvedThinkingAliasSource {
                source: ThinkingAliasSource {
                    id: format!("{kind}:{}", d.id), model: d.id.clone(), display_name: d.display_name.clone(),
                    provider: provider.clone(), kind: kind.clone(), protocol: protocol.clone(),
                    reasoning_levels: d.reasoning_levels.clone(),
                },
                location: ThinkingAliasSourceLocation::Oauth { channel: ch.clone(), force_mapping },
            }));
    }
    Ok(sources)
}

pub fn thinking_alias_model_is_available(available_models: &[AgentModelOption], model: &str) -> bool {
    available_models.iter().any(|a| a.name.eq_ignore_ascii_case(model))
}

pub fn alias_source_supports_fast(source: &ResolvedThinkingAliasSource) -> bool {
    match &source.location {
        ThinkingAliasSourceLocation::Oauth { channel, .. } => channel == "codex",
        ThinkingAliasSourceLocation::ConfigModel { section, .. } => matches!(*section, "codex-api-key" | "openai-compatibility"),
    }
}

fn provider_has_unaliased_model(provider: &YamlMap, upstream: &str) -> bool {
    provider.get("models").and_then(Yaml::as_sequence).into_iter().flatten().filter_map(configured_model_identity)
        .any(|(u, c, _)| u.eq_ignore_ascii_case(upstream) && c.eq_ignore_ascii_case(&u) && configured_provider_model_is_enabled(provider, &c))
}

pub fn collect_config_thinking_alias_sources(
    root: &YamlMap, section: &'static str, fallback_provider: &str, kind: &str, protocol: &str,
    available_models: &[AgentModelOption], sources: &mut Vec<ResolvedThinkingAliasSource>,
) -> Result<(), String> {
    let Some(providers) = root.get(section) else { return Ok(()); };
    for (pi, provider) in providers.as_sequence().ok_or_else(|| format!("{section} must be an array"))?.iter().enumerate() {
        let Some(provider) = provider.as_mapping() else { continue };
        if provider.get("disabled") == Some(&Yaml::Bool(true)) { continue; }
        let provider_name = thinking_alias_provider_name(provider, fallback_provider, pi);
        let rev = sha256_bytes(serde_norway::to_string(provider).map_err(|e| format!("Failed to read model source configuration: {e}"))?.as_bytes());
        let Some(models) = provider.get("models") else { continue };
        for (mi, model) in models.as_sequence().ok_or_else(|| format!("{section}.models must be an array"))?.iter().enumerate() {
            let Some((up, cl, display_name)) = configured_model_identity(model) else { continue };
            if !configured_provider_model_is_enabled(provider, &cl) || !thinking_alias_model_is_available(available_models, &cl)
                || (!cl.eq_ignore_ascii_case(&up) && provider_has_unaliased_model(provider, &up))
            { continue; }
            sources.push(ResolvedThinkingAliasSource {
                source: ThinkingAliasSource {
                    id: format!("{section}:{pi}:{mi}:{rev}"), model: cl, display_name,
                    provider: provider_name.clone(), kind: kind.to_string(), protocol: protocol.to_string(),
                    reasoning_levels: configured_model_reasoning_levels(model, protocol),
                },
                location: ThinkingAliasSourceLocation::ConfigModel { section, provider_index: pi, model_index: mi },
            });
        }
    }
    Ok(())
}

pub fn configured_model_reasoning_levels(model: &Yaml, protocol: &str) -> Vec<String> {
    let mut levels: Vec<String> = model.as_mapping().and_then(|m| nested_yaml_value(m, &["thinking", "levels"]))
        .and_then(Yaml::as_sequence).into_iter().flatten().filter_map(yaml_trimmed).map(str::to_ascii_lowercase)
        .fold(Vec::new(), |mut acc, l| { if !acc.contains(&l) { acc.push(l); } acc });
    if levels.is_empty() && matches!(protocol, "codex" | "openai") {
        levels = ["low", "medium", "high", "xhigh", "max"].into_iter().map(str::to_string).collect();
    }
    levels
}

pub fn thinking_alias_provider_name(provider: &YamlMap, fallback: &str, index: usize) -> String {
    yaml_str(provider, "name").or_else(|| yaml_str(provider, "base-url"))
        .map(str::to_string).unwrap_or_else(|| format!("{fallback} {}", index + 1))
}

pub fn configured_model_identity(model: &Yaml) -> Option<(String, String, Option<String>)> {
    if let Some(name) = yaml_trimmed(model) { return Some((name.to_string(), name.to_string(), None)); }
    let map = model.as_mapping()?;
    let name = yaml_str(map, "name")?;
    let alias = yaml_str(map, "alias").unwrap_or(name);
    let display = yaml_str(map, "display-name").or_else(|| yaml_str(map, "display_name")).map(str::to_string);
    Some((name.to_string(), alias.to_string(), display))
}

fn collect_aliases_from_value<T>(
    document: &Yaml,
    config_providers: &[(&str, &str, &str, &str)],
    mut make_entry: impl FnMut(&YamlMap, ModelAliasPosition, String, String, String, String, &str, Option<String>) -> Option<T>,
    sort_key: impl Fn(&T) -> (&str, &str),
) -> Result<Vec<T>, String> {
    let root = yaml_root(document)?;
    let mut entries = Vec::new();
    if let Some(oauth) = root.get("oauth-model-alias") {
        for (ch_key, list) in oauth.as_mapping().ok_or("oauth-model-alias must be a YAML mapping")? {
            let ch = ch_key.as_str().unwrap_or("unknown");
            let (provider, kind, protocol) = oauth_alias_channel_details(ch);
            for (mi, e) in list.as_sequence().ok_or_else(|| format!("oauth-model-alias.{ch} must be an array"))?.iter().enumerate() {
                let Some(m) = e.as_mapping() else { continue };
                let (Some(src), Some(alias)) = (yaml_str(m, "name"), yaml_str(m, "alias")) else { continue };
                let pos = ModelAliasPosition { section: "oauth-model-alias".into(), provider_index: None, model_index: mi };
                if let Some(item) = make_entry(root, pos, src.into(), alias.into(), provider.clone(), kind.clone(), &protocol, Some(ch.into())) {
                    entries.push(item);
                }
            }
        }
    }
    for &(section, fallback, kind, protocol) in config_providers {
        collect_config_entries(root, section, fallback, kind, protocol, &mut entries, &mut make_entry)?;
    }
    entries.sort_by(|l, r| {
        let ((lp, la), (rp, ra)) = (sort_key(l), sort_key(r));
        lp.to_ascii_lowercase().cmp(&rp.to_ascii_lowercase()).then_with(|| la.to_ascii_lowercase().cmp(&ra.to_ascii_lowercase()))
    });
    Ok(entries)
}

fn build_thinking_entry(root: &YamlMap, position: ModelAliasPosition, source_model: String, alias: String, provider: String, kind: String, protocol: &str, oauth_channel: Option<String>) -> Option<ThinkingAliasEntry> {
    let effort = find_thinking_alias_effort(root, &alias, protocol);
    if oauth_channel.is_none() && effort.is_none() && find_speed_alias_service_tier(root, &alias, protocol).is_some() { return None; }
    Some(ThinkingAliasEntry { position, source_model, alias, effort, provider, kind, oauth_channel })
}

fn build_speed_entry(root: &YamlMap, position: ModelAliasPosition, source_model: String, alias: String, provider: String, kind: String, protocol: &str, oauth_channel: Option<String>) -> Option<SpeedAliasEntry> {
    let service_tier = find_speed_alias_service_tier(root, &alias, protocol)?;
    Some(SpeedAliasEntry { position, source_model, alias, service_tier, provider, kind, oauth_channel })
}

pub fn thinking_aliases_from_yaml(content: &str) -> Result<Vec<ThinkingAliasEntry>, String> { thinking_aliases_from_value(&parse_yaml_doc(content)?) }
pub fn thinking_aliases_from_value(document: &Yaml) -> Result<Vec<ThinkingAliasEntry>, String> {
    collect_aliases_from_value(document, &CONFIG_ALIAS_PROVIDERS, build_thinking_entry, |e| (&e.provider, &e.alias))
}
pub fn speed_aliases_from_yaml(content: &str) -> Result<Vec<SpeedAliasEntry>, String> { speed_aliases_from_value(&parse_yaml_doc(content)?) }
pub fn speed_aliases_from_value(document: &Yaml) -> Result<Vec<SpeedAliasEntry>, String> {
    collect_aliases_from_value(document, &CONFIG_ALIAS_PROVIDERS[..2], build_speed_entry, |e| (&e.provider, &e.alias))
}

pub fn collect_config_thinking_alias_entries(root: &YamlMap, section: &str, fallback_provider: &str, kind: &str, protocol: &str, entries: &mut Vec<ThinkingAliasEntry>) -> Result<(), String> {
    collect_config_entries(root, section, fallback_provider, kind, protocol, entries, build_thinking_entry)
}
pub fn collect_config_speed_alias_entries(root: &YamlMap, section: &str, fallback_provider: &str, kind: &str, protocol: &str, entries: &mut Vec<SpeedAliasEntry>) -> Result<(), String> {
    collect_config_entries(root, section, fallback_provider, kind, protocol, entries, build_speed_entry)
}
fn collect_config_entries<T>(
    root: &YamlMap, section: &str, fallback_provider: &str, kind: &str, protocol: &str, entries: &mut Vec<T>,
    mut build: impl FnMut(&YamlMap, ModelAliasPosition, String, String, String, String, &str, Option<String>) -> Option<T>,
) -> Result<(), String> {
    for_each_provider_models(root, section, |pi, p, mi, m| {
        if let Some((src, alias, _)) = configured_model_identity(m).filter(|(s, a, _)| s != a) {
            let pos = ModelAliasPosition { section: section.into(), provider_index: Some(pi), model_index: mi };
            if let Some(e) = build(root, pos, src, alias, thinking_alias_provider_name(p, fallback_provider, pi), kind.into(), protocol, None) { entries.push(e); }
        }
    })
}

fn alias_override_params<'a>(root: &'a YamlMap, alias: &'a str, protocol: &'a str) -> impl Iterator<Item = (&'a YamlMap, bool)> {
    ["override-raw", "override"].into_iter().flat_map(move |section| {
        nested_yaml_value(root, &["payload", section]).and_then(Yaml::as_sequence).into_iter().flatten().rev().filter_map(move |rule| {
            let rule = rule.as_mapping()?;
            let matches = rule.get("models")?.as_sequence()?.iter().any(|m| thinking_payload_model_matches(m, alias, protocol));
            matches.then(|| Some((rule.get("params")?.as_mapping()?, section == "override-raw"))).flatten()
        })
    })
}

fn alias_payload_string(params: &YamlMap, key: &str, raw: bool) -> Option<String> {
    let raw_str = params.get(key)?.as_str()?;
    let decoded;
    let value = if raw { decoded = serde_json::from_str::<serde_json::Value>(raw_str).ok()?; decoded.as_str()? } else { raw_str };
    let value = value.trim().to_ascii_lowercase();
    (!value.is_empty()).then_some(value)
}

pub fn thinking_effort_from_params(params: &YamlMap, protocol: &str, raw: bool) -> Option<String> {
    ALIAS_EFFORT_KEYS[..5].iter().find_map(|k| alias_payload_string(params, k, raw)).or_else(|| {
        match alias_payload_string(params, "thinking.type", raw)?.as_str() {
            "disabled" => Some("none".to_string()),
            "adaptive" if protocol.eq_ignore_ascii_case("claude") => Some("auto".to_string()),
            _ => None,
        }
    })
}

pub fn find_thinking_alias_effort(root: &YamlMap, alias: &str, protocol: &str) -> Option<String> {
    alias_override_params(root, alias, protocol).find_map(|(p, raw)| thinking_effort_from_params(p, protocol, raw))
}
pub fn find_speed_alias_service_tier(root: &YamlMap, alias: &str, protocol: &str) -> Option<String> {
    alias_override_params(root, alias, protocol).find_map(|(p, raw)| alias_payload_string(p, "service_tier", raw))
}
pub fn thinking_payload_model_matches(model: &Yaml, alias: &str, protocol: &str) -> bool {
    thinking_payload_model_name_matches(model, alias)
        && model.as_mapping().and_then(|m| m.get("protocol")).is_none_or(|v| {
            v.as_str().is_some_and(|s| s.trim().is_empty() || s.trim().eq_ignore_ascii_case(protocol))
        })
}
pub fn thinking_payload_model_name_matches(model: &Yaml, alias: &str) -> bool {
    model.as_mapping().and_then(|m| yaml_str(m, "name")).is_some_and(|n| n.eq_ignore_ascii_case(alias))
}

pub fn insert_thinking_effort_params(params: &mut YamlMap, source: &ThinkingAliasSource, effort: &str) -> Result<(), String> {
    let target = match source.kind.as_str() {
        "claude-oauth" | "claude-api" => "claude",
        "aistudio-oauth" | "vertex-oauth" | "gemini-api" | "antigravity-oauth" => "gemini",
        "kimi-oauth" => "kimi",
        "codex-oauth" | "codex-api" | "xai-oauth" => "codex",
        "openai-compatible" => "openai-compatible",
        _ => source.protocol.as_str(),
    };
    match target {
        "claude" if effort.eq_ignore_ascii_case("none") => set_str(params, "thinking.type", "disabled"),
        "claude" => {
            set_str(params, "thinking.type", "adaptive");
            if !effort.eq_ignore_ascii_case("auto") { set_str(params, "output_config.effort", effort); }
        }
        "gemini" | "antigravity" => set_str(params, "generationConfig.thinkingConfig.thinkingLevel", effort),
        "kimi" if effort.eq_ignore_ascii_case("none") => set_str(params, "thinking.type", "disabled"),
        "kimi" => { set_str(params, "thinking.type", "enabled"); set_str(params, "thinking.effort", effort); }
        "codex" => set_str(params, "reasoning.effort", effort),
        "openai-compatible" => {
            set_str(params, "reasoning_effort", effort);
            if source.model.to_ascii_lowercase().starts_with("deepseek") { set_str(params, "thinking.type", "enabled"); }
        }
        "openai" => set_str(params, "reasoning_effort", effort),
        protocol => return Err(format!("Forcing a reasoning effort override is not yet supported for {protocol} sources")),
    }
    Ok(())
}

pub fn validate_alias_service_tier(tier: Option<&str>) -> Result<(), String> {
    if tier.is_some_and(|t| !matches!(t, "priority" | "ultrafast")) {
        return Err("Unsupported service tier; choose priority or ultrafast".to_string());
    }
    Ok(())
}

fn add_model_alias_core(content: &str, source: &ResolvedThinkingAliasSource, alias: &str, effort: &str, service_tier: Option<&str>, display_suffix: Option<&str>) -> Result<String, String> {
    validate_alias_service_tier(service_tier)?;
    if service_tier.is_some() && !alias_source_supports_fast(source) {
        return Err("Fast supports only OpenAI-compatible API, Codex API, or Codex OAuth model sources".to_string());
    }
    edit_yaml_doc(content, |root| {
        let sharing = configured_model_alias_exists(root, alias);
        match &source.location {
            ThinkingAliasSourceLocation::Oauth { channel, force_mapping } =>
                append_oauth_model_alias(root, channel, &source.source.model, alias, *force_mapping)?,
            ThinkingAliasSourceLocation::ConfigModel { section, provider_index, model_index } =>
                append_config_model_alias(root, section, *provider_index, *model_index, &source.source.model, alias, display_suffix)?,
        }
        if !sharing { remove_alias_payload_options(root, alias, &AliasPayloadScope::for_protocol(&source.source.protocol))?; }
        if !effort.is_empty() {
            let mut params = YamlMap::new();
            insert_thinking_effort_params(&mut params, &source.source, effort)?;
            append_alias_payload_override(root, alias, &source.source.protocol, params)?;
        }
        if let Some(tier) = service_tier {
            let mut params = YamlMap::new();
            set_str(&mut params, "service_tier", tier);
            append_alias_payload_override(root, alias, &source.source.protocol, params)?;
        }
        sync_codex_compact_tier(root, alias);
        Ok(true)
    })
}

#[doc(hidden)]
pub fn add_model_alias_to_yaml(content: &str, source: &ResolvedThinkingAliasSource, alias: &str, effort: &str, fast: bool) -> Result<String, String> {
    add_model_alias_with_tier_to_yaml(content, source, alias, effort, fast.then_some("priority"))
}
pub fn add_model_alias_with_tier_to_yaml(content: &str, source: &ResolvedThinkingAliasSource, alias: &str, effort: &str, service_tier: Option<&str>) -> Result<String, String> {
    add_model_alias_core(content, source, alias, effort, service_tier, (!effort.is_empty()).then_some(effort))
}
pub fn add_speed_alias_to_yaml(content: &str, source: &ResolvedThinkingAliasSource, alias: &str) -> Result<String, String> {
    add_model_alias_core(content, source, alias, "", Some("priority"), Some("Fast"))
}

pub fn append_alias_payload_override(root: &mut YamlMap, alias: &str, protocol: &str, params: YamlMap) -> Result<(), String> {
    if params.is_empty() { return Ok(()); }
    let payload = ensure_map_mut(root, "payload", "payload must be a YAML mapping")?;
    let rules = ensure_seq_mut(payload, "override", "payload.override must be an array")?;
    let mut model = YamlMap::new();
    set_str(&mut model, "name", alias);
    set_str(&mut model, "protocol", protocol);
    let mut rule = YamlMap::new();
    rule.insert(yaml_key("models"), Yaml::Sequence(vec![Yaml::Mapping(model)]));
    rule.insert(yaml_key("params"), Yaml::Mapping(params));
    rules.push(Yaml::Mapping(rule));
    Ok(())
}

fn append_oauth_model_alias_with_display(root: &mut YamlMap, channel: &str, source_model: &str, alias: &str, force_mapping: bool, display_name: Option<&str>) -> Result<(), String> {
    let list = ensure_oauth_channel_models_mut(root, channel)?;
    let mut entry = YamlMap::new();
    set_str(&mut entry, "name", source_model);
    set_str(&mut entry, "alias", alias);
    entry.insert(yaml_key("fork"), Yaml::Bool(true));
    if force_mapping { entry.insert(yaml_key("force-mapping"), Yaml::Bool(true)); }
    if let Some(display) = display_name { set_str(&mut entry, "display-name", display); }
    list.push(Yaml::Mapping(entry));
    Ok(())
}

pub fn append_oauth_model_alias(root: &mut YamlMap, channel: &str, source_model: &str, alias: &str, force_mapping: bool) -> Result<(), String> {
    append_oauth_model_alias_with_display(root, channel, source_model, alias, force_mapping, None)
}

fn append_config_model_alias(root: &mut YamlMap, section: &str, provider_index: usize, model_index: usize, expected_model: &str, alias: &str, display_suffix: Option<&str>) -> Result<(), String> {
    let provider = root.get_mut(section).and_then(Yaml::as_sequence_mut).ok_or_else(|| format!("{section} must be an array"))?
        .get_mut(provider_index).and_then(Yaml::as_mapping_mut).ok_or("Model provider changed. Refresh and try again")?;
    let models = provider.get_mut("models").and_then(Yaml::as_sequence_mut).ok_or_else(|| format!("{section}.models must be an array"))?;
    let source = models.get(model_index).cloned().ok_or("Source model changed. Refresh and try again")?;
    let (_, current_model, _) = configured_model_identity(&source).ok_or("Invalid source model configuration format")?;
    if !current_model.eq_ignore_ascii_case(expected_model) { return Err("Source model changed. Refresh and try again".to_string()); }
    let mut alias_model = source.as_mapping().cloned().unwrap_or_else(|| {
        let mut m = YamlMap::new();
        if let Some(name) = source.as_str() { set_str(&mut m, "name", name); }
        m
    });
    set_str(&mut alias_model, "alias", alias);
    if let (Some(suffix), Some(display)) = (display_suffix, alias_model.get("display-name").and_then(Yaml::as_str).map(str::to_string)) {
        set_str(&mut alias_model, "display-name", format!("{display} ({suffix})"));
    }
    models.push(Yaml::Mapping(alias_model));
    Ok(())
}

pub fn append_config_thinking_alias(root: &mut YamlMap, section: &str, provider_index: usize, model_index: usize, expected_model: &str, alias: &str, effort: &str) -> Result<(), String> {
    append_config_model_alias(root, section, provider_index, model_index, expected_model, alias, (!effort.is_empty()).then_some(effort))
}
pub fn append_config_speed_alias(root: &mut YamlMap, section: &str, provider_index: usize, model_index: usize, expected_model: &str, alias: &str) -> Result<(), String> {
    append_config_model_alias(root, section, provider_index, model_index, expected_model, alias, Some("Fast"))
}

fn remove_alias_from_yaml_inner(content: &str, alias: &str, oauth_channel: Option<&str>, speed_only: bool) -> Result<String, String> {
    edit_yaml_doc(content, |root| {
        let mut removed = remove_oauth_model_alias(root, alias, oauth_channel)?;
        if oauth_channel.is_none() {
            let providers = if speed_only { &CONFIG_ALIAS_PROVIDERS[..2] } else { &CONFIG_ALIAS_PROVIDERS[..] };
            for &(section, _, _, protocol) in providers {
                removed |= if speed_only { remove_config_speed_alias(root, section, protocol, alias)? } else { remove_config_model_alias(root, section, alias)? };
            }
        }
        if !removed { return Err(format!("Alias model {alias} does not exist. Refresh and try again")); }
        let scope = AliasPayloadScope::after_removal(root, alias, oauth_channel);
        remove_alias_payload_options(root, alias, &scope)?;
        Ok(true)
    })
}

#[cfg(test)]
pub fn remove_thinking_alias_from_yaml(content: &str, alias: &str) -> Result<String, String> { remove_thinking_alias_from_yaml_for_channel(content, alias, None) }
pub fn remove_thinking_alias_from_yaml_for_channel(content: &str, alias: &str, oauth_channel: Option<&str>) -> Result<String, String> { remove_alias_from_yaml_inner(content, alias, oauth_channel, false) }
#[cfg(test)]
pub fn remove_speed_alias_from_yaml(content: &str, alias: &str) -> Result<String, String> { remove_speed_alias_from_yaml_for_channel(content, alias, None) }
pub fn remove_speed_alias_from_yaml_for_channel(content: &str, alias: &str, oauth_channel: Option<&str>) -> Result<String, String> { remove_alias_from_yaml_inner(content, alias, oauth_channel, true) }

fn oauth_entry_matches_alias(entry: &Yaml, alias: &str) -> bool {
    entry.as_mapping().and_then(|m| yaml_str(m, "alias")).is_some_and(|v| v.eq_ignore_ascii_case(alias))
}
pub fn remove_oauth_model_alias(root: &mut YamlMap, alias: &str, target_channel: Option<&str>) -> Result<bool, String> {
    retain_oauth_model_aliases(root, target_channel, false, |e| oauth_entry_matches_alias(e, alias))
}
pub fn configured_model_alias_exists(root: &YamlMap, alias: &str) -> bool {
    iter_oauth_channels(root).any(|(_, entries)| entries.iter().any(|e| oauth_entry_matches_alias(e, alias)))
        || MODEL_ALIAS_CONFIG_SECTIONS.into_iter().flat_map(|s| iter_section_models(root, s))
            .filter_map(configured_model_identity).any(|(_, id, _)| id.eq_ignore_ascii_case(alias))
}
pub fn remove_config_model_alias(root: &mut YamlMap, section: &str, alias: &str) -> Result<bool, String> {
    retain_provider_models(root, section, |m| !configured_model_identity(m).is_some_and(|(s, a, _)| s != a && a.eq_ignore_ascii_case(alias)))
}
pub fn remove_config_speed_alias(root: &mut YamlMap, section: &str, protocol: &str, alias: &str) -> Result<bool, String> {
    if find_speed_alias_service_tier(root, alias, protocol).is_none() { return Ok(false); }
    remove_config_model_alias(root, section, alias)
}

pub struct AliasPayloadScope { protocol: Option<String>, preserved_protocols: BTreeSet<String> }

impl AliasPayloadScope {
    fn for_protocol(protocol: &str) -> Self { Self { protocol: Some(protocol.to_string()), preserved_protocols: BTreeSet::new() } }

    pub fn after_removal(root: &YamlMap, alias: &str, channel: Option<&str>) -> Self {
        let mut preserved_protocols = BTreeSet::new();
        for (ch, entries) in iter_oauth_channels(root) {
            if entries.iter().any(|e| oauth_entry_matches_alias(e, alias)) {
                preserved_protocols.insert(oauth_alias_channel_details(ch).2);
            }
        }
        for (section, _, _, protocol) in CONFIG_ALIAS_PROVIDERS {
            if iter_section_models(root, section).filter_map(configured_model_identity).any(|(_, n, _)| n.eq_ignore_ascii_case(alias)) {
                preserved_protocols.insert(protocol.to_string());
            }
        }
        Self { protocol: channel.map(|c| oauth_alias_channel_details(c).2), preserved_protocols }
    }

    pub fn matches(&self, model: &Yaml, alias: &str) -> bool {
        if !thinking_payload_model_name_matches(model, alias) { return false; }
        match model.as_mapping().and_then(|m| yaml_str(m, "protocol")) {
            Some(p) => self.protocol.as_ref().is_none_or(|t| t.eq_ignore_ascii_case(p))
                && !self.preserved_protocols.iter().any(|e| e.eq_ignore_ascii_case(p)),
            None => self.preserved_protocols.is_empty(),
        }
    }
}

pub fn remove_alias_payload_options(root: &mut YamlMap, alias: &str, scope: &AliasPayloadScope) -> Result<(), String> {
    detach_codex_compact_tier(root, alias);
    rewrite_payload_sections(root, &["override", "override-raw"], |section, rule, next| {
        let Some(mapping) = rule.as_mapping() else { next.push(rule.clone()); return Ok(()); };
        let Some(params) = mapping.get("params").and_then(Yaml::as_mapping) else { next.push(rule.clone()); return Ok(()); };
        let mut retained = params.clone();
        for key in ALIAS_EFFORT_KEYS.iter().copied().chain(["service_tier"]) { retained.remove(key); }
        let Some(models) = (retained != *params).then(|| mapping.get("models")).flatten() else { next.push(rule.clone()); return Ok(()); };
        let models = models.as_sequence().ok_or_else(|| format!("payload.{section}.models must be an array"))?;
        let (target, others): (Vec<_>, Vec<_>) = models.iter().cloned().partition(|m| scope.matches(m, alias));
        if target.is_empty() { next.push(rule.clone()); return Ok(()); }
        if !others.is_empty() {
            let mut shared = mapping.clone();
            shared.insert(yaml_key("models"), Yaml::Sequence(others));
            next.push(Yaml::Mapping(shared));
        }
        if !retained.is_empty() {
            let mut kept = mapping.clone();
            kept.insert(yaml_key("models"), Yaml::Sequence(target));
            kept.insert(yaml_key("params"), Yaml::Mapping(retained));
            next.push(Yaml::Mapping(kept));
        }
        Ok(())
    })?;
    sync_codex_compact_tier(root, alias);
    Ok(())
}

fn split_trailing_undocumentable_yaml(content: &str) -> Option<(usize, &str)> {
    const MARKER: &str = "Content after the document could not be parsed";
    let parse = yaml_edit::Parse::parse_yaml(content);
    let stray = parse.positioned_errors().iter().find(|e| e.message.contains(MARKER))?;
    let mut offset = stray.range.start as usize;
    while offset > 0 && content.as_bytes()[offset - 1] != b'\n' { offset -= 1; }
    if offset == 0 || !content.is_char_boundary(offset) { return None; }
    let (head, tail) = content.split_at(offset);
    (!tail.trim().is_empty() && serde_norway::from_str::<Yaml>(head).is_ok()).then_some((offset, tail))
}

pub fn render_updated_core_yaml(content: &str, updated: Yaml) -> Result<String, String> {
    let (content, trailing) = split_trailing_undocumentable_yaml(content).map(|(o, t)| (&content[..o], t)).unwrap_or((content, ""));
    Ok(format!("{}{trailing}", render_updated_core_yaml_document(content, updated)?))
}

fn render_updated_core_yaml_document(content: &str, updated: Yaml) -> Result<String, String> {
    let mut original = parse_yaml_doc(content)?;
    let mut prepared = normalize_nested_yaml_comment_indentation(content);
    let (file, root) = parse_yaml_edit_root(&prepared)?;
    if remove_deleted_yaml_mapping_values(&root, &original, &updated)? {
        prepared = file.to_string();
        original = serde_norway::from_str(&prepared).map_err(|e| format!("Failed to parse editable kernel configuration: {e}"))?;
    }
    if original.is_null() && updated.as_mapping().is_some_and(YamlMap::is_empty) {
        prepared.push_str("{}\n");
        original = Yaml::Mapping(YamlMap::new());
    }
    let rendered = render_yaml_value_changes(&prepared, &original, &updated)?;
    let rendered = expand_top_level_flow_style_collections(&rendered, &updated)?;
    let rendered = indent_indentationless_yaml_sequences(&rendered);
    let validated: Yaml = serde_norway::from_str(&rendered).map_err(|e| format!("Failed to validate updated kernel configuration: {e}"))?;
    if validated != updated {
        let path = first_yaml_mismatch_path(&updated, &validated, &mut Vec::new()).unwrap_or_else(|| "<unknown>".to_string());
        return Err(format!("Updated kernel configuration does not match the expected value (path: {path}); write rejected"));
    }
    Ok(rendered)
}

fn remove_deleted_yaml_mapping_values(mapping: &yaml_edit::Mapping, original: &Yaml, updated: &Yaml) -> Result<bool, String> {
    let (Some(original), Some(updated)) = (original.as_mapping(), updated.as_mapping()) else { return Ok(false); };
    let mut removed = false;
    for (key, orig_val) in original {
        let name = key.as_str().ok_or("Kernel configuration mapping keys must be strings")?;
        if let Some(upd_val) = updated.get(key) {
            if let Some(child) = mapping.get(name).and_then(|n| n.as_mapping().cloned()) {
                removed |= remove_deleted_yaml_mapping_values(&child, orig_val, upd_val)?;
            }
        } else {
            mapping.remove(name);
            removed = true;
        }
    }
    Ok(removed)
}

pub fn expand_top_level_flow_style_collections(content: &str, document: &Yaml) -> Result<String, String> {
    let mut rendered = content.to_string();
    for (key, value) in yaml_root(document)? {
        let Some(key) = key.as_str() else { continue };
        let non_empty = matches!(value, Yaml::Mapping(m) if !m.is_empty()) || matches!(value, Yaml::Sequence(s) if !s.is_empty());
        if !non_empty || !top_level_yaml_entry_uses_flow_style(&rendered, key) { continue; }
        let block = serde_norway::to_string(&Yaml::Mapping(YamlMap::from_iter([(yaml_key(key), value.clone())])))
            .map_err(|e| format!("Failed to format kernel YAML configuration: {e}"))?;
        rendered = replace_top_level_yaml_block(&rendered, key, &block);
    }
    Ok(rendered)
}

pub fn top_level_yaml_entry_uses_flow_style(content: &str, key: &str) -> bool {
    let prefix = format!("{key}:");
    yaml_line_ranges(content).into_iter().any(|range| {
        let line = yaml_line_content(content, range);
        !line.chars().next().is_some_and(char::is_whitespace)
            && line.strip_prefix(&prefix).map(str::trim_start).is_some_and(|v| v.starts_with(['[', '{']))
    })
}

pub fn indent_indentationless_yaml_sequences(content: &str) -> String {
    fn trim_eol(s: &str) -> &str { s.trim_end_matches(['\r', '\n']) }
    let mut lines: Vec<String> = content.split_inclusive('\n').map(str::to_string).collect();
    if !content.is_empty() && !content.ends_with('\n') && lines.is_empty() { lines.push(content.to_string()); }
    for key_index in 0..lines.len() {
        let key_line = trim_eol(&lines[key_index]);
        let key_trimmed = key_line.trim_start_matches(' ');
        if key_trimmed.is_empty() || key_trimmed.starts_with(['#', '-']) || !key_trimmed.ends_with(':') { continue; }
        let parent_indent = key_line.len() - key_trimmed.len();
        let Some(first_item) = ((key_index + 1)..lines.len()).find(|&i| { let t = trim_eol(&lines[i]).trim(); !t.is_empty() && !t.starts_with('#') }) else { continue };
        let first_line = trim_eol(&lines[first_item]);
        let first_trimmed = first_line.trim_start_matches(' ');
        if first_line.len() - first_trimmed.len() != parent_indent || !is_indentationless_yaml_sequence_item(first_trimmed) { continue; }
        let mut end = first_item;
        while end < lines.len() {
            let line = trim_eol(&lines[end]);
            let trimmed = line.trim_start_matches(' ');
            if !trimmed.is_empty() {
                let indent = line.len() - trimmed.len();
                if indent < parent_indent || (indent == parent_indent && !is_indentationless_yaml_sequence_item(trimmed)) { break; }
            }
            end += 1;
        }
        for line in &mut lines[first_item..end] { if !line.trim().is_empty() { line.insert_str(0, "  "); } }
    }
    lines.concat()
}

pub fn truncate_for_error(value: &str) -> String {
    const LIMIT: usize = 240;
    let trimmed = value.trim();
    if trimmed.chars().count() <= LIMIT { return trimmed.to_string(); }
    format!("{}…", trimmed.chars().take(LIMIT).collect::<String>())
}

pub fn open_external_url_inner(app: &crate::runtime::AppHandle, url: &str) -> Result<(), String> {
    let url = url.trim();
    if url.is_empty() { return Err("Link is empty".to_string()); }
    if !(url.starts_with("http://") || url.starts_with("https://")) { return Err("Only http/https links can be opened".to_string()); }
    app.host().open_url(url, None).map(|_| ())
}
