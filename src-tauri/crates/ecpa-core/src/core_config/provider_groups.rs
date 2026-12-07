use super::*;
use serde_norway::{Mapping as YamlMap, Value as Yaml};

pub(crate) async fn restore_native_provider_groups(config: &GuiConfigFile, original: &str) -> Result<(), String> {
    let original: Yaml = serde_norway::from_str(original).map_err(|e| e.to_string())?;
    if original.get("config-version").and_then(Yaml::as_i64) != Some(8) { return Ok(()); }
    let current: Yaml = serde_norway::from_str(&fetch_management_raw_config_yaml(config).await?).map_err(|e| e.to_string())?;
    let empty = Yaml::Sequence(Vec::new());
    let mut changes = Vec::new();
    for (_, provider) in V8_PROVIDER_FAMILIES {
        let before = original.get("api-keys").and_then(|v| v.get(provider)).unwrap_or(&empty);
        let after = current.get("api-keys").and_then(|v| v.get(provider)).unwrap_or(&empty);
        if before == after { continue; }
        if flatten_v8_provider_groups(provider, before)? != flatten_v8_provider_groups(provider, after)? {
            return Err("Provider configuration changed during restoration".into());
        }
        changes.push((provider, before));
    }
    for (provider, groups) in changes {
        put_management_config_value(config, &format!("api-keys/{provider}"), groups).await?;
    }
    Ok(())
}

// Apply only per-key model edits back to native v8 groups, preserving key overrides and shared config.
pub(crate) fn update_v8_provider_group_models(provider: &str, groups: &Yaml, before: &Yaml, after: &Yaml) -> Result<Yaml, String> {
    if flatten_v8_provider_groups(provider, groups)? != *before {
        return Err("Provider groups changed. Refresh and try again".into());
    }
    let before = before.as_sequence().ok_or("Provider records must be an array")?;
    let after = after.as_sequence().ok_or("Provider records must be an array")?;
    if before.len() != after.len() { return Err("An alias update cannot add or remove provider keys".into()); }
    for (b, a) in before.iter().zip(after) {
        let (mut b, mut a) = (b.as_mapping().cloned().ok_or("Invalid provider record")?, a.as_mapping().cloned().ok_or("Invalid provider record")?);
        b.remove("models");
        a.remove("models");
        if b != a { return Err("An alias update cannot change provider connection settings".into()); }
    }
    let models = |r: &Yaml| r.get("models").cloned();
    let assign = |map: &mut YamlMap, v: Option<Yaml>| { if let Some(v) = v { map.insert(yaml_key("models"), v); } else { map.remove("models"); } };
    let (mut updated, mut offset) = (groups.clone(), 0);
    for group in updated.as_sequence_mut().ok_or("Provider groups must be an array")? {
        let group = group.as_mapping_mut().ok_or("Invalid provider group")?;
        if provider == "openai-compatibility" {
            if models(&before[offset]) != models(&after[offset]) { assign(group, models(&after[offset])); }
            offset += 1;
            continue;
        }
        let keys = group.get("keys").and_then(Yaml::as_sequence).ok_or("Provider keys must be an array")?;
        let inherited: Vec<usize> = keys.iter().enumerate().filter_map(|(i, k)| k.get("models").is_none_or(Yaml::is_null).then_some(i)).collect();
        let shared = inherited.first().copied().filter(|f| {
            models(&before[offset + f]) != models(&after[offset + f])
                && inherited.iter().all(|i| models(&after[offset + i]) == models(&after[offset + f]))
        });
        let count = keys.len();
        if let Some(first) = shared { assign(group, models(&after[offset + first])); }
        for (i, key) in group.get_mut("keys").and_then(Yaml::as_sequence_mut).ok_or("Provider keys must be an array")?.iter_mut().enumerate() {
            if models(&before[offset + i]) == models(&after[offset + i]) || (shared.is_some() && inherited.contains(&i)) { continue; }
            assign(key.as_mapping_mut().ok_or("Invalid provider key")?, models(&after[offset + i]));
        }
        offset += count;
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(v: &str) -> Yaml { serde_norway::from_str(v).unwrap() }

    #[test]
    fn alias_updates_preserve_groups_and_per_key_inheritance() {
        let groups = parse("- name: gateway\n  base-url: https://example.test/v1\n  models: [{name: original}]\n  headers: {X-Group: shared}\n  keys:\n    - {api-key: first, weight: 2, priority: null}\n    - {api-key: second, weight: 5, models: null, headers: {}, excluded-models: [], disable-cooling: false}\n    - {api-key: third, models: [{name: private}]}\n");
        let before = flatten_v8_provider_groups("codex", &groups).unwrap();
        let mut after = before.clone();
        after[0]["models"] = parse("[{name: original}, {name: original, alias: fast}]");
        let updated = update_v8_provider_group_models("codex", &groups, &before, &after).unwrap();
        assert_eq!((updated.as_sequence().unwrap().len(), &updated[0]["models"], &updated[0]["keys"][0]["models"], &updated[0]["keys"][0]["priority"]), (1, &groups[0]["models"], &after[0]["models"], &groups[0]["keys"][0]["priority"]));
        assert_eq!((&updated[0]["keys"][1], &updated[0]["keys"][2], flatten_v8_provider_groups("codex", &updated).unwrap()), (&groups[0]["keys"][1], &groups[0]["keys"][2], after.clone()));

        after[1]["models"] = after[0]["models"].clone();
        let updated = update_v8_provider_group_models("codex", &groups, &before, &after).unwrap();
        assert_eq!((&updated[0]["models"], &updated[0]["keys"], &flatten_v8_provider_groups("codex", &updated).unwrap()), (&after[0]["models"], &groups[0]["keys"], &after));
    }

    #[test]
    fn alias_updates_leave_empty_and_compatible_groups_intact() {
        for provider in ["codex", "openai-compatibility"] {
            let groups = parse("- name: empty\n  keys: []\n- name: active\n  models: [{name: model}]\n  keys: [{api-key: key, proxy-url: direct}]\n");
            let before = flatten_v8_provider_groups(provider, &groups).unwrap();
            let mut after = before.clone();
            let i = after.as_sequence().unwrap().len() - 1;
            after[i]["models"] = parse("[{name: model, alias: alias}]");
            let updated = update_v8_provider_group_models(provider, &groups, &before, &after).unwrap();
            assert_eq!((&updated[0], &updated[1]["keys"], &updated[1]["models"]), (&groups[0], &groups[1]["keys"], &after[i]["models"]));
            after[i]["base-url"] = yaml_key("https://changed.test");
            assert!(update_v8_provider_group_models(provider, &groups, &before, &after).is_err());
        }
    }

    #[test]
    fn alias_updates_reject_changed_groups_before_writing() {
        let groups = parse("[{name: source, models: [{name: model}], keys: [{api-key: key}]}]");
        let before = flatten_v8_provider_groups("codex", &groups).unwrap();
        let mut changed = groups.clone();
        changed[0]["keys"][0]["priority"] = Yaml::Number(7.into());
        assert!(update_v8_provider_group_models("codex", &changed, &before, &before).is_err());
    }
}
