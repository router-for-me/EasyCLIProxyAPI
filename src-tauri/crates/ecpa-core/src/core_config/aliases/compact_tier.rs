use super::*;

pub(in crate::core_config) fn sync_codex_compact_tier(root: &mut YamlMap, alias: &str) -> bool {
    let codex_oauth = iter_oauth_channels(root).any(|(channel, entries)| {
        channel == "codex" && entries.iter().any(|entry| oauth_entry_matches_alias(entry, alias))
    });
    if !codex_oauth { return false; }
    let shared = iter_section_models(root, "openai-compatibility").filter_map(configured_model_identity)
        .any(|(_, name, _)| name.eq_ignore_ascii_case(alias));
    set_codex_compact_selector(root, alias, !shared)
}

pub(in crate::core_config) fn detach_codex_compact_tier(root: &mut YamlMap, alias: &str) {
    set_codex_compact_selector(root, alias, false);
}

fn set_codex_compact_selector(root: &mut YamlMap, alias: &str, enabled: bool) -> bool {
    let Some(rules) = root.get_mut("payload").and_then(|p| p.get_mut("override")).and_then(Yaml::as_sequence_mut) else {
        return false;
    };
    let mut model = YamlMap::new();
    set_str(&mut model, "name", alias);
    set_str(&mut model, "protocol", "codex");
    let mut compact = model.clone();
    set_str(&mut compact, "protocol", "openai-response");
    set_str(&mut compact, "from-protocol", "responses");
    let (model, compact) = (Yaml::Mapping(model), Yaml::Mapping(compact));
    let mut changed = false;
    for rule in rules {
        if !rule.as_mapping().is_some_and(|r| r.len() == 2) { continue; }
        let Some(params) = rule.get("params").and_then(Yaml::as_mapping) else { continue };
        if params.len() != 1 || !matches!(yaml_str(params, "service_tier"), Some("priority" | "ultrafast")) { continue; }
        let Some(models) = rule.get_mut("models").and_then(Yaml::as_sequence_mut) else { continue };
        match models.as_slice() {
            [first] if enabled && first == &model => models.push(compact.clone()),
            [first, second] if !enabled && first == &model && second == &compact => models.truncate(1),
            _ => continue,
        }
        changed = true;
    }
    changed
}
