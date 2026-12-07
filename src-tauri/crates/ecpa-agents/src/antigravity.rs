use super::*;
use serde_json::{json, Value};

#[cfg(test)]
mod tests;

pub(crate) const ANTIGRAVITY_CONNECTION_FILE: &str = "cpa-connection.json";
const CLI_MODEL_LABEL: &str = "CPA (EasyCLIProxyAPI)";
const CLI_MODEL_PATH: [&str; 4] = ["customModelsConfig", "customModels", CLI_MODEL_LABEL, "modelName"];

pub(crate) fn antigravity_config_paths(_client: AgentClient, home: &Path) -> Vec<PathBuf> {
    let dir = agent_config_directory("antigravity-cli").unwrap_or_else(|| home.join(".gemini/antigravity-cli"));
    vec![dir.join("settings.json"), dir.join(ANTIGRAVITY_CONNECTION_FILE)]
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

pub(crate) fn build_antigravity_config(
    _client: AgentClient, path: &Path, existing: Option<&str>, origin: &str, api_key: &str, model: &str,
) -> Result<String, String> {
    let mut root = parse(path, existing)?;
    if !root.is_object() { return Err("Antigravity configuration root must be an object".into()); }
    if is_connection_file(path) {
        for (k, v) in [("provider", MANAGED_AGENT_PROVIDER_ID), ("baseUrl", origin), ("apiKey", api_key), ("model", model)] {
            root[k] = json!(v);
        }
    } else {
        object_at(&mut root, &CLI_MODEL_PATH[..3])?["modelName"] = json!(model);
        root["modelProvider"] = json!("gemini");
    }
    render(path, &root)
}

pub(crate) fn build_antigravity_updates(
    client: AgentClient, home: &Path, origin: &str, api_key: &str, model: &str, template: bool,
) -> Result<Vec<AgentFileUpdate>, String> {
    antigravity_config_paths(client, home).into_iter().map(|path| {
        let before = if template { None } else { read_optional_text(&path)? };
        let after = build_antigravity_config(client, &path, before.as_deref(), origin, api_key, model)?;
        Ok(AgentFileUpdate { path, after })
    }).collect()
}

pub(crate) fn restore_antigravity_config(
    _client: AgentClient, path: &Path, current: &str, original: Option<&str>,
) -> Result<Option<String>, String> {
    let (mut root, before) = (parse(path, Some(current))?, parse(path, original)?);
    let fields: &[&[&str]] = if is_connection_file(path) {
        &[&["provider"], &["baseUrl"], &["apiKey"], &["model"]]
    } else {
        &[&["modelProvider"], &CLI_MODEL_PATH]
    };
    for keys in fields { replace_field(&mut root, keys, field(&before, keys)); }
    if original.is_none() && root.as_object().is_some_and(|m| m.is_empty()) { Ok(None) } else { render(path, &root).map(Some) }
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

pub(crate) fn inspect_antigravity_from_values(
    settings: &Value, connection: &Value, port: u16, api_key: &str,
) -> (bool, Option<String>) {
    let origin = agent_effective_loopback_origin("antigravity-cli", port);
    let model = connection.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let configured = model.is_some()
        && settings.get("modelProvider").and_then(Value::as_str) == Some("gemini")
        && field(settings, &CLI_MODEL_PATH).and_then(Value::as_str) == model.as_deref()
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

pub fn antigravity_cli_helper_arguments(home: &Path) -> Vec<String> {
    vec!["--cpa-antigravity-cli".into(), path_to_string(home)]
}

pub(crate) fn antigravity_helper_requested(args: &[std::ffi::OsString]) -> bool {
    args.get(1).is_some_and(|a| a == "--cpa-antigravity-cli")
}

pub fn validate_managed_antigravity_arguments(arguments: &[String]) -> Result<(), String> {
    if arguments.iter().any(|a| matches!(a.split('=').next(), Some("--model" | "--gemini_dir"))) {
        return Err("Managed Antigravity model and gemini_dir options cannot be overridden".into());
    }
    Ok(())
}

fn antigravity_helper_command(args: &[std::ffi::OsString]) -> Result<Command, String> {
    if !antigravity_helper_requested(args) { return Err("Unknown Antigravity launch argument".into()); }
    let custom_args: Vec<_> = args.iter().skip(3).map(|a| a.to_string_lossy().into_owned()).collect();
    validate_managed_antigravity_arguments(&custom_args)?;
    let home = args.get(2).map(PathBuf::from).ok_or("Antigravity CLI launch arguments are missing the user directory")?;
    let paths = antigravity_config_paths(AgentClient::AntigravityCli, &home);
    let conn = parse(&paths[1], read_optional_text(&paths[1])?.as_deref())?;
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
    let settings = parse(&paths[0], read_optional_text(&paths[0])?.as_deref())?;
    if settings.get("modelProvider").and_then(Value::as_str) != Some("gemini")
        || field(&settings, &CLI_MODEL_PATH).and_then(Value::as_str) != Some(model)
    {
        return Err("Antigravity CLI configuration has changed. Apply the configuration again".into());
    }
    let exe = find_antigravity_cli(&home).ok_or("Antigravity CLI not found")?;
    let mut forwarded = vec![format!("--gemini_dir={}", home.join(".gemini").display()), format!("--model={CLI_MODEL_LABEL}")];
    forwarded.extend(custom_args);
    #[cfg(windows)]
    let mut command = windows_literal_cli_command(&exe, &forwarded)?;
    #[cfg(not(windows))]
    let mut command = { let mut c = Command::new(exe); c.args(&forwarded); c };
    command.env("GEMINI_API_KEY", key).env("GOOGLE_GEMINI_BASE_URL", url).env_remove("GOOGLE_API_KEY");
    Ok(command)
}

pub(crate) fn run_antigravity_helper(args: &[std::ffi::OsString]) -> Result<i32, String> {
    let mut command = antigravity_helper_command(args)?;
    #[cfg(target_os = "windows")]
    unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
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
