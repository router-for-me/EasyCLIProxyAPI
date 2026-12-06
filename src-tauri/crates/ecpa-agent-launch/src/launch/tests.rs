use super::*;

#[cfg(target_os = "linux")]
struct ArgumentRecorder(PathBuf);

#[cfg(target_os = "linux")]
impl ArgumentRecorder {
    fn new() -> Self {
        let directory = env::temp_dir().join(format!("cpa-argv-{}-{}", std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&directory).unwrap();
        Self(directory)
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = self.0.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn read(&self, name: &str) -> Vec<String> {
        let bytes = fs::read(self.0.join(name)).unwrap();
        bytes.strip_suffix(&[0]).unwrap().split(|byte| *byte == 0)
            .map(|value| String::from_utf8(value.to_vec()).unwrap()).collect()
    }
}

#[cfg(target_os = "linux")]
impl Drop for ArgumentRecorder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn custom_arguments_linux_shared_terminal_records_generic_and_pi_argv() {
    let recorder = ArgumentRecorder::new();
    let terminal = recorder.script("terminal", "printf '%s\\0' \"$1\" > prefix; shift; exec \"$@\"");
    let executable = recorder.script("cli recorder", "printf '%s\\0' \"$@\" > argv; printf '%s\\0' \"$PWD\" \"${ANTHROPIC_API_KEY-unset}\" \"$CPA_ARGV_TEST\" > context");
    let custom = parse_custom_launch_arguments(Some("'' 'two words' 'a\"b' \"it's literal\" 'C:\\Work files\\' '日本語' --verbose --verbose '$(exit 91); & | %PATH% !bang! ^' --cpa-copilot-cli")).unwrap();
    for client in [None, Some(AgentClient::Codex), Some(AgentClient::ClaudeCode)] {
        let mut arguments = client.map(|client| agent_cli_launch_arguments(client, None).unwrap()).unwrap_or_default();
        arguments.extend_from_slice(&custom);
        for (_, _, prefix, _) in linux_terminal_definitions() {
            let removals = if client == Some(AgentClient::ClaudeCode) { &["ANTHROPIC_API_KEY"][..] } else { &[] };
            let mut command = linux_cli_terminal_command(&terminal, prefix, &executable, &recorder.0,
                &arguments, removals, &[("CPA_ARGV_TEST", "literal value")]);
            if removals.is_empty() { command.env("ANTHROPIC_API_KEY", "inherited fixture"); }
            assert!(command.status().unwrap().success());
            assert_eq!(recorder.read("prefix"), *prefix);
            assert_eq!(recorder.read("argv"), arguments);
            assert_eq!(recorder.read("context"), [path_to_string(&recorder.0),
                if removals.is_empty() { "inherited fixture".into() } else { "unset".into() }, "literal value".into()]);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn custom_arguments_linux_managed_initial_and_restart_record_exact_argv() {
    struct ProcessFixture(DeepSeekHarnessProcessState);
    impl Drop for ProcessFixture {
        fn drop(&mut self) {
            if let Ok(mut process) = self.0.process.lock() {
                if let Some(process) = process.as_mut() {
                    let _ = process.child.kill();
                    let _ = process.child.wait();
                }
            }
        }
    }
    let recorder = ArgumentRecorder::new();
    let executable = recorder.script("harness recorder", "printf '%s\\0' \"$@\" > argv; printf '%s\\0' \"$PWD\" > context; exec /bin/sleep 60");
    let custom = parse_custom_launch_arguments(Some("'' 'two words' 'a\"b' '日本語' 'C:\\Work\\' --verbose --verbose '$(exit 91); & | %PATH% !bang!'")).unwrap();
    let stop = |child: &mut Child| -> Result<(), String> {
        child.kill().map_err(|error| error.to_string())?;
        child.wait().map_err(|error| error.to_string())?;
        Ok(())
    };
    for mode in ["web", "acp", "sdk", "sdk-minimal", "headless", "custom"] {
        let mut options = deepseek_harness_options(mode);
        options.web_port = Some(0);
        options.task = Some("review repository".into());
        options.profile = Some("tui-dev".into());
        let arguments = deepseek_harness_arguments_with_custom(Some(&options), &custom).unwrap();
        let fixture = ProcessFixture(DeepSeekHarnessProcessState::default());
        let state = &fixture.0;
        launch_managed_deepseek_harness(state, &executable, &recorder.0, &arguments, mode, Some(&options)).unwrap();
        let verify = || {
            for _ in 0..100 {
                if fs::read(recorder.0.join("context")).is_ok() { break; }
                thread::sleep(Duration::from_millis(10));
            }
            let received = recorder.read("argv");
            assert_eq!(received, arguments, "{mode}");
            assert_eq!(received.windows(custom.len()).filter(|window| *window == custom.as_slice()).count(), 1);
            assert_eq!(recorder.read("context"), [path_to_string(&recorder.0)]);
            fs::remove_file(recorder.0.join("context")).unwrap();
        };
        verify();
        if mode == "web" {
            restart_managed_deepseek_harness_with(state, stop, spawn_managed_deepseek_harness).unwrap();
            verify();
        }
        let mut process = state.process.lock().unwrap().take().unwrap();
        stop(&mut process.child).unwrap();
    }
}

#[test]
fn custom_arguments_shared_parsing_cases() {
    let cases: serde_json::Value = serde_json::from_str(include_str!("../../../../../tests/fixtures/cli-arguments.json")).unwrap();
    for fixture in cases.as_array().unwrap() {
        let result = parse_custom_launch_arguments(fixture["source"].as_str());
        if fixture["expected"].is_null() { assert!(result.is_err()); }
        else { assert_eq!(serde_json::json!(result.unwrap()), fixture["expected"]); }
    }
    assert!(parse_custom_launch_arguments(None).unwrap().is_empty());
}

#[test]
fn custom_arguments_deepseek_order_and_conflicts() {
    for mode in ["web", "acp", "sdk", "sdk-minimal", "headless", "custom"] {
        let mut options = deepseek_harness_options(mode);
        options.task = Some("review repository".into());
        options.profile = Some("tui-dev".into());
        let generated = build_deepseek_harness_launch_arguments(Some(&options)).unwrap();
        let custom = parse_custom_launch_arguments(Some("--verbose --verbose 'two words' ''")).unwrap();
        validate_deepseek_custom_arguments(&custom).unwrap();
        let combined = deepseek_harness_arguments_with_custom(Some(&options), &custom).unwrap();
        let prefix = generated.len() - usize::from(mode == "headless");
        assert_eq!(&combined[..prefix], &generated[..prefix]);
        assert_eq!(&combined[prefix..prefix + custom.len()], &custom);
        if mode == "headless" { assert_eq!(combined.last(), generated.last()); }
    }
    for option in ["--profile", "--patch", "--host", "--port", "--trusted-host", "--no-open", "--open"] {
        assert!(validate_deepseek_custom_arguments(&[option.into()]).is_err());
        assert!(validate_deepseek_custom_arguments(&[format!("{option}=value")]).is_err());
    }
}

#[test]
fn custom_arguments_windows_encoded_launch_preserves_script_execution_policy() {
    use base64::Engine;
    let directory = Path::new(r"C:\Users\Test User\project's [work]");
    let custom = vec!["two words".into(), String::new(), "$(x); & | 'quoted'".into()];
    for executable in ["client.ps1", "client.PS1", "client.exe"] {
        let (program, forwarded) = windows_literal_cli_invocation(Path::new(executable), &custom).unwrap();
        for terminal in ["auto", "powershell", "cmd", "windows-terminal"] {
            let values = windows_encoded_cli_launch_arguments(&program, directory, &forwarded, terminal);
            let mut expected = vec!["-NoLogo", "-NoProfile"];
            if terminal != "cmd" {
                expected.push("-NoExit");
            }
            if executable != "client.exe" {
                expected.extend(["-ExecutionPolicy", "Bypass"]);
            }
            expected.push("-EncodedCommand");
            assert_eq!(&values[..values.len() - 1], &expected, "{terminal}: {executable}");
            let bytes = base64::engine::general_purpose::STANDARD.decode(values.last().unwrap()).unwrap();
            let script = String::from_utf16(&bytes.chunks_exact(2).map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]])).collect::<Vec<_>>()).unwrap();
            assert_eq!(script, windows_powershell_cli_script(&program, directory, &custom));
            assert_eq!(script.contains("$cpaLaunchArguments = @("), executable != "client.exe");
            assert!(!script.contains("Set-ExecutionPolicy"));
        }
    }
}

#[test]
fn custom_arguments_windows_wrappers_encode_shell_data() {
    use base64::Engine;
    let directory = env::temp_dir().join(format!("cpa-literal-wrapper-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let unknown = directory.join("unknown.cmd");
    fs::write(&unknown, "@echo off\r\necho %*\r\n").unwrap();
    assert!(windows_literal_cli_invocation(&unknown, &["%PATH%".into()]).is_err());
    let shim = directory.join("known.cmd");
    fs::write(&shim, "@echo off\r\n\"%dp0%\\node.exe\" \"%dp0%\\entry.js\" %*\r\n").unwrap();
    fs::write(directory.join("node.exe"), []).unwrap();
    fs::write(directory.join("entry.js"), []).unwrap();
    let arguments = vec!["%PATH% !bang! $(x); & | `x`".into(), String::new(), "a\"b".into(), "C:\\path with spaces\\".into()];
    let (program, forwarded) = windows_literal_cli_invocation(&shim, &arguments).unwrap();
    assert_eq!(program, directory.join("node.exe"));
    assert_eq!(&forwarded[1..], &arguments);
    let script = windows_powershell_cli_script(&program, &directory, &arguments);
    let encoded = windows_encoded_script(&script);
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
    assert_eq!(String::from_utf16(&bytes.chunks_exact(2).map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]])).collect::<Vec<_>>()).unwrap(), script);
    assert!(script.contains("ProcessStartInfo"));
    assert!(script.contains("UseShellExecute = $false"));
    assert!(script.contains(r#"\"a\"b\""#.trim_matches('\\')) == false);
    assert!(script.contains(r#""" "a\"b" "C:\path with spaces\\""#));
    let script = windows_powershell_cli_script(&directory.join("client.ps1"), &directory, &arguments);
    assert!(script.contains("$cpaLaunchArguments = @("));
    assert!(script.contains(", '', 'a\"b', 'C:\\path with spaces\\'"));
    assert!(!script.contains(" -File "));
    #[cfg(windows)]
    for terminal in ["auto", "powershell", "cmd"] {
        let command = windows_cli_launch_command(&shim, "fixture", &directory, &arguments, terminal).unwrap();
        let values = command.get_args().map(|value| value.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let encoded = values.last().unwrap();
        let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
        let script = String::from_utf16(&bytes.chunks_exact(2).map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]])).collect::<Vec<_>>()).unwrap();
        assert!(script.contains("ProcessStartInfo"));
        assert!(script.contains("UseShellExecute = $false"));
        assert!(!values[..values.len() - 1].iter().any(|value| value.contains("%PATH%")));
    }
    fs::remove_dir_all(directory).unwrap();
}

#[cfg(unix)]
#[test]
fn custom_arguments_shell_transport_is_literal() {
    let arguments = parse_custom_launch_arguments(Some("'$(exit 91)' '`exit 92`' ';' '&' '|' '日本語' '' 'a\"b' \"it's literal\" 'C:\\Program Files\\' '%PATH%' '!test!'")).unwrap();
    let source = format!("printf '%s\\0' {}", arguments.iter().map(|value| shell_single_quote(value)).collect::<Vec<_>>().join(" "));
    let output = Command::new("sh").args(["-c", &source]).output().unwrap();
    assert!(output.status.success());
    let received = output.stdout.split(|value| *value == 0).collect::<Vec<_>>();
    assert_eq!(&received[..received.len() - 1], arguments.iter().map(|value| value.as_bytes()).collect::<Vec<_>>());
}

#[test]
fn codex_cli_windows_wrapper_uses_resolved_node_and_preserves_literal_arguments() {
    let root = crate::unique_test_temp_path("codex-cli-node-wrapper");
    fs::create_dir_all(&root).unwrap();
    let wrapper = root.join("codex shim.cmd");
    let script = root.join("codex entry.js");
    let node = root.join("node runtime.exe");
    fs::write(&wrapper, "@echo off\r\nnode \"%dp0%/codex entry.js\" %*\r\n").unwrap();
    fs::write(&script, "").unwrap();
    fs::write(&node, "").unwrap();
    let arguments = vec!["a b".to_string(), "&literal".to_string(), "\"quoted\"".to_string()];
    let (program, forwarded) = windows_literal_cli_invocation_with_node(&wrapper, &arguments, Some(&node)).unwrap();
    assert_eq!(program, node);
    assert_eq!(forwarded[0], path_to_string(&script));
    assert_eq!(&forwarded[1..], arguments);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn codex_cli_daemon_command_preserves_executable_arguments_and_path() {
    use std::os::unix::fs::PermissionsExt;
    if let Some(root) = env::var_os("CPA_CODEX_DAEMON_TEST_HOME") {
        let root = PathBuf::from(root);
        let missing = root.join("missing");
        let error = codex_cli_daemon_command(&root, Some(&missing), "version").unwrap_err();
        assert!(error.contains("configured CLI path"), "{error}");
        assert!(!root.join("fallback.calls").exists());
        return;
    }
    let root = env::temp_dir().join(format!("cpa-daemon-command-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&root).unwrap();
    let executable = root.join("codex fixture");
    fs::write(&executable, b"#!/bin/sh\nprintf 'codex-cli 1.2.3\\n'\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    for action in ["version", "restart"] {
        let command = codex_cli_daemon_command(&root, Some(&executable), action).unwrap();
        assert_eq!(command.get_program(), executable.as_os_str());
        let arguments = command.get_args().map(|arg| arg.to_str().unwrap()).collect::<Vec<_>>();
        assert_eq!(arguments, ["app-server", "daemon", action]);
        let path = command.get_envs().find(|(key, _)| *key == "PATH").unwrap().1.unwrap();
        assert_eq!(env::split_paths(path).next().unwrap(), root);
    }
    let fallback = root.join("codex");
    fs::write(&fallback, b"#!/bin/sh\nprintf 'called\\n' >> \"$HOME/fallback.calls\"\nprintf 'codex-cli 9.9.9\\n'\n").unwrap();
    fs::set_permissions(&fallback, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "launch::tests::codex_cli_daemon_command_preserves_executable_arguments_and_path", "--nocapture"])
        .env_clear()
        .env("CPA_CODEX_DAEMON_TEST_HOME", &root)
        .env("HOME", &root)
        .env("PATH", &root)
        .output().unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(output.status.success(), "{}\n{}",
        String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[test]
fn codex_cli_daemon_restart_allows_one_restart_at_a_time() {
    let guard = begin_codex_cli_daemon_restart().unwrap();
    assert!(begin_codex_cli_daemon_restart().is_none());
    drop(guard);
    assert!(begin_codex_cli_daemon_restart().is_some());
}

#[test]
fn codex_cli_daemon_status_requires_valid_running_response() {
    assert!(parse_codex_cli_daemon_status(true, br#"{"status":"running"}"#, b"").unwrap());
    for response in [
        b"not JSON".as_slice(),
        br#"{}"#,
        br#"{"status":"unknown"}"#,
        br#"{"status":"stopped"}"#,
    ] {
        assert!(parse_codex_cli_daemon_status(true, response, b"").is_err());
    }
}

#[test]
fn codex_cli_daemon_status_recognizes_only_stopped_socket_errors() {
    for code in [2, 61, 111, 10061] {
        let detail = format!("Error: failed to connect to fixture/app-server-control.sock\n\nCaused by:\n    localized OS message (os error {code})");
        assert!(!parse_codex_cli_daemon_status(false, b"", detail.as_bytes()).unwrap());
        let unrelated = format!("failed to read config.toml (os error {code})");
        assert!(parse_codex_cli_daemon_status(false, b"", unrelated.as_bytes()).is_err());
    }
}

#[test]
fn codex_cli_daemon_status_preserves_unsupported_and_runtime_errors() {
    for detail in [
        "error: unrecognized subcommand 'daemon'",
        "Error: daemon management is not supported on this platform",
        "Error: failed to connect to fixture/app-server-control.sock: permission denied (os error 13)",
        "Error: failed to connect to fixture/app-server-control.sock: network subsystem failed (os error 10050)",
    ] {
        let error = parse_codex_cli_daemon_status(false, b"", detail.as_bytes()).unwrap_err();
        assert!(error.contains(detail));
    }
    let error = parse_codex_cli_daemon_status(false, b"stdout-only diagnostic", b"").unwrap_err();
    assert!(error.contains("stdout-only diagnostic"));
}

#[test]
fn manual_desktop_paths_drive_detection_and_restart_without_replacing_cli_paths() {
    let root = env::temp_dir().join(format!("cpa-manual-desktop-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&root).unwrap();
    let desktop = root.join("Custom Desktop.exe");
    #[cfg(unix)]
    let cli = root.join("custom-cli.exe");
    fs::write(&desktop, b"desktop fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(&cli, "#!/bin/sh\nprintf 'codex-cli 1.2.3\\n'\n").unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    let cli = {
        let cli = root.join("custom-cli.cmd");
        fs::write(&cli, "@echo off\r\necho codex-cli 1.2.3\r\n").unwrap();
        cli
    };
    for client in [AgentClient::Codex, AgentClient::OpenCode, AgentClient::DeepSeekHarness] {
        let status = inspect_agent_config_with_executables(client, &root, 8317, "test-key", Some(&cli), Some(&desktop));
        assert!(status.installed, "{}", client.name());
        assert!(status.launch_targets.iter().any(|target| target.id == "app"), "{}", client.name());
        let cli_target = status.launch_targets.iter().find(|target| target.id == "cli").unwrap();
        assert!(cli_target.detail.contains("custom-cli."));
        assert!(!cli_target.detail.contains("Custom Desktop.exe"));
    }
    for client in [AgentClient::ClaudeDesktop, AgentClient::ZCode, AgentClient::WorkBuddy] {
        let status = inspect_agent_config_with_executables(client, &root, 8317, "test-key", Some(&desktop), None);
        assert!(status.installed, "{}", client.name());
        assert_eq!(status.launch_targets.len(), 1);
        assert_eq!(status.launch_targets[0].id, "app");
        assert_eq!(status.launch_targets[0].detail, path_to_string(&desktop));
    }
    for client in [AgentClient::Codex, AgentClient::OpenCode, AgentClient::ClaudeDesktop,
        AgentClient::ZCode, AgentClient::WorkBuddy, AgentClient::DeepSeekHarness] {
        match find_desktop_restart_target(client, &root, Some(&desktop)).unwrap() {
            DesktopAppTarget::Application(path) => assert_eq!(path, desktop),
            #[cfg(target_os = "windows")]
            DesktopAppTarget::WindowsAppId(_) => panic!("manual path must take precedence"),
        }
    }
    assert!(manual_desktop_path(Some(&root.join("missing.exe"))).is_none());
    assert!(manual_desktop_path(Some(&root)).is_none());
    fs::remove_dir_all(root).unwrap();
}

fn deepseek_harness_options(mode: &str) -> DeepSeekHarnessLaunchOptions {
    DeepSeekHarnessLaunchOptions {
        mode: mode.to_string(),
        web_host: None,
        web_port: None,
        open_browser: None,
        trusted_hosts: Vec::new(),
        task: None,
        profile: None,
        patches: Vec::new(),
    }
}

#[test]
fn unknown_terminal_defaults_to_automatic() {
    assert_eq!(
        normalize_agent_terminal("missing-terminal"),
        DEFAULT_AGENT_TERMINAL
    );
    assert_eq!(normalize_agent_terminal(" auto "), "auto");
}

#[cfg(windows)]
#[test]
fn windows_auto_cli_uses_a_persistent_shell_for_native_and_batch_clients() {
    let directory = Path::new(r"C:\Users\Test User\project's [work]");
    for executable in [
        r"C:\Tools\Claude Code\claude.exe",
        r"C:\Tools\Claude Code\claude.cmd",
        r"C:\Tools\Claude Code\claude.BAT",
        r"C:\Tools\Claude Code\claude.PS1",
    ] {
        for terminal in ["auto", "powershell"] {
            let command = windows_cli_launch_command(
                Path::new(executable), "Claude Code", directory, &[], terminal,
            ).unwrap();
            let arguments = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>();
            if executable.ends_with(".cmd") || executable.ends_with(".BAT") {
                assert_eq!(command.get_program(), windows_command_processor().as_os_str());
                assert_eq!(&arguments[..3], ["/D", "/K", "call"]);
                assert_eq!(arguments[3], windows_batch_executable_argument(Path::new(executable)));
                continue;
            }
            assert_eq!(command.get_program(), windows_powershell_executable().as_os_str());
            if executable.ends_with(".PS1") {
                assert_eq!(arguments, ["-NoLogo", "-NoProfile", "-NoExit", "-ExecutionPolicy", "Bypass", "-File", executable]);
                continue;
            }
            assert_eq!(&arguments[..4], ["-NoLogo", "-NoProfile", "-NoExit", "-Command"]);
            assert!(arguments[4].contains("Set-Location -LiteralPath 'C:\\Users\\Test User\\project''s [work]'"));
            assert!(arguments[4].contains("System.Diagnostics.ProcessStartInfo"));
            assert!(arguments[4].contains("WaitForExit()"));
            assert!(!arguments[4].contains("Write-Host"));
        }
    }
}

#[cfg(windows)]
#[test]
fn windows_auto_cli_preserves_directory_arguments_and_environment() {
    let directory = env::temp_dir().join(format!(
        "cpa-cli-launch-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),
    )).join("project's [work]");
    fs::create_dir_all(&directory).unwrap();
    let powershell = directory.join("test client.ps1");
    fs::write(&powershell, "[Console]::WriteLine([Environment]::CurrentDirectory); [Console]::WriteLine($args[0]); [Console]::WriteLine($env:CPA_LAUNCH_TEST)").unwrap();
    let native = windows_powershell_executable();
    for (executable, arguments) in [
        (powershell, vec!["two words".to_string()]),
        (native, vec!["-NoProfile".into(), "-Command".into(),
            "[Console]::WriteLine([Environment]::CurrentDirectory); [Console]::WriteLine('two words'); [Console]::WriteLine($env:CPA_LAUNCH_TEST)".into()]),
    ] {
        let interactive = windows_cli_launch_command(
            &executable, "test client", &directory, &arguments, "auto",
        ).unwrap();
        // Run the same startup script without keeping a test shell open.
        let mut command = if interactive.get_program() == windows_command_processor().as_os_str() {
            let mut command = windows_command_for_executable(&executable, false);
            command.args(&arguments);
            command
        } else {
            let mut command = Command::new(interactive.get_program());
            command.args(interactive.get_args().filter(|arg| *arg != "-NoExit"));
            command
        };
        command.current_dir(&directory).env("CPA_LAUNCH_TEST", "launch-fixture");
        configure_background_command(&mut command);
        let output = command_output_with_timeout(&mut command, Duration::from_secs(20))
            .unwrap().expect("launch fixture timed out");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines = stdout.lines().collect::<Vec<_>>();
        assert_eq!(lines, [path_to_string(&directory).as_str(), "two words", "launch-fixture"]);
    }
    fs::remove_dir_all(directory.parent().unwrap()).unwrap();
}

#[cfg(windows)]
#[test]
fn powershell_waits_for_gui_helpers_and_preserves_arguments() {
    let directory = env::temp_dir()
        .join(format!(
            "cpa-powershell-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ))
        .join("User's [workspace] $value");
    fs::create_dir_all(&directory).unwrap();
    let executable = directory.join("GUI helper.exe");
    let compiled = directory.parent().unwrap().join("helper.exe");
    let source = r#"
using System;
using System.IO;
using System.Text;
using System.Threading;
class GuiHelper {
    static void Main(string[] args) {
        Thread.Sleep(350);
        File.WriteAllLines(Path.Combine(Environment.CurrentDirectory, "arguments.txt"), Array.ConvertAll(args, value => Convert.ToBase64String(Encoding.UTF8.GetBytes(value))));
        File.WriteAllText(Path.Combine(Environment.CurrentDirectory, "finished.txt"), "done");
    }
}
"#;
    let script = format!(
        "Add-Type -TypeDefinition {} -OutputAssembly {} -OutputType WindowsApplication -ErrorAction Stop",
        windows_powershell_single_quoted_literal(source),
        windows_powershell_single_quoted_literal(&path_to_string(&compiled)),
    );
    let run = |script: &str| {
        let mut command = Command::new(windows_powershell_executable());
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ]);
        configure_background_command(&mut command);
        let result = command_output_with_timeout(&mut command, Duration::from_secs(20))
            .unwrap()
            .expect("PowerShell timed out");
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    run(&script);
    fs::rename(compiled, &executable).unwrap();
    for helper_flag in ["--cpa-antigravity-cli", "--cpa-copilot-cli", "--user-option"] {
        let mut arguments = vec![
            helper_flag.into(),
            path_to_string(&directory),
            "trailing slash \\".into(),
            "quote \" and \\\"".into(),
            "literal $value & [x] 'quoted'".into(),
            String::new(),
        ];
        let cases: serde_json::Value = serde_json::from_str(include_str!("../../../../../tests/fixtures/cli-arguments.json")).unwrap();
        for fixture in cases.as_array().unwrap() {
            if let Some(expected) = fixture["expected"].as_array() {
                arguments.extend(expected.iter().map(|value| value.as_str().unwrap().to_string()));
            }
        }
        let script = format!(
            "{}; if (![IO.File]::Exists({})) {{ throw 'GUI helper is still running' }}",
            windows_powershell_cli_script(&executable, &directory, &arguments),
            windows_powershell_single_quoted_literal(&path_to_string(
                &directory.join("finished.txt")
            )),
        );
        run(&script);
        let received = fs::read_to_string(directory.join("arguments.txt")).unwrap();
        use base64::Engine;
        let received = received.lines().map(|line| String::from_utf8(base64::engine::general_purpose::STANDARD.decode(line).unwrap()).unwrap()).collect::<Vec<_>>();
        assert_eq!(
            received,
            arguments
        );
        fs::remove_file(directory.join("finished.txt")).unwrap();
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn desktop_process_matching_is_scoped_to_the_exact_bundle() {
    let application = Path::new("/Applications/Claude Desktop.app/Contents/MacOS/Claude");
    let processes = "10 /Applications/Claude Desktop.app/Contents/MacOS/Claude\n11 /Applications/Claude Desktop.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper\n12 /Applications/Claude Desktop.app.old/Contents/MacOS/Claude\n13 /Users/test/Claude Desktop.app/Contents/MacOS/Claude\n14 /usr/local/bin/claude\n";
    assert_eq!(
        desktop_process_ids_from_ps(processes, application),
        vec![10, 11]
    );
    assert!(desktop_process_ids_from_ps(
        "bad input\n-1 /opt/desktop",
        Path::new("/opt/desktop")
    )
    .is_empty());
}

#[cfg(windows)]
#[test]
fn desktop_restart_matching_is_scoped_to_the_exact_installation() {
    let claude = PathBuf::from(r"C:\Apps\Claude's Desktop\Claude.exe");
    assert!(windows_process_matches_stop_target(
        &claude,
        Some(&claude),
        None,
        &[],
    ));
    assert!(!windows_process_matches_stop_target(
        Path::new(r"C:\Apps\Claude's Desktop.old\Claude.exe"),
        Some(&claude),
        None,
        &[],
    ));
    let zcode = PathBuf::from(r"C:\Apps\ZCode\ZCode.exe");
    assert!(windows_process_matches_stop_target(
        &zcode,
        Some(&zcode),
        None,
        &[]
    ));
    let store_root = PathBuf::from(r"C:\Program Files\WindowsApps\Anthropic.Claude_family");
    assert!(windows_process_matches_stop_target(
        &store_root.join("Claude.exe"),
        None,
        Some(&store_root),
        &[],
    ));
    assert!(!windows_process_matches_stop_target(
        Path::new(r"C:\Program Files\WindowsApps\Other\Claude.exe"),
        None,
        Some(&store_root),
        &[],
    ));
}

#[cfg(windows)]
#[test]
#[ignore = "helper launched only by the isolated desktop restart test"]
fn desktop_restart_test_process() {
    if let Some(marker) = env::var_os("CPA_DESKTOP_RESTART_TEST_MARKER") {
        fs::write(marker, "ready").unwrap();
        thread::sleep(Duration::from_secs(30));
    }
}

#[cfg(windows)]
#[test]
fn desktop_stop_waits_for_only_the_selected_installation() {
    struct Processes {
        children: Vec<Child>,
        directory: PathBuf,
    }
    impl Drop for Processes {
        fn drop(&mut self) {
            for child in &mut self.children {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
    let directory = env::temp_dir().join(format!(
        "cpa-desktop-restart-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&directory).unwrap();
    let executable = env::current_exe().unwrap();
    let target = directory.join("DesktopTest.exe");
    fs::copy(&executable, &target).unwrap();
    let mut processes = Processes {
        children: Vec::new(),
        directory,
    };
    for (index, application) in [&target, &executable].into_iter().enumerate() {
        let marker = processes.directory.join(format!("ready-{index}"));
        let mut command = Command::new(application);
        command
            .args([
                "--exact",
                "launch::tests::desktop_restart_test_process",
                "--ignored",
            ])
            .env("CPA_DESKTOP_RESTART_TEST_MARKER", &marker)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_background_command(&mut command);
        processes.children.push(command.spawn().unwrap());
        for _ in 0..100 {
            if marker.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(marker.exists(), "desktop helper did not start");
    }
    let installation = DesktopAppTarget::Application(target);
    stop_other_desktop(&installation, "Test Desktop").unwrap();
    assert!(processes.children[0].try_wait().unwrap().is_some());
    assert!(
        processes.children[1].try_wait().unwrap().is_none(),
        "unrelated installation must keep running"
    );
    stop_other_desktop(&installation, "Test Desktop").unwrap();
}

struct HarnessRestartFixture {
    state: DeepSeekHarnessProcessState,
    directory: PathBuf,
}

impl Drop for HarnessRestartFixture {
    fn drop(&mut self) {
        let _ = stop_managed_deepseek_harness(&self.state);
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn harness_restart_fixture() -> HarnessRestartFixture {
    let directory = env::temp_dir().join(format!(
        "cpa-harness-restart-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&directory).unwrap();
    #[cfg(windows)]
    let (executable, arguments) = (windows_powershell_executable(), vec![
        "-NoLogo".to_string(), "-NoProfile".to_string(), "-NonInteractive".to_string(), "-Command".to_string(),
        "[IO.File]::AppendAllText((Join-Path (Get-Location).Path 'launches.txt'), ((Get-Location).Path + [Environment]::NewLine)); Start-Sleep -Seconds 60".to_string(),
    ]);
    #[cfg(unix)]
    let (executable, arguments) = (
        PathBuf::from("/bin/sh"),
        vec![
            "-c".to_string(),
            "pwd >> launches.txt; sleep 60".to_string(),
        ],
    );
    let mut arguments = arguments;
    arguments.extend(parse_custom_launch_arguments(Some("'' 'two words' 'a\"b' 'C:\\workspace\\' '--verbose' '--verbose'")).unwrap());
    let mut options = deepseek_harness_options("web");
    options.web_port = Some(0);
    options.trusted_hosts = vec!["localhost".to_string()];
    options.patches = vec!["preserve a value with spaces".to_string()];
    let fixture = HarnessRestartFixture {
        state: DeepSeekHarnessProcessState::default(),
        directory,
    };
    launch_managed_deepseek_harness(
        &fixture.state,
        &executable,
        &fixture.directory,
        &arguments,
        "web",
        Some(&options),
    )
    .unwrap();
    wait_for_harness_launches(&fixture, 1);
    fixture
}

fn wait_for_harness_launches(fixture: &HarnessRestartFixture, expected: usize) {
    for _ in 0..100 {
        if fs::read_to_string(fixture.directory.join("launches.txt"))
            .unwrap_or_default()
            .lines()
            .count()
            >= expected
        {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("test process did not record launch {expected}");
}

#[test]
fn harness_web_restart_preserves_snapshot_and_serializes_stop_and_spawn() {
    let fixture = harness_restart_fixture();
    let old_pid = fixture.state.status().unwrap().pid;
    let snapshot = fixture
        .state
        .process
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .launch
        .clone();
    let status = restart_managed_deepseek_harness_with(
        &fixture.state,
        |child| {
            assert!(fixture.state.process.try_lock().is_err());
            terminate_deepseek_harness_process_tree(child)
        },
        |executable, directory, arguments| {
            assert!(fixture.state.process.try_lock().is_err());
            assert_eq!(executable, snapshot.executable);
            assert_eq!(directory, snapshot.working_directory);
            assert_eq!(arguments, snapshot.arguments);
            spawn_managed_deepseek_harness(executable, directory, arguments)
        },
    )
    .unwrap();
    assert!(status.running);
    assert_ne!(status.pid, old_pid);
    wait_for_harness_launches(&fixture, 2);
    let launches = fs::read_to_string(fixture.directory.join("launches.txt")).unwrap();
    let lines = launches.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], lines[1]);
    let process = fixture.state.process.lock().unwrap();
    let options = process.as_ref().unwrap().launch.options.as_ref().unwrap();
    assert_eq!(options.web_port, Some(0));
    assert_eq!(options.trusted_hosts, vec!["localhost"]);
    assert_eq!(options.patches, vec!["preserve a value with spaces"]);
}

#[test]
fn harness_restart_stop_failure_retains_process_and_does_not_spawn() {
    let fixture = harness_restart_fixture();
    let pid = fixture.state.status().unwrap().pid;
    let result = restart_managed_deepseek_harness_with(
        &fixture.state,
        |_| Err("stop failed".to_string()),
        |_, _, _| panic!("must not spawn after stop failure"),
    );
    assert_eq!(result.unwrap_err(), "stop failed");
    assert_eq!(fixture.state.status().unwrap().pid, pid);
}

#[test]
fn harness_restart_spawn_failure_reports_stopped_state() {
    let fixture = harness_restart_fixture();
    let result = restart_managed_deepseek_harness_with(
        &fixture.state,
        terminate_deepseek_harness_process_tree,
        |_, _, _| Err("spawn failed".to_string()),
    );
    assert_eq!(result.unwrap_err(), "spawn failed");
    assert!(!fixture.state.status().unwrap().running);
}

#[test]
fn harness_restart_rejects_missing_or_non_web_process_without_stopping_it() {
    assert!(restart_managed_deepseek_harness(&DeepSeekHarnessProcessState::default()).is_err());
    let fixture = harness_restart_fixture();
    let pid = fixture.state.status().unwrap().pid;
    fixture.state.process.lock().unwrap().as_mut().unwrap().mode = "headless".to_string();
    assert!(restart_managed_deepseek_harness(&fixture.state)
        .unwrap_err()
        .contains("Web"));
    assert_eq!(fixture.state.status().unwrap().pid, pid);
}

#[test]
fn relative_launch_directory_is_rejected() {
    let error = resolve_launch_directory(Some("relative/project"), Path::new("/fallback"))
        .expect_err("relative path should be rejected");
    assert!(error.contains("absolute path"));
}

#[test]
fn omitted_launch_directory_uses_fallback() {
    let fallback = if cfg!(target_os = "windows") {
        Path::new(r"C:\Users\tester")
    } else {
        Path::new("/home/tester")
    };
    assert_eq!(resolve_launch_directory(None, fallback).unwrap(), fallback);
}

#[test]
fn deepseek_harness_launch_selects_the_web_profile() {
    assert_eq!(
        agent_cli_launch_arguments(AgentClient::DeepSeekHarness, None).unwrap(),
        ["web"]
    );
    assert!(agent_cli_launch_arguments(AgentClient::Codex, None)
        .unwrap()
        .is_empty());

    let targets = agent_launch_targets(
        AgentClient::DeepSeekHarness,
        Some(Path::new("dsh")),
        Some("0.1.2-rc.1"),
        false,
    );
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].id, "cli");
    assert_eq!(targets[0].label, "DeepSeek Harness Web");
    assert_eq!(targets[0].detail, "dsh web");
}

#[test]
fn deepseek_harness_web_launch_arguments_include_supported_options() {
    let mut options = deepseek_harness_options("web");
    options.web_host = Some("127.0.0.1".to_string());
    options.web_port = Some(0);
    options.open_browser = Some(false);
    options.trusted_hosts = vec!["localhost:3000".to_string(), "example.test".to_string()];
    options.patches = vec!["./extra.yml".to_string()];

    assert_eq!(
        build_deepseek_harness_launch_arguments(Some(&options)).unwrap(),
        [
            "web",
            "--patch",
            "./extra.yml",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--no-open",
            "--trusted-host",
            "localhost:3000",
            "--trusted-host",
            "example.test",
        ]
    );
}

#[test]
fn deepseek_harness_non_web_profiles_build_expected_arguments() {
    for mode in ["acp", "sdk", "sdk-minimal"] {
        let options = deepseek_harness_options(mode);
        assert_eq!(
            build_deepseek_harness_launch_arguments(Some(&options)).unwrap(),
            ["--profile", mode]
        );
    }

    let mut headless = deepseek_harness_options("headless");
    headless.task = Some("review this repository".to_string());
    assert_eq!(
        build_deepseek_harness_launch_arguments(Some(&headless)).unwrap(),
        ["--profile", "headless", "review this repository"]
    );

    let mut custom = deepseek_harness_options("custom");
    custom.profile = Some("tui-dev".to_string());
    assert_eq!(
        build_deepseek_harness_launch_arguments(Some(&custom)).unwrap(),
        ["--profile", "tui-dev"]
    );
}

#[test]
fn deepseek_harness_launch_options_reject_missing_required_values() {
    let headless = deepseek_harness_options("headless");
    assert!(build_deepseek_harness_launch_arguments(Some(&headless)).is_err());

    let custom = deepseek_harness_options("custom");
    assert!(build_deepseek_harness_launch_arguments(Some(&custom)).is_err());

    let options = deepseek_harness_options("web");
    assert!(agent_cli_launch_arguments(AgentClient::Codex, Some(&options)).is_err());
}

#[test]
fn managed_deepseek_harness_state_stops_only_its_tracked_process() {
    #[cfg(windows)]
    let child = {
        let mut command = Command::new(windows_powershell_executable());
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 30",
        ]);
        configure_background_command(&mut command);
        command.spawn().unwrap()
    };
    #[cfg(unix)]
    let child = {
        use std::os::unix::process::CommandExt;

        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30"]).process_group(0);
        command.spawn().unwrap()
    };

    let state = DeepSeekHarnessProcessState::default();
    let tracked_pid = child.id();
    *state.process.lock().unwrap() = Some(ManagedDeepSeekHarnessProcess {
        child,
        mode: "test".to_string(),
        launch: DeepSeekHarnessLaunchSnapshot {
            executable: PathBuf::new(),
            working_directory: PathBuf::new(),
            arguments: Vec::new(),
            options: None,
        },
    });

    let running = state.status().unwrap();
    assert!(running.running);
    assert_eq!(running.pid, Some(tracked_pid));
    assert_eq!(running.mode.as_deref(), Some("test"));

    stop_managed_deepseek_harness(&state).unwrap();
    assert!(!state.status().unwrap().running);
}

#[test]
fn deepseek_harness_web_launch_rejects_an_occupied_port() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut options = deepseek_harness_options("web");
    options.web_port = Some(port);

    let error = ensure_deepseek_harness_web_endpoint_available(Some(&options)).unwrap_err();

    assert!(error.contains("is in use"), "{error}");
}

#[test]
fn deepseek_harness_web_launch_allows_random_ports() {
    let mut options = deepseek_harness_options("web");
    options.web_port = Some(0);

    ensure_deepseek_harness_web_endpoint_available(Some(&options)).unwrap();
}

#[test]
fn codex_exposes_independent_app_and_cli_targets() {
    let executable = Path::new("codex");
    let targets =
        agent_launch_targets(AgentClient::Codex, Some(executable), Some("1.0.0"), true);
    assert_eq!(
        targets
            .iter()
            .map(|target| target.id.as_str())
            .collect::<Vec<_>>(),
        ["app", "cli"]
    );
}

#[test]
fn opencode_desktop_is_available_without_a_cli() {
    let targets = agent_launch_targets(AgentClient::OpenCode, None, None, true);
    assert_eq!(
        targets
            .iter()
            .map(|target| target.id.as_str())
            .collect::<Vec<_>>(),
        ["app"]
    );
    assert_eq!(targets[0].label, "OpenCode Desktop");
}

#[test]
fn opencode_keeps_the_cli_as_the_default_when_both_are_installed() {
    let executable = Path::new("opencode");
    let targets = agent_launch_targets(AgentClient::OpenCode, Some(executable), None, true);
    assert_eq!(
        targets
            .iter()
            .map(|target| target.id.as_str())
            .collect::<Vec<_>>(),
        ["cli", "app"]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn opencode_linux_restart_matches_the_exact_appimage_environment() {
    let directory = env::temp_dir().join(format!(
        "cpa-opencode-linux-restart-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let application = directory.join("opencode-desktop-linux-amd64.AppImage");
    fs::create_dir_all(&directory).unwrap();
    fs::write(&application, []).unwrap();
    let mut child = Command::new("sleep")
        .arg("30")
        .env("APPIMAGE", &application)
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(100));

    stop_opencode_desktop(&application).unwrap();
    child.wait().unwrap();
    assert!(child.try_wait().unwrap().is_some());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn desktop_and_cli_clients_get_the_correct_target_kind() {
    let executable = Path::new("agent");
    let zcode =
        agent_launch_targets(AgentClient::ZCode, Some(executable), Some("1.0.0"), false);
    let kimi = agent_launch_targets(AgentClient::KimiCode, Some(executable), None, false);
    assert_eq!(zcode[0].id, "app");
    assert_eq!(kimi[0].id, "cli");
}

#[cfg(target_os = "windows")]
#[test]
fn codex_restart_matching_is_scoped_to_the_detected_installation() {
    let executable = PathBuf::from(r"C:\Apps\Codex\Codex.exe");
    assert!(windows_process_matches_stop_target(
        &executable,
        Some(&executable),
        None,
        &["ChatGPT.exe", "Codex.exe"],
    ));
    assert!(!windows_process_matches_stop_target(
        Path::new(r"C:\Apps\Codex\helper.exe"),
        Some(&executable),
        None,
        &["ChatGPT.exe", "Codex.exe"],
    ));
    let store_root = PathBuf::from(r"C:\Program Files\WindowsApps\OpenAI.Codex_123");
    assert!(windows_process_matches_stop_target(
        &store_root.join("ChatGPT.exe"),
        None,
        Some(&store_root),
        &["ChatGPT.exe", "Codex.exe"],
    ));
    assert!(!windows_process_matches_stop_target(
        Path::new(r"C:\Program Files\WindowsApps\Other\ChatGPT.exe"),
        None,
        Some(&store_root),
        &["ChatGPT.exe", "Codex.exe"],
    ));
}

#[cfg(target_os = "windows")]
#[test]
fn opencode_restart_matching_is_scoped_to_the_detected_installation() {
    let application = PathBuf::from(
        r"C:\Users\tester\AppData\Local\Programs\@opencode-aidesktop\OpenCode.exe",
    );
    assert!(windows_process_matches_stop_target(
        &application,
        Some(&application),
        None,
        &["OpenCode.exe"],
    ));
    assert!(!windows_process_matches_stop_target(
        Path::new(r"C:\Users\tester\AppData\Local\Programs\other\OpenCode.exe"),
        Some(&application),
        None,
        &["OpenCode.exe"],
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_desktop_stop_spec_resolves_wrappers_asar_payloads_deleted_exe_and_flatpak() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let root = unique_test_temp_path("linux-stop-spec");
    let bin_dir = root.join("usr/bin");
    let lib_dir = root.join("usr/lib/chatgpt");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&lib_dir).unwrap();

    let gui_binary = lib_dir.join("ChatGPT");
    fs::write(&gui_binary, b"stub").unwrap();
    let canonical_gui = fs::canonicalize(&gui_binary).unwrap();

    // Case 1: Bash wrapper /usr/bin/chatgpt -> exec /usr/lib/chatgpt/ChatGPT
    let wrapper = bin_dir.join("chatgpt");
    fs::write(
        &wrapper,
        format!("#!/bin/bash\nexec \"{}\" --ozone-platform=wayland \"$@\"\n", gui_binary.display()),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();

    let spec = LinuxDesktopStopSpec::for_application(&wrapper);
    assert!(linux_process_matches_spec_parts(
        Some(&canonical_gui),
        &[canonical_gui.as_path()],
        None,
        &spec,
    ));
    // Upgraded package leaves " (deleted)" suffix on /proc/<pid>/exe.
    let deleted_exe = PathBuf::from(format!("{} (deleted)", canonical_gui.display()));
    assert!(linux_process_matches_spec_parts(
        Some(&deleted_exe),
        &[],
        None,
        &spec,
    ));
    assert!(!linux_process_matches_spec_parts(
        Some(Path::new("/usr/bin/codex")),
        &[Path::new("/usr/bin/codex")],
        None,
        &spec,
    ));

    // Case 2: Official symlink /usr/bin/chatgpt-official -> /usr/lib/chatgpt/codex-launcher
    let launcher = lib_dir.join("codex-launcher");
    fs::write(
        &launcher,
        "#!/bin/sh\nlauncher_dir=\"$(dirname \"$(readlink -f \"$0\")\")\"\nexec \"${launcher_dir}/ChatGPT\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    let official_link = bin_dir.join("chatgpt-official");
    symlink(&launcher, &official_link).unwrap();
    let official_spec = LinuxDesktopStopSpec::for_application(&official_link);
    assert!(linux_process_matches_spec_parts(
        Some(&canonical_gui),
        &[],
        None,
        &official_spec,
    ));

    // Case 3: System-Electron wrapper matches only processes carrying its app.asar payload.
    let claude_dir = root.join("usr/lib/claude-desktop");
    fs::create_dir_all(&claude_dir).unwrap();
    let claude_asar = claude_dir.join("app.asar");
    fs::write(&claude_asar, b"asar").unwrap();
    let canonical_asar = fs::canonicalize(&claude_asar).unwrap();
    let claude_wrapper = bin_dir.join("claude-desktop");
    fs::write(
        &claude_wrapper,
        format!("#!/bin/sh\nexec /usr/bin/electron34 \"{}\" \"$@\"\n", claude_asar.display()),
    )
    .unwrap();
    let claude_spec = LinuxDesktopStopSpec::for_application(&claude_wrapper);
    assert!(linux_process_matches_spec_parts(
        Some(Path::new("/usr/bin/electron34")),
        &[Path::new("/usr/bin/electron34"), canonical_asar.as_path()],
        None,
        &claude_spec,
    ));
    assert!(!linux_process_matches_spec_parts(
        Some(Path::new("/usr/bin/electron34")),
        &[Path::new("/usr/bin/electron34"), Path::new("/usr/lib/other-app/app.asar")],
        None,
        &claude_spec,
    ));

    // Case 4: Flatpak export binary extracts app ID.
    let flatpak_bin = root.join("flatpak/exports/bin/com.openai.chatgpt");
    fs::create_dir_all(flatpak_bin.parent().unwrap()).unwrap();
    fs::write(&flatpak_bin, b"#!/bin/sh\n").unwrap();
    let flatpak_spec = LinuxDesktopStopSpec::for_application(&flatpak_bin);
    assert_eq!(
        flatpak_spec.flatpak_app_id.as_deref(),
        Some("com.openai.chatgpt")
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn codex_linux_stop_terminates_process_launched_through_wrapper_script() {
    use std::os::unix::fs::PermissionsExt;

    let root = unique_test_temp_path("codex-linux-stop-wrapper");
    let bin_dir = root.join("usr/bin");
    let lib_dir = root.join("usr/lib/chatgpt");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&lib_dir).unwrap();

    let sleep_path = Path::new("/bin/sleep")
        .is_file()
        .then(|| PathBuf::from("/bin/sleep"))
        .unwrap_or_else(|| PathBuf::from("/usr/bin/sleep"));
    let fake_chatgpt = lib_dir.join("ChatGPT");
    fs::copy(&sleep_path, &fake_chatgpt).unwrap();
    fs::set_permissions(&fake_chatgpt, fs::Permissions::from_mode(0o755)).unwrap();

    let wrapper = bin_dir.join("chatgpt");
    fs::write(
        &wrapper,
        format!("#!/bin/sh\nexec \"{}\" \"$@\"\n", fake_chatgpt.display()),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();

    let mut child = Command::new(&wrapper).arg("30").spawn().unwrap();
    thread::sleep(Duration::from_millis(120));

    stop_codex_desktop(&DesktopAppTarget::Application(wrapper)).unwrap();
    child.wait().unwrap();
    assert!(child.try_wait().unwrap().is_some());

    let _ = fs::remove_dir_all(&root);
}
