use super::*;
use std::net::TcpListener;

#[ecpa_macros::ecpa_command]
pub(crate) async fn launch_agent(
    remote: crate::runtime::State<'_, crate::remote_cpa::RemoteCpaState>,
    target_revision: Option<u32>,
    api_key: Option<String>,
    config_directories: Option<AgentConfigDirectories>,
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    deepseek_process_state: crate::runtime::State<'_, DeepSeekHarnessProcessState>,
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
    remote.agent_operation(target_revision, api_key, AGENT_CONFIG_DIRECTORIES.scope(directories, async move {
    let custom_arguments = parse_custom_launch_arguments(custom_arguments.as_deref())?;
    if target.as_deref() == Some("app") && !custom_arguments.is_empty() {
        return Err("Custom startup arguments are only supported for CLI launches".into());
    }
    if client.trim().eq_ignore_ascii_case("deepseek-harness") {
        validate_deepseek_custom_arguments(&custom_arguments)?;
    }
    let home = app
        .path()
        .home_dir()
        .map_err(|error| format!("Failed to get user directory: {error}"))?;
    let config = gui_config_state.snapshot()?;
    let requested_target = target
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if deepseek_harness_options.is_some() && !client.trim().eq_ignore_ascii_case("deepseek-harness")
    {
        return Err("DeepSeek Harness launch options cannot be used with other clients".to_string());
    }

    if client.trim().eq_ignore_ascii_case(PI_AGENT_ID) {
        if requested_target.is_some_and(|value| value != "cli") {
            return Err("Pi supports only CLI launch mode".to_string());
        }
        let executable_override = executable_path.as_deref().map(Path::new);
        let status = inspect_pi_provider_status_with_executable(&home, config.port, effective_agent_api_key(&config), executable_override);
        if !status.installed {
            return Err("Pi CLI was not detected. Install Pi and detect it again".to_string());
        }
        let executable = executable_override.filter(|path| path.is_file()).map(Path::to_path_buf)
            .or_else(|| find_pi_executable(&home))
            .ok_or_else(|| "Pi CLI executable not found".to_string())?;
        let launch_directory = resolve_launch_directory(working_directory.as_deref(), &home)?;
        return launch_cli_agent(
            &executable,
            PI_AGENT_NAME,
            &launch_directory,
            &custom_arguments,
            &[],
            &[],
            &terminal,
        );
    }

    let client = AgentClient::parse(&client)?;
    if !client.supported_platform() {
        return Err(format!("The current platform does not support launching {}", client.name()));
    }
    let executable_override = executable_path.as_deref().map(Path::new);
    let desktop_override = desktop_executable_path.as_deref().map(Path::new);
    let (status, detected_executable) = inspect_agent_config_and_executable(client, &home, config.port, effective_agent_api_key(&config), executable_override, desktop_override);
    if !status.installed {
        if client == AgentClient::Codex {
            if let Some(error) = status.error {
                return Err(error);
            }
        }
        return Err(format!("{} was not detected. Install it and detect it again", client.name()));
    }
    let default_target = status
        .launch_targets
        .first()
        .map(|target| target.id.as_str())
        .unwrap_or("cli");
    let requested_target = requested_target.unwrap_or(default_target);
    if requested_target != "cli" && !custom_arguments.is_empty() {
        return Err("Custom startup arguments are only supported for CLI launches".into());
    }
    match (client, requested_target) {
        (AgentClient::ClaudeDesktop, "app") => launch_claude_desktop(&home, executable_override),
        (AgentClient::AntigravityCli, "cli")
            if antigravity_has_marker(client, &agent_config_paths(client, &home))? => {
            validate_managed_antigravity_arguments(&custom_arguments)?;
            if !status.configured {
                return Err("Antigravity CLI configuration does not match CPA. Apply the configuration again".into());
            }
            let executable = env::current_exe().map_err(|_| "Unable to locate CPA launch adapter")?;
            let directory = resolve_launch_directory(working_directory.as_deref(), &home)?;
            let mut arguments = antigravity_cli_helper_arguments(&home);
            arguments.extend(custom_arguments);
            launch_cli_agent(&executable, client.name(), &directory, &arguments, &[], &[], &terminal)
        }
        (AgentClient::CopilotCli, "cli") if copilot_has_marker(client, &agent_config_paths(client, &home))? => {
            if !status.configured { return Err("Copilot CLI configuration does not match CPA. Apply it again".into()); }
            let executable = executable_override.filter(|p| p.is_file()).map(Path::to_path_buf)
                .or_else(|| find_agent_executable(client, &home)).ok_or("Copilot CLI not found")?;
            let adapter = env::current_exe().map_err(|_| "Unable to locate CPA launch adapter")?;
            let directory = resolve_launch_directory(working_directory.as_deref(), &home)?;
            let mut args = vec!["--cpa-copilot-cli".into(), path_to_string(&agent_config_paths(client, &home)[0]), path_to_string(&executable)];
            args.extend(custom_arguments);
            launch_cli_agent(&adapter, client.name(), &directory, &args, &[], &[], &terminal)
        }
        (AgentClient::VscodeCopilot, "app") => {
            let executable = executable_override.filter(|p| p.is_file()).map(Path::to_path_buf)
                .or_else(|| find_agent_executable(client, &home)).ok_or("VS Code not found")?;
            let directory = resolve_launch_directory(working_directory.as_deref(), &home)?;
            launch_vscode_directory(&executable, &directory)
        }
        (AgentClient::StepCode, "app") => {
            let executable = manual_desktop_path(executable_override).map(Path::to_path_buf)
                .or_else(|| find_stepcode_desktop_executable(&home))
                .ok_or_else(|| "StepCode application not found".to_string())?;
            launch_desktop_agent(&executable, client.name())
        }
        (AgentClient::WorkBuddy, "app") => {
            let executable = manual_desktop_path(executable_override).map(Path::to_path_buf)
                .or_else(|| find_workbuddy_desktop_executable(&home))
                .ok_or_else(|| "WorkBuddy application not found".to_string())?;
            launch_desktop_agent(&executable, client.name())
        }
        (AgentClient::ZCode, "app") => {
            let executable = manual_desktop_path(executable_override).map(Path::to_path_buf)
                .or_else(|| find_zcode_desktop_executable(&home))
                .ok_or_else(|| "ZCode application not found".to_string())?;
            launch_desktop_agent(&executable, client.name())
        }
        (AgentClient::Codex, "app") => {
            launch_codex_desktop(&home, desktop_override)
        }
        (AgentClient::OpenCode, "app") => launch_opencode_desktop(&home, desktop_override),
        (AgentClient::DeepSeekHarness, "app") => {
            let executable = manual_desktop_path(desktop_override).map(Path::to_path_buf)
                .or_else(|| find_deepseek_harness_desktop_application(&home))
                .ok_or_else(|| "DeepSeek Harness Desktop application not found".to_string())?;
            launch_desktop_agent(&executable, "DeepSeek Harness Desktop")
        }
        (AgentClient::ClaudeDesktop | AgentClient::ZCode | AgentClient::WorkBuddy | AgentClient::StepCode, "cli") => {
            Err(format!("{} does not support CLI launch mode", client.name()))
        }
        (AgentClient::Codex, "cli") => {
            let plan = prepare_codex_cli_launch(&home, &status, detected_executable, &custom_arguments)?;
            let launch_directory = resolve_launch_directory(working_directory.as_deref(), &home)?;
            let path = plan.environment_path.to_string_lossy();
            launch_cli_agent(
                &plan.executable,
                client.name(),
                &launch_directory,
                &plan.arguments,
                &[],
                &[("PATH", path.as_ref())],
                &terminal,
            )
        }
        (_, "cli") => {
            let executable = executable_override.filter(|path| path.is_file()).map(Path::to_path_buf)
                .or_else(|| find_agent_executable(client, &home))
                .ok_or_else(|| status.error.clone().unwrap_or_else(|| format!("Executable for {} not found", client.name())))?;
            let launch_directory = resolve_launch_directory(working_directory.as_deref(), &home)?;
            if client == AgentClient::DeepSeekHarness {
                let mode = deepseek_harness_launch_mode(deepseek_harness_options.as_ref())?;
                let arguments = deepseek_harness_arguments_with_custom(
                    deepseek_harness_options.as_ref(), &custom_arguments,
                )?;
                return launch_managed_deepseek_harness(
                    deepseek_process_state.inner(),
                    &executable,
                    &launch_directory,
                    &arguments,
                    &mode,
                    deepseek_harness_options.as_ref(),
                );
            }
            let environment_to_remove = if client == AgentClient::ClaudeCode {
                &["ANTHROPIC_API_KEY"][..]
            } else {
                &[]
            };
            let mut arguments = agent_cli_launch_arguments(client, deepseek_harness_options.as_ref())?;
            arguments.extend(custom_arguments);
            launch_cli_agent(
                &executable,
                client.name(),
                &launch_directory,
                &arguments,
                environment_to_remove,
                &[],
                &terminal,
            )
        }
        (_, "app") => Err(format!("{} does not support desktop App launch mode", client.name())),
        _ => Err("Unsupported agent launch mode".to_string()),
    }
    })).await
}

#[derive(Debug)]
pub(crate) struct CodexCliLaunchPlan {
    pub(crate) executable: PathBuf,
    pub(crate) arguments: Vec<String>,
    pub(crate) environment_path: std::ffi::OsString,
}

pub(crate) fn prepare_codex_cli_launch(
    home: &Path,
    status: &AgentConfigStatus,
    detected_executable: Option<PathBuf>,
    custom_arguments: &[String],
) -> Result<CodexCliLaunchPlan, String> {
    let executable = detected_executable.ok_or_else(|| status.error.clone()
        .unwrap_or_else(|| "Executable for Codex not found".to_string()))?;
    let environment_path = agent_command_path(home, &executable)?;
    let mut arguments = agent_cli_launch_arguments(AgentClient::Codex, None)?;
    arguments.extend_from_slice(custom_arguments);
    #[cfg(windows)]
    let (executable, arguments) = if !arguments.is_empty() {
        let directories = env::split_paths(&environment_path).collect::<Vec<_>>();
        let node = find_named_agent_executable_in_directories(&directories, &["node"]);
        windows_literal_cli_invocation_with_node(&executable, &arguments, node.as_deref())?
    } else { (executable, arguments) };
    Ok(CodexCliLaunchPlan { executable, arguments, environment_path })
}


fn parse_custom_launch_arguments(source: Option<&str>) -> Result<Vec<String>, String> {
    let source = source.unwrap_or_default();
    if source.chars().any(|character| character.is_ascii_control() && character != '\t') {
        return Err("Startup arguments cannot contain newlines or control characters".into());
    }
    shlex::split(source).ok_or_else(|| "Startup arguments contain an unclosed quote or trailing escape".into())
}

fn validate_deepseek_custom_arguments(arguments: &[String]) -> Result<(), String> {
    if arguments.iter().any(|argument| matches!(argument.split('=').next().unwrap_or_default(),
        "--profile" | "--patch" | "--host" | "--port" | "--trusted-host" | "--no-open" | "--open")) {
        return Err("Use the structured DeepSeek Harness controls for profile, patch, host, port, trusted-host and browser options".into());
    }
    Ok(())
}

fn deepseek_harness_arguments_with_custom(
    options: Option<&DeepSeekHarnessLaunchOptions>,
    custom_arguments: &[String],
) -> Result<Vec<String>, String> {
    validate_deepseek_custom_arguments(custom_arguments)?;
    let mut arguments = build_deepseek_harness_launch_arguments(options)?;
    let task = if deepseek_harness_launch_mode(options)? == "headless" {
        arguments.pop()
    } else {
        None
    };
    arguments.extend_from_slice(custom_arguments);
    arguments.extend(task);
    Ok(arguments)
}

fn deepseek_harness_launch_mode(
    options: Option<&DeepSeekHarnessLaunchOptions>,
) -> Result<String, String> {
    let mode = options
        .map(|options| options.mode.trim().to_ascii_lowercase())
        .filter(|mode| !mode.is_empty())
        .unwrap_or_else(|| "web".to_string());
    if matches!(
        mode.as_str(),
        "web" | "headless" | "acp" | "sdk" | "sdk-minimal" | "custom"
    ) {
        Ok(mode)
    } else {
        Err(format!("Unsupported DeepSeek Harness launch mode: {mode}"))
    }
}

fn agent_cli_launch_arguments(
    client: AgentClient,
    deepseek_harness_options: Option<&DeepSeekHarnessLaunchOptions>,
) -> Result<Vec<String>, String> {
    if client != AgentClient::DeepSeekHarness {
        if deepseek_harness_options.is_some() {
            return Err("DeepSeek Harness launch options cannot be used with other clients".to_string());
        }
        return Ok(Vec::new());
    }

    build_deepseek_harness_launch_arguments(deepseek_harness_options)
}

fn build_deepseek_harness_launch_arguments(
    options: Option<&DeepSeekHarnessLaunchOptions>,
) -> Result<Vec<String>, String> {
    let mode = deepseek_harness_launch_mode(options)?;
    let profile = match mode.as_str() {
        "web" | "headless" | "acp" | "sdk" | "sdk-minimal" => mode.as_str(),
        "custom" => validate_deepseek_harness_profile(
            options
                .and_then(|options| options.profile.as_deref())
                .unwrap_or_default(),
        )?,
        _ => return Err(format!("Unsupported DeepSeek Harness launch mode: {mode}")),
    };
    let mut arguments = if profile == "web" {
        vec!["web".to_string()]
    } else {
        vec!["--profile".to_string(), profile.to_string()]
    };

    if let Some(options) = options {
        for patch in &options.patches {
            arguments.push("--patch".to_string());
            arguments.push(validate_deepseek_harness_argument(patch, "Patch path")?);
        }
    }

    match mode.as_str() {
        "web" => {
            if let Some(host) = options
                .and_then(|options| options.web_host.as_deref())
                .map(str::trim)
                .filter(|host| !host.is_empty())
            {
                arguments.push("--host".to_string());
                arguments.push(validate_deepseek_harness_argument(host, "Web host")?);
            }
            if let Some(port) = options.and_then(|options| options.web_port) {
                arguments.push("--port".to_string());
                arguments.push(port.to_string());
            }
            if options.and_then(|options| options.open_browser) == Some(false) {
                arguments.push("--no-open".to_string());
            }
            if let Some(options) = options {
                for authority in &options.trusted_hosts {
                    arguments.push("--trusted-host".to_string());
                    arguments.push(validate_deepseek_harness_argument(
                        authority,
                        "trusted host",
                    )?);
                }
            }
        }
        "headless" => {
            let task = options
                .and_then(|options| options.task.as_deref())
                .unwrap_or_default();
            arguments.push(validate_deepseek_harness_argument(task, "Headless task")?);
        }
        "acp" | "sdk" | "sdk-minimal" | "custom" => {}
        _ => unreachable!(),
    }
    Ok(arguments)
}

impl DeepSeekHarnessProcessState {
    fn status(&self) -> Result<DeepSeekHarnessProcessStatus, String> {
        let mut process = self
            .process
            .lock()
            .map_err(|_| "DeepSeek Harness process status lock is poisoned".to_string())?;
        let Some(managed) = process.as_mut() else {
            return Ok(DeepSeekHarnessProcessStatus::default());
        };
        match managed.child.try_wait() {
            Ok(None) => Ok(DeepSeekHarnessProcessStatus {
                running: true,
                pid: Some(managed.child.id()),
                mode: Some(managed.mode.clone()),
            }),
            Ok(Some(_)) => {
                *process = None;
                Ok(DeepSeekHarnessProcessStatus::default())
            }
            Err(error) => Err(format!("Failed to check DeepSeek Harness process status: {error}")),
        }
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_deepseek_harness_process_status(
    process_state: crate::runtime::State<'_, DeepSeekHarnessProcessState>,
) -> Result<DeepSeekHarnessProcessStatus, String> {
    process_state.status()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn stop_deepseek_harness_process(
    process_state: crate::runtime::State<'_, DeepSeekHarnessProcessState>,
) -> Result<DeepSeekHarnessProcessStatus, String> {
    stop_managed_deepseek_harness(process_state.inner())?;
    process_state.status()
}

fn launch_managed_deepseek_harness(
    process_state: &DeepSeekHarnessProcessState,
    executable: &Path,
    working_directory: &Path,
    arguments: &[String],
    mode: &str,
    options: Option<&DeepSeekHarnessLaunchOptions>,
) -> Result<(), String> {
    let mut process = process_state
        .process
        .lock()
        .map_err(|_| "DeepSeek Harness process status lock is poisoned".to_string())?;
    if let Some(managed) = process.as_mut() {
        match managed.child.try_wait() {
            Ok(None) => {
                return Err(format!(
                    "DeepSeek Harness is already running (PID {}). Stop the current process first",
                    managed.child.id()
                ));
            }
            Ok(Some(_)) => *process = None,
            Err(error) => return Err(format!("Failed to check DeepSeek Harness process status: {error}")),
        }
    }

    if mode == "web" {
        ensure_deepseek_harness_web_endpoint_available(options)?;
    }

    let child = spawn_managed_deepseek_harness(executable, working_directory, arguments)?;
    *process = Some(ManagedDeepSeekHarnessProcess {
        child,
        mode: mode.to_string(),
        launch: DeepSeekHarnessLaunchSnapshot {
            executable: executable.to_path_buf(),
            working_directory: working_directory.to_path_buf(),
            arguments: arguments.to_vec(),
            options: options.cloned(),
        },
    });
    Ok(())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_deepseek_harness_process(
    app: crate::runtime::AppHandle,
) -> Result<DeepSeekHarnessProcessStatus, String> {
    crate::runtime::async_runtime::spawn_blocking(move || {
        restart_managed_deepseek_harness(app.state::<DeepSeekHarnessProcessState>().inner())
    })
    .await
    .map_err(|error| format!("DeepSeek Harness Web restart task failed: {error}"))?
}

fn restart_managed_deepseek_harness(
    process_state: &DeepSeekHarnessProcessState,
) -> Result<DeepSeekHarnessProcessStatus, String> {
    restart_managed_deepseek_harness_with(
        process_state,
        terminate_deepseek_harness_process_tree,
        spawn_managed_deepseek_harness,
    )
}

fn restart_managed_deepseek_harness_with(
    process_state: &DeepSeekHarnessProcessState,
    stop: impl FnOnce(&mut Child) -> Result<(), String>,
    spawn: impl FnOnce(&Path, &Path, &[String]) -> Result<Child, String>,
) -> Result<DeepSeekHarnessProcessStatus, String> {
    let mut process = process_state
        .process
        .lock()
        .map_err(|_| "DeepSeek Harness process status lock is poisoned".to_string())?;
    let managed = process
        .as_mut()
        .ok_or_else(|| "No DeepSeek Harness Web service is running".to_string())?;
    if managed
        .child
        .try_wait()
        .map_err(|error| format!("Failed to check DeepSeek Harness process status: {error}"))?
        .is_some()
    {
        *process = None;
        return Err("DeepSeek Harness Web has exited. Start it again".to_string());
    }
    if managed.mode != "web" {
        return Err("Only Web mode supports restart".to_string());
    }
    let launch = managed.launch.clone();
    if !launch.executable.is_file() || !launch.working_directory.is_dir() {
        return Err("DeepSeek Harness launcher or working directory no longer exists".to_string());
    }
    stop(&mut managed.child)?;
    *process = None;
    ensure_deepseek_harness_web_endpoint_available(launch.options.as_ref())?;
    let child = spawn(
        &launch.executable,
        &launch.working_directory,
        &launch.arguments,
    )?;
    let status = DeepSeekHarnessProcessStatus {
        running: true,
        pid: Some(child.id()),
        mode: Some("web".to_string()),
    };
    *process = Some(ManagedDeepSeekHarnessProcess {
        child,
        mode: "web".to_string(),
        launch,
    });
    Ok(status)
}

fn ensure_deepseek_harness_web_endpoint_available(
    options: Option<&DeepSeekHarnessLaunchOptions>,
) -> Result<(), String> {
    let port = options
        .and_then(|options| options.web_port)
        .unwrap_or(DEEPSEEK_HARNESS_DEFAULT_WEB_PORT);
    if port == 0 {
        return Ok(());
    }
    let host = options
        .and_then(|options| options.web_host.as_deref())
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .unwrap_or("127.0.0.1");
    let listener = TcpListener::bind((host, port)).map_err(|error| {
        if error.kind() == io::ErrorKind::AddrInUse {
            format!(
                "DeepSeek Harness Web address {host}:{port} is in use. Stop the existing service or choose another port"
            )
        } else {
            format!("Cannot use DeepSeek Harness Web address {host}:{port}: {error}")
        }
    })?;
    drop(listener);
    Ok(())
}

fn spawn_managed_deepseek_harness(
    executable: &Path,
    working_directory: &Path,
    arguments: &[String],
) -> Result<Child, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        let mut command = windows_literal_cli_command(executable, arguments)?;
        command
            .current_dir(working_directory)
            .creation_flags(
                (if cfg!(test) {
                    0x0800_0000
                } else {
                    CREATE_NEW_CONSOLE
                }) | CREATE_NEW_PROCESS_GROUP,
            );
        return command
            .spawn()
            .map_err(|error| format!("Failed to start DeepSeek Harness: {error}"));
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        let mut command = Command::new(executable);
        command
            .args(arguments)
            .current_dir(working_directory)
            .process_group(0);
        sanitize_host_command_environment(&mut command);
        return command
            .spawn()
            .map_err(|error| format!("Failed to start DeepSeek Harness: {error}"));
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = (executable, working_directory, arguments);
        Err("The current platform does not support managed DeepSeek Harness startup".to_string())
    }
}

pub(crate) fn stop_managed_deepseek_harness(
    process_state: &DeepSeekHarnessProcessState,
) -> Result<(), String> {
    let mut process = process_state
        .process
        .lock()
        .map_err(|_| "DeepSeek Harness process status lock is poisoned".to_string())?;
    let Some(managed) = process.as_mut() else {
        return Ok(());
    };
    if managed
        .child
        .try_wait()
        .map_err(|error| format!("Failed to check DeepSeek Harness process status: {error}"))?
        .is_some()
    {
        *process = None;
        return Ok(());
    }
    terminate_deepseek_harness_process_tree(&mut managed.child)?;
    *process = None;
    Ok(())
}

fn terminate_deepseek_harness_process_tree(child: &mut Child) -> Result<(), String> {
    #[cfg(windows)]
    {
        let process_id = child.id().to_string();
        let mut command = Command::new("taskkill");
        command
            .args(["/PID", &process_id, "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_background_command(&mut command);
        let status = command
            .status()
            .map_err(|error| format!("Failed to stop DeepSeek Harness process tree: {error}"))?;
        if !status.success() {
            return Err(format!(
                "Failed to stop DeepSeek Harness process tree: PID {process_id}"
            ));
        }
        let _ = child.wait();
        return Ok(());
    }

    #[cfg(unix)]
    {
        let pid = child.id();
        let Ok(pgid) = libc::pid_t::try_from(pid) else {
            return Err(format!(
                "Failed to stop DeepSeek Harness process group: invalid PID {pid}"
            ));
        };
        if pgid <= 1 {
            return Err(format!(
                "Failed to stop DeepSeek Harness process group: invalid PID {pid}"
            ));
        }
        let signal_group = |signal: libc::c_int, action: &str| -> Result<(), String> {
            let result = unsafe { libc::kill(-pgid, signal) };
            if result == 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            Err(format!(
                "Failed to {action} DeepSeek Harness process group: PID {pid} ({error})"
            ))
        };
        signal_group(libc::SIGTERM, "stop")?;
        for _ in 0..20 {
            match child.try_wait() {
                Ok(Some(_)) => return Ok(()),
                Ok(None) => thread::sleep(Duration::from_millis(100)),
                Err(error) => {
                    return Err(format!("Failed to check DeepSeek Harness process status: {error}"));
                }
            }
        }
        signal_group(libc::SIGKILL, "force-stop")?;
        child
            .wait()
            .map_err(|error| format!("Failed while waiting for DeepSeek Harness process to exit: {error}"))?;
        return Ok(());
    }

    #[cfg(not(any(windows, unix)))]
    {
        child
            .kill()
            .map_err(|error| format!("Failed to stop DeepSeek Harness process: {error}"))?;
        child
            .wait()
            .map_err(|error| format!("Failed while waiting for DeepSeek Harness process to exit: {error}"))?;
        Ok(())
    }
}

fn validate_deepseek_harness_profile(profile: &str) -> Result<&str, String> {
    let profile = profile.trim();
    if profile.is_empty() {
        return Err("Enter a DeepSeek Harness profile name".to_string());
    }
    if matches!(profile, "." | "..")
        || !profile.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
    {
        return Err(
            "DeepSeek Harness profile name may contain only letters, numbers, periods, hyphens, and underscores".to_string(),
        );
    }
    Ok(profile)
}

fn validate_deepseek_harness_argument(value: &str, label: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("{label} cannot be empty"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{label} cannot contain control characters"));
    }
    Ok(value.to_string())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_codex_app(app: crate::runtime::AppHandle) -> Result<(), String> {
    restart_agent_app(app, "codex".to_string(), None).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_opencode_app(app: crate::runtime::AppHandle) -> Result<(), String> {
    restart_agent_app(app, "opencode".to_string(), None).await
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_agent_app(
    app: crate::runtime::AppHandle,
    client: String,
    executable_path: Option<String>,
) -> Result<(), String> {
    let client = AgentClient::parse(&client)?;
    if !matches!(
        client,
        AgentClient::Codex
            | AgentClient::OpenCode
            | AgentClient::DeepSeekHarness
            | AgentClient::ClaudeDesktop
            | AgentClient::ZCode
            | AgentClient::WorkBuddy
            | AgentClient::StepCode
    ) {
        return Err(format!("{} does not support restarting the desktop application", client.name()));
    }
    let home = app
        .path()
        .home_dir()
        .map_err(|error| format!("Failed to get user directory: {error}"))?;
    crate::runtime::async_runtime::spawn_blocking(move || {
        let executable_override = executable_path.as_deref().map(Path::new);
        let target = find_desktop_restart_target(client, &home, executable_override)?;
        match client {
            AgentClient::Codex => stop_codex_desktop(&target)?,
            AgentClient::OpenCode => {
                match &target {
                    DesktopAppTarget::Application(path) => stop_opencode_desktop(path)?,
                    #[cfg(target_os = "windows")]
                    DesktopAppTarget::WindowsAppId(_) => {
                        return Err("Invalid OpenCode desktop installation type".to_string());
                    }
                }
            }
            _ => stop_other_desktop(&target, client.name())?,
        }
        match &target {
            DesktopAppTarget::Application(path) => launch_desktop_agent(path, client.name()),
            #[cfg(target_os = "windows")]
            DesktopAppTarget::WindowsAppId(app_id) => {
                launch_windows_store_app(app_id, client.name())
            }
        }
    })
    .await
    .map_err(|error| format!("Desktop application restart task failed: {error}"))?
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_codex_cli_daemon_running(
    app: crate::runtime::AppHandle,
    executable_path: Option<String>,
) -> Result<bool, String> {
    let home = app
        .path()
        .home_dir()
        .map_err(|error| format!("Failed to get user directory: {error}"))?;
    crate::runtime::async_runtime::spawn_blocking(move || {
        codex_cli_daemon_running(&home, executable_path.as_deref().map(Path::new))
    })
    .await
    .map_err(|error| format!("Codex CLI background service check task failed: {error}"))?
}

static CODEX_CLI_DAEMON_RESTARTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct CodexCliDaemonRestartGuard;

impl Drop for CodexCliDaemonRestartGuard {
    fn drop(&mut self) {
        CODEX_CLI_DAEMON_RESTARTING.store(false, std::sync::atomic::Ordering::Release);
    }
}

// A second `daemon restart` issued while Codex is still draining the first would restart the
// replacement daemon as well, so only one restart may run at a time across all windows.
fn begin_codex_cli_daemon_restart() -> Option<CodexCliDaemonRestartGuard> {
    CODEX_CLI_DAEMON_RESTARTING
        .compare_exchange(false, true, std::sync::atomic::Ordering::Acquire, std::sync::atomic::Ordering::Relaxed)
        .ok()
        .map(|_| CodexCliDaemonRestartGuard)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn restart_codex_cli_daemon(
    app: crate::runtime::AppHandle,
    executable_path: Option<String>,
) -> Result<(), String> {
    let home = app
        .path()
        .home_dir()
        .map_err(|error| format!("Failed to get user directory: {error}"))?;
    let guard = begin_codex_cli_daemon_restart()
        .ok_or_else(|| "A Codex CLI background service restart is already in progress".to_string())?;
    crate::runtime::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        restart_codex_cli_daemon_process(&home, executable_path.as_deref().map(Path::new))
    })
    .await
    .map_err(|error| format!("Codex CLI background service restart task failed: {error}"))?
}

fn codex_cli_daemon_running(home: &Path, executable_override: Option<&Path>) -> Result<bool, String> {
    let mut command = codex_cli_daemon_command(home, executable_override, "version")?;
    let output = command_output_with_timeout(&mut command, Duration::from_secs(10))
        .map_err(|error| format!("Failed to check the Codex CLI background service: {error}"))?
        .ok_or_else(|| "Checking the Codex CLI background service timed out".to_string())?;
    parse_codex_cli_daemon_status(output.status.success(), &output.stdout, &output.stderr)
}

fn parse_codex_cli_daemon_status(
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<bool, String> {
    if !success {
        let detail = String::from_utf8_lossy(stderr).trim().to_string();
        // A stopped daemon leaves no listener on the control socket: ENOENT, or connection
        // refused on macOS (61), Linux (111) and Windows (10061).
        if detail.contains("failed to connect to ")
            && detail.contains("app-server-control.sock")
            && [2, 61, 111, 10061]
                .iter()
                .any(|code| detail.contains(&format!("(os error {code})")))
        {
            return Ok(false);
        }
        let detail = if detail.is_empty() {
            String::from_utf8_lossy(stdout).trim().to_string()
        } else {
            detail
        };
        return Err(format!(
            "Failed to check the Codex CLI background service{}",
            if detail.is_empty() { String::new() } else { format!(": {detail}") }
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(stdout).map_err(|error| {
        format!("Invalid Codex CLI background service status response: {error}")
    })?;
    match value.get("status").and_then(serde_json::Value::as_str) {
        Some("running") => Ok(true),
        _ => Err("Unexpected Codex CLI background service status response".to_string()),
    }
}

fn restart_codex_cli_daemon_process(home: &Path, executable_override: Option<&Path>) -> Result<(), String> {
    let mut command = codex_cli_daemon_command(home, executable_override, "restart")?;
    // Codex drains running turns before it force-stops the old daemon, which alone can take about a
    // minute, so a shorter limit reports a timeout while the restart is still in progress.
    let output = command_output_with_timeout(&mut command, Duration::from_secs(150))
        .map_err(|error| format!("Failed to restart the Codex CLI background service: {error}"))?
        .ok_or_else(|| "Restarting the Codex CLI background service timed out".to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(format!(
        "Failed to restart the Codex CLI background service{}",
        if detail.is_empty() { String::new() } else { format!(": {detail}") }
    ))
}

fn codex_cli_daemon_command(
    home: &Path,
    executable_override: Option<&Path>,
    action: &str,
) -> Result<Command, String> {
    let executable = resolve_codex_cli(home, executable_override)?
        .map(|resolved| resolved.path)
        .ok_or_else(|| "Executable for Codex not found".to_string())?;
    #[cfg(target_os = "windows")]
    let mut command = windows_command_for_executable(&executable, false);
    #[cfg(not(target_os = "windows"))]
    let mut command = Command::new(&executable);
    command.args(["app-server", "daemon", action]);
    configure_background_command(&mut command);
    configure_agent_command_environment(&mut command, home, &executable)?;
    Ok(command)
}

fn find_desktop_restart_target(
    client: AgentClient,
    home: &Path,
    executable_override: Option<&Path>,
) -> Result<DesktopAppTarget, String> {
    if let Some(path) = manual_desktop_path(executable_override) {
        return Ok(DesktopAppTarget::Application(path.to_path_buf()));
    }
    let target = match client {
        AgentClient::Codex => find_codex_app_installation(home),
        AgentClient::OpenCode => find_opencode_desktop_application(home).map(DesktopAppTarget::Application),
        AgentClient::DeepSeekHarness => {
            find_deepseek_harness_desktop_application(home).map(DesktopAppTarget::Application)
        }
        AgentClient::ZCode => {
            find_zcode_desktop_executable(home).map(DesktopAppTarget::Application)
        }
        AgentClient::StepCode => find_stepcode_desktop_executable(home).map(DesktopAppTarget::Application),
        AgentClient::WorkBuddy => {
            find_workbuddy_desktop_executable(home).map(DesktopAppTarget::Application)
        }
        AgentClient::ClaudeDesktop => {
            let executable = find_claude_desktop_executable(home).map(DesktopAppTarget::Application);
            #[cfg(target_os = "windows")]
            {
                executable
                    .or_else(|| find_windows_claude_app_id().map(DesktopAppTarget::WindowsAppId))
            }
            #[cfg(not(target_os = "windows"))]
            {
                executable
            }
        }
        _ => None,
    };
    target.ok_or_else(|| format!("{} desktop application was not detected. Detect it again", client.name()))
}

#[cfg(target_os = "windows")]
fn stop_other_desktop(target: &DesktopAppTarget, label: &str) -> Result<(), String> {
    let (executable, install_root) = windows_desktop_stop_target(target)?;
    stop_windows_matching_processes(executable.as_deref(), install_root.as_deref(), &[], label)
}

#[cfg(target_os = "macos")]
fn stop_other_desktop(target: &DesktopAppTarget, label: &str) -> Result<(), String> {
    let DesktopAppTarget::Application(path) = target;
    stop_macos_desktop_application(path, label)
}

#[cfg(target_os = "linux")]
fn stop_other_desktop(target: &DesktopAppTarget, label: &str) -> Result<(), String> {
    let DesktopAppTarget::Application(path) = target;
    stop_linux_desktop_application(path, label)
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn stop_other_desktop(_target: &DesktopAppTarget, label: &str) -> Result<(), String> {
    Err(format!("The current platform does not support restarting {label}"))
}

fn resolve_launch_directory(value: Option<&str>, fallback: &Path) -> Result<PathBuf, String> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(fallback.to_path_buf());
    };
    if value.chars().any(char::is_control) {
        return Err("Working directory contains invalid characters".to_string());
    }
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err("Working directory must be an absolute path".to_string());
    }
    if !path.is_dir() {
        return Err(format!("Working directory does not exist: {}", path_to_string(&path)));
    }
    Ok(path)
}

fn launch_codex_desktop(home: &Path, executable_override: Option<&Path>) -> Result<(), String> {
    let target = find_desktop_restart_target(AgentClient::Codex, home, executable_override)?;
    launch_codex_target(&target)
}

fn launch_codex_target(target: &DesktopAppTarget) -> Result<(), String> {
    match target {
        #[cfg(target_os = "windows")]
        DesktopAppTarget::WindowsAppId(app_id) => launch_windows_store_app(app_id, "Codex App"),
        DesktopAppTarget::Application(path) => launch_desktop_agent(path, "Codex App"),
    }
}

#[cfg(target_os = "windows")]
fn stop_codex_desktop(target: &DesktopAppTarget) -> Result<(), String> {
    let (executable, install_root) = windows_desktop_stop_target(target)?;
    stop_windows_matching_processes(
        executable.as_deref(),
        install_root.as_deref(),
        &["ChatGPT.exe", "Codex.exe"],
        "Codex App",
    )
}

#[cfg(target_os = "windows")]
fn stop_opencode_desktop(application: &Path) -> Result<(), String> {
    stop_windows_matching_processes(
        Some(application),
        None,
        &["OpenCode.exe"],
        "OpenCode Desktop",
    )
}

#[cfg(target_os = "macos")]
fn stop_codex_desktop(target: &DesktopAppTarget) -> Result<(), String> {
    let DesktopAppTarget::Application(application) = target;
    stop_macos_desktop_application(application, "Codex App")
}

#[cfg(target_os = "macos")]
fn stop_opencode_desktop(application: &Path) -> Result<(), String> {
    stop_macos_desktop_application(application, "OpenCode Desktop")
}

#[cfg(any(target_os = "macos", test))]
fn desktop_process_ids_from_ps(output: &str, application: &Path) -> Vec<i32> {
    let bundle = application
        .ancestors()
        .find(|path| path.extension().and_then(|value| value.to_str()) == Some("app"));
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let split = line.find(char::is_whitespace)?;
            let pid = line[..split].parse::<i32>().ok()?;
            if pid <= 0 || pid == std::process::id() as i32 {
                return None;
            }
            let executable = Path::new(line[split..].trim());
            (executable == application || bundle.is_some_and(|root| executable.starts_with(root)))
                .then_some(pid)
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn macos_processes_for_application(application: &Path) -> Result<Vec<i32>, String> {
    let output = Command::new("ps")
        .args(["-axww", "-o", "pid=", "-o", "comm="])
        .output()
        .map_err(|error| format!("Failed to read desktop application processes: {error}"))?;
    if !output.status.success() {
        return Err("Failed to read desktop application processes".to_string());
    }
    Ok(desktop_process_ids_from_ps(
        &String::from_utf8_lossy(&output.stdout),
        application,
    ))
}

#[cfg(target_os = "macos")]
fn stop_macos_desktop_application(application: &Path, label: &str) -> Result<(), String> {
    if macos_processes_for_application(application)?.is_empty() {
        return Ok(());
    }
    let bundle = application
        .ancestors()
        .find(|path| path.extension().and_then(|value| value.to_str()) == Some("app"))
        .unwrap_or(application);
    let escaped = path_to_string(bundle)
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let mut quit = Command::new("osascript");
    quit.args(["-e", &format!("tell application \"{escaped}\" to quit")]);
    let _ = command_output_with_timeout(&mut quit, Duration::from_secs(5));
    for _ in 0..50 {
        if macos_processes_for_application(application)?.is_empty() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    for pid in macos_processes_for_application(application)? {
        if unsafe { libc::kill(pid, libc::SIGKILL) } != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(format!("Failed to stop {label} process {pid}: {error}"));
            }
        }
    }
    for _ in 0..10 {
        if macos_processes_for_application(application)?.is_empty() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(format!("{label} did not close completely"))
}

#[cfg(target_os = "linux")]
fn stop_codex_desktop(target: &DesktopAppTarget) -> Result<(), String> {
    let DesktopAppTarget::Application(application) = target;
    stop_linux_desktop_application(application, "Codex App")
}

#[cfg(target_os = "linux")]
fn stop_opencode_desktop(application: &Path) -> Result<(), String> {
    stop_linux_desktop_application(application, "OpenCode Desktop")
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
        let mut spec = Self {
            flatpak_app_id: linux_flatpak_app_id_for_executable(application),
            ..Self::default()
        };
        let canonical = fs::canonicalize(application).unwrap_or_else(|_| application.to_path_buf());
        spec.push_executable(canonical.clone());
        if application != canonical {
            spec.push_executable(application.to_path_buf());
        }

        for target in resolve_linux_wrapper_targets(&canonical) {
            if target
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("asar"))
            {
                spec.push_payload(target);
            } else {
                spec.push_executable(target);
            }
        }

        if canonical
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "codex-launcher" | "chatgpt-launcher.sh"
                )
            })
        {
            if let Some(parent) = canonical.parent() {
                for sibling in ["ChatGPT", "Codex"] {
                    let candidate = parent.join(sibling);
                    if candidate.is_file() {
                        spec.push_executable(
                            fs::canonicalize(&candidate).unwrap_or(candidate),
                        );
                    }
                }
            }
        }

        spec
    }

    fn push_executable(&mut self, path: PathBuf) {
        if let Some(root) = linux_nix_desktop_installation_root(&path) {
            if !self.nix_roots.contains(&root) {
                self.nix_roots.push(root);
            }
        }
        if !self.executables.contains(&path) {
            self.executables.push(path);
        }
    }

    fn push_payload(&mut self, path: PathBuf) {
        if let Some(root) = linux_nix_desktop_installation_root(&path) {
            if !self.nix_roots.contains(&root) {
                self.nix_roots.push(root);
            }
        }
        if !self.payload_paths.contains(&path) {
            self.payload_paths.push(path);
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_flatpak_app_id_for_executable(application: &Path) -> Option<String> {
    let bin_dir = application.parent()?;
    if bin_dir.file_name().and_then(|name| name.to_str()) != Some("bin") {
        return None;
    }
    let exports_dir = bin_dir.parent()?;
    if exports_dir.file_name().and_then(|name| name.to_str()) != Some("exports") {
        return None;
    }
    let flatpak_dir = exports_dir.parent()?;
    if flatpak_dir.file_name().and_then(|name| name.to_str()) != Some("flatpak") {
        return None;
    }
    let app_id = application.file_name()?.to_str()?;
    is_safe_linux_package_id(app_id).then(|| app_id.to_string())
}

#[cfg(any(target_os = "linux", test))]
fn strip_linux_deleted_suffix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    match raw.strip_suffix(" (deleted)") {
        Some(stripped) if !stripped.is_empty() => PathBuf::from(stripped),
        _ => path.to_path_buf(),
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_path_matches_any(candidate: &Path, targets: &[PathBuf]) -> bool {
    if targets.is_empty() {
        return false;
    }
    let normalized = strip_linux_deleted_suffix(candidate);
    if targets.iter().any(|target| target == candidate || target == &normalized) {
        return true;
    }
    fs::canonicalize(&normalized)
        .ok()
        .is_some_and(|resolved| targets.iter().any(|target| target == &resolved))
}

#[cfg(any(target_os = "linux", test))]
fn linux_process_matches_spec_parts(
    exe: Option<&Path>,
    cmdline: &[&Path],
    appimage_env: Option<&Path>,
    spec: &LinuxDesktopStopSpec,
) -> bool {
    if exe.is_some_and(|path| linux_path_matches_any(path, &spec.executables)) {
        return true;
    }

    if cmdline
        .iter()
        .enumerate()
        .any(|(index, argument)| {
            (index == 0 && linux_path_matches_any(argument, &spec.executables))
                || linux_path_matches_any(argument, &spec.payload_paths)
                || spec.nix_roots.iter().any(|root| {
                    argument.starts_with(root)
                        || fs::canonicalize(argument)
                            .ok()
                            .is_some_and(|resolved| resolved.starts_with(root))
                })
        })
    {
        return true;
    }

    appimage_env.is_some_and(|path| linux_path_matches_any(path, &spec.executables))
}

#[cfg(target_os = "linux")]
fn stop_linux_desktop_application(application: &Path, label: &str) -> Result<(), String> {
    let spec = LinuxDesktopStopSpec::for_application(application);
    if let Some(app_id) = spec.flatpak_app_id.as_deref() {
        let mut kill = Command::new("flatpak");
        kill.args(["kill", app_id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_background_command(&mut kill);
        sanitize_host_command_environment(&mut kill);
        let _ = command_output_with_timeout(&mut kill, Duration::from_secs(5));
    }

    let processes = linux_processes_for_spec(&spec);
    let mut signal_error = None;
    for process_id in processes {
        if let Err(error) = signal_linux_process(process_id, libc::SIGTERM) {
            signal_error.get_or_insert(error);
        }
    }

    for _ in 0..50 {
        if linux_processes_for_spec(&spec).is_empty() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }

    let remaining = linux_processes_for_spec(&spec);
    for process_id in &remaining {
        if let Err(error) = signal_linux_process(*process_id, libc::SIGKILL) {
            signal_error.get_or_insert(error);
        }
    }
    for _ in 0..10 {
        if linux_processes_for_spec(&spec).is_empty() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }

    let remaining = linux_processes_for_spec(&spec);
    if remaining.is_empty() {
        Ok(())
    } else if let Some(error) = signal_error {
        Err(error)
    } else {
        Err(format!(
            "{label} did not close completely; remaining process IDs: {}",
            remaining
                .iter()
                .map(i32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }
}

#[cfg(target_os = "linux")]
fn linux_processes_for_spec(spec: &LinuxDesktopStopSpec) -> Vec<i32> {
    let current_process = std::process::id() as i32;
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut process_ids = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|process_id| *process_id != current_process)
        .filter(|process_id| linux_process_matches_spec(*process_id, spec))
        .collect::<Vec<_>>();
    process_ids.sort_unstable();
    process_ids
}

#[cfg(target_os = "linux")]
fn linux_process_matches_spec(process_id: i32, spec: &LinuxDesktopStopSpec) -> bool {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let process_directory = PathBuf::from(format!("/proc/{process_id}"));
    let exe = fs::read_link(process_directory.join("exe")).ok();
    let command_line = fs::read(process_directory.join("cmdline")).ok();
    let cmdline_args = command_line
        .as_deref()
        .map(|bytes| {
            bytes
                .split(|byte| *byte == 0)
                .filter(|argument| !argument.is_empty())
                .map(|argument| Path::new(OsStr::from_bytes(argument)))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let environment = fs::read(process_directory.join("environ")).ok();
    let appimage_env = environment.as_deref().and_then(|bytes| {
        bytes
            .split(|byte| *byte == 0)
            .filter_map(|entry| entry.strip_prefix(b"APPIMAGE="))
            .find(|path| !path.is_empty())
            .map(|path| Path::new(OsStr::from_bytes(path)))
    });

    linux_process_matches_spec_parts(exe.as_deref(), &cmdline_args, appimage_env, spec)
}

#[cfg(any(target_os = "linux", test))]
fn linux_nix_desktop_installation_root(application: &Path) -> Option<PathBuf> {
    application
        .ancestors()
        .find(|ancestor| {
            ancestor.parent() == Some(Path::new("/nix/store"))
                && ancestor
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        let lower = name.to_ascii_lowercase();
                        lower.contains("opencode")
                            || lower.contains("chatgpt")
                            || lower.contains("codex")
                            || lower.contains("claude")
                            || lower.contains("deepseek-harness")
                            || lower.contains("zcode")
                            || lower.contains("workbuddy")
                            || lower.contains("stepcode")
                    })
        })
        .map(Path::to_path_buf)
}

#[cfg(target_os = "linux")]
fn signal_linux_process(process_id: i32, signal: i32) -> Result<(), String> {
    if unsafe { libc::kill(process_id, signal) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(format!("Failed to stop desktop application process {process_id}: {error}"))
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn stop_codex_desktop(_target: &DesktopAppTarget) -> Result<(), String> {
    Err("The current platform does not support restarting Codex App".to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn stop_opencode_desktop(_application: &Path) -> Result<(), String> {
    Err("The current platform does not support restarting OpenCode Desktop".to_string())
}

fn launch_claude_desktop(home: &Path, executable_override: Option<&Path>) -> Result<(), String> {
    let executable = manual_desktop_path(executable_override).map(Path::to_path_buf)
        .or_else(|| find_claude_desktop_executable(home));
    if let Some(executable) = executable {
        return launch_desktop_agent(&executable, "Claude Desktop");
    }
    #[cfg(target_os = "windows")]
    {
        launch_windows_claude_store_app()
    }
    #[cfg(not(target_os = "windows"))]
    Err("Claude Desktop application was not detected. Install or detect it again".to_string())
}

fn launch_opencode_desktop(home: &Path, executable_override: Option<&Path>) -> Result<(), String> {
    let application = manual_desktop_path(executable_override).map(Path::to_path_buf)
        .or_else(|| find_opencode_desktop_application(home))
        .ok_or_else(|| "OpenCode Desktop application was not detected. Install or detect it again".to_string())?;
    launch_desktop_agent(&application, "OpenCode Desktop")
}

fn launch_vscode_directory(executable: &Path, directory: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut command = {
        // Prefer the editor binary to its batch launcher so folder names are not
        // interpreted by cmd.exe.
        let editor = executable.parent().and_then(Path::parent)
            .map(|root| root.join("Code.exe"))
            .filter(|path| path.is_file());
        match editor {
            Some(editor) => Command::new(editor),
            None => windows_command_for_executable(executable, false),
        }
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        if let Some(application) = executable.ancestors()
            .find(|path| path.extension().and_then(|value| value.to_str()) == Some("app"))
        {
            let mut command = Command::new("open");
            command.arg("-a").arg(application);
            command
        } else {
            Command::new(executable)
        }
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = Command::new(executable);

    command.arg(directory).current_dir(directory)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    configure_background_command(&mut command);
    sanitize_host_command_environment(&mut command);
    command.spawn().map(|_| ())
        .map_err(|error| format!("Failed to start VSCode Copilot: {error}"))
}

fn launch_desktop_agent(executable: &Path, label: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let application = executable
            .ancestors()
            .find(|path| path.extension().and_then(|value| value.to_str()) == Some("app"))
            .unwrap_or(executable);
        let mut command = Command::new("open");
        command.arg(application);
        command
    };

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let mut command = Command::new(executable);

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (executable, label);
        return Err("The current platform does not support desktop agents".to_string());
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_background_command(&mut command);
        sanitize_host_command_environment(&mut command);
        command
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Failed to start {label}: {error}"))
    }
}

#[cfg(target_os = "windows")]
fn launch_windows_store_app(app_id: &str, label: &str) -> Result<(), String> {
    let mut command = Command::new(windows_explorer_executable());
    command
        .arg(format!("shell:AppsFolder\\{app_id}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_background_command(&mut command);
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Failed to start {label}: {error}"))
}

#[cfg(target_os = "windows")]
fn launch_windows_claude_store_app() -> Result<(), String> {
    let app_id = find_windows_claude_app_id()
        .ok_or_else(|| "No launchable Claude Desktop application found".to_string())?;
    launch_windows_store_app(&app_id, "Claude Desktop")
}

#[cfg(any(target_os = "macos", test))]
fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

#[cfg(target_os = "macos")]
fn launch_cli_agent(
    executable: &Path,
    label: &str,
    working_directory: &Path,
    arguments: &[String],
    environment_to_remove: &[&str],
    environment_to_set: &[(&str, &str)],
    terminal: &str,
) -> Result<(), String> {
    let removals = environment_to_remove
        .iter()
        .map(|key| format!("-u {}", shell_single_quote(key)))
        .collect::<Vec<_>>()
        .join(" ");
    let assignments = environment_to_set
        .iter()
        .map(|(key, value)| format!("{}={}", shell_single_quote(key), shell_single_quote(value)))
        .collect::<Vec<_>>()
        .join(" ");
    let invocation = std::iter::once(shell_single_quote(&path_to_string(executable)))
        .chain(
            arguments
                .iter()
                .map(|argument| shell_single_quote(argument)),
        )
        .collect::<Vec<_>>()
        .join(" ");
    let command_line = format!(
        "cd {} && exec env {} {} {}",
        shell_single_quote(&path_to_string(working_directory)),
        removals,
        assignments,
        invocation,
    );
    let script = if terminal == "iterm2" {
        format!(
            "tell application \"iTerm2\"\nactivate\nset newWindow to (create window with default profile)\ntell current session of newWindow\nwrite text \"{}\"\nend tell\nend tell",
            command_line.replace('\\', "\\\\").replace('"', "\\\"")
        )
    } else if terminal == "ghostty" {
        format!(
            "tell application \"Ghostty\"\nactivate\nset surfaceConfig to new surface configuration\nset initial input of surfaceConfig to \"{}\\n\"\nnew window with configuration surfaceConfig\nend tell",
            command_line.replace('\\', "\\\\").replace('"', "\\\"")
        )
    } else if matches!(terminal, "auto" | "terminal") {
        format!(
            "tell application \"Terminal\"\nactivate\ndo script \"{}\"\nend tell",
            command_line.replace('\\', "\\\\").replace('"', "\\\"")
        )
    } else {
        return Err(format!("Failed to start {label}: selected terminal is unsupported"));
    };
    let output = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .map_err(|error| format!("Failed to start {label} terminal: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(format!("Failed to start {label} terminal: {detail}"))
    }
}

#[cfg(target_os = "linux")]
fn linux_cli_terminal_command(
    program: &Path,
    terminal_arguments: &[&str],
    executable: &Path,
    working_directory: &Path,
    arguments: &[String],
    environment_to_remove: &[&str],
    environment_to_set: &[(&str, &str)],
) -> Command {
    let mut command = Command::new(program);
    command.args(terminal_arguments).arg(executable).args(arguments)
        .current_dir(working_directory).stdin(Stdio::null())
        .stdout(Stdio::null()).stderr(Stdio::null());
    sanitize_host_command_environment(&mut command);
    for key in environment_to_remove {
        command.env_remove(key);
    }
    for (key, value) in environment_to_set {
        command.env(key, value);
    }
    command
}

#[cfg(target_os = "linux")]
fn launch_cli_agent(
    executable: &Path,
    label: &str,
    working_directory: &Path,
    command_arguments: &[String],
    environment_to_remove: &[&str],
    environment_to_set: &[(&str, &str)],
    terminal: &str,
) -> Result<(), String> {
    let definitions = linux_terminal_definitions();
    let mut last_error = None;
    for definition in definitions {
        let (id, program, arguments, _) = *definition;
        if terminal != "auto" && id != terminal {
            continue;
        }
        if program_on_path(program).is_none() {
            continue;
        }
        let mut command = linux_cli_terminal_command(
            Path::new(program), arguments, executable, working_directory,
            command_arguments, environment_to_remove, environment_to_set,
        );
        match command.spawn() {
            Ok(_) => return Ok(()),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    if terminal != "auto" && last_error.is_none() {
        return Err(format!("Failed to start {label}: selected terminal not found"));
    }
    Err(match last_error {
        Some(error) => format!("Failed to start {label}: {error}"),
        None => format!("Failed to start {label}: no available terminal program found"),
    })
}

#[cfg(any(target_os = "windows", test))]
fn windows_powershell_cli_script(
    executable: &Path,
    working_directory: &Path,
    arguments: &[String],
) -> String {
    let directory = windows_powershell_single_quoted_literal(&path_to_string(working_directory));
    if executable.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("ps1")) {
        return format!("Set-Location -LiteralPath {directory}; {}", windows_powershell_script_invocation(executable, arguments));
    }
    let executable = windows_powershell_single_quoted_literal(&path_to_string(executable));
    {
        let arguments = arguments
            .iter()
            .map(|argument| {
                let mut quoted = String::from("\"");
                let mut backslashes = 0;
                for ch in argument.chars() {
                    if ch == '\\' {
                        backslashes += 1;
                        continue;
                    }
                    quoted.push_str(&"\\".repeat(if ch == '"' {
                        backslashes * 2 + 1
                    } else {
                        backslashes
                    }));
                    backslashes = 0;
                    quoted.push(ch);
                }
                quoted.push_str(&"\\".repeat(backslashes * 2));
                quoted.push('"');
                quoted
            })
            .collect::<Vec<_>>()
            .join(" ");
        return format!(
            "Set-Location -LiteralPath {directory}; \
             $cpaLaunchInfo = New-Object System.Diagnostics.ProcessStartInfo; \
             $cpaLaunchInfo.FileName = {executable}; \
             $cpaLaunchInfo.WorkingDirectory = {directory}; \
             $cpaLaunchInfo.UseShellExecute = $false; \
             $cpaLaunchInfo.Arguments = {}; \
             $cpaLaunchProcess = [System.Diagnostics.Process]::Start($cpaLaunchInfo); \
             try {{ $cpaLaunchProcess.WaitForExit(); $global:LASTEXITCODE = $cpaLaunchProcess.ExitCode }} \
             finally {{ $cpaLaunchProcess.Dispose() }}",
            windows_powershell_single_quoted_literal(&arguments),
        );
    }
}

#[cfg(any(windows, test))]
fn windows_encoded_cli_launch_arguments(
    executable: &Path,
    working_directory: &Path,
    arguments: &[String],
    terminal: &str,
) -> Vec<String> {
    let script = windows_powershell_cli_script(executable, working_directory, arguments);
    let mut shell_arguments = vec!["-NoLogo".into(), "-NoProfile".into()];
    if terminal != "cmd" {
        shell_arguments.push("-NoExit".into());
    }
    if executable.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("ps1")) {
        shell_arguments.extend(["-ExecutionPolicy".into(), "Bypass".into()]);
    }
    shell_arguments.extend(["-EncodedCommand".into(), windows_encoded_script(&script)]);
    shell_arguments
}

#[cfg(target_os = "windows")]
fn windows_cli_launch_command(
    executable: &Path,
    label: &str,
    working_directory: &Path,
    arguments: &[String],
    terminal: &str,
) -> Result<Command, String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    if !arguments.is_empty() {
        let (literal_executable, literal_arguments) = windows_literal_cli_invocation(executable, arguments)?;
        let mut command = if terminal == "windows-terminal" {
            let mut command = Command::new(program_on_path("wt.exe").ok_or("Windows Terminal not found")?);
            command.args(["-d", &path_to_string(working_directory), "--"]).arg(windows_powershell_executable());
            command
        } else if terminal == "cmd" {
            let mut command = Command::new(windows_command_processor());
            command.args(["/D", "/K"]);
            command.arg(windows_powershell_executable());
            command
        } else if matches!(terminal, "auto" | "powershell") {
            Command::new(windows_powershell_executable())
        } else {
            return Err(format!("Failed to start {label}: selected terminal is unsupported"));
        };
        command.args(windows_encoded_cli_launch_arguments(
            &literal_executable, working_directory, &literal_arguments, terminal,
        ));
        if terminal != "windows-terminal" { command.creation_flags(CREATE_NEW_CONSOLE); }
        return Ok(command);
    }
    let is_batch_script = executable
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        });
    let is_powershell_script = executable
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ps1"));

    let command = match terminal {
        "windows-terminal" => {
            let terminal_executable = program_on_path("wt.exe")
                .ok_or_else(|| format!("Failed to start {label}: Windows Terminal not found"))?;
            let directory = path_to_string(working_directory);
            let mut command = Command::new(terminal_executable);
            command.args(["-d", &directory, "--"]);
            if is_batch_script {
                command
                    .arg(windows_command_processor())
                    .args(["/D", "/K", "call"])
                    .arg(windows_batch_executable_argument(executable))
                    .args(arguments);
            } else {
                command.arg(executable).args(arguments);
            }
            command
        }
        // A native CLI launched directly by the GUI owns the console lifetime.
        // Use an interactive shell, as with a manual launch, so terminal setup
        // and the window lifetime do not depend on the CLI (notably on Win10).
        "auto" | "powershell" => {
            let mut command = if is_batch_script {
                let mut command = windows_command_for_executable(executable, true);
                command.args(arguments);
                command
            } else if is_powershell_script {
                let mut command = Command::new(windows_powershell_executable());
                command.args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NoExit",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ]);
                command.arg(executable).args(arguments);
                command
            } else {
                let mut command = Command::new(windows_powershell_executable());
                let script = windows_powershell_cli_script(executable, working_directory, arguments);
                command.args(["-NoLogo", "-NoProfile", "-NoExit", "-Command", &script]);
                command
            };
            command.creation_flags(CREATE_NEW_CONSOLE);
            command
        }
        "cmd" => {
            let mut command = Command::new(windows_command_processor());
            let arguments = arguments
                .iter()
                .map(|argument| format!(" \"{}\"", argument.replace('"', "\"\"")))
                .collect::<String>();
            let command_line = format!(
                "cd /d \"{}\" && call \"{}\"{}",
                path_to_string(working_directory).replace('"', "\"\""),
                path_to_string(executable).replace('"', "\"\""),
                arguments,
            );
            command.args(["/D", "/K", &command_line]);
            command.creation_flags(CREATE_NEW_CONSOLE);
            command
        }
        _ => return Err(format!("Failed to start {label}: selected terminal is unsupported")),
    };
    Ok(command)
}

#[cfg(target_os = "windows")]
fn launch_cli_agent(
    executable: &Path,
    label: &str,
    working_directory: &Path,
    arguments: &[String],
    environment_to_remove: &[&str],
    environment_to_set: &[(&str, &str)],
    terminal: &str,
) -> Result<(), String> {
    let mut command = windows_cli_launch_command(
        executable, label, working_directory, arguments, terminal,
    )?;
    command.current_dir(working_directory);
    for key in environment_to_remove {
        command.env_remove(key);
    }
    for (key, value) in environment_to_set {
        command.env(key, value);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Failed to start {label}: {error}"))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn launch_cli_agent(
    _executable: &Path,
    label: &str,
    _working_directory: &Path,
    _arguments: &[String],
    _environment_to_remove: &[&str],
    _environment_to_set: &[(&str, &str)],
    _terminal: &str,
) -> Result<(), String> {
    Err(format!("The current platform does not support launching {label}"))
}

#[cfg(test)]
mod tests;
