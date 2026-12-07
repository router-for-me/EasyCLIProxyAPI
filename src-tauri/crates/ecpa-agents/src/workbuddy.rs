use super::*;
use serde_json::{json, Value};

#[cfg(test)]
mod tests;

// WorkBuddy AI 5.5 reads models.json as LanguageModel[] or { models, availableModels }.
// Publishing a model must not rewrite account/session-local chat selection.
pub(crate) fn workbuddy_home(home: &Path) -> PathBuf {
    if let Some(dir) = agent_config_directory("workbuddy") { return dir; }
    if let Some(ctx) = active_discovery_context_for(home) { return ctx.workbuddy_home(); }
    compute_workbuddy_home(home)
}

pub(crate) fn compute_workbuddy_home(home: &Path) -> PathBuf {
    workbuddy_home_from_environment(
        home,
        agent_configuration_environment("WORKBUDDY_CONFIG_DIR").as_deref(),
        agent_configuration_environment("CODEBUDDY_CONFIG_DIR").as_deref(),
        find_workbuddy_desktop_executable(home).as_deref(),
    )
}

pub(crate) fn workbuddy_home_from_environment(
    home: &Path, workbuddy_dir: Option<&Path>, codebuddy_dir: Option<&Path>, executable: Option<&Path>,
) -> PathBuf {
    if let Some(dir) = workbuddy_dir.filter(|p| !p.to_string_lossy().trim().is_empty())
        .or_else(|| codebuddy_dir.filter(|p| !p.to_string_lossy().trim().is_empty()))
    {
        return expand_home_relative_path(home, dir);
    }
    if let Some(folder) = executable
        .and_then(workbuddy_resources)
        .and_then(|p| fs::read_to_string(p.join("app.asar.unpacked/cli/product.json")).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("dataFolderName").and_then(Value::as_str).map(str::to_string))
        .filter(|s| !s.trim().is_empty())
    {
        return home.join(folder.trim());
    }
    let (ai, legacy) = (home.join(".workbuddy-ai"), home.join(".workbuddy"));
    if !ai.exists() && (legacy.join("settings.json").is_file() || legacy.join("models.json").is_file()) {
        legacy
    } else {
        ai
    }
}

fn workbuddy_resources(executable: &Path) -> Option<PathBuf> {
    let resolved = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    #[cfg(target_os = "macos")]
    { Some(resolved.parent()?.parent()?.join("Resources")) }
    #[cfg(not(target_os = "macos"))]
    {
        let parent = resolved.parent()?;
        if parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("bin")) {
            if let Some(res) = parent.parent().map(|g| g.join("resources")).filter(|r| r.is_dir()) {
                return Some(res);
            }
        }
        Some(parent.join("resources"))
    }
}

pub fn find_workbuddy_desktop_executable(home: &Path) -> Option<PathBuf> {
    if let Some(ctx) = active_discovery_context_for(home) { return ctx.workbuddy_desktop_executable(); }
    compute_workbuddy_desktop_executable(home)
}

pub(crate) fn compute_workbuddy_desktop_executable(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let local = agent_configuration_environment("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
        let mut roots = vec![local.join("Programs"), local];
        roots.extend(["ProgramFiles", "ProgramFiles(x86)"].into_iter().filter_map(agent_configuration_environment));
        let mut candidates = Vec::new();
        if let Some(root) = agent_configuration_environment("WORKBUDDY_INSTALL_DIR") {
            candidates.extend([root.join("WorkBuddyAI.exe"), root.join("WorkBuddy.exe")]);
        }
        for root in roots {
            for (dir, exe) in [("WorkBuddyAI", "WorkBuddyAI.exe"), ("WorkBuddy", "WorkBuddy.exe"), ("WorkBuddy AI", "WorkBuddyAI.exe")] {
                candidates.push(root.join(dir).join(exe));
            }
        }
        let found = candidates.into_iter().find(|p| p.is_file());
        #[cfg(not(test))]
        let found = found.or_else(find_windows_registered_workbuddy_executable);
        found
    }
    #[cfg(target_os = "macos")]
    {
        find_workbuddy_macos_executable_in_roots(
            &[PathBuf::from("/Applications"), home.join("Applications")],
            |plist| read_macos_plist_string(plist, "CFBundleExecutable"),
        )
    }
    #[cfg(target_os = "linux")]
    {
        let mut candidates = Vec::new();
        if let Some(root) = agent_lookup_environment_path("WORKBUDDY_INSTALL_DIR") {
            candidates.extend(["workbuddy", "workbuddy-ai", "WorkBuddy", "WorkBuddyAI"].map(|n| root.join(n)));
        }
        candidates.extend([
            home.join(".local/bin/workbuddy"),
            PathBuf::from("/opt/WorkBuddy/workbuddy"), PathBuf::from("/opt/WorkBuddy/WorkBuddy"),
            PathBuf::from("/opt/WorkBuddyAI/workbuddy"), PathBuf::from("/opt/WorkBuddyAI/WorkBuddyAI"),
            PathBuf::from("/opt/WorkBuddy AI/workbuddy"), PathBuf::from("/opt/workbuddy/workbuddy"),
        ]);
        find_linux_desktop_for_home(home, &LINUX_WORKBUDDY_SPEC, &[], &candidates, Path::is_file)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        [home.join(".local/bin/workbuddy"), PathBuf::from("/opt/WorkBuddy/workbuddy"), PathBuf::from("/opt/WorkBuddyAI/workbuddy")]
            .into_iter().find(|p| p.is_file())
    }
}

#[cfg(any(target_os = "macos", test))]
fn find_workbuddy_macos_executable_in_roots(
    roots: &[PathBuf], mut read_bundle_executable: impl FnMut(&Path) -> Option<String>,
) -> Option<PathBuf> {
    for root in roots {
        for (app, fallback) in [("WorkBuddy AI", "WorkBuddy AI"), ("WorkBuddy", "WorkBuddy")] {
            let bundle = root.join(format!("{app}.app"));
            let macos = bundle.join("Contents/MacOS");
            let plist = bundle.join("Contents/Info.plist");
            if let Some(name) = plist.is_file().then(|| read_bundle_executable(&plist)).flatten() {
                let name = name.trim();
                let mut c = Path::new(name).components();
                if matches!(c.next(), Some(std::path::Component::Normal(_))) && c.next().is_none() {
                    let exe = macos.join(name);
                    if exe.is_file() { return Some(exe); }
                }
            }
            let exe = macos.join(fallback);
            if exe.is_file() { return Some(exe); }
        }
    }
    None
}

pub(crate) fn read_workbuddy_app_version(executable: &Path) -> Option<String> {
    read_desktop_executable_version(executable)
}

fn workbuddy_request_model(id: &str) -> &str {
    id.strip_prefix("custom-local:").unwrap_or(id)
}

fn workbuddy_models(value: &Value) -> &[Value] {
    value.as_array().or_else(|| value.get("models").and_then(Value::as_array)).map(Vec::as_slice).unwrap_or_default()
}

pub fn workbuddy_managed_model(value: &Value) -> bool {
    value.get("vendor").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)
}

fn set_workbuddy_models(value: &mut Value, models: Vec<Value>) {
    if value.is_array() {
        *value = Value::Array(models);
    } else if models.is_empty() {
        value.as_object_mut().unwrap().remove("models");
    } else {
        value["models"] = Value::Array(models);
    }
}

fn is_empty_json_container(value: &Value) -> bool {
    value.as_object().is_some_and(|o| o.is_empty()) || value.as_array().is_some_and(|a| a.is_empty())
}

fn collect_workbuddy_ids<'a>(values: &[&'a Value], managed: bool) -> Vec<&'a str> {
    values.iter().flat_map(|v| workbuddy_models(v))
        .filter(|m| workbuddy_managed_model(m) == managed)
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .map(workbuddy_request_model)
        .collect()
}

pub(crate) fn parse_workbuddy_config(content: Option<&str>) -> Result<Value, String> {
    let value = match content {
        Some(c) => serde_json::from_str(c.strip_prefix('\u{feff}').unwrap_or(c))
            .map_err(|_| "Invalid WorkBuddy models.json format. Restore it from a manual backup or repair it with the base configuration template")?,
        None => json!({}),
    };
    validate_workbuddy_config(&value)?;
    Ok(value)
}

pub(crate) fn validate_workbuddy_config(value: &Value) -> Result<(), String> {
    let entries = if let Some(arr) = value.as_array() {
        Some(arr)
    } else if let Some(root) = value.as_object() {
        if root.get("availableModels").is_some_and(|v| v.as_array().is_none_or(|a| a.iter().any(|x| !x.is_string()))) {
            return Err("WorkBuddy availableModels must be an array of strings".into());
        }
        match root.get("models") {
            None => None,
            Some(v) => Some(v.as_array().ok_or("WorkBuddy models must be an array")?),
        }
    } else {
        return Err("WorkBuddy models.json root must be an object or array".into());
    };
    let mut ids = HashSet::new();
    for entry in entries.into_iter().flatten() {
        let id = entry.get("id").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
            .ok_or("WorkBuddy model is missing a valid id")?;
        if !ids.insert(workbuddy_request_model(id)) {
            return Err("WorkBuddy contains duplicate model IDs. Fix the configuration first".into());
        }
    }
    Ok(())
}

pub(crate) fn build_workbuddy_agent_config(
    existing: Option<&str>, base_url: &str, api_key: &str, model: &str, available_models: &[AgentModelOption],
) -> Result<String, String> {
    let mut root = parse_workbuddy_config(existing)?;
    let (managed, mut entries): (Vec<_>, Vec<_>) = workbuddy_models(&root).iter().cloned().partition(workbuddy_managed_model);
    if entries.iter().any(|m| m.get("id").and_then(Value::as_str).is_some_and(|id| workbuddy_request_model(id) == model)) {
        return Err("WorkBuddy already has a custom model with the same name. Change that model ID in WorkBuddy or select another CPA model".into());
    }
    let mut entry = managed.iter()
        .find(|m| m.get("id").and_then(Value::as_str).map(workbuddy_request_model) == Some(model))
        .cloned().unwrap_or_else(|| json!({}));
    entry["id"] = json!(model);
    update_workbuddy_model(&mut entry, base_url, api_key, model, available_models);
    entries.push(entry);
    for mut retained in managed {
        let id = retained["id"].as_str().ok_or("WorkBuddy model is missing a valid id")?;
        let prev = workbuddy_request_model(id).to_string();
        if prev == model { continue; }
        update_workbuddy_model(&mut retained, base_url, api_key, &prev, available_models);
        entries.push(retained);
    }
    set_workbuddy_models(&mut root, entries);
    if let Some(visible) = root.get_mut("availableModels").and_then(Value::as_array_mut) {
        if !visible.is_empty() && !visible.iter().any(|v| v.as_str().map(workbuddy_request_model) == Some(model)) {
            visible.push(json!(model));
        }
    }
    serde_json::to_string_pretty(&root).map_err(|_| "Failed to generate WorkBuddy configuration".into())
}

fn update_workbuddy_model(entry: &mut Value, base_url: &str, api_key: &str, model: &str, available_models: &[AgentModelOption]) {
    let metadata = available_models.iter().find(|m| m.name == model);
    let desired_name = metadata.and_then(|m| m.alias.as_deref()).map(str::trim)
        .filter(|a| !a.is_empty() && !a.eq_ignore_ascii_case(model))
        .map(str::to_string).unwrap_or_else(|| format!("CPA / {model}"));
    let keep = entry.get("name").and_then(Value::as_str).map(str::trim)
        .filter(|c| !c.is_empty() && *c != "CPA" && workbuddy_request_model(c) != model && *c != desired_name)
        .map(str::to_string);
    entry["name"] = json!(keep.unwrap_or(desired_name));
    entry["vendor"] = json!(MANAGED_AGENT_PROVIDER_ID);
    entry["url"] = json!(format!("{}/chat/completions", base_url.trim_end_matches('/')));
    entry["apiKey"] = json!(api_key);
    entry["supportsToolCall"] = json!(true);
    entry["disabled"] = json!(false);
    entry["useCustomProtocol"] = json!(false);
    if let Some(m) = metadata {
        if let Some(ctx) = m.context_window { entry["maxInputTokens"] = json!(ctx); }
        if let Some(input) = &m.input_modalities { entry["supportsImages"] = json!(input.iter().any(|s| s == "image")); }
        super::configuration::update_workbuddy_reasoning_fields(entry, &m.reasoning_levels);
    }
}

pub(crate) fn workbuddy_has_managed_marker(path: &Path) -> Result<bool, String> {
    Ok(workbuddy_has_managed_marker_in_value(&parse_workbuddy_config(read_optional_text(path)?.as_deref())?))
}

pub(crate) fn workbuddy_has_managed_marker_in_value(root: &Value) -> bool {
    workbuddy_models(root).iter().any(workbuddy_managed_model)
}

pub(crate) fn inspect_workbuddy_agent_config(path: &Path, port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_workbuddy_from_value(&parse_workbuddy_config(read_optional_text(path)?.as_deref())?, true, port, api_key)
}

pub(crate) fn inspect_workbuddy_from_value(
    root: &Value, exists: bool, port: u16, api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if !exists { return Ok((false, None)); }
    validate_workbuddy_config(root)?;
    let managed: Vec<_> = workbuddy_models(root).iter().filter(|m| workbuddy_managed_model(m)).collect();
    let Some(first) = managed.first() else { return Ok((false, None)); };
    let model = first.get("id").and_then(Value::as_str).map(workbuddy_request_model);
    let visible = root.get("availableModels").and_then(Value::as_array)
        .is_none_or(|a| a.is_empty() || a.iter().any(|v| v.as_str().map(workbuddy_request_model) == model));
    let expected_url = format!("{}/v1/chat/completions", agent_effective_loopback_origin("workbuddy", port));
    let configured = visible && managed.iter().all(|e| {
        e.get("url").and_then(Value::as_str) == Some(&expected_url)
            && e.get("apiKey").and_then(Value::as_str) == Some(api_key)
            && e.get("disabled").and_then(Value::as_bool) != Some(true)
            && e.get("supportsToolCall").and_then(Value::as_bool) == Some(true)
    });
    Ok((configured, model.map(str::to_string)))
}

pub(crate) fn strip_workbuddy_managed(root: &mut Value) {
    let ids: Vec<String> = collect_workbuddy_ids(&[root], true).into_iter().map(str::to_string).collect();
    let unmanaged: Vec<_> = workbuddy_models(root).iter().filter(|m| !workbuddy_managed_model(m)).cloned().collect();
    set_workbuddy_models(root, unmanaged);
    if let Some(visible) = root.get_mut("availableModels").and_then(Value::as_array_mut) {
        visible.retain(|v| !v.as_str().is_some_and(|id| ids.iter().any(|old| workbuddy_request_model(id) == old)));
    }
}

pub(crate) fn merge_workbuddy_visibility(baseline: &Value, applied: &Value, current: &Value, merged: &mut Value) {
    if !merged.is_object() || current.get("availableModels") == applied.get("availableModels") { return; }
    let Some(now) = current.get("availableModels").and_then(Value::as_array) else {
        merged.as_object_mut().unwrap().remove("availableModels");
        return;
    };
    let original_ids: Vec<_> = baseline.get("availableModels").and_then(Value::as_array).into_iter().flatten()
        .filter_map(Value::as_str).map(workbuddy_request_model).collect();
    let removed_ids = collect_workbuddy_ids(&[applied, current], true);
    let surviving_ids = collect_workbuddy_ids(&[current], false);
    let visible: Vec<_> = now.iter().filter(|v| {
        v.as_str().map(workbuddy_request_model)
            .is_some_and(|id| !removed_ids.contains(&id) || original_ids.contains(&id) || surviving_ids.contains(&id))
    }).cloned().collect();
    merged["availableModels"] = json!(visible);
}

pub(crate) fn validate_workbuddy_unmanaged_preserved(before: &Value, after: &Value) -> Result<(), String> {
    let ids = collect_workbuddy_ids(&[before, after], true);
    let project = |value: &Value| {
        let mut value = value.clone();
        strip_workbuddy_managed(&mut value);
        if let Some(visible) = value.get_mut("availableModels").and_then(Value::as_array_mut) {
            visible.retain(|v| !v.as_str().is_some_and(|id| ids.contains(&workbuddy_request_model(id))));
        }
        value
    };
    if project(before) != project(after) {
        return Err("The update unexpectedly changed WorkBuddy custom configuration and was not written".into());
    }
    Ok(())
}

pub(crate) fn build_restored_workbuddy_config(current: &str, original: Option<&str>) -> Result<Option<String>, String> {
    let mut root = parse_workbuddy_config(Some(current))?;
    strip_workbuddy_managed(&mut root);
    if let Some(original) = original {
        let before = parse_workbuddy_config(Some(original))?;
        if root.is_object() {
            if before.get("models").is_some() && root.get("models").is_none() { root["models"] = json!([]); }
            match before.get("availableModels") {
                Some(visible) => root["availableModels"] = visible.clone(),
                None => { root.as_object_mut().unwrap().remove("availableModels"); }
            }
        }
    }
    if original.is_none() && is_empty_json_container(&root) { return Ok(None); }
    serde_json::to_string_pretty(&root).map(Some).map_err(|_| "Failed to restore WorkBuddy configuration".into())
}

pub(crate) fn prepare_workbuddy_managed_removal(paths: &[PathBuf]) -> Result<Images, String> {
    let path = paths.first().ok_or("WorkBuddy configuration path is unavailable")?;
    let Some(current) = read_optional_text(path)? else { return Ok(Vec::new()); };
    let mut value = parse_workbuddy_config(Some(&current))?;
    if !workbuddy_has_managed_marker_in_value(&value) { return Ok(Vec::new()); }
    strip_workbuddy_managed(&mut value);
    let bytes = (!is_empty_json_container(&value))
        .then(|| serde_json::to_vec_pretty(&value).map_err(|_| "Failed to generate WorkBuddy configuration"))
        .transpose()?;
    Ok(vec![(path.clone(), bytes)])
}
