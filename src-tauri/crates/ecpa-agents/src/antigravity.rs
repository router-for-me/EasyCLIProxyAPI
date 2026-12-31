use super::*;
use serde_json::{json, Value};

#[cfg(test)]
mod tests;

pub(crate) const ANTIGRAVITY_CONNECTION_FILE: &str = "cpa-connection.json";
const SESSION_FILE: &str = "cpa-settings.json";
const MODEL_PREFIX: &str = "CPA - ";
const LEGACY_MODEL_LABEL: &str = "CPA (EasyCLIProxyAPI)";
const CATALOG_PATH: [&str; 2] = ["customModelsConfig", "customModels"];
const LEGACY_MODEL_PATH: [&str; 4] = ["customModelsConfig", "customModels", LEGACY_MODEL_LABEL, "modelName"];

pub(crate) fn antigravity_config_paths(_client: AgentClient, home: &Path) -> Vec<PathBuf> {
    let dir = agent_config_directory("antigravity-cli").unwrap_or_else(|| home.join(".gemini/antigravity-cli"));
    vec![dir.join(SESSION_FILE), dir.join(ANTIGRAVITY_CONNECTION_FILE)]
}

pub(crate) fn find_antigravity_cli_candidates(home: &Path) -> Vec<PathBuf> {
    let local_app_data = agent_configuration_environment("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
    let mut candidates: Vec<_> = find_antigravity_cli_in_native_dirs(home, &local_app_data).into_iter().collect();
    candidates.extend(find_all_named_agent_executables_in_directories(&agent_executable_directories(home), &["agy"]));
    deduplicate_executable_candidates(candidates)
}

pub fn find_antigravity_cli(home: &Path) -> Option<PathBuf> {
    find_antigravity_cli_candidates(home).into_iter().next()
}

pub(crate) fn find_antigravity_cli_in_native_dirs(home: &Path, local_app_data: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let candidates = [
        local_app_data.join("agy/bin/agy.exe"), local_app_data.join("agy/bin/agy.cmd"),
        home.join(".gemini/bin/agy.exe"), home.join(".gemini/bin/agy.cmd"),
    ];
    #[cfg(not(target_os = "windows"))]
    let candidates = { let _ = local_app_data; [home.join(".local/bin/agy"), home.join(".gemini/bin/agy")] };
    candidates.into_iter().find(|p| agent_cli_executable(p))
}

fn is_connection_file(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == ANTIGRAVITY_CONNECTION_FILE)
}

fn object_at<'a>(mut value: &'a mut Value, keys: &[&str]) -> Result<&'a mut Value, String> {
    for key in keys {
        value = value
            .as_object_mut()
            .ok_or("Antigravity configuration field must be an object")?
            .entry((*key).to_string())
            .or_insert_with(|| json!({}));
    }
    if !value.is_object() { return Err("Antigravity configuration field must be an object".into()); }
    Ok(value)
}

fn field<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().try_fold(root, |v, k| v.get(*k))
}

fn replace_field(root: &mut Value, keys: &[&str], value: Option<&Value>) {
    let Some(map) = root.as_object_mut() else { return; };
    if keys.len() == 1 {
        match value {
            Some(v) => { map.insert(keys[0].into(), v.clone()); }
            None => { map.remove(keys[0]); }
        }
    } else {
        if value.is_some() { map.entry(keys[0]).or_insert_with(|| json!({})); }
        if let Some(child) = map.get_mut(keys[0]) {
            replace_field(child, &keys[1..], value);
            if child.as_object().is_some_and(|m| m.is_empty()) { map.remove(keys[0]); }
        }
    }
}

fn model_label(id: &str) -> String { format!("{MODEL_PREFIX}{id}") }

fn reset_catalog(root: &mut Value, original: &Value) -> Result<(), String> {
    let keys = &CATALOG_PATH;
    if field(root, keys).is_some() || field(original, keys).is_some() {
        let entries = object_at(root, keys)?.as_object_mut().ok_or("Invalid Antigravity CLI model list")?;
        entries.retain(|label, _| !label.starts_with(MODEL_PREFIX));
        if let Some(old) = field(original, keys).and_then(Value::as_object) {
            for (label, entry) in old.iter().filter(|(k, _)| k.starts_with(MODEL_PREFIX)) {
                entries.insert(label.clone(), entry.clone());
            }
        }
        if entries.is_empty() && field(original, keys).is_none() { replace_field(root, keys, None); }
    }
    Ok(())
}

pub(crate) fn build_antigravity_updates(
    client: AgentClient, home: &Path, origin: &str, api_key: &str, model: &str, models: &[AgentModelOption], template: bool,
) -> Result<Vec<AgentFileUpdate>, String> {
    let paths = antigravity_config_paths(client, home);
    let load = |path: &Path| {
        let before = if template { None } else { read_optional_text(path)? };
        let root = parse(path, before.as_deref())?;
        if !root.is_object() { return Err("Antigravity configuration root must be an object".to_string()); }
        Ok(root)
    };
    let mut settings = load(&paths[0])?;
    let mut connection = load(&paths[1])?;
    let mut names = Vec::new();
    reset_catalog(&mut settings, &Value::Null)?;
    let entries = object_at(&mut settings, &CATALOG_PATH)?;
    for option in ordered_agent_models(models, model) {
        let Ok(id) = validate_agent_model(&option.name) else { continue; };
        entries[model_label(&id)] = json!({"modelName": id});
        names.push(id);
    }
    let selected = names.first().filter(|id| id.eq_ignore_ascii_case(model)).ok_or("Invalid Antigravity CLI model")?;
    settings["modelProvider"] = json!("gemini");
    settings["model"] = json!(model_label(selected));
    connection["provider"] = json!(MANAGED_AGENT_PROVIDER_ID);
    connection["baseUrl"] = json!(origin);
    connection["apiKey"] = json!(api_key);
    connection["model"] = json!(selected);
    connection["models"] = json!(names);
    paths.into_iter().zip([settings, connection]).map(|(path, value)| {
        Ok(AgentFileUpdate { after: render(&path, &value)?, path })
    }).collect()
}

pub(crate) fn restore_antigravity_config(
    _client: AgentClient, path: &Path, current: &str, original: Option<&str>,
) -> Result<Option<String>, String> {
    let (mut root, before) = (parse(path, Some(current))?, parse(path, original)?);
    let fields: &[&[&str]] = if is_connection_file(path) {
        &[&["provider"], &["baseUrl"], &["apiKey"], &["model"], &["models"]]
    } else if path.ends_with(SESSION_FILE) {
        reset_catalog(&mut root, &before)?;
        &[&["modelProvider"], &["model"]]
    } else {
        &[&["modelProvider"], &LEGACY_MODEL_PATH]
    };
    for keys in fields { replace_field(&mut root, keys, field(&before, keys)); }
    if original.is_none() && root.as_object().is_some_and(|m| m.is_empty()) { Ok(None) } else { render(path, &root).map(Some) }
}

pub(crate) fn legacy_antigravity_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    vec![paths[0].with_file_name("settings.json"), paths[1].clone()]
}

// Older configurations wrote the provider and a single model into the user's settings.
pub(crate) fn migrate_antigravity_settings(
    paths: &[PathBuf], before: &Images, previous: &mut Images, target: &mut Images,
) -> Result<(), String> {
    if !paths[0].ends_with(SESSION_FILE) { return Ok(()); }
    let Ok(connection) = text(before[1].1.as_deref()).and_then(|s| parse(&paths[1], s)) else { return Ok(()); };
    if !antigravity_has_marker_in_value(&connection) || connection.get("models").is_some() { return Ok(()); }
    let legacy = legacy_antigravity_paths(paths);
    let current = config_images(&legacy)?;
    let state = transactions::integration_state_path("antigravity-cli", &legacy)?;
    let recorded = read_agent_bytes(&state)?;
    let restored = if let Some(mut snapshot) = prepare_recorded_integration_restore(AgentClient::AntigravityCli, &legacy, &current)? {
        snapshot[0].1.take()
    } else {
        let Some(settings) = text(current[0].1.as_deref())? else { return Ok(()); };
        let value = parse(&legacy[0], Some(settings))?;
        if value["modelProvider"] != "gemini" || field(&value, &LEGACY_MODEL_PATH).and_then(Value::as_str)
            .is_none_or(|id| id.is_empty() || connection["model"] != id) { return Ok(()); }
        restore_antigravity_config(AgentClient::AntigravityCli, &legacy[0], settings, None)?.map(String::into_bytes)
    };
    let personal = &legacy[0];
    if parse(personal, text(current[0].1.as_deref())?)? != parse(personal, text(restored.as_deref())?)? {
        previous.push(current[0].clone());
        target.push((personal.clone(), restored));
    }
    previous.push((state.clone(), recorded));
    target.push((state, None));
    Ok(())
}

pub fn antigravity_has_marker(_client: AgentClient, paths: &[PathBuf]) -> Result<bool, String> {
    let path = paths.get(1).ok_or("Antigravity CLI configuration path is missing")?;
    Ok(antigravity_has_marker_in_value(&parse(path, read_optional_text(path)?.as_deref())?))
}

pub(crate) fn antigravity_has_marker_in_value(connection: &Value) -> bool {
    connection.get("provider").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)
}

#[cfg(test)]
pub(crate) fn inspect_antigravity_config(
    _client: AgentClient, paths: &[PathBuf], port: u16, api_key: &str,
) -> Result<(bool, Option<String>), String> {
    let settings = parse(&paths[0], read_optional_text(&paths[0])?.as_deref())?;
    let path = paths.get(1).ok_or("Antigravity CLI configuration path is missing")?;
    let connection = parse(path, read_optional_text(path)?.as_deref())?;
    Ok(inspect_antigravity_from_values(&settings, &connection, port, api_key))
}

fn matches_session(settings: &Value, connection: &Value, model: &str) -> bool {
    let Some(entries) = field(settings, &CATALOG_PATH).and_then(Value::as_object) else { return false; };
    let Some(ids) = connection.get("models").and_then(Value::as_array) else { return false; };
    settings["modelProvider"] == "gemini" && settings["model"] == model_label(model)
        && ids.iter().any(|id| id == model)
        && ids.iter().all(|id| id.as_str().is_some_and(|name| !name.trim().is_empty()
            && entries.get(&model_label(name)).is_some_and(|entry| entry["modelName"] == name)))
}

pub(crate) fn inspect_antigravity_from_values(
    settings: &Value, connection: &Value, port: u16, api_key: &str,
) -> (bool, Option<String>) {
    let origin = agent_effective_loopback_origin("antigravity-cli", port);
    let model = connection.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let configured = model.as_deref().is_some_and(|id| matches_session(settings, connection, id))
        && antigravity_has_marker_in_value(connection)
        && connection.get("baseUrl").and_then(Value::as_str) == Some(&origin)
        && connection.get("apiKey").and_then(Value::as_str) == Some(api_key);
    (configured, model)
}

pub(crate) fn prepare_antigravity_removal(client: AgentClient, paths: &[PathBuf]) -> Result<Images, String> {
    if !antigravity_has_marker(client, paths)? { return Ok(Vec::new()); }
    paths.iter().map(|path| {
        let value = read_optional_text(path)?.map(|c| restore_antigravity_config(client, path, &c, None)).transpose()?.flatten();
        Ok((path.clone(), value.map(String::into_bytes)))
    }).collect()
}

pub fn antigravity_cli_helper_arguments(home: &Path, exe: &Path) -> Vec<String> {
    let paths = antigravity_config_paths(AgentClient::AntigravityCli, home);
    vec!["--cpa-antigravity-cli".into(), path_to_string(home), path_to_string(&paths[0]), path_to_string(exe)]
}

pub(crate) fn antigravity_helper_requested(args: &[std::ffi::OsString]) -> bool {
    args.get(1).is_some_and(|a| a == "--cpa-antigravity-cli")
}

pub fn validate_managed_antigravity_arguments(arguments: &[String]) -> Result<(), String> {
    if arguments.iter().filter(|arg| arg.starts_with('-')).any(|arg| {
        matches!(arg.trim_start_matches('-').split('=').next(),
            Some("model" | "gemini_dir" | "gemini-dir" | "settings" | "server" | "no-server"
                | "app_data_dir" | "app-data-dir" | "remote-agent"))
    }) {
        return Err("Managed Antigravity session options cannot be overridden".into());
    }
    Ok(())
}

fn antigravity_helper_command(args: &[std::ffi::OsString]) -> Result<Command, String> {
    if !antigravity_helper_requested(args) { return Err("Unknown Antigravity launch argument".into()); }
    let (home, session, exe, extra) = match &args[2..] {
        [home, session, exe, extra @ ..] if Path::new(home).is_absolute() && Path::new(session).ends_with(SESSION_FILE) => {
            (PathBuf::from(home), PathBuf::from(session), PathBuf::from(exe), extra)
        }
        args => {
            let (home, extra) = match args {
                [home, extra @ ..] if Path::new(home).is_absolute() => (PathBuf::from(home), extra),
                _ => (runtime::resolve_home_dir()?, args),
            };
            let (session, extra) = match extra {
                [opt, dir, rest @ ..] if opt == "--config-dir" => (Path::new(dir).join(SESSION_FILE), rest),
                _ => (antigravity_config_paths(AgentClient::AntigravityCli, &home).remove(0), extra),
            };
            let exe = find_antigravity_cli(&home).ok_or("Antigravity CLI not found")?;
            (home, session, exe, extra)
        }
    };
    let custom_args: Vec<_> = extra.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    validate_managed_antigravity_arguments(&custom_args)?;
    if !exe.is_file() { return Err("Antigravity CLI not found".into()); }
    let connection = session.with_file_name(ANTIGRAVITY_CONNECTION_FILE);
    let conn = parse(&connection, read_optional_text(&connection)?.as_deref())?;
    if !antigravity_has_marker_in_value(&conn) {
        return Err("CPA configuration is disabled in Antigravity CLI. Apply the configuration again".into());
    }
    let req = |k: &str, trim: bool, err: &'static str| {
        conn.get(k).and_then(Value::as_str).filter(|s| if trim { !s.trim().is_empty() } else { !s.is_empty() }).ok_or(err)
    };
    let (key, url, model) = (
        req("apiKey", false, "Antigravity CLI key is missing")?,
        req("baseUrl", true, "Antigravity CLI address is missing")?,
        req("model", true, "Antigravity CLI model is missing")?,
    );
    let settings = parse(&session, read_optional_text(&session)?.as_deref())?;
    if !matches_session(&settings, &conn, model) {
        return Err("Antigravity CLI configuration has changed. Apply the configuration again".into());
    }
    // Interactive /model writes to the active profile even with session-only settings.
    let mut forwarded = vec![
        format!("--gemini_dir={}", home.join(".gemini").display()),
        "--app_data_dir=antigravity-cli-cpa".into(), "--no-server".into(),
        "--settings".into(), path_to_string(&session),
    ];
    forwarded.extend(custom_args);
    #[cfg(windows)]
    let mut command = windows_literal_cli_command(&exe, &forwarded)?;
    #[cfg(not(windows))]
    let mut command = { let mut c = Command::new(exe); c.args(&forwarded); c };
    command.env("GEMINI_API_KEY", key).env("GOOGLE_GEMINI_BASE_URL", url).env_remove("GOOGLE_API_KEY").env_remove("AGY_ADC_AUTH");
    Ok(command)
}

pub(crate) fn run_antigravity_helper(args: &[std::ffi::OsString]) -> Result<i32, String> {
    #[cfg(target_os = "windows")]
    unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
    let mut command = antigravity_helper_command(args)?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        return Err(format!("Failed to start Antigravity: {}", command.exec()));
    }
    #[cfg(not(unix))]
    {
        let mut child = command.spawn().map_err(|e| format!("Failed to start Antigravity: {e}"))?;
        #[cfg(target_os = "windows")]
        let job = match attach_child_to_windows_job(&child) {
            Ok(job) => job,
            Err(error) => { let _ = child.kill(); let _ = child.wait(); return Err(error); }
        };
        let result = child.wait();
        #[cfg(target_os = "windows")]
        close_windows_handle(job);
        if result.is_err() { let _ = child.kill(); let _ = child.wait(); }
        result.map(|s| s.code().unwrap_or(1)).map_err(|e| format!("Failed while waiting for Antigravity to exit: {e}"))
    }
}
