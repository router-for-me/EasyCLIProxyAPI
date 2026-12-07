//! Small agent-related helpers shared between `ecpa-core` and sibling domain
//! crates (`ecpa-acp`, `ecpa-tools`, `ecpa-updater`, `ecpa-agents`) so non-agent
//! crates do not need to depend on the full `ecpa-agents` crate.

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
#[cfg(not(test))]
use crate::core_config::{core_connect_host, read_installed_core_config_settings};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};
#[cfg(windows)]
use std::process::Command;

pub use ecpa_runtime::sha256_bytes;

pub fn ensure_json_object_entry<'a>(
    root: &'a mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> &'a mut serde_json::Map<String, serde_json::Value> {
    if !root.get(key).is_some_and(serde_json::Value::is_object) {
        root.insert(key.to_string(), serde_json::json!({}));
    }
    root.get_mut(key)
        .and_then(serde_json::Value::as_object_mut)
        .expect("object entry was just normalized")
}

pub fn set_codex_table_item(
    table: &mut toml_edit::Table,
    key: &str,
    mut item: toml_edit::Item,
) {
    if let (Some(current), Some(next)) = (
        table.get(key).and_then(toml_edit::Item::as_value),
        item.as_value_mut(),
    ) {
        *next.decor_mut() = current.decor().clone();
    }
    *table.entry(key).or_insert(toml_edit::Item::None) = item;
}

pub fn write_codex_private_file(path: &Path, content: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::create_dir_all(path.parent().ok_or("Invalid Codex credentials path")?)
            .map_err(|_| "Failed to create Codex credentials directory")?;
        let file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(|_| "Unable to open Codex credentials file")?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|_| "Failed to set Codex credentials file permissions")?;
    }
    write_bytes_directly(path, content)
}

pub type AgentConfigDirectories = HashMap<String, String>;

tokio::task_local! {
    pub static AGENT_CONFIG_DIRECTORIES: AgentConfigDirectories;
}

pub fn validate_agent_config_directories(
    directories: Option<AgentConfigDirectories>,
) -> Result<AgentConfigDirectories, String> {
    let mut directories = directories.unwrap_or_default();
    directories.retain(|_, value| !value.trim().is_empty());
    for (client, value) in &mut directories {
        if client != PI_AGENT_ID {
            AgentClient::parse(client)?;
        }
        *value = value.trim().to_string();
        let path = Path::new(value);
        if !path.is_absolute()
            || path
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
            || value.contains('\0')
        {
            return Err(
                "Configuration directory must be an absolute path without parent traversal".into(),
            );
        }
        if path.exists() && !path.is_dir() {
            return Err("Configuration directory must not be a file".into());
        }
    }
    Ok(directories)
}

pub fn agent_config_directory(client: &str) -> Option<PathBuf> {
    AGENT_CONFIG_DIRECTORIES
        .try_with(|directories| directories.get(client).map(PathBuf::from))
        .ok()
        .flatten()
}

#[cfg(not(test))]
pub fn agent_configuration_environment(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

#[cfg(test)]
pub fn agent_configuration_environment(_: &str) -> Option<PathBuf> {
    None
}

pub fn openclaw_agent_config_path(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("openclaw") {
        return directory.join("openclaw.json");
    }
    #[cfg(test)]
    let (custom_config, state_directory, openclaw_home): (
        Option<PathBuf>,
        Option<PathBuf>,
        Option<PathBuf>,
    ) = (None, None, None);
    #[cfg(not(test))]
    let custom_config = agent_configuration_environment("OPENCLAW_CONFIG_PATH");
    #[cfg(not(test))]
    let state_directory = agent_configuration_environment("OPENCLAW_STATE_DIR");
    #[cfg(not(test))]
    let openclaw_home = agent_configuration_environment("OPENCLAW_HOME");
    openclaw_agent_config_path_from_environment(
        home,
        custom_config.as_deref(),
        state_directory.as_deref(),
        openclaw_home.as_deref(),
    )
}

pub fn openclaw_agent_config_path_from_environment(
    home: &Path,
    custom_config: Option<&Path>,
    state_directory: Option<&Path>,
    openclaw_home: Option<&Path>,
) -> PathBuf {
    if let Some(path) = custom_config.filter(|path| !path.as_os_str().is_empty()) {
        return expand_openclaw_path(home, path);
    }

    if let Some(path) = state_directory.filter(|path| !path.as_os_str().is_empty()) {
        return expand_openclaw_path(home, path).join("openclaw.json");
    }

    openclaw_home
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| expand_openclaw_path(home, path))
        .unwrap_or_else(|| home.to_path_buf())
        .join(".openclaw")
        .join("openclaw.json")
}

fn expand_openclaw_path(home: &Path, path: &Path) -> PathBuf {
    let value = path.to_string_lossy();
    if value == "~" {
        return home.to_path_buf();
    }
    if let Some(suffix) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        return home.join(suffix);
    }
    path.to_path_buf()
}

pub fn is_managed_agent_base_url(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    if value.starts_with("http://127.0.0.1:")
        || value.starts_with("http://localhost:")
        || value.starts_with("https://127.0.0.1:")
        || value.starts_with("https://localhost:")
    {
        return true;
    }
    #[cfg(not(test))]
    {
        let Ok(settings) = read_installed_core_config_settings() else {
            return false;
        };
        let host = core_connect_host(&settings.host);
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host
        };
        value.starts_with(&format!("http://{host}:"))
            || value.starts_with(&format!("https://{host}:"))
    }
    #[cfg(test)]
    {
        false
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTerminalOption {
    pub id: String,
    pub label: String,
}

fn terminal_option(id: &str, label: &str) -> AgentTerminalOption {
    AgentTerminalOption {
        id: id.to_string(),
        label: label.to_string(),
    }
}

pub fn program_on_path(program: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path).find_map(|directory| {
        let candidate = directory.join(program);
        candidate.is_file().then_some(candidate)
    })
}

#[cfg(target_os = "macos")]
fn macos_iterm2_installed() -> bool {
    Path::new("/Applications/iTerm.app").is_dir()
        || env::var_os("HOME")
            .map(PathBuf::from)
            .is_some_and(|home| home.join("Applications/iTerm.app").is_dir())
}

#[cfg(target_os = "macos")]
fn macos_ghostty_installed() -> bool {
    Path::new("/Applications/Ghostty.app").is_dir()
        || env::var_os("HOME")
            .map(PathBuf::from)
            .is_some_and(|home| home.join("Applications/Ghostty.app").is_dir())
}

#[cfg(target_os = "linux")]
pub fn linux_terminal_definitions() -> &'static [(
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
)] {
    &[
        (
            "x-terminal-emulator",
            "x-terminal-emulator",
            &["-e"],
            "System terminal",
        ),
        (
            "gnome-terminal",
            "gnome-terminal",
            &["--"],
            "GNOME Terminal",
        ),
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
    type TerminalCacheEntry = (Option<std::ffi::OsString>, std::time::Instant, Vec<AgentTerminalOption>);
    static CACHE: std::sync::LazyLock<std::sync::Mutex<Option<TerminalCacheEntry>>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(None));
    let current_path = env::var_os("PATH");
    if let Ok(guard) = CACHE.lock() {
        if let Some((cached_path, cached_at, options)) = guard.as_ref() {
            if *cached_path == current_path && cached_at.elapsed() < Duration::from_secs(30) {
                return options.clone();
            }
        }
    }

    let mut options = vec![terminal_option("auto", "Automatic")];
    #[cfg(target_os = "macos")]
    {
        options.push(terminal_option("terminal", "Terminal"));
        if macos_iterm2_installed() {
            options.push(terminal_option("iterm2", "iTerm2"));
        }
        if macos_ghostty_installed() {
            options.push(terminal_option("ghostty", "Ghostty"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        if program_on_path("wt.exe").is_some() {
            options.push(terminal_option("windows-terminal", "Windows Terminal"));
        }
        let powershell = windows_powershell_executable();
        if powershell.is_file() {
            options.push(terminal_option("powershell", "PowerShell"));
        }
        let command_prompt = windows_command_processor();
        if command_prompt.is_file() {
            options.push(terminal_option("cmd", "Command Prompt"));
        }
    }
    #[cfg(target_os = "linux")]
    {
        for (id, program, _, label) in linux_terminal_definitions() {
            if program_on_path(program).is_some() {
                options.push(terminal_option(id, label));
            }
        }
    }
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((current_path, std::time::Instant::now(), options.clone()));
    }
    options
}

pub fn normalize_agent_terminal(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() || value == DEFAULT_AGENT_TERMINAL {
        return DEFAULT_AGENT_TERMINAL.to_string();
    }
    if available_agent_terminals()
        .iter()
        .any(|option| option.id == value)
    {
        value.to_string()
    } else {
        DEFAULT_AGENT_TERMINAL.to_string()
    }
}

#[cfg(target_os = "windows")]
pub fn windows_system_root() -> PathBuf {
    env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

#[cfg(target_os = "windows")]
pub fn windows_powershell_executable() -> PathBuf {
    let executable = windows_system_root().join("System32/WindowsPowerShell/v1.0/powershell.exe");
    if executable.is_file() {
        executable
    } else {
        PathBuf::from("powershell.exe")
    }
}

#[cfg(target_os = "windows")]
pub fn windows_explorer_executable() -> PathBuf {
    let executable = windows_system_root().join("explorer.exe");
    if executable.is_file() {
        executable
    } else {
        PathBuf::from("explorer.exe")
    }
}

#[cfg(target_os = "windows")]
pub fn windows_command_processor() -> PathBuf {
    env::var_os("ComSpec")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| windows_system_root().join("System32/cmd.exe"))
}

#[cfg(target_os = "windows")]
pub fn windows_build_number() -> Option<u32> {
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
        },
    };
    let subkey: Vec<u16> = r"Software\Microsoft\Windows NT\CurrentVersion"
        .encode_utf16()
        .chain([0])
        .collect();
    let value_name: Vec<u16> = "CurrentBuildNumber".encode_utf16().chain([0]).collect();
    let mut handle = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &mut handle,
        )
    };
    if status != ERROR_SUCCESS || handle.is_null() {
        return None;
    }
    let result = (|| {
        let mut value_type = 0;
        let mut size = 0;
        let status = unsafe {
            RegQueryValueExW(
                handle,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut value_type,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS || size < 2 {
            return None;
        }
        let mut buffer = vec![0_u8; size as usize];
        let status = unsafe {
            RegQueryValueExW(
                handle,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut value_type,
                buffer.as_mut_ptr(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS || value_type != REG_SZ {
            return None;
        }
        buffer.truncate(size as usize);
        let units: Vec<u16> = buffer
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end]).trim().parse().ok()
    })();
    unsafe {
        RegCloseKey(handle);
    }
    result
}

pub fn windows_powershell_single_quoted_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub fn windows_powershell_script_invocation(executable: &Path, arguments: &[String]) -> String {
    let arguments = arguments
        .iter()
        .map(|argument| windows_powershell_single_quoted_literal(argument))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "$cpaLaunchArguments = @({arguments}); & {} @cpaLaunchArguments",
        windows_powershell_single_quoted_literal(&path_to_string(executable))
    )
}

pub fn windows_literal_cli_invocation(
    executable: &Path,
    arguments: &[String],
) -> Result<(PathBuf, Vec<String>), String> {
    windows_literal_cli_invocation_with_node(executable, arguments, None)
}

pub fn windows_literal_cli_invocation_with_node(
    executable: &Path,
    arguments: &[String],
    node_path: Option<&Path>,
) -> Result<(PathBuf, Vec<String>), String> {
    let extension = executable
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if ["js", "mjs", "cjs"]
        .iter()
        .any(|value| extension.eq_ignore_ascii_case(value))
    {
        let node = node_path
            .map(Path::to_path_buf)
            .or_else(|| program_on_path("node.exe"))
            .ok_or("Node.js executable was not found")?;
        let mut forwarded = vec![path_to_string(executable)];
        forwarded.extend_from_slice(arguments);
        return Ok((node, forwarded));
    }
    if extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat") {
        let source =
            fs::read_to_string(executable).map_err(|_| "Unable to read CLI startup wrapper")?;
        let pattern = regex::Regex::new(r#"(?i)"%dp0%[\\/]([^"\r\n]+\.(?:js|mjs|cjs))""#).unwrap();
        let script = pattern
            .captures(&source)
            .and_then(|capture| capture.get(1))
            .filter(|_| source.to_ascii_lowercase().contains("node"))
            .ok_or("This batch wrapper cannot safely forward literal arguments. Select the CLI executable or its JavaScript entry point instead")?;
        let directory = executable.parent().ok_or("CLI wrapper directory is missing")?;
        let script = directory.join(script.as_str());
        if !script.is_file() {
            return Err("CLI wrapper entry point was not found".into());
        }
        let node = directory.join("node.exe");
        let node = if node.is_file() {
            node
        } else {
            node_path
                .map(Path::to_path_buf)
                .or_else(|| program_on_path("node.exe"))
                .ok_or("Node.js executable was not found")?
        };
        let mut forwarded = vec![path_to_string(&script)];
        forwarded.extend_from_slice(arguments);
        return Ok((node, forwarded));
    }
    Ok((executable.to_path_buf(), arguments.to_vec()))
}

pub fn windows_encoded_script(script: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

#[cfg(windows)]
pub fn windows_literal_cli_command(
    executable: &Path,
    arguments: &[String],
) -> Result<Command, String> {
    let (executable, arguments) = windows_literal_cli_invocation(executable, arguments)?;
    if executable
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ps1"))
    {
        let mut command = Command::new(windows_powershell_executable());
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &windows_encoded_script(&windows_powershell_script_invocation(
                &executable,
                &arguments,
            )),
        ]);
        return Ok(command);
    }
    let mut command = Command::new(executable);
    command.args(arguments);
    Ok(command)
}

pub fn json_positive_u64(value: &serde_json::Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
}

pub fn is_codex_reasoning_level(value: &str) -> bool {
    matches!(
        value,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    )
}

pub fn parse_modalities(value: &serde_json::Value) -> Option<Vec<String>> {
    let raw = value
        .get("input_modalities")
        .or_else(|| value.get("inputModalities"))
        .or_else(|| value.get("supported_input_modalities"))
        .or_else(|| value.get("supportedInputModalities"))
        .and_then(serde_json::Value::as_array)?;
    let mut seen = HashSet::new();
    let modalities = raw
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .filter(|value| matches!(value.as_str(), "text" | "image"))
        .filter(|value| seen.insert(value.clone()))
        .collect::<Vec<_>>();
    (!modalities.is_empty()).then_some(modalities)
}

pub fn format_agent_models_error(status: u16, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let message = value
            .get("error")
            .and_then(|error| {
                error
                    .as_str()
                    .or_else(|| error.get("message").and_then(serde_json::Value::as_str))
            })
            .or_else(|| value.get("message").and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|message| !message.is_empty());
        if let Some(message) = message {
            return format!("Failed to get local model list ({status}): {message}");
        }
    }
    let body = body.trim();
    if body.is_empty() {
        format!("Failed to get local model list ({status})")
    } else {
        format!(
            "Failed to get local model list ({status}): {}",
            truncate_for_error(body)
        )
    }
}

pub fn validate_agent_model(value: &str) -> Result<String, String> {
    let model = value.trim();
    if model.is_empty() {
        return Err("Select a model first".to_string());
    }
    if model.len() > 240 || model.chars().any(char::is_control) {
        return Err("Invalid model name format".to_string());
    }
    Ok(model.to_string())
}

pub fn resolve_available_agent_model(
    models: &[AgentModelOption],
    model: &str,
) -> Result<String, String> {
    if models.is_empty() {
        return Err(
            "The current kernel has no selectable models, so configuration changes cannot be applied"
                .to_string(),
        );
    }
    models
        .iter()
        .find(|available| available.name.eq_ignore_ascii_case(model))
        .map(|available| available.name.clone())
        .ok_or_else(|| {
            format!(
                "Model {model} is not in the current list of available models. Refresh and select it again"
            )
        })
}

pub async fn fetch_agent_model_payload(
    port: u16,
    api_key: &str,
) -> Result<serde_json::Value, String> {
    if port == 0 {
        return Err("Invalid kernel port".to_string());
    }
    let tls_enabled =
        crate::remote_cpa::AGENT_ORIGIN.try_with(|_| ()).is_err() && managed_core_tls_enabled();
    let client = crate::shared_http_client("", tls_enabled, false)
        .map_err(|error| format!("Failed to create model list client: {error}"))?;
    let base_url = managed_core_loopback_origin(port);
    let endpoints = [format!("{base_url}/v1/models"), format!("{base_url}/models")];

    for (index, endpoint) in endpoints.iter().enumerate() {
        let response = client
            .get(endpoint)
            .timeout(Duration::from_secs(15))
            .bearer_auth(api_key)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, cpa_user_agent())
            .send()
            .await
            .map_err(|error| format!("Failed to request local model list: {error}"))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| format!("Failed to read local model list: {error}"))?;
        if status.is_success() {
            let payload = serde_json::from_str::<serde_json::Value>(&body).map_err(|error| {
                format!(
                    "Failed to parse local model list: {error}; body={}",
                    truncate_for_error(&body)
                )
            })?;
            return Ok(payload);
        }

        let can_try_legacy_path = index == 0 && matches!(status.as_u16(), 404 | 405);
        if !can_try_legacy_path {
            return Err(format_agent_models_error(status.as_u16(), &body));
        }
    }

    Err("Local kernel does not support the model list endpoint".to_string())
}

pub fn append_agent_model_option(
    models: &mut Vec<AgentModelOption>,
    name: &str,
    alias: Option<String>,
    is_alias: bool,
    context_window: Option<u64>,
    input_modalities: Option<Vec<String>>,
    harness_metadata: Option<serde_json::Value>,
) {
    let name = name.trim();
    if name.is_empty()
        || models
            .iter()
            .any(|model| model.name.eq_ignore_ascii_case(name))
    {
        return;
    }
    let alias = alias
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(name))
        .map(str::to_string);
    models.push(AgentModelOption {
        input_modalities,
        reasoning_levels: Vec::new(),
        harness_metadata,
        name: name.to_string(),
        alias,
        is_alias,
        context_window,
    });
}

pub fn extract_model_catalog_entries(
    payload: &serde_json::Value,
) -> Result<std::borrow::Cow<'_, [serde_json::Value]>, String> {
    if let Some(entries) = payload
        .as_array()
        .or_else(|| payload.get("data").and_then(serde_json::Value::as_array))
        .or_else(|| payload.get("models").and_then(serde_json::Value::as_array))
    {
        return Ok(std::borrow::Cow::Borrowed(entries));
    }
    if let Some(models) = payload.get("models").and_then(serde_json::Value::as_object) {
        let entries = models
            .iter()
            .map(|(id, value)| {
                let mut entry = value.as_object().cloned().unwrap_or_default();
                entry.entry("id").or_insert(serde_json::json!(id));
                serde_json::Value::Object(entry)
            })
            .collect::<Vec<_>>();
        return Ok(std::borrow::Cow::Owned(entries));
    }
    Err("Local model list response is missing a data array or models catalog".to_string())
}

pub fn parse_agent_model_options_with_metadata(
    payload: &serde_json::Value,
    mut extract_harness_metadata: impl FnMut(&serde_json::Value) -> Option<serde_json::Value>,
) -> Result<Vec<AgentModelOption>, String> {
    let source = extract_model_catalog_entries(payload)?;
    let mut models = Vec::with_capacity(source.len());
    let mut seen = HashSet::with_capacity(source.len());
    let mut push_unique = |name: &str,
                           alias: Option<String>,
                           is_alias: bool,
                           context_window: Option<u64>,
                           input_modalities: Option<Vec<String>>,
                           harness_metadata: Option<serde_json::Value>| {
        let name = name.trim();
        if name.is_empty() || !seen.insert(name.to_ascii_lowercase()) {
            return;
        }
        let alias = alias
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(name))
            .map(str::to_string);
        models.push(AgentModelOption {
            input_modalities,
            reasoning_levels: Vec::new(),
            harness_metadata,
            name: name.to_string(),
            alias,
            is_alias,
            context_window,
        });
    };
    for item in source.iter() {
        let name = if let Some(name) = item.as_str() {
            name.trim().to_string()
        } else {
            ["id", "name", "model", "value"]
                .into_iter()
                .find_map(|key| item.get(key).and_then(serde_json::Value::as_str))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        let display_name = ["display_name", "displayName", "name"]
            .into_iter()
            .find_map(|key| item.get(key).and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(&name))
            .map(str::to_string);
        let model_alias = item
            .get("alias")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case(&name))
            .map(str::to_string);
        let keep_original = item
            .get("fork")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let context_window = [
            "context_length",
            "contextLength",
            "ContextLength",
            "context_window",
            "contextWindow",
            "max_input_tokens",
            "maxInputTokens",
            "input_token_limit",
            "inputTokenLimit",
        ]
        .into_iter()
        .find_map(|key| item.get(key).and_then(json_positive_u64));
        let input_modalities = parse_modalities(item).or_else(|| {
            parse_modalities(&serde_json::json!({"input_modalities": item.get("input")}))
        });
        let harness_metadata = extract_harness_metadata(item);

        if let Some(model_alias) = model_alias {
            if keep_original {
                push_unique(
                    &name,
                    display_name,
                    false,
                    context_window,
                    input_modalities.clone(),
                    harness_metadata.clone(),
                );
            }
            push_unique(
                &model_alias,
                Some(name),
                true,
                context_window,
                input_modalities,
                harness_metadata,
            );
        } else {
            push_unique(
                &name,
                display_name,
                false,
                context_window,
                input_modalities,
                harness_metadata,
            );
        }
    }
    Ok(models)
}

pub fn parse_agent_model_options_basic(
    payload: &serde_json::Value,
) -> Result<Vec<AgentModelOption>, String> {
    parse_agent_model_options_with_metadata(payload, |_| None)
}

pub async fn fetch_agent_models_basic(
    port: u16,
    api_key: &str,
) -> Result<Vec<AgentModelOption>, String> {
    let payload = fetch_agent_model_payload(port, api_key).await?;
    parse_agent_model_options_basic(&payload)
}

pub fn mark_configured_agent_model_aliases(
    models: &mut [AgentModelOption],
    content: &str,
) -> Result<(), String> {
    let document = serde_norway::from_str::<serde_norway::Value>(content)
        .map_err(|error| format!("Failed to parse kernel YAML configuration: {error}"))?;
    let root = document
        .as_mapping()
        .ok_or_else(|| "Kernel configuration root must be a YAML mapping".to_string())?;
    let index: std::collections::HashMap<String, usize> = models
        .iter()
        .enumerate()
        .map(|(i, m)| (m.name.to_ascii_lowercase(), i))
        .collect();
    let mut mark_one = |configured: &serde_norway::Value| {
        if let Some((source_model, client_model, _)) = configured_model_identity(configured) {
            if !source_model.eq_ignore_ascii_case(&client_model) {
                if let Some(&pos) = index.get(&client_model.to_ascii_lowercase()) {
                    models[pos].is_alias = true;
                    models[pos].alias = Some(source_model);
                }
            }
        }
    };

    for section in MODEL_ALIAS_CONFIG_SECTIONS {
        let Some(providers) = yaml_mapping_value(root, section) else {
            continue;
        };
        let providers = providers
            .as_sequence()
            .ok_or_else(|| format!("{section} must be an array"))?;
        for provider in providers {
            let Some(provider) = provider.as_mapping() else {
                continue;
            };
            if yaml_mapping_value(provider, "disabled") == Some(&serde_norway::Value::Bool(true)) {
                continue;
            }
            let Some(configured_models) = yaml_mapping_value(provider, "models") else {
                continue;
            };
            let configured_models = configured_models
                .as_sequence()
                .ok_or_else(|| format!("{section}.models must be an array"))?;
            for configured in configured_models {
                if configured_model_identity(configured).is_some_and(|(_, client_model, _)| {
                    configured_provider_model_is_enabled(provider, &client_model)
                }) {
                    mark_one(configured);
                }
            }
        }
    }

    if let Some(oauth_aliases) = yaml_mapping_value(root, "oauth-model-alias") {
        let oauth_aliases = oauth_aliases
            .as_mapping()
            .ok_or_else(|| "oauth-model-alias must be a YAML mapping".to_string())?;
        for entries in oauth_aliases.values() {
            if let Some(entries) = entries.as_sequence() {
                for entry in entries {
                    mark_one(entry);
                }
            }
        }
    }
    Ok(())
}

pub fn mark_agent_model_aliases_from_sequence(
    models: &mut [AgentModelOption],
    configured_models: &[serde_norway::Value],
) {
    if models.is_empty() || configured_models.is_empty() {
        return;
    }
    // Use O(1) lookup map when scanning multiple configured aliases against the model catalog.
    if configured_models.len() > 2 && models.len() > 8 {
        let index: std::collections::HashMap<String, usize> = models
            .iter()
            .enumerate()
            .map(|(i, m)| (m.name.to_ascii_lowercase(), i))
            .collect();
        for configured in configured_models {
            let Some((source_model, client_model, _)) = configured_model_identity(configured) else {
                continue;
            };
            if source_model.eq_ignore_ascii_case(&client_model) {
                continue;
            }
            if let Some(&pos) = index.get(&client_model.to_ascii_lowercase()) {
                models[pos].is_alias = true;
                models[pos].alias = Some(source_model);
            }
        }
        return;
    }
    for configured in configured_models {
        let Some((source_model, client_model, _)) = configured_model_identity(configured) else {
            continue;
        };
        if source_model.eq_ignore_ascii_case(&client_model) {
            continue;
        }
        if let Some(model) = models.iter_mut().find(|m| m.name.eq_ignore_ascii_case(&client_model)) {
            model.is_alias = true;
            model.alias = Some(source_model);
        }
    }
}

pub fn parse_codex_model_definitions(
    payload: &serde_json::Value,
) -> Result<Vec<CodexModelDefinition>, String> {
    let source = payload
        .as_array()
        .or_else(|| payload.get("models").and_then(serde_json::Value::as_array))
        .or_else(|| payload.get("data").and_then(serde_json::Value::as_array))
        .ok_or_else(|| {
            "Codex model definition response is missing a models or data array".to_string()
        })?;
    let mut definitions = Vec::with_capacity(source.len());
    let mut seen_ids = HashSet::with_capacity(source.len());
    for item in source {
        let id = ["id", "ID", "name"]
            .into_iter()
            .find_map(|key| item.get(key).and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let Some(id) = id else {
            continue;
        };
        if !seen_ids.insert(id.to_ascii_lowercase()) {
            continue;
        }
        let display_name = ["display_name", "displayName", "DisplayName"]
            .into_iter()
            .find_map(|key| item.get(key).and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let description = item
            .get("description")
            .or_else(|| item.get("Description"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let context_window = ["context_length", "contextLength", "ContextLength"]
            .into_iter()
            .find_map(|key| item.get(key).and_then(json_positive_u64));
        let reasoning_levels = item
            .get("thinking")
            .or_else(|| item.get("Thinking"))
            .and_then(|thinking| thinking.get("levels").or_else(|| thinking.get("Levels")))
            .and_then(serde_json::Value::as_array)
            .map(|levels| {
                levels
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::trim)
                    .map(str::to_ascii_lowercase)
                    .filter(|level| is_codex_reasoning_level(level))
                    .fold(Vec::new(), |mut result, level| {
                        if !result.contains(&level) {
                            result.push(level);
                        }
                        result
                    })
            })
            .unwrap_or_default();
        let supports_tools = item
            .get("supported_parameters")
            .or_else(|| item.get("supportedParameters"))
            .or_else(|| item.get("SupportedParameters"))
            .and_then(serde_json::Value::as_array)
            .map(|parameters| {
                parameters.iter().any(|parameter| {
                    parameter
                        .as_str()
                        .is_some_and(|value| value.eq_ignore_ascii_case("tools"))
                })
            });
        definitions.push(CodexModelDefinition {
            id: id.to_string(),
            display_name,
            description,
            context_window,
            reasoning_levels,
            supports_tools,
        });
    }
    Ok(definitions)
}
