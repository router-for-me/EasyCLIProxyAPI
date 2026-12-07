//! Small agent-related helpers shared between `ecpa-core` and sibling domain
//! crates (`ecpa-acp`, `ecpa-tools`, `ecpa-updater`, `ecpa-agents`) so non-agent
//! crates do not need to depend on the full `ecpa-agents` crate.

#[cfg(not(test))]
use crate::core_config::{core_connect_host, read_installed_core_config_settings};
use crate::{
    build_info::cpa_user_agent,
    core_config::{
        configured_model_identity, configured_provider_model_is_enabled,
        managed_core_loopback_origin, managed_core_tls_enabled, truncate_for_error,
        write_bytes_directly, yaml_mapping_value,
    },
    core_runtime::path_to_string,
    AgentClient, AgentModelOption, CodexModelDefinition, DEFAULT_AGENT_TERMINAL,
    MODEL_ALIAS_CONFIG_SECTIONS, PI_AGENT_ID,
};
use serde::Serialize;
#[cfg(windows)]
use std::process::Command;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

pub use ecpa_runtime::sha256_bytes;

pub fn ensure_json_object_entry<'a>(
    root: &'a mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> &'a mut serde_json::Map<String, serde_json::Value> {
    if !root.get(key).is_some_and(serde_json::Value::is_object) {
        root.insert(key.to_string(), serde_json::json!({}));
    }
    root.get_mut(key).and_then(serde_json::Value::as_object_mut).expect("object entry was just normalized")
}

pub fn set_codex_table_item(table: &mut toml_edit::Table, key: &str, mut item: toml_edit::Item) {
    if let (Some(cur), Some(next)) = (table.get(key).and_then(toml_edit::Item::as_value), item.as_value_mut()) {
        *next.decor_mut() = cur.decor().clone();
    }
    *table.entry(key).or_insert(toml_edit::Item::None) = item;
}

pub fn write_codex_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::create_dir_all(path.parent().ok_or("Invalid Codex credentials path")?)
            .map_err(|_| "Failed to create Codex credentials directory")?;
        let file = fs::OpenOptions::new().create(true).write(true).truncate(false).mode(0o600)
            .open(path).map_err(|_| "Unable to open Codex credentials file")?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|_| "Failed to set Codex credentials file permissions")?;
    }
    write_bytes_directly(path, content)
}

pub type AgentConfigDirectories = HashMap<String, String>;

tokio::task_local! {
    pub static AGENT_CONFIG_DIRECTORIES: AgentConfigDirectories;
}

pub fn validate_agent_config_directories(directories: Option<AgentConfigDirectories>) -> Result<AgentConfigDirectories, String> {
    let mut directories = directories.unwrap_or_default();
    directories.retain(|_, v| !v.trim().is_empty());
    for (client, value) in &mut directories {
        if client != PI_AGENT_ID { AgentClient::parse(client)?; }
        *value = value.trim().to_string();
        let path = Path::new(value);
        if !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) || value.contains('\0') {
            return Err("Configuration directory must be an absolute path without parent traversal".into());
        }
        if path.exists() && !path.is_dir() { return Err("Configuration directory must not be a file".into()); }
    }
    Ok(directories)
}

pub fn agent_config_directory(client: &str) -> Option<PathBuf> {
    AGENT_CONFIG_DIRECTORIES.try_with(|dirs| dirs.get(client).map(PathBuf::from)).ok().flatten()
}

#[cfg(not(test))]
pub fn agent_configuration_environment(name: &str) -> Option<PathBuf> {
    env::var_os(name).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
}

#[cfg(test)]
pub fn agent_configuration_environment(_: &str) -> Option<PathBuf> { None }

pub fn openclaw_agent_config_path(home: &Path) -> PathBuf {
    if let Some(dir) = agent_config_directory("openclaw") { return dir.join("openclaw.json"); }
    openclaw_agent_config_path_from_environment(
        home,
        agent_configuration_environment("OPENCLAW_CONFIG_PATH").as_deref(),
        agent_configuration_environment("OPENCLAW_STATE_DIR").as_deref(),
        agent_configuration_environment("OPENCLAW_HOME").as_deref(),
    )
}

pub fn openclaw_agent_config_path_from_environment(
    home: &Path, custom_config: Option<&Path>, state_directory: Option<&Path>, openclaw_home: Option<&Path>,
) -> PathBuf {
    fn non_empty(p: Option<&Path>) -> Option<&Path> { p.filter(|p| !p.as_os_str().is_empty()) }
    if let Some(p) = non_empty(custom_config) { return expand_openclaw_path(home, p); }
    if let Some(p) = non_empty(state_directory) { return expand_openclaw_path(home, p).join("openclaw.json"); }
    non_empty(openclaw_home).map(|p| expand_openclaw_path(home, p)).unwrap_or_else(|| home.to_path_buf())
        .join(".openclaw").join("openclaw.json")
}

fn expand_openclaw_path(home: &Path, path: &Path) -> PathBuf {
    let value = path.to_string_lossy();
    if value == "~" { home.to_path_buf() }
    else if let Some(suffix) = value.strip_prefix("~/").or_else(|| value.strip_prefix("~\\")) { home.join(suffix) }
    else { path.to_path_buf() }
}

pub fn is_managed_agent_base_url(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    if ["http://127.0.0.1:", "http://localhost:", "https://127.0.0.1:", "https://localhost:"].iter().any(|p| value.starts_with(p)) {
        return true;
    }
    #[cfg(not(test))]
    {
        let Ok(settings) = read_installed_core_config_settings() else { return false };
        let host = core_connect_host(&settings.host);
        let host = if host.contains(':') { format!("[{host}]") } else { host };
        value.starts_with(&format!("http://{host}:")) || value.starts_with(&format!("https://{host}:"))
    }
    #[cfg(test)] { false }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTerminalOption { pub id: String, pub label: String }

fn terminal_option(id: &str, label: &str) -> AgentTerminalOption {
    AgentTerminalOption { id: id.to_string(), label: label.to_string() }
}

pub fn program_on_path(program: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?).map(|d| d.join(program)).find(|p| p.is_file())
}

#[cfg(target_os = "macos")]
fn macos_app_installed(bundle: &str) -> bool {
    Path::new("/Applications").join(bundle).is_dir()
        || env::var_os("HOME").map(PathBuf::from).is_some_and(|h| h.join("Applications").join(bundle).is_dir())
}

#[cfg(target_os = "linux")]
pub fn linux_terminal_definitions() -> &'static [(&'static str, &'static str, &'static [&'static str], &'static str)] {
    &[
        ("x-terminal-emulator", "x-terminal-emulator", &["-e"], "System terminal"),
        ("gnome-terminal", "gnome-terminal", &["--"], "GNOME Terminal"),
        ("konsole", "konsole", &["-e"], "Konsole"),
        ("xfce4-terminal", "xfce4-terminal", &["-x"], "Xfce Terminal"),
        ("mate-terminal", "mate-terminal", &["--"], "MATE Terminal"),
        ("kitty", "kitty", &["-e"], "Kitty"),
        ("alacritty", "alacritty", &["-e"], "Alacritty"),
        ("ghostty", "ghostty", &["-e"], "Ghostty"),
        ("ptyxis", "ptyxis", &["--"], "Ptyxis"),
        ("foot", "foot", &["--"], "Foot"),
        ("xterm", "xterm", &["-e"], "XTerm"),
    ]
}

pub fn available_agent_terminals() -> Vec<AgentTerminalOption> {
    type CacheEntry = (Option<std::ffi::OsString>, Instant, Vec<AgentTerminalOption>);
    static CACHE: LazyLock<Mutex<Option<CacheEntry>>> = LazyLock::new(|| Mutex::new(None));
    let current_path = env::var_os("PATH");
    if let Ok(guard) = CACHE.lock() {
        if let Some((path, at, options)) = guard.as_ref() {
            if *path == current_path && at.elapsed() < Duration::from_secs(30) { return options.clone(); }
        }
    }
    let mut options = vec![terminal_option("auto", "Automatic")];
    #[cfg(target_os = "macos")]
    {
        options.push(terminal_option("terminal", "Terminal"));
        for (id, label, bundle) in [("iterm2", "iTerm2", "iTerm.app"), ("ghostty", "Ghostty", "Ghostty.app")] {
            if macos_app_installed(bundle) { options.push(terminal_option(id, label)); }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if program_on_path("wt.exe").is_some() { options.push(terminal_option("windows-terminal", "Windows Terminal")); }
        if windows_powershell_executable().is_file() { options.push(terminal_option("powershell", "PowerShell")); }
        if windows_command_processor().is_file() { options.push(terminal_option("cmd", "Command Prompt")); }
    }
    #[cfg(target_os = "linux")]
    for (id, prog, _, label) in linux_terminal_definitions() {
        if program_on_path(prog).is_some() { options.push(terminal_option(id, label)); }
    }
    if let Ok(mut guard) = CACHE.lock() { *guard = Some((current_path, Instant::now(), options.clone())); }
    options
}

pub fn normalize_agent_terminal(value: &str) -> String {
    let value = value.trim();
    if !value.is_empty() && value != DEFAULT_AGENT_TERMINAL && available_agent_terminals().iter().any(|o| o.id == value) {
        value.to_string()
    } else { DEFAULT_AGENT_TERMINAL.to_string() }
}

#[cfg(target_os = "windows")]
pub fn windows_system_root() -> PathBuf {
    env::var_os("SystemRoot").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

#[cfg(target_os = "windows")]
fn windows_system_exe(relative: &str, fallback: &str) -> PathBuf {
    let exe = windows_system_root().join(relative);
    if exe.is_file() { exe } else { PathBuf::from(fallback) }
}

#[cfg(target_os = "windows")]
pub fn windows_powershell_executable() -> PathBuf { windows_system_exe("System32/WindowsPowerShell/v1.0/powershell.exe", "powershell.exe") }
#[cfg(target_os = "windows")]
pub fn windows_explorer_executable() -> PathBuf { windows_system_exe("explorer.exe", "explorer.exe") }
#[cfg(target_os = "windows")]
pub fn windows_command_processor() -> PathBuf {
    env::var_os("ComSpec").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| windows_system_root().join("System32/cmd.exe"))
}

#[cfg(target_os = "windows")]
pub fn windows_build_number() -> Option<u32> {
    use windows_sys::Win32::{Foundation::ERROR_SUCCESS, System::Registry::{RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ}};
    let subkey: Vec<u16> = r"Software\Microsoft\Windows NT\CurrentVersion".encode_utf16().chain([0]).collect();
    let name: Vec<u16> = "CurrentBuildNumber".encode_utf16().chain([0]).collect();
    let mut handle = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut handle) } != ERROR_SUCCESS || handle.is_null() { return None; }
    let result = (|| {
        let (mut ty, mut size) = (0, 0);
        if unsafe { RegQueryValueExW(handle, name.as_ptr(), std::ptr::null_mut(), &mut ty, std::ptr::null_mut(), &mut size) } != ERROR_SUCCESS || size < 2 { return None; }
        let mut buf = vec![0_u8; size as usize];
        if unsafe { RegQueryValueExW(handle, name.as_ptr(), std::ptr::null_mut(), &mut ty, buf.as_mut_ptr(), &mut size) } != ERROR_SUCCESS || ty != REG_SZ { return None; }
        buf.truncate(size as usize);
        let units: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end]).trim().parse().ok()
    })();
    unsafe { RegCloseKey(handle) };
    result
}

pub fn windows_powershell_single_quoted_literal(value: &str) -> String { format!("'{}'", value.replace('\'', "''")) }

pub fn windows_powershell_script_invocation(executable: &Path, arguments: &[String]) -> String {
    let args = arguments.iter().map(|a| windows_powershell_single_quoted_literal(a)).collect::<Vec<_>>().join(", ");
    format!("$cpaLaunchArguments = @({args}); & {} @cpaLaunchArguments", windows_powershell_single_quoted_literal(&path_to_string(executable)))
}

pub fn windows_literal_cli_invocation(executable: &Path, arguments: &[String]) -> Result<(PathBuf, Vec<String>), String> {
    windows_literal_cli_invocation_with_node(executable, arguments, None)
}

fn resolve_node_executable(dir: Option<&Path>, node_path: Option<&Path>) -> Result<PathBuf, String> {
    dir.map(|d| d.join("node.exe")).filter(|p| p.is_file())
        .or_else(|| node_path.map(Path::to_path_buf))
        .or_else(|| program_on_path("node.exe"))
        .ok_or_else(|| "Node.js executable was not found".into())
}

pub fn windows_literal_cli_invocation_with_node(
    executable: &Path, arguments: &[String], node_path: Option<&Path>,
) -> Result<(PathBuf, Vec<String>), String> {
    static WRAPPER_RE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r#"(?i)"%dp0%[\\/]([^"\r\n]+\.(?:js|mjs|cjs))""#).unwrap());
    let ext = executable.extension().and_then(|v| v.to_str()).unwrap_or_default();
    let (node, script) = if ["js", "mjs", "cjs"].iter().any(|v| ext.eq_ignore_ascii_case(v)) {
        (resolve_node_executable(None, node_path)?, executable.to_path_buf())
    } else if ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat") {
        let source = fs::read_to_string(executable).map_err(|_| "Unable to read CLI startup wrapper")?;
        let script_rel = WRAPPER_RE.captures(&source).and_then(|c| c.get(1))
            .filter(|_| source.to_ascii_lowercase().contains("node"))
            .ok_or("This batch wrapper cannot safely forward literal arguments. Select the CLI executable or its JavaScript entry point instead")?;
        let dir = executable.parent().ok_or("CLI wrapper directory is missing")?;
        let script = dir.join(script_rel.as_str());
        if !script.is_file() { return Err("CLI wrapper entry point was not found".into()); }
        (resolve_node_executable(Some(dir), node_path)?, script)
    } else {
        return Ok((executable.to_path_buf(), arguments.to_vec()));
    };
    let mut forwarded = Vec::with_capacity(arguments.len() + 1);
    forwarded.push(path_to_string(&script));
    forwarded.extend_from_slice(arguments);
    Ok((node, forwarded))
}

pub fn windows_encoded_script(script: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>())
}

#[cfg(windows)]
pub fn windows_literal_cli_command(executable: &Path, arguments: &[String]) -> Result<Command, String> {
    let (exe, args) = windows_literal_cli_invocation(executable, arguments)?;
    if exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("ps1")) {
        let mut cmd = Command::new(windows_powershell_executable());
        cmd.args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &windows_encoded_script(&windows_powershell_script_invocation(&exe, &args))]);
        return Ok(cmd);
    }
    let mut cmd = Command::new(exe);
    cmd.args(args);
    Ok(cmd)
}

pub fn json_positive_u64(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.trim().parse().ok()).filter(|v| *v > 0)
}

fn first_json_str<'a>(value: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| value.get(*k).and_then(serde_json::Value::as_str)).map(str::trim).filter(|v| !v.is_empty())
}

fn first_json_u64(value: &serde_json::Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| value.get(*k).and_then(json_positive_u64))
}

pub fn is_codex_reasoning_level(value: &str) -> bool {
    matches!(value, "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra")
}

pub fn parse_modalities(value: &serde_json::Value) -> Option<Vec<String>> {
    let raw = ["input_modalities", "inputModalities", "supported_input_modalities", "supportedInputModalities"]
        .iter().find_map(|k| value.get(*k).and_then(serde_json::Value::as_array))?;
    let mut seen = HashSet::new();
    let modalities: Vec<_> = raw.iter().filter_map(serde_json::Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|v| matches!(v.as_str(), "text" | "image") && seen.insert(v.clone())).collect();
    (!modalities.is_empty()).then_some(modalities)
}

pub fn format_agent_models_error(status: u16, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let msg = value.get("error").and_then(|e| e.as_str().or_else(|| e.get("message").and_then(serde_json::Value::as_str)))
            .or_else(|| value.get("message").and_then(serde_json::Value::as_str))
            .map(str::trim).filter(|m| !m.is_empty());
        if let Some(msg) = msg { return format!("Failed to get local model list ({status}): {msg}"); }
    }
    let body = body.trim();
    if body.is_empty() { format!("Failed to get local model list ({status})") }
    else { format!("Failed to get local model list ({status}): {}", truncate_for_error(body)) }
}

pub fn validate_agent_model(value: &str) -> Result<String, String> {
    let model = value.trim();
    if model.is_empty() { return Err("Select a model first".into()); }
    if model.len() > 240 || model.chars().any(char::is_control) { return Err("Invalid model name format".into()); }
    Ok(model.to_string())
}

pub fn resolve_available_agent_model(models: &[AgentModelOption], model: &str) -> Result<String, String> {
    if models.is_empty() {
        return Err("The current kernel has no selectable models, so configuration changes cannot be applied".into());
    }
    models.iter().find(|a| a.name.eq_ignore_ascii_case(model)).map(|a| a.name.clone())
        .ok_or_else(|| format!("Model {model} is not in the current list of available models. Refresh and select it again"))
}

pub async fn fetch_agent_model_payload(port: u16, api_key: &str) -> Result<serde_json::Value, String> {
    if port == 0 { return Err("Invalid kernel port".into()); }
    let tls_enabled = crate::remote_cpa::AGENT_ORIGIN.try_with(|_| ()).is_err() && managed_core_tls_enabled();
    let client = crate::shared_http_client("", tls_enabled, false).map_err(|e| format!("Failed to create model list client: {e}"))?;
    let base_url = managed_core_loopback_origin(port);
    for (index, path) in ["/v1/models", "/models"].iter().enumerate() {
        let res = client.get(format!("{base_url}{path}")).timeout(Duration::from_secs(15)).bearer_auth(api_key)
            .header(reqwest::header::ACCEPT, "application/json").header(reqwest::header::USER_AGENT, cpa_user_agent())
            .send().await.map_err(|e| format!("Failed to request local model list: {e}"))?;
        let status = res.status();
        let body = res.text().await.map_err(|e| format!("Failed to read local model list: {e}"))?;
        if status.is_success() {
            return serde_json::from_str(&body).map_err(|e| format!("Failed to parse local model list: {e}; body={}", truncate_for_error(&body)));
        }
        if !(index == 0 && matches!(status.as_u16(), 404 | 405)) { return Err(format_agent_models_error(status.as_u16(), &body)); }
    }
    Err("Local kernel does not support the model list endpoint".into())
}

fn build_agent_model_option(
    name: &str, alias: Option<String>, is_alias: bool, context_window: Option<u64>,
    input_modalities: Option<Vec<String>>, harness_metadata: Option<serde_json::Value>,
) -> AgentModelOption {
    let alias = alias.as_deref().map(str::trim).filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case(name)).map(str::to_string);
    AgentModelOption { input_modalities, reasoning_levels: Vec::new(), harness_metadata, name: name.to_string(), alias, is_alias, context_window }
}

pub fn append_agent_model_option(
    models: &mut Vec<AgentModelOption>, name: &str, alias: Option<String>, is_alias: bool,
    context_window: Option<u64>, input_modalities: Option<Vec<String>>, harness_metadata: Option<serde_json::Value>,
) {
    let name = name.trim();
    if !name.is_empty() && !models.iter().any(|m| m.name.eq_ignore_ascii_case(name)) {
        models.push(build_agent_model_option(name, alias, is_alias, context_window, input_modalities, harness_metadata));
    }
}

pub fn extract_model_catalog_entries(payload: &serde_json::Value) -> Result<Cow<'_, [serde_json::Value]>, String> {
    if let Some(entries) = payload.as_array()
        .or_else(|| payload.get("data").and_then(serde_json::Value::as_array))
        .or_else(|| payload.get("models").and_then(serde_json::Value::as_array))
    {
        return Ok(Cow::Borrowed(entries));
    }
    if let Some(models) = payload.get("models").and_then(serde_json::Value::as_object) {
        let entries = models.iter().map(|(id, v)| {
            let mut entry = v.as_object().cloned().unwrap_or_default();
            entry.entry("id").or_insert(serde_json::json!(id));
            serde_json::Value::Object(entry)
        }).collect();
        return Ok(Cow::Owned(entries));
    }
    Err("Local model list response is missing a data array or models catalog".into())
}

pub fn parse_agent_model_options_with_metadata(
    payload: &serde_json::Value, mut extract_harness_metadata: impl FnMut(&serde_json::Value) -> Option<serde_json::Value>,
) -> Result<Vec<AgentModelOption>, String> {
    const CTX_KEYS: &[&str] = &[
        "context_length", "contextLength", "ContextLength", "context_window", "contextWindow",
        "max_input_tokens", "maxInputTokens", "input_token_limit", "inputTokenLimit",
    ];
    let source = extract_model_catalog_entries(payload)?;
    let (mut models, mut seen) = (Vec::with_capacity(source.len()), HashSet::with_capacity(source.len()));
    let mut push = |name: &str, alias, is_alias, ctx, modalities, metadata| {
        let name = name.trim();
        if !name.is_empty() && seen.insert(name.to_ascii_lowercase()) {
            models.push(build_agent_model_option(name, alias, is_alias, ctx, modalities, metadata));
        }
    };
    for item in source.iter() {
        let name = item.as_str().map(str::trim).or_else(|| first_json_str(item, &["id", "name", "model", "value"])).unwrap_or_default().to_string();
        let display_name = first_json_str(item, &["display_name", "displayName", "name"]).filter(|v| !v.eq_ignore_ascii_case(&name)).map(str::to_string);
        let model_alias = first_json_str(item, &["alias"]).filter(|v| !v.eq_ignore_ascii_case(&name)).map(str::to_string);
        let ctx = first_json_u64(item, CTX_KEYS);
        let modalities = parse_modalities(item).or_else(|| parse_modalities(&serde_json::json!({"input_modalities": item.get("input")})));
        let metadata = extract_harness_metadata(item);
        if let Some(alias) = model_alias {
            if item.get("fork").and_then(serde_json::Value::as_bool).unwrap_or(false) {
                push(&name, display_name, false, ctx, modalities.clone(), metadata.clone());
            }
            push(&alias, Some(name), true, ctx, modalities, metadata);
        } else {
            push(&name, display_name, false, ctx, modalities, metadata);
        }
    }
    Ok(models)
}

pub fn parse_agent_model_options_basic(payload: &serde_json::Value) -> Result<Vec<AgentModelOption>, String> {
    parse_agent_model_options_with_metadata(payload, |_| None)
}

pub async fn fetch_agent_models_basic(port: u16, api_key: &str) -> Result<Vec<AgentModelOption>, String> {
    parse_agent_model_options_basic(&fetch_agent_model_payload(port, api_key).await?)
}

fn build_model_index(models: &[AgentModelOption]) -> HashMap<String, usize> {
    models.iter().enumerate().map(|(i, m)| (m.name.to_ascii_lowercase(), i)).collect()
}

fn mark_alias_entry(models: &mut [AgentModelOption], index: Option<&HashMap<String, usize>>, configured: &serde_norway::Value) {
    let Some((source, client, _)) = configured_model_identity(configured) else { return };
    if source.eq_ignore_ascii_case(&client) { return; }
    let slot = match index {
        Some(map) => map.get(&client.to_ascii_lowercase()).map(|&pos| &mut models[pos]),
        None => models.iter_mut().find(|m| m.name.eq_ignore_ascii_case(&client)),
    };
    if let Some(model) = slot { model.is_alias = true; model.alias = Some(source); }
}

pub fn mark_configured_agent_model_aliases(models: &mut [AgentModelOption], content: &str) -> Result<(), String> {
    let doc: serde_norway::Value = serde_norway::from_str(content).map_err(|e| format!("Failed to parse kernel YAML configuration: {e}"))?;
    let root = doc.as_mapping().ok_or("Kernel configuration root must be a YAML mapping")?;
    let index = build_model_index(models);
    for section in MODEL_ALIAS_CONFIG_SECTIONS {
        let Some(providers) = yaml_mapping_value(root, section) else { continue };
        for provider in providers.as_sequence().ok_or_else(|| format!("{section} must be an array"))?.iter().filter_map(serde_norway::Value::as_mapping) {
            if yaml_mapping_value(provider, "disabled") == Some(&serde_norway::Value::Bool(true)) { continue; }
            let Some(configured_models) = yaml_mapping_value(provider, "models") else { continue };
            for configured in configured_models.as_sequence().ok_or_else(|| format!("{section}.models must be an array"))? {
                if configured_model_identity(configured).is_some_and(|(_, c, _)| configured_provider_model_is_enabled(provider, &c)) {
                    mark_alias_entry(models, Some(&index), configured);
                }
            }
        }
    }
    if let Some(oauth_aliases) = yaml_mapping_value(root, "oauth-model-alias") {
        let oauth_aliases = oauth_aliases.as_mapping().ok_or("oauth-model-alias must be a YAML mapping")?;
        for entry in oauth_aliases.values().filter_map(serde_norway::Value::as_sequence).flatten() {
            mark_alias_entry(models, Some(&index), entry);
        }
    }
    Ok(())
}

pub fn mark_agent_model_aliases_from_sequence(models: &mut [AgentModelOption], configured_models: &[serde_norway::Value]) {
    if models.is_empty() || configured_models.is_empty() { return; }
    let index = (configured_models.len() > 2 && models.len() > 8).then(|| build_model_index(models));
    for configured in configured_models { mark_alias_entry(models, index.as_ref(), configured); }
}

pub fn parse_codex_model_definitions(payload: &serde_json::Value) -> Result<Vec<CodexModelDefinition>, String> {
    let source = payload.as_array()
        .or_else(|| payload.get("models").and_then(serde_json::Value::as_array))
        .or_else(|| payload.get("data").and_then(serde_json::Value::as_array))
        .ok_or("Codex model definition response is missing a models or data array")?;
    let (mut definitions, mut seen_ids) = (Vec::with_capacity(source.len()), HashSet::with_capacity(source.len()));
    for item in source {
        let Some(id) = first_json_str(item, &["id", "ID", "name"]) else { continue };
        if !seen_ids.insert(id.to_ascii_lowercase()) { continue; }
        let reasoning_levels = item.get("thinking").or_else(|| item.get("Thinking"))
            .and_then(|t| t.get("levels").or_else(|| t.get("Levels")))
            .and_then(serde_json::Value::as_array)
            .map(|levels| {
                let mut out = Vec::new();
                for level in levels.iter().filter_map(serde_json::Value::as_str).map(|s| s.trim().to_ascii_lowercase()).filter(|l| is_codex_reasoning_level(l)) {
                    if !out.contains(&level) { out.push(level); }
                }
                out
            }).unwrap_or_default();
        let supports_tools = ["supported_parameters", "supportedParameters", "SupportedParameters"].iter()
            .find_map(|k| item.get(*k).and_then(serde_json::Value::as_array))
            .map(|params| params.iter().any(|p| p.as_str().is_some_and(|v| v.eq_ignore_ascii_case("tools"))));
        definitions.push(CodexModelDefinition {
            id: id.to_string(),
            display_name: first_json_str(item, &["display_name", "displayName", "DisplayName"]).map(str::to_string),
            description: first_json_str(item, &["description", "Description"]).map(str::to_string),
            context_window: first_json_u64(item, &["context_length", "contextLength", "ContextLength"]),
            reasoning_levels,
            supports_tools,
        });
    }
    Ok(definitions)
}
