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
            .map(|p| expand_home_relative_path(home, &p))
            .filter(|p| p.is_absolute())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| match agent_configuration_environment("STEPCODE_CONFIG_DIR").map(|p| expand_home_relative_path(home, &p)) {
                Some(p) if p.is_absolute() => p,
                Some(p) => home.join(p),
                None => home.join(".stepcode"),
            })
    });
    vec![root.join(SETTINGS_FILE), root.join(MODELS_FILE)]
}

pub fn find_stepcode_desktop_executable(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let exe = "StepCode.exe";
        #[cfg(not(test))]
        if let Some(p) = collect_windows_desktop_registrations(exe, |n| {
            n.strip_prefix("StepCode").is_some_and(|s| s.is_empty() || s.starts_with([' ', '(']))
        })
        .into_iter()
        .find_map(|e| parse_windows_desktop_registration(e.kind, &e.value, exe))
        {
            return Some(p);
        }
        [Some(home.join("AppData/Local/Programs")), agent_configuration_environment("ProgramFiles")]
            .into_iter().flatten().map(|r| r.join("StepCode").join(exe)).find(|p| p.is_file())
    }
    #[cfg(target_os = "macos")]
    {
        [home.join("Applications"), PathBuf::from("/Applications")]
            .into_iter().map(|r| r.join("StepCode.app/Contents/MacOS/StepCode")).find(|p| p.is_file())
    }
    #[cfg(target_os = "linux")]
    {
        let mut candidates = Vec::new();
        if let Some(root) = agent_lookup_environment_path("STEPCODE_INSTALL_DIR") {
            candidates.extend([root.join("stepcode"), root.join("StepCode")]);
        }
        candidates.extend([
            PathBuf::from("/opt/StepCode/stepcode"), PathBuf::from("/opt/StepCode/StepCode"),
            PathBuf::from("/opt/stepcode/stepcode"), PathBuf::from("/usr/lib/stepcode/stepcode"),
        ]);
        find_linux_desktop_for_home(home, &LINUX_STEPCODE_SPEC, &[], &candidates, Path::is_file)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    { let _ = home; None }
}

fn settings(text: Option<&str>) -> Result<Document, String> {
    text.unwrap_or_default().trim_start_matches('\u{feff}').parse::<Document>()
        .map_err(|_| "Invalid StepCode config.toml".into())
}

fn catalog(text: Option<&str>) -> Result<Map<String, Value>, String> {
    let Value::Object(root) = parse(Path::new(MODELS_FILE), text)? else {
        return Err("Invalid StepCode models.json".into());
    };
    if root.get("providers").is_some_and(|v| !v.is_object()) {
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

fn setting<'a>(doc: &'a Document, key: &str) -> Option<&'a str> {
    doc.get(key)?.as_str()
}

fn stepcode_key_literal(key: &str) -> String {
    let escaped = key.replace('$', "$$");
    if escaped.starts_with('!') { format!("${escaped}") } else { escaped }
}

fn build_config(
    settings_text: Option<&str>, models_text: Option<&str>, base_url: &str, api_key: &str,
    model: &str, models: &[AgentModelOption],
) -> Result<Vec<String>, String> {
    let mut config = settings(settings_text)?;
    let mut root = catalog(models_text)?;
    let mut entry = match provider(&root) {
        Some(v) if managed_provider(v) => v.as_object().cloned().unwrap_or_default(),
        Some(_) => return Err("StepCode already has a custom provider named cpa-gui".into()),
        None => Map::new(),
    };
    let mut registered = entry.remove("models").and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let existing = registered.iter().position(|item| item["id"].as_str() == Some(model));
    let mut selected = existing.and_then(|i| registered.get(i)).and_then(Value::as_object).cloned().unwrap_or_default();
    selected.insert("id".into(), json!(model));
    if let Some(m) = models.iter().find(|e| e.name == model) {
        if let Some(ctx) = m.context_window.filter(|c| *c > 0) { selected.insert("contextWindow".into(), json!(ctx)); }
        if m.input_modalities.as_ref().is_some_and(|items| items.iter().any(|i| i == "image")) {
            selected.insert("input".into(), json!(["text", "image"]));
        }
    }
    let selected = Value::Object(selected);
    match existing {
        Some(i) => registered[i] = selected,
        None => registered.push(selected),
    }
    for (k, v) in [
        ("name", json!(PROVIDER_NAME)), ("baseUrl", json!(base_url)), ("api", json!(API)),
        ("apiKey", json!(stepcode_key_literal(api_key))), ("authHeader", json!(true)),
        ("models", Value::Array(registered)),
    ] {
        entry.insert(k.into(), v);
    }
    root.entry("providers").or_insert_with(|| json!({}))[MANAGED_AGENT_PROVIDER_ID] = Value::Object(entry);
    config[DEFAULT_FIELDS[0]] = value(MANAGED_AGENT_PROVIDER_ID);
    config[DEFAULT_FIELDS[1]] = value(model);
    Ok(vec![config.to_string(), render(Path::new(MODELS_FILE), &Value::Object(root))?])
}

pub(crate) fn build_stepcode_updates(
    paths: &[PathBuf], base_url: &str, api_key: &str, model: &str, models: &[AgentModelOption],
) -> Result<Vec<AgentFileUpdate>, String> {
    let docs = build_config(read_optional_text(&paths[0])?.as_deref(), read_optional_text(&paths[1])?.as_deref(), base_url, api_key, model, models)?;
    Ok(paths.iter().cloned().zip(docs).map(|(path, after)| AgentFileUpdate { path, after }).collect())
}

pub(crate) fn build_stepcode_template(
    base_url: &str, api_key: &str, model: &str, models: &[AgentModelOption],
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

pub(crate) fn stepcode_has_managed_provider_in_value(value: &Value) -> bool {
    value.as_object().and_then(provider).is_some_and(managed_provider)
}

pub(crate) fn inspect_stepcode_from_values(
    config: &Value, catalog_value: &Value, port: u16, api_key: &str,
) -> Result<(bool, Option<String>), String> {
    let root = catalog_value.as_object().ok_or("StepCode models.json root must be a JSON object")?;
    let get = |k: &str| config.get(k).and_then(Value::as_str).map(str::trim);
    let model = get(DEFAULT_FIELDS[1]).filter(|m| !m.is_empty());
    let expected = format!("{}/v1", agent_effective_loopback_origin("stepcode", port));
    let expected_key = stepcode_key_literal(api_key);
    let configured = get(DEFAULT_FIELDS[0]) == Some(MANAGED_AGENT_PROVIDER_ID)
        && model.is_some()
        && provider(root).filter(|v| managed_provider(v)).is_some_and(|v| {
            v["baseUrl"].as_str() == Some(expected.as_str())
                && v["apiKey"].as_str() == Some(expected_key.as_str())
                && v["api"].as_str() == Some(API)
                && v["authHeader"].as_bool() != Some(false)
                && v["models"].as_array().is_some_and(|es| es.iter().any(|e| e["id"].as_str() == model))
        });
    Ok((configured, model.map(str::to_owned)))
}

pub(crate) fn validate_stepcode_unmanaged(path: &Path, before: &Value, after: &Value) -> Result<(), String> {
    let project = |value: &Value| {
        let mut value = value.clone();
        if path.ends_with(SETTINGS_FILE) {
            if let Some(root) = value.as_object_mut() {
                for key in DEFAULT_FIELDS { root.remove(key); }
            }
        } else if let Some(providers) = value.get_mut("providers").and_then(Value::as_object_mut) {
            providers.remove(MANAGED_AGENT_PROVIDER_ID);
            if providers.is_empty() { value.as_object_mut().unwrap().remove("providers"); }
        }
        value
    };
    if project(before) == project(after) { Ok(()) } else { Err("StepCode integration would change unrelated settings".into()) }
}

pub(crate) fn restore_stepcode_config(path: &Path, current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    if path.ends_with(SETTINGS_FILE) {
        let mut config = settings(Some(current))?;
        if original.is_some() || setting(&config, DEFAULT_FIELDS[0]) == Some(MANAGED_AGENT_PROVIDER_ID) {
            let prev = settings(original)?;
            for key in DEFAULT_FIELDS {
                match prev.get(key).filter(|i| !i.is_none()) {
                    Some(item) => { config[key] = item.clone(); }
                    None => { config.remove(key); }
                }
            }
        }
        return Ok((original.is_some() || !config.as_table().is_empty()).then(|| config.to_string()));
    }
    let (mut root, prior) = (catalog(Some(current))?, catalog(original)?);
    let prev_provider = provider(&prior);
    if provider(&root).is_some_and(managed_provider) || prev_provider.is_some() {
        let providers = root.entry("providers").or_insert_with(|| json!({})).as_object_mut().unwrap();
        providers.remove(MANAGED_AGENT_PROVIDER_ID);
        if let Some(prev) = prev_provider { providers.insert(MANAGED_AGENT_PROVIDER_ID.into(), prev.clone()); }
        if providers.is_empty() && !prior.contains_key("providers") { root.remove("providers"); }
    }
    if root.is_empty() && original.is_none() { return Ok(None); }
    render(path, &Value::Object(root)).map(Some)
}

pub(crate) fn prepare_stepcode_removal(paths: &[PathBuf]) -> Result<Images, String> {
    let root = catalog(read_optional_text(&paths[1])?.as_deref())?;
    if !provider(&root).is_some_and(managed_provider) { return Ok(Vec::new()); }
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
        let configured = build_config(Some(settings_text), Some(models_text), "http://127.0.0.1:8317/v1", "test-key", "gateway-model", &[]).unwrap();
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
        let restored = restore_stepcode_config(Path::new(SETTINGS_FILE), &configured[0], Some(settings_text)).unwrap().unwrap();
        assert_eq!(settings(Some(&restored)).unwrap().to_string(), settings_text);
        let restored = restore_stepcode_config(Path::new(MODELS_FILE), &configured[1], Some(models_text)).unwrap().unwrap();
        assert_eq!(catalog(Some(&restored)).unwrap(), catalog(Some(models_text)).unwrap());
    }

    #[test]
    fn stepcode_writes_gateway_keys_as_literals() {
        assert_eq!(stepcode_key_literal("!literal-${TOKEN}"), "$!literal-$${TOKEN}");
        assert_eq!(stepcode_key_literal("literal-key"), "literal-key");
    }

    #[test]
    fn stepcode_rejects_existing_unmanaged_provider_with_the_same_id() {
        assert!(build_config(None, Some(r#"{"providers":{"cpa-gui":{"name":"User Custom"}}}"#), "http://127.0.0.1:8317/v1", "test-key", "gateway-model", &[]).is_err());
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
