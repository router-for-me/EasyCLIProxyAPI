use super::*;
use serde_json::{json, Map, Value};
use toml_edit::{value, DocumentMut as Document};

const SETTINGS_FILE: &str = "config.toml";
const MODELS_FILE: &str = "models.json";
const PROVIDER_NAME: &str = "CLIProxyAPI";
const API: &str = "openai-completions";
const DEFAULT_FIELDS: [&str; 2] = ["defaultProvider", "defaultModel"];

pub(crate) fn stepcode_config_paths(home: &Path) -> Vec<PathBuf> {
    let root = agent_config_directory("stepcode").unwrap_or_else(|| {
        agent_configuration_environment("STEP_CODING_AGENT_DIR")
            .map(|path| expand_home_relative_path(home, &path))
            .filter(|path| path.is_absolute())
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| {
                let configured = agent_configuration_environment("STEPCODE_CONFIG_DIR")
                    .map(|path| expand_home_relative_path(home, &path));
                match configured {
                    Some(path) if path.is_absolute() => path,
                    Some(path) => home.join(path),
                    None => home.join(".stepcode"),
                }
            })
    });
    vec![root.join(SETTINGS_FILE), root.join(MODELS_FILE)]
}

pub fn find_stepcode_desktop_executable(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let executable = "StepCode.exe";
        #[cfg(not(test))]
        if let Some(path) = collect_windows_desktop_registrations(executable, |name| {
            name.strip_prefix("StepCode")
                .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with([' ', '(']))
        })
        .into_iter()
        .find_map(|entry| parse_windows_desktop_registration(entry.kind, &entry.value, executable))
        {
            return Some(path);
        }
        [
            Some(home.join("AppData/Local/Programs")),
            agent_configuration_environment("ProgramFiles"),
        ]
        .into_iter()
        .flatten()
        .map(|root| root.join("StepCode").join(executable))
        .find(|path| path.is_file())
    }
    #[cfg(target_os = "macos")]
    {
        [home.join("Applications"), PathBuf::from("/Applications")]
            .into_iter()
            .map(|root| root.join("StepCode.app/Contents/MacOS/StepCode"))
            .find(|path| path.is_file())
    }
    #[cfg(target_os = "linux")]
    {
        let mut direct_candidates = Vec::new();
        if let Some(root) = agent_lookup_environment_path("STEPCODE_INSTALL_DIR") {
            direct_candidates.extend([root.join("stepcode"), root.join("StepCode")]);
        }
        direct_candidates.extend([
            PathBuf::from("/opt/StepCode/stepcode"),
            PathBuf::from("/opt/StepCode/StepCode"),
            PathBuf::from("/opt/stepcode/stepcode"),
            PathBuf::from("/usr/lib/stepcode/stepcode"),
        ]);
        let executable_directories = agent_executable_directories(home);
        let data_directories = linux_desktop_data_directories(home);
        let appimage_directories = linux_desktop_appimage_directories(home);
        find_linux_desktop_application_in_roots(
            home,
            &executable_directories,
            &["stepcode", "StepCode"],
            &direct_candidates,
            &data_directories,
            &appimage_directories,
            is_stepcode_desktop_entry,
            is_stepcode_appimage,
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = home;
        None
    }
}

fn settings(text: Option<&str>) -> Result<Document, String> {
    text.unwrap_or_default()
        .trim_start_matches('\u{feff}')
        .parse::<Document>()
        .map_err(|_| "Invalid StepCode config.toml".into())
}

fn catalog(text: Option<&str>) -> Result<Map<String, Value>, String> {
    let document = parse(Path::new(MODELS_FILE), text)?;
    let Value::Object(root) = document else {
        return Err("Invalid StepCode models.json".into());
    };
    if root
        .get("providers")
        .is_some_and(|value| !value.is_object())
    {
        return Err("Invalid StepCode providers in models.json".into());
    }
    Ok(root)
}

fn provider(root: &Map<String, Value>) -> Option<&Value> {
    root.get("providers")?.get(MANAGED_AGENT_PROVIDER_ID)
}

fn managed_provider(value: &Value) -> bool {
    value.get("name").and_then(Value::as_str) == Some(PROVIDER_NAME)
}

fn setting<'a>(document: &'a Document, key: &str) -> Option<&'a str> {
    document.get(key)?.as_str()
}

fn stepcode_key_literal(key: &str) -> String {
    let escaped = key.replace('$', "$$");
    if escaped.starts_with('!') {
        format!("${escaped}")
    } else {
        escaped
    }
}

fn build_config(
    settings_text: Option<&str>,
    models_text: Option<&str>,
    base_url: &str,
    api_key: &str,
    model: &str,
    models: &[AgentModelOption],
) -> Result<Vec<String>, String> {
    let mut config = settings(settings_text)?;
    let mut root = catalog(models_text)?;
    let mut entry = match provider(&root) {
        Some(value) if managed_provider(value) => value.as_object().cloned().unwrap_or_default(),
        Some(_) => return Err("StepCode already has a custom provider named cpa-gui".into()),
        None => Map::new(),
    };
    let mut registered = entry
        .remove("models")
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let existing = registered
        .iter()
        .position(|item| item["id"].as_str() == Some(model));
    let mut selected = existing
        .and_then(|index| registered.get(index))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    selected.insert("id".into(), json!(model));
    if let Some(metadata) = models.iter().find(|entry| entry.name == model) {
        if let Some(context) = metadata.context_window.filter(|context| *context > 0) {
            selected.insert("contextWindow".into(), json!(context));
        }
        if metadata
            .input_modalities
            .as_ref()
            .is_some_and(|items| items.iter().any(|item| item == "image"))
        {
            selected.insert("input".into(), json!(["text", "image"]));
        }
    }
    entry.insert("name".into(), json!(PROVIDER_NAME));
    entry.insert("baseUrl".into(), json!(base_url));
    entry.insert("api".into(), json!(API));
    entry.insert("apiKey".into(), json!(stepcode_key_literal(api_key)));
    entry.insert("authHeader".into(), json!(true));
    let selected = Value::Object(selected);
    if let Some(index) = existing {
        registered[index] = selected;
    } else {
        registered.push(selected);
    }
    entry.insert("models".into(), Value::Array(registered));
    root.entry("providers").or_insert_with(|| json!({}))[MANAGED_AGENT_PROVIDER_ID] =
        Value::Object(entry);
    config[DEFAULT_FIELDS[0]] = value(MANAGED_AGENT_PROVIDER_ID);
    config[DEFAULT_FIELDS[1]] = value(model);

    Ok(vec![
        config.to_string(),
        render(Path::new(MODELS_FILE), &Value::Object(root))?,
    ])
}

pub(crate) fn build_stepcode_updates(
    paths: &[PathBuf],
    base_url: &str,
    api_key: &str,
    model: &str,
    models: &[AgentModelOption],
) -> Result<Vec<AgentFileUpdate>, String> {
    let config = read_optional_text(&paths[0])?;
    let catalog = read_optional_text(&paths[1])?;
    let documents = build_config(
        config.as_deref(),
        catalog.as_deref(),
        base_url,
        api_key,
        model,
        models,
    )?;
    Ok(paths
        .iter()
        .cloned()
        .zip(documents)
        .map(|(path, after)| AgentFileUpdate { path, after })
        .collect())
}

pub(crate) fn build_stepcode_template(
    base_url: &str,
    api_key: &str,
    model: &str,
    models: &[AgentModelOption],
) -> Result<Vec<String>, String> {
    build_config(None, None, base_url, api_key, model, models)
}

pub fn sync_stepcode_managed_origin(
    models_text: &str,
    old_origin: &str,
    new_origin: &str,
) -> Result<Option<String>, String> {
    let mut root = catalog(Some(models_text))?;
    let Some(entry) = root
        .get_mut("providers")
        .and_then(Value::as_object_mut)
        .and_then(|providers| providers.get_mut(MANAGED_AGENT_PROVIDER_ID))
        .filter(|value| managed_provider(value))
        .and_then(Value::as_object_mut)
    else {
        return Ok(None);
    };
    let Some(cur) = entry.get("baseUrl").and_then(Value::as_str) else {
        return Ok(None);
    };
    let trimmed = cur.trim().trim_end_matches('/');
    let old_clean = old_origin.trim_end_matches('/');
    if trimmed != old_clean && trimmed != format!("{old_clean}/v1") {
        return Ok(None);
    }
    let next_url = format!("{}/v1", new_origin.trim_end_matches('/'));
    if cur == next_url {
        return Ok(None);
    }
    entry.insert("baseUrl".into(), json!(next_url));
    render(Path::new(MODELS_FILE), &Value::Object(root)).map(Some)
}

pub(crate) fn stepcode_has_managed_provider(path: &Path) -> Result<bool, String> {
    let root = catalog(read_optional_text(path)?.as_deref())?;
    Ok(provider(&root).is_some_and(managed_provider))
}

pub(crate) fn inspect_stepcode_config(
    paths: &[PathBuf],
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    let config = settings(read_optional_text(&paths[0])?.as_deref())?;
    let root = catalog(read_optional_text(&paths[1])?.as_deref())?;
    let model = setting(&config, DEFAULT_FIELDS[1]).filter(|model| !model.is_empty());
    let expected = format!("{}/v1", agent_effective_loopback_origin("stepcode", port));
    let expected_key = stepcode_key_literal(api_key);
    let configured = setting(&config, DEFAULT_FIELDS[0]) == Some(MANAGED_AGENT_PROVIDER_ID)
        && model.is_some()
        && provider(&root)
            .filter(|value| managed_provider(value))
            .is_some_and(|value| {
                value["baseUrl"].as_str() == Some(expected.as_str())
                    && value["apiKey"].as_str() == Some(expected_key.as_str())
                    && value["api"].as_str() == Some(API)
                    && value["authHeader"].as_bool() != Some(false)
                    && value["models"].as_array().is_some_and(|entries| {
                        entries.iter().any(|entry| entry["id"].as_str() == model)
                    })
            });
    Ok((configured, model.map(str::to_owned)))
}

pub(crate) fn validate_stepcode_unmanaged(
    path: &Path,
    before: &Value,
    after: &Value,
) -> Result<(), String> {
    let project = |value: &Value| {
        let mut value = value.clone();
        if path.ends_with(SETTINGS_FILE) {
            if let Some(root) = value.as_object_mut() {
                for key in DEFAULT_FIELDS {
                    root.remove(key);
                }
            }
        } else if let Some(providers) = value.get_mut("providers").and_then(Value::as_object_mut) {
            providers.remove(MANAGED_AGENT_PROVIDER_ID);
            if providers.is_empty() {
                value.as_object_mut().unwrap().remove("providers");
            }
        }
        value
    };
    if project(before) == project(after) {
        Ok(())
    } else {
        Err("StepCode integration would change unrelated settings".into())
    }
}

pub(crate) fn restore_stepcode_config(
    path: &Path,
    current: &str,
    original: Option<&str>,
) -> Result<Option<String>, String> {
    if path.ends_with(SETTINGS_FILE) {
        let mut config = settings(Some(current))?;
        if original.is_some()
            || setting(&config, DEFAULT_FIELDS[0]) == Some(MANAGED_AGENT_PROVIDER_ID)
        {
            let previous = settings(original)?;
            for key in DEFAULT_FIELDS {
                match previous.get(key).filter(|item| !item.is_none()) {
                    Some(item) => {
                        config[key] = item.clone();
                    }
                    None => {
                        config.remove(key);
                    }
                }
            }
        }
        return Ok(
            (original.is_some() || !config.as_table().is_empty()).then(|| config.to_string())
        );
    }
    let mut root = catalog(Some(current))?;
    let prior = catalog(original)?;
    let previous_provider = provider(&prior);
    let current_managed = provider(&root).is_some_and(managed_provider);
    if current_managed || previous_provider.is_some() {
        let providers = root
            .entry("providers")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .unwrap();
        providers.remove(MANAGED_AGENT_PROVIDER_ID);
        if let Some(previous) = previous_provider {
            providers.insert(MANAGED_AGENT_PROVIDER_ID.into(), previous.clone());
        }
        if providers.is_empty() && !prior.contains_key("providers") {
            root.remove("providers");
        }
    }
    if root.is_empty() && original.is_none() {
        return Ok(None);
    }
    render(path, &Value::Object(root)).map(Some)
}

pub(crate) fn prepare_stepcode_removal(paths: &[PathBuf]) -> Result<Images, String> {
    if !stepcode_has_managed_provider(&paths[1])? {
        return Ok(Vec::new());
    }
    let mut updates = Vec::new();
    for path in paths {
        if let Some(current) = read_optional_text(path)? {
            let restored = restore_stepcode_config(path, &current, None)?;
            if restored.as_deref() != Some(&current) {
                updates.push((path.clone(), restored.map(String::into_bytes)));
            }
        }
    }
    Ok(updates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepcode_connect_preserves_official_settings_and_disconnect_restores_defaults() {
        let settings_text = "# StepCode configuration\ndefaultProvider = 'step'\ndefaultModel = 'step-5'\ntheme = 'dark'\n";
        let models_text = r#"{"providers":{"other":{"baseUrl":"https://example.org/v1","models":[{"id":"other"}]}}}"#;
        let configured = build_config(
            Some(settings_text),
            Some(models_text),
            "http://127.0.0.1:8317/v1",
            "test-key",
            "gateway-model",
            &[],
        )
        .unwrap();
        let config = settings(Some(&configured[0])).unwrap();
        assert_eq!(setting(&config, "defaultProvider"), Some("cpa-gui"));
        assert_eq!(setting(&config, "defaultModel"), Some("gateway-model"));
        assert_eq!(setting(&config, "theme"), Some("dark"));
        assert!(configured[0].contains("# StepCode configuration"));
        let root = catalog(Some(&configured[1])).unwrap();
        let entry = provider(&root).unwrap();
        assert_eq!(entry["baseUrl"], "http://127.0.0.1:8317/v1");
        assert_eq!(entry["api"], "openai-completions");
        assert_eq!(entry["apiKey"], "test-key");
        assert_eq!(entry["models"][0]["id"], "gateway-model");
        assert_eq!(root["providers"]["other"]["models"][0]["id"], "other");
        let restored = restore_stepcode_config(
            Path::new(SETTINGS_FILE),
            &configured[0],
            Some(settings_text),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            settings(Some(&restored)).unwrap().to_string(),
            settings_text
        );
        let restored =
            restore_stepcode_config(Path::new(MODELS_FILE), &configured[1], Some(models_text))
                .unwrap()
                .unwrap();
        assert_eq!(
            catalog(Some(&restored)).unwrap(),
            catalog(Some(models_text)).unwrap()
        );
    }

    #[test]
    fn stepcode_writes_gateway_keys_as_literals() {
        assert_eq!(
            stepcode_key_literal("!literal-${TOKEN}"),
            "$!literal-$${TOKEN}"
        );
        assert_eq!(stepcode_key_literal("literal-key"), "literal-key");
    }

    #[test]
    fn stepcode_rejects_existing_unmanaged_provider_with_the_same_id() {
        assert!(build_config(
            None,
            Some(r#"{"providers":{"cpa-gui":{"name":"User Custom"}}}"#),
            "http://127.0.0.1:8317/v1",
            "test-key",
            "gateway-model",
            &[]
        )
        .is_err());
    }

    #[test]
    fn stepcode_syncs_managed_origin_without_touching_unmanaged_providers() {
        let other = r#"{"providers":{"other":{"baseUrl":"http://127.0.0.1:8317/v1","models":[{"id":"other"}]}}}"#;
        let configured = build_config(
            None,
            Some(other),
            "http://127.0.0.1:8317/v1",
            "test-key",
            "step-5",
            &[],
        )
        .unwrap();
        let moved = sync_stepcode_managed_origin(
            &configured[1],
            "http://127.0.0.1:8317",
            "http://127.0.0.1:18335",
        )
        .unwrap()
        .unwrap();
        let root = catalog(Some(&moved)).unwrap();
        assert_eq!(
            provider(&root).unwrap()["baseUrl"],
            "http://127.0.0.1:18335/v1"
        );
        assert_eq!(
            root["providers"]["other"]["baseUrl"],
            "http://127.0.0.1:8317/v1"
        );
        assert!(sync_stepcode_managed_origin(
            &moved,
            "http://127.0.0.1:8317",
            "http://127.0.0.1:18335"
        )
        .unwrap()
        .is_none());
        let restored =
            sync_stepcode_managed_origin(&moved, "http://127.0.0.1:18335", "http://127.0.0.1:8317")
                .unwrap()
                .unwrap();
        assert_eq!(
            provider(&catalog(Some(&restored)).unwrap()).unwrap()["baseUrl"],
            "http://127.0.0.1:8317/v1"
        );
    }
}
