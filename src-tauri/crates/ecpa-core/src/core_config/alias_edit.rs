use super::aliases::{
    edit_yaml_doc, ensure_oauth_channel_models_mut, for_each_provider_models,
    oauth_channel_models_mut, parse_yaml_doc, provider_models, provider_models_mut,
    rewrite_payload_sections, set_str, yaml_root, yaml_root_mut, yaml_str,
    detach_codex_compact_tier, sync_codex_compact_tier,
};
use super::*;
use serde_norway::{Mapping as YamlMap, Value as Yaml};

struct EditableModelAlias { source: ResolvedThinkingAliasSource, value: Yaml, model_index: usize }

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelAliasEditContext {
    pub source: ThinkingAliasSource,
    pub effort: Option<String>,
    pub fast: bool,
    pub service_tier: Option<String>,
}

pub fn model_alias_config_revision(content: &str) -> Result<String, String> {
    let mut value = serde_json::to_value(parse_yaml_doc(content)?).map_err(|e| e.to_string())?;
    let root = value.as_object_mut().ok_or("Kernel configuration root must be a YAML mapping")?;
    if root.get("oauth-model-alias").and_then(serde_json::Value::as_object).is_some_and(|a| a.is_empty()) {
        root.remove("oauth-model-alias");
    }
    value.sort_all_objects();
    Ok(sha256_bytes(serde_json::to_string(&value).map_err(|e| e.to_string())?.as_bytes()))
}

#[cfg(test)]
pub fn model_alias_edit_context(content: &str, alias: &str, definitions: &[OAuthModelDefinitions]) -> Result<ModelAliasEditContext, String> {
    model_alias_edit_context_for_mapping(content, alias, definitions, None)
}

pub fn model_alias_edit_context_for_mapping(
    content: &str, alias: &str, definitions: &[OAuthModelDefinitions], entry: Option<&ThinkingAliasEntry>,
) -> Result<ModelAliasEditContext, String> {
    let source = resolve_model_alias_edit_source_for_mapping(content, alias, definitions, entry)?.source;
    let doc = serde_norway::from_str::<Yaml>(content).map_err(|e| e.to_string())?;
    let root = yaml_root(&doc)?;
    let service_tier = find_speed_alias_service_tier(root, alias, &source.protocol);
    Ok(ModelAliasEditContext {
        effort: find_thinking_alias_effort(root, alias, &source.protocol),
        fast: service_tier.as_deref() == Some("priority"),
        service_tier,
        source,
    })
}

pub fn model_alias_edit_source_id(alias: &str) -> String { format!("alias-edit:{}", alias.to_ascii_lowercase()) }

fn editable_entry(
    alias: &str, model: &Yaml, upstream: String, display_name: Option<String>,
    provider: String, kind: String, protocol: String, reasoning_levels: Vec<String>,
    location: ThinkingAliasSourceLocation, model_index: usize,
) -> EditableModelAlias {
    EditableModelAlias {
        source: ResolvedThinkingAliasSource {
            source: ThinkingAliasSource { id: model_alias_edit_source_id(alias), model: upstream, display_name, provider, kind, protocol, reasoning_levels },
            location,
        },
        value: model.clone(),
        model_index,
    }
}

fn editable_model_alias_for_mapping(root: &YamlMap, alias: &str, entry: Option<&ThinkingAliasEntry>) -> Result<EditableModelAlias, String> {
    if let Some(entry) = entry {
        let pos = &entry.position;
        let (models, location, provider, kind, protocol) = if pos.section == "oauth-model-alias" {
            let channel = entry.oauth_channel.as_deref().ok_or("Unknown OAuth alias channel")?;
            let (provider, kind, protocol) = oauth_alias_channel_details(channel);
            let loc = ThinkingAliasSourceLocation::Oauth { channel: channel.into(), force_mapping: oauth_alias_force_mapping(root, channel) };
            (root.get("oauth-model-alias").and_then(|c| c.get(channel)), loc, provider, kind, protocol)
        } else {
            let (section, fallback, kind, protocol) = CONFIG_ALIAS_PROVIDERS.into_iter().find(|(s, ..)| *s == pos.section).ok_or("Unknown model alias section")?;
            let pi = pos.provider_index.ok_or("Missing alias provider position")?;
            let pmap = root.get(section).and_then(Yaml::as_sequence).and_then(|p| p.get(pi)).and_then(Yaml::as_mapping).ok_or("Alias provider no longer exists")?;
            let loc = ThinkingAliasSourceLocation::ConfigModel { section, provider_index: pi, model_index: pos.model_index };
            (pmap.get("models"), loc, thinking_alias_provider_name(pmap, fallback, pi), kind.into(), protocol.into())
        };
        let list = models.and_then(Yaml::as_sequence).ok_or("Alias model list no longer exists")?;
        let matches = |m: &Yaml| configured_model_identity(m).is_some_and(|(u, c, _)| u == entry.source_model && c == entry.alias);
        let mi = if list.get(pos.model_index).is_some_and(matches) { pos.model_index } else {
            list.iter().position(matches).ok_or("Alias row moved or changed. Refresh the list and select it again")?
        };
        let model = &list[mi];
        let location = match location {
            ThinkingAliasSourceLocation::ConfigModel { section, provider_index, .. } => ThinkingAliasSourceLocation::ConfigModel { section, provider_index, model_index: mi },
            other => other,
        };
        let (up, _, disp) = configured_model_identity(model).ok_or("Invalid model alias record")?;
        let levels = configured_model_reasoning_levels(model, &protocol);
        return Ok(editable_entry(alias, model, up, disp, provider, kind, protocol, levels, location, mi));
    }

    let (mut matches, mut matching_names) = (Vec::new(), 0usize);
    for (section, fallback, kind, protocol) in CONFIG_ALIAS_PROVIDERS {
        for_each_provider_models(root, section, |pi, pmap, mi, model| {
            let Some((up, cl, disp)) = configured_model_identity(model) else { return };
            if !cl.eq_ignore_ascii_case(alias) { return; }
            matching_names += 1;
            if up == cl { return; }
            let loc = ThinkingAliasSourceLocation::ConfigModel { section, provider_index: pi, model_index: mi };
            matches.push(editable_entry(alias, model, up, disp, thinking_alias_provider_name(pmap, fallback, pi), kind.into(), protocol.into(), configured_model_reasoning_levels(model, protocol), loc, mi));
        })?;
    }
    if let Some(channels) = root.get("oauth-model-alias") {
        for (ch_name, models) in channels.as_mapping().ok_or("oauth-model-alias must be a YAML mapping")? {
            for (mi, model) in models.as_sequence().ok_or("oauth-model-alias channel configuration must be an array")?.iter().enumerate() {
                let Some((up, cl, disp)) = configured_model_identity(model) else { continue };
                if !cl.eq_ignore_ascii_case(alias) { continue; }
                matching_names += 1;
                if up == cl { continue; }
                let ch = ch_name.as_str().ok_or("Editing model aliases for this OAuth channel is not supported yet")?;
                let (provider, kind, protocol) = oauth_alias_channel_details(ch);
                let loc = ThinkingAliasSourceLocation::Oauth { channel: ch.into(), force_mapping: oauth_alias_force_mapping(root, ch) };
                matches.push(editable_entry(alias, model, up, disp, provider, kind, protocol, Vec::new(), loc, mi));
            }
        }
    }
    if matching_names != 1 || matches.len() != 1 {
        return Err("Alias does not exist or has multiple mappings with the same name. Refresh, check the configuration, and try again".to_string());
    }
    Ok(matches.remove(0))
}

#[doc(hidden)]
pub fn resolve_model_alias_edit_source(content: &str, alias: &str, definitions: &[OAuthModelDefinitions]) -> Result<ResolvedThinkingAliasSource, String> {
    resolve_model_alias_edit_source_for_mapping(content, alias, definitions, None)
}

pub fn resolve_model_alias_edit_source_for_mapping(
    content: &str, alias: &str, definitions: &[OAuthModelDefinitions], entry: Option<&ThinkingAliasEntry>,
) -> Result<ResolvedThinkingAliasSource, String> {
    let doc = parse_yaml_doc(content)?;
    let root = yaml_root(&doc)?;
    let mut source = editable_model_alias_for_mapping(root, alias, entry)?.source;
    if let ThinkingAliasSourceLocation::Oauth { channel, .. } = &source.location {
        if let Some(m) = definitions.iter()
            .filter(|s| &s.channel == channel && oauth_alias_channel(channel).map(|d| d.supports_reasoning).unwrap_or(true))
            .flat_map(|s| &s.models).find(|m| m.id.eq_ignore_ascii_case(&source.source.model))
        {
            source.source.reasoning_levels = m.reasoning_levels.clone();
        }
    }
    if let Some(effort) = find_thinking_alias_effort(root, alias, &source.source.protocol) {
        if !source.source.reasoning_levels.contains(&effort) { source.source.reasoning_levels.push(effort); }
    }
    Ok(source)
}

#[doc(hidden)]
pub fn edit_model_alias_in_yaml(content: &str, original_alias: &str, source: &ResolvedThinkingAliasSource, alias: &str, effort: &str, fast: bool) -> Result<String, String> {
    edit_model_alias_in_yaml_for_mapping(content, original_alias, source, alias, effort, fast, None)
}
#[doc(hidden)]
pub fn edit_model_alias_in_yaml_for_mapping(content: &str, original_alias: &str, source: &ResolvedThinkingAliasSource, alias: &str, effort: &str, fast: bool, entry: Option<&ThinkingAliasEntry>) -> Result<String, String> {
    edit_model_alias_with_tier_in_yaml_for_mapping(content, original_alias, source, alias, effort, fast.then_some("priority"), entry)
}

pub fn edit_model_alias_with_tier_in_yaml_for_mapping(
    content: &str, original_alias: &str, source: &ResolvedThinkingAliasSource,
    alias: &str, effort: &str, service_tier: Option<&str>, entry: Option<&ThinkingAliasEntry>,
) -> Result<String, String> {
    validate_alias_service_tier(service_tier)?;
    if service_tier.is_some() && !alias_source_supports_fast(source) {
        return Err("Fast supports only OpenAI-compatible API, Codex API, or Codex OAuth model sources".to_string());
    }
    edit_yaml_doc(content, |root| {
        let original = editable_model_alias_for_mapping(root, original_alias, entry)?;
        let mut replacement = match &source.location {
            ThinkingAliasSourceLocation::ConfigModel { section, provider_index, model_index } => {
                let model = provider_models(root, section, *provider_index).and_then(|m| m.get(*model_index))
                    .ok_or("Source model configuration changed. Refresh and try again")?;
                let (up, _, _) = configured_model_identity(model).ok_or("Invalid source model configuration format")?;
                let same = matches!(&original.source.location, ThinkingAliasSourceLocation::ConfigModel { section: os, provider_index: op, .. } if os == section && op == provider_index)
                    && original.source.source.model == up;
                let mut map = if same { original.value.as_mapping() } else { model.as_mapping() }.cloned().unwrap_or_default();
                set_str(&mut map, "name", up);
                map
            }
            ThinkingAliasSourceLocation::Oauth { channel, force_mapping } => {
                let same = matches!(&original.source.location, ThinkingAliasSourceLocation::Oauth { channel: oc, .. } if oc == channel);
                let mut map = if same { original.value.as_mapping().cloned().unwrap_or_default() } else { YamlMap::new() };
                set_str(&mut map, "name", &source.source.model);
                if !same {
                    map.insert(yaml_key("fork"), Yaml::Bool(true));
                    if *force_mapping { map.insert(yaml_key("force-mapping"), Yaml::Bool(true)); }
                }
                map
            }
        };
        set_str(&mut replacement, "alias", alias);
        let same_group = match (&original.source.location, &source.location) {
            (ThinkingAliasSourceLocation::ConfigModel { section: a, provider_index: ai, .. }, ThinkingAliasSourceLocation::ConfigModel { section: b, provider_index: bi, .. }) => a == b && ai == bi,
            (ThinkingAliasSourceLocation::Oauth { channel: a, .. }, ThinkingAliasSourceLocation::Oauth { channel: b, .. }) => a == b,
            _ => false,
        };
        let orig_proto = &original.source.source.protocol;
        let payload_edit = AliasPayloadEdit {
            source: &source.source, effort, service_tier,
            change_effort: find_thinking_alias_effort(root, original_alias, orig_proto).as_deref().unwrap_or("") != effort,
            change_fast: find_speed_alias_service_tier(root, original_alias, orig_proto).as_deref().filter(|t| matches!(*t, "priority" | "ultrafast")) != service_tier,
        };
        if same_group && original.value.as_mapping() == Some(&replacement) && orig_proto == &source.source.protocol && !payload_edit.change_effort && !payload_edit.change_fast {
            return Ok(source.source.kind == "codex-oauth" && service_tier.is_some() && sync_codex_compact_tier(root, alias));
        }
        if !same_group { remove_editable_model_alias(root, &original)?; }
        let models = match &source.location {
            ThinkingAliasSourceLocation::ConfigModel { section, provider_index, .. } => provider_models_mut(root, section, *provider_index).ok_or("Model provider changed. Refresh and try again")?,
            ThinkingAliasSourceLocation::Oauth { channel, .. } => ensure_oauth_channel_models_mut(root, channel)?,
        };
        if same_group {
            *models.get_mut(original.model_index).ok_or("Original alias changed. Refresh and try again")? = Yaml::Mapping(replacement);
        } else {
            models.push(Yaml::Mapping(replacement));
        }
        if orig_proto == "codex" { detach_codex_compact_tier(root, original_alias); }
        edit_alias_payload(root, original_alias, orig_proto, alias, &payload_edit)?;
        if original_alias != alias { sync_codex_compact_tier(root, original_alias); }
        sync_codex_compact_tier(root, alias);
        Ok(true)
    })
}

fn remove_editable_model_alias(root: &mut YamlMap, original: &EditableModelAlias) -> Result<(), String> {
    let models = match &original.source.location {
        ThinkingAliasSourceLocation::ConfigModel { section, provider_index, .. } => provider_models_mut(root, section, *provider_index),
        ThinkingAliasSourceLocation::Oauth { channel, .. } => oauth_channel_models_mut(root, channel),
    }.ok_or("Original alias changed. Refresh and try again")?;
    if original.model_index >= models.len() { return Err("Original alias changed. Refresh and try again".to_string()); }
    models.remove(original.model_index);
    Ok(())
}

pub fn remove_model_alias_mapping_from_yaml(content: &str, alias: &str, entry: &ThinkingAliasEntry) -> Result<String, String> {
    let mut updated: Yaml = serde_norway::from_str(content).map_err(|e| e.to_string())?;
    let root = yaml_root_mut(&mut updated)?;
    let original = editable_model_alias_for_mapping(root, alias, Some(entry))?;
    remove_editable_model_alias(root, &original)?;
    let scope = AliasPayloadScope::after_removal(root, alias, None);
    remove_alias_payload_options(root, alias, &scope)?;
    render_updated_core_yaml(content, updated)
}

pub const ALIAS_EFFORT_KEYS: &[&str] = &[
    "reasoning.effort", "reasoning_effort", "output_config.effort",
    "generationConfig.thinkingConfig.thinkingLevel", "thinking.effort", "thinking.type",
];

struct AliasPayloadEdit<'a> { source: &'a ThinkingAliasSource, effort: &'a str, service_tier: Option<&'a str>, change_effort: bool, change_fast: bool }

fn insert_alias_edit_params(params: &mut YamlMap, replacement: YamlMap, raw: bool) -> Result<(), String> {
    for (k, v) in replacement {
        params.insert(k, if raw { Yaml::String(serde_json::to_string(&v).map_err(|e| e.to_string())?) } else { v });
    }
    Ok(())
}

fn edit_alias_payload(root: &mut YamlMap, original_alias: &str, original_protocol: &str, alias: &str, edit: &AliasPayloadEdit<'_>) -> Result<(), String> {
    let protocol = &edit.source.protocol;
    let remaining = AliasPayloadScope::after_removal(root, original_alias, None);
    let (mut found_effort, mut found_fast) = (false, false);
    rewrite_payload_sections(root, &["default", "default-raw", "override", "override-raw", "filter"], |section, rule, result| {
        let Some(mapping) = rule.as_mapping() else { result.push(rule.clone()); return Ok(()); };
        let Some(models) = mapping.get("models") else { result.push(rule.clone()); return Ok(()); };
        let (mut target, mut others): (Vec<_>, Vec<_>) = models.as_sequence().ok_or("payload.models must be an array")?.iter().cloned()
            .partition(|m| thinking_payload_model_matches(m, original_alias, original_protocol));
        if target.is_empty() { result.push(rule.clone()); return Ok(()); }
        let retained: Vec<_> = if original_alias != alias || original_protocol != protocol {
            target.iter().filter(|m| !remaining.matches(m, original_alias)).cloned().collect()
        } else { Vec::new() };
        others.extend(retained.iter().cloned());
        for model in &mut target {
            let model = model.as_mapping_mut().ok_or("payload.models entries must be mappings")?;
            set_str(model, "name", alias);
            if (!retained.is_empty() && original_protocol != protocol) || yaml_str(model, "protocol").is_some() { set_str(model, "protocol", protocol); }
        }
        let mut edited = mapping.clone();
        edited.insert(yaml_key("models"), Yaml::Sequence(target));
        let mut remove_target = false;
        if matches!(section, "override" | "override-raw") {
            if let Some(params) = edited.get_mut("params") {
                let params = params.as_mapping_mut().ok_or("payload.override.params must be a mapping")?;
                let (has_effort, has_fast, raw) = (ALIAS_EFFORT_KEYS.iter().any(|k| params.contains_key(*k)), params.contains_key("service_tier"), section == "override-raw");
                found_effort |= has_effort;
                found_fast |= has_fast;
                if has_effort && (edit.change_effort || original_protocol != protocol) {
                    let effort = if edit.change_effort { edit.effort.to_string() } else {
                        thinking_effort_from_params(params, original_protocol, raw)
                            .ok_or("This rule's reasoning configuration cannot be converted. Adjust it in the configuration before switching model protocols")?
                    };
                    for k in ALIAS_EFFORT_KEYS { params.remove(*k); }
                    if !effort.is_empty() {
                        let mut repl = YamlMap::new();
                        insert_thinking_effort_params(&mut repl, edit.source, &effort)?;
                        insert_alias_edit_params(params, repl, raw)?;
                    }
                }
                if has_fast && edit.change_fast {
                    params.remove("service_tier");
                    if let Some(tier) = edit.service_tier {
                        insert_alias_edit_params(params, YamlMap::from_iter([(yaml_key("service_tier"), yaml_key(tier))]), raw)?;
                    }
                }
                remove_target = params.is_empty();
            }
        }
        let mut unchanged = mapping.clone();
        unchanged.insert(yaml_key("models"), edited["models"].clone());
        if !remove_target && original_alias == alias && original_protocol == protocol && edited == unchanged {
            result.push(rule.clone());
            return Ok(());
        }
        if !others.is_empty() {
            let mut shared = mapping.clone();
            shared.insert(yaml_key("models"), Yaml::Sequence(others));
            result.push(Yaml::Mapping(shared));
        }
        if !remove_target { result.push(Yaml::Mapping(edited)); }
        Ok(())
    })?;
    let mut params = YamlMap::new();
    if edit.change_effort && !found_effort && !edit.effort.is_empty() { insert_thinking_effort_params(&mut params, edit.source, edit.effort)?; }
    if edit.change_fast && !found_fast {
        if let Some(tier) = edit.service_tier {
            if edit.source.kind == "codex-oauth" && !params.is_empty() {
                append_alias_payload_override(root, alias, protocol, std::mem::take(&mut params))?;
            }
            set_str(&mut params, "service_tier", tier);
        }
    }
    append_alias_payload_override(root, alias, protocol, params)
}
