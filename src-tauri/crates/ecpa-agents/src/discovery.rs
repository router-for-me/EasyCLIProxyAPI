use super::*;

pub(crate) const AGENT_VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(all(not(target_os = "windows"), not(test)))]
const LOGIN_SHELL_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(all(not(target_os = "windows"), not(test)))]
const LOGIN_SHELL_MISS_CACHE_TTL: Duration = Duration::from_secs(60);
const AGENT_VERSION_PROBE_POLL_INTERVAL: Duration = Duration::from_millis(20);

#[cfg(not(test))]
fn trim_os_path(value: std::ffi::OsString) -> Option<PathBuf> {
    match value.into_string() {
        Ok(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        }
        Err(raw) => (!raw.is_empty()).then(|| PathBuf::from(raw)),
    }
}

pub(crate) fn expand_home_relative_path(home: &Path, path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home.to_path_buf();
    }
    if let Some(suffix) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        return home.join(suffix);
    }
    if trimmed.len() != raw.len() {
        PathBuf::from(trimmed)
    } else {
        path.to_path_buf()
    }
}

#[cfg(not(test))]
pub(crate) fn agent_configuration_environment(name: &str) -> Option<PathBuf> {
    agent_lookup_environment_os(name).and_then(trim_os_path)
}

#[cfg(test)]
pub(crate) fn agent_configuration_environment(_: &str) -> Option<PathBuf> {
    None
}

pub(crate) fn claude_code_config_directory_from_environment(
    home: &Path,
    claude_config_dir: Option<&Path>,
) -> PathBuf {
    claude_config_dir
        .filter(|path| !path.to_string_lossy().trim().is_empty())
        .map(|path| expand_home_relative_path(home, path))
        .unwrap_or_else(|| home.join(".claude"))
}

fn select_existing_yaml_file(directory: &Path, primary: &str, alternate: &str) -> PathBuf {
    let primary_path = directory.join(primary);
    let alternate_path = directory.join(alternate);
    let candidates = [primary_path.clone(), alternate_path];
    candidates
        .iter()
        .find(|path| {
            agent_state_path(std::slice::from_ref(*path))
                .map(|state| state.exists())
                .unwrap_or(false)
        })
        .or_else(|| candidates.iter().find(|path| path.is_file()))
        .cloned()
        .unwrap_or(primary_path)
}

pub fn agent_config_paths(client: AgentClient, home: &Path) -> Vec<PathBuf> {
    match client {
        AgentClient::ClaudeCode => {
            let directory = agent_config_directory("claude-code").unwrap_or_else(|| {
                let env_dir = agent_configuration_environment("CLAUDE_CONFIG_DIR");
                claude_code_config_directory_from_environment(home, env_dir.as_deref())
            });
            let settings = directory.join("settings.json");
            let legacy = directory.join("claude.json");
            let settings_state_exists = agent_state_path(std::slice::from_ref(&settings))
                .map(|path| path.exists())
                .unwrap_or(false);
            let legacy_state_exists = agent_state_path(std::slice::from_ref(&legacy))
                .map(|path| path.exists())
                .unwrap_or(false);
            vec![if settings_state_exists {
                settings
            } else if legacy_state_exists || (!settings.exists() && legacy.exists()) {
                legacy
            } else {
                settings
            }]
        }
        AgentClient::ClaudeDesktop => claude_desktop_config_paths(home),
        AgentClient::Codex => vec![codex_configuration_directory(home).join("config.toml")],
        AgentClient::OpenCode => vec![opencode_config_path(home)],
        AgentClient::OpenClaw => vec![openclaw_agent_config_path(home)],
        AgentClient::Hermes => vec![hermes_agent_config_path(home)],
        AgentClient::DeepSeekHarness => deepseek_harness_config_paths(home),
        AgentClient::WorkBuddy => vec![workbuddy_home(home).join("models.json")],
        AgentClient::StepCode => stepcode_config_paths(home),
        AgentClient::AntigravityCli => antigravity_config_paths(client, home),
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => copilot_config_paths(client, home),
        AgentClient::ZCode => vec![zcode_config_directory(home).join(ZCODE_PROVIDER_CONFIG_FILE)],
        AgentClient::KimiCode => vec![kimi_code_home(home).join(KIMI_CODE_CONFIG_FILE)],
        AgentClient::GrokBuild => vec![grok_build_home(home).join(GROK_BUILD_CONFIG_FILE)],
        AgentClient::Omp => {
            let directory = omp_agent_directory(home);
            vec![
                select_existing_yaml_file(&directory, OMP_MODELS_FILE, "models.yaml"),
                select_existing_yaml_file(&directory, OMP_SETTINGS_FILE, "config.yaml"),
            ]
        }
    }
}

pub(crate) fn opencode_config_path(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("opencode") {
        return select_opencode_config(&directory);
    }
    let custom_config = agent_configuration_environment("OPENCODE_CONFIG");
    let custom_config_dir = agent_configuration_environment("OPENCODE_CONFIG_DIR");
    let xdg_config_home = {
        #[cfg(target_os = "linux")]
        {
            if Path::new("/.flatpak-info").is_file() {
                None
            } else {
                agent_configuration_environment("XDG_CONFIG_HOME")
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            agent_configuration_environment("XDG_CONFIG_HOME")
        }
    };
    opencode_config_path_from_environment_with_dir(
        home,
        custom_config.as_deref(),
        custom_config_dir.as_deref(),
        xdg_config_home.as_deref(),
    )
}

#[cfg(test)]
pub(crate) fn opencode_config_path_from_environment(
    home: &Path,
    custom_config: Option<&Path>,
    xdg_config_home: Option<&Path>,
) -> PathBuf {
    opencode_config_path_from_environment_with_dir(home, custom_config, None, xdg_config_home)
}

pub(crate) fn opencode_config_path_from_environment_with_dir(
    home: &Path,
    custom_config: Option<&Path>,
    custom_config_dir: Option<&Path>,
    xdg_config_home: Option<&Path>,
) -> PathBuf {
    if let Some(path) = custom_config.filter(|path| !path.to_string_lossy().trim().is_empty()) {
        return expand_home_relative_path(home, path);
    }
    if let Some(directory) =
        custom_config_dir.filter(|path| !path.to_string_lossy().trim().is_empty())
    {
        return select_opencode_config(&expand_home_relative_path(home, directory));
    }

    let config_directory = xdg_config_home
        .map(|path| expand_home_relative_path(home, path))
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
        .join("opencode");
    select_opencode_config(&config_directory)
}

fn select_opencode_config(config_directory: &Path) -> PathBuf {
    let json = config_directory.join("opencode.json");
    let jsonc = config_directory.join("opencode.jsonc");
    let candidates = [json.clone(), jsonc];

    candidates
        .iter()
        .find(|path| {
            agent_state_path(std::slice::from_ref(*path))
                .map(|state| state.exists())
                .unwrap_or(false)
        })
        .or_else(|| candidates.iter().find(|path| path.is_file()))
        .cloned()
        .unwrap_or(json)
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

pub(crate) fn openclaw_agent_config_path_from_environment(
    home: &Path,
    custom_config: Option<&Path>,
    state_directory: Option<&Path>,
    openclaw_home: Option<&Path>,
) -> PathBuf {
    if let Some(path) = custom_config.filter(|path| !path.to_string_lossy().trim().is_empty()) {
        return expand_home_relative_path(home, path);
    }

    if let Some(path) = state_directory.filter(|path| !path.to_string_lossy().trim().is_empty()) {
        return expand_home_relative_path(home, path).join("openclaw.json");
    }

    openclaw_home
        .filter(|path| !path.to_string_lossy().trim().is_empty())
        .map(|path| expand_home_relative_path(home, path))
        .unwrap_or_else(|| home.to_path_buf())
        .join(".openclaw")
        .join("openclaw.json")
}

pub(crate) fn kimi_code_home(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("kimi-code") {
        return directory;
    }
    if let Some(custom) = agent_configuration_environment("KIMI_CODE_HOME") {
        return expand_home_relative_path(home, &custom);
    }
    let modern = home.join(".kimi-code");
    if modern.is_dir() {
        return modern;
    }
    let legacy = agent_configuration_environment("KIMI_SHARE_DIR")
        .map(|path| expand_home_relative_path(home, &path))
        .unwrap_or_else(|| home.join(".kimi"));
    if legacy.join(KIMI_CODE_CONFIG_FILE).is_file() {
        return legacy;
    }
    modern
}

pub(crate) fn grok_build_home(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("grok-build") {
        return directory;
    }
    agent_configuration_environment("GROK_HOME")
        .map(|path| expand_home_relative_path(home, &path))
        .unwrap_or_else(|| home.join(".grok"))
}

pub(crate) fn omp_agent_directory(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("omp") {
        return directory;
    }
    let config_dir = agent_configuration_environment("PI_CONFIG_DIR")
        .map(|path| path.to_string_lossy().into_owned());
    let profile = agent_configuration_environment("OMP_PROFILE")
        .or_else(|| agent_configuration_environment("PI_PROFILE"))
        .map(|path| path.to_string_lossy().into_owned());
    let inherited_profile = agent_configuration_environment("PI_PROFILE")
        .map(|path| path.to_string_lossy().into_owned());
    let agent_dir = agent_configuration_environment("PI_CODING_AGENT_DIR");
    omp_agent_directory_from_environment(
        home,
        config_dir.as_deref(),
        profile.as_deref(),
        inherited_profile.as_deref(),
        agent_dir.as_deref(),
    )
}

fn normalize_omp_profile_name(raw: Option<&str>) -> Option<String> {
    let name = raw.unwrap_or_default().trim();
    if name.is_empty() || name == "default" || name.len() > 64 {
        return None;
    }
    let reserved = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved_device = matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (reserved.len() == 4
            && (reserved.starts_with("COM") || reserved.starts_with("LPT"))
            && reserved.as_bytes()[3].is_ascii_digit());
    let valid_start = name.as_bytes()[0].is_ascii_lowercase() || name.as_bytes()[0].is_ascii_digit();
    let valid_chars = name
        .bytes()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c));
    if !valid_start || !valid_chars || name.ends_with('.') || reserved_device {
        return None;
    }
    Some(name.to_string())
}

pub(crate) fn omp_agent_directory_from_environment(
    home: &Path,
    config_dir: Option<&str>,
    profile: Option<&str>,
    inherited_profile: Option<&str>,
    agent_dir: Option<&Path>,
) -> PathBuf {
    let config_dir = config_dir
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(".omp");
    let root = home.join(config_dir.trim_start_matches(['/', '\\']));
    if let Some(profile) = normalize_omp_profile_name(profile) {
        return root.join("profiles").join(profile).join("agent");
    }
    let inherited = normalize_omp_profile_name(inherited_profile);
    let agent_dir = agent_dir.filter(|agent| {
        inherited
            .as_deref()
            .is_none_or(|name| *agent != root.join("profiles").join(name).join("agent"))
    });
    if let Some(agent) = agent_dir.filter(|path| !path.as_os_str().is_empty()) {
        return if agent.is_absolute() {
            agent.to_path_buf()
        } else {
            home.join(agent)
        };
    }
    root.join("agent")
}

pub fn deepseek_harness_home(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("deepseek-harness") {
        return directory;
    }
    agent_configuration_environment("DSH_HOME")
        .map(|path| expand_home_relative_path(home, &path))
        .unwrap_or_else(|| home.join(".dsh"))
}

pub(crate) fn deepseek_harness_config_paths(home: &Path) -> Vec<PathBuf> {
    let directory = deepseek_harness_home(home);
    let candidates = deepseek_harness_cordis_patch_candidates(&directory);
    let managed = candidates
        .iter()
        .filter(|path| deepseek_harness_patch_contains_cpa_config(path))
        .collect::<Vec<_>>();
    let patch = (managed.len() == 1)
        .then(|| managed[0].clone())
        .or_else(|| {
            ["desktop", "web"].into_iter().find_map(|preferred| {
                candidates
                    .iter()
                    .find(|path| {
                        path.parent()
                            .and_then(Path::file_name)
                            .and_then(|name| name.to_str())
                            == Some(preferred)
                    })
                    .cloned()
            })
        })
        .or_else(|| (candidates.len() == 1).then(|| candidates[0].clone()));
    let settings = patch.unwrap_or_else(|| directory.join(DEEPSEEK_HARNESS_SETTINGS_FILE));
    vec![
        settings,
        directory.join(DEEPSEEK_HARNESS_CREDENTIALS_FILE),
    ]
}

fn deepseek_harness_cordis_patch_candidates(directory: &Path) -> Vec<PathBuf> {
    let profiles = directory.join("profiles");
    let Ok(entries) = fs::read_dir(profiles) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let profile = entry.path();
        if !profile.is_dir() {
            continue;
        }
        let yaml = profile.join("cordis.patch.yml");
        let patch = if yaml.is_file() {
            Some(yaml)
        } else {
            let yaml = profile.join("cordis.patch.yaml");
            yaml.is_file().then_some(yaml)
        };
        if let Some(patch) = patch {
            candidates.push(patch);
        }
    }
    candidates.sort();
    candidates
}

fn deepseek_harness_patch_contains_cpa_config(path: &Path) -> bool {
    fs::read_to_string(path)
        .map(|content| content.contains("cpa-gui"))
        .unwrap_or(false)
}

pub(crate) fn read_deepseek_harness_profile_version(home: &Path) -> Option<String> {
    let directory = deepseek_harness_home(home);
    [
        directory.join("profiles/node_modules/@deepseek-ai/dsh/package.json"),
        directory.join("node_modules/@deepseek-ai/dsh/package.json"),
    ]
    .into_iter()
    .find_map(|path| read_package_json_version(&path))
}

pub(crate) fn read_package_json_version(path: &Path) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    let package = serde_json::from_str::<serde_json::Value>(&content).ok()?;
    package
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .map(str::to_string)
}

pub fn pi_agent_directory(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("pi") {
        return directory;
    }
    agent_configuration_environment("PI_CODING_AGENT_DIR")
        .map(|path| expand_home_relative_path(home, &path))
        .unwrap_or_else(|| home.join(".pi/agent"))
}

pub(crate) fn pi_provider_config_path(home: &Path) -> PathBuf {
    pi_agent_directory(home).join(PI_AGENT_CONFIG_FILE)
}

pub(crate) fn pi_provider_settings_path(home: &Path) -> PathBuf {
    pi_agent_directory(home).join(PI_AGENT_SETTINGS_FILE)
}

pub(crate) fn pi_provider_models_cache_path(home: &Path) -> PathBuf {
    pi_agent_directory(home).join(PI_AGENT_MODELS_CACHE_FILE)
}

pub(crate) fn pi_provider_package_json_path(home: &Path) -> PathBuf {
    pi_agent_directory(home)
        .join("npm/node_modules/@router-for-me/pi-cliproxyapi-provider/package.json")
}

pub(crate) fn read_pi_provider_version(home: &Path) -> Result<Option<String>, String> {
    let path = pi_provider_package_json_path(home);
    if !path.is_file() {
        return Ok(None);
    }
    let content = fs::read_to_string(&path).map_err(|error| {
        format!(
            "Failed to read Pi provider package.json {}: {error}",
            path_to_string(&path)
        )
    })?;
    let package = serde_json::from_str::<serde_json::Value>(&content).map_err(|error| {
        format!(
            "Failed to parse Pi provider package.json {}: {error}",
            path_to_string(&path)
        )
    })?;
    Ok(package
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string))
}

pub(crate) fn parse_pi_provider_latest_version(
    payload: &serde_json::Value,
) -> Result<String, String> {
    payload
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "Invalid Pi provider version returned by npm registry".to_string())
}

pub(crate) async fn fetch_pi_provider_latest_version(proxy_url: &str) -> Result<String, String> {
    let client = build_http_client_with_proxy(
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(12)),
        proxy_url,
        "Failed to create Pi provider update check client",
    )?;
    let response = client
        .get(PI_CLIPROXYAPI_NPM_LATEST_URL)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, app_user_agent())
        .send()
        .await
        .map_err(|error| format!("Failed to query latest Pi provider version: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "Failed to query latest Pi provider version: HTTP {}",
            status.as_u16()
        ));
    }
    let payload = response
        .json::<serde_json::Value>()
        .await
        .map_err(|error| format!("Failed to parse latest Pi provider version: {error}"))?;
    parse_pi_provider_latest_version(&payload)
}

pub(crate) fn pi_provider_update_available(installed: &str, latest: &str) -> Result<bool, String> {
    let parse = |value: &str| {
        semver::Version::parse(value.trim().trim_start_matches('v'))
            .map_err(|error| format!("Failed to parse Pi provider version {value}: {error}"))
    };
    Ok(parse(latest)? > parse(installed)?)
}

pub(crate) fn pi_package_source_matches(value: &str) -> bool {
    let value = value.trim();
    value == PI_CLIPROXYAPI_PACKAGE || value.starts_with(&format!("{PI_CLIPROXYAPI_PACKAGE}@"))
}

pub(crate) fn read_pi_settings(home: &Path) -> Result<Option<serde_json::Value>, String> {
    let path = pi_provider_settings_path(home);
    if !path.is_file() {
        return Ok(None);
    }
    let content = fs::read_to_string(&path).map_err(|error| {
        format!(
            "Failed to read Pi settings.json {}: {error}",
            path_to_string(&path)
        )
    })?;
    serde_json::from_str::<serde_json::Value>(&content)
        .map(Some)
        .map_err(|error| {
            format!(
                "Failed to parse Pi settings.json {}: {error}",
                path_to_string(&path)
            )
        })
}

pub(crate) fn pi_settings_contains_provider(settings: &serde_json::Value) -> bool {
    settings
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|packages| {
            packages.iter().any(|package| {
                package.as_str().is_some_and(pi_package_source_matches)
                    || package
                        .get("source")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(pi_package_source_matches)
            })
        })
}

pub(crate) fn pi_provider_package_installed(home: &Path) -> Result<bool, String> {
    Ok(read_pi_settings(home)?
        .as_ref()
        .is_some_and(pi_settings_contains_provider))
}

pub(crate) fn build_pi_provider_config(
    existing: Option<&str>,
    base_url: &str,
    api_key: &str,
) -> Result<String, String> {
    let mut root = match existing.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => serde_json::from_str::<serde_json::Value>(value)
            .map_err(|error| format!("Failed to parse Pi CLIProxyAPI configuration: {error}"))?,
        None => serde_json::json!({}),
    };
    let object = root
        .as_object_mut()
        .ok_or_else(|| "Pi CLIProxyAPI configuration root must be a JSON object".to_string())?;
    object.insert("baseUrl".to_string(), serde_json::json!(base_url));
    object.insert("apiKey".to_string(), serde_json::json!(api_key));
    let mut rendered = serde_json::to_string_pretty(&root)
        .map_err(|error| format!("Failed to generate Pi CLIProxyAPI configuration: {error}"))?;
    rendered.push('\n');
    Ok(rendered)
}

pub(crate) fn build_pi_provider_settings(
    existing: &str,
    default_model: &str,
) -> Result<String, String> {
    let default_model = default_model.trim();
    if default_model.is_empty() {
        return Err("Pi default model cannot be empty".to_string());
    }
    let mut root = serde_json::from_str::<serde_json::Value>(existing)
        .map_err(|error| format!("Failed to parse Pi settings.json: {error}"))?;
    let object = root
        .as_object_mut()
        .ok_or_else(|| "Pi settings.json root must be a JSON object".to_string())?;
    let packages = object
        .entry("packages")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .ok_or_else(|| "Pi settings.json packages must be an array".to_string())?;
    if !packages.iter().any(|package| {
        package.as_str().is_some_and(pi_package_source_matches)
            || package
                .get("source")
                .and_then(serde_json::Value::as_str)
                .is_some_and(pi_package_source_matches)
    }) {
        packages.push(serde_json::json!(PI_CLIPROXYAPI_PACKAGE));
    }
    object.insert(
        "defaultProvider".to_string(),
        serde_json::json!(PI_CLIPROXYAPI_PROVIDER_ID),
    );
    object.insert("defaultModel".to_string(), serde_json::json!(default_model));
    let mut rendered = serde_json::to_string_pretty(&root)
        .map_err(|error| format!("Failed to generate Pi settings.json: {error}"))?;
    rendered.push('\n');
    Ok(rendered)
}

pub fn inspect_pi_provider_status_with_executable(
    home: &Path,
    port: u16,
    api_key: &str,
    executable_override: Option<&Path>,
) -> AgentConfigStatus {
    let config_path = pi_provider_config_path(home);
    let settings_path = pi_provider_settings_path(home);
    let (executable, cli_version) = if let Some(path) = executable_override.filter(|path| path.is_file()) {
        let version = read_agent_version(path, home);
        (Some(path.to_path_buf()), version)
    } else {
        resolve_cli_executable_and_version(find_pi_executable_candidates(home), home)
    };
    let mut errors = Vec::new();
    let (plugin_installed, default_provider_matches, current_model) = match read_pi_settings(home) {
        Ok(Some(settings)) => {
            let plugin_installed = pi_settings_contains_provider(&settings);
            let default_provider_matches = settings
                .get("defaultProvider")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|value| value.trim() == PI_CLIPROXYAPI_PROVIDER_ID);
            let current_model = settings
                .get("defaultModel")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            (plugin_installed, default_provider_matches, current_model)
        }
        Ok(None) => (false, false, None),
        Err(error) => {
            errors.push(error);
            (false, false, None)
        }
    };
    let mut credentials_match = false;
    if config_path.is_file() {
        match fs::read_to_string(&config_path)
            .map_err(|error| format!("Failed to read Pi CLIProxyAPI configuration: {error}"))
            .and_then(|content| {
                let root = serde_json::from_str::<serde_json::Value>(&content)
                    .map_err(|error| format!("Failed to parse Pi CLIProxyAPI configuration: {error}"))?;
                let object = root
                    .as_object()
                    .ok_or_else(|| "Pi CLIProxyAPI configuration root must be a JSON object".to_string())?;
                let expected_base_url = agent_effective_loopback_origin(PI_AGENT_ID, port);
                credentials_match = object
                    .get("baseUrl")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|value| value.trim() == expected_base_url)
                    && object.get("apiKey").and_then(serde_json::Value::as_str) == Some(api_key);
                Ok(())
            }) {
            Ok(()) => {}
            Err(error) => errors.push(error),
        }
    }
    let config_exists = config_path.is_file() || settings_path.is_file();
    let config_valid = errors.is_empty();
    let configured = plugin_installed
        && credentials_match
        && default_provider_matches
        && current_model.is_some()
        && config_valid;
    let mut warnings = Vec::new();
    if executable.is_some() && !plugin_installed && config_valid {
        warnings.push("Pi CLIProxyAPI provider plugin is not installed".to_string());
    } else if plugin_installed
        && (!credentials_match || !default_provider_matches || current_model.is_none())
        && config_valid
        && config_exists
    {
        warnings.push(
            "Pi plugin configuration is incomplete. Use “Apply Configuration” to rewrite the credentials, default provider, and default model".to_string(),
        );
    }
    if executable.is_none() && config_exists {
        warnings.push(
            "Only a Pi configuration file was detected. You can still edit the configuration and connect it to CPA, but launch functionality is unavailable".to_string(),
        );
    }
    let modification_state = if configured {
        "applied"
    } else {
        "unconfigured"
    };
    let error = errors.into_iter().next();
    let plugin_version = read_pi_provider_version(home).ok().flatten();
    AgentConfigStatus {
        id: PI_AGENT_ID.to_string(),
        name: PI_AGENT_NAME.to_string(),
        supported_platform: true,
        installed: executable.is_some(),
        plugin_installed,
        launch_targets: executable
            .as_ref()
            .map(|path| {
                vec![AgentLaunchTarget {
                    id: "cli".to_string(),
                    label: PI_AGENT_NAME.to_string(),
                    detail: path_to_string(path),
                }]
            })
            .unwrap_or_default(),
        version: cli_version.clone(),
        cli_version,
        app_version: None,
        plugin_version,
        config_paths: vec![path_to_string(&config_path), path_to_string(&settings_path)],
        config_exists,
        config_valid,
        configured,
        configuration_synchronized: configured,
        connection_state: agent_connection_state(
            configured,
            config_valid,
            Ok(config_path.is_file() || default_provider_matches),
        )
        .into(),
        current_model: current_model.clone(),
        current_api_key: if configured { Some(api_key.to_string()) } else { None },
        oauth_configuration: false,
        codex_native_oauth: false,
        codex_openai_provider: false,
        codex_remote_compaction: false,
        modification_enabled: configured,
        modification_state: modification_state.to_string(),
        backup_available: false,
        applied_model: current_model,
        claude_code_model_mappings: None,
        claude_desktop_model_mappings: None,
        warnings,
        error,
    }
}

pub(crate) fn install_pi_provider_inner(
    home: &Path,
    executable: &Path,
    port: u16,
    api_key: &str,
    default_model: &str,
    proxy_url: &str,
) -> Result<AgentConfigActionResult, String> {
    if port == 0 {
        return Err("Invalid kernel port".to_string());
    }
    if api_key.trim().is_empty() {
        return Err("EasyCLIProxyAPI has no available API key".to_string());
    }
    let settings_path = pi_provider_settings_path(home);
    let mut changed_files = Vec::new();
    if !pi_provider_package_installed(home)? {
        config_package_operation(home, "plugin-install", || {
            install_pi_package(executable, home, proxy_url)
        })?;
        changed_files.push(path_to_string(&settings_path));
    }

    let mut result = repair_pi_provider_inner(home, port, api_key, default_model)?;
    changed_files.extend(result.changed_files);
    result.changed_files = changed_files;
    Ok(result)
}

pub(crate) fn configure_pi_provider_without_cli_inner(
    home: &Path,
    port: u16,
    api_key: &str,
    default_model: &str,
) -> Result<AgentConfigActionResult, String> {
    if port == 0 {
        return Err("Invalid kernel port".to_string());
    }
    if api_key.trim().is_empty() {
        return Err("EasyCLIProxyAPI has no available API key".to_string());
    }
    let settings_path = pi_provider_settings_path(home);
    config_package_operation(home, "plugin-config", || {
        let settings = if settings_path.is_file() {
            fs::read_to_string(&settings_path).map_err(|error| {
                format!(
                    "Failed to read Pi settings.json {}: {error}",
                    path_to_string(&settings_path)
                )
            })?
        } else {
            "{}".to_string()
        };
        let rendered = build_pi_provider_settings(&settings, default_model)?;
        write_bytes_directly(&settings_path, rendered.as_bytes())
    })?;
    repair_pi_provider_inner(home, port, api_key, default_model)
}

pub(crate) fn repair_pi_provider_inner(
    home: &Path,
    port: u16,
    api_key: &str,
    default_model: &str,
) -> Result<AgentConfigActionResult, String> {
    if port == 0 {
        return Err("Core port is invalid".to_string());
    }
    if api_key.trim().is_empty() {
        return Err("EasyCLIProxyAPI has no usable API key".to_string());
    }
    let config_path = pi_provider_config_path(home);
    let settings_path = pi_provider_settings_path(home);
    let _guard = AGENT_CONFIG_FILE_LOCK
        .lock()
        .map_err(|_| "Configuration file lock is poisoned")?;
    let before = config_images(&config_paths(PI_AGENT_ID, home)?)?;
    validate_config_images(&before)?;
    if !pi_provider_package_installed(home)? {
        return Err("Pi CLIProxyAPI provider is not installed".to_string());
    }
    let existing = if config_path.is_file() {
        Some(fs::read_to_string(&config_path).map_err(|error| {
            format!(
                "Failed to read Pi CLIProxyAPI configuration {}: {error}",
                path_to_string(&config_path)
            )
        })?)
    } else {
        None
    };
    let base_url = agent_effective_loopback_origin(PI_AGENT_ID, port);
    let rendered = build_pi_provider_config(existing.as_deref(), &base_url, api_key)?;
    let settings = fs::read_to_string(&settings_path).map_err(|error| {
        format!(
            "Failed to read Pi settings.json {}: {error}",
            path_to_string(&settings_path)
        )
    })?;
    let rendered_settings = build_pi_provider_settings(&settings, default_model)?;
    let cache_path = pi_provider_models_cache_path(home);
    match fs::remove_file(&cache_path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!(
                "Failed to clear Pi model cache {}: {error}",
                path_to_string(&cache_path)
            ))
        }
        _ => {}
    }
    config_updates(
        PI_AGENT_ID,
        home,
        &before,
        &[
            AgentFileUpdate {
                path: config_path,
                after: rendered,
            },
            AgentFileUpdate {
                path: settings_path,
                after: rendered_settings,
            },
        ],
        "update",
        Some(default_model.to_string()),
        None,
    )
}

pub(crate) fn update_pi_provider_inner(
    home: &Path,
    executable: &Path,
    port: u16,
    api_key: &str,
    default_model: &str,
    proxy_url: &str,
) -> Result<AgentConfigActionResult, String> {
    if !pi_provider_package_installed(home)? {
        return Err("Pi CLIProxyAPI provider plugin is not installed".to_string());
    }
    config_package_operation(home, "plugin-update", || {
        update_pi_package(executable, home, proxy_url)
    })?;
    let mut result = repair_pi_provider_inner(home, port, api_key, default_model)?;
    result.outcome = "updated".to_string();
    Ok(result)
}

pub(crate) fn uninstall_pi_provider_inner(
    home: &Path,
    executable: &Path,
) -> Result<AgentConfigActionResult, String> {
    if !pi_provider_package_installed(home)? {
        return Ok(action_result(
            "not-installed",
            false,
            None,
            Vec::new(),
            Vec::new(),
        ));
    }
    config_package_operation(home, "plugin-remove", || {
        remove_pi_package(executable, home)
    })?;
    Ok(action_result(
        "removed",
        false,
        None,
        vec![path_to_string(&pi_provider_settings_path(home))],
        Vec::new(),
    ))
}

pub fn agent_command_path(
    home: &Path,
    executable: &Path,
) -> Result<std::ffi::OsString, String> {
    let mut directories = agent_executable_directories(home);
    if let Some(executable_directory) = executable
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
    {
        directories.retain(|directory| directory != executable_directory);
        directories.insert(0, executable_directory.to_path_buf());
    }

    env::join_paths(directories).map_err(|error| format!("Failed to construct agent command PATH: {error}"))
}

pub fn configure_agent_command_environment(
    command: &mut Command,
    home: &Path,
    executable: &Path,
) -> Result<(), String> {
    sanitize_host_command_environment(command);
    command.env("PATH", agent_command_path(home, executable)?);
    #[cfg(all(not(target_os = "windows"), not(test)))]
    apply_login_shell_forwarded_vars(command);
    Ok(())
}

pub(crate) fn install_pi_package(
    executable: &Path,
    home: &Path,
    proxy_url: &str,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut command = windows_command_for_executable(executable, false);
    #[cfg(not(target_os = "windows"))]
    let mut command = Command::new(executable);

    command
        .arg("install")
        .arg(PI_CLIPROXYAPI_PACKAGE)
        .current_dir(home)
        .stdin(Stdio::null());
    configure_background_command(&mut command);
    configure_networked_command(&mut command, proxy_url);
    configure_agent_command_environment(&mut command, home, executable)?;
    let output = command
        .output()
        .map_err(|error| format!("Failed to run Pi plugin installation: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    Err(format!(
        "Pi CLIProxyAPI provider plugin installation failed{}",
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    ))
}

pub(crate) fn update_pi_package(
    executable: &Path,
    home: &Path,
    proxy_url: &str,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut command = windows_command_for_executable(executable, false);
    #[cfg(not(target_os = "windows"))]
    let mut command = Command::new(executable);

    command
        .arg("update")
        .arg("--extension")
        .arg(PI_CLIPROXYAPI_PACKAGE)
        .current_dir(home)
        .stdin(Stdio::null());
    configure_background_command(&mut command);
    configure_networked_command(&mut command, proxy_url);
    configure_agent_command_environment(&mut command, home, executable)?;
    let output = command
        .output()
        .map_err(|error| format!("Failed to run Pi plugin update: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    Err(format!(
        "Pi CLIProxyAPI provider plugin update failed{}",
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    ))
}

pub(crate) fn remove_pi_package(executable: &Path, home: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut command = windows_command_for_executable(executable, false);
    #[cfg(not(target_os = "windows"))]
    let mut command = Command::new(executable);

    command
        .arg("remove")
        .arg(PI_CLIPROXYAPI_PACKAGE)
        .current_dir(home)
        .stdin(Stdio::null());
    configure_background_command(&mut command);
    configure_agent_command_environment(&mut command, home, executable)?;
    let output = command
        .output()
        .map_err(|error| format!("Failed to run Pi plugin uninstall: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    Err(format!(
        "Pi CLIProxyAPI provider plugin uninstall failed{}",
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    ))
}

pub fn codex_configuration_directory(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("codex") {
        return directory;
    }
    agent_configuration_environment("CODEX_HOME")
        .map(|path| expand_home_relative_path(home, &path))
        .unwrap_or_else(|| home.join(".codex"))
}

// ZCode (v2.x+) lets users move its data directory; the chosen root is recorded
// as `dataBaseDir` in ~/.zcode/v2/setting.json and the provider configuration
// lives under `<dataBaseDir>/.zcode/v2/`. Fall back to the default location when
// the setting is missing or unreadable.
pub(crate) fn zcode_config_directory(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("zcode") {
        return directory;
    }
    if let Some(custom) = agent_configuration_environment("ZCODE_HOME") {
        return expand_home_relative_path(home, &custom).join(".zcode/v2");
    }
    if let Some(custom) = zcode_data_base_dir(home) {
        return custom.join(".zcode/v2");
    }
    home.join(".zcode/v2")
}

pub(crate) fn zcode_data_base_dir(home: &Path) -> Option<PathBuf> {
    let settings_path = home.join(".zcode/v2").join("setting.json");
    let content = fs::read_to_string(settings_path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&content).ok()?;
    let raw = value.get("dataBaseDir")?.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return None;
    }
    Some(path)
}

pub(crate) fn current_codex_oauth_configuration(home: &Path) -> Result<bool, String> {
    let path = codex_configuration_directory(home).join("config.toml");
    if !path.is_file() {
        return Ok(false);
    }
    let root: toml::Value = toml::from_str(
        &fs::read_to_string(&path).map_err(|error| format!("Failed to read Codex configuration: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse Codex configuration: {error}"))?;
    Ok(root
        .get("model_providers")
        .and_then(toml::Value::as_table)
        .and_then(|providers| providers.get(MANAGED_AGENT_PROVIDER_ID))
        .and_then(toml::Value::as_table)
        .and_then(|provider| provider.get("requires_openai_auth"))
        .and_then(toml::Value::as_bool)
        == Some(true))
}

pub(crate) fn codex_auth_file_has_oauth_tokens(path: &Path) -> bool {
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(root) = serde_json::from_str::<serde_json::Value>(&content) else {
        return false;
    };
    codex_has_oauth_tokens(root.get("tokens"))
        && match root.get("auth_mode").and_then(serde_json::Value::as_str) {
            Some("chatgpt") => true,
            None => root.get("OPENAI_API_KEY").is_none_or(serde_json::Value::is_null),
            _ => false,
        }
}

pub(crate) fn codex_auth_file_has_api_key(path: &Path, api_key: &str) -> bool {
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(root) = serde_json::from_str::<serde_json::Value>(&content) else {
        return false;
    };
    let api_key_matches = root
        .get("OPENAI_API_KEY")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|value| value == api_key);
    let mode_matches = root
        .get("auth_mode")
        .is_none_or(|value| value.as_str() == Some("apikey"));
    api_key_matches && mode_matches
}

pub(crate) fn validate_codex_oauth_login(home: &Path) -> Result<(), String> {
    if validate_codex_oauth_login_at(&codex_configuration_directory(home).join("auth.json")).is_ok()
    {
        return Ok(());
    }
    available_codex_oauth_auth(home).map(|_| ())
}

pub(crate) fn validate_codex_oauth_login_at(auth_path: &Path) -> Result<(), String> {
    if codex_auth_file_has_oauth_tokens(auth_path) {
        Ok(())
    } else {
        Err(CODEX_OAUTH_LOGIN_REQUIRED_ERROR.to_string())
    }
}

pub(crate) fn clear_codex_config_files(home: &Path) -> Result<Vec<String>, String> {
    let mut paths = config_paths("codex", home)?;
    paths.push(codex_configuration_directory(home).join(CODEX_NATIVE_OAUTH_STATE_FILE));
    let before = config_images(&paths)?;
    let mut after = before.clone();
    for (path, bytes) in &mut after {
        if path.file_name().and_then(|v| v.to_str()).is_some_and(|v| {
            v == "auth.json" || v == "config.toml" || v == CODEX_NATIVE_OAUTH_STATE_FILE
        }) {
            *bytes = None;
        }
    }
    Ok(commit_config("codex", &paths, &before, &after, "clear", None)?.changed_files)
}

pub(crate) fn codex_model_catalog_path(home: &Path) -> PathBuf {
    codex_configuration_directory(home).join(CODEX_MODEL_CATALOG_FILE)
}

pub(crate) fn expected_agent_record_paths(client: AgentClient, paths: &[PathBuf]) -> Vec<PathBuf> {
    if client == AgentClient::Codex && paths.len() == 1 {
        let mut expected = paths.to_vec();
        expected.push(paths[0].with_file_name(CODEX_MODEL_CATALOG_FILE));
        expected.push(paths[0].with_file_name("auth.json"));
        expected
    } else {
        paths.to_vec()
    }
}

pub(crate) fn claude_desktop_config_paths(_home: &Path) -> Vec<PathBuf> {
    if let Some(directory) = agent_config_directory("claude-desktop") {
        return claude_desktop_config_paths_from_directories(
            directory.clone(),
            directory.join("Claude-3p"),
        );
    }
    #[cfg(target_os = "macos")]
    let (normal, threep) = {
        let support = _home.join("Library/Application Support");
        (support.join("Claude"), support.join("Claude-3p"))
    };
    #[cfg(target_os = "windows")]
    {
        let local = agent_configuration_environment("LOCALAPPDATA")
            .unwrap_or_else(|| _home.join("AppData/Local"));
        claude_desktop_config_paths_from_local_app_data(&local)
    }
    #[cfg(target_os = "linux")]
    let (normal, threep) = {
        let xdg_config_home = agent_configuration_environment("XDG_CONFIG_HOME");
        let config_home = linux_claude_desktop_config_dir_from_home(
            _home,
            xdg_config_home.as_deref(),
            Path::new("/.flatpak-info").is_file(),
        );
        (config_home.join("Claude"), config_home.join("Claude-3p"))
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    return Vec::new();

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        claude_desktop_config_paths_from_directories(normal, threep)
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_claude_desktop_config_dir_from_home(
    home: &Path,
    xdg_config_home: Option<&Path>,
    running_in_flatpak: bool,
) -> PathBuf {
    if running_in_flatpak {
        return home.join(".config");
    }
    xdg_config_home
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".config"))
}

pub(crate) fn claude_desktop_config_paths_from_directories(
    normal: PathBuf,
    threep: PathBuf,
) -> Vec<PathBuf> {
    let library = threep.join("configLibrary");
    vec![
        normal.join("claude_desktop_config.json"),
        threep.join("claude_desktop_config.json"),
        library.join(format!("{CLAUDE_DESKTOP_PROFILE_ID}.json")),
        library.join("_meta.json"),
    ]
}

#[cfg(any(target_os = "windows", test))]
pub(crate) const CLAUDE_DESKTOP_APPX_PREFIXES: &[&str] = &[
    "Claude",
    "Anthropic.Claude",
    "AnthropicPBC.Claude",
    "ClaudeDesktop",
    "ClaudeBeta",
    "ClaudeCanary",
];

#[cfg(any(target_os = "windows", test))]
pub(crate) fn claude_desktop_appx_name_matches(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    CLAUDE_DESKTOP_APPX_PREFIXES.iter().any(|prefix| {
        let prefix_lower = prefix.to_ascii_lowercase();
        lower == prefix_lower || lower.starts_with(&format!("{prefix_lower}_"))
    })
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn is_windows_claude_desktop_data_dir_name(name: &str, threep: bool) -> bool {
    let exact_name = if threep { "Claude-3p" } else { "Claude" };
    if name.eq_ignore_ascii_case(exact_name) {
        return true;
    }
    let Some(rest) = name.strip_prefix("Claude") else {
        return false;
    };
    if !(rest.is_empty() || rest.starts_with(['-', ' ', '_'])) {
        return false;
    }
    let normalized = name.to_ascii_lowercase();
    if normalized.starts_with("claude-cli") || normalized.starts_with("claude-code") {
        return false;
    }
    normalized.contains("-3p") == threep
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn claude_desktop_config_paths_from_local_app_data(
    local_app_data: &Path,
) -> Vec<PathBuf> {
    let normal = find_windows_claude_data_directory(local_app_data, false)
        .unwrap_or_else(|| local_app_data.join("Claude"));
    let threep = find_windows_claude_data_directory(local_app_data, true)
        .unwrap_or_else(|| local_app_data.join("Claude-3p"));
    claude_desktop_config_paths_from_directories(normal, threep)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn find_windows_claude_data_directory(
    local_app_data: &Path,
    threep: bool,
) -> Option<PathBuf> {
    let exact_name = if threep { "Claude-3p" } else { "Claude" };
    let exact = local_app_data.join(exact_name);
    if exact.is_dir() {
        return Some(exact);
    }

    let mut candidates = fs::read_dir(local_app_data)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| is_windows_claude_desktop_data_dir_name(name, threep))
        })
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.into_iter().next()
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn has_windows_claude_desktop_msix_package_data(local_app_data: &Path) -> bool {
    let Ok(entries) = fs::read_dir(local_app_data.join("Packages")) else {
        return false;
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .any(|path| {
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                return false;
            };
            name.contains('_')
                && claude_desktop_appx_name_matches(name)
                && (path.join("LocalCache/Roaming/Claude").is_dir()
                    || path.join("LocalState").is_dir())
        })
}

/// Platform-specific Claude Desktop installation inference from data directories:
/// - macOS relies strictly on `Claude.app` (not leftover `Application Support/Claude`).
/// - Windows and Linux have no single fixed installation path, so the normal `Claude`
///   data directory (never `Claude-3p`, which CPA itself writes) counts as installed.
pub(crate) fn detect_claude_desktop_data_directory_for_platform(
    is_macos: bool,
    paths: &[PathBuf],
    windows_roaming_claude_dir: Option<&Path>,
    windows_local_app_data: Option<&Path>,
) -> bool {
    if is_macos {
        return false;
    }
    if paths
        .first()
        .and_then(|path| path.parent())
        .is_some_and(Path::is_dir)
    {
        return true;
    }
    #[cfg(any(target_os = "windows", test))]
    {
        if windows_roaming_claude_dir.is_some_and(Path::is_dir) {
            return true;
        }
        if windows_local_app_data.is_some_and(has_windows_claude_desktop_msix_package_data) {
            return true;
        }
    }
    #[cfg(not(any(target_os = "windows", test)))]
    {
        let _ = (windows_roaming_claude_dir, windows_local_app_data);
    }
    false
}

pub(crate) fn detect_claude_desktop_data_directory(home: &Path, paths: &[PathBuf]) -> bool {
    #[cfg(target_os = "windows")]
    {
        let local = agent_configuration_environment("LOCALAPPDATA")
            .unwrap_or_else(|| home.join("AppData/Local"));
        let roaming = agent_configuration_environment("APPDATA")
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("Claude");
        detect_claude_desktop_data_directory_for_platform(
            false,
            paths,
            Some(&roaming),
            Some(&local),
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = home;
        detect_claude_desktop_data_directory_for_platform(
            cfg!(target_os = "macos"),
            paths,
            None,
            None,
        )
    }
}

pub(crate) fn hermes_home(home: &Path) -> PathBuf {
    if let Some(directory) = agent_config_directory("hermes") {
        return directory;
    }
    if let Some(directory) = agent_configuration_environment("HERMES_HOME") {
        return expand_home_relative_path(home, &directory);
    }
    #[cfg(target_os = "windows")]
    {
        agent_configuration_environment("LOCALAPPDATA")
            .unwrap_or_else(|| home.join("AppData/Local"))
            .join("hermes")
    }
    #[cfg(not(target_os = "windows"))]
    home.join(".hermes")
}

pub(crate) fn hermes_agent_config_path(home: &Path) -> PathBuf {
    hermes_home(home).join("config.yaml")
}

fn hermes_managed_provider(root: &serde_norway::Value) -> Option<&serde_norway::Value> {
    let custom_provider = root
        .get("custom_providers")
        .and_then(serde_norway::Value::as_sequence)
        .and_then(|providers| {
            providers.iter().find(|provider| {
                provider.get("name").and_then(serde_norway::Value::as_str)
                    == Some(MANAGED_AGENT_PROVIDER_ID)
            })
        });
    custom_provider.or_else(|| {
        root.get("providers")
            .and_then(serde_norway::Value::as_mapping)
            .and_then(|providers| {
                providers
                    .iter()
                    .find(|(key, provider)| {
                        key.as_str() == Some(MANAGED_AGENT_PROVIDER_ID)
                            || provider.get("name").and_then(serde_norway::Value::as_str)
                                == Some(MANAGED_AGENT_PROVIDER_ID)
                    })
                    .map(|(_, provider)| provider)
            })
    })
}

pub fn manual_desktop_path(path: Option<&Path>) -> Option<&Path> {
    path.filter(|path| {
        path.is_file()
            || (cfg!(target_os = "macos") && path.is_dir()
                && path.extension().is_some_and(|extension| extension == "app"))
    })
}

pub fn inspect_agent_config_with_executables(
    client: AgentClient,
    home: &Path,
    port: u16,
    api_key: &str,
    executable_override: Option<&Path>,
    desktop_override: Option<&Path>,
) -> AgentConfigStatus {
    inspect_agent_config_and_executable(
        client, home, port, api_key, executable_override, desktop_override,
    ).0
}

pub fn inspect_agent_config_and_executable(
    client: AgentClient,
    home: &Path,
    port: u16,
    api_key: &str,
    executable_override: Option<&Path>,
    desktop_override: Option<&Path>,
) -> (AgentConfigStatus, Option<PathBuf>) {
    let paths = agent_config_paths(client, home);
    let config_exists = paths.iter().any(|path| path.is_file());
    let result = config_paths(client.id(), home)
        .and_then(|mut paths| {
            if client == AgentClient::Codex && codex_native_oauth_enabled(home)? {
                paths.retain(|path| {
                    path.file_name().and_then(|name| name.to_str())
                        != Some(CODEX_MODEL_CATALOG_FILE)
                });
            }
            config_images(&paths)
        })
        .and_then(|images| validate_config_images(&images))
        .and_then(|_| inspect_agent_managed_config(client, &paths, port, api_key))
        .and_then(|(configured, model, oauth_configuration)| {
            if client == AgentClient::Codex && configured {
                let model = model
                    .as_deref()
                    .ok_or_else(|| "Codex configuration is missing a default model".to_string())?;
                validate_codex_catalog_file(&paths[0], model)?;
            }
            Ok((configured, model, oauth_configuration))
        });
    let (configured, current_model, oauth_configuration, config_valid, error) = match result {
        Ok((configured, model, oauth_configuration)) => {
            (configured, model, oauth_configuration, true, None)
        }
        Err(_) => (
            false,
            None,
            false,
            false,
            Some(
                "Failed to read or parse configuration. Check file permissions, restore from a manual backup, or repair it with the base configuration template"
                    .to_string(),
            ),
        ),
    };
    let copilot_cli = (client == AgentClient::CopilotCli)
        .then(|| detect_copilot_cli(home, executable_override)).flatten();
    let codex_cli = (client == AgentClient::Codex)
        .then(|| resolve_codex_cli(home, executable_override));
    let codex_error = codex_cli.as_ref().and_then(|result| result.as_ref().err()).cloned();
    let codex_cli = codex_cli.and_then(Result::ok).flatten();
    let (executable, cli_version) = if client == AgentClient::Codex {
        (
            codex_cli.as_ref().map(|resolved| resolved.path.clone()),
            codex_cli.map(|resolved| resolved.version),
        )
    } else if client == AgentClient::CopilotCli {
        (
            copilot_cli.as_ref().map(|(path, _)| path.clone()),
            copilot_cli.map(|(_, version)| version),
        )
    } else if client == AgentClient::VscodeCopilot {
        let exe = executable_override
            .filter(|path| path.is_file())
            .map(Path::to_path_buf)
            .or_else(|| find_vscode_executable(home));
        (exe, None)
    } else if !should_probe_primary_agent_executable_version(client) {
        let exe = executable_override
            .filter(|path| path.is_file() || manual_desktop_path(Some(path)).is_some())
            .map(Path::to_path_buf)
            .or_else(|| find_agent_executable(client, home));
        (exe, None)
    } else if let Some(override_path) = executable_override.filter(|path| path.is_file()) {
        let version = read_agent_version(override_path, home);
        (Some(override_path.to_path_buf()), version)
    } else {
        resolve_cli_executable_and_version(find_agent_executable_candidates(client, home), home)
    };
    let plugin_version = (client == AgentClient::VscodeCopilot).then(||
        executable.as_deref().and_then(|path| read_vscode_copilot_version(path, home))).flatten();
    let codex_app_installation = (client == AgentClient::Codex)
        .then(|| manual_desktop_path(desktop_override)
            .map(|path| DesktopAppTarget::Application(path.to_path_buf()))
            .or_else(|| find_codex_app_installation(home)))
        .flatten();
    let opencode_desktop_application = (client == AgentClient::OpenCode)
        .then(|| manual_desktop_path(desktop_override).map(Path::to_path_buf)
            .or_else(|| find_opencode_desktop_application(home)))
        .flatten();
    let harness_desktop_application = (client == AgentClient::DeepSeekHarness)
        .then(|| manual_desktop_path(desktop_override).map(Path::to_path_buf)
            .or_else(|| find_deepseek_harness_desktop_application(home)))
        .flatten();
    let app_version = match client {
        AgentClient::VscodeCopilot => executable.as_deref().and_then(|path| read_vscode_version(path, home)),
        AgentClient::ClaudeDesktop => {
            read_claude_desktop_version_with_executable(home, executable.as_deref())
        }
        AgentClient::Codex => codex_app_installation
            .as_ref()
            .and_then(|installation| read_codex_app_installation_version(installation, home)),
        AgentClient::OpenCode => opencode_desktop_application
            .as_deref()
            .and_then(read_opencode_desktop_version),
        AgentClient::DeepSeekHarness => harness_desktop_application
            .as_deref()
            .and_then(read_deepseek_harness_desktop_version),
        AgentClient::ZCode | AgentClient::StepCode => executable.as_deref().and_then(read_desktop_executable_version),
        AgentClient::WorkBuddy => executable.as_deref().and_then(read_workbuddy_app_version),
        _ => None,
    };
    let version = { cli_version.clone().or_else(|| app_version.clone()).or_else(|| {
        (client == AgentClient::DeepSeekHarness)
            .then(|| read_deepseek_harness_profile_version(home))
            .flatten()
    }) };
    #[cfg(target_os = "windows")]
    let claude_desktop_store_installed =
        client == AgentClient::ClaudeDesktop && find_windows_claude_app_id().is_some();
    #[cfg(not(target_os = "windows"))]
    let claude_desktop_store_installed = false;
    let app_installed = codex_app_installation.is_some()
        || opencode_desktop_application.is_some()
        || harness_desktop_application.is_some()
        || claude_desktop_store_installed;
    let claude_desktop_data_installed = client == AgentClient::ClaudeDesktop
        && (configured || detect_claude_desktop_data_directory(home, &paths));
    let installed = agent_installation_detected(
        client,
        version.as_deref(),
        executable.is_some(),
        app_installed,
    ) || claude_desktop_data_installed;
    let launch_targets = if installed { agent_launch_targets(
        client,
        executable.as_deref(),
        app_version.as_deref(),
        app_installed,
    ) } else { Vec::new() };
    let mut warnings = Vec::new();
    if !client.supported_platform() {
        warnings.push("The current platform does not support Claude Desktop 3P configuration".to_string());
    } else if !installed && config_exists {
        warnings.push(
            "Only a configuration file was detected. You can still edit the configuration and connect it to CPA, but launch functionality is unavailable".to_string(),
        );
    }
    let error = error.or(codex_error);
    if let Some(message) = error.as_ref() {
        warnings.push(message.clone());
    }

    let configuration_synchronized = agent_configuration_is_synchronized(client, home, configured);

    (AgentConfigStatus {
        id: client.id().to_string(),
        name: client.name().to_string(),
        supported_platform: client.supported_platform(),
        installed,
        plugin_installed: client != AgentClient::VscodeCopilot || plugin_version.is_some(),
        launch_targets,
        version,
        cli_version,
        app_version,
        plugin_version,
        config_paths: paths.iter().map(|path| path_to_string(path)).collect(),
        config_exists,
        config_valid,
        configured,
        configuration_synchronized,
        connection_state: agent_connection_state(
            configured,
            config_valid,
            agent_has_connection_evidence(client, &paths),
        )
        .into(),
        current_model: current_model.clone(),
        current_api_key: if configured { Some(api_key.to_string()) } else { None },
        oauth_configuration,
        codex_native_oauth: client == AgentClient::Codex
            && codex_native_oauth_enabled(home).unwrap_or(false),
        codex_openai_provider: client == AgentClient::Codex
            && codex_openai_proxy_enabled(home).unwrap_or(false),
        codex_remote_compaction: client == AgentClient::Codex
            && codex_remote_compaction_enabled(home).unwrap_or(false),
        modification_enabled: configured,
        modification_state: if !config_valid {
            "invalid"
        } else if configured {
            "applied"
        } else {
            "unconfigured"
        }
        .into(),
        backup_available: false,
        applied_model: current_model,
        claude_code_model_mappings: (client == AgentClient::ClaudeCode)
            .then(|| inspect_claude_code_model_mappings(&paths[0]).ok().flatten())
            .flatten(),
        claude_desktop_model_mappings: (client == AgentClient::ClaudeDesktop)
            .then(|| current_desktop_mappings(home))
            .flatten(),
        warnings,
        error,
    }, executable)
}

pub(crate) fn agent_installation_detected(
    client: AgentClient,
    version: Option<&str>,
    executable_found: bool,
    app_installed: bool,
) -> bool {
    if client == AgentClient::CopilotCli {
        return executable_found && version.is_some();
    }
    executable_found
        || app_installed
        || (client == AgentClient::ClaudeDesktop && version.is_some())
}

pub(crate) fn should_probe_primary_agent_executable_version(client: AgentClient) -> bool {
    // Desktop apps must use metadata only. A PATH entry (including a differently
    // cased path or a wrapper) is not proof of a separate, safe CLI entry point.
    !matches!(client, AgentClient::ClaudeDesktop | AgentClient::ZCode | AgentClient::WorkBuddy | AgentClient::StepCode)
}

pub fn agent_launch_targets(
    client: AgentClient,
    executable: Option<&Path>,
    app_version: Option<&str>,
    app_installed: bool,
) -> Vec<AgentLaunchTarget> {
    let mut targets = Vec::new();
    match client {
        AgentClient::ClaudeDesktop => {
            if executable.is_some() || app_version.is_some() || app_installed {
                targets.push(AgentLaunchTarget {
                    id: "app".to_string(),
                    label: "Claude Desktop".to_string(),
                    detail: executable
                        .map(path_to_string)
                        .unwrap_or_else(|| "Claude Desktop application".to_string()),
                });
            }
        }
        AgentClient::Codex => {
            if app_installed {
                targets.push(AgentLaunchTarget {
                    id: "app".to_string(),
                    label: "Codex App".to_string(),
                    detail: "Codex desktop application".to_string(),
                });
            }
            if let Some(executable) = executable {
                targets.push(AgentLaunchTarget {
                    id: "cli".to_string(),
                    label: "Codex CLI".to_string(),
                    detail: path_to_string(executable),
                });
            }
        }
        AgentClient::OpenCode => {
            if let Some(executable) = executable {
                targets.push(AgentLaunchTarget {
                    id: "cli".to_string(),
                    label: "OpenCode CLI".to_string(),
                    detail: path_to_string(executable),
                });
            }
            if app_installed {
                targets.push(AgentLaunchTarget {
                    id: "app".to_string(),
                    label: "OpenCode Desktop".to_string(),
                    detail: "OpenCode Desktop".to_string(),
                });
            }
        }
        AgentClient::ZCode | AgentClient::WorkBuddy | AgentClient::StepCode | AgentClient::VscodeCopilot => {
            if let Some(executable) = executable {
                targets.push(AgentLaunchTarget {
                    id: "app".to_string(),
                    label: client.name().to_string(),
                    detail: path_to_string(executable),
                });
            }
        }
        AgentClient::DeepSeekHarness => {
            if let Some(executable) = executable {
                targets.push(AgentLaunchTarget {
                    id: "cli".to_string(),
                    label: "DeepSeek Harness Web".to_string(),
                    detail: format!("{} web", path_to_string(executable)),
                });
            }
            if app_installed {
                targets.push(AgentLaunchTarget {
                    id: "app".to_string(),
                    label: "DeepSeek Harness Desktop".to_string(),
                    detail: "DeepSeek Harness Desktop".to_string(),
                });
            }
        }
        _ => {
            if let Some(executable) = executable {
                targets.push(AgentLaunchTarget {
                    id: "cli".to_string(),
                    label: client.name().to_string(),
                    detail: path_to_string(executable),
                });
            }
        }
    }
    targets
}

pub(crate) fn agent_configuration_is_synchronized(
    _client: AgentClient,
    _home: &Path,
    configured: bool,
) -> bool {
    configured
}

#[cfg(test)]
pub(crate) fn inspect_agent_application(
    client: AgentClient,
    home: &Path,
) -> AgentModificationInspection {
    match load_agent_applied_state(client, home) {
        Ok(Some(state)) => {
            let paths = agent_config_paths(client, home);
            let backup_available = !state.backup_files.is_empty()
                && state
                    .backup_files
                    .iter()
                    .all(|file| !file.existed_before || file.backup_path.is_file());
            if state.backup_files.is_empty() {
                match agent_has_managed_marker(client, &paths) {
                    Ok(false) => {
                        return AgentModificationInspection {
                            enabled: false,
                            state: "unconfigured".to_string(),
                            backup_available: false,
                            warnings: Vec::new(),
                        };
                    }
                    Err(error) => {
                        return AgentModificationInspection {
                            enabled: false,
                            state: "invalid".to_string(),
                            backup_available: false,
                            warnings: vec![error],
                        };
                    }
                    Ok(true) => {}
                }
            }
            let mut warnings = Vec::new();
            if state.backup_files.is_empty() {
                warnings.push("Legacy application state detected; only CPA-managed configuration fields will be removed when disabling".to_string());
            } else if !backup_available {
                warnings.push("The original configuration session backup is incomplete and cannot be safely restored yet".to_string());
            }
            AgentModificationInspection {
                enabled: true,
                state: "applied".to_string(),
                backup_available,
                warnings,
            }
        }
        Ok(None) => AgentModificationInspection {
            enabled: false,
            state: "unconfigured".to_string(),
            backup_available: false,
            warnings: Vec::new(),
        },
        Err(error) => AgentModificationInspection {
            enabled: false,
            state: "invalid".to_string(),
            backup_available: false,
            warnings: vec![error],
        },
    }
}

pub fn inspect_agent_managed_config(
    client: AgentClient,
    paths: &[PathBuf],
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>, bool), String> {
    match client {
        AgentClient::ClaudeCode => inspect_claude_agent_config(&paths[0], port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::ClaudeDesktop if client.supported_platform() => {
            inspect_claude_desktop_agent_config(paths, port, api_key)
                .map(|(configured, model)| (configured, model, false))
        }
        AgentClient::ClaudeDesktop => Ok((false, None, false)),
        AgentClient::Codex => inspect_codex_agent_config(&paths[0], port, api_key),
        AgentClient::OpenCode => inspect_opencode_agent_config(&paths[0], port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::OpenClaw => inspect_openclaw_agent_config(&paths[0], port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::Hermes => inspect_hermes_agent_config(&paths[0], port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::DeepSeekHarness => inspect_deepseek_harness_config(paths, port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::ZCode => {
            if paths.len() != 1 {
                return Err("Invalid number of ZCode configuration paths".to_string());
            }
            inspect_zcode_agent_config(&paths[0], port, api_key)
                .map(|(configured, model)| (configured, model, false))
        }
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => inspect_copilot_config(client, paths, port, api_key).map(|(configured, model)| (configured, model, false)),
        AgentClient::AntigravityCli => inspect_antigravity_config(client, paths, port, api_key).map(|(configured, model)| (configured, model, false)),
        AgentClient::StepCode => inspect_stepcode_config(paths, port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::WorkBuddy => inspect_workbuddy_agent_config(&paths[0], port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::KimiCode => inspect_kimi_code_agent_config(&paths[0], port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::GrokBuild => inspect_grok_build_agent_config(&paths[0], port, api_key)
            .map(|(configured, model)| (configured, model, false)),
        AgentClient::Omp => inspect_omp_agent_config(paths, port, api_key)
            .map(|(configured, model)| (configured, model, false)),
    }
}

pub(crate) fn agent_connection_state(
    configured: bool,
    valid: bool,
    managed: Result<bool, String>,
) -> &'static str {
    if !valid || managed.is_err() {
        "invalid"
    } else if configured {
        "configured"
    } else if managed == Ok(true) {
        "needs-update"
    } else {
        "not-configured"
    }
}

pub(crate) fn agent_has_connection_evidence(
    client: AgentClient,
    paths: &[PathBuf],
) -> Result<bool, String> {
    let active_marker = agent_has_managed_marker(client, paths)?;
    if active_marker {
        return Ok(true);
    }
    for path in paths {
        let Some(bytes) = read_agent_bytes(path)? else {
            continue;
        };
        let content = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
        let value: serde_json::Value = match path.extension().and_then(|v| v.to_str()) {
            Some("toml") => serde_json::to_value(
                toml::from_str::<toml::Value>(content).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?,
            Some("yaml" | "yml") => serde_norway::from_str(content).map_err(|e| e.to_string())?,
            _ => super::transactions::parse_json_or_json5(content)?,
        };
        let provider_present = client != AgentClient::Codex
            && [
                "/provider/cpa-gui",
                "/model_providers/cpa-gui",
                "/providers/cpa-gui",
                "/models/providers/cpa-gui",
            ]
            .iter()
            .any(|pointer| value.pointer(pointer).is_some());
        let selected = [
            "/model_provider",
            "/model",
            "/model/main",
            "/model/provider",
            "/default_model",
            "/models/default",
            "/agents/defaults/model/primary",
        ]
        .iter()
        .filter_map(|pointer| value.pointer(pointer).and_then(serde_json::Value::as_str))
        .any(|model| {
            model == MANAGED_AGENT_PROVIDER_ID
                || model.starts_with(&format!("{MANAGED_AGENT_PROVIDER_ID}/"))
        });
        let catalog = client == AgentClient::Codex
            && value
                .get("model_catalog_json")
                .and_then(serde_json::Value::as_str)
                == Some(CODEX_MODEL_CATALOG_FILE);
        let hermes_provider = client == AgentClient::Hermes
            && value
                .get("custom_providers")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|items| {
                    items.iter().any(|item| {
                        item.get("name").and_then(serde_json::Value::as_str)
                            == Some(MANAGED_AGENT_PROVIDER_ID)
                    })
                });
        if provider_present || selected || catalog || hermes_provider {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn agent_has_managed_marker(
    client: AgentClient,
    paths: &[PathBuf],
) -> Result<bool, String> {
    match client {
        AgentClient::ClaudeCode => {
            if !paths[0].is_file() {
                return Ok(false);
            }
            let root = read_agent_json_or_empty(&paths[0], "Claude Code configuration")?;
            let env = root.get("env");
            Ok(env
                .and_then(|value| value.get("ANTHROPIC_BASE_URL"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(is_managed_agent_base_url))
        }
        AgentClient::ClaudeDesktop => {
            if paths.len() != 4 {
                return Ok(false);
            }
            let meta = read_agent_json_or_empty(&paths[3], "Claude Desktop configuration index")?;
            let profile = read_agent_json_or_empty(&paths[2], "Claude Desktop gateway configuration")?;
            Ok(meta.get("appliedId").and_then(serde_json::Value::as_str)
                == Some(CLAUDE_DESKTOP_PROFILE_ID)
                || meta
                    .get("entries")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|entries| {
                        entries.iter().any(|entry| {
                            entry.get("id").and_then(serde_json::Value::as_str)
                                == Some(CLAUDE_DESKTOP_PROFILE_ID)
                        })
                    })
                || profile
                    .get("inferenceGatewayBaseUrl")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(is_managed_agent_base_url))
        }
        AgentClient::Codex => {
            if !paths[0].is_file() {
                return Ok(false);
            }
            let root: toml::Value = toml::from_str(
                &fs::read_to_string(&paths[0])
                    .map_err(|error| format!("Failed to read Codex configuration: {error}"))?,
            )
            .map_err(|error| format!("Failed to parse Codex configuration: {error}"))?;
            Ok(root.get("model_provider").and_then(toml::Value::as_str)
                == Some(codex_managed_provider_id(&root)))
        }
        AgentClient::OpenCode => {
            if !paths[0].is_file() {
                return Ok(false);
            }
            let root = read_agent_json5_or_empty(&paths[0], "OpenCode configuration")?;
            let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
            let provider_exists = root
                .get("provider")
                .and_then(|value| value.get(MANAGED_AGENT_PROVIDER_ID))
                .is_some();
            let model_selected = root
                .get("model")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|model| model.starts_with(&prefix));
            Ok(provider_exists && model_selected)
        }
        AgentClient::OpenClaw => {
            if !paths[0].is_file() {
                return Ok(false);
            }
            let root: serde_json::Value = json5::from_str(
                &fs::read_to_string(&paths[0])
                    .map_err(|error| format!("Failed to read OpenClaw configuration: {error}"))?,
            )
            .map_err(|error| format!("Failed to parse OpenClaw configuration: {error}"))?;
            let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
            let provider_exists = root
                .get("models")
                .and_then(|value| value.get("providers"))
                .and_then(|value| value.get(MANAGED_AGENT_PROVIDER_ID))
                .is_some();
            let model_selected = root
                .get("agents")
                .and_then(|value| value.get("defaults"))
                .and_then(|value| value.get("model"))
                .and_then(|value| value.get("primary"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(|model| model.starts_with(&prefix));
            Ok(provider_exists && model_selected)
        }
        AgentClient::Hermes => {
            if !paths[0].is_file() {
                return Ok(false);
            }
            let root: serde_norway::Value = serde_norway::from_str(
                &fs::read_to_string(&paths[0])
                    .map_err(|error| format!("Failed to read Hermes configuration: {error}"))?,
            )
            .map_err(|error| format!("Failed to parse Hermes configuration: {error}"))?;
            let provider_exists = hermes_managed_provider(&root).is_some();
            let model_selected = root
                .get("model")
                .and_then(|value| value.get("provider"))
                .and_then(serde_norway::Value::as_str)
                == Some(MANAGED_AGENT_PROVIDER_ID);
            Ok(provider_exists && model_selected)
        }
        AgentClient::DeepSeekHarness => deepseek_harness_has_managed_marker(paths),
        AgentClient::WorkBuddy => workbuddy_has_managed_marker(&paths[0]),
        AgentClient::StepCode => stepcode_has_managed_provider(&paths[1]),
        AgentClient::AntigravityCli => antigravity_has_marker(client, paths),
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => copilot_has_marker(client, paths),
        AgentClient::ZCode => {
            let Some(path) = paths.first() else { return Ok(false); };
            if !path.is_file() { return Ok(false); }
            let root = read_agent_json_or_empty(path, "ZCode provider configuration")?;
            let provider_exists = root.pointer("/config/providerConfigRules/providerRules")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|rules| rules.iter().any(|rule| {
                    rule.get("providerId").and_then(serde_json::Value::as_str)
                        == Some(MANAGED_AGENT_PROVIDER_ID)
                }));
            let model_selected = root.pointer("/config/defaultModelSelection/providerId")
                .and_then(serde_json::Value::as_str)
                == Some(MANAGED_AGENT_PROVIDER_ID);
            Ok(provider_exists && model_selected)
        }
        AgentClient::KimiCode => inspect_managed_toml_model_marker(
            &paths[0],
            "Kimi Code configuration",
            Some("providers"),
            "models",
            None,
            "default_model",
        ),
        AgentClient::GrokBuild => inspect_managed_toml_model_marker(
            &paths[0],
            "Grok Build configuration",
            None,
            "model",
            Some("models"),
            "default",
        ),
        AgentClient::Omp => omp_has_managed_marker(paths),
    }
}

pub(crate) fn is_managed_agent_base_url(value: &str) -> bool {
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

pub(crate) fn inspect_managed_toml_model_marker(
    path: &Path,
    label: &str,
    provider_section: Option<&str>,
    model_entry_section: &str,
    default_section: Option<&str>,
    default_key: &str,
) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let root: toml::Value = toml::from_str(
        &fs::read_to_string(path).map_err(|error| format!("Failed to read {label}: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse {label}: {error}"))?;
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let selected = (if let Some(section) = default_section {
        root.get(section)
            .and_then(toml::Value::as_table)
            .and_then(|section| section.get(default_key))
    } else {
        root.get(default_key)
    })
    .and_then(toml::Value::as_str)
    .filter(|model| model.starts_with(&prefix));
    let catalog_has_selected = selected.is_some_and(|model| {
        root.get(model_entry_section)
            .and_then(toml::Value::as_table)
            .is_some_and(|catalog| catalog.contains_key(model))
    });
    let provider_exists = provider_section.is_none_or(|section| {
        root.get(section)
            .and_then(toml::Value::as_table)
            .is_some_and(|providers| providers.contains_key(MANAGED_AGENT_PROVIDER_ID))
    });
    Ok(provider_exists && catalog_has_selected)
}

pub fn find_codex_app_installation(home: &Path) -> Option<DesktopAppTarget> {
    #[cfg(target_os = "macos")]
    {
        [PathBuf::from("/Applications"), home.join("Applications")]
            .into_iter()
            .flat_map(|directory| {
                [
                    "ChatGPT.app",
                    "Codex.app",
                    "OpenAI Codex.app",
                    "OpenAI.Codex.app",
                ]
                .into_iter()
                .map(move |name| directory.join(name))
            })
            .find(|path| path.is_dir())
            .map(DesktopAppTarget::Application)
    }

    #[cfg(target_os = "windows")]
    {
        find_windows_codex_app_installation(home)
    }

    #[cfg(target_os = "linux")]
    {
        let executable_directories = agent_executable_directories(home);
        let direct_candidates = [
            PathBuf::from("/usr/bin/chatgpt"),
            PathBuf::from("/usr/bin/codex-desktop"),
            PathBuf::from("/usr/lib/chatgpt/codex-launcher"),
            PathBuf::from("/usr/lib/chatgpt/ChatGPT"),
            PathBuf::from("/opt/ChatGPT/ChatGPT"),
            PathBuf::from("/opt/chatgpt/ChatGPT"),
            PathBuf::from("/opt/chatgpt/chatgpt"),
            PathBuf::from("/opt/Codex/Codex"),
            PathBuf::from("/opt/codex-desktop/codex-desktop"),
            PathBuf::from("/usr/lib/codex-desktop/codex-desktop"),
        ];
        let data_directories = linux_desktop_data_directories(home);
        let appimage_directories = linux_desktop_appimage_directories(home);
        find_linux_codex_app_installation_in_roots(
            home,
            &executable_directories,
            &direct_candidates,
            &data_directories,
            &appimage_directories,
        )
        .map(DesktopAppTarget::Application)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = home;
        None
    }
}

pub fn find_opencode_desktop_application(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        [
            PathBuf::from("/Applications/OpenCode.app"),
            home.join("Applications/OpenCode.app"),
        ]
        .into_iter()
        .find(|path| path.is_dir())
    }

    #[cfg(target_os = "windows")]
    {
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| home.join("AppData/Local"));
        let program_files_roots = ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(env::var_os)
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .collect::<Vec<_>>();
        find_windows_opencode_desktop_application_in_roots(&local, &program_files_roots)
    }

    #[cfg(target_os = "linux")]
    {
        let mut executable_directories = agent_executable_directories(home);
        for directory in ["/opt/OpenCode", "/opt/opencode-desktop"] {
            let directory = PathBuf::from(directory);
            if !executable_directories.contains(&directory) {
                executable_directories.push(directory);
            }
        }

        let data_directories = linux_desktop_data_directories(home);
        let appimage_directories = linux_desktop_appimage_directories(home);
        find_linux_opencode_desktop_application_in_roots(
            home,
            &executable_directories,
            &data_directories,
            &appimage_directories,
        )
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = home;
        None
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn find_windows_opencode_desktop_application_in_roots(
    local_app_data: &Path,
    program_files_roots: &[PathBuf],
) -> Option<PathBuf> {
    let mut candidates = vec![
        local_app_data.join("Programs/@opencode-aidesktop/OpenCode.exe"),
        local_app_data.join("Programs/OpenCode/OpenCode.exe"),
        local_app_data.join("Programs/opencode/OpenCode.exe"),
        local_app_data.join("OpenCode/OpenCode.exe"),
        local_app_data.join("opencode/OpenCode.exe"),
    ];
    for root in program_files_roots {
        candidates.extend([
            root.join("@opencode-aidesktop/OpenCode.exe"),
            root.join("OpenCode/OpenCode.exe"),
            root.join("opencode/OpenCode.exe"),
        ]);
    }
    candidates.into_iter().find(|path| path.is_file())
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn find_linux_opencode_desktop_application_in_roots(
    home: &Path,
    executable_directories: &[PathBuf],
    data_directories: &[PathBuf],
    appimage_directories: &[PathBuf],
) -> Option<PathBuf> {
    const EXECUTABLE_NAMES: &[&str] = &[
        "ai.opencode.desktop",
        "ai.opencode.desktop.beta",
        "ai.opencode.desktop.dev",
        "opencode-desktop",
        "@opencode-aidesktop",
        "OpenCode",
        "OpenCode Desktop",
    ];

    find_linux_desktop_application_in_roots(
        home,
        executable_directories,
        EXECUTABLE_NAMES,
        &[],
        data_directories,
        appimage_directories,
        is_opencode_desktop_entry,
        is_opencode_desktop_appimage,
    )
}

#[cfg(any(target_os = "linux", test))]
fn is_opencode_desktop_entry(path: &Path, content: &str) -> bool {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if file_name.contains("opencode") {
        return true;
    }

    let mut in_desktop_entry = false;
    content.lines().any(|line| {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line.eq_ignore_ascii_case("[Desktop Entry]");
            return false;
        }
        if !in_desktop_entry {
            return false;
        }
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        let value = value.trim().to_ascii_lowercase();
        match key.trim() {
            "Name" => {
                value == "opencode"
                    || value.starts_with("opencode beta")
                    || value.starts_with("opencode dev")
            }
            "Icon" | "StartupWMClass" => {
                value.starts_with("ai.opencode.desktop")
                    || value == "@opencode-aidesktop"
                    || value == "opencode"
            }
            _ => false,
        }
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn tokenize_linux_desktop_exec(value: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;

    for character in value.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' {
            escaped = true;
            continue;
        }
        if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else {
                current.push(character);
            }
            continue;
        }
        if character == '"' || character == '\'' {
            quote = Some(character);
        } else if character.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(character);
        }
    }
    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn resolve_linux_desktop_command(
    home: &Path,
    executable_directories: &[PathBuf],
    command: &str,
) -> Option<PathBuf> {
    let candidate = if let Some(relative) = command.strip_prefix("~/") {
        home.join(relative)
    } else {
        PathBuf::from(command)
    };
    if candidate.is_absolute() || command.contains('/') {
        return candidate.is_file().then_some(candidate);
    }
    executable_directories
        .iter()
        .map(|directory| directory.join(&candidate))
        .find(|path| path.is_file())
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_opencode_desktop_appimage(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let file_name = file_name.to_ascii_lowercase();
    file_name.ends_with(".appimage")
        && (file_name.starts_with("opencode-desktop")
            || file_name.starts_with("opencode_")
            || file_name.starts_with("opencode-")
            || file_name == "opencode.appimage")
}

pub(crate) fn read_opencode_desktop_version(application: &Path) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        read_windows_executable_version(application)
    }

    #[cfg(target_os = "macos")]
    {
        read_macos_app_version(application)
    }

    #[cfg(target_os = "linux")]
    {
        read_linux_opencode_desktop_version(application)
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = application;
        None
    }
}

#[cfg(target_os = "linux")]
fn read_linux_opencode_desktop_version(application: &Path) -> Option<String> {
    const PACKAGE_NAMES: &[&str] = &[
        "opencode",
        "opencode-desktop",
        "opencode-ai-desktop",
        "opencode-aidesktop",
    ];
    read_linux_desktop_metadata_version(application, &["opencode"], PACKAGE_NAMES)
}

#[cfg(test)]
pub(crate) fn linux_opencode_desktop_version_from_path(application: &Path) -> Option<String> {
    linux_desktop_version_from_path(application, &["opencode"])
}

#[cfg(test)]
pub(crate) fn read_claude_desktop_version(home: &Path) -> Option<String> {
    read_claude_desktop_version_with_executable(home, None)
}

pub(crate) fn read_claude_desktop_version_with_executable(
    home: &Path,
    executable: Option<&Path>,
) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        let read_exe = |path: &Path| {
            read_windows_executable_version(path)
                .or_else(|| extract_windows_squirrel_claude_version(path))
        };
        read_windows_claude_desktop_store_version().or_else(|| {
            executable
                .and_then(read_exe)
                .or_else(|| find_claude_desktop_executable(home).and_then(|path| read_exe(&path)))
        })
    }
    #[cfg(target_os = "macos")]
    {
        let path = executable
            .map(Path::to_path_buf)
            .or_else(|| find_claude_desktop_executable(home))?;
        let application = path.ancestors().find(|candidate| {
            candidate.extension().and_then(|value| value.to_str()) == Some("app")
        })?;
        read_macos_app_version(application)
    }
    #[cfg(target_os = "linux")]
    {
        let path = executable
            .map(Path::to_path_buf)
            .or_else(|| find_claude_desktop_executable(home))?;
        read_linux_desktop_metadata_version(
            &path,
            &["claude"],
            &["claude-desktop", "claude-desktop-native", "claude-desktop-bin"],
        )
        .or_else(|| {
            if is_linux_electron_gui_binary(&path) {
                None
            } else {
                read_agent_version(&path, home)
            }
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (home, executable);
        None
    }
}

pub(crate) fn read_codex_app_installation_version(
    installation: &DesktopAppTarget,
    _home: &Path,
) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        match installation {
            DesktopAppTarget::WindowsAppId(app_id) => read_windows_codex_store_version(app_id),
            DesktopAppTarget::Application(path) => read_windows_codex_desktop_version(path),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let DesktopAppTarget::Application(path) = installation;
        read_macos_app_version(path)
    }
    #[cfg(target_os = "linux")]
    {
        let DesktopAppTarget::Application(path) = installation;
        read_linux_codex_desktop_version(path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = installation;
        None
    }
}

pub(crate) fn read_desktop_executable_version(executable: &Path) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        read_windows_executable_version(executable)
    }
    #[cfg(target_os = "macos")]
    {
        let application = executable
            .ancestors()
            .find(|path| path.extension().and_then(|value| value.to_str()) == Some("app"))?;
        read_macos_app_version(application)
    }
    #[cfg(target_os = "linux")]
    {
        read_linux_desktop_metadata_version(executable, &["zcode", "workbuddy", "stepcode"], &[])
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = executable;
        None
    }
}

pub fn find_zcode_desktop_executable(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| home.join("AppData/Local"));
        let mut candidates = vec![
            local.join("Programs/ZCode/ZCode.exe"),
            local.join("ZCode/ZCode.exe"),
        ];
        for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = env::var_os(variable)
                .map(PathBuf::from)
                .filter(|path| !path.as_os_str().is_empty())
            {
                candidates.push(root.join("ZCode/ZCode.exe"));
            }
        }
        candidates
            .into_iter()
            .find(|path| path.is_file())
            .or_else(|| find_named_agent_executable(home, &["zcode"]))
            .or_else(find_windows_registered_zcode_executable)
    }
    #[cfg(target_os = "macos")]
    {
        [
            PathBuf::from("/Applications/ZCode.app/Contents/MacOS/ZCode"),
            home.join("Applications/ZCode.app/Contents/MacOS/ZCode"),
        ]
        .into_iter()
        .find(|path| path.is_file())
        .or_else(|| find_named_agent_executable(home, &["zcode"]))
    }
    #[cfg(target_os = "linux")]
    {
        let executable_directories = agent_executable_directories(home);
        let direct_candidates = [
            PathBuf::from("/opt/ZCode/zcode"),
            PathBuf::from("/opt/ZCode/ZCode"),
            PathBuf::from("/opt/zcode/zcode"),
        ];
        let data_directories = linux_desktop_data_directories(home);
        let appimage_directories = linux_desktop_appimage_directories(home);
        find_linux_desktop_application_in_roots(
            home,
            &executable_directories,
            &["zcode", "ZCode"],
            &direct_candidates,
            &data_directories,
            &appimage_directories,
            is_zcode_desktop_entry,
            is_zcode_appimage,
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        find_named_agent_executable(home, &["zcode"])
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn read_macos_app_version(application: &Path) -> Option<String> {
    let info_plist = application.join("Contents/Info.plist");
    for key in ["CFBundleShortVersionString", "CFBundleVersion"] {
        let mut command = Command::new("/usr/bin/plutil");
        command
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(&info_plist);
        let output =
            command_output_with_timeout(&mut command, AGENT_VERSION_PROBE_TIMEOUT).ok()??;
        if !output.status.success() {
            continue;
        }
        if let Some(version) =
            normalize_detected_agent_version(&String::from_utf8_lossy(&output.stdout))
        {
            return Some(version);
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub(crate) fn find_windows_codex_app_installation(home: &Path) -> Option<DesktopAppTarget> {
    find_windows_codex_app_executable(home)
        .map(DesktopAppTarget::Application)
        .or_else(find_windows_registered_codex_app_installation)
        .or_else(|| find_windows_codex_app_id_via_registry().map(DesktopAppTarget::WindowsAppId))
}

#[cfg(target_os = "windows")]
pub(crate) fn read_windows_codex_store_version(app_id: &str) -> Option<String> {
    find_windows_codex_store_executable(app_id)
        .and_then(|path| read_windows_codex_desktop_version(&path))
}

#[cfg(target_os = "windows")]
pub(crate) fn read_windows_codex_desktop_version(executable: &Path) -> Option<String> {
    let resources = executable.parent()?.join("resources");
    let owl_ini = resources.join("owl-app.ini");
    let asar = resources.join("app.asar");
    fs::read_to_string(&owl_ini)
        .ok()
        .and_then(|content| parse_codex_owl_app_version(&content))
        .or_else(|| read_codex_asar_version(&asar))
        .or_else(|| {
            if owl_ini.exists() || asar.exists() || resources.join("owl-electron-app.json").exists()
            {
                None
            } else {
                read_windows_executable_version(executable)
            }
        })
}

#[cfg(any(target_os = "windows", target_os = "linux", test))]
pub(crate) fn parse_codex_owl_app_version(content: &str) -> Option<String> {
    let mut in_owl_section = false;
    for line in content
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
    {
        if line.starts_with('[') && line.ends_with(']') {
            in_owl_section = line.eq_ignore_ascii_case("[Owl]");
        } else if in_owl_section {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim().eq_ignore_ascii_case("AppVersion") {
                    return normalize_detected_agent_version(value);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub(crate) fn read_codex_asar_version(path: &Path) -> Option<String> {
    read_electron_asar_version(path)
}

#[cfg(any(target_os = "windows", target_os = "linux", test))]
pub(crate) fn read_electron_asar_version(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = fs::File::open(path).ok()?;
    let mut prefix = [0_u8; 16];
    file.read_exact(&mut prefix).ok()?;
    let word = |offset| u32::from_le_bytes(prefix[offset..offset + 4].try_into().unwrap()) as u64;
    let header_size = word(4);
    let json_size = word(12);
    if word(0) != 4
        || !(8..=16 * 1024 * 1024).contains(&header_size)
        || word(8) != header_size - 4
        || json_size > header_size - 8
    {
        return None;
    }
    let mut header = vec![0; json_size as usize];
    file.read_exact(&mut header).ok()?;
    let header: serde_json::Value = serde_json::from_slice(&header).ok()?;
    let entry = header.get("files")?.get("package.json")?;
    if entry.get("unpacked").and_then(serde_json::Value::as_bool) == Some(true) {
        return None;
    }
    let size = entry.get("size")?.as_u64()?;
    if size > 1024 * 1024 {
        return None;
    }
    let offset = entry.get("offset")?.as_str()?.parse::<u64>().ok()?;
    let position = (8 + header_size).checked_add(offset)?;
    if position.checked_add(size)? > file.metadata().ok()?.len() {
        return None;
    }
    file.seek(SeekFrom::Start(position)).ok()?;
    let mut package = vec![0; size as usize];
    file.read_exact(&mut package).ok()?;
    let package: serde_json::Value = serde_json::from_slice(&package).ok()?;
    normalize_detected_agent_version(package.get("version")?.as_str()?)
}

#[cfg(target_os = "windows")]
pub(crate) fn find_windows_codex_app_executable(home: &Path) -> Option<PathBuf> {
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Local"));
    let mut candidates = vec![
        local.join("Programs/OpenAI/ChatGPT/ChatGPT.exe"),
        local.join("Programs/ChatGPT/ChatGPT.exe"),
        local.join("OpenAI/ChatGPT/ChatGPT.exe"),
        local.join("OpenAI/Codex/Codex.exe"),
        local.join("Programs/OpenAI/Codex/Codex.exe"),
        local.join("Programs/Codex/Codex.exe"),
        local.join("Microsoft/WindowsApps/ChatGPT.exe"),
    ];
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        let Some(root) = env::var_os(variable)
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
        else {
            continue;
        };
        candidates.extend([
            root.join("OpenAI/ChatGPT/ChatGPT.exe"),
            root.join("ChatGPT/ChatGPT.exe"),
            root.join("OpenAI/Codex/Codex.exe"),
            root.join("Codex/Codex.exe"),
        ]);
    }
    candidates.into_iter().find(|path| path.is_file())
}

const MAX_CLI_PROBE_CANDIDATES: usize = 6;

pub(crate) fn deduplicate_executable_candidates(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut unique = Vec::new();
    for candidate in candidates {
        let identity = fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
        if seen.insert(identity) {
            unique.push(candidate);
        }
    }
    unique
}

pub(crate) fn resolve_cli_executable_and_version(
    candidates: Vec<PathBuf>,
    home: &Path,
) -> (Option<PathBuf>, Option<String>) {
    let unique = deduplicate_executable_candidates(candidates);
    let Some(first) = unique.first().cloned() else {
        return (None, None);
    };
    for candidate in unique.into_iter().take(MAX_CLI_PROBE_CANDIDATES) {
        if let Some(version) = read_agent_version(&candidate, home) {
            return (Some(candidate), Some(version));
        }
    }
    (Some(first), None)
}

pub(crate) fn find_agent_executable_candidates(client: AgentClient, home: &Path) -> Vec<PathBuf> {
    match client {
        AgentClient::ClaudeCode => find_claude_code_candidates(home),
        AgentClient::OpenCode => find_opencode_candidates(home),
        AgentClient::Hermes => find_hermes_candidates(home),
        AgentClient::DeepSeekHarness => find_deepseek_harness_candidates(home),
        AgentClient::AntigravityCli => find_antigravity_cli_candidates(home),
        AgentClient::KimiCode => find_kimi_code_candidates(home),
        AgentClient::GrokBuild => find_grok_build_candidates(home),
        AgentClient::Omp => find_omp_candidates(home),
        _ => find_all_named_agent_executables_in_directories(
            &agent_executable_directories(home),
            client.executable_names(),
        ),
    }
}

pub fn find_agent_executable(client: AgentClient, home: &Path) -> Option<PathBuf> {
    if client == AgentClient::ClaudeCode {
        return find_claude_code_executable(home);
    }
    if client == AgentClient::CopilotCli { return detect_copilot_cli(home, None).map(|(path, _)| path); }
    if client == AgentClient::VscodeCopilot {
        return find_vscode_executable(home);
    }
    if client == AgentClient::AntigravityCli { return find_antigravity_cli(home); }
    if client == AgentClient::ClaudeDesktop {
        return find_claude_desktop_executable(home);
    }
    if client == AgentClient::ZCode {
        return find_zcode_desktop_executable(home);
    }
    if client == AgentClient::StepCode {
        return find_stepcode_desktop_executable(home);
    }
    if client == AgentClient::WorkBuddy {
        return find_workbuddy_desktop_executable(home);
    }
    if client == AgentClient::Hermes {
        return find_hermes_candidates(home).into_iter().next();
    }
    if client == AgentClient::KimiCode {
        return find_kimi_code_executable(home);
    }
    if client == AgentClient::GrokBuild {
        return find_grok_build_executable(home);
    }
    if client == AgentClient::Omp {
        return find_omp_executable(home);
    }
    if client == AgentClient::OpenCode {
        return find_opencode_executable(home);
    }
    if client == AgentClient::Codex {
        return find_codex_executable(home);
    }
    if client == AgentClient::DeepSeekHarness {
        return find_deepseek_harness_executable(home);
    }
    find_named_agent_executable(home, client.executable_names())
}

pub(crate) fn claude_code_local_directories(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".claude/local"),
        home.join(".claude/local/node_modules/.bin"),
    ]
}

pub(crate) fn find_claude_code_candidates(home: &Path) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    #[cfg(target_os = "windows")]
    {
        let local = agent_configuration_environment("LOCALAPPDATA")
            .unwrap_or_else(|| home.join("AppData/Local"));
        directories.push(local.join("Programs/claude"));
    }
    for dir in agent_executable_directories(home) {
        if !directories.contains(&dir) {
            directories.push(dir);
        }
    }
    for dir in claude_code_local_directories(home) {
        if !directories.contains(&dir) {
            directories.push(dir);
        }
    }
    deduplicate_executable_candidates(find_all_named_agent_executables_in_directories(
        &directories,
        &["claude"],
    ))
}

pub(crate) fn find_claude_code_executable(home: &Path) -> Option<PathBuf> {
    find_claude_code_candidates(home).into_iter().next()
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_pathext_prefers_cmd_over_exe(pathext: Option<&str>) -> bool {
    let Some(pathext) = pathext else {
        return false;
    };
    let position = |ext: &str| {
        pathext
            .split(';')
            .map(str::trim)
            .position(|entry| entry.eq_ignore_ascii_case(ext))
    };
    match (position(".cmd"), position(".exe")) {
        (Some(cmd), Some(exe)) => cmd < exe,
        (Some(_), None) => true,
        _ => false,
    }
}

pub(crate) fn hermes_managed_directories(home: &Path) -> Vec<PathBuf> {
    let hermes_dir = hermes_home(home);
    let venv_bin = if cfg!(target_os = "windows") {
        "Scripts"
    } else {
        "bin"
    };
    let mut directories = Vec::new();
    for dir in [
        hermes_dir.join("bin"),
        hermes_dir.join("hermes-agent/venv").join(venv_bin),
        hermes_dir.join("venv").join(venv_bin),
        home.join(".local/pipx/venvs/hermes-agent").join(venv_bin),
    ] {
        if !directories.contains(&dir) {
            directories.push(dir);
        }
    }
    directories
}

pub(crate) fn find_hermes_candidates(home: &Path) -> Vec<PathBuf> {
    let mut directories = agent_executable_directories(home);
    for dir in hermes_managed_directories(home) {
        if !directories.contains(&dir) {
            directories.push(dir);
        }
    }
    #[cfg(target_os = "windows")]
    let candidates = {
        let prefer_cmd =
            windows_pathext_prefers_cmd_over_exe(env::var("PATHEXT").ok().as_deref());
        let extensions: [&str; 4] = if prefer_cmd {
            ["cmd", "exe", "bat", "com"]
        } else {
            ["exe", "cmd", "bat", "com"]
        };
        let mut result = Vec::new();
        for directory in &directories {
            for ext in extensions {
                let candidate = directory.join(format!("hermes.{ext}"));
                if agent_cli_executable(&candidate) && !result.contains(&candidate) {
                    result.push(candidate);
                }
            }
        }
        result
    };
    #[cfg(not(target_os = "windows"))]
    let candidates = find_all_named_agent_executables_in_directories(&directories, &["hermes"]);
    deduplicate_executable_candidates(candidates)
}

pub(crate) fn find_vscode_executable(home: &Path) -> Option<PathBuf> {
    find_named_agent_executable(home, &["code", "code-insiders"])
        .or_else(|| find_vscode_standard_executable(home))
}

fn find_vscode_standard_executable(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        [
            PathBuf::from("/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"),
            home.join("Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"),
            PathBuf::from(
                "/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code",
            ),
            home.join(
                "Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code",
            ),
        ]
        .into_iter()
        .find(|path| path.is_file())
    }
    #[cfg(target_os = "windows")]
    {
        let local = agent_configuration_environment("LOCALAPPDATA")
            .unwrap_or_else(|| home.join("AppData/Local"));
        let mut roots = vec![local.join("Programs")];
        for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = agent_configuration_environment(variable) {
                roots.push(root);
            }
        }
        let mut candidates = Vec::new();
        for root in roots {
            candidates.extend([
                root.join("Microsoft VS Code/bin/code.cmd"),
                root.join("Microsoft VS Code/Code.exe"),
                root.join("Microsoft VS Code Insiders/bin/code-insiders.cmd"),
                root.join("Microsoft VS Code Insiders/Code - Insiders.exe"),
            ]);
        }
        candidates.into_iter().find(|path| path.is_file())
    }
    #[cfg(target_os = "linux")]
    {
        [
            PathBuf::from("/usr/share/code/bin/code"),
            PathBuf::from("/usr/share/code/code"),
            PathBuf::from("/usr/lib/code/code"),
            PathBuf::from("/opt/visual-studio-code/bin/code"),
            PathBuf::from("/snap/code/current/usr/share/code/bin/code"),
            PathBuf::from("/snap/bin/code"),
            PathBuf::from("/usr/share/code-insiders/bin/code-insiders"),
            PathBuf::from("/usr/share/code-insiders/code-insiders"),
            PathBuf::from("/snap/code-insiders/current/usr/share/code-insiders/bin/code-insiders"),
            PathBuf::from("/snap/bin/code-insiders"),
            home.join(".local/share/flatpak/exports/bin/com.visualstudio.code"),
            PathBuf::from("/var/lib/flatpak/exports/bin/com.visualstudio.code"),
        ]
        .into_iter()
        .find(|path| path.is_file())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = home;
        None
    }
}

/// On Windows, OpenCode Desktop installs `opencode.exe` alongside either a root-level
/// `opencode-cli.exe` or an Electron `resources/opencode-cli.exe` sidecar. Some Electron
/// builds omit the sidecar; `resources/app.asar` still marks the Desktop bundle so we skip
/// the GUI binary instead of probing `opencode.exe --version`.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn resolve_windows_opencode_executable(path: &Path) -> Option<PathBuf> {
    if path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("opencode.exe"))
    {
        if let Some(parent) = path.parent() {
            let sidecar = parent.join("opencode-cli.exe");
            if sidecar.is_file() {
                return Some(sidecar);
            }
            let resources = parent.join("resources");
            let bundled_sidecar = resources.join("opencode-cli.exe");
            if bundled_sidecar.is_file() {
                return Some(bundled_sidecar);
            }
            if resources.join("app.asar").is_file() {
                return None;
            }
        }
    }
    Some(path.to_path_buf())
}

pub(crate) fn opencode_managed_directories_from_environment(
    home: &Path,
    install_dir: Option<&Path>,
    xdg_bin_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let mut push = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !directories.contains(&path) {
            directories.push(path);
        }
    };
    if let Some(path) = install_dir.filter(|path| !path.as_os_str().is_empty()) {
        push(path.to_path_buf());
    }
    if let Some(path) = xdg_bin_dir.filter(|path| !path.as_os_str().is_empty()) {
        push(path.to_path_buf());
    }
    push(home.join(".opencode/bin"));
    directories
}

fn resolve_platform_opencode_candidates(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        candidates
            .into_iter()
            .filter_map(|path| resolve_windows_opencode_executable(&path))
            .collect()
    }
    #[cfg(target_os = "linux")]
    {
        candidates
            .into_iter()
            .filter_map(|path| resolve_linux_opencode_executable(&path))
            .collect()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        candidates
    }
}

pub(crate) fn find_opencode_candidates(home: &Path) -> Vec<PathBuf> {
    let directories = agent_executable_directories(home);
    let mut result = resolve_platform_opencode_candidates(
        find_all_named_agent_executables_in_directories(&directories, &["opencode"]),
    );

    let install_dir = agent_lookup_environment_path("OPENCODE_INSTALL_DIR")
        .map(|path| expand_home_relative_path(home, &path));
    let xdg_bin_dir = agent_lookup_environment_path("XDG_BIN_DIR")
        .map(|path| expand_home_relative_path(home, &path));
    let mut managed_dirs = opencode_managed_directories_from_environment(
        home,
        install_dir.as_deref(),
        xdg_bin_dir.as_deref(),
    );
    let home_bin = home.join("bin");
    if !managed_dirs.contains(&home_bin) {
        let insert_at = managed_dirs.len().saturating_sub(1);
        managed_dirs.insert(insert_at, home_bin);
    }
    result.extend(resolve_platform_opencode_candidates(
        find_all_named_agent_executables_in_directories(&managed_dirs, &["opencode"]),
    ));
    #[cfg(target_os = "macos")]
    {
        for bundled in [
            PathBuf::from("/Applications/OpenCode.app/Contents/MacOS/opencode-cli"),
            home.join("Applications/OpenCode.app/Contents/MacOS/opencode-cli"),
        ] {
            if agent_cli_executable(&bundled) {
                result.push(bundled);
            }
        }
    }
    result.extend(resolve_platform_opencode_candidates(
        find_all_named_agent_executables_in_directories(&directories, &["opencode-cli"]),
    ));
    deduplicate_executable_candidates(result)
}

pub(crate) fn find_opencode_executable(home: &Path) -> Option<PathBuf> {
    find_opencode_candidates(home).into_iter().next()
}

pub(crate) fn find_deepseek_harness_candidates(home: &Path) -> Vec<PathBuf> {
    let mut result = find_all_named_agent_executables_in_directories(
        &agent_executable_directories(home),
        &["dsh"],
    );
    let dsh_home = deepseek_harness_home(home);
    result.extend(find_all_named_agent_executables_in_directories(
        &[dsh_home.join("bin"), home.join(".dsh/bin")],
        &["dsh"],
    ));
    #[cfg(target_os = "macos")]
    {
        let roots = [home.join("Applications"), PathBuf::from("/Applications")];
        if let Some(bundled) = find_deepseek_harness_managed_executable_in_roots(home, &roots) {
            result.push(bundled);
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(desktop) = find_deepseek_harness_desktop_application(home) {
        for root in linux_desktop_installation_roots(&desktop) {
            for candidate in [
                root.join("resources/runtime/cli/bin/dsh"),
                root.join("resources/app.asar.unpacked/runtime/cli/bin/dsh"),
            ] {
                if agent_cli_executable(&candidate) {
                    result.push(candidate);
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(desktop) = find_deepseek_harness_desktop_application(home) {
        if let Some(root) = desktop.parent() {
            result.extend(find_all_named_agent_executables_in_directories(
                &[
                    root.join("resources/runtime/cli/bin"),
                    root.join("resources/app.asar.unpacked/runtime/cli/bin"),
                ],
                &["dsh"],
            ));
        }
    }
    deduplicate_executable_candidates(result)
}

pub(crate) fn find_deepseek_harness_executable(home: &Path) -> Option<PathBuf> {
    find_deepseek_harness_candidates(home).into_iter().next()
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn find_deepseek_harness_managed_executable_in_roots(
    home: &Path,
    app_roots: &[PathBuf],
) -> Option<PathBuf> {
    let dsh_home_bin = deepseek_harness_home(home).join("bin/dsh");
    let mut candidates = vec![dsh_home_bin, home.join(".dsh/bin/dsh")];
    candidates.extend(
        app_roots
            .iter()
            .map(|root| root.join("DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh")),
    );
    candidates
        .into_iter()
        .find(|path| agent_cli_executable(path))
}

pub(crate) fn kimi_managed_directories_from_environment(
    home: &Path,
    install_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(dir) = install_dir.filter(|path| !path.as_os_str().is_empty()) {
        directories.push(dir.join("bin"));
    }
    let home_bin = kimi_code_home(home).join("bin");
    if !directories.contains(&home_bin) {
        directories.push(home_bin);
    }
    directories
}

pub(crate) fn find_kimi_code_candidates(home: &Path) -> Vec<PathBuf> {
    let install_dir = agent_lookup_environment_path("KIMI_INSTALL_DIR")
        .map(|path| expand_home_relative_path(home, &path));
    let mut directories = kimi_managed_directories_from_environment(home, install_dir.as_deref());
    for dir in agent_executable_directories(home) {
        if !directories.contains(&dir) {
            directories.push(dir);
        }
    }
    deduplicate_executable_candidates(find_all_named_agent_executables_in_directories(
        &directories,
        &["kimi"],
    ))
}

pub(crate) fn find_kimi_code_executable(home: &Path) -> Option<PathBuf> {
    find_kimi_code_candidates(home).into_iter().next()
}

pub(crate) fn grok_managed_directories_from_environment(
    home: &Path,
    bin_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(dir) = bin_dir.filter(|path| !path.as_os_str().is_empty()) {
        directories.push(dir.to_path_buf());
    }
    let home_bin = grok_build_home(home).join("bin");
    if !directories.contains(&home_bin) {
        directories.push(home_bin);
    }
    directories
}

pub(crate) fn find_grok_build_candidates(home: &Path) -> Vec<PathBuf> {
    let bin_dir = agent_lookup_environment_path("GROK_BIN_DIR")
        .map(|path| expand_home_relative_path(home, &path));
    let mut directories = grok_managed_directories_from_environment(home, bin_dir.as_deref());
    for dir in agent_executable_directories(home) {
        if !directories.contains(&dir) {
            directories.push(dir);
        }
    }
    deduplicate_executable_candidates(find_all_named_agent_executables_in_directories(
        &directories,
        &["grok"],
    ))
}

pub(crate) fn find_grok_build_executable(home: &Path) -> Option<PathBuf> {
    find_grok_build_candidates(home).into_iter().next()
}

/// Pi ships via npm/managed installer, while PyPI has an unrelated Python package named `pi`
/// whose Windows console script lands at `<python>/Scripts/pi.exe`. Skip that foreign launcher.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn is_foreign_pip_pi_launcher(path: &Path) -> bool {
    path.to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
        .ends_with("/scripts/pi.exe")
}

/// On Unix, PyPI's unrelated Python package `pi` installs a Python console script named `pi`
/// with a Python shebang importing `pi`. Skip it so it is never mistaken for the Pi coding agent.
#[cfg(any(unix, test))]
pub(crate) fn is_foreign_unix_pip_pi_launcher(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 512];
    let Ok(read) = file.read(&mut buf) else {
        return false;
    };
    let header = String::from_utf8_lossy(&buf[..read]);
    let Some(first_line) = header.lines().next() else {
        return false;
    };
    if !first_line.starts_with("#!") || !first_line.to_ascii_lowercase().contains("python") {
        return false;
    }
    header.contains("from pi")
        || header.contains("import pi")
        || header.contains("load_entry_point('pi'")
        || header.contains("load_entry_point(\"pi\"")
}

pub(crate) fn find_pi_executable_candidates(home: &Path) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let agent_bin = pi_agent_directory(home).join("bin");
    directories.push(agent_bin);
    let default_bin = home.join(".pi/agent/bin");
    if !directories.contains(&default_bin) {
        directories.push(default_bin);
    }
    for dir in agent_executable_directories(home) {
        if !directories.contains(&dir) {
            directories.push(dir);
        }
    }
    let candidates = find_all_named_agent_executables_in_directories(&directories, &["pi"]);
    let filtered = candidates
        .into_iter()
        .filter(|path| {
            #[cfg(target_os = "windows")]
            if is_foreign_pip_pi_launcher(path) {
                return false;
            }
            #[cfg(unix)]
            if is_foreign_unix_pip_pi_launcher(path) {
                return false;
            }
            let _ = path;
            true
        })
        .collect();
    deduplicate_executable_candidates(filtered)
}

pub fn find_pi_executable(home: &Path) -> Option<PathBuf> {
    find_pi_executable_candidates(home).into_iter().next()
}

pub(crate) fn find_named_agent_executable(home: &Path, names: &[&str]) -> Option<PathBuf> {
    find_named_agent_executable_in_directories(&agent_executable_directories(home), names)
}

pub(crate) fn agent_cli_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(target_os = "windows")]
    {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                ["exe", "cmd", "bat", "com"]
                    .iter()
                    .any(|expected| extension.eq_ignore_ascii_case(expected))
            })
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    true
}

pub fn find_named_agent_executable_in_directories(
    directories: &[PathBuf],
    names: &[&str],
) -> Option<PathBuf> {
    find_all_named_agent_executables_in_directories(directories, names).into_iter().next()
}

pub(crate) fn find_all_named_agent_executables_in_directories(
    directories: &[PathBuf],
    names: &[&str],
) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for directory in directories {
        for name in names {
            #[cfg(target_os = "windows")]
            let candidates = [
                directory.join(format!("{name}.exe")),
                directory.join(format!("{name}.cmd")),
                directory.join(format!("{name}.bat")),
                directory.join(format!("{name}.com")),
            ];
            #[cfg(not(target_os = "windows"))]
            let candidates = [directory.join(name)];
            for candidate in candidates {
                if agent_cli_executable(&candidate) && !result.contains(&candidate) {
                    result.push(candidate);
                }
            }
        }
    }
    result
}

pub(crate) fn find_codex_executable(home: &Path) -> Option<PathBuf> {
    resolve_codex_cli(home, None).ok().flatten().map(|resolved| resolved.path)
}

#[derive(Debug)]
pub struct ResolvedCodexCli {
    pub path: PathBuf,
    pub version: String,
}

pub fn resolve_codex_cli(
    home: &Path,
    executable_override: Option<&Path>,
) -> Result<Option<ResolvedCodexCli>, String> {
    let environment_override = env::var_os("CODEX_CLI_PATH")
        .filter(|path| !path.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| agent_lookup_environment_path("CODEX_CLI_PATH"))
        .map(|path| expand_home_relative_path(home, &path));
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut directories = agent_executable_directories(home);
    #[cfg(target_os = "windows")]
    {
        // Standalone OpenAI Codex Installer.exe/.msi install location (distinct from the
        // private Codex Desktop versioned bin directory).
        let local = agent_configuration_environment("LOCALAPPDATA")
            .unwrap_or_else(|| home.join("AppData/Local"));
        let standalone = local.join("Programs/OpenAI/Codex/bin");
        if !directories.contains(&standalone) {
            directories.push(standalone);
        }
    }
    resolve_codex_cli_in_directories(
        home, executable_override, environment_override.as_deref(),
        &directories,
    )
}

pub fn resolve_codex_cli_in_directories(
    home: &Path,
    executable_override: Option<&Path>,
    environment_override: Option<&Path>,
    directories: &[PathBuf],
) -> Result<Option<ResolvedCodexCli>, String> {
    let validate = |path: PathBuf| {
        let path = if path.is_absolute() { path } else {
            env::current_dir().ok()?.join(path)
        };
        if !agent_cli_executable(&path) {
            return None;
        }
        let version = read_agent_version_with_process_group(&path, home, true)?;
        Some(ResolvedCodexCli { path, version })
    };
    if let Some(path) = executable_override.or(environment_override) {
        return validate(path.to_path_buf()).map(Some).ok_or_else(|| {
            format!("Codex CLI at {} could not be executed or did not return a version. Check the configured CLI path", path.display())
        });
    }
    Ok(find_all_named_agent_executables_in_directories(directories, &["codex"])
        .into_iter().find_map(validate))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn is_windows_app_execution_alias_dir(path: &Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    normalized
        .trim_end_matches('\\')
        .ends_with("\\microsoft\\windowsapps")
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn expand_windows_env_vars_with_lookup(
    raw: &str,
    process: &impl Fn(&str) -> Option<String>,
    registry: &impl Fn(&str) -> Option<String>,
    expanding: &mut Vec<String>,
) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find('%') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('%') {
            None => {
                out.push('%');
                out.push_str(after);
                rest = "";
                break;
            }
            Some(close) => {
                let name = &after[..close];
                let is_ident =
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                let value = if is_ident {
                    process(name).or_else(|| {
                        if expanding.len() >= 32
                            || expanding.iter().any(|var| var.eq_ignore_ascii_case(name))
                        {
                            return None;
                        }
                        let nested = registry(name)?;
                        expanding.push(name.to_owned());
                        let expanded = expand_windows_env_vars_with_lookup(
                            &nested, process, registry, expanding,
                        );
                        expanding.pop();
                        Some(expanded)
                    })
                } else {
                    None
                };
                match value {
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[close + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(not(test))]
pub(crate) fn agent_lookup_environment_os(name: &str) -> Option<std::ffi::OsString> {
    if let Some(value) = env::var_os(name).filter(|value| !value.is_empty()) {
        return Some(value);
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(value) = cached_login_shell_env().vars.get(name) {
        if !value.is_empty() {
            return Some(std::ffi::OsString::from(value));
        }
    }
    None
}

#[cfg(test)]
pub(crate) fn agent_lookup_environment_os(_: &str) -> Option<std::ffi::OsString> {
    None
}

pub(crate) fn agent_lookup_environment_path(name: &str) -> Option<PathBuf> {
    agent_lookup_environment_os(name)
        .filter(|value| !value.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}

#[cfg(not(target_os = "windows"))]
pub(crate) const LOGIN_SHELL_PATH_MARKER: &str = "\0__ECPA_LOGIN_PATH__\0";

#[cfg(not(target_os = "windows"))]
const LOGIN_SHELL_FORWARDED_VARS: &[&str] = &[
    "VP_HOME",
    "VP_BIN_DIR",
    "VP_DATA_DIR",
    "VP_CACHE_DIR",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
];

#[cfg(not(target_os = "windows"))]
const LOGIN_SHELL_LOOKUP_VARS: &[&str] = &[
    "NVM_DIR",
    "FNM_DIR",
    "MISE_DATA_DIR",
    "PNPM_HOME",
    "BUN_INSTALL",
    "NPM_CONFIG_PREFIX",
    "npm_config_prefix",
    "VOLTA_HOME",
    "UV_TOOL_BIN_DIR",
    "XDG_BIN_DIR",
    "XDG_DATA_DIRS",
    "ASDF_DATA_DIR",
    "GOPATH",
    "OPENCODE_INSTALL_DIR",
    "KIMI_INSTALL_DIR",
    "GROK_BIN_DIR",
    "STEPCODE_INSTALL_DIR",
    "WORKBUDDY_INSTALL_DIR",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "CODEX_CLI_PATH",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_DIR",
    "OPENCLAW_CONFIG_PATH",
    "OPENCLAW_STATE_DIR",
    "OPENCLAW_HOME",
    "HERMES_HOME",
    "DSH_HOME",
    "ZCODE_HOME",
    "WORKBUDDY_CONFIG_DIR",
    "CODEBUDDY_CONFIG_DIR",
    "STEP_CODING_AGENT_DIR",
    "STEPCODE_CONFIG_DIR",
    "COPILOT_HOME",
    "KIMI_CODE_HOME",
    "KIMI_SHARE_DIR",
    "GROK_HOME",
    "PI_CONFIG_DIR",
    "OMP_PROFILE",
    "PI_PROFILE",
    "PI_CODING_AGENT_DIR",
    "VSCODE_PORTABLE",
    "VSCODE_EXTENSIONS",
];

#[cfg(not(target_os = "windows"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LoginShellEnvironment {
    pub(crate) path_directories: Vec<PathBuf>,
    pub(crate) vars: std::collections::HashMap<String, String>,
}

#[cfg(not(target_os = "windows"))]
fn is_captured_login_shell_var(key: &str) -> bool {
    LOGIN_SHELL_FORWARDED_VARS.contains(&key) || LOGIN_SHELL_LOOKUP_VARS.contains(&key)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn is_valid_login_shell(shell: &str) -> bool {
    matches!(
        shell.rsplit('/').next().unwrap_or(shell),
        "sh" | "bash" | "zsh" | "fish" | "dash"
    )
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn login_shell_flag(shell: &str) -> &'static str {
    match shell.rsplit('/').next().unwrap_or(shell) {
        "dash" | "sh" => "-c",
        "fish" => "-lc",
        _ => "-lic",
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn parse_login_shell_env_output(raw: &str) -> LoginShellEnvironment {
    let Some((_, records)) = raw.split_once(LOGIN_SHELL_PATH_MARKER) else {
        return LoginShellEnvironment::default();
    };
    let mut result = LoginShellEnvironment::default();
    let mut seen_paths = std::collections::HashSet::new();
    for (key, value) in records
        .split('\0')
        .filter_map(|entry| entry.split_once('='))
    {
        if value.is_empty() {
            continue;
        }
        if key == "PATH" {
            for path in env::split_paths(value).filter(|path| path.is_absolute()) {
                if seen_paths.insert(path.clone()) {
                    result.path_directories.push(path);
                }
            }
        } else if is_captured_login_shell_var(key) {
            result.vars.insert(key.to_string(), value.to_string());
        }
    }
    result
}

#[cfg(all(not(target_os = "windows"), test))]
pub(crate) fn parse_login_shell_path_output(raw: &str) -> Vec<PathBuf> {
    parse_login_shell_env_output(raw).path_directories
}

#[cfg(all(not(target_os = "windows"), not(test)))]
struct LoginShellCacheEntry {
    env: LoginShellEnvironment,
    expires_at: Option<Instant>,
}

#[cfg(all(not(target_os = "windows"), not(test)))]
fn login_shell_cache() -> &'static std::sync::Mutex<Option<LoginShellCacheEntry>> {
    static LOGIN_SHELL_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<LoginShellCacheEntry>>> =
        std::sync::OnceLock::new();
    LOGIN_SHELL_CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

#[cfg(all(not(target_os = "windows"), not(test)))]
fn passwd_login_shell() -> Option<String> {
    let uid = unsafe { libc::geteuid() };
    let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let initial = unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) };
    let mut buf_len = if initial > 0 { initial as usize } else { 4096 };
    for _ in 0..4 {
        let mut buf = vec![0u8; buf_len];
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE {
            buf_len *= 2;
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        let pwd = unsafe { pwd.assume_init() };
        if pwd.pw_shell.is_null() {
            return None;
        }
        let shell = unsafe { std::ffi::CStr::from_ptr(pwd.pw_shell) }
            .to_string_lossy()
            .into_owned();
        return (!shell.is_empty()).then_some(shell);
    }
    None
}

#[cfg(all(not(target_os = "windows"), not(test)))]
fn resolve_unix_login_shell() -> String {
    if let Some(shell) = env::var("SHELL")
        .ok()
        .filter(|value| is_valid_login_shell(value) && Path::new(value).is_file())
    {
        return shell;
    }
    if let Some(shell) = passwd_login_shell()
        .filter(|value| is_valid_login_shell(value) && Path::new(value).is_file())
    {
        return shell;
    }
    for fallback in [
        "/bin/bash",
        "/usr/bin/bash",
        "/bin/zsh",
        "/usr/bin/zsh",
        "/bin/sh",
    ] {
        if Path::new(fallback).is_file() {
            return fallback.to_string();
        }
    }
    "/bin/sh".to_string()
}

#[cfg(all(not(target_os = "windows"), not(test)))]
fn run_login_shell_probe(shell: &str, flag: &str, script: &str) -> Option<LoginShellEnvironment> {
    let mut command = Command::new(shell);
    command.arg(flag).arg(script);
    if let Some(home) = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
    {
        command.current_dir(home);
    }
    sanitize_host_command_environment(&mut command);
    let output = command_output_with_timeout_and_process_group(
        &mut command,
        LOGIN_SHELL_PROBE_TIMEOUT,
        true,
    )
    .ok()??;
    if !output.status.success() {
        return None;
    }
    #[allow(unused_mut)]
    let mut parsed = parse_login_shell_env_output(&String::from_utf8_lossy(&output.stdout));
    #[cfg(target_os = "linux")]
    if let Some(root) = appimage_mount_root() {
        parsed
            .path_directories
            .retain(|path| !path_within_root(path, &root));
    }
    (!parsed.path_directories.is_empty()).then_some(parsed)
}

#[cfg(all(not(target_os = "windows"), not(test)))]
fn probe_login_shell_environment() -> LoginShellEnvironment {
    const AWK_DUMP_SCRIPT: &str = r#"exec /usr/bin/env awk 'BEGIN {
        printf "%c__ECPA_LOGIN_PATH__%c", 0, 0
        for (k in ENVIRON) printf "%s=%s%c", k, ENVIRON[k], 0
    }'"#;
    #[cfg(target_os = "linux")]
    const ENV_ZERO_DUMP_SCRIPT: &str = r#"printf '\0__ECPA_LOGIN_PATH__\0'; /usr/bin/env -0"#;

    let shell = resolve_unix_login_shell();
    let primary_flag = login_shell_flag(&shell);

    if let Some(env) = run_login_shell_probe(&shell, primary_flag, AWK_DUMP_SCRIPT) {
        return env;
    }
    #[cfg(target_os = "linux")]
    if let Some(env) = run_login_shell_probe(&shell, primary_flag, ENV_ZERO_DUMP_SCRIPT) {
        return env;
    }
    if primary_flag == "-lic" {
        if let Some(env) = run_login_shell_probe(&shell, "-lc", AWK_DUMP_SCRIPT) {
            return env;
        }
        #[cfg(target_os = "linux")]
        if let Some(env) = run_login_shell_probe(&shell, "-lc", ENV_ZERO_DUMP_SCRIPT) {
            return env;
        }
    }
    LoginShellEnvironment::default()
}

#[cfg(all(not(target_os = "windows"), not(test)))]
pub(crate) fn cached_login_shell_env() -> LoginShellEnvironment {
    let mut guard = login_shell_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = Instant::now();
    if let Some(entry) = guard.as_ref() {
        if entry.expires_at.is_none_or(|deadline| now < deadline) {
            return entry.env.clone();
        }
    }
    let probed = probe_login_shell_environment();
    let expires_at = probed
        .path_directories
        .is_empty()
        .then(|| Instant::now() + LOGIN_SHELL_MISS_CACHE_TTL);
    *guard = Some(LoginShellCacheEntry {
        env: probed.clone(),
        expires_at,
    });
    probed
}

#[cfg(all(not(target_os = "windows"), not(test)))]
pub(crate) fn invalidate_login_shell_cache_on_miss() {
    let mut guard = login_shell_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard
        .as_ref()
        .is_some_and(|entry| entry.expires_at.is_some())
    {
        *guard = None;
    }
}

#[cfg(all(not(target_os = "windows"), not(test)))]
pub(crate) fn apply_login_shell_forwarded_vars(command: &mut Command) {
    let env = cached_login_shell_env();
    for variable in LOGIN_SHELL_FORWARDED_VARS {
        if env::var_os(variable).is_none() {
            if let Some(value) = env.vars.get(*variable) {
                if !value.is_empty() {
                    command.env(variable, value);
                }
            }
        }
    }
}

fn parse_version_dir_sort_key(name: &str) -> (bool, Vec<u64>) {
    let stripped = name
        .strip_prefix('v')
        .or_else(|| name.strip_prefix('V'))
        .unwrap_or(name);
    if stripped.starts_with(|character: char| character.is_ascii_digit()) {
        (true, parse_dotted_version_sort_key(stripped))
    } else {
        (false, Vec::new())
    }
}

fn push_sorted_child_directories(
    root: &Path,
    suffix: &[&str],
    push: &mut impl FnMut(PathBuf),
) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut entries = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| {
        let left_name = left
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let right_name = right
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        parse_version_dir_sort_key(right_name)
            .cmp(&parse_version_dir_sort_key(left_name))
            .then_with(|| right.cmp(left))
    });
    for entry in entries {
        let mut candidate = entry;
        for component in suffix {
            candidate.push(component);
        }
        if suffix.is_empty() || candidate.is_dir() {
            push(candidate);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn is_safe_nvm_alias_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && !segment.contains(['/', '\\', '\0'])
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn resolve_nvm_default_bin(nvm_dir: &Path) -> Option<PathBuf> {
    let mut target = fs::read_to_string(nvm_dir.join("alias/default"))
        .ok()?
        .trim()
        .to_string();
    for _ in 0..8 {
        if target.is_empty()
            || matches!(
                target.to_ascii_lowercase().as_str(),
                "node" | "stable" | "system" | "default"
            )
        {
            return None;
        }
        let next = if let Some(rest) = target.strip_prefix("lts/") {
            is_safe_nvm_alias_segment(rest)
                .then(|| fs::read_to_string(nvm_dir.join("alias/lts").join(rest)).ok())
                .flatten()
        } else if is_safe_nvm_alias_segment(&target) {
            fs::read_to_string(nvm_dir.join("alias").join(&target)).ok()
        } else {
            None
        };
        match next.map(|value| value.trim().to_string()) {
            Some(resolved) if !resolved.is_empty() && resolved != target => target = resolved,
            _ => break,
        }
    }

    let versions_root = nvm_dir.join("versions/node");
    let normalized = target
        .strip_prefix('v')
        .or_else(|| target.strip_prefix('V'))
        .unwrap_or(&target);
    let prefixed = format!("v{normalized}");

    for exact in [&target, &prefixed] {
        if is_safe_nvm_alias_segment(exact) {
            let candidate = versions_root.join(exact).join("bin");
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }

    let prefix_with_dot = format!("{prefixed}.");
    let mut matches = fs::read_dir(&versions_root)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name == prefixed || name.starts_with(&prefix_with_dot))
                && path.join("bin").is_dir()
        })
        .collect::<Vec<_>>();
    matches.sort_by(|left, right| {
        let left_name = left
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let right_name = right
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        parse_version_dir_sort_key(right_name)
            .cmp(&parse_version_dir_sort_key(left_name))
            .then_with(|| right.cmp(left))
    });
    matches.into_iter().next().map(|dir| dir.join("bin"))
}

#[cfg(unix)]
fn is_unix_system_path_dir(path: &Path) -> bool {
    let trimmed = path.to_str().map(|value| value.trim_end_matches('/'));
    matches!(
        trimmed,
        Some(
            "/usr/local/bin"
                | "/usr/local/sbin"
                | "/usr/bin"
                | "/usr/sbin"
                | "/bin"
                | "/sbin"
                | "/usr/games"
                | "/usr/local/games"
        )
    )
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_cli_manager_search_directories(
    home: &Path,
    environment: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let mut push = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !directories.contains(&path) {
            directories.push(path);
        }
    };
    let app_data = environment("APPDATA")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Roaming"));
    let local = environment("LOCALAPPDATA")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Local"));
    let program_data = environment("ProgramData")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));

    push(app_data.join("npm"));
    push(home.join(".npm-global"));
    push(local.join("pnpm"));
    push(local.join("Volta/bin"));
    push(local.join("Yarn/bin"));
    push(PathBuf::from(r"C:\Program Files\nodejs"));

    // fnm only modifies PATH via `fnm env` per shell; aliases\default is stable for GUI processes.
    if let Some(fnm_dir) = environment("FNM_DIR").filter(|path| !path.is_empty()) {
        push(PathBuf::from(fnm_dir).join("aliases/default"));
    }
    push(home.join(".fnm/aliases/default"));
    push(app_data.join("fnm/aliases/default"));

    // NVM for Windows
    if let Some(nvm_home) = environment("NVM_HOME").filter(|path| !path.is_empty()) {
        let nvm_home = PathBuf::from(nvm_home);
        push(nvm_home.clone());
        push_sorted_child_directories(&nvm_home, &[], &mut push);
    }
    let default_nvm = app_data.join("nvm");
    push(default_nvm.clone());
    push_sorted_child_directories(&default_nvm, &[], &mut push);

    // Scoop shims
    if let Some(scoop) = environment("SCOOP").filter(|path| !path.is_empty()) {
        push(PathBuf::from(scoop).join("shims"));
    }
    if let Some(scoop_global) = environment("SCOOP_GLOBAL").filter(|path| !path.is_empty()) {
        push(PathBuf::from(scoop_global).join("shims"));
    }
    push(home.join("scoop/shims"));
    push(program_data.join("scoop/shims"));

    for root in [
        local.join("Programs/Python"),
        local.join("Python"),
        app_data.join("Python"),
    ] {
        push_sorted_child_directories(&root, &["Scripts"], &mut push);
    }

    directories
}

pub(crate) fn agent_executable_directories(home: &Path) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    let registered = windows_registered_path_directories();
    #[cfg(all(not(target_os = "windows"), not(test)))]
    let login_env = cached_login_shell_env();
    #[cfg(all(not(target_os = "windows"), not(test)))]
    let registered = login_env.path_directories.as_slice();
    #[cfg(all(not(target_os = "windows"), test))]
    let registered: &[PathBuf] = &[];
    agent_executable_directories_from_environment(
        home,
        |name| {
            let direct = env::var_os(name).filter(|value| !value.is_empty());
            #[cfg(all(not(target_os = "windows"), not(test)))]
            {
                direct.or_else(|| {
                    login_env
                        .vars
                        .get(name)
                        .filter(|value| !value.is_empty())
                        .map(std::ffi::OsString::from)
                })
            }
            #[cfg(any(target_os = "windows", test))]
            {
                direct
            }
        },
        &registered,
    )
}

pub fn agent_executable_directories_from_environment(
    home: &Path,
    environment: impl Fn(&str) -> Option<std::ffi::OsString>,
    registered: &[PathBuf],
) -> Vec<PathBuf> {
    #[cfg(any(target_os = "linux", test))]
    let appimage_root = appimage_mount_root_from(environment("APPIMAGE"), environment("APPDIR"));

    let mut directories = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |path: PathBuf| {
        if path.as_os_str().is_empty() || !path.is_absolute() {
            return;
        }
        #[cfg(target_os = "windows")]
        if is_windows_app_execution_alias_dir(&path) {
            return;
        }
        #[cfg(any(target_os = "linux", test))]
        if appimage_root
            .as_deref()
            .is_some_and(|root| path_within_root(&path, root))
        {
            return;
        }
        if seen.insert(path.clone()) {
            directories.push(path);
        }
    };

    #[cfg(unix)]
    let mut deferred_system_paths = Vec::new();

    if let Some(path) = environment("PATH") {
        for segment in env::split_paths(&path) {
            #[cfg(unix)]
            if is_unix_system_path_dir(&segment) {
                deferred_system_paths.push(segment);
                continue;
            }
            push(segment);
        }
    }
    registered.iter().cloned().for_each(&mut push);

    #[cfg(not(target_os = "windows"))]
    let xdg_data_home = environment("XDG_DATA_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    #[cfg(not(target_os = "windows"))]
    let xdg_config_home = environment("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    #[cfg(not(target_os = "windows"))]
    let xdg_state_home = environment("XDG_STATE_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());

    [
        home.join(".local/bin"),
        home.join(".npm-global/bin"),
        home.join(".npm-packages/bin"),
        home.join("n/bin"),
        home.join(".bun/bin"),
        home.join(".deno/bin"),
        home.join(".yarn/bin"),
        home.join(".config/yarn/global/node_modules/.bin"),
        home.join(".cargo/bin"),
        home.join(".volta/bin"),
        home.join(".asdf/shims"),
        home.join(".local/share/mise/shims"),
        home.join(".config/mise/shims"),
        home.join(".nvm/current/bin"),
        home.join(".local/share/fnm/aliases/default/bin"),
        home.join(".fnm/aliases/default/bin"),
        home.join(".local/share/pnpm/bin"),
        home.join(".local/share/pnpm"),
        home.join(".pyenv/shims"),
        home.join("bin"),
        home.join("go/bin"),
    ]
    .into_iter()
    .for_each(&mut push);

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(data_home) = xdg_data_home.as_deref() {
            push(data_home.join("mise/shims"));
            push(data_home.join("fnm/aliases/default/bin"));
            push(data_home.join("pnpm/bin"));
            push(data_home.join("pnpm"));
        }
        if let Some(config_home) = xdg_config_home.as_deref() {
            push(config_home.join("mise/shims"));
            push(config_home.join("yarn/global/node_modules/.bin"));
        }
    }

    for variable in [
        "PNPM_HOME",
        "BUN_INSTALL",
        "NPM_CONFIG_PREFIX",
        "npm_config_prefix",
        "VOLTA_HOME",
        "UV_TOOL_BIN_DIR",
        "XDG_BIN_DIR",
        "ASDF_DATA_DIR",
        "NVM_SYMLINK",
    ] {
        if let Some(path) = environment(variable).filter(|path| !path.is_empty()) {
            let path = PathBuf::from(path);
            match variable {
                "NPM_CONFIG_PREFIX" | "npm_config_prefix" => {
                    push(if cfg!(target_os = "windows") {
                        path
                    } else {
                        path.join("bin")
                    });
                }
                "BUN_INSTALL" | "VOLTA_HOME" => push(path.join("bin")),
                "ASDF_DATA_DIR" => push(path.join("shims")),
                "PNPM_HOME" => {
                    #[cfg(not(target_os = "windows"))]
                    push(path.join("bin"));
                    push(path);
                }
                _ => push(path),
            }
        }
    }
    if let Some(mise_data_dir) = environment("MISE_DATA_DIR").filter(|path| !path.is_empty()) {
        let mise_data_dir = PathBuf::from(mise_data_dir);
        push(mise_data_dir.join("shims"));
        push_sorted_child_directories(&mise_data_dir.join("installs/node"), &["bin"], &mut push);
    }
    if let Some(nvm_dir) = environment("NVM_DIR").filter(|path| !path.is_empty()) {
        let nvm_dir = PathBuf::from(nvm_dir);
        push(nvm_dir.join("current/bin"));
        #[cfg(not(target_os = "windows"))]
        if let Some(default_bin) = resolve_nvm_default_bin(&nvm_dir) {
            push(default_bin);
        }
        push_sorted_child_directories(&nvm_dir.join("versions/node"), &["bin"], &mut push);
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(fnm_dir) = environment("FNM_DIR").filter(|path| !path.is_empty()) {
        let fnm_dir = PathBuf::from(fnm_dir);
        push(fnm_dir.join("aliases/default/bin"));
        push_sorted_child_directories(
            &fnm_dir.join("node-versions"),
            &["installation", "bin"],
            &mut push,
        );
    }
    if let Some(gopath) = environment("GOPATH").filter(|path| !path.is_empty()) {
        for entry in env::split_paths(&gopath) {
            if !entry.as_os_str().is_empty() {
                push(entry.join("bin"));
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    if let Some(default_bin) = resolve_nvm_default_bin(&home.join(".nvm")) {
        push(default_bin);
    }

    for root in [
        home.join(".local/share/mise/installs/node"),
        home.join(".nvm/versions/node"),
        home.join(".local/state/fnm_multishells"),
    ] {
        push_sorted_child_directories(&root, &["bin"], &mut push);
    }
    for root in [
        home.join(".local/share/fnm/node-versions"),
        home.join(".fnm/node-versions"),
    ] {
        push_sorted_child_directories(&root, &["installation", "bin"], &mut push);
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(data_home) = xdg_data_home.as_deref() {
            push_sorted_child_directories(
                &data_home.join("mise/installs/node"),
                &["bin"],
                &mut push,
            );
            push_sorted_child_directories(
                &data_home.join("fnm/node-versions"),
                &["installation", "bin"],
                &mut push,
            );
        }
        if let Some(state_home) = xdg_state_home.as_deref() {
            push_sorted_child_directories(
                &state_home.join("fnm_multishells"),
                &["bin"],
                &mut push,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        push(home.join("Library/pnpm/bin"));
        push(home.join("Library/pnpm"));
        push(PathBuf::from("/opt/homebrew/bin"));
        push_sorted_child_directories(
            &home.join("Library/Application Support/fnm/node-versions"),
            &["installation", "bin"],
            &mut push,
        );
        push_sorted_child_directories(&home.join("Library/Python"), &["bin"], &mut push);
    }

    #[cfg(target_os = "linux")]
    for path in [
        PathBuf::from("/home/linuxbrew/.linuxbrew/bin"),
        PathBuf::from("/home/linuxbrew/.linuxbrew/sbin"),
        home.join(".linuxbrew/bin"),
        home.join(".nix-profile/bin"),
        PathBuf::from("/nix/var/nix/profiles/default/bin"),
        PathBuf::from("/run/current-system/sw/bin"),
        home.join(".local/share/flatpak/exports/bin"),
        PathBuf::from("/var/lib/flatpak/exports/bin"),
        PathBuf::from("/snap/bin"),
    ] {
        push(path);
    }

    #[cfg(unix)]
    {
        for path in deferred_system_paths {
            push(path);
        }
        for path in ["/usr/local/bin", "/usr/bin", "/bin"] {
            push(PathBuf::from(path));
        }
    }

    #[cfg(target_os = "windows")]
    for path in windows_cli_manager_search_directories(home, &environment) {
        push(path);
    }

    directories
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_display_name_matches_claude_desktop(name: &str) -> bool {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    if matches!(lower.as_str(), "claude" | "claude desktop" | "anthropic claude") {
        return true;
    }
    if lower.starts_with("claude desktop") {
        let rest = &lower["claude desktop".len()..];
        return rest.starts_with([' ', '(', '-']);
    }
    if lower.starts_with("anthropic claude") {
        let rest = &lower["anthropic claude".len()..];
        return rest.starts_with([' ', '(', '-']);
    }
    if let Some(rest) = lower.strip_prefix("claude") {
        return rest.starts_with(['(', '-'])
            || rest.starts_with(" (")
            || rest.starts_with(" -");
    }
    false
}

fn parse_dotted_version_sort_key(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map(|part| {
            let digits = part
                .chars()
                .take_while(|character| character.is_ascii_digit())
                .collect::<String>();
            digits.parse::<u64>().unwrap_or(0)
        })
        .collect()
}

#[cfg(any(target_os = "windows", test))]
fn find_windows_claude_exe_in_dir(dir: &Path) -> Option<PathBuf> {
    ["Claude.exe", "claude.exe"]
        .into_iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

#[cfg(any(target_os = "windows", test))]
fn sorted_windows_squirrel_app_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut app_dirs = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let version = {
                let name = path.file_name()?.to_str()?;
                let lower = name.to_ascii_lowercase();
                let suffix = lower.strip_prefix("app-")?.trim();
                (!suffix.is_empty()).then(|| name[4..].trim().to_string())
            }?;
            Some((version, path))
        })
        .collect::<Vec<_>>();
    app_dirs.sort_by(|(left_ver, left_path), (right_ver, right_path)| {
        parse_dotted_version_sort_key(right_ver)
            .cmp(&parse_dotted_version_sort_key(left_ver))
            .then_with(|| right_path.cmp(left_path))
    });
    app_dirs
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn find_windows_squirrel_claude_executable(root: &Path) -> Option<PathBuf> {
    for (_, app_dir) in sorted_windows_squirrel_app_dirs(root) {
        if let Some(exe) = find_windows_claude_exe_in_dir(&app_dir) {
            return Some(exe);
        }
    }
    find_windows_claude_exe_in_dir(root)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn extract_windows_squirrel_claude_version(executable: &Path) -> Option<String> {
    let parent = executable.parent()?;
    if let Some(parent_name) = parent.file_name().and_then(|value| value.to_str()) {
        if parent_name.len() > 4 && parent_name[..4].eq_ignore_ascii_case("app-") {
            if let Some(version) = normalize_detected_agent_version(&parent_name[4..]) {
                return Some(version);
            }
        }
    }
    sorted_windows_squirrel_app_dirs(parent)
        .into_iter()
        .find_map(|(version, _)| normalize_detected_agent_version(&version))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn find_windows_claude_desktop_executable_in_roots(
    local_app_data: &Path,
    program_files_roots: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(exe) =
        find_windows_squirrel_claude_executable(&local_app_data.join("AnthropicClaude"))
    {
        return Some(exe);
    }
    for directory in [
        local_app_data.join("Programs/Claude"),
        local_app_data.join("Programs/AnthropicClaude"),
        local_app_data.join("Claude"),
    ] {
        if let Some(exe) = find_windows_claude_exe_in_dir(&directory) {
            return Some(exe);
        }
    }
    for root in program_files_roots {
        if let Some(exe) = find_windows_claude_exe_in_dir(&root.join("Claude")) {
            return Some(exe);
        }
        if let Some(exe) = find_windows_squirrel_claude_executable(&root.join("AnthropicClaude")) {
            return Some(exe);
        }
        if let Some(exe) = find_windows_claude_exe_in_dir(&root.join("Anthropic/Claude")) {
            return Some(exe);
        }
    }
    None
}

pub fn find_claude_desktop_executable(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        [
            PathBuf::from("/Applications/Claude.app/Contents/MacOS/Claude"),
            home.join("Applications/Claude.app/Contents/MacOS/Claude"),
        ]
        .into_iter()
        .find(|path| path.is_file())
    }
    #[cfg(target_os = "windows")]
    {
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| home.join("AppData/Local"));
        let program_files = ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(env::var_os)
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .collect::<Vec<_>>();
        find_windows_claude_desktop_executable_in_roots(&local, &program_files)
            .or_else(find_windows_registered_claude_desktop_executable)
    }
    #[cfg(target_os = "linux")]
    {
        let executable_directories = agent_executable_directories(home);
        let direct_candidates = [
            PathBuf::from("/opt/Claude/claude-desktop"),
            PathBuf::from("/opt/Claude/claude"),
            PathBuf::from("/opt/claude-desktop/claude-desktop"),
            PathBuf::from("/usr/lib/claude-desktop/claude-desktop"),
            PathBuf::from("/usr/share/claude-desktop/claude-desktop"),
            PathBuf::from("/opt/AnthropicClaude/claude-desktop"),
        ];
        let data_directories = linux_desktop_data_directories(home);
        let appimage_directories = linux_desktop_appimage_directories(home);
        find_linux_desktop_application_in_roots(
            home,
            &executable_directories,
            &["claude-desktop", "claude-desktop-native"],
            &direct_candidates,
            &data_directories,
            &appimage_directories,
            is_claude_desktop_linux_entry,
            is_claude_desktop_appimage,
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = home;
        None
    }
}

#[cfg(target_os = "windows")]
pub fn windows_command_for_executable(executable: &Path, keep_shell_open: bool) -> Command {
    use std::os::windows::process::CommandExt;

    let is_batch_script = executable
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        });
    if !is_batch_script {
        return Command::new(executable);
    }

    let mut command = Command::new(windows_command_processor());
    command.args(windows_batch_command_arguments(keep_shell_open));
    command.raw_arg(windows_batch_executable_argument(executable));
    command
}

pub fn windows_batch_command_arguments(keep_shell_open: bool) -> [&'static str; 3] {
    ["/D", if keep_shell_open { "/K" } else { "/C" }, "call"]
}

pub fn windows_batch_executable_argument(executable: &Path) -> String {
    format!("\"{}\"", path_to_string(executable))
}

pub fn command_output_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> io::Result<Option<std::process::Output>> {
    command_output_with_timeout_and_process_group(command, timeout, false)
}

pub(crate) fn command_output_with_timeout_and_process_group(
    command: &mut Command,
    timeout: Duration,
    isolate_process_group: bool,
) -> io::Result<Option<std::process::Output>> {
    #[cfg(unix)]
    if isolate_process_group {
        use std::os::unix::process::CommandExt;
        // Start a new session and process group so interactive shells detach from
        // any controlling TTY (avoiding SIGTTIN/SIGTTOU stops) and timeout cleanup
        // can reliably terminate the entire process group.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = isolate_process_group;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    #[cfg(unix)]
    let child_pid = child.id() as libc::pid_t;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Unable to read agent detection standard output"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("Unable to read agent detection error output"))?;

    let stdout_reader = thread::spawn(move || {
        let mut output = Vec::new();
        stdout.read_to_end(&mut output).map(|_| output)
    });
    let stderr_reader = thread::spawn(move || {
        let mut output = Vec::new();
        stderr.read_to_end(&mut output).map(|_| output)
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            #[cfg(unix)]
            if isolate_process_group {
                unsafe {
                    libc::kill(-child_pid, libc::SIGKILL);
                }
            }
            terminate_agent_probe_process(&mut child);
            return Ok(None);
        }
        thread::sleep(AGENT_VERSION_PROBE_POLL_INTERVAL);
    };

    #[cfg(unix)]
    if isolate_process_group {
        unsafe {
            libc::kill(-child_pid, libc::SIGKILL);
        }
    }
    let stdout = stdout_reader
        .join()
        .map_err(|_| io::Error::other("Agent detection output thread exited unexpectedly"))??;
    let stderr = stderr_reader
        .join()
        .map_err(|_| io::Error::other("Agent detection error thread exited unexpectedly"))??;
    Ok(status.map(|status| std::process::Output {
        status,
        stdout,
        stderr,
    }))
}

fn terminate_agent_probe_process(child: &mut Child) {
    #[cfg(target_os = "windows")]
    {
        let process_id = child.id().to_string();
        let mut command = Command::new("taskkill");
        command
            .args(["/PID", &process_id, "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_background_command(&mut command);
        let _ = command.status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn read_agent_version(path: &Path, home: &Path) -> Option<String> {
    read_agent_version_with_process_group(path, home, true)
}

fn read_agent_version_with_process_group(
    path: &Path,
    home: &Path,
    isolate_process_group: bool,
) -> Option<String> {
    #[cfg(target_os = "windows")]
    let mut command = windows_command_for_executable(path, false);

    #[cfg(not(target_os = "windows"))]
    let mut command = Command::new(path);

    command.arg("--version");
    if home.is_dir() {
        command.current_dir(home);
    }
    configure_background_command(&mut command);
    configure_agent_command_environment(&mut command, home, path).ok()?;
    let output = command_output_with_timeout_and_process_group(
        &mut command, AGENT_VERSION_PROBE_TIMEOUT, isolate_process_group,
    ).ok()??;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    stdout
        .lines()
        .chain(stderr.lines())
        .find_map(normalize_detected_agent_version)
}

pub(crate) fn normalize_detected_agent_version(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()
        && value.len() <= 256
        && value.chars().any(|character| character.is_ascii_digit())
        && !value.chars().any(char::is_control))
    .then(|| value.to_string())
}

pub(crate) fn inspect_claude_agent_config(
    path: &Path,
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if !path.is_file() {
        return Ok((false, None));
    }
    let root: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(path).map_err(|error| format!("Failed to read Claude Code configuration: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse Claude Code configuration: {error}"))?;
    let env = root.get("env").and_then(serde_json::Value::as_object);
    let expected_base = agent_effective_loopback_origin("claude-code", port);
    let configured = env
        .and_then(|env| env.get("ANTHROPIC_BASE_URL"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        == Some(expected_base.as_str())
        && env
            .and_then(|env| env.get("ANTHROPIC_AUTH_TOKEN"))
            .and_then(serde_json::Value::as_str)
            == Some(api_key)
        && env
            .and_then(|env| env.get(CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV))
            .and_then(serde_json::Value::as_str)
            == Some("1")
        && env
            .and_then(|env| env.get(CLAUDE_CODE_AUTO_MODE_SERVER_ENV))
            .and_then(serde_json::Value::as_str)
            == Some("0");
    let model = env
        .and_then(|env| env.get("ANTHROPIC_MODEL"))
        .and_then(serde_json::Value::as_str)
        .or_else(|| root.get("model").and_then(serde_json::Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(strip_claude_code_context_suffix)
        .map(str::to_string);
    Ok((configured, model))
}

pub(crate) fn inspect_claude_code_model_mappings(
    path: &Path,
) -> Result<Option<ClaudeDesktopModelMappings>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let root: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(path)
            .map_err(|error| format!("Failed to read Claude Code configuration: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse Claude Code configuration: {error}"))?;
    let empty_env = serde_json::Map::new();
    let env = root.get("env").and_then(serde_json::Value::as_object).unwrap_or(&empty_env);
    let fallback = env
        .get("ANTHROPIC_MODEL")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| root.get("model").and_then(serde_json::Value::as_str).map(str::trim).filter(|value| !value.is_empty()));
    let read_model = |key: &str| {
        let value = env
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or(fallback)
            .or_else(|| root.get("language").and_then(serde_json::Value::as_str).map(|_| ""))?;
        let normalized = strip_claude_code_context_suffix(value);
        Some((normalized.to_string(), normalized.len() != value.len()))
    };
    let Some((opus, opus_had_1m)) = read_model("ANTHROPIC_DEFAULT_OPUS_MODEL") else {
        return Ok(None);
    };
    let Some((sonnet, sonnet_had_1m)) = read_model("ANTHROPIC_DEFAULT_SONNET_MODEL") else {
        return Ok(None);
    };
    let Some((haiku, haiku_had_1m)) = read_model("ANTHROPIC_DEFAULT_HAIKU_MODEL") else {
        return Ok(None);
    };
    let legacy_1m = opus_had_1m || sonnet_had_1m || haiku_had_1m;
    let read_window = |value: &serde_json::Value| value.as_u64().or_else(|| value.as_str().and_then(|text| text.trim().parse::<u64>().ok()));
    let max_context_tokens = env
        .get(CLAUDE_CODE_MAX_CONTEXT_TOKENS_ENV)
        .and_then(read_window)
        .or_else(|| root.get("autoCompactWindow").and_then(read_window))
        .unwrap_or_else(|| {
            if legacy_1m {
                CLAUDE_DESKTOP_EXTENDED_CONTEXT_WINDOW
            } else {
                default_claude_code_max_context_tokens()
            }
        });
    let auto_compact_pct = env
        .get(CLAUDE_AUTOCOMPACT_PCT_OVERRIDE_ENV)
        .and_then(serde_json::Value::as_str)
        .and_then(|value| value.trim().parse::<u8>().ok())
        .unwrap_or_else(default_claude_auto_compact_pct);
    let disable_auto_compact = root
        .get("autoCompactEnabled")
        .and_then(serde_json::Value::as_bool)
        .map(|enabled| !enabled)
        .unwrap_or_else(|| env
            .get(DISABLE_AUTO_COMPACT_ENV)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true")));
    Ok(Some(ClaudeDesktopModelMappings {
        desktop_models: None,
        opus,
        sonnet,
        haiku,
        opus_1m: opus_had_1m,
        sonnet_1m: sonnet_had_1m,
        haiku_1m: haiku_had_1m,
        fable: read_model("ANTHROPIC_DEFAULT_FABLE_MODEL").map(|entry| entry.0).unwrap_or_default(),
        fable_1m: read_model("ANTHROPIC_DEFAULT_FABLE_MODEL").is_some_and(|entry| entry.1),
        max_context_tokens,
        auto_compact_pct,
        disable_auto_compact,
        manage_default_model: env
            .get("EASYCLIPROXY_MANAGE_CLAUDE_CODE_DEFAULT_MODEL")
            .and_then(serde_json::Value::as_str)
            .map(|value| value != "0" && !value.eq_ignore_ascii_case("false"))
            .unwrap_or(true),
        manage_subagent_model: env
            .get("EASYCLIPROXY_MANAGE_CLAUDE_CODE_SUBAGENT_MODEL")
            .and_then(serde_json::Value::as_str)
            .map(|value| value != "0" && !value.eq_ignore_ascii_case("false"))
            .unwrap_or(true),
        startup_model: Some(env
            .get("ANTHROPIC_MODEL")
            .and_then(serde_json::Value::as_str)
            .or_else(|| root.get("model").and_then(serde_json::Value::as_str))
            .unwrap_or_default()
            .to_string()),
        subagent_model: Some(env
            .get("CLAUDE_CODE_SUBAGENT_MODEL")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()),
        response_language: root.get("language").and_then(serde_json::Value::as_str).map(str::to_string),
    }))
}

pub(crate) fn strip_claude_code_context_suffix(value: &str) -> &str {
    let mut value = value.trim();
    loop {
        let Some(suffix_start) = value.len().checked_sub(4) else {
            return value;
        };
        if !value[suffix_start..].eq_ignore_ascii_case("[1m]") {
            return value;
        }
        value = value[..suffix_start].trim_end();
    }
}

pub(crate) fn agent_model_source_name<'a>(
    models: &'a [AgentModelOption],
    model_name: &'a str,
) -> &'a str {
    let model_name = strip_claude_code_context_suffix(model_name);
    let Some(model) = models
        .iter()
        .find(|model| model.name.eq_ignore_ascii_case(model_name))
    else {
        return model_name;
    };
    if model.is_alias {
        model.alias.as_deref().unwrap_or(model.name.as_str())
    } else {
        model.name.as_str()
    }
}

pub(crate) fn agent_model_context_window(
    models: &[AgentModelOption],
    model_name: &str,
) -> Option<u64> {
    let model_name = strip_claude_code_context_suffix(model_name);
    let selected = models
        .iter()
        .find(|model| model.name.eq_ignore_ascii_case(model_name))?;
    if !selected.is_alias {
        return Some(
            selected
                .context_window
                .unwrap_or(DEFAULT_CLAUDE_CONTEXT_WINDOW),
        );
    }
    selected
        .alias
        .as_deref()
        .and_then(|source| {
            models
                .iter()
                .find(|model| model.name.eq_ignore_ascii_case(source))
        })
        .and_then(|model| model.context_window)
        .or(selected.context_window)
        .or(Some(DEFAULT_CLAUDE_CONTEXT_WINDOW))
}

pub(crate) fn claude_effective_context_window(
    models: &[AgentModelOption],
    model_name: &str,
    enable_1m: bool,
) -> Option<u64> {
    let context_window = agent_model_context_window(models, model_name);
    if enable_1m {
        return Some(
            context_window
                .unwrap_or(DEFAULT_CLAUDE_CONTEXT_WINDOW)
                .max(CLAUDE_DESKTOP_EXTENDED_CONTEXT_WINDOW),
        );
    }
    context_window
}

pub(crate) fn agent_model_display_name<'a>(
    models: &'a [AgentModelOption],
    model_name: &'a str,
) -> &'a str {
    let model_name = strip_claude_code_context_suffix(model_name);
    let Some(model) = models
        .iter()
        .find(|model| model.name.eq_ignore_ascii_case(model_name))
    else {
        return model_name;
    };
    if model.is_alias {
        model.name.as_str()
    } else {
        model.alias.as_deref().unwrap_or(model.name.as_str())
    }
}

pub(crate) fn claude_code_model_effort_level(
    models: &[AgentModelOption],
    model_name: &str,
) -> Result<Option<String>, String> {
    claude_catalog::claude_code_effort_level_for(agent_model_source_name(models, model_name))
}

pub(crate) fn claude_code_model_setting(model_name: &str, enable_1m_variant: bool) -> String {
    let model_name = strip_claude_code_context_suffix(model_name);
    if enable_1m_variant {
        format!("{model_name}[1m]")
    } else {
        model_name.to_string()
    }
}

pub(crate) fn claude_code_model_settings(
    mappings: &ClaudeDesktopModelMappings,
) -> ClaudeDesktopModelMappings {
    ClaudeDesktopModelMappings {
        desktop_models: None,
        opus: claude_code_model_setting(&mappings.opus, mappings.opus_1m),
        sonnet: claude_code_model_setting(&mappings.sonnet, mappings.sonnet_1m),
        haiku: claude_code_model_setting(&mappings.haiku, mappings.haiku_1m),
        opus_1m: mappings.opus_1m,
        sonnet_1m: mappings.sonnet_1m,
        haiku_1m: mappings.haiku_1m,
        fable: claude_code_model_setting(if mappings.fable.is_empty() { &mappings.sonnet } else { &mappings.fable }, if mappings.fable.is_empty() { mappings.sonnet_1m } else { mappings.fable_1m }),
        fable_1m: mappings.fable_1m,
        max_context_tokens: mappings.max_context_tokens,
        auto_compact_pct: mappings.auto_compact_pct,
        disable_auto_compact: mappings.disable_auto_compact,
        manage_default_model: mappings.manage_default_model,
        manage_subagent_model: mappings.manage_subagent_model,
        startup_model: mappings.startup_model.clone(),
        subagent_model: mappings.subagent_model.clone(),
        response_language: mappings.response_language.clone(),
    }
}


pub(crate) fn format_context_window(context_window: u64) -> String {
    if context_window.is_multiple_of(1_000_000) {
        format!("{}M", context_window / 1_000_000)
    } else if context_window.is_multiple_of(1_000) {
        format!("{}K", context_window / 1_000)
    } else {
        context_window.to_string()
    }
}

pub(crate) fn claude_code_model_presentation(
    models: &[AgentModelOption],
    model_name: &str,
    enable_1m: bool,
    context_window_override: Option<u64>,
    role: Option<&str>,
) -> (String, String) {
    let display_name = agent_model_display_name(models, model_name);
    let extended = enable_1m || model_name.trim().to_ascii_lowercase().ends_with("[1m]");
    let display_name = if extended {
        format!("{display_name}[1m]")
    } else {
        display_name.to_string()
    };
    let context_window = context_window_override.unwrap_or_else(|| {
        claude_effective_context_window(models, model_name, enable_1m)
            .unwrap_or(DEFAULT_CLAUDE_CONTEXT_WINDOW)
    });
    let context_label = format_context_window(context_window);
    let name = match role {
        Some(role) => format!("{role} · {display_name}"),
        None => display_name.to_string(),
    };
    let description = if extended {
        format!("1M enabled · Auto-compact window: {context_label}")
    } else {
        format!("Auto-compact window: {context_label}")
    };
    (name, description)
}

pub(crate) fn claude_code_model_presentation_environment(
    mappings: &ClaudeDesktopModelMappings,
    models: &[AgentModelOption],
) -> Result<Vec<(String, String)>, String> {
    let opus = claude_code_model_presentation(
        models,
        &mappings.opus,
        mappings.opus_1m,
        Some(mappings.max_context_tokens),
        Some("Opus"),
    );
    let sonnet = claude_code_model_presentation(
        models,
        &mappings.sonnet,
        mappings.sonnet_1m,
        Some(mappings.max_context_tokens),
        Some("Sonnet"),
    );
    let haiku = claude_code_model_presentation(
        models,
        &mappings.haiku,
        mappings.haiku_1m,
        Some(mappings.max_context_tokens),
        Some("Haiku"),
    );
    let fable = claude_code_model_presentation(
        models,
        if mappings.fable.is_empty() { &mappings.sonnet } else { &mappings.fable },
        if mappings.fable.is_empty() { mappings.sonnet_1m } else { mappings.fable_1m },
        Some(mappings.max_context_tokens),
        Some("Fable"),
    );
    let custom = claude_code_model_presentation(
        models,
        &mappings.sonnet,
        mappings.sonnet_1m,
        Some(mappings.max_context_tokens),
        None,
    );
    let custom_model = claude_code_model_setting(&mappings.sonnet, mappings.sonnet_1m);
    Ok([
        ("ANTHROPIC_DEFAULT_OPUS_MODEL_NAME", opus.0),
        ("ANTHROPIC_DEFAULT_OPUS_MODEL_DESCRIPTION", opus.1),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL_NAME", sonnet.0),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL_DESCRIPTION", sonnet.1),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME", haiku.0),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL_DESCRIPTION", haiku.1),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL_NAME", fable.0),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL_DESCRIPTION", fable.1),
        ("ANTHROPIC_CUSTOM_MODEL_OPTION", custom_model),
        ("ANTHROPIC_CUSTOM_MODEL_OPTION_NAME", custom.0),
        ("ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION", custom.1),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect())
}

pub(crate) fn claude_desktop_has_hybrid_pointer(meta: &serde_json::Value) -> bool {
    meta.get("hybridPointer")
        .and_then(|pointer| pointer.get("bootstrapUrl"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|url| !url.trim().is_empty())
}

pub(crate) fn claude_desktop_profile_uses_local_gateway(profile: &serde_json::Value) -> bool {
    profile.get("inferenceProvider").and_then(serde_json::Value::as_str) == Some("gateway")
        && profile.get("inferenceCredentialKind")
            .is_none_or(|kind| kind.as_str() == Some("static"))
        && profile.get("inferenceGatewayAuthScheme")
            .is_none_or(|scheme| scheme.as_str() == Some("bearer"))
        && !profile.get("selfHostedUrl").and_then(serde_json::Value::as_str)
            .is_some_and(|url| !url.trim().is_empty())
        && (!profile.get("bootstrapUrl").and_then(serde_json::Value::as_str)
            .is_some_and(|url| !url.trim().is_empty())
            || profile.get("bootstrapEnabled").and_then(serde_json::Value::as_bool) == Some(false))
        && profile.get("inferenceModels").and_then(serde_json::Value::as_array)
            .is_some_and(|models| !models.is_empty() && models.iter().all(|model| {
                model.as_str().or_else(|| model.get("name").and_then(serde_json::Value::as_str))
                    .is_some_and(|name| !name.trim().is_empty())
            }))
}

pub(crate) fn inspect_claude_desktop_agent_config(
    paths: &[PathBuf],
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if paths.len() != 4 || !paths.iter().any(|path| path.is_file()) {
        return Ok((false, None));
    }
    let normal = read_agent_json_or_empty(&paths[0], "Claude Desktop main configuration")?;
    let threep = read_agent_json_or_empty(&paths[1], "Claude Desktop 3P configuration")?;
    let profile = read_agent_json_or_empty(&paths[2], "Claude Desktop gateway configuration")?;
    let meta = read_agent_json_or_empty(&paths[3], "Claude Desktop configuration index")?;
    let expected_base = agent_effective_loopback_origin("claude-desktop", port);
    let configured = claude_desktop_profile_uses_local_gateway(&profile)
        && !claude_desktop_has_hybrid_pointer(&meta)
        && normal
        .get("deploymentMode")
        .and_then(serde_json::Value::as_str)
        == Some("3p")
        && threep
            .get("deploymentMode")
            .and_then(serde_json::Value::as_str)
            == Some("3p")
        && profile
            .get("inferenceGatewayBaseUrl")
            .and_then(serde_json::Value::as_str)
            == Some(expected_base.as_str())
        && profile
            .get("inferenceGatewayApiKey")
            .and_then(serde_json::Value::as_str)
            == Some(api_key)
        && meta.get("appliedId").and_then(serde_json::Value::as_str)
            == Some(CLAUDE_DESKTOP_PROFILE_ID);
    let model = profile
        .get("inferenceModels")
        .and_then(serde_json::Value::as_array)
        .and_then(|models| models.first())
        .and_then(|model| {
            model
                .as_str()
                .or_else(|| {
                    model
                        .get("labelOverride")
                        .and_then(serde_json::Value::as_str)
                })
                .or_else(|| model.get("name").and_then(serde_json::Value::as_str))
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok((configured, model))
}

pub(crate) fn read_agent_json_or_empty(
    path: &Path,
    label: &str,
) -> Result<serde_json::Value, String> {
    if !path.is_file() {
        return Ok(serde_json::json!({}));
    }
    let content =
        fs::read_to_string(path).map_err(|error| format!("Failed to read {label}: {error}"))?;
    if content.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    let value: serde_json::Value =
        serde_json::from_str(&content).map_err(|error| format!("Failed to parse {label}: {error}"))?;
    if !value.is_object() {
        return Err(format!("{label} root must be an object"));
    }
    Ok(value)
}

pub(crate) fn read_agent_json5_or_empty(
    path: &Path,
    label: &str,
) -> Result<serde_json::Value, String> {
    if !path.is_file() {
        return Ok(serde_json::json!({}));
    }
    let content =
        fs::read_to_string(path).map_err(|error| format!("Failed to read {label}: {error}"))?;
    if content.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    let value: serde_json::Value =
        super::transactions::parse_json_or_json5(&content)
            .map_err(|error| format!("Failed to parse {label}: {error}"))?;
    if !value.is_object() {
        return Err(format!("{label} root must be an object"));
    }
    Ok(value)
}

fn codex_managed_provider_id(root: &toml::Value) -> &'static str {
    if root.get("model_provider").and_then(toml::Value::as_str) == Some("openai")
        && root.get("model_providers").and_then(|p| p.get(MANAGED_AGENT_PROVIDER_ID))
            .is_some_and(|p| p.get("name").and_then(toml::Value::as_str).is_some_and(is_codex_managed_provider_name)
                && root.get("openai_base_url").and_then(toml::Value::as_str)
                    .is_some_and(|base| p.get("base_url").and_then(toml::Value::as_str) == Some(base))) {
        "openai"
    } else {
        MANAGED_AGENT_PROVIDER_ID
    }
}

pub(crate) fn inspect_codex_agent_config(
    path: &Path,
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>, bool), String> {
    if !path.is_file() {
        return Ok((false, None, false));
    }
    let root: toml::Value = toml::from_str(
        &fs::read_to_string(path).map_err(|error| format!("Failed to read Codex configuration: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse Codex configuration: {error}"))?;
    let expected_base = format!("{}/v1", managed_core_loopback_origin(port));
    let provider_id = codex_managed_provider_id(&root);
    let provider = root
        .get("model_providers")
        .and_then(toml::Value::as_table)
        .and_then(|providers| providers.get(MANAGED_AGENT_PROVIDER_ID))
        .and_then(toml::Value::as_table);
    let uses_api_key = provider
        .and_then(|provider| provider.get("experimental_bearer_token"))
        .and_then(toml::Value::as_str)
        == Some(api_key);
    let oauth_configuration = provider
        .and_then(|provider| provider.get("requires_openai_auth"))
        .and_then(toml::Value::as_bool)
        == Some(true);
    let auth_path = path.with_file_name("auth.json");
    let auth_configured = if oauth_configuration {
        codex_auth_file_has_oauth_tokens(&auth_path)
    } else {
        codex_auth_file_has_api_key(&auth_path, api_key)
    };
    let configured_without_auth = root.get("model_provider").and_then(toml::Value::as_str)
        == Some(provider_id)
        && root.get("model_catalog_json").and_then(toml::Value::as_str)
            == Some(CODEX_MODEL_CATALOG_FILE)
        && provider
            .and_then(|provider| provider.get("name"))
            .and_then(toml::Value::as_str)
            .is_some_and(is_codex_managed_provider_name)
        && provider
            .and_then(|provider| provider.get("base_url"))
            .and_then(toml::Value::as_str)
            == Some(expected_base.as_str())
        && uses_api_key
        && provider
            .and_then(|provider| provider.get("wire_api"))
            .and_then(toml::Value::as_str)
            == Some("responses");
    let file_auth = root.get("cli_auth_credentials_store").is_none_or(|value| value.as_str() == Some("file"));
    let login_method = root.get("forced_login_method").is_none_or(|value| {
        value.as_str() == Some(if oauth_configuration { "chatgpt" } else { "api" })
    });
    let configured = configured_without_auth && auth_configured && file_auth && login_method
        && provider.is_some_and(|provider| !provider.contains_key("env_key"))
        && root.get("profile").and_then(toml::Value::as_str).is_none_or(|profile| profile.trim().is_empty());
    let model = root
        .get("model")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok((configured, model, oauth_configuration))
}

pub(crate) fn validate_codex_catalog_file(config_path: &Path, model: &str) -> Result<(), String> {
    let catalog_path = config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(CODEX_MODEL_CATALOG_FILE);
    let catalog = fs::read_to_string(&catalog_path).map_err(|error| {
        format!(
            "Failed to read Codex model catalog {}: {error}",
            path_to_string(&catalog_path)
        )
    })?;
    validate_codex_catalog(&catalog, model)
}

pub(crate) fn inspect_opencode_agent_config(
    path: &Path,
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if !path.is_file() {
        return Ok((false, None));
    }
    let root = read_agent_json5_or_empty(path, "OpenCode configuration")?;
    let provider = root
        .get("provider")
        .and_then(|providers| providers.get(MANAGED_AGENT_PROVIDER_ID));
    let expected_base = format!("{}/v1", agent_effective_loopback_origin("opencode", port));
    let configured = provider
        .and_then(|provider| provider.get("options"))
        .and_then(|options| options.get("baseURL"))
        .and_then(serde_json::Value::as_str)
        == Some(expected_base.as_str())
        && provider
            .and_then(|provider| provider.get("options"))
            .and_then(|options| options.get("apiKey"))
            .and_then(serde_json::Value::as_str)
            == Some(api_key);
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let model = root
        .get("model")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.strip_prefix(&prefix).unwrap_or(value))
        .map(str::to_string);
    Ok((configured, model))
}

pub(crate) fn inspect_zcode_agent_config(
    path: &Path,
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if !path.is_file() {
        return Ok((false, None));
    }
    let root: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(path).map_err(|error| format!("Failed to read ZCode provider configuration: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse ZCode provider configuration: {error}"))?;
    if root.get("schemaVersion").and_then(serde_json::Value::as_u64) != Some(1) {
        return Ok((false, None));
    }
    let config = root.get("config");
    let provider = config
        .and_then(|config| config.get("providerConfigRules"))
        .and_then(|rules| rules.get("providerRules"))
        .and_then(serde_json::Value::as_array)
        .and_then(|rules| rules.iter().find(|rule| {
            rule.get("providerId").and_then(serde_json::Value::as_str)
                == Some(MANAGED_AGENT_PROVIDER_ID)
        }));
    let selected = config
        .and_then(|config| config.get("defaultModelSelection"));
    let model = selected
        .filter(|selection| {
            selection.get("providerId").and_then(serde_json::Value::as_str)
                == Some(MANAGED_AGENT_PROVIDER_ID)
        })
        .and_then(|selection| selection.get("modelId"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let expected_origin = agent_effective_loopback_origin("zcode", port);
    let expected_base = format!("{expected_origin}/v1");
    let provider_base = provider
        .and_then(|provider| provider.pointer("/config/api/baseUrl"))
        .and_then(serde_json::Value::as_str);
    let configured = model.as_deref().is_some_and(|model| {
        provider
            .and_then(|provider| provider.get("config"))
            .and_then(|config| config.get("personalModelIds"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|models| models.iter().any(|value| value.as_str() == Some(model)))
    }) && provider
        .and_then(|provider| provider.get("enabled"))
        .and_then(serde_json::Value::as_bool) == Some(true)
        && provider
            .and_then(|provider| provider.get("config"))
            .and_then(|config| config.get("group"))
            .and_then(serde_json::Value::as_str) == Some("standard-personal")
        && provider
            .and_then(|provider| provider.pointer("/config/access/type"))
            .and_then(serde_json::Value::as_str) == Some("api-key")
        && provider
            .and_then(|provider| provider.pointer("/config/access/apiKey"))
            .and_then(serde_json::Value::as_str) == Some(api_key)
        && provider
            .and_then(|provider| provider.pointer("/config/api/type"))
            .and_then(serde_json::Value::as_str) == Some("anthropic-messages")
        && provider_base.is_some_and(|base| {
            // Older CPA configurations used the origin. ZCode also normalizes
            // that form to /v1 before making Anthropic Messages requests.
            let base = base.trim_end_matches('/');
            base == expected_base || base == expected_origin
        });
    Ok((configured, model))
}


pub(crate) fn omp_provider_mapping(root: &serde_norway::Mapping) -> Option<&serde_norway::Mapping> {
    yaml_mapping_value(root, "providers")
        .and_then(serde_norway::Value::as_mapping)
        .and_then(|providers| yaml_mapping_value(providers, OMP_AGENT_PROVIDER_ID))
        .and_then(serde_norway::Value::as_mapping)
}

pub(crate) fn omp_selected_model(root: &serde_norway::Mapping) -> Option<String> {
    let selector = yaml_mapping_value(root, "modelRoles")
        .and_then(serde_norway::Value::as_mapping)
        .and_then(|roles| yaml_mapping_value(roles, "default"))
        .and_then(serde_norway::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let prefix = format!("{OMP_AGENT_PROVIDER_ID}/");
    selector.strip_prefix(&prefix).map(str::to_string)
}

pub(crate) fn inspect_omp_agent_config(
    paths: &[PathBuf],
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if paths.len() != 2 || !paths[0].is_file() || !paths[1].is_file() {
        return Ok((false, None));
    }
    let models = read_agent_yaml_mapping_or_empty(&paths[0], "Oh My Pi models.yml")?;
    let settings = read_agent_yaml_mapping_or_empty(&paths[1], "Oh My Pi config.yml")?;
    let provider = omp_provider_mapping(&models);
    let model = omp_selected_model(&settings);
    let expected = format!("{}/v1", agent_effective_loopback_origin("omp", port));
    let configured = provider
        .and_then(|provider| yaml_mapping_value(provider, "baseUrl"))
        .and_then(serde_norway::Value::as_str)
        == Some(expected.as_str())
        && provider
            .and_then(|provider| yaml_mapping_value(provider, "apiKey"))
            .and_then(serde_norway::Value::as_str)
            == Some(api_key)
        && provider
            .and_then(|provider| yaml_mapping_value(provider, "api"))
            .and_then(serde_norway::Value::as_str)
            .is_some_and(|api| api == OMP_AGENT_API || api == "openai-completions")
        && provider
            .and_then(|provider| yaml_mapping_value(provider, "discovery"))
            .and_then(serde_norway::Value::as_mapping)
            .and_then(|discovery| yaml_mapping_value(discovery, "type"))
            .and_then(serde_norway::Value::as_str)
            == Some("openai-models-list")
        && model.is_some();
    Ok((configured, model))
}

pub(crate) fn omp_has_managed_marker(paths: &[PathBuf]) -> Result<bool, String> {
    if paths.first().is_none_or(|path| !path.is_file()) {
        return Ok(false);
    }
    let models = read_agent_yaml_mapping_or_empty(&paths[0], "Oh My Pi models.yml")?;
    Ok(omp_provider_mapping(&models).is_some())
}

pub(crate) fn find_omp_candidates(home: &Path) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(bun_install) = agent_lookup_environment_path("BUN_INSTALL") {
        let bun_bin = expand_home_relative_path(home, &bun_install).join("bin");
        if !directories.contains(&bun_bin) {
            directories.push(bun_bin);
        }
    }
    let default_bun = home.join(".bun/bin");
    if !directories.contains(&default_bun) {
        directories.push(default_bun);
    }
    for dir in agent_executable_directories(home) {
        if !directories.contains(&dir) {
            directories.push(dir);
        }
    }
    deduplicate_executable_candidates(find_all_named_agent_executables_in_directories(
        &directories,
        &["omp"],
    ))
}

pub(crate) fn find_omp_executable(home: &Path) -> Option<PathBuf> {
    find_omp_candidates(home).into_iter().next()
}

pub(crate) fn inspect_kimi_code_agent_config(
    path: &Path,
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if !path.is_file() {
        return Ok((false, None));
    }
    let root: toml::Value = toml::from_str(
        &fs::read_to_string(path).map_err(|error| format!("Failed to read Kimi Code configuration: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse Kimi Code configuration: {error}"))?;
    let expected_base = format!("{}/v1", agent_effective_loopback_origin("kimi-code", port));
    let provider = root
        .get("providers")
        .and_then(toml::Value::as_table)
        .and_then(|providers| providers.get(MANAGED_AGENT_PROVIDER_ID))
        .and_then(toml::Value::as_table);
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let selected = root
        .get("default_model")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| value.starts_with(&prefix));
    let model_entry = selected.and_then(|alias| {
        root.get("models")
            .and_then(toml::Value::as_table)
            .and_then(|models| models.get(alias))
            .and_then(toml::Value::as_table)
    });
    let model = model_entry
        .and_then(|entry| entry.get("model"))
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let configured = selected.is_some()
        && model.is_some()
        && provider
            .and_then(|provider| provider.get("type"))
            .and_then(toml::Value::as_str)
            == Some("openai")
        && provider
            .and_then(|provider| provider.get("base_url"))
            .and_then(toml::Value::as_str)
            == Some(expected_base.as_str())
        && provider
            .and_then(|provider| provider.get("api_key"))
            .and_then(toml::Value::as_str)
            == Some(api_key)
        && model_entry
            .and_then(|entry| entry.get("provider"))
            .and_then(toml::Value::as_str)
            == Some(MANAGED_AGENT_PROVIDER_ID);
    Ok((configured, model))
}

pub(crate) fn inspect_grok_build_agent_config(
    path: &Path,
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if !path.is_file() {
        return Ok((false, None));
    }
    let root: toml::Value = toml::from_str(
        &fs::read_to_string(path).map_err(|error| format!("Failed to read Grok Build configuration: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse Grok Build configuration: {error}"))?;
    let expected_base = format!("{}/v1", agent_effective_loopback_origin("grok-build", port));
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let selected = root
        .get("models")
        .and_then(toml::Value::as_table)
        .and_then(|models| models.get("default"))
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| value.starts_with(&prefix));
    let model_entry = selected.and_then(|alias| {
        root.get("model")
            .and_then(toml::Value::as_table)
            .and_then(|models| models.get(alias))
            .and_then(toml::Value::as_table)
    });
    let model = model_entry
        .and_then(|entry| entry.get("model"))
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let configured = selected.is_some()
        && model.is_some()
        && model_entry
            .and_then(|entry| entry.get("base_url"))
            .and_then(toml::Value::as_str)
            == Some(expected_base.as_str())
        && model_entry
            .and_then(|entry| entry.get("api_key"))
            .and_then(toml::Value::as_str)
            == Some(api_key)
        && model_entry
            .and_then(|entry| entry.get("api_backend"))
            .and_then(toml::Value::as_str)
            == Some("chat_completions");
    Ok((configured, model))
}

pub(crate) fn inspect_openclaw_agent_config(
    path: &Path,
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if !path.is_file() {
        return Ok((false, None));
    }
    let content =
        fs::read_to_string(path).map_err(|error| format!("Failed to read OpenClaw configuration: {error}"))?;
    let root: serde_json::Value = json5::from_str(&content)
        .map_err(|error| format!("Failed to parse OpenClaw JSON5 configuration: {error}"))?;
    let provider = root
        .get("models")
        .and_then(|models| models.get("providers"))
        .and_then(|providers| providers.get(MANAGED_AGENT_PROVIDER_ID));
    let expected_base = format!("{}/v1", agent_effective_loopback_origin("openclaw", port));
    let configured = provider
        .and_then(|provider| provider.get("baseUrl"))
        .and_then(serde_json::Value::as_str)
        == Some(expected_base.as_str())
        && provider
            .and_then(|provider| provider.get("apiKey"))
            .and_then(serde_json::Value::as_str)
            == Some(api_key);
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let model = root
        .get("agents")
        .and_then(|agents| agents.get("defaults"))
        .and_then(|defaults| defaults.get("model"))
        .and_then(|model| model.get("primary"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.strip_prefix(&prefix).unwrap_or(value))
        .map(str::to_string);
    Ok((configured, model))
}

pub(crate) fn inspect_hermes_agent_config(
    path: &Path,
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if !path.is_file() {
        return Ok((false, None));
    }
    let root: serde_norway::Value = serde_norway::from_str(
        &fs::read_to_string(path).map_err(|error| format!("Failed to read Hermes configuration: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse Hermes YAML configuration: {error}"))?;
    let provider = hermes_managed_provider(&root);
    let expected_base = format!("{}/v1", agent_effective_loopback_origin("hermes", port));
    let configured = provider
        .and_then(|provider| provider.get("base_url").or_else(|| provider.get("baseUrl")))
        .and_then(serde_norway::Value::as_str)
        == Some(expected_base.as_str())
        && provider
            .and_then(|provider| provider.get("api_key").or_else(|| provider.get("apiKey")))
            .and_then(serde_norway::Value::as_str)
            == Some(api_key)
        && root
            .get("model")
            .and_then(|model| model.get("provider"))
            .and_then(serde_norway::Value::as_str)
            == Some(MANAGED_AGENT_PROVIDER_ID);
    let model = root
        .get("model")
        .and_then(|model| model.get("default"))
        .and_then(serde_norway::Value::as_str)
        .or_else(|| provider.and_then(|provider| provider.get("model")?.as_str()))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok((configured, model))
}

pub(crate) fn inspect_deepseek_harness_config(
    paths: &[PathBuf],
    port: u16,
    api_key: &str,
) -> Result<(bool, Option<String>), String> {
    if paths.len() != 2 {
        return Err("Invalid number of DeepSeek Harness configuration paths".to_string());
    }
    let credentials = read_agent_yaml_mapping_or_empty(&paths[1], "DeepSeek Harness credentials")?;
    let settings_val = read_deepseek_harness_settings_or_empty(&paths[0])?;
    let (provider, selection) = extract_deepseek_harness_settings(&settings_val);
    let selected_provider = selection
        .and_then(|selection| yaml_mapping_value(selection, "provider"))
        .and_then(serde_norway::Value::as_str);
    let model = (selected_provider == Some(DEEPSEEK_HARNESS_PROVIDER_ID))
        .then(|| {
            selection
                .and_then(|selection| yaml_mapping_value(selection, "model"))
                .and_then(serde_norway::Value::as_str)
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .map(str::to_string)
        })
        .flatten();
    let expected_base = if provider
        .and_then(|p| yaml_mapping_value(p, "api"))
        .and_then(serde_norway::Value::as_str)
        == Some("anthropic-messages")
    {
        agent_effective_loopback_origin("deepseek-harness", port)
    } else {
        format!("{}/v1", agent_effective_loopback_origin("deepseek-harness", port))
    };
    let credentials_layout_supported = deepseek_harness_credentials_layout_supported(&credentials);
    let credential = yaml_mapping_value(&credentials, "refs")
        .and_then(serde_norway::Value::as_mapping)
        .and_then(|refs| yaml_mapping_value(refs, DEEPSEEK_HARNESS_CREDENTIAL))
        .and_then(serde_norway::Value::as_str);
    let model_is_published = model.as_deref().is_some_and(|selected| {
        provider
            .and_then(|provider| yaml_mapping_value(provider, "models"))
            .and_then(serde_norway::Value::as_sequence)
            .is_some_and(|models| {
                models.iter().any(|model| {
                    model
                        .as_mapping()
                        .and_then(|model| yaml_mapping_value(model, "id"))
                        .and_then(serde_norway::Value::as_str)
                        .is_some_and(|id| id.eq_ignore_ascii_case(selected))
                })
            })
    });
    let configured = provider
        .and_then(|provider| yaml_mapping_value(provider, "apiKeyEnv"))
        .and_then(serde_norway::Value::as_str)
        == Some(DEEPSEEK_HARNESS_CREDENTIAL)
        && provider
            .and_then(|provider| yaml_mapping_value(provider, "api"))
            .and_then(serde_norway::Value::as_str)
            .is_some_and(|api| {
                matches!(
                    api,
                    "openai-completions" | "openai-responses" | "anthropic-messages"
                )
            })
        && provider
            .and_then(|provider| yaml_mapping_value(provider, "baseURL"))
            .and_then(serde_norway::Value::as_str)
            == Some(expected_base.as_str())
        && selected_provider == Some(DEEPSEEK_HARNESS_PROVIDER_ID)
        && model_is_published
        && credentials_layout_supported
        && credential == Some(api_key);
    Ok((configured, model))
}

fn deepseek_harness_credentials_layout_supported(credentials: &serde_norway::Mapping) -> bool {
    let Some(version) = yaml_mapping_value(credentials, "version") else {
        return false;
    };
    let version_supported = version.as_u64() == Some(DEEPSEEK_HARNESS_CREDENTIALS_VERSION)
        || version.as_i64() == Some(DEEPSEEK_HARNESS_CREDENTIALS_VERSION as i64);
    version_supported
        && credentials
            .keys()
            .all(|key| matches!(key.as_str(), Some("version" | "refs" | "records")))
        && ["refs", "records"].into_iter().all(|section| {
            yaml_mapping_value(credentials, section).is_none_or(serde_norway::Value::is_mapping)
        })
}

pub(crate) fn read_deepseek_harness_settings_or_empty(
    path: &Path,
) -> Result<serde_norway::Value, String> {
    if !path.is_file() {
        return Ok(serde_norway::Value::Null);
    }
    let content = fs::read_to_string(path)
        .map_err(|error| format!("Failed to read DeepSeek Harness settings {}: {error}", path_to_string(path)))?;
    let content = content.trim();
    if content.is_empty() {
        return Ok(serde_norway::Value::Null);
    }
    serde_norway::from_str::<serde_norway::Value>(content)
        .map_err(|error| format!("Invalid DeepSeek Harness settings YAML format: {error}"))
}

pub(crate) fn extract_deepseek_harness_settings<'a>(
    settings: &'a serde_norway::Value,
) -> (Option<&'a serde_norway::Mapping>, Option<&'a serde_norway::Mapping>) {
    if let Some(seq) = settings.as_sequence() {
        let provider = seq.iter()
            .find(|item| item.get("id").and_then(serde_norway::Value::as_str) == Some("llm-pi-ai"))
            .and_then(|item| item.get("config"))
            .and_then(serde_norway::Value::as_mapping)
            .and_then(|config| yaml_mapping_value(config, "providers"))
            .and_then(serde_norway::Value::as_mapping)
            .and_then(|providers| yaml_mapping_value(providers, DEEPSEEK_HARNESS_PROVIDER_ID))
            .and_then(serde_norway::Value::as_mapping);
        let selection = seq.iter()
            .find(|item| item.get("id").and_then(serde_norway::Value::as_str) == Some("agent-default-model"))
            .and_then(|item| item.get("config"))
            .and_then(serde_norway::Value::as_mapping);
        (provider, selection)
    } else if let Some(map) = settings.as_mapping() {
        let provider = yaml_mapping_value(map, "llm-pi-ai")
            .and_then(serde_norway::Value::as_mapping)
            .and_then(|section| yaml_mapping_value(section, "providers"))
            .and_then(serde_norway::Value::as_mapping)
            .and_then(|providers| yaml_mapping_value(providers, DEEPSEEK_HARNESS_PROVIDER_ID))
            .and_then(serde_norway::Value::as_mapping);
        let selection = yaml_mapping_value(map, "agent-default-model")
            .and_then(serde_norway::Value::as_mapping);
        (provider, selection)
    } else {
        (None, None)
    }
}

pub(crate) fn deepseek_harness_has_managed_marker(paths: &[PathBuf]) -> Result<bool, String> {
    if paths.len() != 2 {
        return Err("Invalid number of DeepSeek Harness configuration paths".to_string());
    }
    let credentials = read_agent_yaml_mapping_or_empty(&paths[1], "DeepSeek Harness credentials")?;
    let settings_val = read_deepseek_harness_settings_or_empty(&paths[0])?;
    let (provider, selection) = extract_deepseek_harness_settings(&settings_val);
    let provider_exists = provider.is_some();
    let default_selected = selection
        .and_then(|selection| yaml_mapping_value(selection, "provider"))
        .and_then(serde_norway::Value::as_str)
        == Some(DEEPSEEK_HARNESS_PROVIDER_ID);
    let credential_exists = yaml_mapping_value(&credentials, "refs")
        .and_then(serde_norway::Value::as_mapping)
        .is_some_and(|refs| yaml_mapping_value(refs, DEEPSEEK_HARNESS_CREDENTIAL).is_some())
        || yaml_mapping_value(&credentials, DEEPSEEK_HARNESS_CREDENTIAL).is_some();
    Ok(provider_exists || default_selected || credential_exists)
}
