use super::*;
use std::collections::HashMap;
use std::ffi::OsString;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

#[derive(Clone, Copy)]
enum AppMode {
    None,
    Primary { label: Option<&'static str>, not_found: &'static str, claude_store: bool },
    Secondary(&'static str),
    Vscode,
}

#[derive(Clone, Copy)]
enum CliMode {
    None,
    Standard(&'static [&'static str]),
    Codex,
    DeepSeekHarness,
    AntigravityAdapter,
    CopilotAdapter,
}

#[derive(Clone, Copy)]
struct AgentLaunchSpec {
    app: AppMode,
    cli: CliMode,
    restartable: bool,
    #[cfg(target_os = "windows")]
    win_stop: &'static [&'static str],
    stop_label: Option<&'static str>,
}

impl AgentLaunchSpec {
    const fn desktop(label: Option<&'static str>, not_found: &'static str, claude_store: bool) -> Self {
        Self { app: AppMode::Primary { label, not_found, claude_store }, cli: CliMode::None, restartable: true, #[cfg(target_os = "windows")] win_stop: &[], stop_label: None }
    }
    const fn cli(cli: CliMode) -> Self {
        Self { app: AppMode::None, cli, restartable: false, #[cfg(target_os = "windows")] win_stop: &[], stop_label: None }
    }
}

fn launch_spec(client: AgentClient) -> AgentLaunchSpec {
    match client {
        AgentClient::ClaudeDesktop => AgentLaunchSpec::desktop(Some("Claude Desktop"), "Claude Desktop application was not detected. Install or detect it again", true),
        AgentClient::StepCode => AgentLaunchSpec::desktop(None, "StepCode application not found", false),
        AgentClient::WorkBuddy => AgentLaunchSpec::desktop(None, "WorkBuddy application not found", false),
        AgentClient::ZCode => AgentLaunchSpec::desktop(None, "ZCode application not found", false),
        AgentClient::VscodeCopilot => AgentLaunchSpec { app: AppMode::Vscode, ..AgentLaunchSpec::cli(CliMode::Standard(&[])) },
        AgentClient::Codex => AgentLaunchSpec {
            app: AppMode::Secondary("Codex App"), cli: CliMode::Codex, restartable: true,
            #[cfg(target_os = "windows")] win_stop: &["ChatGPT.exe", "Codex.exe"], stop_label: Some("Codex App"),
        },
        AgentClient::OpenCode => AgentLaunchSpec {
            app: AppMode::Secondary("OpenCode Desktop"), cli: CliMode::Standard(&[]), restartable: true,
            #[cfg(target_os = "windows")] win_stop: &["OpenCode.exe"], stop_label: Some("OpenCode Desktop"),
        },
        AgentClient::DeepSeekHarness => AgentLaunchSpec {
            app: AppMode::Secondary("DeepSeek Harness Desktop"), cli: CliMode::DeepSeekHarness, restartable: true,
            #[cfg(target_os = "windows")] win_stop: &[], stop_label: None,
        },
        AgentClient::ClaudeCode => AgentLaunchSpec::cli(CliMode::Standard(&["ANTHROPIC_API_KEY"])),
        AgentClient::AntigravityCli => AgentLaunchSpec::cli(CliMode::AntigravityAdapter),
        AgentClient::CopilotCli => AgentLaunchSpec::cli(CliMode::CopilotAdapter),
        _ => AgentLaunchSpec::cli(CliMode::Standard(&[])),
    }
}

const PI_CONFLICTING_ENV_VARS: &[&str] = &["CLIPROXYAPI_API_KEY", "CLIPROXYAPI_BASE_URL"];

fn pi_launch_env_remove(configured: bool) -> &'static [&'static str] {
    if configured { PI_CONFLICTING_ENV_VARS } else { &[] }
}

fn app_home_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().home_dir().map_err(|e| format!("Failed to get user directory: {e}"))
}

async fn run_blocking<T: Send + 'static>(label: &'static str, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    runtime::async_runtime::spawn_blocking(f).await.map_err(|e| format!("{label} task failed: {e}"))?
}

#[ecpa_macros::ecpa_command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn launch_agent(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>,
    api_key: Option<String>,
    config_directories: Option<AgentConfigDirectories>,
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    _deepseek_process_state: crate::runtime::State<'_, DeepSeekHarnessProcessState>,
    client: String,
    target: Option<String>,
    executable_path: Option<String>,
    desktop_executable_path: Option<String>,
    working_directory: Option<String>,
    deepseek_harness_options: Option<DeepSeekHarnessLaunchOptions>,
    custom_arguments: Option<String>,
) -> Result<(), String> {
    let terminal = normalize_agent_terminal(&gui_config_state.snapshot()?.default_terminal);
    let directories = validate_agent_config_directories(config_directories)?;
    remote.agent_operation(target_revision, api_key.clone(), async move {
        let custom_args = parse_custom_launch_arguments(custom_arguments.as_deref())?;
        if target.as_deref() == Some("app") && !custom_args.is_empty() {
            return Err("Custom startup arguments are only supported for CLI launches".into());
        }
        if client.trim().eq_ignore_ascii_case("deepseek-harness") {
            validate_deepseek_custom_arguments(&custom_args)?;
        } else if deepseek_harness_options.is_some() {
            return Err("DeepSeek Harness launch options cannot be used with other clients".into());
        }
        let config = app.state::<GuiConfigState>().snapshot()?;
        let key = if client == "antigravity-cli" {
            ecpa_core::core_config::resolve_agent_api_key(&config, api_key.as_deref())
        } else { effective_agent_api_key(&config) };
        let (port, api_key) = (config.port, key.to_string());
        let candidate_keys: Vec<String> = config
            .api_keys
            .iter()
            .map(|entry| entry.key.trim().to_string())
            .filter(|key| !key.is_empty())
            .collect();
        let origin = remote_cpa::AGENT_ORIGIN.try_with(Clone::clone).ok();
        run_blocking("Agent launch", move || {
            AGENT_CONFIG_DIRECTORIES.sync_scope(directories, || {
                let run = || {
                    let home = app_home_dir(&app)?;
                    let req_target = target.as_deref().map(str::trim).filter(|v| !v.is_empty());
                    let exe_override = executable_path.as_deref().map(Path::new);
                    let desktop_override = desktop_executable_path.as_deref().map(Path::new);
                    if client.trim().eq_ignore_ascii_case(PI_AGENT_ID) {
                        if req_target.is_some_and(|v| v != "cli") {
                            return Err("Pi supports only CLI launch mode".into());
                        }
                        let candidate_refs: Vec<&str> = if candidate_keys.is_empty() {
                            vec![api_key.as_str()]
                        } else {
                            candidate_keys.iter().map(String::as_str).collect()
                        };
                        let status = inspect_pi_provider_status_for_keys(&home, port, &api_key, &candidate_refs, exe_override);
                        if !status.installed {
                            return Err("Pi CLI was not detected. Install Pi and detect it again".into());
                        }
                        let exe = exe_override.filter(|p| p.is_file()).map(Path::to_path_buf)
                            .or_else(|| find_pi_executable(&home)).ok_or("Pi CLI executable not found")?;
                        let dir = resolve_launch_directory(working_directory.as_deref(), &home)?;
                        let custom_pi_dir = AGENT_CONFIG_DIRECTORIES
                            .try_with(|dirs| dirs.get(PI_AGENT_ID).cloned())
                            .ok()
                            .flatten();
                        let env_vars: Vec<(String, String)> = custom_pi_dir
                            .map(|pi_dir| vec![("PI_CODING_AGENT_DIR".to_string(), pi_dir)])
                            .unwrap_or_default();
                        let env_refs: Vec<(&str, &str)> = env_vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                        let env_remove = pi_launch_env_remove(status.configured);
                        return launch_cli_agent(&exe, PI_AGENT_NAME, &dir, &custom_args, env_remove, &env_refs, &terminal);
                    }
                    let client = AgentClient::parse(&client)?;
                    if !client.supported_platform() {
                        return Err(format!("The current platform does not support launching {}", client.name()));
                    }
                    let (status, detected_exe) = inspect_agent_config_and_executable(client, &home, port, &api_key, exe_override, desktop_override);
                    if !status.installed {
                        if client == AgentClient::Codex {
                            if let Some(error) = status.error { return Err(error); }
                        }
                        return Err(format!("{} was not detected. Install it and detect it again", client.name()));
                    }
                    let resolved_target = req_target
                        .or_else(|| status.launch_targets.first().map(|t| t.id.as_str()))
                        .unwrap_or("cli");
                    if resolved_target != "cli" && !custom_args.is_empty() {
                        return Err("Custom startup arguments are only supported for CLI launches".into());
                    }
                    let spec = launch_spec(client);
                    match resolved_target {
                        "app" => match spec.app {
                            AppMode::None => Err(format!("{} does not support desktop App launch mode", client.name())),
                            AppMode::Vscode => launch_vscode_directory(
                                &detected_exe.ok_or("VS Code not found")?,
                                &resolve_launch_directory(working_directory.as_deref(), &home)?,
                            ),
                            AppMode::Primary { label, not_found, claude_store } => {
                                let label = label.unwrap_or_else(|| client.name());
                                if let Some(exe) = detected_exe { return launch_desktop_agent(&exe, label); }
                                #[cfg(target_os = "windows")]
                                if claude_store {
                                    let id = find_windows_claude_app_id().ok_or("No launchable Claude Desktop application found")?;
                                    return launch_windows_store_app(&id, label);
                                }
                                let _ = claude_store;
                                Err(not_found.into())
                            }
                            AppMode::Secondary(label) => launch_desktop_target(&find_desktop_restart_target(client, &home, desktop_override)?, label),
                        },
                        "cli" => {
                            let require_exe = || detected_exe.clone().ok_or_else(|| {
                                status.error.clone().unwrap_or_else(|| format!("Executable for {} not found", client.name()))
                            });
                            match spec.cli {
                                CliMode::None => Err(format!("{} does not support CLI launch mode", client.name())),
                                CliMode::Codex => {
                                    let plan = prepare_codex_cli_launch(&home, &status, detected_exe, &custom_args)?;
                                    let dir = resolve_launch_directory(working_directory.as_deref(), &home)?;
                                    let path = plan.environment_path.to_string_lossy();
                                    launch_cli_agent(&plan.executable, client.name(), &dir, &plan.arguments, &[], &[("PATH", path.as_ref())], &terminal)
                                }
                                CliMode::DeepSeekHarness => {
                                    let exe = require_exe()?;
                                    let dir = resolve_launch_directory(working_directory.as_deref(), &home)?;
                                    let mode = deepseek_harness_launch_mode(deepseek_harness_options.as_ref())?;
                                    let args = deepseek_harness_arguments_with_custom(deepseek_harness_options.as_ref(), &custom_args)?;
                                    let ps = app.state::<DeepSeekHarnessProcessState>();
                                    launch_managed_deepseek_harness(ps.inner(), &exe, &dir, &args, &mode, deepseek_harness_options.as_ref())
                                }
                                CliMode::AntigravityAdapter if antigravity_has_marker(client, &agent_config_paths(client, &home))? => {
                                    validate_managed_antigravity_arguments(&custom_args)?;
                                    if !status.configured { return Err("Antigravity CLI configuration does not match CPA. Apply the configuration again".into()); }
                                    let adapter = env::current_exe().map_err(|_| "Unable to locate CPA launch adapter")?;
                                    let dir = resolve_launch_directory(working_directory.as_deref(), &home)?;
                                    let mut args = antigravity_cli_helper_arguments(&home, &require_exe()?);
                                    args.extend(custom_args);
                                    launch_cli_agent(&adapter, client.name(), &dir, &args, &[], &[], &terminal)
                                }
                                CliMode::CopilotAdapter if copilot_has_marker(client, &agent_config_paths(client, &home))? => {
                                    if !status.configured { return Err("Copilot CLI configuration does not match CPA. Apply it again".into()); }
                                    let exe = detected_exe.ok_or("Copilot CLI not found")?;
                                    let adapter = env::current_exe().map_err(|_| "Unable to locate CPA launch adapter")?;
                                    let dir = resolve_launch_directory(working_directory.as_deref(), &home)?;
                                    let mut args = vec!["--cpa-copilot-cli".into(), path_to_string(&agent_config_paths(client, &home)[0]), path_to_string(&exe)];
                                    args.extend(custom_args);
                                    launch_cli_agent(&adapter, client.name(), &dir, &args, &[], &[], &terminal)
                                }
                                CliMode::Standard(remove_env) => {
                                    let exe = require_exe()?;
                                    let dir = resolve_launch_directory(working_directory.as_deref(), &home)?;
                                    let mut args = agent_cli_launch_arguments(client, deepseek_harness_options.as_ref())?;
                                    args.extend(custom_args);
                                    launch_cli_agent(&exe, client.name(), &dir, &args, remove_env, &[], &terminal)
                                }
                                CliMode::AntigravityAdapter | CliMode::CopilotAdapter => {
                                    let exe = require_exe()?;
                                    let dir = resolve_launch_directory(working_directory.as_deref(), &home)?;
                                    launch_cli_agent(&exe, client.name(), &dir, &custom_args, &[], &[], &terminal)
                                }
                            }
                        }
                        _ => Err("Unsupported agent launch mode".into()),
                    }
                };
                match origin {
                    Some(origin) => remote_cpa::AGENT_ORIGIN.sync_scope(origin, run),
                    None => run(),
                }
            })
        }).await
    }).await
}

#[derive(Debug)]
pub(crate) struct CodexCliLaunchPlan {
    pub(crate) executable: PathBuf,
    pub(crate) arguments: Vec<String>,
    pub(crate) environment_path: OsString,
}

pub(crate) fn prepare_codex_cli_launch(
    home: &Path, status: &AgentConfigStatus, detected_executable: Option<PathBuf>, custom_arguments: &[String],
) -> Result<CodexCliLaunchPlan, String> {
    let executable = detected_executable
        .ok_or_else(|| status.error.clone().unwrap_or_else(|| "Executable for Codex not found".into()))?;
    let environment_path = agent_command_path(home, &executable)?;
    let mut arguments = agent_cli_launch_arguments(AgentClient::Codex, None)?;
    arguments.extend_from_slice(custom_arguments);
    #[cfg(windows)]
    let (executable, arguments) = if !arguments.is_empty() {
        let dirs: Vec<_> = env::split_paths(&environment_path).collect();
        let node = find_named_agent_executable_in_directories(&dirs, &["node"]);
        windows_literal_cli_invocation_with_node(&executable, &arguments, node.as_deref())?
    } else { (executable, arguments) };
    Ok(CodexCliLaunchPlan { executable, arguments, environment_path })
}

fn parse_custom_launch_arguments(source: Option<&str>) -> Result<Vec<String>, String> {
    let source = source.unwrap_or_default();
    if source.chars().any(|c| c.is_ascii_control() && c != '\t') {
        return Err("Startup arguments cannot contain newlines or control characters".into());
    }
    shlex::split(source).ok_or_else(|| "Startup arguments contain an unclosed quote or trailing escape".into())
}

fn validate_deepseek_custom_arguments(arguments: &[String]) -> Result<(), String> {
    if arguments.iter().any(|a| matches!(a.split('=').next().unwrap_or_default(),
        "--profile" | "--patch" | "--host" | "--port" | "--trusted-host" | "--no-open" | "--open"
    )) {
        return Err("Use the structured DeepSeek Harness controls for profile, patch, host, port, trusted-host and browser options".into());
    }
    Ok(())
}

fn deepseek_harness_launch_mode(options: Option<&DeepSeekHarnessLaunchOptions>) -> Result<String, String> {
    let mode = options.map(|o| o.mode.trim().to_ascii_lowercase()).filter(|m| !m.is_empty()).unwrap_or_else(|| "web".into());
    match mode.as_str() {
        "web" | "headless" | "acp" | "sdk" | "sdk-minimal" | "custom" => Ok(mode),
        _ => Err(format!("Unsupported DeepSeek Harness launch mode: {mode}")),
    }
}

fn deepseek_harness_arguments_with_custom(options: Option<&DeepSeekHarnessLaunchOptions>, custom: &[String]) -> Result<Vec<String>, String> {
    validate_deepseek_custom_arguments(custom)?;
    let mut args = build_deepseek_harness_launch_arguments(options)?;
    let task = (deepseek_harness_launch_mode(options)? == "headless").then(|| args.pop()).flatten();
    args.extend_from_slice(custom);
    args.extend(task);
    Ok(args)
}

fn agent_cli_launch_arguments(client: AgentClient, opts: Option<&DeepSeekHarnessLaunchOptions>) -> Result<Vec<String>, String> {
    if client != AgentClient::DeepSeekHarness {
        return if opts.is_some() { Err("DeepSeek Harness launch options cannot be used with other clients".into()) } else { Ok(Vec::new()) };
    }
    build_deepseek_harness_launch_arguments(opts)
}

fn validate_deepseek_harness_argument(value: &str, label: &str) -> Result<String, String> {
    let v = value.trim();
    if v.is_empty() { return Err(format!("{label} cannot be empty")); }
    if v.chars().any(char::is_control) { return Err(format!("{label} cannot contain control characters")); }
    Ok(v.to_string())
}

fn build_deepseek_harness_launch_arguments(options: Option<&DeepSeekHarnessLaunchOptions>) -> Result<Vec<String>, String> {
    let mode = deepseek_harness_launch_mode(options)?;
    let profile = match mode.as_str() {
        "custom" => {
            let p = options.and_then(|o| o.profile.as_deref()).unwrap_or_default().trim();
            if p.is_empty() { return Err("Enter a DeepSeek Harness profile name".into()); }
            if matches!(p, "." | "..") || !p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
                return Err("DeepSeek Harness profile name may contain only letters, numbers, periods, hyphens, and underscores".into());
            }
            p
        }
        other => other,
    };
    let mut args = if profile == "web" { vec!["web".into()] } else { vec!["--profile".into(), profile.into()] };
    if let Some(opts) = options {
        for patch in &opts.patches {
            args.extend(["--patch".into(), validate_deepseek_harness_argument(patch, "Patch path")?]);
        }
    }
    if mode == "web" {
        if let Some(host) = options.and_then(|o| o.web_host.as_deref()).map(str::trim).filter(|h| !h.is_empty()) {
            args.extend(["--host".into(), validate_deepseek_harness_argument(host, "Web host")?]);
        }
        if let Some(port) = options.and_then(|o| o.web_port) { args.extend(["--port".into(), port.to_string()]); }
        if options.and_then(|o| o.open_browser) == Some(false) { args.push("--no-open".into()); }
        if let Some(opts) = options {
            for auth in &opts.trusted_hosts {
                args.extend(["--trusted-host".into(), validate_deepseek_harness_argument(auth, "trusted host")?]);
            }
        }
    } else if mode == "headless" {
        args.push(validate_deepseek_harness_argument(options.and_then(|o| o.task.as_deref()).unwrap_or_default(), "Headless task")?);
    }
    Ok(args)
}

fn reap_if_exited(slot: &mut Option<ManagedDeepSeekHarnessProcess>) -> Result<bool, String> {
    let Some(managed) = slot.as_mut() else { return Ok(false); };
    if managed.child.try_wait().map_err(|e| format!("Failed to check DeepSeek Harness process status: {e}"))?.is_some() {
        *slot = None;
        return Ok(true);
    }
    Ok(false)
}

impl DeepSeekHarnessProcessState {
    fn lock_process(&self) -> Result<std::sync::MutexGuard<'_, Option<ManagedDeepSeekHarnessProcess>>, String> {
        self.process.lock().map_err(|_| "DeepSeek Harness process status lock is poisoned".into())
    }

    fn status(&self) -> Result<DeepSeekHarnessProcessStatus, String> {
        let mut slot = self.lock_process()?;
        reap_if_exited(&mut slot)?;
        Ok(slot.as_ref().map_or_else(DeepSeekHarnessProcessStatus::default, |m| {
            DeepSeekHarnessProcessStatus { running: true, pid: Some(m.child.id()), mode: Some(m.mode.clone()) }
        }))
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_deepseek_harness_process_status(
    process_state: crate::runtime::State<'_, DeepSeekHarnessProcessState>,
) -> Result<DeepSeekHarnessProcessStatus, String> {
    process_state.status()
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn stop_deepseek_harness_process(app: crate::runtime::AppHandle) -> Result<DeepSeekHarnessProcessStatus, String> {
    run_blocking("DeepSeek Harness stop", move || {
        let state = app.state::<DeepSeekHarnessProcessState>();
        stop_managed_deepseek_harness(state.inner())?;
        state.status()
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_deepseek_harness_process(app: crate::runtime::AppHandle) -> Result<DeepSeekHarnessProcessStatus, String> {
    run_blocking("DeepSeek Harness Web restart", move || {
        restart_managed_deepseek_harness(app.state::<DeepSeekHarnessProcessState>().inner())
    }).await
}

fn launch_managed_deepseek_harness(
    process_state: &DeepSeekHarnessProcessState, executable: &Path, working_directory: &Path,
    arguments: &[String], mode: &str, options: Option<&DeepSeekHarnessLaunchOptions>,
) -> Result<(), String> {
    let mut slot = process_state.lock_process()?;
    reap_if_exited(&mut slot)?;
    if let Some(m) = slot.as_ref() {
        return Err(format!("DeepSeek Harness is already running (PID {}). Stop the current process first", m.child.id()));
    }
    if mode == "web" { ensure_deepseek_harness_web_endpoint_available(options)?; }
    let child = spawn_managed_deepseek_harness(executable, working_directory, arguments)?;
    *slot = Some(ManagedDeepSeekHarnessProcess {
        child, mode: mode.into(),
        launch: DeepSeekHarnessLaunchSnapshot {
            executable: executable.to_path_buf(), working_directory: working_directory.to_path_buf(),
            arguments: arguments.to_vec(), options: options.cloned(),
        },
    });
    Ok(())
}

fn restart_managed_deepseek_harness(state: &DeepSeekHarnessProcessState) -> Result<DeepSeekHarnessProcessStatus, String> {
    restart_managed_deepseek_harness_with(state, terminate_deepseek_harness_process_tree, spawn_managed_deepseek_harness)
}

fn restart_managed_deepseek_harness_with(
    state: &DeepSeekHarnessProcessState,
    stop: impl FnOnce(&mut Child) -> Result<(), String>,
    spawn: impl FnOnce(&Path, &Path, &[String]) -> Result<Child, String>,
) -> Result<DeepSeekHarnessProcessStatus, String> {
    let mut slot = state.lock_process()?;
    if slot.is_none() { return Err("No DeepSeek Harness Web service is running".into()); }
    if reap_if_exited(&mut slot)? { return Err("DeepSeek Harness Web has exited. Start it again".into()); }
    let managed = slot.as_mut().unwrap();
    if managed.mode != "web" { return Err("Only Web mode supports restart".into()); }
    let launch = managed.launch.clone();
    if !launch.executable.is_file() || !launch.working_directory.is_dir() {
        return Err("DeepSeek Harness launcher or working directory no longer exists".into());
    }
    stop(&mut managed.child)?;
    *slot = None;
    ensure_deepseek_harness_web_endpoint_available(launch.options.as_ref())?;
    let child = spawn(&launch.executable, &launch.working_directory, &launch.arguments)?;
    let status = DeepSeekHarnessProcessStatus { running: true, pid: Some(child.id()), mode: Some("web".into()) };
    *slot = Some(ManagedDeepSeekHarnessProcess { child, mode: "web".into(), launch });
    Ok(status)
}

fn ensure_deepseek_harness_web_endpoint_available(options: Option<&DeepSeekHarnessLaunchOptions>) -> Result<(), String> {
    let port = options.and_then(|o| o.web_port).unwrap_or(DEEPSEEK_HARNESS_DEFAULT_WEB_PORT);
    if port == 0 { return Ok(()); }
    let host = options.and_then(|o| o.web_host.as_deref()).map(str::trim).filter(|h| !h.is_empty()).unwrap_or("127.0.0.1");
    TcpListener::bind((host, port)).map(drop).map_err(|e| {
        if e.kind() == io::ErrorKind::AddrInUse {
            format!("DeepSeek Harness Web address {host}:{port} is in use. Stop the existing service or choose another port")
        } else {
            format!("Cannot use DeepSeek Harness Web address {host}:{port}: {e}")
        }
    })
}

fn spawn_managed_deepseek_harness(executable: &Path, working_directory: &Path, arguments: &[String]) -> Result<Child, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = windows_literal_cli_command(executable, arguments)?;
        cmd.current_dir(working_directory).creation_flags((if cfg!(test) { 0x0800_0000 } else { 0x0000_0010 }) | 0x0000_0200);
        return cmd.spawn().map_err(|e| format!("Failed to start DeepSeek Harness: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new(executable);
        cmd.args(arguments).current_dir(working_directory).process_group(0);
        sanitize_host_command_environment(&mut cmd);
        return cmd.spawn().map_err(|e| format!("Failed to start DeepSeek Harness: {e}"));
    }
    #[cfg(not(any(windows, unix)))]
    { let _ = (executable, working_directory, arguments); Err("The current platform does not support managed DeepSeek Harness startup".into()) }
}

pub(crate) fn stop_managed_deepseek_harness(state: &DeepSeekHarnessProcessState) -> Result<(), String> {
    let mut slot = state.lock_process()?;
    reap_if_exited(&mut slot)?;
    if let Some(managed) = slot.as_mut() {
        terminate_deepseek_harness_process_tree(&mut managed.child)?;
        *slot = None;
    }
    Ok(())
}

#[cfg(unix)]
fn signal_unix_pid(pid: libc::pid_t, signal: libc::c_int, context: impl FnOnce(io::Error) -> String) -> Result<(), String> {
    if unsafe { libc::kill(pid, signal) } == 0 { return Ok(()); }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(context(err)) }
}

fn terminate_deepseek_harness_process_tree(child: &mut Child) -> Result<(), String> {
    #[cfg(windows)]
    {
        let pid = child.id().to_string();
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid, "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        configure_background_command(&mut cmd);
        if !cmd.status().map_err(|e| format!("Failed to stop DeepSeek Harness process tree: {e}"))?.success() {
            return Err(format!("Failed to stop DeepSeek Harness process tree: PID {pid}"));
        }
        let _ = child.wait();
        return Ok(());
    }
    #[cfg(unix)]
    {
        let pid = child.id();
        let pgid = libc::pid_t::try_from(pid).ok().filter(|&id| id > 1)
            .ok_or_else(|| format!("Failed to stop DeepSeek Harness process group: invalid PID {pid}"))?;
        signal_unix_pid(-pgid, libc::SIGTERM, |e| format!("Failed to stop DeepSeek Harness process group: PID {pid} ({e})"))?;
        for _ in 0..20 {
            match child.try_wait() {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(format!("Failed to check DeepSeek Harness process status: {e}")),
            }
        }
        signal_unix_pid(-pgid, libc::SIGKILL, |e| format!("Failed to force-stop DeepSeek Harness process group: PID {pid} ({e})"))?;
        child.wait().map_err(|e| format!("Failed while waiting for DeepSeek Harness process to exit: {e}"))?;
        return Ok(());
    }
    #[cfg(not(any(windows, unix)))]
    {
        child.kill().map_err(|e| format!("Failed to stop DeepSeek Harness process: {e}"))?;
        child.wait().map_err(|e| format!("Failed while waiting for DeepSeek Harness process to exit: {e}"))?;
        Ok(())
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_codex_app(app: crate::runtime::AppHandle) -> Result<(), String> {
    restart_agent_app(app, "codex".into(), None).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_opencode_app(app: crate::runtime::AppHandle) -> Result<(), String> {
    restart_agent_app(app, "opencode".into(), None).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_agent_app(
    app: crate::runtime::AppHandle, client: String, executable_path: Option<String>,
) -> Result<(), String> {
    let client = AgentClient::parse(&client)?;
    let spec = launch_spec(client);
    if !spec.restartable {
        return Err(format!("{} does not support restarting the desktop application", client.name()));
    }
    let home = app_home_dir(&app)?;
    run_blocking("Desktop application restart", move || {
        let target = find_desktop_restart_target(client, &home, executable_path.as_deref().map(Path::new))?;
        stop_desktop_target(client, &target, spec.stop_label.unwrap_or_else(|| client.name()))?;
        launch_desktop_target(&target, client.name())
    }).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_codex_cli_daemon_running(app: crate::runtime::AppHandle, executable_path: Option<String>) -> Result<bool, String> {
    let home = app_home_dir(&app)?;
    run_blocking("Codex CLI background service check", move || {
        codex_cli_daemon_running(&home, executable_path.as_deref().map(Path::new))
    }).await
}

static CODEX_CLI_DAEMON_RESTARTING: AtomicBool = AtomicBool::new(false);
struct CodexCliDaemonRestartGuard;
impl Drop for CodexCliDaemonRestartGuard {
    fn drop(&mut self) { CODEX_CLI_DAEMON_RESTARTING.store(false, Ordering::Release); }
}

fn begin_codex_cli_daemon_restart() -> Option<CodexCliDaemonRestartGuard> {
    CODEX_CLI_DAEMON_RESTARTING.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .ok().map(|_| CodexCliDaemonRestartGuard)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_codex_cli_daemon(app: crate::runtime::AppHandle, executable_path: Option<String>) -> Result<(), String> {
    let home = app_home_dir(&app)?;
    let guard = begin_codex_cli_daemon_restart()
        .ok_or("A Codex CLI background service restart is already in progress")?;
    run_blocking("Codex CLI background service restart", move || {
        let _guard = guard;
        restart_codex_cli_daemon_process(&home, executable_path.as_deref().map(Path::new))
    }).await
}

fn run_codex_daemon_action(
    home: &Path, executable_override: Option<&Path>, action: &str, timeout: Duration, fail_verb: &str, timeout_verb: &str,
) -> Result<std::process::Output, String> {
    let mut cmd = codex_cli_daemon_command(home, executable_override, action)?;
    command_output_with_timeout(&mut cmd, timeout)
        .map_err(|e| format!("Failed to {fail_verb} the Codex CLI background service: {e}"))?
        .ok_or_else(|| format!("{timeout_verb} the Codex CLI background service timed out"))
}

fn codex_cli_daemon_running(home: &Path, executable_override: Option<&Path>) -> Result<bool, String> {
    let out = run_codex_daemon_action(home, executable_override, "version", Duration::from_secs(10), "check", "Checking")?;
    parse_codex_cli_daemon_status(out.status.success(), &out.stdout, &out.stderr)
}

fn parse_codex_cli_daemon_status(success: bool, stdout: &[u8], stderr: &[u8]) -> Result<bool, String> {
    if !success {
        let detail = String::from_utf8_lossy(stderr).trim().to_string();
        if detail.contains("failed to connect to ")
            && detail.contains("app-server-control.sock")
            && [2, 61, 111, 10061].iter().any(|c| detail.contains(&format!("(os error {c})")))
        {
            return Ok(false);
        }
        let detail = if detail.is_empty() { String::from_utf8_lossy(stdout).trim().to_string() } else { detail };
        return Err(format!("Failed to check the Codex CLI background service{}", if detail.is_empty() { String::new() } else { format!(": {detail}") }));
    }
    let value: serde_json::Value = serde_json::from_slice(stdout)
        .map_err(|e| format!("Invalid Codex CLI background service status response: {e}"))?;
    match value.get("status").and_then(serde_json::Value::as_str) {
        Some("running") => Ok(true),
        _ => Err("Unexpected Codex CLI background service status response".into()),
    }
}

fn restart_codex_cli_daemon_process(home: &Path, executable_override: Option<&Path>) -> Result<(), String> {
    let out = run_codex_daemon_action(home, executable_override, "restart", Duration::from_secs(150), "restart", "Restarting")?;
    if out.status.success() { return Ok(()); }
    let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(format!("Failed to restart the Codex CLI background service{}", if detail.is_empty() { String::new() } else { format!(": {detail}") }))
}

type DaemonCliCacheEntry = ((PathBuf, Option<PathBuf>, Option<OsString>, Option<OsString>), PathBuf, Option<SystemTime>, u64, Instant);
static CODEX_DAEMON_CLI_CACHE: Mutex<Option<DaemonCliCacheEntry>> = Mutex::new(None);

fn resolve_codex_cli_for_daemon(home: &Path, executable_override: Option<&Path>) -> Result<PathBuf, String> {
    let key = (home.to_path_buf(), executable_override.map(Path::to_path_buf), env::var_os("CODEX_CLI_PATH"), env::var_os("PATH"));
    if let Ok(guard) = CODEX_DAEMON_CLI_CACHE.lock() {
        if let Some((cached_key, path, mtime, len, at)) = guard.as_ref() {
            if *cached_key == key && at.elapsed() < Duration::from_secs(30) {
                if let Ok(meta) = fs::metadata(path) {
                    if meta.is_file() && meta.len() == *len && meta.modified().ok() == *mtime {
                        return Ok(path.clone());
                    }
                }
            }
        }
    }
    let path = resolve_codex_cli(home, executable_override)?
        .map(|r| r.path)
        .ok_or("Executable for Codex not found")?;
    if let Ok(meta) = fs::metadata(&path) {
        if let Ok(mut guard) = CODEX_DAEMON_CLI_CACHE.lock() {
            *guard = Some((key, path.clone(), meta.modified().ok(), meta.len(), Instant::now()));
        }
    }
    Ok(path)
}

fn codex_cli_daemon_command(home: &Path, executable_override: Option<&Path>, action: &str) -> Result<Command, String> {
    let executable = resolve_codex_cli_for_daemon(home, executable_override)?;
    #[cfg(target_os = "windows")]
    let mut command = windows_command_for_executable(&executable, false);
    #[cfg(not(target_os = "windows"))]
    let mut command = Command::new(&executable);
    command.args(["app-server", "daemon", action]);
    configure_background_command(&mut command);
    configure_agent_command_environment(&mut command, home, &executable)?;
    Ok(command)
}

fn find_desktop_restart_target(client: AgentClient, home: &Path, executable_override: Option<&Path>) -> Result<DesktopAppTarget, String> {
    if let Some(path) = manual_desktop_path(executable_override) {
        return Ok(DesktopAppTarget::Application(path.to_path_buf()));
    }
    let target = match client {
        AgentClient::Codex => find_codex_app_installation(home),
        AgentClient::OpenCode => find_opencode_desktop_application(home).map(DesktopAppTarget::Application),
        AgentClient::DeepSeekHarness => find_deepseek_harness_desktop_application(home).map(DesktopAppTarget::Application),
        AgentClient::ZCode => find_zcode_desktop_executable(home).map(DesktopAppTarget::Application),
        AgentClient::StepCode => find_stepcode_desktop_executable(home).map(DesktopAppTarget::Application),
        AgentClient::WorkBuddy => find_workbuddy_desktop_executable(home).map(DesktopAppTarget::Application),
        AgentClient::ClaudeDesktop => {
            let exe = find_claude_desktop_executable(home).map(DesktopAppTarget::Application);
            #[cfg(target_os = "windows")]
            { exe.or_else(|| find_windows_claude_app_id().map(DesktopAppTarget::WindowsAppId)) }
            #[cfg(not(target_os = "windows"))]
            { exe }
        }
        _ => None,
    };
    target.ok_or_else(|| format!("{} desktop application was not detected. Detect it again", client.name()))
}

fn stop_desktop_target(client: AgentClient, target: &DesktopAppTarget, label: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if client == AgentClient::OpenCode {
            let DesktopAppTarget::Application(path) = target else { return Err("Invalid OpenCode desktop installation type".into()); };
            return stop_windows_matching_processes(Some(path), None, launch_spec(client).win_stop, label);
        }
        let (exe, root) = windows_desktop_stop_target(target)?;
        stop_windows_matching_processes(exe.as_deref(), root.as_deref(), launch_spec(client).win_stop, label)
    }
    #[cfg(target_os = "macos")]
    { let _ = client; let DesktopAppTarget::Application(path) = target; stop_macos_desktop_application(path, label) }
    #[cfg(target_os = "linux")]
    { let _ = client; let DesktopAppTarget::Application(path) = target; stop_linux_desktop_application(path, label) }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    { let _ = (client, target); Err(format!("The current platform does not support restarting {label}")) }
}

fn resolve_launch_directory(value: Option<&str>, fallback: &Path) -> Result<PathBuf, String> {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else { return Ok(fallback.to_path_buf()); };
    if value.chars().any(char::is_control) { return Err("Working directory contains invalid characters".into()); }
    let path = PathBuf::from(value);
    if !path.is_absolute() { return Err("Working directory must be an absolute path".into()); }
    if !path.is_dir() { return Err(format!("Working directory does not exist: {}", path_to_string(&path))); }
    Ok(path)
}

fn launch_desktop_target(target: &DesktopAppTarget, label: &str) -> Result<(), String> {
    match target {
        #[cfg(target_os = "windows")]
        DesktopAppTarget::WindowsAppId(app_id) => launch_windows_store_app(app_id, label),
        DesktopAppTarget::Application(path) => launch_desktop_agent(path, label),
    }
}

#[cfg(any(target_os = "macos", test))]
fn macos_app_bundle(path: &Path) -> Option<&Path> {
    path.ancestors().find(|p| p.extension().and_then(|v| v.to_str()) == Some("app"))
}

#[cfg(any(target_os = "macos", test))]
fn desktop_process_ids_from_ps(output: &str, application: &Path) -> Vec<i32> {
    let bundle = macos_app_bundle(application);
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let split = line.find(char::is_whitespace)?;
            let pid = line[..split].parse::<i32>().ok()?;
            if pid <= 0 || pid == std::process::id() as i32 { return None; }
            let exe = Path::new(line[split..].trim());
            (exe == application || bundle.is_some_and(|root| exe.starts_with(root))).then_some(pid)
        })
        .collect()
}

#[cfg(unix)]
fn wait_until_processes_gone(
    tracked: &mut Vec<i32>, ticks: usize,
    mut still_alive: impl FnMut(i32) -> bool,
    mut rescan: impl FnMut() -> Result<Vec<i32>, String>,
) -> Result<bool, String> {
    for _ in 0..ticks {
        tracked.retain(|&pid| still_alive(pid));
        if tracked.is_empty() {
            *tracked = rescan()?;
            if tracked.is_empty() { return Ok(true); }
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
fn applescript_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn macos_processes_for_application(application: &Path) -> Result<Vec<i32>, String> {
    let output = Command::new("ps").args(["-axww", "-o", "pid=", "-o", "comm="]).output()
        .map_err(|e| format!("Failed to read desktop application processes: {e}"))?;
    if !output.status.success() { return Err("Failed to read desktop application processes".into()); }
    Ok(desktop_process_ids_from_ps(&String::from_utf8_lossy(&output.stdout), application))
}

#[cfg(target_os = "macos")]
fn stop_macos_desktop_application(application: &Path, label: &str) -> Result<(), String> {
    let mut tracked = macos_processes_for_application(application)?;
    if tracked.is_empty() { return Ok(()); }
    let bundle = macos_app_bundle(application).unwrap_or(application);
    let mut quit = Command::new("osascript");
    quit.args(["-e", &format!("tell application \"{}\" to quit", applescript_escape(&path_to_string(bundle)))]);
    let _ = command_output_with_timeout(&mut quit, Duration::from_secs(5));
    let alive = |pid| unsafe { libc::kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) };
    if wait_until_processes_gone(&mut tracked, 50, alive, || macos_processes_for_application(application))? {
        return Ok(());
    }
    tracked = macos_processes_for_application(application)?;
    for &pid in &tracked {
        signal_unix_pid(pid, libc::SIGKILL, |e| format!("Failed to stop {label} process {pid}: {e}"))?;
    }
    if wait_until_processes_gone(&mut tracked, 10, alive, || macos_processes_for_application(application))? {
        Ok(())
    } else {
        Err(format!("{label} did not close completely"))
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Default)]
struct LinuxDesktopStopSpec {
    executables: Vec<PathBuf>,
    payload_paths: Vec<PathBuf>,
    nix_roots: Vec<PathBuf>,
    flatpak_app_id: Option<String>,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxDesktopStopSpec {
    fn for_application(application: &Path) -> Self {
        let mut spec = Self { flatpak_app_id: linux_flatpak_app_id_for_executable(application), ..Self::default() };
        let canonical = fs::canonicalize(application).unwrap_or_else(|_| application.to_path_buf());
        spec.push_path(canonical.clone(), false);
        if application != canonical { spec.push_path(application.to_path_buf(), false); }
        for target in resolve_linux_wrapper_targets(&canonical) {
            let is_asar = target.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("asar"));
            spec.push_path(target, is_asar);
        }
        if canonical.file_name().and_then(|n| n.to_str())
            .is_some_and(|n| matches!(n.to_ascii_lowercase().as_str(), "codex-launcher" | "chatgpt-launcher.sh"))
        {
            if let Some(parent) = canonical.parent() {
                for sibling in ["ChatGPT", "Codex"] {
                    let cand = parent.join(sibling);
                    if cand.is_file() { spec.push_path(fs::canonicalize(&cand).unwrap_or(cand), false); }
                }
            }
        }
        spec
    }

    fn push_path(&mut self, path: PathBuf, is_payload: bool) {
        if let Some(root) = linux_nix_desktop_installation_root(&path) {
            if !self.nix_roots.contains(&root) { self.nix_roots.push(root); }
        }
        let list = if is_payload { &mut self.payload_paths } else { &mut self.executables };
        if !list.contains(&path) { list.push(path); }
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_flatpak_app_id_for_executable(application: &Path) -> Option<String> {
    let mut anc = application.ancestors();
    let _file = anc.next()?;
    if [anc.next(), anc.next(), anc.next()].map(|p| p.and_then(|d| d.file_name()).and_then(|n| n.to_str()))
        != [Some("bin"), Some("exports"), Some("flatpak")]
    {
        return None;
    }
    let app_id = application.file_name()?.to_str()?;
    is_safe_linux_package_id(app_id).then(|| app_id.to_string())
}

#[cfg(any(target_os = "linux", test))]
fn cached_canonicalize(path: &Path, cache: &mut HashMap<PathBuf, Option<PathBuf>>) -> Option<PathBuf> {
    if !path.as_os_str().as_encoded_bytes().contains(&b'/') { return None; }
    if let Some(cached) = cache.get(path) { return cached.clone(); }
    let resolved = fs::canonicalize(path).ok();
    cache.insert(path.to_path_buf(), resolved.clone());
    resolved
}

#[cfg(any(target_os = "linux", test))]
fn linux_path_matches_any(candidate: &Path, targets: &[PathBuf], cache: &mut HashMap<PathBuf, Option<PathBuf>>) -> bool {
    if targets.is_empty() { return false; }
    let normalized: std::borrow::Cow<'_, Path> = match candidate.to_string_lossy().strip_suffix(" (deleted)") {
        Some(stripped) if !stripped.is_empty() => std::borrow::Cow::Owned(PathBuf::from(stripped)),
        _ => std::borrow::Cow::Borrowed(candidate),
    };
    targets.iter().any(|t| t == candidate || t == normalized.as_ref())
        || cached_canonicalize(normalized.as_ref(), cache).is_some_and(|r| targets.iter().any(|t| t == &r))
}

#[cfg(any(target_os = "linux", test))]
fn linux_process_matches_spec_parts(
    exe: Option<&Path>, cmdline: &[&Path], appimage_env: Option<&Path>,
    spec: &LinuxDesktopStopSpec, cache: &mut HashMap<PathBuf, Option<PathBuf>>,
) -> bool {
    if exe.is_some_and(|p| linux_path_matches_any(p, &spec.executables, cache)) { return true; }
    let scan_all = !spec.payload_paths.is_empty() || !spec.nix_roots.is_empty();
    for (idx, &arg) in cmdline[..if scan_all { cmdline.len() } else { cmdline.len().min(1) }].iter().enumerate() {
        if (idx == 0 && linux_path_matches_any(arg, &spec.executables, cache))
            || linux_path_matches_any(arg, &spec.payload_paths, cache)
            || (!spec.nix_roots.is_empty() && (
                spec.nix_roots.iter().any(|r| arg.starts_with(r))
                || cached_canonicalize(arg, cache).is_some_and(|res| spec.nix_roots.iter().any(|r| res.starts_with(r)))
            ))
        {
            return true;
        }
    }
    appimage_env.is_some_and(|p| linux_path_matches_any(p, &spec.executables, cache))
}

#[cfg(target_os = "linux")]
fn stop_linux_desktop_application(application: &Path, label: &str) -> Result<(), String> {
    let spec = LinuxDesktopStopSpec::for_application(application);
    if let Some(app_id) = spec.flatpak_app_id.as_deref() {
        let mut kill = Command::new("flatpak");
        kill.args(["kill", app_id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        configure_background_command(&mut kill);
        sanitize_host_command_environment(&mut kill);
        let _ = command_output_with_timeout(&mut kill, Duration::from_secs(5));
    }
    let cache = std::cell::RefCell::new(HashMap::new());
    let mut tracked = linux_processes_for_spec(&spec, &mut cache.borrow_mut());
    let mut signal_error = None;
    let send_signal = |pids: &[i32], sig: libc::c_int, err_slot: &mut Option<String>| {
        for &pid in pids {
            if let Err(e) = signal_unix_pid(pid, sig, |err| format!("Failed to stop desktop application process {pid}: {err}")) {
                err_slot.get_or_insert(e);
            }
        }
    };
    send_signal(&tracked, libc::SIGTERM, &mut signal_error);
    if wait_until_processes_gone(
        &mut tracked, 50,
        |pid| linux_process_matches_spec(pid, &spec, &mut cache.borrow_mut()),
        || Ok(linux_processes_for_spec(&spec, &mut cache.borrow_mut())),
    )? {
        return Ok(());
    }
    tracked = linux_processes_for_spec(&spec, &mut cache.borrow_mut());
    send_signal(&tracked, libc::SIGKILL, &mut signal_error);
    if wait_until_processes_gone(
        &mut tracked, 10,
        |pid| linux_process_matches_spec(pid, &spec, &mut cache.borrow_mut()),
        || Ok(linux_processes_for_spec(&spec, &mut cache.borrow_mut())),
    )? {
        return Ok(());
    }
    let remaining = linux_processes_for_spec(&spec, &mut cache.borrow_mut());
    if remaining.is_empty() {
        Ok(())
    } else if let Some(error) = signal_error {
        Err(error)
    } else {
        Err(format!("{label} did not close completely; remaining process IDs: {}", remaining.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")))
    }
}

#[cfg(target_os = "linux")]
fn linux_processes_for_spec(spec: &LinuxDesktopStopSpec, cache: &mut HashMap<PathBuf, Option<PathBuf>>) -> Vec<i32> {
    let current = std::process::id() as i32;
    let Ok(entries) = fs::read_dir("/proc") else { return Vec::new(); };
    let mut pids: Vec<i32> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&pid| pid != current && linux_process_matches_spec(pid, spec, cache))
        .collect();
    pids.sort_unstable();
    pids
}

#[cfg(target_os = "linux")]
fn linux_process_matches_spec(pid: i32, spec: &LinuxDesktopStopSpec, cache: &mut HashMap<PathBuf, Option<PathBuf>>) -> bool {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));
    if fs::read_link(proc_dir.join("exe")).ok().as_deref().is_some_and(|p| linux_path_matches_any(p, &spec.executables, cache)) {
        return true;
    }
    let cmd = fs::read(proc_dir.join("cmdline")).ok();
    let args: Vec<&Path> = cmd.as_deref().map(|b| {
        b.split(|&c| c == 0).filter(|a| !a.is_empty()).map(|a| Path::new(OsStr::from_bytes(a))).collect()
    }).unwrap_or_default();
    if linux_process_matches_spec_parts(None, &args, None, spec, cache) {
        return true;
    }
    fs::read(proc_dir.join("environ")).ok().as_deref().and_then(|b| {
        b.split(|&c| c == 0).filter_map(|e| e.strip_prefix(b"APPIMAGE=")).find(|p| !p.is_empty()).map(|p| Path::new(OsStr::from_bytes(p)))
    }).is_some_and(|p| linux_path_matches_any(p, &spec.executables, cache))
}

#[cfg(any(target_os = "linux", test))]
fn linux_nix_desktop_installation_root(application: &Path) -> Option<PathBuf> {
    const MARKERS: &[&str] = &["opencode", "chatgpt", "codex", "claude", "deepseek-harness", "zcode", "workbuddy", "stepcode"];
    application
        .ancestors()
        .find(|a| {
            a.parent() == Some(Path::new("/nix/store"))
                && a.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    let lower = n.to_ascii_lowercase();
                    MARKERS.iter().any(|m| lower.contains(m))
                })
        })
        .map(Path::to_path_buf)
}

fn spawn_detached(mut command: Command, label: &str) -> Result<(), String> {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    configure_background_command(&mut command);
    sanitize_host_command_environment(&mut command);
    command.spawn().map(|_| ()).map_err(|e| format!("Failed to start {label}: {e}"))
}

fn launch_vscode_directory(executable: &Path, directory: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = executable.parent().and_then(Path::parent).map(|r| r.join("Code.exe")).filter(|p| p.is_file())
        .map(Command::new).unwrap_or_else(|| windows_command_for_executable(executable, false));
    #[cfg(target_os = "macos")]
    let mut cmd = match macos_app_bundle(executable) {
        Some(app) => { let mut c = Command::new("open"); c.arg("-a").arg(app); c }
        None => Command::new(executable),
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = Command::new(executable);
    cmd.arg(directory).current_dir(directory);
    spawn_detached(cmd, "VSCode Copilot")
}

fn launch_desktop_agent(executable: &Path, label: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let cmd = { let mut c = Command::new("open"); c.arg(macos_app_bundle(executable).unwrap_or(executable)); c };
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let cmd = Command::new(executable);
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    { let _ = (executable, label); return Err("The current platform does not support desktop agents".into()); }
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    spawn_detached(cmd, label)
}

#[cfg(target_os = "windows")]
fn launch_windows_store_app(app_id: &str, label: &str) -> Result<(), String> {
    let mut cmd = Command::new(windows_explorer_executable());
    cmd.arg(format!("shell:AppsFolder\\{app_id}")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    configure_background_command(&mut cmd);
    cmd.spawn().map(|_| ()).map_err(|e| format!("Failed to start {label}: {e}"))
}

#[cfg(any(target_os = "macos", test))]
fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

#[cfg(target_os = "linux")]
fn linux_cli_terminal_command(
    program: &Path, terminal_args: &[&str], executable: &Path, working_directory: &Path,
    arguments: &[String], env_remove: &[&str], env_set: &[(&str, &str)],
) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(terminal_args).arg(executable).args(arguments).current_dir(working_directory)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    sanitize_host_command_environment(&mut cmd);
    for k in env_remove { cmd.env_remove(k); }
    for (k, v) in env_set { cmd.env(k, v); }
    cmd
}

#[cfg(any(target_os = "windows", test))]
fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|c| e.eq_ignore_ascii_case(c)))
}

#[cfg(any(target_os = "windows", test))]
fn windows_powershell_cli_script(executable: &Path, working_directory: &Path, arguments: &[String]) -> String {
    let dir = windows_powershell_single_quoted_literal(&path_to_string(working_directory));
    if has_ext(executable, &["ps1"]) {
        return format!("Set-Location -LiteralPath {dir}; {}", windows_powershell_script_invocation(executable, arguments));
    }
    let exe = windows_powershell_single_quoted_literal(&path_to_string(executable));
    let encoded_args = arguments.iter().map(|arg| {
        let (mut q, mut bs) = (String::from("\""), 0usize);
        for ch in arg.chars() {
            if ch == '\\' { bs += 1; continue; }
            q.push_str(&"\\".repeat(if ch == '"' { bs * 2 + 1 } else { bs }));
            bs = 0;
            q.push(ch);
        }
        q.push_str(&"\\".repeat(bs * 2));
        q.push('"');
        q
    }).collect::<Vec<_>>().join(" ");
    format!(
        "Set-Location -LiteralPath {dir}; \
         $cpaLaunchInfo = New-Object System.Diagnostics.ProcessStartInfo; \
         $cpaLaunchInfo.FileName = {exe}; $cpaLaunchInfo.WorkingDirectory = {dir}; \
         $cpaLaunchInfo.UseShellExecute = $false; $cpaLaunchInfo.Arguments = {}; \
         $cpaLaunchProcess = [System.Diagnostics.Process]::Start($cpaLaunchInfo); \
         try {{ $cpaLaunchProcess.WaitForExit(); $global:LASTEXITCODE = $cpaLaunchProcess.ExitCode }} \
         finally {{ $cpaLaunchProcess.Dispose() }}",
        windows_powershell_single_quoted_literal(&encoded_args),
    )
}

#[cfg(any(target_os = "windows", test))]
fn windows_powershell_cli_script_with_env_remove(
    executable: &Path, working_directory: &Path, arguments: &[String], env_remove: &[&str],
) -> String {
    let script = windows_powershell_cli_script(executable, working_directory, arguments);
    if env_remove.is_empty() {
        return script;
    }
    let removals = env_remove
        .iter()
        .map(|k| format!("Remove-Item -LiteralPath {} -ErrorAction SilentlyContinue", windows_powershell_single_quoted_literal(&format!("Env:{k}"))))
        .collect::<Vec<_>>()
        .join("; ");
    format!("{removals}; {script}")
}

#[cfg(any(target_os = "windows", test))]
fn windows_terminal_cmd_line_with_env_remove(executable: &Path, env_remove: &[&str]) -> String {
    let mut parts: Vec<String> = env_remove.iter().map(|k| format!("set {k}=")).collect();
    let escaped = path_to_string(executable).replace('"', "\"\"");
    if has_ext(executable, &["cmd", "bat"]) {
        parts.push(format!("call \"{escaped}\""));
    } else {
        parts.push(format!("\"{escaped}\""));
    }
    parts.join("& ")
}

#[cfg(any(windows, test))]
fn windows_encoded_cli_launch_arguments_with_env_remove(
    executable: &Path, working_directory: &Path, arguments: &[String], terminal: &str, env_remove: &[&str],
) -> Vec<String> {
    let script = windows_powershell_cli_script_with_env_remove(executable, working_directory, arguments, env_remove);
    let mut args = vec!["-NoLogo".into(), "-NoProfile".into()];
    if terminal != "cmd" { args.push("-NoExit".into()); }
    if has_ext(executable, &["ps1"]) { args.extend(["-ExecutionPolicy".into(), "Bypass".into()]); }
    args.extend(["-EncodedCommand".into(), windows_encoded_script(&script)]);
    args
}

#[cfg(any(windows, test))]
#[allow(dead_code)]
fn windows_encoded_cli_launch_arguments(executable: &Path, working_directory: &Path, arguments: &[String], terminal: &str) -> Vec<String> {
    windows_encoded_cli_launch_arguments_with_env_remove(executable, working_directory, arguments, terminal, &[])
}

#[cfg(target_os = "windows")]
fn windows_cli_launch_command(
    executable: &Path, label: &str, working_directory: &Path, arguments: &[String], terminal: &str, env_remove: &[&str],
) -> Result<Command, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    let wt_env_remove = if terminal == "windows-terminal" { env_remove } else { &[] };
    let mut cmd = if !arguments.is_empty() {
        let (lit_exe, lit_args) = windows_literal_cli_invocation(executable, arguments)?;
        let mut c = match terminal {
            "windows-terminal" => {
                let mut c = Command::new(program_on_path("wt.exe").ok_or("Windows Terminal not found")?);
                c.args(["-d", &path_to_string(working_directory), "--"]).arg(windows_powershell_executable());
                c
            }
            "cmd" => { let mut c = Command::new(windows_command_processor()); c.args(["/D", "/K"]).arg(windows_powershell_executable()); c }
            "auto" | "powershell" => Command::new(windows_powershell_executable()),
            _ => return Err(format!("Failed to start {label}: selected terminal is unsupported")),
        };
        c.args(windows_encoded_cli_launch_arguments_with_env_remove(&lit_exe, working_directory, &lit_args, terminal, wt_env_remove));
        c
    } else {
        match terminal {
            "windows-terminal" => {
                let mut c = Command::new(program_on_path("wt.exe").ok_or_else(|| format!("Failed to start {label}: Windows Terminal not found"))?);
                c.args(["-d", &path_to_string(working_directory), "--"]);
                if !env_remove.is_empty() {
                    c.arg(windows_command_processor()).args(["/D", "/K", &windows_terminal_cmd_line_with_env_remove(executable, env_remove)]);
                } else if has_ext(executable, &["cmd", "bat"]) {
                    c.arg(windows_command_processor()).args(["/D", "/K", "call"]).arg(windows_batch_executable_argument(executable));
                } else { c.arg(executable); }
                c
            }
            "auto" | "powershell" if has_ext(executable, &["cmd", "bat"]) => windows_command_for_executable(executable, true),
            "auto" | "powershell" if has_ext(executable, &["ps1"]) => {
                let mut c = Command::new(windows_powershell_executable());
                c.args(["-NoLogo", "-NoProfile", "-NoExit", "-ExecutionPolicy", "Bypass", "-File"]).arg(executable);
                c
            }
            "auto" | "powershell" => {
                let mut c = Command::new(windows_powershell_executable());
                let script = windows_powershell_cli_script(executable, working_directory, arguments);
                c.args(["-NoLogo", "-NoProfile", "-NoExit", "-Command", &script]);
                c
            }
            "cmd" => {
                let mut c = Command::new(windows_command_processor());
                let line = format!("cd /d \"{}\" && call \"{}\"", path_to_string(working_directory).replace('"', "\"\""), path_to_string(executable).replace('"', "\"\""));
                c.args(["/D", "/K", &line]);
                c
            }
            _ => return Err(format!("Failed to start {label}: selected terminal is unsupported")),
        }
    };
    if terminal != "windows-terminal" { cmd.creation_flags(CREATE_NEW_CONSOLE); }
    Ok(cmd)
}

fn launch_cli_agent(
    executable: &Path, label: &str, working_directory: &Path, arguments: &[String],
    env_remove: &[&str], env_set: &[(&str, &str)], terminal: &str,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let removals = env_remove.iter().map(|k| format!("-u {}", shell_single_quote(k))).collect::<Vec<_>>().join(" ");
        let assigns = env_set.iter().map(|(k, v)| format!("{}={}", shell_single_quote(k), shell_single_quote(v))).collect::<Vec<_>>().join(" ");
        let invoc = std::iter::once(shell_single_quote(&path_to_string(executable)))
            .chain(arguments.iter().map(|a| shell_single_quote(a))).collect::<Vec<_>>().join(" ");
        let escaped = applescript_escape(&format!("cd {} && exec env {removals} {assigns} {invoc}", shell_single_quote(&path_to_string(working_directory))));
        let script = match terminal {
            "iterm2" => format!("tell application \"iTerm2\"\nactivate\nset newWindow to (create window with default profile)\ntell current session of newWindow\nwrite text \"{escaped}\"\nend tell\nend tell"),
            "ghostty" => format!("tell application \"Ghostty\"\nactivate\nset surfaceConfig to new surface configuration\nset initial input of surfaceConfig to \"{escaped}\\n\"\nnew window with configuration surfaceConfig\nend tell"),
            "auto" | "terminal" => format!("tell application \"Terminal\"\nactivate\ndo script \"{escaped}\"\nend tell"),
            _ => return Err(format!("Failed to start {label}: selected terminal is unsupported")),
        };
        let out = Command::new("osascript").args(["-e", &script]).output().map_err(|e| format!("Failed to start {label} terminal: {e}"))?;
        return if out.status.success() { Ok(()) } else { Err(format!("Failed to start {label} terminal: {}", String::from_utf8_lossy(&out.stderr).trim())) };
    }
    #[cfg(target_os = "linux")]
    {
        let mut last_error = None;
        for &(id, program, term_args, _) in linux_terminal_definitions() {
            if (terminal != "auto" && id != terminal) || program_on_path(program).is_none() { continue; }
            match linux_cli_terminal_command(Path::new(program), term_args, executable, working_directory, arguments, env_remove, env_set).spawn() {
                Ok(_) => return Ok(()),
                Err(e) => last_error = Some(e.to_string()),
            }
        }
        return Err(match last_error {
            Some(e) => format!("Failed to start {label}: {e}"),
            None if terminal != "auto" => format!("Failed to start {label}: selected terminal not found"),
            None => format!("Failed to start {label}: no available terminal program found"),
        });
    }
    #[cfg(target_os = "windows")]
    {
        let mut cmd = windows_cli_launch_command(executable, label, working_directory, arguments, terminal, env_remove)?;
        cmd.current_dir(working_directory);
        for k in env_remove { cmd.env_remove(k); }
        for (k, v) in env_set { cmd.env(k, v); }
        return cmd.spawn().map(|_| ()).map_err(|e| format!("Failed to start {label}: {e}"));
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (executable, working_directory, arguments, env_remove, env_set, terminal);
        Err(format!("The current platform does not support launching {label}"))
    }
}

#[cfg(test)]
mod tests;
