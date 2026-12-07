use super::*;
use serde_json::{json, Value};
mod detection;
mod setup;
pub(crate) use detection::read_vscode_and_copilot_versions;
#[cfg(test)]
pub(crate) use detection::{read_vscode_copilot_version, read_vscode_version};
pub(crate) use setup::prepare_vscode_copilot_connection;

#[cfg(test)]
mod tests;

const CONNECTION_FILE: &str = "ezcpa-connection.json";
const GROUP_NAME: &str = "CPA (EasyCLIProxyAPI)";

fn copilot_version_number(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches('.');
    let parts: Vec<_> = value.split(['-', '+']).next()?.split('.').collect();
    (parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && !value.chars().any(char::is_whitespace))
    .then(|| value.to_string())
}

fn copilot_cli_version_output(output: &str) -> Option<String> {
    output.lines().find_map(|line| copilot_version_number(line.trim().strip_prefix("GitHub Copilot CLI ")?))
}

fn copilot_probe_output(executable: &Path, home: &Path, args: &[&str]) -> Option<String> {
    #[cfg(target_os = "windows")]
    let mut command = windows_command_for_executable(executable, false);
    #[cfg(not(target_os = "windows"))]
    let mut command = Command::new(executable);
    command.args(args);
    if home.is_dir() { command.current_dir(home); }
    configure_background_command(&mut command);
    configure_agent_command_environment(&mut command, home, executable).ok()?;
    let output = command_output_with_timeout_and_process_group(&mut command, Duration::from_secs(5), true).ok()??;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) fn is_vscode_copilot_shim(path: &Path) -> bool {
    let is_shim = |p: &Path| p.to_string_lossy().replace('\\', "/").to_ascii_lowercase().contains("/copilot-shim/");
    if is_shim(path) { return true; }
    #[cfg(not(target_os = "windows"))]
    if let Ok(resolved) = fs::canonicalize(path) { return is_shim(&resolved); }
    false
}

pub(crate) fn detect_copilot_cli(home: &Path, override_path: Option<&Path>) -> Option<(PathBuf, String)> {
    let probe = |path: &Path| {
        if !agent_cli_executable(path) { return None; }
        let version = copilot_cli_version_output(&copilot_probe_output(path, home, &["--version"])?)?;
        Some((path.to_path_buf(), version))
    };
    if let Some(path) = override_path { return probe(path); }
    let mut dirs = agent_executable_directories(home);
    let copilot_bin = copilot_home_dir(home).join("bin");
    if !dirs.contains(&copilot_bin) { dirs.push(copilot_bin); }
    #[cfg(target_os = "windows")]
    let names = ["copilot.exe", "copilot.cmd", "copilot.bat", "copilot.com"];
    #[cfg(not(target_os = "windows"))]
    let names = ["copilot"];
    for dir in dirs {
        for name in names {
            let candidate = dir.join(name);
            if !is_vscode_copilot_shim(&candidate) {
                if let Some(found) = probe(&candidate) { return Some(found); }
            }
        }
    }
    None
}

fn copilot_home_dir(home: &Path) -> PathBuf {
    agent_configuration_environment("COPILOT_HOME")
        .map(|p| expand_home_relative_path(home, &p))
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".copilot"))
}

pub(crate) fn vscode_copilot_config_path_in_base(home: &Path, base_config_dir: &Path) -> PathBuf {
    let stable_user = base_config_dir.join("Code/User");
    let stable_config = stable_user.join("chatLanguageModels.json");
    if stable_user.is_dir() || agent_state_path(std::slice::from_ref(&stable_config)).is_ok_and(|s| s.exists()) {
        return stable_config;
    }
    let insiders_user = base_config_dir.join("Code - Insiders/User");
    if insiders_user.is_dir() { return insiders_user.join("chatLanguageModels.json"); }
    #[cfg(any(target_os = "linux", test))]
    {
        let flatpak_user = home.join(".var/app/com.visualstudio.code/config/Code/User");
        if flatpak_user.is_dir() { return flatpak_user.join("chatLanguageModels.json"); }
    }
    let _ = home;
    stable_config
}

pub(crate) fn copilot_config_paths(client: AgentClient, home: &Path) -> Vec<PathBuf> {
    if let Some(dir) = agent_config_directory(client.id()) {
        return vec![dir.join(if client == AgentClient::CopilotCli { CONNECTION_FILE } else { "chatLanguageModels.json" })];
    }
    if client == AgentClient::CopilotCli { return vec![copilot_home_dir(home).join(CONNECTION_FILE)]; }
    #[cfg(target_os = "windows")]
    let dir = agent_configuration_environment("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
    #[cfg(target_os = "macos")]
    let dir = home.join("Library/Application Support");
    #[cfg(target_os = "linux")]
    let dir = linux_claude_desktop_config_dir_from_home(
        home, agent_configuration_environment("XDG_CONFIG_HOME").as_deref(), Path::new("/.flatpak-info").is_file(),
    );
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    let dir = agent_configuration_environment("XDG_CONFIG_HOME").filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
    vec![vscode_copilot_config_path_in_base(home, &dir)]
}

fn managed_group(value: &Value) -> bool {
    value.get("name").and_then(Value::as_str) == Some(GROUP_NAME)
        && value.get("vendor").and_then(Value::as_str) == Some("customendpoint")
}

fn read_groups(path: &Path, existing: Option<&str>) -> Result<Value, String> {
    let value = existing.map(|s| parse(path, Some(s))).transpose()?.unwrap_or_else(|| json!([]));
    if !value.is_array() { return Err("VS Code model configuration must be an array".into()); }
    Ok(value)
}

fn parse_copilot_doc(client: AgentClient, path: &Path, content: Option<&str>) -> Result<Value, String> {
    if client == AgentClient::CopilotCli { parse(path, content) } else { read_groups(path, content) }
}

fn filter_groups(value: &Value, managed: bool) -> Vec<Value> {
    value.as_array().into_iter().flatten().filter(|g| managed_group(g) == managed).cloned().collect()
}

pub(crate) fn validate_copilot_groups_image(path: &Path, content: Option<&str>) -> Result<(), String> {
    read_groups(path, content).map(|_| ())
}

pub(crate) fn enrich_vscode_context_windows(
    models: &mut [AgentModelOption], runtime_models: &[codex_catalog::CodexRuntimeModel],
) -> Result<(), String> {
    let prepared = prepare_codex_agent_models(runtime_models)?;
    for model in models {
        if let Some(src) = prepared.models.iter().find(|s| s.name.eq_ignore_ascii_case(&model.name)) {
            model.context_window = src.context_window.or(model.context_window);
        }
    }
    Ok(())
}

pub(crate) fn build_copilot_config(
    client: AgentClient, path: &Path, existing: Option<&str>, base: &str, key: &str, model: &str, models: &[AgentModelOption],
) -> Result<String, String> {
    if client == AgentClient::CopilotCli {
        let mut root = parse(path, existing)?;
        for (k, v) in [("provider", MANAGED_AGENT_PROVIDER_ID), ("baseUrl", base), ("apiKey", key), ("model", model)] {
            root[k] = json!(v);
        }
        return render(path, &root);
    }
    let mut root = read_groups(path, existing)?;
    let entries = root.as_array_mut().unwrap();
    let mut group = entries.iter().find(|v| managed_group(v)).cloned()
        .unwrap_or_else(|| json!({"name": GROUP_NAME, "vendor": "customendpoint"}));
    if key.starts_with("${input:chat.lm.secret.") && key.ends_with('}') {
        group["apiKey"] = json!(key);
    }
    let mut seen = HashSet::new();
    let url = format!("{}/chat/completions", base.trim_end_matches('/'));
    group["models"] = Value::Array(
        std::iter::once(model)
            .chain(models.iter().map(|m| m.name.as_str()))
            .filter(|id| !id.trim().is_empty() && seen.insert(*id))
            .map(|id| {
                let meta = models.iter().find(|m| m.name == id);
                let context = meta.and_then(|m| m.context_window).filter(|v| *v > 0).unwrap_or(128_000);
                let vision = meta.and_then(|m| m.input_modalities.as_ref()).filter(|m| !m.is_empty())
                    .is_none_or(|m| m.iter().any(|s| s.eq_ignore_ascii_case("image")));
                json!({
                    "id": id, "name": id, "url": url, "apiType": "chat-completions",
                    "toolCalling": true, "vision": vision,
                    "contextWindow": context, "maxOutputTokens": 16_384_u64.min(context / 2)
                })
            })
            .collect(),
    );
    entries.retain(|v| !managed_group(v));
    entries.push(group);
    render(path, &root)
}

pub(crate) fn build_copilot_updates(
    client: AgentClient, home: &Path, base: &str, key: &str, model: &str, models: &[AgentModelOption], template: bool,
) -> Result<Vec<AgentFileUpdate>, String> {
    copilot_config_paths(client, home).into_iter().map(|path| {
        let before = if template && client != AgentClient::VscodeCopilot { None } else { read_optional_text(&path)? };
        let reference = (client == AgentClient::VscodeCopilot).then(|| setup::cached_vscode_secret(&path, key)).flatten();
        if template && client == AgentClient::VscodeCopilot && reference.is_none() {
            return Err("COPILOT_SETUP_REQUIRED".into());
        }
        let after = build_copilot_config(client, &path, before.as_deref(), base, reference.as_deref().unwrap_or(key), model, models)?;
        Ok(AgentFileUpdate { path, after })
    }).collect()
}

pub fn copilot_has_marker(client: AgentClient, paths: &[PathBuf]) -> Result<bool, String> {
    let content = read_optional_text(&paths[0])?;
    Ok(copilot_has_marker_in_value(client, &parse_copilot_doc(client, &paths[0], content.as_deref())?, content.is_some()))
}

pub(crate) fn copilot_has_marker_in_value(client: AgentClient, root: &Value, exists: bool) -> bool {
    if !exists { return false; }
    if client == AgentClient::CopilotCli {
        root.get("provider").and_then(Value::as_str) == Some(MANAGED_AGENT_PROVIDER_ID)
    } else {
        root.as_array().is_some_and(|groups| groups.iter().any(managed_group))
    }
}

pub(crate) fn inspect_copilot_config(client: AgentClient, paths: &[PathBuf], port: u16, key: &str) -> Result<(bool, Option<String>), String> {
    let content = read_optional_text(&paths[0])?;
    let root = parse_copilot_doc(client, &paths[0], content.as_deref())?;
    inspect_copilot_from_value(client, &paths[0], &root, content.is_some(), port, key)
}

pub(crate) fn inspect_copilot_from_value(
    client: AgentClient, path: &Path, root: &Value, exists: bool, port: u16, key: &str,
) -> Result<(bool, Option<String>), String> {
    if !exists { return Ok((false, None)); }
    let base = format!("{}/v1", agent_effective_loopback_origin(client.id(), port));
    if client == AgentClient::CopilotCli {
        let model = root.get("model").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string);
        let ok = model.is_some() && root["provider"] == MANAGED_AGENT_PROVIDER_ID && root["baseUrl"] == base && root["apiKey"] == key;
        return Ok((ok, model));
    }
    let groups = root.as_array().ok_or("Copilot chatLanguageModels.json must be a JSON array")?;
    let Some(group) = groups.iter().find(|g| managed_group(g)) else { return Ok((false, None)); };
    let model = group.pointer("/models/0/id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let configured = model.is_some()
        && group.pointer("/models/0/url").and_then(Value::as_str) == Some(&format!("{base}/chat/completions"))
        && group.get("apiKey").and_then(Value::as_str).is_some_and(|s| s.starts_with("${input:") && s.ends_with('}'))
        && setup::vscode_credential_matches(path, key, &group["apiKey"]);
    Ok((configured, model))
}

pub(crate) fn restore_copilot_config(
    client: AgentClient, path: &Path, current: &str, original: Option<&str>,
) -> Result<Option<String>, String> {
    if client == AgentClient::CopilotCli {
        let (mut root, before) = (parse(path, Some(current))?, parse(path, original)?);
        for k in ["provider", "baseUrl", "apiKey", "model"] {
            match before.get(k) {
                Some(v) => root[k] = v.clone(),
                None => { root.as_object_mut().unwrap().remove(k); }
            }
        }
        return if original.is_none() && root.as_object().unwrap().is_empty() { Ok(None) } else { render(path, &root).map(Some) };
    }
    let (mut root, before) = (read_groups(path, Some(current))?, read_groups(path, original)?);
    let entries = root.as_array_mut().unwrap();
    entries.retain(|g| !managed_group(g));
    entries.extend(filter_groups(&before, true));
    if original.is_none() && entries.is_empty() { Ok(None) } else { render(path, &root).map(Some) }
}

pub(crate) fn prepare_copilot_removal(client: AgentClient, paths: &[PathBuf]) -> Result<Images, String> {
    if !copilot_has_marker(client, paths)? { return Ok(Vec::new()); }
    paths.iter().map(|path| {
        let val = read_optional_text(path)?.map(|s| restore_copilot_config(client, path, &s, None)).transpose()?.flatten();
        Ok((path.clone(), val.map(String::into_bytes)))
    }).collect()
}

pub(crate) fn validate_copilot_groups_preserved(before: &Value, after: &Value) -> Result<(), String> {
    if filter_groups(before, false) != filter_groups(after, false) {
        return Err("Copilot update changed another VS Code provider group".into());
    }
    Ok(())
}

pub(crate) fn merge_copilot_groups_original(baseline: &Value, current: &Value) -> Value {
    let mut groups = filter_groups(current, false);
    groups.extend(filter_groups(baseline, true));
    Value::Array(groups)
}

fn copilot_helper_command(args: &[std::ffi::OsString]) -> Result<Command, String> {
    let path = args.get(2).map(PathBuf::from).ok_or("Copilot connection path is missing")?;
    let exe = args.get(3).map(PathBuf::from).filter(|p| p.is_file()).ok_or("Copilot executable is missing")?;
    let root = parse(&path, read_optional_text(&path)?.as_deref())?;
    if root["provider"] != MANAGED_AGENT_PROVIDER_ID { return Err("Copilot connection is not managed by CPA".into()); }
    #[cfg(windows)]
    let mut command = windows_literal_cli_command(&exe, &args.iter().skip(4).map(|v| v.to_string_lossy().into_owned()).collect::<Vec<_>>())?;
    #[cfg(not(windows))]
    let mut command = Command::new(exe);
    for (field, var) in [("baseUrl", "COPILOT_PROVIDER_BASE_URL"), ("apiKey", "COPILOT_PROVIDER_API_KEY"), ("model", "COPILOT_MODEL")] {
        let val = root.get(field).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).ok_or("Copilot connection is incomplete")?;
        command.env(var, val);
    }
    command.env("COPILOT_PROVIDER_TYPE", "openai").env("COPILOT_PROVIDER_WIRE_API", "completions");
    for key in [
        "COPILOT_PROVIDER_BEARER_TOKEN", "COPILOT_PROVIDER_API_KEY_COMMAND", "COPILOT_PROVIDER_HEADERS",
        "COPILOT_PROVIDER_MODEL_ID", "COPILOT_PROVIDER_WIRE_MODEL", "COPILOT_PROVIDER_TRANSPORT",
    ] {
        command.env_remove(key);
    }
    #[cfg(not(windows))]
    command.args(args.iter().skip(4));
    Ok(command)
}

pub(crate) fn run_copilot_helper(args: &[std::ffi::OsString]) -> Result<i32, String> {
    let mut command = copilot_helper_command(args)?;
    #[cfg(target_os = "windows")]
    unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX); }
    command.status().map(|s| s.code().unwrap_or(1)).map_err(|_| "Failed to start Copilot CLI".into())
}
