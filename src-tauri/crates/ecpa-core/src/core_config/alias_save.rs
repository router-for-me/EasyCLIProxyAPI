use super::aliases::{parse_yaml_doc, parse_yaml_root};
use super::*;
use serde_norway::Value as Yaml;

fn alias_config_is_unchanged(current: &str, latest: &str) -> Result<bool, String> {
    let changes = management_alias_config_changes(current, latest)?;
    Ok(changes.oauth_model_aliases.is_none() && !changes.update_config_yaml)
}

fn validate_alias_transaction_state(current: &str, updated: &str, latest: &str) -> Result<(), String> {
    let (mut cur, mut upd, mut lat) = (parse_yaml_root(current)?, parse_yaml_root(updated)?, parse_yaml_root(latest)?);
    let conflict = "Other configuration changes were detected and were not overwritten";
    for key in ["oauth-model-alias", "payload"].into_iter().chain(V8_PROVIDER_FAMILIES.iter().map(|(l, _)| *l)) {
        let (c, u, l) = (cur.remove(key), upd.remove(key), lat.remove(key));
        if l != c && l != u { return Err(conflict.to_string()); }
    }
    if cur != upd || lat != cur { return Err(conflict.to_string()); }
    Ok(())
}

fn validate_alias_api_access_preserved(current: &str, updated: &str) -> Result<(), String> {
    let (current, updated) = (parse_yaml_doc(current)?, parse_yaml_doc(updated)?);
    for (section, _) in V8_PROVIDER_FAMILIES {
        let without_models = |root: &Yaml| -> Result<Yaml, String> {
            let mut value = root.get(section).cloned().unwrap_or(Yaml::Null);
            if value.is_null() { return Ok(Yaml::Sequence(Vec::new())); }
            for p in value.as_sequence_mut().ok_or_else(|| format!("{section} must be an array; alias was not saved"))? {
                if let Some(m) = p.as_mapping_mut() { m.remove("models"); }
            }
            Ok(value)
        };
        if without_models(&current)? != without_models(&updated)? {
            return Err(format!("The alias update unexpectedly changed API access configuration ({section}); write rejected"));
        }
    }
    Ok(())
}

pub async fn put_management_alias_config_changes(config: &GuiConfigFile, current: &str, updated: &str) -> Result<(), String> {
    if alias_config_is_unchanged(current, updated)? { return Ok(()); }
    commit_management_alias_config_changes(config, current, updated, || Ok(())).await
}

pub async fn commit_management_alias_config_changes<T>(
    config: &GuiConfigFile, current: &str, updated: &str, commit: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    static SAVE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = SAVE_LOCK.lock().await;
    validate_alias_api_access_preserved(current, updated)?;
    let changes = management_alias_config_changes(current, updated)?;
    let native_before = fetch_management_raw_config_yaml(config).await?;
    let result = async {
        if let Some(aliases) = changes.oauth_model_aliases.as_ref() { put_management_oauth_model_aliases(config, aliases).await?; }
        if changes.update_config_yaml { put_management_config_yaml(config, updated).await?; }
        commit()
    }.await;
    match result {
        Ok(value) => Ok(value),
        Err(error) => Err(match restore_management_alias_config(config, current, updated, &native_before).await {
            Ok(()) => format!("Save failed. Original configuration was restored; you can retry: {error}"),
            Err(re) => format!("Save failed: {error}; automatic restoration failed, and the configuration may be partially written. Close the editor, refresh, and inspect it: {re}"),
        }),
    }
}

async fn restore_management_alias_config(config: &GuiConfigFile, current: &str, updated: &str, native_before: &str) -> Result<(), String> {
    let latest = fetch_management_config_yaml(config).await?;
    validate_alias_transaction_state(current, updated, &latest)?;
    let mut errors = Vec::new();
    if management_alias_config_changes(current, &latest)?.update_config_yaml {
        if let Err(e) = put_management_config_yaml(config, current).await { errors.push(e); }
    }
    if errors.is_empty() {
        if let Err(e) = restore_native_provider_groups(config, native_before).await { errors.push(e); }
    }
    if let Some(aliases) = management_alias_config_changes(&latest, current)?.oauth_model_aliases {
        if let Err(e) = put_management_oauth_model_aliases(config, &aliases).await { errors.push(e); }
    }
    if !errors.is_empty() { return Err(errors.join("；")); }
    if !alias_config_is_unchanged(current, &fetch_management_config_yaml(config).await?)? {
        return Err("Restored configuration does not match the original configuration".to_string());
    }
    Ok(())
}
