use super::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentEnvironmentOptions {
    supported: bool,
    default_directory: String,
    distributions: Vec<WslDistribution>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WslDistribution {
    name: String,
    users: Vec<WslUserDirectory>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WslUserDirectory {
    name: String,
    directory: String,
    exists: bool,
}

const LINUX_CONFIG_SUFFIXES: &[(&str, &str)] = &[
    ("claude-code", ".claude"), ("claude-desktop", ".config/Claude"), ("codex", ".codex"),
    ("opencode", ".config/opencode"), ("openclaw", ".openclaw"), ("hermes", ".hermes"),
    ("deepseek-harness", ".dsh"), ("pi", ".pi/agent"), ("omp", ".omp/agent"),
    ("zcode", ".zcode/v2"), ("workbuddy", ".workbuddy-ai"), ("stepcode", ".stepcode"),
    ("antigravity-cli", ".gemini/antigravity-cli"), ("copilot-cli", ".copilot"),
    ("vscode-copilot", ".config/Code/User"), ("kimi-code", ".kimi-code"), ("grok-build", ".grok"),
];

fn linux_config_suffix(client: &str) -> Result<&'static str, String> {
    LINUX_CONFIG_SUFFIXES
        .iter()
        .find_map(|&(id, suffix)| (id == client).then_some(suffix))
        .ok_or_else(|| "Unsupported configuration client".into())
}

#[cfg(any(target_os = "windows", test))]
fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && !matches!(value, "." | "..")
        && !value.ends_with(['.', ' '])
        && !value.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !value.chars().any(char::is_control)
}

#[cfg(any(target_os = "windows", test))]
fn parse_distribution_names(bytes: &[u8]) -> Vec<String> {
    let text = if bytes.contains(&0) {
        let words: Vec<u16> = bytes.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect();
        String::from_utf16_lossy(&words)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .filter(|name| safe_component(name))
        .map(str::to_owned)
        .collect()
}

#[cfg(any(target_os = "windows", test))]
const WSL_CACHE_TTL: Duration = Duration::from_secs(15);

#[cfg(any(target_os = "windows", test))]
#[derive(Clone)]
struct CachedWslDistro {
    name: String,
    users: Vec<(String, PathBuf)>,
}

#[cfg(any(target_os = "windows", test))]
fn build_distributions_from_cache(cached: &[CachedWslDistro], suffix: &str) -> Vec<WslDistribution> {
    let suffix = suffix.replace('/', "\\");
    cached
        .iter()
        .map(|d| WslDistribution {
            name: d.name.clone(),
            users: d
                .users
                .iter()
                .map(|(name, home)| {
                    let directory = home.join(&suffix);
                    WslUserDirectory { name: name.clone(), exists: directory.is_dir(), directory: directory.to_string_lossy().into_owned() }
                })
                .collect(),
        })
        .collect()
}

#[cfg(target_os = "windows")]
static WSL_DISTRO_CACHE: Mutex<Option<(Instant, Vec<CachedWslDistro>)>> = Mutex::new(None);

#[cfg(target_os = "windows")]
fn discover_wsl_distros() -> Vec<CachedWslDistro> {
    use std::os::windows::process::CommandExt;
    let mut names = Vec::new();
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["--list", "--quiet"]).creation_flags(0x08000000).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Ok(Some(out)) = command_output_with_timeout(&mut cmd, Duration::from_secs(4)) {
        if out.status.success() {
            names.extend(parse_distribution_names(&out.stdout));
        }
    }
    for share in [r"\\wsl.localhost", r"\\wsl$"] {
        if let Ok(entries) = fs::read_dir(share) {
            names.extend(entries.flatten().filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                safe_component(&n).then_some(n)
            }));
        }
    }
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let roots = [format!(r"\\wsl.localhost\{name}"), format!(r"\\wsl$\{name}")];
            let root = roots.iter().find(|r| Path::new(r).is_dir()).unwrap_or(&roots[0]);
            let mut users: Vec<(String, PathBuf)> = fs::read_dir(Path::new(root).join("home"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let u = e.file_name().to_string_lossy().into_owned();
                    let p = e.path();
                    (safe_component(&u) && p.is_dir()).then_some((u, p))
                })
                .collect();
            users.sort_by(|l, r| l.0.cmp(&r.0));
            let root_home = Path::new(root).join("root");
            if root_home.is_dir() {
                users.push(("root".into(), root_home));
            }
            CachedWslDistro { name, users }
        })
        .collect()
}

#[cfg(target_os = "windows")]
fn detect_distributions(suffix: &str) -> Vec<WslDistribution> {
    let cached = WSL_DISTRO_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(at, _)| at.elapsed() < WSL_CACHE_TTL)
        .map(|(_, d)| d.clone());
    let distros = cached.unwrap_or_else(|| {
        let fresh = discover_wsl_distros();
        if let Ok(mut guard) = WSL_DISTRO_CACHE.lock() {
            *guard = Some((Instant::now(), fresh.clone()));
        }
        fresh
    });
    build_distributions_from_cache(&distros, suffix)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_agent_environment_options(
    app: crate::runtime::AppHandle,
    client: String,
) -> Result<AgentEnvironmentOptions, String> {
    let suffix = linux_config_suffix(&client)?;
    let task = crate::runtime::async_runtime::spawn_blocking(move || {
        let home = app.path().home_dir().map_err(|e| e.to_string())?;
        let directory = match client.as_str() {
            "pi" => pi_agent_directory(&home),
            "deepseek-harness" => deepseek_harness_home(&home),
            _ => agent_config_paths(AgentClient::parse(&client)?, &home)
                .first()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| home.join(suffix)),
        };
        #[cfg(target_os = "windows")]
        let distributions = detect_distributions(suffix);
        #[cfg(not(target_os = "windows"))]
        let distributions = Vec::new();
        Ok(AgentEnvironmentOptions {
            supported: cfg!(target_os = "windows"),
            default_directory: directory.to_string_lossy().into_owned(),
            distributions,
        })
    });
    tokio::time::timeout(Duration::from_secs(15), task)
        .await
        .map_err(|_| "Environment detection timed out".to_string())?
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_defaults_distribution_listing_and_safe_components() {
        for (c, s) in [("claude-code", ".claude"), ("opencode", ".config/opencode"), ("pi", ".pi/agent"), ("vscode-copilot", ".config/Code/User")] {
            assert_eq!(linux_config_suffix(c).unwrap(), s);
        }
        assert!(linux_config_suffix("../other").is_err());

        let expected = vec!["Ubuntu-24.04", "Debian"];
        assert_eq!(parse_distribution_names(b"Ubuntu-24.04\r\nDebian\r\n"), expected);
        let utf16: Vec<u8> = "\u{feff}Ubuntu-24.04\r\nDebian\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(parse_distribution_names(&utf16), expected);
        assert!(parse_distribution_names(b"\r\n../invalid\r\n").is_empty());

        for value in ["", ".", "..", "../Ubuntu", r"Ubuntu\root", "C:", "bad\0name"] {
            assert!(!safe_component(value));
        }
        assert!(safe_component("Ubuntu-24.04") && safe_component("my user"));
        assert_eq!(WSL_CACHE_TTL, Duration::from_secs(15));
        let cached = vec![CachedWslDistro { name: "Ubuntu".into(), users: vec![("alice".into(), PathBuf::from("/nonexistent"))] }];
        let distros = build_distributions_from_cache(&cached, ".claude");
        assert!(distros.len() == 1 && distros[0].users[0].name == "alice" && !distros[0].users[0].exists);
    }
}
