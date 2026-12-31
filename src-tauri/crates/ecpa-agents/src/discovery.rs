use super::*;
use serde_json::{json, Value};

pub(crate) const AGENT_VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(all(not(target_os = "windows"), not(test)))]
const LOGIN_SHELL_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(all(not(target_os = "windows"), not(test)))]
const LOGIN_SHELL_MISS_CACHE_TTL: Duration = Duration::from_secs(60);
const AGENT_VERSION_PROBE_INITIAL_POLL_MS: u64 = 1;
const AGENT_VERSION_PROBE_MAX_POLL_MS: u64 = 15;
const MAX_CLI_PROBE_CANDIDATES: usize = 6;

// ── Compact JSON & directory helpers ───────────────────────────────────────

fn jstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> { v.get(k)?.as_str() }
fn jpstr<'a>(v: &'a Value, ptr: &str) -> Option<&'a str> { v.pointer(ptr)?.as_str() }
fn non_empty_trimmed(v: Option<&Value>) -> Option<&str> { v?.as_str().map(str::trim).filter(|s| !s.is_empty()) }

fn push_unique_path(dirs: &mut Vec<PathBuf>, p: PathBuf) {
    if !p.as_os_str().is_empty() && !dirs.contains(&p) { dirs.push(p); }
}

fn extend_unique_paths(dirs: &mut Vec<PathBuf>, iter: impl IntoIterator<Item = PathBuf>) {
    for p in iter { push_unique_path(dirs, p); }
}

#[cfg(not(test))]
fn trim_os_path(value: std::ffi::OsString) -> Option<PathBuf> {
    match value.into_string() {
        Ok(s) => { let t = s.trim(); (!t.is_empty()).then(|| PathBuf::from(t)) }
        Err(raw) => (!raw.is_empty()).then(|| PathBuf::from(raw)),
    }
}

pub(crate) fn expand_home_relative_path(home: &Path, path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed == "~" { return home.to_path_buf(); }
    if let Some(suffix) = trimmed.strip_prefix("~/").or_else(|| trimmed.strip_prefix("~\\")) {
        return home.join(suffix);
    }
    if trimmed.len() != raw.len() { PathBuf::from(trimmed) } else { path.to_path_buf() }
}

#[cfg(not(test))]
pub(crate) fn agent_configuration_environment(name: &str) -> Option<PathBuf> {
    agent_lookup_environment_os(name).and_then(trim_os_path)
}
#[cfg(test)]
pub(crate) fn agent_configuration_environment(_: &str) -> Option<PathBuf> { None }

fn env_home_dir(client_id: &str, env_var: &str, home: &Path, default_rel: &str) -> PathBuf {
    if let Some(dir) = agent_config_directory(client_id) { return dir; }
    agent_configuration_environment(env_var)
        .map(|p| expand_home_relative_path(home, &p))
        .unwrap_or_else(|| home.join(default_rel))
}

fn select_existing_config_file(dir: &Path, primary: &str, alternate: &str) -> PathBuf {
    let candidates = [dir.join(primary), dir.join(alternate)];
    candidates.iter()
        .find(|p| agent_state_path(std::slice::from_ref(*p)).is_ok_and(|s| s.exists()))
        .or_else(|| candidates.iter().find(|p| p.is_file()))
        .cloned()
        .unwrap_or_else(|| dir.join(primary))
}

pub(crate) fn claude_code_config_directory_from_environment(home: &Path, claude_config_dir: Option<&Path>) -> PathBuf {
    claude_config_dir.filter(|p| !p.to_string_lossy().trim().is_empty())
        .map(|p| expand_home_relative_path(home, p))
        .unwrap_or_else(|| home.join(".claude"))
}

pub fn agent_config_paths(client: AgentClient, home: &Path) -> Vec<PathBuf> {
    match client {
        AgentClient::ClaudeCode => {
            let dir = agent_config_directory("claude-code").unwrap_or_else(|| {
                let env_dir = agent_configuration_environment("CLAUDE_CONFIG_DIR");
                claude_code_config_directory_from_environment(home, env_dir.as_deref())
            });
            let (settings, legacy) = (dir.join("settings.json"), dir.join("claude.json"));
            let s_state = agent_state_path(std::slice::from_ref(&settings)).is_ok_and(|p| p.exists());
            let l_state = agent_state_path(std::slice::from_ref(&legacy)).is_ok_and(|p| p.exists());
            vec![if s_state { settings } else if l_state || (!settings.exists() && legacy.exists()) { legacy } else { settings }]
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
            let dir = omp_agent_directory(home);
            vec![
                select_existing_config_file(&dir, OMP_MODELS_FILE, "models.yaml"),
                select_existing_config_file(&dir, OMP_SETTINGS_FILE, "config.yaml"),
            ]
        }
    }
}

pub(crate) fn opencode_config_path(home: &Path) -> PathBuf {
    if let Some(dir) = agent_config_directory("opencode") {
        return select_existing_config_file(&dir, "opencode.json", "opencode.jsonc");
    }
    let custom_config = agent_configuration_environment("OPENCODE_CONFIG");
    let custom_dir = agent_configuration_environment("OPENCODE_CONFIG_DIR");
    let xdg = {
        #[cfg(target_os = "linux")]
        { (!Path::new("/.flatpak-info").is_file()).then(|| agent_configuration_environment("XDG_CONFIG_HOME")).flatten() }
        #[cfg(not(target_os = "linux"))]
        { agent_configuration_environment("XDG_CONFIG_HOME") }
    };
    opencode_config_path_from_environment_with_dir(home, custom_config.as_deref(), custom_dir.as_deref(), xdg.as_deref())
}

#[cfg(test)]
pub(crate) fn opencode_config_path_from_environment(home: &Path, custom_config: Option<&Path>, xdg: Option<&Path>) -> PathBuf {
    opencode_config_path_from_environment_with_dir(home, custom_config, None, xdg)
}

pub(crate) fn opencode_config_path_from_environment_with_dir(
    home: &Path, custom_config: Option<&Path>, custom_dir: Option<&Path>, xdg: Option<&Path>,
) -> PathBuf {
    if let Some(p) = custom_config.filter(|p| !p.to_string_lossy().trim().is_empty()) {
        return expand_home_relative_path(home, p);
    }
    if let Some(d) = custom_dir.filter(|p| !p.to_string_lossy().trim().is_empty()) {
        return select_existing_config_file(&expand_home_relative_path(home, d), "opencode.json", "opencode.jsonc");
    }
    let dir = xdg.map(|p| expand_home_relative_path(home, p)).filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config")).join("opencode");
    select_existing_config_file(&dir, "opencode.json", "opencode.jsonc")
}

pub fn openclaw_agent_config_path(home: &Path) -> PathBuf {
    if let Some(dir) = agent_config_directory("openclaw") { return dir.join("openclaw.json"); }
    let (cfg, state, oc_home): (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) = {
        #[cfg(test)] { (None, None, None) }
        #[cfg(not(test))] {
            (agent_configuration_environment("OPENCLAW_CONFIG_PATH"),
             agent_configuration_environment("OPENCLAW_STATE_DIR"),
             agent_configuration_environment("OPENCLAW_HOME"))
        }
    };
    openclaw_agent_config_path_from_environment(home, cfg.as_deref(), state.as_deref(), oc_home.as_deref())
}

pub(crate) fn openclaw_agent_config_path_from_environment(
    home: &Path, custom_config: Option<&Path>, state_dir: Option<&Path>, openclaw_home: Option<&Path>,
) -> PathBuf {
    if let Some(p) = custom_config.filter(|p| !p.to_string_lossy().trim().is_empty()) {
        return expand_home_relative_path(home, p);
    }
    if let Some(p) = state_dir.filter(|p| !p.to_string_lossy().trim().is_empty()) {
        return expand_home_relative_path(home, p).join("openclaw.json");
    }
    openclaw_home.filter(|p| !p.to_string_lossy().trim().is_empty())
        .map(|p| expand_home_relative_path(home, p))
        .unwrap_or_else(|| home.to_path_buf())
        .join(".openclaw/openclaw.json")
}

pub(crate) fn kimi_code_home(home: &Path) -> PathBuf {
    if let Some(dir) = agent_config_directory("kimi-code") { return dir; }
    if let Some(custom) = agent_configuration_environment("KIMI_CODE_HOME") {
        return expand_home_relative_path(home, &custom);
    }
    let modern = home.join(".kimi-code");
    if modern.is_dir() { return modern; }
    let legacy = agent_configuration_environment("KIMI_SHARE_DIR")
        .map(|p| expand_home_relative_path(home, &p))
        .unwrap_or_else(|| home.join(".kimi"));
    if legacy.join(KIMI_CODE_CONFIG_FILE).is_file() { legacy } else { modern }
}

pub(crate) fn grok_build_home(home: &Path) -> PathBuf { env_home_dir("grok-build", "GROK_HOME", home, ".grok") }
pub fn deepseek_harness_home(home: &Path) -> PathBuf { env_home_dir("deepseek-harness", "DSH_HOME", home, ".dsh") }
pub fn pi_agent_directory(home: &Path) -> PathBuf { env_home_dir("pi", "PI_CODING_AGENT_DIR", home, ".pi/agent") }
pub fn codex_configuration_directory(home: &Path) -> PathBuf { env_home_dir("codex", "CODEX_HOME", home, ".codex") }

pub(crate) fn omp_agent_directory(home: &Path) -> PathBuf {
    if let Some(dir) = agent_config_directory("omp") { return dir; }
    let cfg = agent_configuration_environment("PI_CONFIG_DIR").map(|p| p.to_string_lossy().into_owned());
    let prof = agent_configuration_environment("OMP_PROFILE")
        .or_else(|| agent_configuration_environment("PI_PROFILE"))
        .map(|p| p.to_string_lossy().into_owned());
    let inherited = agent_configuration_environment("PI_PROFILE").map(|p| p.to_string_lossy().into_owned());
    let agent_dir = agent_configuration_environment("PI_CODING_AGENT_DIR");
    omp_agent_directory_from_environment(home, cfg.as_deref(), prof.as_deref(), inherited.as_deref(), agent_dir.as_deref())
}

fn normalize_omp_profile_name(raw: Option<&str>) -> Option<String> {
    let name = raw.unwrap_or_default().trim();
    if name.is_empty() || name == "default" || name.len() > 64 { return None; }
    let reserved = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let is_dev = matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (reserved.len() == 4 && (reserved.starts_with("COM") || reserved.starts_with("LPT")) && reserved.as_bytes()[3].is_ascii_digit());
    let valid_start = name.as_bytes()[0].is_ascii_lowercase() || name.as_bytes()[0].is_ascii_digit();
    let valid_chars = name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c));
    (valid_start && valid_chars && !name.ends_with('.') && !is_dev).then(|| name.to_string())
}

pub(crate) fn omp_agent_directory_from_environment(
    home: &Path, config_dir: Option<&str>, profile: Option<&str>, inherited_profile: Option<&str>, agent_dir: Option<&Path>,
) -> PathBuf {
    let cfg = config_dir.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(".omp");
    let root = home.join(cfg.trim_start_matches(['/', '\\']));
    if let Some(p) = normalize_omp_profile_name(profile) { return root.join("profiles").join(p).join("agent"); }
    let inherited = normalize_omp_profile_name(inherited_profile);
    let agent_dir = agent_dir.filter(|a| inherited.as_deref().is_none_or(|n| *a != root.join("profiles").join(n).join("agent")));
    if let Some(a) = agent_dir.filter(|p| !p.as_os_str().is_empty()) {
        return if a.is_absolute() { a.to_path_buf() } else { home.join(a) };
    }
    root.join("agent")
}

pub(crate) fn deepseek_harness_config_paths(home: &Path) -> Vec<PathBuf> {
    let dir = deepseek_harness_home(home);
    let mut candidates = Vec::new();
    if let Ok(entries) = fs::read_dir(dir.join("profiles")) {
        for entry in entries.flatten() {
            let prof = entry.path();
            if !prof.is_dir() { continue; }
            for name in ["cordis.patch.yml", "cordis.patch.yaml"] {
                let p = prof.join(name);
                if p.is_file() { candidates.push(p); break; }
            }
        }
    }
    candidates.sort();
    let managed: Vec<_> = candidates.iter().filter(|p| fs::read_to_string(p).is_ok_and(|c| c.contains("cpa-gui"))).collect();
    let patch = (managed.len() == 1).then(|| managed[0].clone())
        .or_else(|| ["desktop", "web"].into_iter().find_map(|pref| {
            candidates.iter().find(|p| p.parent().and_then(Path::file_name).and_then(|n| n.to_str()) == Some(pref)).cloned()
        }))
        .or_else(|| (candidates.len() == 1).then(|| candidates[0].clone()));
    vec![patch.unwrap_or_else(|| dir.join(DEEPSEEK_HARNESS_SETTINGS_FILE)), dir.join(DEEPSEEK_HARNESS_CREDENTIALS_FILE)]
}

pub(crate) fn read_deepseek_harness_profile_version(home: &Path) -> Option<String> {
    let dir = deepseek_harness_home(home);
    ["profiles/node_modules/@deepseek-ai/dsh/package.json", "node_modules/@deepseek-ai/dsh/package.json"]
        .into_iter().find_map(|rel| read_package_json_version(&dir.join(rel)))
}

pub(crate) fn read_package_json_version(path: &Path) -> Option<String> {
    let pkg: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    non_empty_trimmed(pkg.get("version")).map(str::to_string)
}

// ── Pi Provider ────────────────────────────────────────────────────────────

pub(crate) fn pi_provider_config_path(home: &Path) -> PathBuf { pi_agent_directory(home).join(PI_AGENT_CONFIG_FILE) }
pub(crate) fn pi_provider_settings_path(home: &Path) -> PathBuf { pi_agent_directory(home).join(PI_AGENT_SETTINGS_FILE) }
pub(crate) fn pi_provider_models_cache_path(home: &Path) -> PathBuf { pi_agent_directory(home).join(PI_AGENT_MODELS_CACHE_FILE) }
pub(crate) fn pi_provider_auth_path(home: &Path) -> PathBuf { pi_agent_directory(home).join("auth.json") }
pub(crate) fn pi_provider_package_json_path(home: &Path) -> PathBuf {
    pi_agent_directory(home).join("npm/node_modules/@router-for-me/pi-cliproxyapi-provider/package.json")
}

fn pi_provider_id_from_config(obj: Option<&serde_json::Map<String, Value>>) -> String {
    obj.and_then(|m| non_empty_trimmed(m.get("providerId")))
        .unwrap_or(PI_CLIPROXYAPI_PROVIDER_ID)
        .to_string()
}

fn pi_auth_entry_conflicts(home: &Path, provider_id: &str, expected_base_url: &str, expected_api_key: &str) -> bool {
    let path = pi_provider_auth_path(home);
    let Ok(content) = fs::read_to_string(&path) else { return false; };
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(content.strip_prefix('\u{feff}').unwrap_or(&content)) else {
        return false;
    };
    let Some(entry) = root.get(provider_id) else { return false; };
    let entry_type = jstr(entry, "type").unwrap_or_default();
    if entry_type == "oauth" {
        let Some(access) = non_empty_trimmed(entry.get("access")) else { return false; };
        if access != expected_api_key { return true; }
        if let Some(refresh) = non_empty_trimmed(entry.get("refresh")) {
            if let Ok(Value::Object(meta)) = serde_json::from_str::<Value>(refresh) {
                if let Some(auth_base) = non_empty_trimmed(meta.get("baseUrl")) {
                    if auth_base.trim_end_matches('/') != expected_base_url.trim_end_matches('/') {
                        return true;
                    }
                }
            }
        }
        return false;
    }
    if entry_type == "api_key" {
        return non_empty_trimmed(entry.get("key")).is_some_and(|k| k != expected_api_key);
    }
    false
}

pub(crate) fn clear_pi_provider_auth_credential(home: &Path, provider_id: &str) -> Result<bool, String> {
    let path = pi_provider_auth_path(home);
    if !path.is_file() { return Ok(false); }
    validate_config_path(&path)?;
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read Pi auth.json {}: {e}", path_to_string(&path)))?;
    let trimmed = content.strip_prefix('\u{feff}').unwrap_or(&content);
    let mut root = match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Object(map)) => map,
        _ => return Ok(false),
    };
    let mut removed = root.remove(provider_id).is_some();
    if provider_id != PI_CLIPROXYAPI_PROVIDER_ID {
        removed |= root.remove(PI_CLIPROXYAPI_PROVIDER_ID).is_some();
    }
    if !removed { return Ok(false); }
    let rendered = render_agent_json(root, "Pi auth.json")?;
    write_codex_private_file(&path, rendered.as_bytes())?;
    Ok(true)
}

pub(crate) fn read_pi_provider_version(home: &Path) -> Result<Option<String>, String> {
    let path = pi_provider_package_json_path(home);
    if !path.is_file() { return Ok(None); }
    let content = fs::read_to_string(&path).map_err(|e| format!("Failed to read Pi provider package.json {}: {e}", path_to_string(&path)))?;
    let pkg: Value = serde_json::from_str(&content).map_err(|e| format!("Failed to parse Pi provider package.json {}: {e}", path_to_string(&path)))?;
    Ok(non_empty_trimmed(pkg.get("version")).map(str::to_string))
}

pub(crate) fn parse_pi_provider_latest_version(payload: &Value) -> Result<String, String> {
    non_empty_trimmed(payload.get("version")).map(str::to_string)
        .ok_or_else(|| "Invalid Pi provider version returned by npm registry".into())
}

pub(crate) async fn fetch_pi_provider_latest_version(proxy_url: &str) -> Result<String, String> {
    let client = ecpa_core::shared_http_client(proxy_url, false, true)
        .map_err(|e| format!("Failed to create Pi provider update check client: {e}"))?;
    let resp = client.get(PI_CLIPROXYAPI_NPM_LATEST_URL).timeout(Duration::from_secs(12))
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, app_user_agent())
        .send().await.map_err(|e| format!("Failed to query latest Pi provider version: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Failed to query latest Pi provider version: HTTP {}", resp.status().as_u16()));
    }
    let payload: Value = resp.json().await.map_err(|e| format!("Failed to parse latest Pi provider version: {e}"))?;
    parse_pi_provider_latest_version(&payload)
}

pub(crate) fn pi_provider_update_available(installed: &str, latest: &str) -> Result<bool, String> {
    let parse = |v: &str| semver::Version::parse(v.trim().trim_start_matches('v'))
        .map_err(|e| format!("Failed to parse Pi provider version {v}: {e}"));
    Ok(parse(latest)? > parse(installed)?)
}

pub(crate) fn pi_package_source_matches(value: &str) -> bool {
    let v = value.trim();
    v == PI_CLIPROXYAPI_PACKAGE || v.starts_with(&format!("{PI_CLIPROXYAPI_PACKAGE}@"))
}

pub(crate) fn read_pi_settings(home: &Path) -> Result<Option<Value>, String> {
    let path = pi_provider_settings_path(home);
    if !path.is_file() { return Ok(None); }
    let content = fs::read_to_string(&path).map_err(|e| format!("Failed to read Pi settings.json {}: {e}", path_to_string(&path)))?;
    serde_json::from_str::<Value>(&content).map(Some)
        .map_err(|e| format!("Failed to parse Pi settings.json {}: {e}", path_to_string(&path)))
}

fn pi_pkg_entry_matches(pkg: &Value) -> bool {
    pkg.as_str().is_some_and(pi_package_source_matches) || jstr(pkg, "source").is_some_and(pi_package_source_matches)
}

pub(crate) fn pi_settings_contains_provider(settings: &Value) -> bool {
    settings.get("packages").and_then(Value::as_array).is_some_and(|ps| ps.iter().any(pi_pkg_entry_matches))
}

pub(crate) fn pi_provider_package_installed(home: &Path) -> Result<bool, String> {
    Ok(read_pi_settings(home)?.as_ref().is_some_and(pi_settings_contains_provider))
}

pub(crate) fn build_pi_provider_config(existing: Option<&str>, base_url: &str, api_key: &str) -> Result<String, String> {
    let mut root = parse_agent_json_object(existing, "Pi CLIProxyAPI configuration")?;
    root.insert("baseUrl".into(), json!(base_url));
    root.insert("apiKey".into(), json!(api_key));
    render_agent_json(root, "Pi CLIProxyAPI configuration")
}

pub(crate) fn build_pi_provider_settings(existing: &str, default_model: &str) -> Result<String, String> {
    let default_model = default_model.trim();
    if default_model.is_empty() { return Err("Pi default model cannot be empty".into()); }
    let mut root = parse_agent_json_object(Some(existing), "Pi settings.json")?;
    let packages = root.entry("packages").or_insert_with(|| json!([])).as_array_mut()
        .ok_or("Pi settings.json packages must be an array")?;
    if !packages.iter().any(pi_pkg_entry_matches) { packages.push(json!(PI_CLIPROXYAPI_PACKAGE)); }
    root.insert("defaultProvider".into(), json!(PI_CLIPROXYAPI_PROVIDER_ID));
    root.insert("defaultModel".into(), json!(default_model));
    render_agent_json(root, "Pi settings.json")
}

pub fn inspect_pi_provider_status_with_executable(
    home: &Path, port: u16, api_key: &str, executable_override: Option<&Path>,
) -> AgentConfigStatus {
    inspect_pi_provider_status_for_keys(home, port, api_key, &[api_key], executable_override)
}

pub fn inspect_pi_provider_status_for_keys(
    home: &Path, port: u16, api_key: &str, candidate_keys: &[&str], executable_override: Option<&Path>,
) -> AgentConfigStatus {
    let (config_path, settings_path) = (pi_provider_config_path(home), pi_provider_settings_path(home));
    let (executable, cli_version) = if let Some(path) = executable_override.filter(|p| p.is_file()) {
        (Some(path.to_path_buf()), read_agent_version(path, home))
    } else {
        resolve_cli_executable_and_version(find_pi_executable_candidates(home), home)
    };
    let mut errors = Vec::new();
    let (plugin_installed, default_provider_matches, current_model) = match read_pi_settings(home) {
        Ok(Some(s)) => (
            pi_settings_contains_provider(&s),
            jstr(&s, "defaultProvider").is_some_and(|v| v.trim() == PI_CLIPROXYAPI_PROVIDER_ID),
            non_empty_trimmed(s.get("defaultModel")).map(str::to_string),
        ),
        Ok(None) => (false, false, None),
        Err(e) => { errors.push(e); (false, false, None) }
    };
    let mut matched_key: Option<&str> = None;
    let mut provider_id = PI_CLIPROXYAPI_PROVIDER_ID.to_string();
    let expected_origin = agent_effective_loopback_origin(PI_AGENT_ID, port);
    let config_file_exists = config_path.is_file();
    if config_file_exists {
        let check = fs::read_to_string(&config_path)
            .map_err(|e| format!("Failed to read Pi CLIProxyAPI configuration: {e}"))
            .and_then(|c| parse_agent_json_object(Some(&c), "Pi CLIProxyAPI configuration"))
            .map(|obj| {
                provider_id = pi_provider_id_from_config(Some(&obj));
                if obj.get("baseUrl").and_then(Value::as_str).is_some_and(|v| v.trim().trim_end_matches('/') == expected_origin.trim_end_matches('/')) {
                    let configured_key = obj.get("apiKey").and_then(Value::as_str);
                    if configured_key == Some(api_key) { matched_key = Some(api_key); }
                    else if let Some(&k) = candidate_keys.iter().find(|&&c| configured_key == Some(c)) { matched_key = Some(k); }
                }
            });
        if let Err(e) = check { errors.push(e); }
    }
    let auth_conflicts = matched_key.is_some_and(|k| pi_auth_entry_conflicts(home, &provider_id, &expected_origin, k));
    let config_exists = config_file_exists || settings_path.is_file();
    let config_valid = errors.is_empty();
    let configured = plugin_installed && matched_key.is_some() && !auth_conflicts && default_provider_matches && current_model.is_some() && config_valid;
    let mut warnings = Vec::new();
    if executable.is_some() && !plugin_installed && config_valid {
        warnings.push("Pi CLIProxyAPI provider plugin is not installed".into());
    } else if plugin_installed && (matched_key.is_none() || auth_conflicts || !default_provider_matches || current_model.is_none()) && config_valid && config_exists {
        warnings.push("Pi plugin configuration is incomplete. Use “Apply Configuration” to rewrite the credentials, default provider, and default model".into());
    }
    if executable.is_none() && config_exists {
        warnings.push("Only a Pi configuration file was detected. You can still edit the configuration and connect it to CPA, but launch functionality is unavailable".into());
    }
    AgentConfigStatus {
        id: PI_AGENT_ID.into(), name: PI_AGENT_NAME.into(), supported_platform: true,
        installed: executable.is_some(), plugin_installed,
        launch_targets: executable.as_ref().map(|p| vec![AgentLaunchTarget { id: "cli".into(), label: PI_AGENT_NAME.into(), detail: path_to_string(p) }]).unwrap_or_default(),
        version: cli_version.clone(), cli_version, app_version: None,
        plugin_version: read_pi_provider_version(home).ok().flatten(),
        config_paths: vec![path_to_string(&config_path), path_to_string(&settings_path)],
        config_exists, config_valid, configured, configuration_synchronized: configured,
        connection_state: agent_connection_state(configured, config_valid, Ok(config_file_exists || default_provider_matches)).into(),
        current_model: current_model.clone(),
        current_api_key: configured.then(|| matched_key.map(str::to_string)).flatten(),
        current_base_url: None,
        oauth_configuration: false, codex_native_oauth: false, codex_openai_provider: false, codex_remote_compaction: false,
        modification_enabled: configured, modification_state: if configured { "applied" } else { "unconfigured" }.into(),
        backup_available: false, applied_model: current_model,
        claude_code_model_mappings: None, claude_desktop_model_mappings: None,
        warnings, error: errors.into_iter().next(),
    }
}

pub(crate) fn install_pi_provider_inner(
    home: &Path, executable: &Path, port: u16, api_key: &str, default_model: &str, proxy_url: &str,
) -> Result<AgentConfigActionResult, String> {
    if port == 0 { return Err("Invalid kernel port".into()); }
    if api_key.trim().is_empty() { return Err("EasyCLIProxyAPI has no available API key".into()); }
    let mut changed = Vec::new();
    if !pi_provider_package_installed(home)? {
        config_package_operation(home, "plugin-install", || install_pi_package(executable, home, proxy_url))?;
        changed.push(path_to_string(&pi_provider_settings_path(home)));
    }
    let mut res = repair_pi_provider_inner(home, port, api_key, default_model)?;
    changed.extend(res.changed_files);
    res.changed_files = changed;
    Ok(res)
}

pub(crate) fn configure_pi_provider_without_cli_inner(
    home: &Path, port: u16, api_key: &str, default_model: &str,
) -> Result<AgentConfigActionResult, String> {
    if port == 0 { return Err("Invalid kernel port".into()); }
    if api_key.trim().is_empty() { return Err("EasyCLIProxyAPI has no available API key".into()); }
    let settings_path = pi_provider_settings_path(home);
    config_package_operation(home, "plugin-config", || {
        let settings = if settings_path.is_file() {
            fs::read_to_string(&settings_path).map_err(|e| format!("Failed to read Pi settings.json {}: {e}", path_to_string(&settings_path)))?
        } else { "{}".into() };
        write_bytes_directly(&settings_path, build_pi_provider_settings(&settings, default_model)?.as_bytes())
    })?;
    repair_pi_provider_inner(home, port, api_key, default_model)
}

pub(crate) fn repair_pi_provider_inner(home: &Path, port: u16, api_key: &str, default_model: &str) -> Result<AgentConfigActionResult, String> {
    if port == 0 { return Err("Core port is invalid".into()); }
    if api_key.trim().is_empty() { return Err("EasyCLIProxyAPI has no usable API key".into()); }
    let (config_path, settings_path) = (pi_provider_config_path(home), pi_provider_settings_path(home));
    let _guard = AGENT_CONFIG_FILE_LOCK.lock().map_err(|_| "Configuration file lock is poisoned")?;
    let before = config_images(&config_paths(PI_AGENT_ID, home)?)?;
    validate_config_images(&before)?;
    if !pi_provider_package_installed(home)? { return Err("Pi CLIProxyAPI provider is not installed".into()); }
    let existing = config_path.is_file().then(|| {
        fs::read_to_string(&config_path).map_err(|e| format!("Failed to read Pi CLIProxyAPI configuration {}: {e}", path_to_string(&config_path)))
    }).transpose()?;
    let existing_obj = existing.as_deref()
        .map(|raw| parse_agent_json_object(Some(raw), "Pi CLIProxyAPI configuration"))
        .transpose()?;
    let provider_id = pi_provider_id_from_config(existing_obj.as_ref());
    let rendered = build_pi_provider_config(existing.as_deref(), &agent_effective_loopback_origin(PI_AGENT_ID, port), api_key)?;
    let settings = fs::read_to_string(&settings_path).map_err(|e| format!("Failed to read Pi settings.json {}: {e}", path_to_string(&settings_path)))?;
    let rendered_settings = build_pi_provider_settings(&settings, default_model)?;
    let cache_path = pi_provider_models_cache_path(home);
    match fs::remove_file(&cache_path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(format!("Failed to clear Pi model cache {}: {e}", path_to_string(&cache_path))),
        _ => {}
    }
    let mut result = config_updates(PI_AGENT_ID, home, &before, &[
        AgentFileUpdate { path: config_path, after: rendered },
        AgentFileUpdate { path: settings_path, after: rendered_settings },
    ], "update", Some(default_model.into()), None)?;
    if clear_pi_provider_auth_credential(home, &provider_id)? {
        result.changed_files.push(path_to_string(&pi_provider_auth_path(home)));
        result.outcome = "updated".into();
    }
    Ok(result)
}

pub(crate) fn update_pi_provider_inner(
    home: &Path, executable: &Path, port: u16, api_key: &str, default_model: &str, proxy_url: &str,
) -> Result<AgentConfigActionResult, String> {
    if !pi_provider_package_installed(home)? { return Err("Pi CLIProxyAPI provider plugin is not installed".into()); }
    config_package_operation(home, "plugin-update", || update_pi_package(executable, home, proxy_url))?;
    let mut res = repair_pi_provider_inner(home, port, api_key, default_model)?;
    res.outcome = "updated".into();
    Ok(res)
}

pub(crate) fn uninstall_pi_provider_inner(home: &Path, executable: &Path) -> Result<AgentConfigActionResult, String> {
    if !pi_provider_package_installed(home)? { return Ok(action_result("not-installed", false, None, Vec::new(), Vec::new())); }
    config_package_operation(home, "plugin-remove", || remove_pi_package(executable, home))?;
    Ok(action_result("removed", false, None, vec![path_to_string(&pi_provider_settings_path(home))], Vec::new()))
}

pub fn agent_command_path(home: &Path, executable: &Path) -> Result<std::ffi::OsString, String> {
    let mut dirs = agent_executable_directories(home);
    if let Some(dir) = executable.parent().filter(|p| !p.as_os_str().is_empty()) {
        dirs.retain(|d| d != dir);
        dirs.insert(0, dir.to_path_buf());
    }
    env::join_paths(dirs).map_err(|e| format!("Failed to construct agent command PATH: {e}"))
}

pub fn configure_agent_command_environment(command: &mut Command, home: &Path, executable: &Path) -> Result<(), String> {
    sanitize_host_command_environment(command);
    command.env("PATH", agent_command_path(home, executable)?);
    #[cfg(all(not(target_os = "windows"), not(test)))]
    apply_login_shell_forwarded_vars(command);
    Ok(())
}

fn run_pi_package_command(executable: &Path, home: &Path, args: &[&str], proxy_url: Option<&str>, label: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = windows_command_for_executable(executable, false);
    #[cfg(not(target_os = "windows"))]
    let mut cmd = Command::new(executable);
    cmd.args(args).arg(PI_CLIPROXYAPI_PACKAGE).current_dir(home).stdin(Stdio::null());
    configure_background_command(&mut cmd);
    if let Some(p) = proxy_url { configure_networked_command(&mut cmd, p); }
    configure_agent_command_environment(&mut cmd, home, executable)?;
    cmd.env("PI_CODING_AGENT_DIR", pi_agent_directory(home));
    let out = cmd.output().map_err(|e| format!("Failed to run Pi plugin {label}: {e}"))?;
    if out.status.success() { return Ok(()); }
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).trim().to_string());
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    Err(format!("Pi CLIProxyAPI provider plugin {label} failed{}", if detail.is_empty() { String::new() } else { format!(": {detail}") }))
}

pub(crate) fn install_pi_package(executable: &Path, home: &Path, proxy_url: &str) -> Result<(), String> {
    run_pi_package_command(executable, home, &["install"], Some(proxy_url), "installation")
}
pub(crate) fn update_pi_package(executable: &Path, home: &Path, proxy_url: &str) -> Result<(), String> {
    run_pi_package_command(executable, home, &["update", "--extension"], Some(proxy_url), "update")
}
pub(crate) fn remove_pi_package(executable: &Path, home: &Path) -> Result<(), String> {
    run_pi_package_command(executable, home, &["remove"], None, "uninstall")
}

// ── Codex / ZCode / Claude Desktop / Hermes paths & helpers ────────────────

pub(crate) fn zcode_config_directory(home: &Path) -> PathBuf {
    if let Some(dir) = agent_config_directory("zcode") { return dir; }
    if let Some(custom) = agent_configuration_environment("ZCODE_HOME") {
        return expand_home_relative_path(home, &custom).join(".zcode/v2");
    }
    zcode_data_base_dir(home).unwrap_or_else(|| home.to_path_buf()).join(".zcode/v2")
}

pub(crate) fn zcode_data_base_dir(home: &Path) -> Option<PathBuf> {
    let val: Value = serde_json::from_str(&fs::read_to_string(home.join(".zcode/v2/setting.json")).ok()?).ok()?;
    let raw = non_empty_trimmed(val.get("dataBaseDir"))?;
    let p = PathBuf::from(raw);
    p.is_absolute().then_some(p)
}

pub(crate) fn current_codex_oauth_configuration(home: &Path) -> Result<bool, String> {
    let path = codex_configuration_directory(home).join("config.toml");
    if !path.is_file() { return Ok(false); }
    let root: toml::Value = toml::from_str(&fs::read_to_string(&path).map_err(|e| format!("Failed to read Codex configuration: {e}"))?)
        .map_err(|e| format!("Failed to parse Codex configuration: {e}"))?;
    Ok(root.get("model_providers").and_then(toml::Value::as_table)
        .and_then(|ps| ps.get(MANAGED_AGENT_PROVIDER_ID)?.as_table()?.get("requires_openai_auth")?.as_bool()) == Some(true))
}

pub(crate) fn codex_auth_file_has_oauth_tokens(path: &Path) -> bool {
    fs::read_to_string(path).ok().and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .is_some_and(|root| codex_auth_value_has_oauth_tokens(&root))
}

pub(crate) fn codex_auth_file_has_api_key(path: &Path, api_key: &str) -> bool {
    fs::read_to_string(path).ok().and_then(|c| serde_json::from_str::<Value>(&c).ok())
        .is_some_and(|root| codex_auth_value_has_api_key(&root, api_key))
}

pub(crate) fn validate_codex_oauth_login(home: &Path) -> Result<(), String> {
    if validate_codex_oauth_login_at(&codex_configuration_directory(home).join("auth.json")).is_ok() { return Ok(()); }
    available_codex_oauth_auth(home).map(|_| ())
}

pub(crate) fn validate_codex_oauth_login_at(auth_path: &Path) -> Result<(), String> {
    if codex_auth_file_has_oauth_tokens(auth_path) { Ok(()) } else { Err(CODEX_OAUTH_LOGIN_REQUIRED_ERROR.into()) }
}

pub(crate) fn clear_codex_config_files(home: &Path) -> Result<Vec<String>, String> {
    let mut paths = config_paths("codex", home)?;
    paths.push(codex_configuration_directory(home).join(CODEX_NATIVE_OAUTH_STATE_FILE));
    let before = config_images(&paths)?;
    let mut after = before.clone();
    for (p, bytes) in &mut after {
        if matches!(p.file_name().and_then(|v| v.to_str()), Some("auth.json" | "config.toml" | CODEX_NATIVE_OAUTH_STATE_FILE)) {
            *bytes = None;
        }
    }
    Ok(commit_config("codex", &paths, &before, &after, "clear", None)?.changed_files)
}

pub(crate) fn codex_model_catalog_path(home: &Path) -> PathBuf { codex_configuration_directory(home).join(CODEX_MODEL_CATALOG_FILE) }

pub(crate) fn expected_agent_record_paths(client: AgentClient, paths: &[PathBuf]) -> Vec<PathBuf> {
    if client == AgentClient::Codex && paths.len() == 1 {
        vec![paths[0].clone(), paths[0].with_file_name(CODEX_MODEL_CATALOG_FILE), paths[0].with_file_name("auth.json")]
    } else { paths.to_vec() }
}

pub(crate) fn claude_desktop_config_paths(_home: &Path) -> Vec<PathBuf> {
    if let Some(dir) = agent_config_directory("claude-desktop") {
        return claude_desktop_config_paths_from_directories(dir.clone(), dir.join("Claude-3p"));
    }
    #[cfg(target_os = "macos")]
    {
        let s = _home.join("Library/Application Support");
        claude_desktop_config_paths_from_directories(s.join("Claude"), s.join("Claude-3p"))
    }
    #[cfg(target_os = "windows")]
    {
        let local = agent_configuration_environment("LOCALAPPDATA").unwrap_or_else(|| _home.join("AppData/Local"));
        claude_desktop_config_paths_from_local_app_data(&local)
    }
    #[cfg(target_os = "linux")]
    {
        let xdg = agent_configuration_environment("XDG_CONFIG_HOME");
        let cfg = linux_claude_desktop_config_dir_from_home(_home, xdg.as_deref(), Path::new("/.flatpak-info").is_file());
        claude_desktop_config_paths_from_directories(cfg.join("Claude"), cfg.join("Claude-3p"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    Vec::new()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_claude_desktop_config_dir_from_home(home: &Path, xdg: Option<&Path>, flatpak: bool) -> PathBuf {
    if flatpak { return home.join(".config"); }
    xdg.filter(|p| p.is_absolute()).map(Path::to_path_buf).unwrap_or_else(|| home.join(".config"))
}

pub(crate) fn claude_desktop_config_paths_from_directories(normal: PathBuf, threep: PathBuf) -> Vec<PathBuf> {
    let lib = threep.join("configLibrary");
    vec![
        normal.join("claude_desktop_config.json"), threep.join("claude_desktop_config.json"),
        lib.join(format!("{CLAUDE_DESKTOP_PROFILE_ID}.json")), lib.join("_meta.json"),
    ]
}

#[cfg(any(target_os = "windows", test))]
pub(crate) const CLAUDE_DESKTOP_APPX_PREFIXES: &[&str] = &[
    "Claude", "Anthropic.Claude", "AnthropicPBC.Claude", "ClaudeDesktop", "ClaudeBeta", "ClaudeCanary",
];

#[cfg(any(target_os = "windows", test))]
pub(crate) fn claude_desktop_appx_name_matches(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    CLAUDE_DESKTOP_APPX_PREFIXES.iter().any(|p| {
        let lp = p.to_ascii_lowercase();
        lower == lp || lower.starts_with(&format!("{lp}_"))
    })
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn is_windows_claude_desktop_data_dir_name(name: &str, threep: bool) -> bool {
    if name.eq_ignore_ascii_case(if threep { "Claude-3p" } else { "Claude" }) { return true; }
    let Some(rest) = name.strip_prefix("Claude") else { return false };
    if !(rest.is_empty() || rest.starts_with(['-', ' ', '_'])) { return false; }
    let lower = name.to_ascii_lowercase();
    !lower.starts_with("claude-cli") && !lower.starts_with("claude-code") && lower.contains("-3p") == threep
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn claude_desktop_config_paths_from_local_app_data(local: &Path) -> Vec<PathBuf> {
    let normal = find_windows_claude_data_directory(local, false).unwrap_or_else(|| local.join("Claude"));
    let threep = find_windows_claude_data_directory(local, true).unwrap_or_else(|| local.join("Claude-3p"));
    claude_desktop_config_paths_from_directories(normal, threep)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn find_windows_claude_data_directory(local: &Path, threep: bool) -> Option<PathBuf> {
    let exact = local.join(if threep { "Claude-3p" } else { "Claude" });
    if exact.is_dir() { return Some(exact); }
    let mut cands: Vec<_> = fs::read_dir(local).ok()?.filter_map(Result::ok).map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().and_then(|v| v.to_str()).is_some_and(|n| is_windows_claude_desktop_data_dir_name(n, threep)))
        .collect();
    cands.sort();
    cands.into_iter().next()
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn has_windows_claude_desktop_msix_package_data(local: &Path) -> bool {
    fs::read_dir(local.join("Packages")).ok().is_some_and(|entries| {
        entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).any(|p| {
            p.file_name().and_then(|v| v.to_str()).is_some_and(|n| n.contains('_') && claude_desktop_appx_name_matches(n))
                && (p.join("LocalCache/Roaming/Claude").is_dir() || p.join("LocalState").is_dir())
        })
    })
}

pub(crate) fn detect_claude_desktop_data_directory_for_platform(
    is_macos: bool, paths: &[PathBuf], win_roaming: Option<&Path>, win_local: Option<&Path>,
) -> bool {
    if is_macos { return false; }
    if paths.first().and_then(|p| p.parent()).is_some_and(Path::is_dir) { return true; }
    #[cfg(any(target_os = "windows", test))]
    if win_roaming.is_some_and(Path::is_dir) || win_local.is_some_and(has_windows_claude_desktop_msix_package_data) {
        return true;
    }
    #[cfg(not(any(target_os = "windows", test)))]
    let _ = (win_roaming, win_local);
    false
}

pub(crate) fn detect_claude_desktop_data_directory(home: &Path, paths: &[PathBuf]) -> bool {
    #[cfg(target_os = "windows")]
    {
        let local = agent_configuration_environment("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
        let roaming = agent_configuration_environment("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming")).join("Claude");
        detect_claude_desktop_data_directory_for_platform(false, paths, Some(&roaming), Some(&local))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = home;
        detect_claude_desktop_data_directory_for_platform(cfg!(target_os = "macos"), paths, None, None)
    }
}

pub(crate) fn hermes_home(home: &Path) -> PathBuf {
    if let Some(dir) = agent_config_directory("hermes") { return dir; }
    if let Some(dir) = agent_configuration_environment("HERMES_HOME") { return expand_home_relative_path(home, &dir); }
    #[cfg(target_os = "windows")]
    { agent_configuration_environment("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local")).join("hermes") }
    #[cfg(not(target_os = "windows"))]
    home.join(".hermes")
}

pub(crate) fn hermes_agent_config_path(home: &Path) -> PathBuf { hermes_home(home).join("config.yaml") }

fn hermes_managed_provider(root: &Value) -> Option<&Value> {
    root.get("custom_providers").and_then(Value::as_array)
        .and_then(|ps| ps.iter().find(|p| jstr(p, "name") == Some(MANAGED_AGENT_PROVIDER_ID)))
        .or_else(|| root.get("providers").and_then(Value::as_object).and_then(|ps| {
            ps.iter().find(|(k, p)| k.as_str() == MANAGED_AGENT_PROVIDER_ID || jstr(p, "name") == Some(MANAGED_AGENT_PROVIDER_ID))
                .map(|(_, p)| p)
        }))
}

pub fn manual_desktop_path(path: Option<&Path>) -> Option<&Path> {
    path.filter(|p| p.is_file() || (cfg!(target_os = "macos") && p.is_dir() && p.extension().is_some_and(|e| e == "app")))
}

// ── Single-pass config inspection & agent status ───────────────────────────

pub(crate) struct ParsedConfigFile {
    pub(crate) path: PathBuf,
    pub(crate) exists: bool,
    pub(crate) value: Value,
}

fn parse_config_files(images: &Images) -> Result<Vec<ParsedConfigFile>, String> {
    images.iter().map(|(path, bytes)| {
        Ok(ParsedConfigFile { path: path.clone(), exists: bytes.is_some(), value: parse(path, text(bytes.as_deref())?)? })
    }).collect()
}

fn read_parsed_config_files_lenient(paths: &[PathBuf]) -> Result<Vec<ParsedConfigFile>, String> {
    paths.iter().map(|path| {
        if !path.is_file() { return Ok(ParsedConfigFile { path: path.clone(), exists: false, value: json!({}) }); }
        let content = fs::read_to_string(path).map_err(|e| format!("Failed to read {}: {e}", path_to_string(path)))?;
        let trimmed = content.strip_prefix('\u{feff}').unwrap_or(&content).trim();
        let value = if trimmed.is_empty() { json!({}) } else { parse(path, Some(&content))? };
        Ok(ParsedConfigFile { path: path.clone(), exists: true, value })
    }).collect()
}

pub fn inspect_agent_config_with_executables(
    client: AgentClient, home: &Path, port: u16, api_key: &str, exe_override: Option<&Path>, desktop_override: Option<&Path>,
) -> AgentConfigStatus {
    inspect_agent_config_and_executable(client, home, port, api_key, exe_override, desktop_override).0
}

pub fn inspect_agent_config_and_executable(
    client: AgentClient, home: &Path, port: u16, api_key: &str, exe_override: Option<&Path>, desktop_override: Option<&Path>,
) -> (AgentConfigStatus, Option<PathBuf>) {
    inspect_agent_config_and_executable_for_keys(client, home, port, api_key, &[api_key], exe_override, desktop_override)
}

pub(crate) fn inspect_agent_config_and_executable_for_keys(
    client: AgentClient, home: &Path, port: u16, api_key: &str, candidate_keys: &[&str],
    executable_override: Option<&Path>, desktop_override: Option<&Path>,
) -> (AgentConfigStatus, Option<PathBuf>) {
    let paths = agent_config_paths(client, home);
    let config_exists = paths.iter().any(|p| p.is_file())
        || (client == AgentClient::AntigravityCli && paths[0].with_file_name("settings.json").is_file());
    let codex_native_state = (client == AgentClient::Codex)
        && paths.first().and_then(|p| p.parent()).and_then(|d| codex_native_oauth_state_enabled(d).ok()).unwrap_or(false);

    let mut parsed_files: Option<Vec<ParsedConfigFile>> = None;
    let mut raw_images: Option<Images> = None;
    let mut codex_flags = (false, false, false);

    let full_paths_res: Result<Vec<PathBuf>, String> = if !client.supported_platform() {
        Err("The current platform does not support this agent configuration".into())
    } else {
        Ok(expected_agent_record_paths(client, &paths))
    };

    let result = full_paths_res.and_then(|mut full_paths| {
        if client == AgentClient::Codex && codex_native_state {
            if let Some(cfg_path) = full_paths.first() {
                if let Ok(Some(bytes)) = read_agent_bytes(cfg_path) {
                    if let Ok(cfg_val) = parse(cfg_path, text(Some(&bytes))?) {
                        if codex_flags_from_value(&cfg_val, true).0 {
                            full_paths.retain(|p| p.file_name().and_then(|n| n.to_str()) != Some(CODEX_MODEL_CATALOG_FILE));
                        }
                    }
                }
            }
        }
        let images = config_images(&full_paths)?;
        let parsed = parse_config_files(&images)?;
        if client == AgentClient::Codex {
            if let Some(cfg) = parsed.first() { codex_flags = codex_flags_from_value(&cfg.value, codex_native_state); }
        }
        let inspect_with_key = |key: &str| -> Result<(bool, Option<String>, bool), String> {
            let (configured, model, oauth) = inspect_agent_managed_config_from_parsed(client, &parsed, port, key)?;
            if client == AgentClient::Codex && configured {
                let model_name = model.as_deref().ok_or("Codex configuration is missing a default model")?;
                let cat_bytes = images.iter()
                    .find(|(p, _)| p.file_name().and_then(|n| n.to_str()) == Some(CODEX_MODEL_CATALOG_FILE))
                    .and_then(|(_, b)| b.as_deref())
                    .ok_or_else(|| format!("Failed to read Codex model catalog {}", path_to_string(&paths[0].with_file_name(CODEX_MODEL_CATALOG_FILE))))?;
                let cat_str = std::str::from_utf8(cat_bytes).map_err(|_| "Codex model catalog is not UTF-8 text")?;
                validate_codex_catalog(cat_str, model_name)?;
            }
            Ok((configured, model, oauth))
        };
        let mut outcome = inspect_with_key(api_key)?;
        let mut matched_key = api_key;
        if !outcome.0 && candidate_keys.len() > 1 {
            for &cand in candidate_keys.iter().filter(|&&c| c != api_key) {
                if let Ok(alt) = inspect_with_key(cand) {
                    if alt.0 { outcome = alt; matched_key = cand; break; }
                }
            }
        }
        parsed_files = Some(parsed);
        raw_images = Some(images);
        Ok((outcome.0, outcome.1, outcome.2, matched_key.to_string()))
    });

    let (configured, current_model, oauth_configuration, matched_key, config_valid, error) = match result {
        Ok((c, m, o, k)) => (c, m, o, k, true, None),
        Err(_) => (
            false, None, false, api_key.to_string(), false,
            Some("Failed to read or parse configuration. Check file permissions, restore from a manual backup, or repair it with the base configuration template".into()),
        ),
    };
    let codex_cli = (client == AgentClient::Codex).then(|| resolve_codex_cli(home, executable_override));
    let codex_error = codex_cli.as_ref().and_then(|r| r.as_ref().err()).cloned();
    let codex_cli = codex_cli.and_then(Result::ok).flatten();

    let (executable, cli_version) = match client {
        AgentClient::Codex => (codex_cli.as_ref().map(|r| r.path.clone()), codex_cli.map(|r| r.version)),
        AgentClient::CopilotCli => match detect_copilot_cli(home, executable_override) {
            Some((p, v)) => (Some(p), Some(v)), None => (None, None),
        },
        AgentClient::VscodeCopilot => (
            executable_override.filter(|p| p.is_file()).map(Path::to_path_buf).or_else(|| find_vscode_executable(home)),
            None,
        ),
        _ if !should_probe_primary_agent_executable_version(client) => (
            executable_override.filter(|p| p.is_file() || manual_desktop_path(Some(p)).is_some())
                .map(Path::to_path_buf).or_else(|| find_agent_executable(client, home)),
            None,
        ),
        _ => if let Some(p) = executable_override.filter(|p| p.is_file()) {
            (Some(p.to_path_buf()), read_agent_version(p, home))
        } else {
            resolve_cli_executable_and_version(find_agent_executable_candidates(client, home), home)
        },
    };
    let (vscode_app_version, plugin_version) = if client == AgentClient::VscodeCopilot {
        executable.as_deref().map(|p| read_vscode_and_copilot_versions(p, home)).unwrap_or((None, None))
    } else { (None, None) };

    let codex_app = (client == AgentClient::Codex).then(|| {
        manual_desktop_path(desktop_override).map(|p| DesktopAppTarget::Application(p.to_path_buf()))
            .or_else(|| find_codex_app_installation(home))
    }).flatten();
    let opencode_app = (client == AgentClient::OpenCode).then(|| {
        manual_desktop_path(desktop_override).map(Path::to_path_buf).or_else(|| find_opencode_desktop_application(home))
    }).flatten();
    let harness_app = (client == AgentClient::DeepSeekHarness).then(|| {
        manual_desktop_path(desktop_override).map(Path::to_path_buf).or_else(|| find_deepseek_harness_desktop_application(home))
    }).flatten();

    let app_version = match client {
        AgentClient::VscodeCopilot => vscode_app_version,
        AgentClient::ClaudeDesktop => read_claude_desktop_version_with_executable(home, executable.as_deref()),
        AgentClient::Codex => codex_app.as_ref().and_then(|i| read_codex_app_installation_version(i, home)),
        AgentClient::OpenCode => opencode_app.as_deref().and_then(read_opencode_desktop_version),
        AgentClient::DeepSeekHarness => harness_app.as_deref().and_then(read_deepseek_harness_desktop_version),
        AgentClient::ZCode | AgentClient::StepCode => executable.as_deref().and_then(read_desktop_executable_version),
        AgentClient::WorkBuddy => executable.as_deref().and_then(read_workbuddy_app_version),
        _ => None,
    };
    let version = cli_version.clone().or_else(|| app_version.clone())
        .or_else(|| (client == AgentClient::DeepSeekHarness).then(|| read_deepseek_harness_profile_version(home)).flatten());
    #[cfg(target_os = "windows")]
    let claude_store = client == AgentClient::ClaudeDesktop && find_windows_claude_app_id().is_some();
    #[cfg(not(target_os = "windows"))]
    let claude_store = false;
    let app_installed = codex_app.is_some() || opencode_app.is_some() || harness_app.is_some() || claude_store;
    let installed = agent_installation_detected(client, version.as_deref(), executable.is_some(), app_installed)
        || (client == AgentClient::ClaudeDesktop && (configured || detect_claude_desktop_data_directory(home, &paths)));
    let launch_targets = if installed { agent_launch_targets(client, executable.as_deref(), app_version.as_deref(), app_installed) } else { Vec::new() };

    let mut warnings = Vec::new();
    if !client.supported_platform() {
        warnings.push("The current platform does not support Claude Desktop 3P configuration".into());
    } else if !installed && config_exists {
        warnings.push("Only a configuration file was detected. You can still edit the configuration and connect it to CPA, but launch functionality is unavailable".into());
    }
    let error = error.or(codex_error);
    if let Some(msg) = error.as_ref() { warnings.push(msg.clone()); }

    let connection_evidence = match parsed_files.as_deref() {
        Some(p) => Ok(agent_has_connection_evidence_from_parsed(client, p)),
        None => agent_has_connection_evidence(client, &paths),
    };
    let (codex_native_oauth, codex_openai_provider, codex_remote_compaction) = if client == AgentClient::Codex {
        if parsed_files.is_some() { codex_flags } else {
            (codex_native_oauth_enabled(home).unwrap_or(false), codex_openai_proxy_enabled(home).unwrap_or(false), codex_remote_compaction_enabled(home).unwrap_or(false))
        }
    } else { (false, false, false) };

    let claude_code_model_mappings = (client == AgentClient::ClaudeCode).then(|| {
        parsed_files.as_deref()?.first().filter(|f| f.exists).and_then(|f| inspect_claude_code_model_mappings_from_value(&f.value))
    }).flatten();
    let claude_desktop_model_mappings = (client == AgentClient::ClaudeDesktop).then(|| {
        raw_images.as_ref().and_then(|imgs| matching_desktop_mappings(&paths, imgs)).or_else(|| current_desktop_mappings(home))
    }).flatten();

    (AgentConfigStatus {
        id: client.id().into(), name: client.name().into(), supported_platform: client.supported_platform(),
        installed, plugin_installed: client != AgentClient::VscodeCopilot || plugin_version.is_some(),
        launch_targets, version, cli_version, app_version, plugin_version,
        config_paths: paths.iter().map(|p| path_to_string(p)).collect(),
        config_exists, config_valid, configured,
        configuration_synchronized: agent_configuration_is_synchronized(client, home, configured),
        connection_state: agent_connection_state(configured, config_valid, connection_evidence).into(),
        current_model: current_model.clone(),
        current_api_key: configured.then_some(matched_key),
        current_base_url: if configured && client == AgentClient::AntigravityCli {
            parsed_files.as_deref().and_then(|files| files.get(1))
                .and_then(|file| file.value["baseUrl"].as_str()).map(str::to_owned)
        } else { None },
        oauth_configuration, codex_native_oauth, codex_openai_provider, codex_remote_compaction,
        modification_enabled: configured,
        modification_state: if !config_valid { "invalid" } else if configured { "applied" } else { "unconfigured" }.into(),
        backup_available: false, applied_model: current_model,
        claude_code_model_mappings, claude_desktop_model_mappings, warnings, error,
    }, executable)
}

pub(crate) fn agent_installation_detected(client: AgentClient, version: Option<&str>, executable_found: bool, app_installed: bool) -> bool {
    if client == AgentClient::CopilotCli { return executable_found && version.is_some(); }
    executable_found || app_installed || (client == AgentClient::ClaudeDesktop && version.is_some())
}

pub(crate) fn should_probe_primary_agent_executable_version(client: AgentClient) -> bool {
    !matches!(client, AgentClient::ClaudeDesktop | AgentClient::ZCode | AgentClient::WorkBuddy | AgentClient::StepCode)
}

pub fn agent_launch_targets(client: AgentClient, executable: Option<&Path>, app_version: Option<&str>, app_installed: bool) -> Vec<AgentLaunchTarget> {
    let mut targets = Vec::new();
    let mut push = |id: &str, label: &str, detail: String| targets.push(AgentLaunchTarget { id: id.into(), label: label.into(), detail });
    match client {
        AgentClient::ClaudeDesktop if executable.is_some() || app_version.is_some() || app_installed => {
            push("app", "Claude Desktop", executable.map(path_to_string).unwrap_or_else(|| "Claude Desktop application".into()));
        }
        AgentClient::Codex => {
            if app_installed { push("app", "Codex App", "Codex desktop application".into()); }
            if let Some(e) = executable { push("cli", "Codex CLI", path_to_string(e)); }
        }
        AgentClient::OpenCode => {
            if let Some(e) = executable { push("cli", "OpenCode CLI", path_to_string(e)); }
            if app_installed { push("app", "OpenCode Desktop", "OpenCode Desktop".into()); }
        }
        AgentClient::ZCode | AgentClient::WorkBuddy | AgentClient::StepCode | AgentClient::VscodeCopilot => {
            if let Some(e) = executable { push("app", client.name(), path_to_string(e)); }
        }
        AgentClient::DeepSeekHarness => {
            if let Some(e) = executable { push("cli", "DeepSeek Harness Web", format!("{} web", path_to_string(e))); }
            if app_installed { push("app", "DeepSeek Harness Desktop", "DeepSeek Harness Desktop".into()); }
        }
        AgentClient::ClaudeDesktop => {}
        _ => if let Some(e) = executable { push("cli", client.name(), path_to_string(e)); },
    }
    targets
}

pub(crate) fn agent_configuration_is_synchronized(_client: AgentClient, _home: &Path, configured: bool) -> bool { configured }

fn codex_managed_provider_id_from_value(root: &Value) -> &'static str {
    if jstr(root, "model_provider") == Some("openai")
        && root.pointer(&format!("/model_providers/{MANAGED_AGENT_PROVIDER_ID}")).is_some_and(|p| {
            jstr(p, "name").is_some_and(is_codex_managed_provider_name)
                && jstr(root, "openai_base_url").is_some_and(|b| jstr(p, "base_url") == Some(b))
        })
    { "openai" } else { MANAGED_AGENT_PROVIDER_ID }
}

fn codex_auth_value_has_oauth_tokens(root: &Value) -> bool {
    codex_has_oauth_tokens(root.get("tokens")) && match jstr(root, "auth_mode") {
        Some("chatgpt") => true,
        None => root.get("OPENAI_API_KEY").is_none_or(Value::is_null),
        _ => false,
    }
}

fn codex_auth_value_has_api_key(root: &Value, api_key: &str) -> bool {
    jstr(root, "OPENAI_API_KEY") == Some(api_key) && root.get("auth_mode").is_none_or(|v| v.as_str() == Some("apikey"))
}

fn extract_deepseek_harness_from_value(settings: &Value) -> (Option<&Value>, Option<&Value>) {
    if let Some(seq) = settings.as_array() {
        let provider = seq.iter().find(|i| jstr(i, "id") == Some("llm-pi-ai"))
            .and_then(|i| i.pointer(&format!("/config/providers/{DEEPSEEK_HARNESS_PROVIDER_ID}")));
        let selection = seq.iter().find(|i| jstr(i, "id") == Some("agent-default-model")).and_then(|i| i.get("config"));
        (provider, selection)
    } else if settings.is_object() {
        (settings.pointer(&format!("/llm-pi-ai/providers/{DEEPSEEK_HARNESS_PROVIDER_ID}")), settings.get("agent-default-model"))
    } else { (None, None) }
}

fn deepseek_harness_credentials_supported(creds: &Value) -> bool {
    creds.as_object().is_some_and(|m| {
        m.get("version").is_some_and(|v| v.as_u64() == Some(DEEPSEEK_HARNESS_CREDENTIALS_VERSION) || v.as_i64() == Some(DEEPSEEK_HARNESS_CREDENTIALS_VERSION as i64))
            && m.keys().all(|k| matches!(k.as_str(), "version" | "refs" | "records"))
            && ["refs", "records"].into_iter().all(|s| m.get(s).is_none_or(Value::is_object))
    })
}

pub(crate) fn inspect_agent_managed_config_from_parsed(
    client: AgentClient, parsed: &[ParsedConfigFile], port: u16, api_key: &str,
) -> Result<(bool, Option<String>, bool), String> {
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let first = parsed.first();
    let res: (bool, Option<String>) = match client {
        AgentClient::ClaudeCode => {
            let Some(f) = first.filter(|f| f.exists) else { return Ok((false, None, false)); };
            let env = f.value.get("env").and_then(Value::as_object);
            let exp = agent_effective_loopback_origin("claude-code", port);
            let configured = env.and_then(|e| e.get("ANTHROPIC_BASE_URL")?.as_str()).map(str::trim) == Some(exp.as_str())
                && env.and_then(|e| e.get("ANTHROPIC_AUTH_TOKEN")?.as_str()) == Some(api_key)
                && env.and_then(|e| e.get(CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY_ENV)?.as_str()) == Some("1");
            let model = non_empty_trimmed(env.and_then(|e| e.get("ANTHROPIC_MODEL")).or_else(|| f.value.get("model")))
                .map(strip_claude_code_context_suffix).map(str::to_string);
            (configured, model)
        }
        AgentClient::ClaudeDesktop if !client.supported_platform() => (false, None),
        AgentClient::ClaudeDesktop => {
            if parsed.len() < 4 || !parsed[..4].iter().any(|f| f.exists) { return Ok((false, None, false)); }
            let (normal, threep, profile, meta) = (&parsed[0].value, &parsed[1].value, &parsed[2].value, &parsed[3].value);
            let exp = agent_effective_loopback_origin("claude-desktop", port);
            let configured = claude_desktop_profile_uses_local_gateway(profile) && !claude_desktop_has_hybrid_pointer(meta)
                && jstr(normal, "deploymentMode") == Some("3p") && jstr(threep, "deploymentMode") == Some("3p")
                && jstr(profile, "inferenceGatewayBaseUrl") == Some(exp.as_str())
                && jstr(profile, "inferenceGatewayApiKey") == Some(api_key)
                && jstr(meta, "appliedId") == Some(CLAUDE_DESKTOP_PROFILE_ID);
            let model = profile.get("inferenceModels").and_then(Value::as_array).and_then(|ms| ms.first())
                .and_then(|m| m.as_str().or_else(|| jstr(m, "labelOverride")).or_else(|| jstr(m, "name")))
                .map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
            (configured, model)
        }
        AgentClient::Codex => {
            let Some(f) = first.filter(|f| f.exists) else { return Ok((false, None, false)); };
            let root = &f.value;
            let exp = format!("{}/v1", managed_core_loopback_origin(port));
            let pid = codex_managed_provider_id_from_value(root);
            let prov = root.pointer(&format!("/model_providers/{MANAGED_AGENT_PROVIDER_ID}")).and_then(Value::as_object);
            let oauth = prov.and_then(|p| p.get("requires_openai_auth")?.as_bool()) == Some(true);
            let auth_ok = match parsed.iter().find(|e| e.path.file_name().and_then(|n| n.to_str()) == Some("auth.json")) {
                Some(auth) => auth.exists && if oauth { codex_auth_value_has_oauth_tokens(&auth.value) } else { codex_auth_value_has_api_key(&auth.value, api_key) },
                None => {
                    let ap = f.path.with_file_name("auth.json");
                    if oauth { codex_auth_file_has_oauth_tokens(&ap) } else { codex_auth_file_has_api_key(&ap, api_key) }
                }
            };
            let configured = jstr(root, "model_provider") == Some(pid)
                && (oauth || (pid == MANAGED_AGENT_PROVIDER_ID && jstr(root, "openai_base_url") == Some(exp.as_str())))
                && jstr(root, "model_catalog_json") == Some(CODEX_MODEL_CATALOG_FILE)
                && prov.is_some_and(|p| {
                    p.get("name").and_then(Value::as_str).is_some_and(is_codex_managed_provider_name)
                        && p.get("base_url").and_then(Value::as_str) == Some(exp.as_str())
                        && p.get("experimental_bearer_token").and_then(Value::as_str) == Some(api_key)
                        && p.get("wire_api").and_then(Value::as_str) == Some("responses")
                        && !p.contains_key("env_key")
                })
                && auth_ok
                && root.get("cli_auth_credentials_store").is_none_or(|v| v.as_str() == Some("file"))
                && root.get("forced_login_method").is_none_or(|v| v.as_str() == Some(if oauth { "chatgpt" } else { "api" }))
                && jstr(root, "profile").is_none_or(|p| p.trim().is_empty());
            return Ok((configured, non_empty_trimmed(root.get("model")).map(str::to_string), oauth));
        }
        AgentClient::OpenCode => {
            let Some(f) = first.filter(|f| f.exists) else { return Ok((false, None, false)); };
            let exp = format!("{}/v1", agent_effective_loopback_origin("opencode", port));
            let opts = f.value.pointer(&format!("/provider/{MANAGED_AGENT_PROVIDER_ID}/options"));
            let configured = opts.and_then(|o| jstr(o, "baseURL")) == Some(exp.as_str())
                && opts.and_then(|o| jstr(o, "apiKey")) == Some(api_key);
            let model = non_empty_trimmed(f.value.get("model")).map(|v| v.strip_prefix(&prefix).unwrap_or(v).to_string());
            (configured, model)
        }
        AgentClient::OpenClaw => {
            let Some(f) = first.filter(|f| f.exists) else { return Ok((false, None, false)); };
            let exp = format!("{}/v1", agent_effective_loopback_origin("openclaw", port));
            let prov = f.value.pointer(&format!("/models/providers/{MANAGED_AGENT_PROVIDER_ID}"));
            let configured = prov.and_then(|p| jstr(p, "baseUrl")) == Some(exp.as_str())
                && prov.and_then(|p| jstr(p, "apiKey")) == Some(api_key);
            let model = non_empty_trimmed(f.value.pointer("/agents/defaults/model/primary"))
                .map(|v| v.strip_prefix(&prefix).unwrap_or(v).to_string());
            (configured, model)
        }
        AgentClient::Hermes => {
            let Some(f) = first.filter(|f| f.exists) else { return Ok((false, None, false)); };
            let prov = hermes_managed_provider(&f.value);
            let exp = format!("{}/v1", agent_effective_loopback_origin("hermes", port));
            let configured = prov.and_then(|p| p.get("base_url").or_else(|| p.get("baseUrl"))?.as_str()) == Some(exp.as_str())
                && prov.and_then(|p| p.get("api_key").or_else(|| p.get("apiKey"))?.as_str()) == Some(api_key)
                && jpstr(&f.value, "/model/provider") == Some(MANAGED_AGENT_PROVIDER_ID);
            let model = non_empty_trimmed(f.value.pointer("/model/default").or_else(|| prov.and_then(|p| p.get("model")))).map(str::to_string);
            (configured, model)
        }
        AgentClient::DeepSeekHarness => {
            if parsed.len() < 2 { return Err("Invalid number of DeepSeek Harness configuration paths".into()); }
            let (prov, sel) = extract_deepseek_harness_from_value(&parsed[0].value);
            let sel_prov = sel.and_then(|s| jstr(s, "provider"));
            let model = (sel_prov == Some(DEEPSEEK_HARNESS_PROVIDER_ID))
                .then(|| non_empty_trimmed(sel.and_then(|s| s.get("model"))).map(str::to_string)).flatten();
            let api = prov.and_then(|p| jstr(p, "api"));
            let origin = agent_effective_loopback_origin("deepseek-harness", port);
            let exp = if api == Some("anthropic-messages") { origin } else { format!("{origin}/v1") };
            let published = model.as_deref().is_some_and(|m| {
                prov.and_then(|p| p.get("models")?.as_array())
                    .is_some_and(|ms| ms.iter().any(|e| jstr(e, "id").is_some_and(|id| id.eq_ignore_ascii_case(m))))
            });
            let configured = prov.and_then(|p| jstr(p, "apiKeyEnv")) == Some(DEEPSEEK_HARNESS_CREDENTIAL)
                && matches!(api, Some("openai-completions" | "openai-responses" | "anthropic-messages"))
                && prov.and_then(|p| jstr(p, "baseURL")) == Some(exp.as_str())
                && sel_prov == Some(DEEPSEEK_HARNESS_PROVIDER_ID) && published
                && deepseek_harness_credentials_supported(&parsed[1].value)
                && jpstr(&parsed[1].value, &format!("/refs/{DEEPSEEK_HARNESS_CREDENTIAL}")) == Some(api_key);
            (configured, model)
        }
        AgentClient::ZCode => {
            if parsed.len() != 1 { return Err("Invalid number of ZCode configuration paths".into()); }
            if !parsed[0].exists || parsed[0].value.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
                return Ok((false, None, false));
            }
            let root = &parsed[0].value;
            let prov = root.pointer("/config/providerConfigRules/providerRules").and_then(Value::as_array)
                .and_then(|rs| rs.iter().find(|r| jstr(r, "providerId") == Some(MANAGED_AGENT_PROVIDER_ID)));
            let model = root.pointer("/config/defaultModelSelection")
                .filter(|s| jstr(s, "providerId") == Some(MANAGED_AGENT_PROVIDER_ID))
                .and_then(|s| jstr(s, "modelId")).map(str::to_string);
            let exp_origin = agent_effective_loopback_origin("zcode", port);
            let exp_base = format!("{exp_origin}/v1");
            let configured = model.as_deref().is_some_and(|m| {
                prov.and_then(|p| p.pointer("/config/personalModelIds")?.as_array()).is_some_and(|ms| ms.iter().any(|v| v.as_str() == Some(m)))
            }) && prov.is_some_and(|p| {
                p.get("enabled").and_then(Value::as_bool) == Some(true)
                    && jpstr(p, "/config/group") == Some("standard-personal")
                    && jpstr(p, "/config/access/type") == Some("api-key")
                    && jpstr(p, "/config/access/apiKey") == Some(api_key)
                    && jpstr(p, "/config/api/type") == Some("anthropic-messages")
                    && jpstr(p, "/config/api/baseUrl").is_some_and(|b| { let b = b.trim_end_matches('/'); b == exp_base || b == exp_origin })
            });
            (configured, model)
        }
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => {
            let Some(f) = first else { return Ok((false, None, false)); };
            inspect_copilot_from_value(client, &f.path, &f.value, f.exists, port, api_key)?
        }
        AgentClient::AntigravityCli => {
            if parsed.len() < 2 { return Err("Antigravity CLI configuration path is missing".into()); }
            inspect_antigravity_from_values(&parsed[0].value, &parsed[1].value, port, api_key)
        }
        AgentClient::StepCode => {
            if parsed.len() < 2 { return Err("StepCode configuration path is missing".into()); }
            inspect_stepcode_from_values(&parsed[0].value, &parsed[1].value, port, api_key)?
        }
        AgentClient::WorkBuddy => {
            let Some(f) = first else { return Ok((false, None, false)); };
            inspect_workbuddy_from_value(&f.value, f.exists, port, api_key)?
        }
        AgentClient::KimiCode => {
            let Some(f) = first.filter(|f| f.exists) else { return Ok((false, None, false)); };
            let exp = format!("{}/v1", agent_effective_loopback_origin("kimi-code", port));
            let prov = f.value.pointer(&format!("/providers/{MANAGED_AGENT_PROVIDER_ID}"));
            let sel = non_empty_trimmed(f.value.get("default_model")).filter(|v| v.starts_with(&prefix));
            let entry = sel.and_then(|a| f.value.get("models")?.get(a));
            let model = non_empty_trimmed(entry.and_then(|e| e.get("model"))).map(str::to_string);
            let configured = sel.is_some() && model.is_some()
                && prov.and_then(|p| jstr(p, "type")) == Some("openai")
                && prov.and_then(|p| jstr(p, "base_url")) == Some(exp.as_str())
                && prov.and_then(|p| jstr(p, "api_key")) == Some(api_key)
                && entry.and_then(|e| jstr(e, "provider")) == Some(MANAGED_AGENT_PROVIDER_ID);
            (configured, model)
        }
        AgentClient::GrokBuild => {
            let Some(f) = first.filter(|f| f.exists) else { return Ok((false, None, false)); };
            let exp = format!("{}/v1", agent_effective_loopback_origin("grok-build", port));
            let sel = non_empty_trimmed(f.value.pointer("/models/default")).filter(|v| v.starts_with(&prefix));
            let entry = sel.and_then(|a| f.value.get("model")?.get(a));
            let model = non_empty_trimmed(entry.and_then(|e| e.get("model"))).map(str::to_string);
            let configured = sel.is_some() && model.is_some()
                && entry.and_then(|e| jstr(e, "base_url")) == Some(exp.as_str())
                && entry.and_then(|e| jstr(e, "api_key")) == Some(api_key)
                && entry.and_then(|e| jstr(e, "api_backend")) == Some("chat_completions");
            (configured, model)
        }
        AgentClient::Omp => {
            if parsed.len() < 2 || !parsed[0].exists || !parsed[1].exists { return Ok((false, None, false)); }
            let prov = parsed[0].value.pointer(&format!("/providers/{OMP_AGENT_PROVIDER_ID}"));
            let omp_prefix = format!("{OMP_AGENT_PROVIDER_ID}/");
            let model = non_empty_trimmed(parsed[1].value.pointer("/modelRoles/default"))
                .and_then(|s| s.strip_prefix(&omp_prefix)).map(str::to_string);
            let exp = format!("{}/v1", agent_effective_loopback_origin("omp", port));
            let configured = model.is_some()
                && prov.and_then(|p| jstr(p, "baseUrl")) == Some(exp.as_str())
                && prov.and_then(|p| jstr(p, "apiKey")) == Some(api_key)
                && prov.and_then(|p| jstr(p, "api")).is_some_and(|a| a == OMP_AGENT_API || a == "openai-completions")
                && prov.and_then(|p| jpstr(p, "/discovery/type")) == Some("openai-models-list");
            (configured, model)
        }
    };
    Ok((res.0, res.1, false))
}

pub fn inspect_agent_managed_config(client: AgentClient, paths: &[PathBuf], port: u16, api_key: &str) -> Result<(bool, Option<String>, bool), String> {
    if client == AgentClient::ClaudeDesktop && !client.supported_platform() { return Ok((false, None, false)); }
    if client == AgentClient::WorkBuddy { return inspect_workbuddy_agent_config(&paths[0], port, api_key).map(|(c, m)| (c, m, false)); }
    if matches!(client, AgentClient::CopilotCli | AgentClient::VscodeCopilot) {
        return inspect_copilot_config(client, paths, port, api_key).map(|(c, m)| (c, m, false));
    }
    inspect_agent_managed_config_from_parsed(client, &read_parsed_config_files_lenient(paths)?, port, api_key)
}

pub(crate) fn agent_connection_state(configured: bool, valid: bool, managed: Result<bool, String>) -> &'static str {
    if !valid || managed.is_err() { "invalid" }
    else if configured { "configured" }
    else if managed == Ok(true) { "needs-update" }
    else { "not-configured" }
}

pub(crate) fn agent_has_managed_marker_from_parsed(client: AgentClient, parsed: &[ParsedConfigFile]) -> bool {
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    let first = parsed.first();
    let toml_marker = |root: &Value, p_sec: Option<&str>, m_sec: &str, d_sec: Option<&str>, d_key: &str| {
        let sel = match d_sec { Some(s) => root.get(s).and_then(|o| jstr(o, d_key)), None => jstr(root, d_key) }
            .filter(|m| m.starts_with(&prefix));
        sel.is_some_and(|m| root.get(m_sec).and_then(Value::as_object).is_some_and(|c| c.contains_key(m)))
            && p_sec.is_none_or(|s| root.get(s).and_then(Value::as_object).is_some_and(|p| p.contains_key(MANAGED_AGENT_PROVIDER_ID)))
    };
    match client {
        AgentClient::ClaudeCode => first.is_some_and(|f| f.exists && jpstr(&f.value, "/env/ANTHROPIC_BASE_URL").is_some_and(is_managed_agent_base_url)),
        AgentClient::ClaudeDesktop => parsed.len() >= 4 && {
            let (profile, meta) = (&parsed[2].value, &parsed[3].value);
            jstr(meta, "appliedId") == Some(CLAUDE_DESKTOP_PROFILE_ID)
                || meta.get("entries").and_then(Value::as_array).is_some_and(|es| es.iter().any(|e| jstr(e, "id") == Some(CLAUDE_DESKTOP_PROFILE_ID)))
                || jstr(profile, "inferenceGatewayBaseUrl").is_some_and(is_managed_agent_base_url)
        },
        AgentClient::Codex => first.is_some_and(|f| f.exists && jstr(&f.value, "model_provider") == Some(codex_managed_provider_id_from_value(&f.value))),
        AgentClient::OpenCode => first.is_some_and(|f| f.exists && f.value.pointer(&format!("/provider/{MANAGED_AGENT_PROVIDER_ID}")).is_some() && jstr(&f.value, "model").is_some_and(|m| m.starts_with(&prefix))),
        AgentClient::OpenClaw => first.is_some_and(|f| f.exists && f.value.pointer(&format!("/models/providers/{MANAGED_AGENT_PROVIDER_ID}")).is_some() && jpstr(&f.value, "/agents/defaults/model/primary").is_some_and(|m| m.starts_with(&prefix))),
        AgentClient::Hermes => first.is_some_and(|f| f.exists && hermes_managed_provider(&f.value).is_some() && jpstr(&f.value, "/model/provider") == Some(MANAGED_AGENT_PROVIDER_ID)),
        AgentClient::DeepSeekHarness => parsed.len() >= 2 && {
            let (prov, sel) = extract_deepseek_harness_from_value(&parsed[0].value);
            prov.is_some() || sel.and_then(|s| jstr(s, "provider")) == Some(DEEPSEEK_HARNESS_PROVIDER_ID)
                || parsed[1].value.pointer(&format!("/refs/{DEEPSEEK_HARNESS_CREDENTIAL}")).is_some()
                || parsed[1].value.get(DEEPSEEK_HARNESS_CREDENTIAL).is_some()
        },
        AgentClient::WorkBuddy => first.is_some_and(|f| f.exists && workbuddy_has_managed_marker_in_value(&f.value)),
        AgentClient::StepCode => parsed.get(1).is_some_and(|f| stepcode_has_managed_provider_in_value(&f.value)),
        AgentClient::AntigravityCli => parsed.get(1).is_some_and(|f| antigravity_has_marker_in_value(&f.value)),
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => first.is_some_and(|f| copilot_has_marker_in_value(client, &f.value, f.exists)),
        AgentClient::ZCode => first.is_some_and(|f| {
            f.exists && jpstr(&f.value, "/config/defaultModelSelection/providerId") == Some(MANAGED_AGENT_PROVIDER_ID)
                && f.value.pointer("/config/providerConfigRules/providerRules").and_then(Value::as_array)
                    .is_some_and(|rs| rs.iter().any(|r| jstr(r, "providerId") == Some(MANAGED_AGENT_PROVIDER_ID)))
        }),
        AgentClient::KimiCode => first.is_some_and(|f| f.exists && toml_marker(&f.value, Some("providers"), "models", None, "default_model")),
        AgentClient::GrokBuild => first.is_some_and(|f| f.exists && toml_marker(&f.value, None, "model", Some("models"), "default")),
        AgentClient::Omp => first.is_some_and(|f| f.exists && f.value.pointer(&format!("/providers/{OMP_AGENT_PROVIDER_ID}")).is_some()),
    }
}

pub(crate) fn agent_has_connection_evidence_from_parsed(client: AgentClient, parsed: &[ParsedConfigFile]) -> bool {
    if agent_has_managed_marker_from_parsed(client, parsed) { return true; }
    let prefix = format!("{MANAGED_AGENT_PROVIDER_ID}/");
    parsed.iter().filter(|f| f.exists).any(|f| {
        let v = &f.value;
        (client != AgentClient::Codex && ["/provider/cpa-gui", "/model_providers/cpa-gui", "/providers/cpa-gui", "/models/providers/cpa-gui"].iter().any(|p| v.pointer(p).is_some()))
            || ["/model_provider", "/model", "/model/main", "/model/provider", "/default_model", "/models/default", "/agents/defaults/model/primary"]
                .iter().filter_map(|p| jpstr(v, p)).any(|m| m == MANAGED_AGENT_PROVIDER_ID || m.starts_with(&prefix))
            || (client == AgentClient::Codex && jstr(v, "model_catalog_json") == Some(CODEX_MODEL_CATALOG_FILE))
            || (client == AgentClient::Hermes && v.get("custom_providers").and_then(Value::as_array).is_some_and(|ps| ps.iter().any(|i| jstr(i, "name") == Some(MANAGED_AGENT_PROVIDER_ID))))
    })
}

pub(crate) fn agent_has_connection_evidence(client: AgentClient, paths: &[PathBuf]) -> Result<bool, String> {
    if agent_has_managed_marker(client, paths)? { return Ok(true); }
    let parsed = parse_config_files(&config_images(paths)?)?;
    Ok(agent_has_connection_evidence_from_parsed(client, &parsed))
}

pub fn agent_has_managed_marker(client: AgentClient, paths: &[PathBuf]) -> Result<bool, String> {
    match client {
        AgentClient::WorkBuddy => workbuddy_has_managed_marker(&paths[0]),
        AgentClient::CopilotCli | AgentClient::VscodeCopilot => copilot_has_marker(client, paths),
        AgentClient::AntigravityCli => antigravity_has_marker(client, paths),
        AgentClient::DeepSeekHarness if paths.len() != 2 => Err("Invalid number of DeepSeek Harness configuration paths".into()),
        _ => Ok(agent_has_managed_marker_from_parsed(client, &read_parsed_config_files_lenient(paths)?)),
    }
}

pub(crate) fn is_managed_agent_base_url(value: &str) -> bool {
    let v = value.trim().to_ascii_lowercase();
    if ["http://127.0.0.1:", "http://localhost:", "https://127.0.0.1:", "https://localhost:"].iter().any(|p| v.starts_with(p)) {
        return true;
    }
    #[cfg(not(test))]
    if let Ok(settings) = read_installed_core_config_settings() {
        let host = core_connect_host(&settings.host);
        let host = if host.contains(':') { format!("[{host}]") } else { host };
        return v.starts_with(&format!("http://{host}:")) || v.starts_with(&format!("https://{host}:"));
    }
    false
}

// ── Desktop application finders & version readers ──────────────────────────

#[cfg(target_os = "windows")]
fn windows_local_and_program_files(home: &Path) -> (PathBuf, Vec<PathBuf>) {
    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| home.join("AppData/Local"));
    let pfs = ["ProgramFiles", "ProgramFiles(x86)"].into_iter()
        .filter_map(env::var_os).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).collect();
    (local, pfs)
}

pub fn find_codex_app_installation(home: &Path) -> Option<DesktopAppTarget> {
    #[cfg(target_os = "macos")]
    {
        [PathBuf::from("/Applications"), home.join("Applications")].into_iter()
            .flat_map(|d| ["ChatGPT.app", "Codex.app", "OpenAI Codex.app", "OpenAI.Codex.app"].into_iter().map(move |n| d.join(n)))
            .find(|p| p.is_dir()).map(DesktopAppTarget::Application)
    }
    #[cfg(target_os = "windows")]
    { find_windows_codex_app_installation(home) }
    #[cfg(target_os = "linux")]
    {
        let direct: Vec<PathBuf> = [
            "/usr/bin/chatgpt", "/usr/bin/codex-desktop", "/usr/lib/chatgpt/codex-launcher", "/usr/lib/chatgpt/ChatGPT",
            "/opt/ChatGPT/ChatGPT", "/opt/chatgpt/ChatGPT", "/opt/chatgpt/chatgpt", "/opt/Codex/Codex",
            "/opt/codex-desktop/codex-desktop", "/usr/lib/codex-desktop/codex-desktop",
        ].into_iter().map(PathBuf::from).collect();
        find_linux_desktop_for_home(home, &LINUX_CODEX_DESKTOP_SPEC, &[], &direct, is_linux_codex_desktop_executable)
            .map(DesktopAppTarget::Application)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    { let _ = home; None }
}

pub fn find_opencode_desktop_application(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    { [PathBuf::from("/Applications/OpenCode.app"), home.join("Applications/OpenCode.app")].into_iter().find(|p| p.is_dir()) }
    #[cfg(target_os = "windows")]
    {
        let (local, pfs) = windows_local_and_program_files(home);
        find_windows_opencode_desktop_application_in_roots(&local, &pfs)
    }
    #[cfg(target_os = "linux")]
    { find_linux_desktop_for_home(home, &LINUX_OPENCODE_SPEC, &["/opt/OpenCode", "/opt/opencode-desktop"], &[], Path::is_file) }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    { let _ = home; None }
}

#[cfg(target_os = "windows")]
pub(crate) fn find_windows_opencode_desktop_application_in_roots(local: &Path, pfs: &[PathBuf]) -> Option<PathBuf> {
    [
        "Programs/@opencode-aidesktop/OpenCode.exe", "Programs/OpenCode/OpenCode.exe",
        "Programs/opencode/OpenCode.exe", "OpenCode/OpenCode.exe", "opencode/OpenCode.exe",
    ].into_iter().map(|r| local.join(r))
        .chain(pfs.iter().flat_map(|r| ["@opencode-aidesktop/OpenCode.exe", "OpenCode/OpenCode.exe", "opencode/OpenCode.exe"].into_iter().map(move |s| r.join(s))))
        .find(|p| p.is_file())
}

#[cfg(test)]
pub(crate) fn find_linux_opencode_desktop_application_in_roots(
    home: &Path, exec_dirs: &[PathBuf], data_dirs: &[PathBuf], appimage_dirs: &[PathBuf],
) -> Option<PathBuf> {
    find_linux_desktop_spec_in_roots(home, exec_dirs, &LINUX_OPENCODE_SPEC, &[], data_dirs, appimage_dirs, Path::is_file)
}

pub(crate) fn tokenize_linux_desktop_exec(value: &str) -> Vec<String> {
    let (mut tokens, mut cur, mut quote, mut esc) = (Vec::new(), String::new(), None, false);
    for ch in value.chars() {
        if esc { cur.push(ch); esc = false; }
        else if ch == '\\' { esc = true; }
        else if let Some(d) = quote { if ch == d { quote = None; } else { cur.push(ch); } }
        else if ch == '"' || ch == '\'' { quote = Some(ch); }
        else if ch.is_whitespace() { if !cur.is_empty() { tokens.push(std::mem::take(&mut cur)); } }
        else { cur.push(ch); }
    }
    if esc { cur.push('\\'); }
    if !cur.is_empty() { tokens.push(cur); }
    tokens
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn resolve_linux_desktop_command(home: &Path, exec_dirs: &[PathBuf], command: &str) -> Option<PathBuf> {
    let cand = command.strip_prefix("~/").map_or_else(|| PathBuf::from(command), |r| home.join(r));
    if cand.is_absolute() || command.contains('/') { return cand.is_file().then_some(cand); }
    exec_dirs.iter().map(|d| d.join(&cand)).find(|p| p.is_file())
}

#[cfg(test)]
pub(crate) fn is_opencode_desktop_appimage(path: &Path) -> bool { LINUX_OPENCODE_SPEC.matches_appimage(path) }

pub(crate) fn read_opencode_desktop_version(application: &Path) -> Option<String> {
    #[cfg(target_os = "windows")] { read_windows_executable_version(application) }
    #[cfg(target_os = "macos")] { read_macos_app_version(application) }
    #[cfg(target_os = "linux")] {
        read_linux_desktop_metadata_version(application, &["opencode"], &["opencode", "opencode-desktop", "opencode-ai-desktop", "opencode-aidesktop"])
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))] { let _ = application; None }
}

#[cfg(test)]
pub(crate) fn linux_opencode_desktop_version_from_path(app: &Path) -> Option<String> { linux_desktop_version_from_path(app, &["opencode"]) }

#[cfg(test)]
pub(crate) fn read_claude_desktop_version(home: &Path) -> Option<String> { read_claude_desktop_version_with_executable(home, None) }

pub(crate) fn read_claude_desktop_version_with_executable(home: &Path, executable: Option<&Path>) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        let read_exe = |p: &Path| read_windows_executable_version(p).or_else(|| extract_windows_squirrel_claude_version(p));
        read_windows_claude_desktop_store_version().or_else(|| executable.and_then(read_exe).or_else(|| find_claude_desktop_executable(home).and_then(|p| read_exe(&p))))
    }
    #[cfg(target_os = "macos")]
    {
        let path = executable.map(Path::to_path_buf).or_else(|| find_claude_desktop_executable(home))?;
        read_macos_app_version(path.ancestors().find(|c| c.extension().and_then(|v| v.to_str()) == Some("app"))?)
    }
    #[cfg(target_os = "linux")]
    {
        let path = executable.map(Path::to_path_buf).or_else(|| find_claude_desktop_executable(home))?;
        read_linux_desktop_metadata_version(&path, &["claude"], &["claude-desktop", "claude-desktop-native", "claude-desktop-bin"])
            .or_else(|| (!is_linux_electron_gui_binary(&path)).then(|| read_agent_version(&path, home)).flatten())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))] { let _ = (home, executable); None }
}

pub(crate) fn read_codex_app_installation_version(installation: &DesktopAppTarget, _home: &Path) -> Option<String> {
    #[cfg(target_os = "windows")]
    match installation {
        DesktopAppTarget::WindowsAppId(id) => read_windows_codex_store_version(id),
        DesktopAppTarget::Application(p) => read_windows_codex_desktop_version(p),
    }
    #[cfg(target_os = "macos")] { let DesktopAppTarget::Application(p) = installation; read_macos_app_version(p) }
    #[cfg(target_os = "linux")] { let DesktopAppTarget::Application(p) = installation; read_linux_codex_desktop_version(p) }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))] { let _ = installation; None }
}

pub(crate) fn read_desktop_executable_version(executable: &Path) -> Option<String> {
    #[cfg(target_os = "windows")] { read_windows_executable_version(executable) }
    #[cfg(target_os = "macos")] {
        read_macos_app_version(executable.ancestors().find(|p| p.extension().and_then(|v| v.to_str()) == Some("app"))?)
    }
    #[cfg(target_os = "linux")] { read_linux_desktop_metadata_version(executable, &["zcode", "workbuddy", "stepcode"], &[]) }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))] { let _ = executable; None }
}

pub fn find_zcode_desktop_executable(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let (local, pfs) = windows_local_and_program_files(home);
        [local.join("Programs/ZCode/ZCode.exe"), local.join("ZCode/ZCode.exe")].into_iter()
            .chain(pfs.into_iter().map(|r| r.join("ZCode/ZCode.exe")))
            .find(|p| p.is_file())
            .or_else(|| find_named_agent_executable(home, &["zcode"]))
            .or_else(find_windows_registered_zcode_executable)
    }
    #[cfg(target_os = "macos")]
    {
        [PathBuf::from("/Applications/ZCode.app/Contents/MacOS/ZCode"), home.join("Applications/ZCode.app/Contents/MacOS/ZCode")]
            .into_iter().find(|p| p.is_file()).or_else(|| find_named_agent_executable(home, &["zcode"]))
    }
    #[cfg(target_os = "linux")]
    {
        let direct = [PathBuf::from("/opt/ZCode/zcode"), PathBuf::from("/opt/ZCode/ZCode"), PathBuf::from("/opt/zcode/zcode")];
        find_linux_desktop_for_home(home, &LINUX_ZCODE_SPEC, &[], &direct, Path::is_file)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    { find_named_agent_executable(home, &["zcode"]) }
}

#[cfg(target_os = "macos")]
pub(crate) fn read_macos_plist_string(info_plist: &Path, key: &str) -> Option<String> {
    let mut cmd = Command::new("/usr/bin/plutil");
    cmd.args(["-extract", key, "raw", "-o", "-"]).arg(info_plist);
    let out = command_output_with_timeout(&mut cmd, AGENT_VERSION_PROBE_TIMEOUT).ok()??;
    if !out.status.success() { return None; }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(target_os = "macos")]
pub(crate) fn read_macos_app_version(application: &Path) -> Option<String> {
    let plist = application.join("Contents/Info.plist");
    ["CFBundleShortVersionString", "CFBundleVersion"].into_iter()
        .find_map(|k| read_macos_plist_string(&plist, k).and_then(|v| normalize_detected_agent_version(&v)))
}

#[cfg(target_os = "windows")]
pub(crate) fn find_windows_codex_app_installation(home: &Path) -> Option<DesktopAppTarget> {
    find_windows_codex_app_executable(home).map(DesktopAppTarget::Application)
        .or_else(find_windows_registered_codex_app_installation)
        .or_else(|| find_windows_codex_app_id_via_registry().map(DesktopAppTarget::WindowsAppId))
}

#[cfg(target_os = "windows")]
pub(crate) fn read_windows_codex_store_version(app_id: &str) -> Option<String> {
    find_windows_codex_store_executable(app_id).and_then(|p| read_windows_codex_desktop_version(&p))
}

#[cfg(target_os = "windows")]
pub(crate) fn read_windows_codex_desktop_version(executable: &Path) -> Option<String> {
    let res = executable.parent()?.join("resources");
    let (owl_ini, asar) = (res.join("owl-app.ini"), res.join("app.asar"));
    fs::read_to_string(&owl_ini).ok().and_then(|c| parse_codex_owl_app_version(&c))
        .or_else(|| read_codex_asar_version(&asar))
        .or_else(|| (!(owl_ini.exists() || asar.exists() || res.join("owl-electron-app.json").exists()))
            .then(|| read_windows_executable_version(executable)).flatten())
}

#[cfg(any(target_os = "windows", target_os = "linux", test))]
pub(crate) fn parse_codex_owl_app_version(content: &str) -> Option<String> {
    let mut in_owl = false;
    for line in content.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') { in_owl = line.eq_ignore_ascii_case("[Owl]"); }
        else if in_owl {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case("AppVersion") { return normalize_detected_agent_version(v); }
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub(crate) fn read_codex_asar_version(path: &Path) -> Option<String> { read_electron_asar_version(path) }

#[cfg(any(target_os = "windows", target_os = "linux", test))]
pub(crate) fn read_electron_asar_version(path: &Path) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    let mut file = fs::File::open(path).ok()?;
    let mut prefix = [0_u8; 16];
    file.read_exact(&mut prefix).ok()?;
    let word = |off| u32::from_le_bytes(prefix[off..off + 4].try_into().unwrap()) as u64;
    let (header_size, json_size) = (word(4), word(12));
    if word(0) != 4 || !(8..=16 * 1024 * 1024).contains(&header_size) || word(8) != header_size - 4 || json_size > header_size - 8 {
        return None;
    }
    let mut header = vec![0; json_size as usize];
    file.read_exact(&mut header).ok()?;
    let header: Value = serde_json::from_slice(&header).ok()?;
    let entry = header.get("files")?.get("package.json")?;
    if entry.get("unpacked").and_then(Value::as_bool) == Some(true) { return None; }
    let size = entry.get("size")?.as_u64().filter(|&s| s <= 1024 * 1024)?;
    let offset = entry.get("offset")?.as_str()?.parse::<u64>().ok()?;
    let pos = (8 + header_size).checked_add(offset)?;
    if pos.checked_add(size)? > file.metadata().ok()?.len() { return None; }
    file.seek(SeekFrom::Start(pos)).ok()?;
    let mut pkg = vec![0; size as usize];
    file.read_exact(&mut pkg).ok()?;
    normalize_detected_agent_version(serde_json::from_slice::<Value>(&pkg).ok()?.get("version")?.as_str()?)
}

#[cfg(target_os = "windows")]
pub(crate) fn find_windows_codex_app_executable(home: &Path) -> Option<PathBuf> {
    let (local, pfs) = windows_local_and_program_files(home);
    [
        "Programs/OpenAI/ChatGPT/ChatGPT.exe", "Programs/ChatGPT/ChatGPT.exe", "OpenAI/ChatGPT/ChatGPT.exe",
        "OpenAI/Codex/Codex.exe", "Programs/OpenAI/Codex/Codex.exe", "Programs/Codex/Codex.exe",
        "Microsoft/WindowsApps/ChatGPT.exe",
    ].into_iter().map(|r| local.join(r))
        .chain(pfs.into_iter().flat_map(|r| [
            "OpenAI/ChatGPT/ChatGPT.exe", "ChatGPT/ChatGPT.exe", "OpenAI/Codex/Codex.exe", "Codex/Codex.exe",
        ].into_iter().map(move |s| r.join(s))))
        .find(|p| p.is_file())
}

// ── CLI candidate resolution & executable search ───────────────────────────

pub(crate) fn deduplicate_executable_candidates(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let (mut seen, mut unique) = (HashSet::new(), Vec::new());
    for cand in candidates {
        let id = fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
        if seen.insert(id) { unique.push(cand); }
    }
    unique
}

pub(crate) fn resolve_cli_executable_and_version(candidates: Vec<PathBuf>, home: &Path) -> (Option<PathBuf>, Option<String>) {
    let unique = deduplicate_executable_candidates(candidates);
    let Some(first) = unique.first().cloned() else { return (None, None); };
    for cand in unique.into_iter().take(MAX_CLI_PROBE_CANDIDATES) {
        if let Some(v) = read_agent_version(&cand, home) { return (Some(cand), Some(v)); }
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
        _ => find_all_named_agent_executables_in_directories(&agent_executable_directories(home), client.executable_names()),
    }
}

pub fn find_agent_executable(client: AgentClient, home: &Path) -> Option<PathBuf> {
    match client {
        AgentClient::ClaudeCode => find_claude_code_executable(home),
        AgentClient::CopilotCli => detect_copilot_cli(home, None).map(|(p, _)| p),
        AgentClient::VscodeCopilot => find_vscode_executable(home),
        AgentClient::AntigravityCli => find_antigravity_cli(home),
        AgentClient::ClaudeDesktop => find_claude_desktop_executable(home),
        AgentClient::ZCode => find_zcode_desktop_executable(home),
        AgentClient::StepCode => find_stepcode_desktop_executable(home),
        AgentClient::WorkBuddy => find_workbuddy_desktop_executable(home),
        AgentClient::Hermes => find_hermes_candidates(home).into_iter().next(),
        AgentClient::KimiCode => find_kimi_code_executable(home),
        AgentClient::GrokBuild => find_grok_build_executable(home),
        AgentClient::Omp => find_omp_executable(home),
        AgentClient::OpenCode => find_opencode_executable(home),
        AgentClient::Codex => find_codex_executable(home),
        AgentClient::DeepSeekHarness => find_deepseek_harness_executable(home),
        _ => find_named_agent_executable(home, client.executable_names()),
    }
}

pub(crate) fn claude_code_local_directories(home: &Path) -> Vec<PathBuf> {
    vec![home.join(".claude/local"), home.join(".claude/local/node_modules/.bin")]
}

pub(crate) fn find_claude_code_candidates(home: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    dirs.push(agent_configuration_environment("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local")).join("Programs/claude"));
    extend_unique_paths(&mut dirs, agent_executable_directories(home));
    extend_unique_paths(&mut dirs, claude_code_local_directories(home));
    deduplicate_executable_candidates(find_all_named_agent_executables_in_directories(&dirs, &["claude"]))
}
pub(crate) fn find_claude_code_executable(home: &Path) -> Option<PathBuf> { find_claude_code_candidates(home).into_iter().next() }

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_pathext_prefers_cmd_over_exe(pathext: Option<&str>) -> bool {
    let Some(pe) = pathext else { return false };
    let pos = |ext: &str| pe.split(';').map(str::trim).position(|e| e.eq_ignore_ascii_case(ext));
    match (pos(".cmd"), pos(".exe")) { (Some(c), Some(e)) => c < e, (Some(_), None) => true, _ => false }
}

pub(crate) fn hermes_managed_directories(home: &Path) -> Vec<PathBuf> {
    let h = hermes_home(home);
    let venv = if cfg!(target_os = "windows") { "Scripts" } else { "bin" };
    let mut dirs = Vec::new();
    extend_unique_paths(&mut dirs, [
        h.join("bin"), h.join("hermes-agent/venv").join(venv), h.join("venv").join(venv),
        home.join(".local/pipx/venvs/hermes-agent").join(venv),
    ]);
    dirs
}

pub(crate) fn find_hermes_candidates(home: &Path) -> Vec<PathBuf> {
    let mut dirs = agent_executable_directories(home);
    extend_unique_paths(&mut dirs, hermes_managed_directories(home));
    #[cfg(target_os = "windows")]
    let candidates = {
        let exts = if windows_pathext_prefers_cmd_over_exe(env::var("PATHEXT").ok().as_deref()) {
            ["cmd", "exe", "bat", "com"]
        } else { ["exe", "cmd", "bat", "com"] };
        let mut res = Vec::new();
        for dir in &dirs {
            for ext in exts {
                let cand = dir.join(format!("hermes.{ext}"));
                if agent_cli_executable(&cand) && !res.contains(&cand) { res.push(cand); }
            }
        }
        res
    };
    #[cfg(not(target_os = "windows"))]
    let candidates = find_all_named_agent_executables_in_directories(&dirs, &["hermes"]);
    deduplicate_executable_candidates(candidates)
}

pub(crate) fn find_vscode_executable(home: &Path) -> Option<PathBuf> {
    find_named_agent_executable(home, &["code", "code-insiders"]).or_else(|| {
        #[cfg(target_os = "macos")]
        {
            [
                PathBuf::from("/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"),
                home.join("Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"),
                PathBuf::from("/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code"),
                home.join("Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code"),
            ].into_iter().find(|p| p.is_file())
        }
        #[cfg(target_os = "windows")]
        {
            let local = agent_configuration_environment("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
            let mut roots = vec![local.join("Programs")];
            for v in ["ProgramFiles", "ProgramFiles(x86)"] { if let Some(r) = agent_configuration_environment(v) { roots.push(r); } }
            roots.into_iter().flat_map(|r| [
                "Microsoft VS Code/bin/code.cmd", "Microsoft VS Code/Code.exe",
                "Microsoft VS Code Insiders/bin/code-insiders.cmd", "Microsoft VS Code Insiders/Code - Insiders.exe",
            ].into_iter().map(move |s| r.join(s))).find(|p| p.is_file())
        }
        #[cfg(target_os = "linux")]
        {
            [
                PathBuf::from("/usr/share/code/bin/code"), PathBuf::from("/usr/share/code/code"),
                PathBuf::from("/usr/lib/code/code"), PathBuf::from("/opt/visual-studio-code/bin/code"),
                PathBuf::from("/snap/code/current/usr/share/code/bin/code"), PathBuf::from("/snap/bin/code"),
                PathBuf::from("/usr/share/code-insiders/bin/code-insiders"), PathBuf::from("/usr/share/code-insiders/code-insiders"),
                PathBuf::from("/snap/code-insiders/current/usr/share/code-insiders/bin/code-insiders"),
                PathBuf::from("/snap/bin/code-insiders"), home.join(".local/share/flatpak/exports/bin/com.visualstudio.code"),
                PathBuf::from("/var/lib/flatpak/exports/bin/com.visualstudio.code"),
            ].into_iter().find(|p| p.is_file())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))] { let _ = home; None }
    })
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn resolve_windows_opencode_executable(path: &Path) -> Option<PathBuf> {
    if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("opencode.exe")) {
        if let Some(parent) = path.parent() {
            for sidecar in [parent.join("opencode-cli.exe"), parent.join("resources/opencode-cli.exe")] {
                if sidecar.is_file() { return Some(sidecar); }
            }
            if parent.join("resources/app.asar").is_file() { return None; }
        }
    }
    Some(path.to_path_buf())
}

pub(crate) fn opencode_managed_directories_from_environment(home: &Path, install_dir: Option<&Path>, xdg_bin_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for p in [install_dir, xdg_bin_dir].into_iter().flatten() { push_unique_path(&mut dirs, p.to_path_buf()); }
    push_unique_path(&mut dirs, home.join(".opencode/bin"));
    dirs
}

fn resolve_platform_opencode_candidates(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")] { candidates.into_iter().filter_map(|p| resolve_windows_opencode_executable(&p)).collect() }
    #[cfg(target_os = "linux")] { candidates.into_iter().filter_map(|p| resolve_linux_opencode_executable(&p)).collect() }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))] { candidates }
}

pub(crate) fn find_opencode_candidates(home: &Path) -> Vec<PathBuf> {
    let dirs = agent_executable_directories(home);
    let mut res = resolve_platform_opencode_candidates(find_all_named_agent_executables_in_directories(&dirs, &["opencode"]));
    let install_dir = agent_lookup_environment_path("OPENCODE_INSTALL_DIR").map(|p| expand_home_relative_path(home, &p));
    let xdg_bin = agent_lookup_environment_path("XDG_BIN_DIR").map(|p| expand_home_relative_path(home, &p));
    let mut managed = opencode_managed_directories_from_environment(home, install_dir.as_deref(), xdg_bin.as_deref());
    let home_bin = home.join("bin");
    if !managed.contains(&home_bin) { let at = managed.len().saturating_sub(1); managed.insert(at, home_bin); }
    res.extend(resolve_platform_opencode_candidates(find_all_named_agent_executables_in_directories(&managed, &["opencode"])));
    #[cfg(target_os = "macos")]
    for b in [PathBuf::from("/Applications/OpenCode.app/Contents/MacOS/opencode-cli"), home.join("Applications/OpenCode.app/Contents/MacOS/opencode-cli")] {
        if agent_cli_executable(&b) { res.push(b); }
    }
    res.extend(resolve_platform_opencode_candidates(find_all_named_agent_executables_in_directories(&dirs, &["opencode-cli"])));
    deduplicate_executable_candidates(res)
}
pub(crate) fn find_opencode_executable(home: &Path) -> Option<PathBuf> { find_opencode_candidates(home).into_iter().next() }

pub(crate) fn find_deepseek_harness_candidates(home: &Path) -> Vec<PathBuf> {
    let mut res = find_all_named_agent_executables_in_directories(&agent_executable_directories(home), &["dsh"]);
    res.extend(find_all_named_agent_executables_in_directories(&[deepseek_harness_home(home).join("bin"), home.join(".dsh/bin")], &["dsh"]));
    #[cfg(target_os = "macos")]
    if let Some(b) = find_deepseek_harness_managed_executable_in_roots(home, &[home.join("Applications"), PathBuf::from("/Applications")]) { res.push(b); }
    #[cfg(target_os = "linux")]
    if let Some(desktop) = find_deepseek_harness_desktop_application(home) {
        for root in linux_desktop_installation_roots(&desktop) {
            for rel in ["resources/runtime/cli/bin/dsh", "resources/app.asar.unpacked/runtime/cli/bin/dsh"] {
                let c = root.join(rel);
                if agent_cli_executable(&c) { res.push(c); }
            }
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(root) = find_deepseek_harness_desktop_application(home).and_then(|d| d.parent().map(Path::to_path_buf)) {
        res.extend(find_all_named_agent_executables_in_directories(&[
            root.join("resources/runtime/cli/bin"), root.join("resources/app.asar.unpacked/runtime/cli/bin"),
        ], &["dsh"]));
    }
    deduplicate_executable_candidates(res)
}
pub(crate) fn find_deepseek_harness_executable(home: &Path) -> Option<PathBuf> { find_deepseek_harness_candidates(home).into_iter().next() }

#[cfg(target_os = "macos")]
pub(crate) fn find_deepseek_harness_managed_executable_in_roots(home: &Path, app_roots: &[PathBuf]) -> Option<PathBuf> {
    [deepseek_harness_home(home).join("bin/dsh"), home.join(".dsh/bin/dsh")].into_iter()
        .chain(app_roots.iter().map(|r| r.join("DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh")))
        .find(|p| agent_cli_executable(p))
}

pub(crate) fn kimi_managed_directories_from_environment(home: &Path, install_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = install_dir.filter(|p| !p.as_os_str().is_empty()) { dirs.push(d.join("bin")); }
    push_unique_path(&mut dirs, kimi_code_home(home).join("bin"));
    dirs
}
pub(crate) fn find_kimi_code_candidates(home: &Path) -> Vec<PathBuf> {
    let inst = agent_lookup_environment_path("KIMI_INSTALL_DIR").map(|p| expand_home_relative_path(home, &p));
    let mut dirs = kimi_managed_directories_from_environment(home, inst.as_deref());
    extend_unique_paths(&mut dirs, agent_executable_directories(home));
    deduplicate_executable_candidates(find_all_named_agent_executables_in_directories(&dirs, &["kimi"]))
}
pub(crate) fn find_kimi_code_executable(home: &Path) -> Option<PathBuf> { find_kimi_code_candidates(home).into_iter().next() }

pub(crate) fn grok_managed_directories_from_environment(home: &Path, bin_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = bin_dir.filter(|p| !p.as_os_str().is_empty()) { dirs.push(d.to_path_buf()); }
    push_unique_path(&mut dirs, grok_build_home(home).join("bin"));
    dirs
}
pub(crate) fn find_grok_build_candidates(home: &Path) -> Vec<PathBuf> {
    let bin = agent_lookup_environment_path("GROK_BIN_DIR").map(|p| expand_home_relative_path(home, &p));
    let mut dirs = grok_managed_directories_from_environment(home, bin.as_deref());
    extend_unique_paths(&mut dirs, agent_executable_directories(home));
    deduplicate_executable_candidates(find_all_named_agent_executables_in_directories(&dirs, &["grok"]))
}
pub(crate) fn find_grok_build_executable(home: &Path) -> Option<PathBuf> { find_grok_build_candidates(home).into_iter().next() }

pub(crate) fn find_omp_candidates(home: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(bun) = agent_lookup_environment_path("BUN_INSTALL") {
        push_unique_path(&mut dirs, expand_home_relative_path(home, &bun).join("bin"));
    }
    push_unique_path(&mut dirs, home.join(".bun/bin"));
    extend_unique_paths(&mut dirs, agent_executable_directories(home));
    deduplicate_executable_candidates(find_all_named_agent_executables_in_directories(&dirs, &["omp"]))
}
pub(crate) fn find_omp_executable(home: &Path) -> Option<PathBuf> { find_omp_candidates(home).into_iter().next() }

#[cfg(any(target_os = "windows", test))]
pub(crate) fn is_foreign_pip_pi_launcher(path: &Path) -> bool {
    path.to_string_lossy().replace('\\', "/").to_ascii_lowercase().ends_with("/scripts/pi.exe")
}

#[cfg(any(unix, test))]
pub(crate) fn is_foreign_unix_pip_pi_launcher(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else { return false };
    let mut buf = [0u8; 512];
    let Ok(n) = f.read(&mut buf) else { return false };
    let header = String::from_utf8_lossy(&buf[..n]);
    header.lines().next().is_some_and(|l| l.starts_with("#!") && l.to_ascii_lowercase().contains("python"))
        && ["from pi", "import pi", "load_entry_point('pi'", "load_entry_point(\"pi\""].iter().any(|m| header.contains(m))
}

pub(crate) fn find_pi_executable_candidates(home: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![pi_agent_directory(home).join("bin")];
    push_unique_path(&mut dirs, home.join(".pi/agent/bin"));
    extend_unique_paths(&mut dirs, agent_executable_directories(home));
    let filtered = find_all_named_agent_executables_in_directories(&dirs, &["pi"]).into_iter().filter(|p| {
        #[cfg(target_os = "windows")] if is_foreign_pip_pi_launcher(p) { return false; }
        #[cfg(unix)] if is_foreign_unix_pip_pi_launcher(p) { return false; }
        let _ = p;
        true
    }).collect();
    deduplicate_executable_candidates(filtered)
}
pub fn find_pi_executable(home: &Path) -> Option<PathBuf> { find_pi_executable_candidates(home).into_iter().next() }

pub(crate) fn find_named_agent_executable(home: &Path, names: &[&str]) -> Option<PathBuf> {
    find_named_agent_executable_in_directories(&agent_executable_directories(home), names)
}

pub(crate) fn agent_cli_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else { return false };
    if !meta.is_file() { return false; }
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; meta.permissions().mode() & 0o111 != 0 }
    #[cfg(target_os = "windows")] {
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["exe", "cmd", "bat", "com"].iter().any(|x| e.eq_ignore_ascii_case(x)))
    }
    #[cfg(not(any(unix, target_os = "windows")))] true
}

fn dir_name_candidates<'a>(dir: &'a Path, name: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    #[cfg(target_os = "windows")]
    { ["exe", "cmd", "bat", "com"].into_iter().map(move |ext| dir.join(format!("{name}.{ext}"))) }
    #[cfg(not(target_os = "windows"))]
    { std::iter::once(dir.join(name)) }
}

pub fn find_named_agent_executable_in_directories(directories: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    for dir in directories {
        for name in names {
            if let Some(found) = dir_name_candidates(dir, name).find(|c| agent_cli_executable(c)) {
                return Some(found);
            }
        }
    }
    None
}

pub(crate) fn find_all_named_agent_executables_in_directories(directories: &[PathBuf], names: &[&str]) -> Vec<PathBuf> {
    let mut res = Vec::new();
    for dir in directories {
        for name in names {
            for cand in dir_name_candidates(dir, name) {
                if agent_cli_executable(&cand) && !res.contains(&cand) { res.push(cand); }
            }
        }
    }
    res
}

pub(crate) fn find_codex_executable(home: &Path) -> Option<PathBuf> {
    resolve_codex_cli(home, None).ok().flatten().map(|r| r.path)
}

#[derive(Debug)]
pub struct ResolvedCodexCli { pub path: PathBuf, pub version: String }

pub fn resolve_codex_cli(home: &Path, executable_override: Option<&Path>) -> Result<Option<ResolvedCodexCli>, String> {
    let env_override = env::var_os("CODEX_CLI_PATH").filter(|p| !p.to_string_lossy().trim().is_empty()).map(PathBuf::from)
        .or_else(|| agent_lookup_environment_path("CODEX_CLI_PATH"))
        .map(|p| expand_home_relative_path(home, &p));
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut dirs = agent_executable_directories(home);
    #[cfg(target_os = "windows")]
    push_unique_path(&mut dirs, agent_configuration_environment("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local")).join("Programs/OpenAI/Codex/bin"));
    resolve_codex_cli_in_directories(home, executable_override, env_override.as_deref(), &dirs)
}

pub fn resolve_codex_cli_in_directories(
    home: &Path, executable_override: Option<&Path>, environment_override: Option<&Path>, directories: &[PathBuf],
) -> Result<Option<ResolvedCodexCli>, String> {
    let validate = |path: PathBuf| {
        let path = if path.is_absolute() { path } else { env::current_dir().ok()?.join(path) };
        if !agent_cli_executable(&path) { return None; }
        let version = read_agent_version_with_process_group(&path, home, true)?;
        Some(ResolvedCodexCli { path, version })
    };
    if let Some(p) = executable_override.or(environment_override) {
        return validate(p.to_path_buf()).map(Some).ok_or_else(|| {
            format!("Codex CLI at {} could not be executed or did not return a version. Check the configured CLI path", p.display())
        });
    }
    Ok(find_all_named_agent_executables_in_directories(directories, &["codex"]).into_iter().find_map(validate))
}

// ── Environment, Login Shell & PATH Search Directories ─────────────────────

#[cfg(any(target_os = "windows", test))]
pub(crate) fn is_windows_app_execution_alias_dir(path: &Path) -> bool {
    path.to_string_lossy().replace('/', "\\").to_ascii_lowercase().trim_end_matches('\\').ends_with("\\microsoft\\windowsapps")
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn expand_windows_env_vars_with_lookup(
    raw: &str, process: &impl Fn(&str) -> Option<String>, registry: &impl Fn(&str) -> Option<String>, expanding: &mut Vec<String>,
) -> String {
    let (mut out, mut rest) = (String::with_capacity(raw.len()), raw);
    while let Some(open) = rest.find('%') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('%') else { out.push('%'); out.push_str(after); rest = ""; break; };
        let name = &after[..close];
        let val = (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then(|| {
            process(name).or_else(|| {
                if expanding.len() >= 32 || expanding.iter().any(|v| v.eq_ignore_ascii_case(name)) { return None; }
                let nested = registry(name)?;
                expanding.push(name.to_owned());
                let exp = expand_windows_env_vars_with_lookup(&nested, process, registry, expanding);
                expanding.pop();
                Some(exp)
            })
        }).flatten();
        match val {
            Some(v) => out.push_str(&v),
            None => { out.push('%'); out.push_str(name); out.push('%'); }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(not(test))]
pub(crate) fn agent_lookup_environment_os(name: &str) -> Option<std::ffi::OsString> {
    if let Some(v) = env::var_os(name).filter(|v| !v.is_empty()) { return Some(v); }
    #[cfg(not(target_os = "windows"))]
    if let Some(v) = cached_login_shell_env().vars.get(name).filter(|v| !v.is_empty()) {
        return Some(std::ffi::OsString::from(v));
    }
    None
}
#[cfg(test)]
pub(crate) fn agent_lookup_environment_os(_: &str) -> Option<std::ffi::OsString> { None }

pub(crate) fn agent_lookup_environment_path(name: &str) -> Option<PathBuf> {
    agent_lookup_environment_os(name).filter(|v| !v.to_string_lossy().trim().is_empty()).map(PathBuf::from)
}

#[cfg(not(target_os = "windows"))]
pub(crate) const LOGIN_SHELL_PATH_MARKER: &str = "\0__ECPA_LOGIN_PATH__\0";
#[cfg(not(target_os = "windows"))]
const LOGIN_SHELL_FORWARDED_VARS: &[&str] = &[
    "VP_HOME", "VP_BIN_DIR", "VP_DATA_DIR", "VP_CACHE_DIR",
    "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
];
#[cfg(not(target_os = "windows"))]
const LOGIN_SHELL_LOOKUP_VARS: &[&str] = &[
    "NVM_DIR", "FNM_DIR", "MISE_DATA_DIR", "PNPM_HOME", "BUN_INSTALL", "NPM_CONFIG_PREFIX", "npm_config_prefix",
    "VOLTA_HOME", "UV_TOOL_BIN_DIR", "XDG_BIN_DIR", "XDG_DATA_DIRS", "ASDF_DATA_DIR", "GOPATH",
    "OPENCODE_INSTALL_DIR", "KIMI_INSTALL_DIR", "GROK_BIN_DIR", "STEPCODE_INSTALL_DIR", "WORKBUDDY_INSTALL_DIR",
    "CLAUDE_CONFIG_DIR", "CODEX_HOME", "CODEX_CLI_PATH", "OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR",
    "OPENCLAW_CONFIG_PATH", "OPENCLAW_STATE_DIR", "OPENCLAW_HOME", "HERMES_HOME", "DSH_HOME", "ZCODE_HOME",
    "WORKBUDDY_CONFIG_DIR", "CODEBUDDY_CONFIG_DIR", "STEP_CODING_AGENT_DIR", "STEPCODE_CONFIG_DIR",
    "COPILOT_HOME", "KIMI_CODE_HOME", "KIMI_SHARE_DIR", "GROK_HOME", "PI_CONFIG_DIR", "OMP_PROFILE",
    "PI_PROFILE", "PI_CODING_AGENT_DIR", "VSCODE_PORTABLE", "VSCODE_EXTENSIONS",
];

#[cfg(not(target_os = "windows"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LoginShellEnvironment {
    pub(crate) path_directories: Vec<PathBuf>,
    pub(crate) vars: std::collections::HashMap<String, String>,
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn is_valid_login_shell(shell: &str) -> bool {
    matches!(shell.rsplit('/').next().unwrap_or(shell), "sh" | "bash" | "zsh" | "fish" | "dash")
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn login_shell_flag(shell: &str) -> &'static str {
    match shell.rsplit('/').next().unwrap_or(shell) { "dash" | "sh" => "-c", "fish" => "-lc", _ => "-lic" }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn parse_login_shell_env_output(raw: &str) -> LoginShellEnvironment {
    let Some((_, records)) = raw.split_once(LOGIN_SHELL_PATH_MARKER) else { return LoginShellEnvironment::default(); };
    let (mut result, mut seen) = (LoginShellEnvironment::default(), HashSet::new());
    for (k, v) in records.split('\0').filter_map(|e| e.split_once('=')).filter(|(_, v)| !v.is_empty()) {
        if k == "PATH" {
            for p in env::split_paths(v).filter(|p| p.is_absolute()) {
                if seen.insert(p.clone()) { result.path_directories.push(p); }
            }
        } else if LOGIN_SHELL_FORWARDED_VARS.contains(&k) || LOGIN_SHELL_LOOKUP_VARS.contains(&k) {
            result.vars.insert(k.to_string(), v.to_string());
        }
    }
    result
}

#[cfg(all(not(target_os = "windows"), test))]
pub(crate) fn parse_login_shell_path_output(raw: &str) -> Vec<PathBuf> { parse_login_shell_env_output(raw).path_directories }

#[cfg(all(not(target_os = "windows"), not(test)))]
struct LoginShellCacheEntry { env: Arc<LoginShellEnvironment>, expires_at: Option<Instant> }

#[cfg(all(not(target_os = "windows"), not(test)))]
fn login_shell_cache() -> &'static Mutex<Option<LoginShellCacheEntry>> {
    static CACHE: std::sync::OnceLock<Mutex<Option<LoginShellCacheEntry>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

#[cfg(all(not(target_os = "windows"), not(test)))]
fn passwd_login_shell() -> Option<String> {
    let uid = unsafe { libc::geteuid() };
    let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let init = unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) };
    let mut len = if init > 0 { init as usize } else { 4096 };
    for _ in 0..4 {
        let mut buf = vec![0u8; len];
        let rc = unsafe { libc::getpwuid_r(uid, pwd.as_mut_ptr(), buf.as_mut_ptr().cast(), buf.len(), &mut result) };
        if rc == libc::ERANGE { len *= 2; continue; }
        if rc != 0 || result.is_null() { return None; }
        let pwd = unsafe { pwd.assume_init() };
        if pwd.pw_shell.is_null() { return None; }
        let shell = unsafe { std::ffi::CStr::from_ptr(pwd.pw_shell) }.to_string_lossy().into_owned();
        return (!shell.is_empty()).then_some(shell);
    }
    None
}

#[cfg(all(not(target_os = "windows"), not(test)))]
fn probe_login_shell_environment() -> LoginShellEnvironment {
    const AWK_SCRIPT: &str = r#"exec /usr/bin/env awk 'BEGIN { printf "%c__ECPA_LOGIN_PATH__%c", 0, 0; for (k in ENVIRON) printf "%s=%s%c", k, ENVIRON[k], 0 }'"#;
    let shell = env::var("SHELL").ok().filter(|s| is_valid_login_shell(s) && Path::new(s).is_file())
        .or_else(|| passwd_login_shell().filter(|s| is_valid_login_shell(s) && Path::new(s).is_file()))
        .or_else(|| ["/bin/bash", "/usr/bin/bash", "/bin/zsh", "/usr/bin/zsh", "/bin/sh"].into_iter().find(|p| Path::new(p).is_file()).map(str::to_string))
        .unwrap_or_else(|| "/bin/sh".into());
    let run = |flag: &str, script: &str| -> Option<LoginShellEnvironment> {
        let mut cmd = Command::new(&shell);
        cmd.arg(flag).arg(script);
        if let Some(h) = env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_dir()) { cmd.current_dir(h); }
        sanitize_host_command_environment(&mut cmd);
        let out = command_output_with_timeout_and_process_group(&mut cmd, LOGIN_SHELL_PROBE_TIMEOUT, true).ok()??;
        if !out.status.success() { return None; }
        #[allow(unused_mut)]
        let mut parsed = parse_login_shell_env_output(&String::from_utf8_lossy(&out.stdout));
        #[cfg(target_os = "linux")]
        if let Some(root) = appimage_mount_root() { parsed.path_directories.retain(|p| !path_within_root(p, &root)); }
        (!parsed.path_directories.is_empty()).then_some(parsed)
    };
    let primary = login_shell_flag(&shell);
    let flags: &[&str] = if primary == "-lic" { &["-lic", "-lc"] } else { &[primary] };
    #[cfg(target_os = "linux")]
    let scripts = [AWK_SCRIPT, r#"printf '\0__ECPA_LOGIN_PATH__\0'; /usr/bin/env -0"#];
    #[cfg(not(target_os = "linux"))]
    let scripts = [AWK_SCRIPT];
    for &flag in flags {
        for &script in &scripts {
            if let Some(env) = run(flag, script) { return env; }
        }
    }
    LoginShellEnvironment::default()
}

#[cfg(all(not(target_os = "windows"), not(test)))]
pub(crate) fn cached_login_shell_env() -> Arc<LoginShellEnvironment> {
    {
        let guard = login_shell_cache().lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        if let Some(e) = guard.as_ref().filter(|e| e.expires_at.is_none_or(|d| now < d)) {
            return Arc::clone(&e.env);
        }
    }
    let probed = Arc::new(probe_login_shell_environment());
    let expires_at = probed.path_directories.is_empty().then(|| Instant::now() + LOGIN_SHELL_MISS_CACHE_TTL);
    let mut guard = login_shell_cache().lock().unwrap_or_else(|p| p.into_inner());
    let now = Instant::now();
    if let Some(e) = guard.as_ref().filter(|e| e.expires_at.is_none_or(|d| now < d)) {
        return Arc::clone(&e.env);
    }
    *guard = Some(LoginShellCacheEntry { env: Arc::clone(&probed), expires_at });
    probed
}

#[cfg(all(not(target_os = "windows"), not(test)))]
pub(crate) fn invalidate_login_shell_cache_on_miss() {
    let mut guard = login_shell_cache().lock().unwrap_or_else(|p| p.into_inner());
    if guard.as_ref().is_some_and(|e| e.expires_at.is_some()) { *guard = None; }
}

#[cfg(all(not(target_os = "windows"), not(test)))]
pub(crate) fn apply_login_shell_forwarded_vars(command: &mut Command) {
    let env = cached_login_shell_env();
    for var in LOGIN_SHELL_FORWARDED_VARS {
        if env::var_os(var).is_none() {
            if let Some(val) = env.vars.get(*var).filter(|v| !v.is_empty()) { command.env(var, val); }
        }
    }
}

fn parse_dotted_version_sort_key(version: &str) -> Vec<u64> {
    version.split('.').map(|part| part.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<u64>().unwrap_or(0)).collect()
}

fn parse_version_dir_sort_key(name: &str) -> (bool, Vec<u64>) {
    let s = name.strip_prefix(['v', 'V']).unwrap_or(name);
    if s.starts_with(|c: char| c.is_ascii_digit()) { (true, parse_dotted_version_sort_key(s)) } else { (false, Vec::new()) }
}

fn sort_version_dirs_desc(entries: &mut [PathBuf]) {
    fn dir_name(p: &Path) -> &str { p.file_name().and_then(|n| n.to_str()).unwrap_or_default() }
    entries.sort_by(|l, r| {
        parse_version_dir_sort_key(dir_name(r)).cmp(&parse_version_dir_sort_key(dir_name(l))).then_with(|| r.cmp(l))
    });
}

fn push_sorted_child_directories(root: &Path, suffix: &[&str], push: &mut impl FnMut(PathBuf)) {
    let Ok(entries) = fs::read_dir(root) else { return };
    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    sort_version_dirs_desc(&mut dirs);
    for mut cand in dirs {
        for c in suffix { cand.push(c); }
        if suffix.is_empty() || cand.is_dir() { push(cand); }
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn resolve_nvm_default_bin(nvm_dir: &Path) -> Option<PathBuf> {
    let safe = |s: &str| !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0']);
    let mut target = fs::read_to_string(nvm_dir.join("alias/default")).ok()?.trim().to_string();
    for _ in 0..8 {
        if target.is_empty() || matches!(target.to_ascii_lowercase().as_str(), "node" | "stable" | "system" | "default") { return None; }
        let next = if let Some(rest) = target.strip_prefix("lts/") {
            safe(rest).then(|| fs::read_to_string(nvm_dir.join("alias/lts").join(rest)).ok()).flatten()
        } else if safe(&target) {
            fs::read_to_string(nvm_dir.join("alias").join(&target)).ok()
        } else { None };
        match next.map(|v| v.trim().to_string()) {
            Some(r) if !r.is_empty() && r != target => target = r,
            _ => break,
        }
    }
    let versions_root = nvm_dir.join("versions/node");
    let prefixed = format!("v{}", target.strip_prefix(['v', 'V']).unwrap_or(&target));
    for exact in [&target, &prefixed] {
        if safe(exact) {
            let cand = versions_root.join(exact).join("bin");
            if cand.is_dir() { return Some(cand); }
        }
    }
    let prefix_dot = format!("{prefixed}.");
    let mut matches: Vec<_> = fs::read_dir(&versions_root).ok()?.flatten().map(|e| e.path()).filter(|p| {
        p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == prefixed || n.starts_with(&prefix_dot)) && p.join("bin").is_dir()
    }).collect();
    sort_version_dirs_desc(&mut matches);
    matches.into_iter().next().map(|d| d.join("bin"))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_cli_manager_search_directories(home: &Path, environment: &impl Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |p: PathBuf| push_unique_path(&mut dirs, p);
    let env_dir = |k: &str, fb: PathBuf| environment(k).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or(fb);
    let app_data = env_dir("APPDATA", home.join("AppData/Roaming"));
    let local = env_dir("LOCALAPPDATA", home.join("AppData/Local"));
    let prog_data = env_dir("ProgramData", PathBuf::from(r"C:\ProgramData"));
    for p in [
        app_data.join("npm"), home.join(".npm-global"), local.join("pnpm"),
        local.join("Volta/bin"), local.join("Yarn/bin"), PathBuf::from(r"C:\Program Files\nodejs"),
    ] { push(p); }
    if let Some(d) = environment("FNM_DIR").filter(|v| !v.is_empty()) { push(PathBuf::from(d).join("aliases/default")); }
    push(home.join(".fnm/aliases/default"));
    push(app_data.join("fnm/aliases/default"));
    for nvm in environment("NVM_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).into_iter().chain([app_data.join("nvm")]) {
        push(nvm.clone());
        push_sorted_child_directories(&nvm, &[], &mut push);
    }
    for var in ["SCOOP", "SCOOP_GLOBAL"] {
        if let Some(s) = environment(var).filter(|v| !v.is_empty()) { push(PathBuf::from(s).join("shims")); }
    }
    push(home.join("scoop/shims"));
    push(prog_data.join("scoop/shims"));
    for root in [local.join("Programs/Python"), local.join("Python"), app_data.join("Python")] {
        push_sorted_child_directories(&root, &["Scripts"], &mut push);
    }
    dirs
}

pub(crate) fn agent_executable_directories_arc(home: &Path) -> Arc<Vec<PathBuf>> {
    active_discovery_context_for(home).map(|ctx| ctx.executable_directories())
        .unwrap_or_else(|| Arc::new(compute_agent_executable_directories(home)))
}

pub(crate) fn agent_executable_directories(home: &Path) -> Vec<PathBuf> {
    active_discovery_context_for(home).map(|ctx| (*ctx.executable_directories()).clone())
        .unwrap_or_else(|| compute_agent_executable_directories(home))
}

pub(crate) fn compute_agent_executable_directories(home: &Path) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    let registered = windows_registered_path_directories();
    #[cfg(all(not(target_os = "windows"), not(test)))]
    let login_env = cached_login_shell_env();
    #[cfg(all(not(target_os = "windows"), not(test)))]
    let registered = login_env.path_directories.as_slice();
    #[cfg(all(not(target_os = "windows"), test))]
    let registered: &[PathBuf] = &[];
    agent_executable_directories_from_environment(home, |name| {
        let direct = env::var_os(name).filter(|v| !v.is_empty());
        #[cfg(all(not(target_os = "windows"), not(test)))]
        { direct.or_else(|| login_env.vars.get(name).filter(|v| !v.is_empty()).map(std::ffi::OsString::from)) }
        #[cfg(any(target_os = "windows", test))]
        { direct }
    }, &registered)
}

pub fn agent_executable_directories_from_environment(
    home: &Path, environment: impl Fn(&str) -> Option<std::ffi::OsString>, registered: &[PathBuf],
) -> Vec<PathBuf> {
    #[cfg(any(target_os = "linux", test))]
    let appimage_root = appimage_mount_root_from(environment("APPIMAGE"), environment("APPDIR"));
    let (mut dirs, mut seen) = (Vec::new(), HashSet::new());
    let mut push = |path: PathBuf| {
        if path.as_os_str().is_empty() || !path.is_absolute() { return; }
        #[cfg(target_os = "windows")] if is_windows_app_execution_alias_dir(&path) { return; }
        #[cfg(any(target_os = "linux", test))] if appimage_root.as_deref().is_some_and(|r| path_within_root(&path, r)) { return; }
        if seen.insert(path.clone()) { dirs.push(path); }
    };
    #[cfg(unix)]
    let mut deferred_sys = Vec::new();
    if let Some(path) = environment("PATH") {
        for seg in env::split_paths(&path) {
            #[cfg(unix)]
            if matches!(seg.to_str().map(|s| s.trim_end_matches('/')), Some(
                "/usr/local/bin" | "/usr/local/sbin" | "/usr/bin" | "/usr/sbin" | "/bin" | "/sbin" | "/usr/games" | "/usr/local/games"
            )) { deferred_sys.push(seg); continue; }
            push(seg);
        }
    }
    registered.iter().cloned().for_each(&mut push);

    for rel in [
        ".local/bin", ".npm-global/bin", ".npm-packages/bin", "n/bin", ".bun/bin", ".deno/bin", ".yarn/bin",
        ".config/yarn/global/node_modules/.bin", ".cargo/bin", ".volta/bin", ".asdf/shims", ".local/share/mise/shims",
        ".config/mise/shims", ".nvm/current/bin", ".local/share/fnm/aliases/default/bin", ".fnm/aliases/default/bin",
        ".local/share/pnpm/bin", ".local/share/pnpm", ".pyenv/shims", "bin", "go/bin",
    ] { push(home.join(rel)); }

    #[cfg(not(target_os = "windows"))]
    let abs_env = |k: &str| environment(k).filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute());
    #[cfg(not(target_os = "windows"))]
    let (xdg_data, xdg_config, xdg_state) = (abs_env("XDG_DATA_HOME"), abs_env("XDG_CONFIG_HOME"), abs_env("XDG_STATE_HOME"));
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(d) = xdg_data.as_deref() { for r in ["mise/shims", "fnm/aliases/default/bin", "pnpm/bin", "pnpm"] { push(d.join(r)); } }
        if let Some(c) = xdg_config.as_deref() { for r in ["mise/shims", "yarn/global/node_modules/.bin"] { push(c.join(r)); } }
    }
    for var in ["PNPM_HOME", "BUN_INSTALL", "NPM_CONFIG_PREFIX", "npm_config_prefix", "VOLTA_HOME", "UV_TOOL_BIN_DIR", "XDG_BIN_DIR", "ASDF_DATA_DIR", "NVM_SYMLINK"] {
        if let Some(p) = environment(var).filter(|v| !v.is_empty()).map(PathBuf::from) {
            match var {
                "NPM_CONFIG_PREFIX" | "npm_config_prefix" => push(if cfg!(target_os = "windows") { p } else { p.join("bin") }),
                "BUN_INSTALL" | "VOLTA_HOME" => push(p.join("bin")),
                "ASDF_DATA_DIR" => push(p.join("shims")),
                "PNPM_HOME" => { #[cfg(not(target_os = "windows"))] push(p.join("bin")); push(p); }
                _ => push(p),
            }
        }
    }
    if let Some(d) = environment("MISE_DATA_DIR").filter(|v| !v.is_empty()).map(PathBuf::from) {
        push(d.join("shims"));
        push_sorted_child_directories(&d.join("installs/node"), &["bin"], &mut push);
    }
    if let Some(d) = environment("NVM_DIR").filter(|v| !v.is_empty()).map(PathBuf::from) {
        push(d.join("current/bin"));
        #[cfg(not(target_os = "windows"))] if let Some(b) = resolve_nvm_default_bin(&d) { push(b); }
        push_sorted_child_directories(&d.join("versions/node"), &["bin"], &mut push);
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(d) = environment("FNM_DIR").filter(|v| !v.is_empty()).map(PathBuf::from) {
        push(d.join("aliases/default/bin"));
        push_sorted_child_directories(&d.join("node-versions"), &["installation", "bin"], &mut push);
    }
    if let Some(gp) = environment("GOPATH").filter(|v| !v.is_empty()) {
        for e in env::split_paths(&gp).filter(|e| !e.as_os_str().is_empty()) { push(e.join("bin")); }
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(b) = resolve_nvm_default_bin(&home.join(".nvm")) { push(b); }
    for r in [".local/share/mise/installs/node", ".nvm/versions/node", ".local/state/fnm_multishells"] {
        push_sorted_child_directories(&home.join(r), &["bin"], &mut push);
    }
    for r in [".local/share/fnm/node-versions", ".fnm/node-versions"] {
        push_sorted_child_directories(&home.join(r), &["installation", "bin"], &mut push);
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(d) = xdg_data.as_deref() {
            push_sorted_child_directories(&d.join("mise/installs/node"), &["bin"], &mut push);
            push_sorted_child_directories(&d.join("fnm/node-versions"), &["installation", "bin"], &mut push);
        }
        if let Some(s) = xdg_state.as_deref() { push_sorted_child_directories(&s.join("fnm_multishells"), &["bin"], &mut push); }
    }
    #[cfg(target_os = "macos")]
    {
        for p in [home.join("Library/pnpm/bin"), home.join("Library/pnpm"), PathBuf::from("/opt/homebrew/bin")] { push(p); }
        push_sorted_child_directories(&home.join("Library/Application Support/fnm/node-versions"), &["installation", "bin"], &mut push);
        push_sorted_child_directories(&home.join("Library/Python"), &["bin"], &mut push);
    }
    #[cfg(target_os = "linux")]
    for p in [
        PathBuf::from("/home/linuxbrew/.linuxbrew/bin"), PathBuf::from("/home/linuxbrew/.linuxbrew/sbin"),
        home.join(".linuxbrew/bin"), home.join(".nix-profile/bin"),
        PathBuf::from("/nix/var/nix/profiles/default/bin"), PathBuf::from("/run/current-system/sw/bin"),
        home.join(".local/share/flatpak/exports/bin"), PathBuf::from("/var/lib/flatpak/exports/bin"), PathBuf::from("/snap/bin"),
    ] { push(p); }
    #[cfg(unix)]
    {
        deferred_sys.into_iter().for_each(&mut push);
        for p in ["/usr/local/bin", "/usr/bin", "/bin"] { push(PathBuf::from(p)); }
    }
    #[cfg(target_os = "windows")]
    windows_cli_manager_search_directories(home, &environment).into_iter().for_each(&mut push);
    dirs
}

// ── Windows Squirrel / Claude Desktop finder ───────────────────────────────

#[cfg(any(target_os = "windows", test))]
pub(crate) fn windows_display_name_matches_claude_desktop(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "claude" | "claude desktop" | "anthropic claude")
        || lower.strip_prefix("claude desktop").is_some_and(|r| r.starts_with([' ', '(', '-']))
        || lower.strip_prefix("anthropic claude").is_some_and(|r| r.starts_with([' ', '(', '-']))
        || lower.strip_prefix("claude").is_some_and(|r| r.starts_with(['(', '-']) || r.starts_with(" (") || r.starts_with(" -"))
}

#[cfg(any(target_os = "windows", test))]
fn find_windows_claude_exe_in_dir(dir: &Path) -> Option<PathBuf> {
    ["Claude.exe", "claude.exe"].into_iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

#[cfg(any(target_os = "windows", test))]
fn sorted_windows_squirrel_app_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut dirs: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).filter_map(|p| {
        let name = p.file_name()?.to_str()?;
        name.to_ascii_lowercase().strip_prefix("app-")?;
        let trimmed = name[4..].trim().to_string();
        (!trimmed.is_empty()).then_some((trimmed, p))
    }).collect();
    dirs.sort_by(|(lv, lp), (rv, rp)| parse_dotted_version_sort_key(rv).cmp(&parse_dotted_version_sort_key(lv)).then_with(|| rp.cmp(lp)));
    dirs
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn find_windows_squirrel_claude_executable(root: &Path) -> Option<PathBuf> {
    sorted_windows_squirrel_app_dirs(root).into_iter().find_map(|(_, d)| find_windows_claude_exe_in_dir(&d))
        .or_else(|| find_windows_claude_exe_in_dir(root))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn extract_windows_squirrel_claude_version(executable: &Path) -> Option<String> {
    let parent = executable.parent()?;
    if let Some(pn) = parent.file_name().and_then(|v| v.to_str()) {
        if pn.len() > 4 && pn.as_bytes()[..4].eq_ignore_ascii_case(b"app-") {
            if let Some(v) = normalize_detected_agent_version(&pn[4..]) { return Some(v); }
        }
    }
    sorted_windows_squirrel_app_dirs(parent).into_iter().find_map(|(v, _)| normalize_detected_agent_version(&v))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn find_windows_claude_desktop_executable_in_roots(local: &Path, pfs: &[PathBuf]) -> Option<PathBuf> {
    find_windows_squirrel_claude_executable(&local.join("AnthropicClaude"))
        .or_else(|| ["Programs/Claude", "Programs/AnthropicClaude", "Claude"].into_iter().find_map(|r| find_windows_claude_exe_in_dir(&local.join(r))))
        .or_else(|| pfs.iter().find_map(|r| {
            find_windows_claude_exe_in_dir(&r.join("Claude"))
                .or_else(|| find_windows_squirrel_claude_executable(&r.join("AnthropicClaude")))
                .or_else(|| find_windows_claude_exe_in_dir(&r.join("Anthropic/Claude")))
        }))
}

pub fn find_claude_desktop_executable(home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    { [PathBuf::from("/Applications/Claude.app/Contents/MacOS/Claude"), home.join("Applications/Claude.app/Contents/MacOS/Claude")].into_iter().find(|p| p.is_file()) }
    #[cfg(target_os = "windows")]
    {
        let (local, pfs) = windows_local_and_program_files(home);
        find_windows_claude_desktop_executable_in_roots(&local, &pfs).or_else(find_windows_registered_claude_desktop_executable)
    }
    #[cfg(target_os = "linux")]
    {
        let direct: Vec<PathBuf> = [
            "/opt/Claude/claude-desktop", "/opt/Claude/claude", "/opt/claude-desktop/claude-desktop",
            "/usr/lib/claude-desktop/claude-desktop", "/usr/share/claude-desktop/claude-desktop", "/opt/AnthropicClaude/claude-desktop",
        ].into_iter().map(PathBuf::from).collect();
        find_linux_desktop_for_home(home, &LINUX_CLAUDE_DESKTOP_SPEC, &[], &direct, Path::is_file)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))] { let _ = home; None }
}

// ── Command execution & version probing ────────────────────────────────────

#[cfg(target_os = "windows")]
pub fn windows_command_for_executable(executable: &Path, keep_shell_open: bool) -> Command {
    use std::os::windows::process::CommandExt;
    let is_batch = executable.extension().and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if !is_batch { return Command::new(executable); }
    let mut cmd = Command::new(windows_command_processor());
    cmd.args(windows_batch_command_arguments(keep_shell_open)).raw_arg(windows_batch_executable_argument(executable));
    cmd
}

pub fn windows_batch_command_arguments(keep_shell_open: bool) -> [&'static str; 3] {
    ["/D", if keep_shell_open { "/K" } else { "/C" }, "call"]
}

pub fn windows_batch_executable_argument(executable: &Path) -> String { format!("\"{}\"", path_to_string(executable)) }

pub fn command_output_with_timeout(command: &mut Command, timeout: Duration) -> io::Result<Option<std::process::Output>> {
    command_output_with_timeout_and_process_group(command, timeout, false)
}

pub(crate) fn command_output_with_timeout_and_process_group(
    command: &mut Command, timeout: Duration, isolate_process_group: bool,
) -> io::Result<Option<std::process::Output>> {
    #[cfg(unix)]
    if isolate_process_group {
        use std::os::unix::process::CommandExt;
        unsafe { command.pre_exec(|| if libc::setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) }); }
    }
    #[cfg(not(unix))]
    let _ = isolate_process_group;
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    #[cfg(unix)]
    let child_pid = child.id() as libc::pid_t;
    let mut stdout = child.stdout.take().ok_or_else(|| io::Error::other("Unable to read agent detection standard output"))?;
    let mut stderr = child.stderr.take().ok_or_else(|| io::Error::other("Unable to read agent detection error output"))?;
    let out_t = thread::spawn(move || { let mut b = Vec::new(); stdout.read_to_end(&mut b).map(|_| b) });
    let err_t = thread::spawn(move || { let mut b = Vec::new(); stderr.read_to_end(&mut b).map(|_| b) });

    let deadline = Instant::now() + timeout;
    let mut poll_ms = AGENT_VERSION_PROBE_INITIAL_POLL_MS;
    let status = loop {
        if let Some(s) = child.try_wait()? { break Some(s); }
        let now = Instant::now();
        if now >= deadline {
            #[cfg(unix)] if isolate_process_group { unsafe { libc::kill(-child_pid, libc::SIGKILL); } }
            terminate_agent_probe_process(&mut child);
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(poll_ms).min(deadline - now));
        poll_ms = (poll_ms * 2).min(AGENT_VERSION_PROBE_MAX_POLL_MS);
    };
    #[cfg(unix)] if isolate_process_group { unsafe { libc::kill(-child_pid, libc::SIGKILL); } }
    let stdout = out_t.join().map_err(|_| io::Error::other("Agent detection output thread exited unexpectedly"))??;
    let stderr = err_t.join().map_err(|_| io::Error::other("Agent detection error thread exited unexpectedly"))??;
    Ok(status.map(|status| std::process::Output { status, stdout, stderr }))
}

fn terminate_agent_probe_process(child: &mut Child) {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &child.id().to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        configure_background_command(&mut cmd);
        let _ = cmd.status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn read_agent_version(path: &Path, home: &Path) -> Option<String> {
    read_agent_version_with_process_group(path, home, true)
}

fn read_agent_version_with_process_group(path: &Path, home: &Path, isolate_process_group: bool) -> Option<String> {
    let run_probe = || cached_global_version_probe(path, || {
        #[cfg(target_os = "windows")]
        let mut cmd = windows_command_for_executable(path, false);
        #[cfg(not(target_os = "windows"))]
        let mut cmd = Command::new(path);
        cmd.arg("--version");
        if home.is_dir() { cmd.current_dir(home); }
        configure_background_command(&mut cmd);
        configure_agent_command_environment(&mut cmd, home, path).ok()?;
        let out = command_output_with_timeout_and_process_group(&mut cmd, AGENT_VERSION_PROBE_TIMEOUT, isolate_process_group).ok()??;
        if !out.status.success() { return None; }
        String::from_utf8_lossy(&out.stdout).lines()
            .chain(String::from_utf8_lossy(&out.stderr).lines())
            .find_map(normalize_detected_agent_version)
    });
    active_discovery_context_for(home).map_or_else(run_probe, |ctx| ctx.cached_version_probe(path, run_probe))
}

pub(crate) fn normalize_detected_agent_version(value: &str) -> Option<String> {
    let v = value.trim();
    (!v.is_empty() && v.len() <= 256 && v.chars().any(|c| c.is_ascii_digit()) && !v.chars().any(char::is_control))
        .then(|| v.to_string())
}

// ── Claude Code / Desktop model mapping & presentation helpers ─────────────

pub(crate) fn inspect_claude_code_model_mappings_from_value(root: &Value) -> Option<ClaudeDesktopModelMappings> {
    let empty = serde_json::Map::new();
    let env = root.get("env").and_then(Value::as_object).unwrap_or(&empty);
    let fallback = non_empty_trimmed(env.get("ANTHROPIC_MODEL")).or_else(|| non_empty_trimmed(root.get("model")));
    let read_model = |k: &str| {
        let v = non_empty_trimmed(env.get(k)).or(fallback).or_else(|| jstr(root, "language").map(|_| ""))?;
        let norm = strip_claude_code_context_suffix(v);
        Some((norm.to_string(), norm.len() != v.len()))
    };
    let ((opus, opus_1m), (sonnet, sonnet_1m), (haiku, haiku_1m)) = (
        read_model("ANTHROPIC_DEFAULT_OPUS_MODEL")?,
        read_model("ANTHROPIC_DEFAULT_SONNET_MODEL")?,
        read_model("ANTHROPIC_DEFAULT_HAIKU_MODEL")?,
    );
    let fable = read_model("ANTHROPIC_DEFAULT_FABLE_MODEL");
    let read_win = |v: &Value| v.as_u64().or_else(|| v.as_str()?.trim().parse::<u64>().ok());
    let max_context_tokens = env.get(CLAUDE_CODE_MAX_CONTEXT_TOKENS_ENV).and_then(read_win)
        .or_else(|| root.get("autoCompactWindow").and_then(read_win))
        .unwrap_or_else(|| if opus_1m || sonnet_1m || haiku_1m { CLAUDE_DESKTOP_EXTENDED_CONTEXT_WINDOW } else { default_claude_code_max_context_tokens() });
    let auto_compact_pct = env.get(CLAUDE_AUTOCOMPACT_PCT_OVERRIDE_ENV).and_then(Value::as_str)
        .and_then(|v| v.trim().parse::<u8>().ok()).unwrap_or_else(default_claude_auto_compact_pct);
    let disable_auto_compact = root.get("autoCompactEnabled").and_then(Value::as_bool).map(|b| !b)
        .unwrap_or_else(|| env.get(DISABLE_AUTO_COMPACT_ENV).and_then(Value::as_str).is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true")));
    let manage_flag = |k: &str| env.get(k).and_then(Value::as_str).map_or(true, |v| v != "0" && !v.eq_ignore_ascii_case("false"));
    Some(ClaudeDesktopModelMappings {
        desktop_models: None, opus, sonnet, haiku, opus_1m, sonnet_1m, haiku_1m,
        fable: fable.as_ref().map(|e| e.0.clone()).unwrap_or_default(),
        fable_1m: fable.is_some_and(|e| e.1),
        max_context_tokens, auto_compact_pct, disable_auto_compact,
        manage_default_model: manage_flag("EASYCLIPROXY_MANAGE_CLAUDE_CODE_DEFAULT_MODEL"),
        manage_subagent_model: manage_flag("EASYCLIPROXY_MANAGE_CLAUDE_CODE_SUBAGENT_MODEL"),
        startup_model: Some(env.get("ANTHROPIC_MODEL").and_then(Value::as_str).or_else(|| jstr(root, "model")).unwrap_or_default().into()),
        subagent_model: Some(env.get("CLAUDE_CODE_SUBAGENT_MODEL").and_then(Value::as_str).unwrap_or_default().into()),
        response_language: jstr(root, "language").map(str::to_string),
    })
}

pub(crate) fn strip_claude_code_context_suffix(value: &str) -> &str {
    let mut v = value.trim();
    while v.len() >= 4 && v.as_bytes()[v.len() - 4..].eq_ignore_ascii_case(b"[1m]") {
        v = v[..v.len() - 4].trim_end();
    }
    v
}

pub(crate) fn agent_model_source_name<'a>(models: &'a [AgentModelOption], model_name: &'a str) -> &'a str {
    let name = strip_claude_code_context_suffix(model_name);
    let Some(m) = models.iter().find(|m| m.name.eq_ignore_ascii_case(name)) else { return name };
    if m.is_alias { m.alias.as_deref().unwrap_or(&m.name) } else { &m.name }
}

pub(crate) fn agent_model_context_window(models: &[AgentModelOption], model_name: &str) -> Option<u64> {
    let name = strip_claude_code_context_suffix(model_name);
    let sel = models.iter().find(|m| m.name.eq_ignore_ascii_case(name))?;
    if !sel.is_alias { return Some(sel.context_window.unwrap_or(DEFAULT_CLAUDE_CONTEXT_WINDOW)); }
    sel.alias.as_deref()
        .and_then(|src| models.iter().find(|m| m.name.eq_ignore_ascii_case(src))?.context_window)
        .or(sel.context_window).or(Some(DEFAULT_CLAUDE_CONTEXT_WINDOW))
}

pub(crate) fn claude_effective_context_window(models: &[AgentModelOption], model_name: &str, enable_1m: bool) -> Option<u64> {
    let cw = agent_model_context_window(models, model_name);
    if enable_1m { Some(cw.unwrap_or(DEFAULT_CLAUDE_CONTEXT_WINDOW).max(CLAUDE_DESKTOP_EXTENDED_CONTEXT_WINDOW)) } else { cw }
}

pub(crate) fn agent_model_display_name<'a>(models: &'a [AgentModelOption], model_name: &'a str) -> &'a str {
    let name = strip_claude_code_context_suffix(model_name);
    let Some(m) = models.iter().find(|m| m.name.eq_ignore_ascii_case(name)) else { return name };
    if m.is_alias { &m.name } else { m.alias.as_deref().unwrap_or(&m.name) }
}

pub(crate) fn claude_code_model_effort_level(models: &[AgentModelOption], model_name: &str) -> Result<Option<String>, String> {
    claude_catalog::claude_code_effort_level_for(agent_model_source_name(models, model_name))
}

pub(crate) fn claude_code_model_setting(model_name: &str, enable_1m: bool) -> String {
    let m = strip_claude_code_context_suffix(model_name);
    if enable_1m { format!("{m}[1m]") } else { m.to_string() }
}

pub(crate) fn claude_code_model_settings(m: &ClaudeDesktopModelMappings) -> ClaudeDesktopModelMappings {
    let (f_src, f_1m) = if m.fable.is_empty() { (m.sonnet.as_str(), m.sonnet_1m) } else { (m.fable.as_str(), m.fable_1m) };
    ClaudeDesktopModelMappings {
        desktop_models: None,
        opus: claude_code_model_setting(&m.opus, m.opus_1m),
        sonnet: claude_code_model_setting(&m.sonnet, m.sonnet_1m),
        haiku: claude_code_model_setting(&m.haiku, m.haiku_1m),
        fable: claude_code_model_setting(f_src, f_1m),
        ..m.clone()
    }
}

pub(crate) fn format_context_window(cw: u64) -> String {
    if cw.is_multiple_of(1_000_000) { format!("{}M", cw / 1_000_000) }
    else if cw.is_multiple_of(1_000) { format!("{}K", cw / 1_000) }
    else { cw.to_string() }
}

pub(crate) fn claude_code_model_presentation(
    models: &[AgentModelOption], model_name: &str, enable_1m: bool, cw_override: Option<u64>, role: Option<&str>,
) -> (String, String) {
    let base = agent_model_display_name(models, model_name);
    let extended = enable_1m || model_name.trim().to_ascii_lowercase().ends_with("[1m]");
    let display = if extended { format!("{base}[1m]") } else { base.to_string() };
    let cw = cw_override.unwrap_or_else(|| claude_effective_context_window(models, model_name, enable_1m).unwrap_or(DEFAULT_CLAUDE_CONTEXT_WINDOW));
    let label = format_context_window(cw);
    let name = role.map_or(display.clone(), |r| format!("{r} · {display}"));
    let desc = if extended { format!("1M enabled · Auto-compact window: {label}") } else { format!("Auto-compact window: {label}") };
    (name, desc)
}

pub(crate) fn claude_code_model_presentation_environment(
    m: &ClaudeDesktopModelMappings, models: &[AgentModelOption],
) -> Result<Vec<(String, String)>, String> {
    let (f_src, f_1m) = if m.fable.is_empty() { (m.sonnet.as_str(), m.sonnet_1m) } else { (m.fable.as_str(), m.fable_1m) };
    let mut out = Vec::with_capacity(11);
    for (prefix, src, c1m, role) in [
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", m.opus.as_str(), m.opus_1m, Some("Opus")),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", m.sonnet.as_str(), m.sonnet_1m, Some("Sonnet")),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", m.haiku.as_str(), m.haiku_1m, Some("Haiku")),
        ("ANTHROPIC_DEFAULT_FABLE_MODEL", f_src, f_1m, Some("Fable")),
    ] {
        let (n, d) = claude_code_model_presentation(models, src, c1m, Some(m.max_context_tokens), role);
        out.push((format!("{prefix}_NAME"), n));
        out.push((format!("{prefix}_DESCRIPTION"), d));
    }
    let (cn, cd) = claude_code_model_presentation(models, &m.sonnet, m.sonnet_1m, Some(m.max_context_tokens), None);
    out.push(("ANTHROPIC_CUSTOM_MODEL_OPTION".into(), claude_code_model_setting(&m.sonnet, m.sonnet_1m)));
    out.push(("ANTHROPIC_CUSTOM_MODEL_OPTION_NAME".into(), cn));
    out.push(("ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION".into(), cd));
    Ok(out)
}

pub(crate) fn claude_desktop_has_hybrid_pointer(meta: &Value) -> bool {
    non_empty_trimmed(meta.pointer("/hybridPointer/bootstrapUrl")).is_some()
}

pub(crate) fn claude_desktop_profile_uses_local_gateway(profile: &Value) -> bool {
    jstr(profile, "inferenceProvider") == Some("gateway")
        && profile.get("inferenceCredentialKind").is_none_or(|k| k.as_str() == Some("static"))
        && profile.get("inferenceGatewayAuthScheme").is_none_or(|s| s.as_str() == Some("bearer"))
        && non_empty_trimmed(profile.get("selfHostedUrl")).is_none()
        && (non_empty_trimmed(profile.get("bootstrapUrl")).is_none()
            || profile.get("bootstrapEnabled").and_then(Value::as_bool) == Some(false))
        && profile.get("inferenceModels").and_then(Value::as_array).is_some_and(|ms| {
            !ms.is_empty() && ms.iter().all(|m| m.as_str().or_else(|| jstr(m, "name")).is_some_and(|n| !n.trim().is_empty()))
        })
}

pub(crate) fn read_agent_json_or_empty(path: &Path, label: &str) -> Result<Value, String> {
    if !path.is_file() { return Ok(json!({})); }
    let content = fs::read_to_string(path).map_err(|e| format!("Failed to read {label}: {e}"))?;
    if content.trim().is_empty() { return Ok(json!({})); }
    let val: Value = serde_json::from_str(&content).map_err(|e| format!("Failed to parse {label}: {e}"))?;
    if !val.is_object() { return Err(format!("{label} root must be an object")); }
    Ok(val)
}

// ── Test-only inspection wrappers ──────────────────────────────────────────

#[cfg(test)] pub(crate) fn inspect_claude_agent_config(path: &Path, port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_agent_managed_config(AgentClient::ClaudeCode, &[path.to_path_buf()], port, api_key).map(|(c, m, _)| (c, m))
}
#[cfg(test)] pub(crate) fn inspect_claude_code_model_mappings(path: &Path) -> Result<Option<ClaudeDesktopModelMappings>, String> {
    if !path.is_file() { return Ok(None); }
    let root: Value = serde_json::from_str(&fs::read_to_string(path).map_err(|e| format!("Failed to read Claude Code configuration: {e}"))?)
        .map_err(|e| format!("Failed to parse Claude Code configuration: {e}"))?;
    Ok(inspect_claude_code_model_mappings_from_value(&root))
}
#[cfg(test)] pub(crate) fn inspect_claude_desktop_agent_config(paths: &[PathBuf], port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_agent_managed_config(AgentClient::ClaudeDesktop, paths, port, api_key).map(|(c, m, _)| (c, m))
}
#[cfg(test)] pub(crate) fn validate_codex_catalog_file(config_path: &Path, model: &str) -> Result<(), String> {
    let cat = config_path.parent().unwrap_or_else(|| Path::new(".")).join(CODEX_MODEL_CATALOG_FILE);
    validate_codex_catalog(&fs::read_to_string(&cat).map_err(|e| format!("Failed to read Codex model catalog {}: {e}", path_to_string(&cat)))?, model)
}
#[cfg(test)] pub(crate) fn inspect_codex_agent_config(path: &Path, port: u16, api_key: &str) -> Result<(bool, Option<String>, bool), String> {
    inspect_agent_managed_config(AgentClient::Codex, &[path.to_path_buf()], port, api_key)
}
#[cfg(test)] pub(crate) fn inspect_opencode_agent_config(path: &Path, port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_agent_managed_config(AgentClient::OpenCode, &[path.to_path_buf()], port, api_key).map(|(c, m, _)| (c, m))
}
#[cfg(test)] pub(crate) fn inspect_zcode_agent_config(path: &Path, port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_agent_managed_config(AgentClient::ZCode, &[path.to_path_buf()], port, api_key).map(|(c, m, _)| (c, m))
}
#[cfg(test)] pub(crate) fn inspect_omp_agent_config(paths: &[PathBuf], port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_agent_managed_config(AgentClient::Omp, paths, port, api_key).map(|(c, m, _)| (c, m))
}
#[cfg(test)] pub(crate) fn omp_has_managed_marker(paths: &[PathBuf]) -> Result<bool, String> {
    agent_has_managed_marker(AgentClient::Omp, paths)
}
#[cfg(test)] pub(crate) fn inspect_kimi_code_agent_config(path: &Path, port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_agent_managed_config(AgentClient::KimiCode, &[path.to_path_buf()], port, api_key).map(|(c, m, _)| (c, m))
}
#[cfg(test)] pub(crate) fn inspect_grok_build_agent_config(path: &Path, port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_agent_managed_config(AgentClient::GrokBuild, &[path.to_path_buf()], port, api_key).map(|(c, m, _)| (c, m))
}
#[cfg(test)] pub(crate) fn inspect_deepseek_harness_config(paths: &[PathBuf], port: u16, api_key: &str) -> Result<(bool, Option<String>), String> {
    inspect_agent_managed_config(AgentClient::DeepSeekHarness, paths, port, api_key).map(|(c, m, _)| (c, m))
}
#[cfg(test)] pub(crate) fn deepseek_harness_has_managed_marker(paths: &[PathBuf]) -> Result<bool, String> {
    agent_has_managed_marker(AgentClient::DeepSeekHarness, paths)
}
