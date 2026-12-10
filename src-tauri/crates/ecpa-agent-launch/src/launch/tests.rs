use super::*;
use crate::tests::support::*;

fn decode_utf16_base64(encoded: &str) -> String {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
    let words: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16(&words).unwrap()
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

#[cfg(target_os = "linux")]
struct ArgumentRecorder(TestDir);

#[cfg(target_os = "linux")]
impl ArgumentRecorder {
    fn new() -> Self {
        Self(TestDir::new("argv"))
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        write_exec_script(self.0.path(), name, body)
    }

    fn read(&self, name: &str) -> Vec<String> {
        let bytes = fs::read(self.0.path().join(name)).unwrap();
        bytes
            .strip_suffix(&[0])
            .unwrap()
            .split(|&b| b == 0)
            .map(|v| String::from_utf8(v.to_vec()).unwrap())
            .collect()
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
        let mut arguments = client.map(|c| agent_cli_launch_arguments(c, None).unwrap()).unwrap_or_default();
        arguments.extend_from_slice(&custom);
        for &(_, _, prefix, _) in linux_terminal_definitions() {
            let removals = if client == Some(AgentClient::ClaudeCode) { &["ANTHROPIC_API_KEY"][..] } else { &[] };
            let mut command = linux_cli_terminal_command(&terminal, prefix, &executable, recorder.0.path(), &arguments, removals, &[("CPA_ARGV_TEST", "literal value")]);
            if removals.is_empty() {
                command.env("ANTHROPIC_API_KEY", "inherited fixture");
            }
            let status = (0..5)
                .find_map(|attempt| match command.status() {
                    Ok(s) => Some(Ok(s)),
                    Err(e) if attempt < 4 && e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                        thread::sleep(Duration::from_millis(20));
                        None
                    }
                    Err(e) => Some(Err(e)),
                })
                .unwrap()
                .unwrap();
            assert!(status.success());
            assert_eq!(recorder.read("prefix"), prefix);
            assert_eq!(recorder.read("argv"), arguments);
            assert_eq!(
                recorder.read("context"),
                [path_to_string(recorder.0.path()), if removals.is_empty() { "inherited fixture".into() } else { "unset".into() }, "literal value".into()]
            );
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
                if let Some(p) = process.as_mut() {
                    let _ = p.child.kill();
                    let _ = p.child.wait();
                }
            }
        }
    }
    let recorder = ArgumentRecorder::new();
    let executable = recorder.script("harness recorder", "printf '%s\\0' \"$@\" > argv; printf '%s\\0' \"$PWD\" > context; exec /bin/sleep 60");
    let custom = parse_custom_launch_arguments(Some("'' 'two words' 'a\"b' '日本語' 'C:\\Work\\' --verbose --verbose '$(exit 91); & | %PATH% !bang!'")).unwrap();
    let stop = |child: &mut Child| -> Result<(), String> {
        child.kill().map_err(|e| e.to_string())?;
        child.wait().map_err(|e| e.to_string())?;
        Ok(())
    };
    for mode in ["web", "acp", "sdk", "sdk-minimal", "headless", "custom"] {
        let mut options = deepseek_harness_options(mode);
        options.web_port = Some(0);
        options.task = Some("review repository".into());
        options.profile = Some("tui-dev".into());
        let arguments = deepseek_harness_arguments_with_custom(Some(&options), &custom).unwrap();
        let fixture = ProcessFixture(DeepSeekHarnessProcessState::default());
        for attempt in 0..5 {
            match launch_managed_deepseek_harness(&fixture.0, &executable, recorder.0.path(), &arguments, mode, Some(&options)) {
                Ok(()) => break,
                Err(e) if attempt < 4 && e.contains("Text file busy") => thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("{e}"),
            }
        }
        let verify = || {
            for _ in 0..100 {
                if fs::read(recorder.0.path().join("context")).is_ok() { break; }
                thread::sleep(Duration::from_millis(10));
            }
            let received = recorder.read("argv");
            assert_eq!(received, arguments, "{mode}");
            assert_eq!(received.windows(custom.len()).filter(|w| *w == custom.as_slice()).count(), 1);
            assert_eq!(recorder.read("context"), [path_to_string(recorder.0.path())]);
            fs::remove_file(recorder.0.path().join("context")).unwrap();
        };
        verify();
        if mode == "web" {
            restart_managed_deepseek_harness_with(&fixture.0, stop, spawn_managed_deepseek_harness).unwrap();
            verify();
        }
        let mut process = fixture.0.process.lock().unwrap().take().unwrap();
        stop(&mut process.child).unwrap();
    }
}

#[test]
fn custom_arguments_parsing_and_deepseek_conflicts() {
    let cases: serde_json::Value = serde_json::from_str(include_str!("../../../../../tests/fixtures/cli-arguments.json")).unwrap();
    for fixture in cases.as_array().unwrap() {
        let result = parse_custom_launch_arguments(fixture["source"].as_str());
        if fixture["expected"].is_null() {
            assert!(result.is_err());
        } else {
            assert_eq!(serde_json::json!(result.unwrap()), fixture["expected"]);
        }
    }
    assert!(parse_custom_launch_arguments(None).unwrap().is_empty());

    let custom = parse_custom_launch_arguments(Some("--verbose --verbose 'two words' ''")).unwrap();
    validate_deepseek_custom_arguments(&custom).unwrap();
    for mode in ["web", "acp", "sdk", "sdk-minimal", "headless", "custom"] {
        let mut options = deepseek_harness_options(mode);
        options.task = Some("review repository".into());
        options.profile = Some("tui-dev".into());
        let generated = build_deepseek_harness_launch_arguments(Some(&options)).unwrap();
        let combined = deepseek_harness_arguments_with_custom(Some(&options), &custom).unwrap();
        let prefix = generated.len() - usize::from(mode == "headless");
        assert_eq!(&combined[..prefix], &generated[..prefix]);
        assert_eq!(&combined[prefix..prefix + custom.len()], &custom);
        if mode == "headless" {
            assert_eq!(combined.last(), generated.last());
        }
    }
    for option in ["--profile", "--patch", "--host", "--port", "--trusted-host", "--no-open", "--open"] {
        assert!(validate_deepseek_custom_arguments(&[option.into()]).is_err());
        assert!(validate_deepseek_custom_arguments(&[format!("{option}=value")]).is_err());
    }
}

#[test]
fn custom_arguments_windows_encoding_and_wrappers() {
    let directory = Path::new(r"C:\Users\Test User\project's [work]");
    let custom = vec!["two words".into(), String::new(), "$(x); & | 'quoted'".into()];
    for executable in ["client.ps1", "client.PS1", "client.exe"] {
        let (program, forwarded) = windows_literal_cli_invocation(Path::new(executable), &custom).unwrap();
        for terminal in ["auto", "powershell", "cmd", "windows-terminal"] {
            let values = windows_encoded_cli_launch_arguments(&program, directory, &forwarded, terminal);
            let mut expected = vec!["-NoLogo", "-NoProfile"];
            if terminal != "cmd" { expected.push("-NoExit"); }
            if executable != "client.exe" { expected.extend(["-ExecutionPolicy", "Bypass"]); }
            expected.push("-EncodedCommand");
            assert_eq!(&values[..values.len() - 1], &expected, "{terminal}: {executable}");
            let script = decode_utf16_base64(values.last().unwrap());
            assert_eq!(script, windows_powershell_cli_script(&program, directory, &custom));
            assert_eq!(script.contains("$cpaLaunchArguments = @("), executable != "client.exe");
            assert!(!script.contains("Set-ExecutionPolicy"));
        }
    }

    let dir = TestDir::new("literal-wrapper");
    let unknown = dir.path().join("unknown.cmd");
    fs::write(&unknown, "@echo off\r\necho %*\r\n").unwrap();
    assert!(windows_literal_cli_invocation(&unknown, &["%PATH%".into()]).is_err());
    let shim = dir.path().join("known.cmd");
    fs::write(&shim, "@echo off\r\n\"%dp0%\\node.exe\" \"%dp0%\\entry.js\" %*\r\n").unwrap();
    fs::write(dir.path().join("node.exe"), []).unwrap();
    fs::write(dir.path().join("entry.js"), []).unwrap();
    let arguments = vec!["%PATH% !bang! $(x); & | `x`".into(), String::new(), "a\"b".into(), "C:\\path with spaces\\".into()];
    let (program, forwarded) = windows_literal_cli_invocation(&shim, &arguments).unwrap();
    assert_eq!((program.clone(), &forwarded[1..]), (dir.path().join("node.exe"), arguments.as_slice()));
    let script = windows_powershell_cli_script(&program, dir.path(), &arguments);
    assert_eq!(decode_utf16_base64(&windows_encoded_script(&script)), script);
    assert!(script.contains("ProcessStartInfo") && script.contains("UseShellExecute = $false"));
    assert!(script.contains(r#""" "a\"b" "C:\path with spaces\\""#));

    let ps1_script = windows_powershell_cli_script(&dir.path().join("client.ps1"), dir.path(), &arguments);
    assert!(ps1_script.contains("$cpaLaunchArguments = @("));
    assert!(ps1_script.contains(", '', 'a\"b', 'C:\\path with spaces\\'"));
    assert!(!ps1_script.contains(" -File "));

    #[cfg(windows)]
    for terminal in ["auto", "powershell", "cmd"] {
        let command = windows_cli_launch_command(&shim, "fixture", dir.path(), &arguments, terminal, &[]).unwrap();
        let values: Vec<_> = command.get_args().map(|v| v.to_string_lossy().into_owned()).collect();
        let script = decode_utf16_base64(values.last().unwrap());
        assert!(script.contains("ProcessStartInfo") && script.contains("UseShellExecute = $false"));
        assert!(!values[..values.len() - 1].iter().any(|v| v.contains("%PATH%")));
    }

    let node_dir = dir.path().join("node-wrapper");
    fs::create_dir_all(&node_dir).unwrap();
    let wrapper = node_dir.join("codex shim.cmd");
    let entry = node_dir.join("codex entry.js");
    let node = node_dir.join("node runtime.exe");
    fs::write(&wrapper, "@echo off\r\nnode \"%dp0%/codex entry.js\" %*\r\n").unwrap();
    fs::write(&entry, "").unwrap();
    fs::write(&node, "").unwrap();
    let node_args = vec!["a b".into(), "&literal".into(), "\"quoted\"".into()];
    let (prog, fwd) = windows_literal_cli_invocation_with_node(&wrapper, &node_args, Some(&node)).unwrap();
    assert_eq!((prog, fwd[0].as_str(), &fwd[1..]), (node, path_to_string(&entry).as_str(), node_args.as_slice()));
}

#[cfg(unix)]
#[test]
fn custom_arguments_shell_transport_is_literal() {
    let arguments = parse_custom_launch_arguments(Some("'$(exit 91)' '`exit 92`' ';' '&' '|' '日本語' '' 'a\"b' \"it's literal\" 'C:\\Program Files\\' '%PATH%' '!test!'")).unwrap();
    let source = format!("printf '%s\\0' {}", arguments.iter().map(|v| shell_single_quote(v)).collect::<Vec<_>>().join(" "));
    let output = Command::new("sh").args(["-c", &source]).output().unwrap();
    assert!(output.status.success());
    let received: Vec<&[u8]> = output.stdout.split(|&v| v == 0).collect();
    assert_eq!(&received[..received.len() - 1], arguments.iter().map(String::as_bytes).collect::<Vec<_>>());
}

#[cfg(unix)]
#[test]
fn codex_cli_daemon_command_preserves_executable_arguments_and_path() {
    if let Some(root) = env::var_os("CPA_CODEX_DAEMON_TEST_HOME") {
        let root = PathBuf::from(root);
        let error = codex_cli_daemon_command(&root, Some(&root.join("missing")), "version").unwrap_err();
        assert!(error.contains("configured CLI path"), "{error}");
        assert!(!root.join("fallback.calls").exists());
        return;
    }
    let root = TestDir::new("daemon-command");
    let executable = write_exec_script(root.path(), "codex fixture", "printf 'codex-cli 1.2.3\\n'");
    for action in ["version", "restart"] {
        let command = codex_cli_daemon_command(root.path(), Some(&executable), action).unwrap();
        assert_eq!(command.get_program(), executable.as_os_str());
        let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args, ["app-server", "daemon", action]);
        let path = command.get_envs().find(|(k, _)| *k == "PATH").unwrap().1.unwrap();
        assert_eq!(env::split_paths(path).next().unwrap(), root.path());
    }
    write_exec_script(root.path(), "codex", "printf 'called\\n' >> \"$HOME/fallback.calls\"\nprintf 'codex-cli 9.9.9\\n'");
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "launch::tests::codex_cli_daemon_command_preserves_executable_arguments_and_path", "--nocapture"])
        .env_clear()
        .env("CPA_CODEX_DAEMON_TEST_HOME", root.path())
        .env("HOME", root.path())
        .env("PATH", root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[test]
fn codex_cli_daemon_restart_guard_and_status_parsing() {
    let guard = begin_codex_cli_daemon_restart().unwrap();
    assert!(begin_codex_cli_daemon_restart().is_none());
    drop(guard);
    assert!(begin_codex_cli_daemon_restart().is_some());

    assert!(parse_codex_cli_daemon_status(true, br#"{"status":"running"}"#, b"").unwrap());
    for bad in [b"not JSON".as_slice(), br#"{}"#, br#"{"status":"unknown"}"#, br#"{"status":"stopped"}"#] {
        assert!(parse_codex_cli_daemon_status(true, bad, b"").is_err());
    }
    for code in [2, 61, 111, 10061] {
        let stopped = format!("Error: failed to connect to fixture/app-server-control.sock\n\nCaused by:\n    localized OS message (os error {code})");
        assert!(!parse_codex_cli_daemon_status(false, b"", stopped.as_bytes()).unwrap());
        let unrelated = format!("failed to read config.toml (os error {code})");
        assert!(parse_codex_cli_daemon_status(false, b"", unrelated.as_bytes()).is_err());
    }
    for detail in [
        "error: unrecognized subcommand 'daemon'",
        "Error: daemon management is not supported on this platform",
        "Error: failed to connect to fixture/app-server-control.sock: permission denied (os error 13)",
        "Error: failed to connect to fixture/app-server-control.sock: network subsystem failed (os error 10050)",
    ] {
        assert!(parse_codex_cli_daemon_status(false, b"", detail.as_bytes()).unwrap_err().contains(detail));
    }
    assert!(parse_codex_cli_daemon_status(false, b"stdout-only diagnostic", b"").unwrap_err().contains("stdout-only diagnostic"));
}

#[test]
fn manual_desktop_paths_drive_detection_and_restart_without_replacing_cli_paths() {
    let root = TestDir::new("manual-desktop");
    let desktop = root.path().join("Custom Desktop.exe");
    fs::write(&desktop, b"desktop fixture").unwrap();
    #[cfg(unix)]
    let cli = write_exec_script(root.path(), "custom-cli.exe", "printf 'codex-cli 1.2.3\\n'");
    #[cfg(windows)]
    let cli = {
        let p = root.path().join("custom-cli.cmd");
        fs::write(&p, "@echo off\r\necho codex-cli 1.2.3\r\n").unwrap();
        p
    };
    for client in [AgentClient::Codex, AgentClient::OpenCode, AgentClient::DeepSeekHarness] {
        let status = inspect_agent_config_with_executables(client, root.path(), 8317, "test-key", Some(&cli), Some(&desktop));
        assert!(status.installed && status.launch_targets.iter().any(|t| t.id == "app"), "{}", client.name());
        let cli_target = status.launch_targets.iter().find(|t| t.id == "cli").unwrap();
        assert!(cli_target.detail.contains("custom-cli.") && !cli_target.detail.contains("Custom Desktop.exe"));
    }
    for client in [AgentClient::ClaudeDesktop, AgentClient::ZCode, AgentClient::WorkBuddy] {
        let status = inspect_agent_config_with_executables(client, root.path(), 8317, "test-key", Some(&desktop), None);
        assert!(status.installed && status.launch_targets.len() == 1 && status.launch_targets[0].id == "app");
        assert_eq!(status.launch_targets[0].detail, path_to_string(&desktop));
    }
    for client in [
        AgentClient::Codex, AgentClient::OpenCode, AgentClient::ClaudeDesktop,
        AgentClient::ZCode, AgentClient::WorkBuddy, AgentClient::DeepSeekHarness,
    ] {
        match find_desktop_restart_target(client, root.path(), Some(&desktop)).unwrap() {
            DesktopAppTarget::Application(path) => assert_eq!(path, desktop),
            #[cfg(target_os = "windows")]
            DesktopAppTarget::WindowsAppId(_) => panic!("manual path must take precedence"),
        }
    }
    assert!(manual_desktop_path(Some(&root.path().join("missing.exe"))).is_none());
    assert!(manual_desktop_path(Some(root.path())).is_none());
}

#[cfg(windows)]
#[test]
fn windows_auto_cli_uses_a_persistent_shell_and_preserves_context() {
    let directory = Path::new(r"C:\Users\Test User\project's [work]");
    for executable in [
        r"C:\Tools\Claude Code\claude.exe", r"C:\Tools\Claude Code\claude.cmd",
        r"C:\Tools\Claude Code\claude.BAT", r"C:\Tools\Claude Code\claude.PS1",
    ] {
        for terminal in ["auto", "powershell"] {
            let command = windows_cli_launch_command(Path::new(executable), "Claude Code", directory, &[], terminal, &[]).unwrap();
            let arguments: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            if executable.ends_with(".cmd") || executable.ends_with(".BAT") {
                assert_eq!(command.get_program(), windows_command_processor().as_os_str());
                assert_eq!(&arguments[..3], ["/D", "/K", "call"]);
                assert_eq!(arguments[3], windows_batch_executable_argument(Path::new(executable)));
                continue;
            }
            assert_eq!(command.get_program(), windows_powershell_executable().as_os_str());
            if executable.ends_with(".PS1") {
                assert_eq!(arguments, ["-NoLogo", "-NoProfile", "-NoExit", "-ExecutionPolicy", "Bypass", "-File", executable]);
            } else {
                assert_eq!(&arguments[..4], ["-NoLogo", "-NoProfile", "-NoExit", "-Command"]);
                assert!(arguments[4].contains("Set-Location -LiteralPath 'C:\\Users\\Test User\\project''s [work]'"));
                assert!(arguments[4].contains("System.Diagnostics.ProcessStartInfo") && arguments[4].contains("WaitForExit()"));
                assert!(!arguments[4].contains("Write-Host"));
            }
        }
    }

    let dir = TestDir::new("cli-launch");
    let work = dir.path().join("project's [work]");
    fs::create_dir_all(&work).unwrap();
    let powershell = work.join("test client.ps1");
    fs::write(&powershell, "[Console]::WriteLine([Environment]::CurrentDirectory); [Console]::WriteLine($args[0]); [Console]::WriteLine($env:CPA_LAUNCH_TEST)").unwrap();
    for (executable, arguments) in [
        (powershell, vec!["two words".to_string()]),
        (windows_powershell_executable(), vec!["-NoProfile".into(), "-Command".into(),
            "[Console]::WriteLine([Environment]::CurrentDirectory); [Console]::WriteLine('two words'); [Console]::WriteLine($env:CPA_LAUNCH_TEST)".into()]),
    ] {
        let interactive = windows_cli_launch_command(&executable, "test client", &work, &arguments, "auto", &[]).unwrap();
        let mut command = if interactive.get_program() == windows_command_processor().as_os_str() {
            let mut c = windows_command_for_executable(&executable, false);
            c.args(&arguments);
            c
        } else {
            let mut c = Command::new(interactive.get_program());
            c.args(interactive.get_args().filter(|a| *a != "-NoExit"));
            c
        };
        command.current_dir(&work).env("CPA_LAUNCH_TEST", "launch-fixture");
        configure_background_command(&mut command);
        let output = command_output_with_timeout(&mut command, Duration::from_secs(20)).unwrap().expect("launch fixture timed out");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let lines: Vec<_> = String::from_utf8_lossy(&output.stdout).lines().map(str::to_string).collect();
        assert_eq!(lines, [path_to_string(&work), "two words".into(), "launch-fixture".into()]);
    }
}

#[cfg(windows)]
#[test]
fn powershell_waits_for_gui_helpers_and_preserves_arguments() {
    use base64::Engine;
    let dir = TestDir::new("powershell-helper");
    let work = dir.path().join("User's [workspace] $value");
    fs::create_dir_all(&work).unwrap();
    let executable = work.join("GUI helper.exe");
    let compiled = dir.path().join("helper.exe");
    let source = r#"using System; using System.IO; using System.Text; using System.Threading;
class GuiHelper { static void Main(string[] args) { Thread.Sleep(350);
File.WriteAllLines(Path.Combine(Environment.CurrentDirectory, "arguments.txt"), Array.ConvertAll(args, v => Convert.ToBase64String(Encoding.UTF8.GetBytes(v))));
File.WriteAllText(Path.Combine(Environment.CurrentDirectory, "finished.txt"), "done"); } }"#;
    let run = |script: &str| {
        let mut command = Command::new(windows_powershell_executable());
        command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script]);
        configure_background_command(&mut command);
        let result = command_output_with_timeout(&mut command, Duration::from_secs(20)).unwrap().expect("PowerShell timed out");
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    };
    run(&format!(
        "Add-Type -TypeDefinition {} -OutputAssembly {} -OutputType WindowsApplication -ErrorAction Stop",
        windows_powershell_single_quoted_literal(source),
        windows_powershell_single_quoted_literal(&path_to_string(&compiled)),
    ));
    fs::rename(compiled, &executable).unwrap();
    let cases: serde_json::Value = serde_json::from_str(include_str!("../../../../../tests/fixtures/cli-arguments.json")).unwrap();
    for helper_flag in ["--cpa-antigravity-cli", "--cpa-copilot-cli", "--user-option"] {
        let mut arguments = vec![
            helper_flag.into(), path_to_string(&work), "trailing slash \\".into(),
            "quote \" and \\\"".into(), "literal $value & [x] 'quoted'".into(), String::new(),
        ];
        for fixture in cases.as_array().unwrap() {
            if let Some(expected) = fixture["expected"].as_array() {
                arguments.extend(expected.iter().map(|v| v.as_str().unwrap().to_string()));
            }
        }
        run(&format!(
            "{}; if (![IO.File]::Exists({})) {{ throw 'GUI helper is still running' }}",
            windows_powershell_cli_script(&executable, &work, &arguments),
            windows_powershell_single_quoted_literal(&path_to_string(&work.join("finished.txt"))),
        ));
        let received: Vec<_> = fs::read_to_string(work.join("arguments.txt")).unwrap().lines()
            .map(|l| String::from_utf8(base64::engine::general_purpose::STANDARD.decode(l).unwrap()).unwrap())
            .collect();
        assert_eq!(received, arguments);
        fs::remove_file(work.join("finished.txt")).unwrap();
    }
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
fn windows_desktop_stop_matching_and_isolation() {
    let claude = PathBuf::from(r"C:\Apps\Claude's Desktop\Claude.exe");
    assert!(windows_process_matches_stop_target(&claude, Some(&claude), None, &[]));
    assert!(!windows_process_matches_stop_target(Path::new(r"C:\Apps\Claude's Desktop.old\Claude.exe"), Some(&claude), None, &[]));
    let store_root = PathBuf::from(r"C:\Program Files\WindowsApps\Anthropic.Claude_family");
    assert!(windows_process_matches_stop_target(&store_root.join("Claude.exe"), None, Some(&store_root), &[]));
    assert!(!windows_process_matches_stop_target(Path::new(r"C:\Program Files\WindowsApps\Other\Claude.exe"), None, Some(&store_root), &[]));

    let codex = PathBuf::from(r"C:\Apps\Codex\Codex.exe");
    assert!(windows_process_matches_stop_target(&codex, Some(&codex), None, &["ChatGPT.exe", "Codex.exe"]));
    assert!(!windows_process_matches_stop_target(Path::new(r"C:\Apps\Codex\helper.exe"), Some(&codex), None, &["ChatGPT.exe", "Codex.exe"]));
    let opencode = PathBuf::from(r"C:\Users\tester\AppData\Local\Programs\@opencode-aidesktop\OpenCode.exe");
    assert!(windows_process_matches_stop_target(&opencode, Some(&opencode), None, &["OpenCode.exe"]));
    assert!(!windows_process_matches_stop_target(Path::new(r"C:\Users\tester\AppData\Local\Programs\other\OpenCode.exe"), Some(&opencode), None, &["OpenCode.exe"]));

    struct Processes { children: Vec<Child>, _dir: TestDir }
    impl Drop for Processes {
        fn drop(&mut self) {
            for child in &mut self.children { let _ = child.kill(); let _ = child.wait(); }
        }
    }
    let dir = TestDir::new("desktop-restart");
    let executable = env::current_exe().unwrap();
    let target = dir.path().join("DesktopTest.exe");
    fs::copy(&executable, &target).unwrap();
    let mut processes = Processes { children: Vec::new(), _dir: dir };
    for (index, app) in [&target, &executable].into_iter().enumerate() {
        let marker = processes._dir.path().join(format!("ready-{index}"));
        let mut command = Command::new(app);
        command.args(["--exact", "launch::tests::desktop_restart_test_process", "--ignored"])
            .env("CPA_DESKTOP_RESTART_TEST_MARKER", &marker).stdout(Stdio::null()).stderr(Stdio::null());
        configure_background_command(&mut command);
        processes.children.push(command.spawn().unwrap());
        for _ in 0..100 { if marker.exists() { break; } thread::sleep(Duration::from_millis(50)); }
        assert!(marker.exists(), "desktop helper did not start");
    }
    let installation = DesktopAppTarget::Application(target);
    stop_desktop_target(AgentClient::ClaudeDesktop, &installation, "Test Desktop").unwrap();
    assert!(processes.children[0].try_wait().unwrap().is_some());
    assert!(processes.children[1].try_wait().unwrap().is_none(), "unrelated installation must keep running");
    stop_desktop_target(AgentClient::ClaudeDesktop, &installation, "Test Desktop").unwrap();
}

struct HarnessRestartFixture {
    state: DeepSeekHarnessProcessState,
    dir: TestDir,
}

impl Drop for HarnessRestartFixture {
    fn drop(&mut self) {
        let _ = stop_managed_deepseek_harness(&self.state);
    }
}

fn harness_restart_fixture() -> HarnessRestartFixture {
    let dir = TestDir::new("harness-restart");
    #[cfg(windows)]
    let (executable, mut arguments) = (windows_powershell_executable(), vec![
        "-NoLogo".into(), "-NoProfile".into(), "-NonInteractive".into(), "-Command".into(),
        "[IO.File]::AppendAllText((Join-Path (Get-Location).Path 'launches.txt'), ((Get-Location).Path + [Environment]::NewLine)); Start-Sleep -Seconds 60".into(),
    ]);
    #[cfg(unix)]
    let (executable, mut arguments) = (PathBuf::from("/bin/sh"), vec!["-c".into(), "pwd >> launches.txt; sleep 60".into()]);
    arguments.extend(parse_custom_launch_arguments(Some("'' 'two words' 'a\"b' 'C:\\workspace\\' '--verbose' '--verbose'")).unwrap());
    let mut options = deepseek_harness_options("web");
    options.web_port = Some(0);
    options.trusted_hosts = vec!["localhost".into()];
    options.patches = vec!["preserve a value with spaces".into()];
    let fixture = HarnessRestartFixture { state: DeepSeekHarnessProcessState::default(), dir };
    launch_managed_deepseek_harness(&fixture.state, &executable, fixture.dir.path(), &arguments, "web", Some(&options)).unwrap();
    wait_for_harness_launches(&fixture, 1);
    fixture
}

fn wait_for_harness_launches(fixture: &HarnessRestartFixture, expected: usize) {
    for _ in 0..100 {
        if fs::read_to_string(fixture.dir.path().join("launches.txt")).unwrap_or_default().lines().count() >= expected {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("test process did not record launch {expected}");
}

#[test]
fn harness_web_restart_lifecycle_and_error_handling() {
    assert!(restart_managed_deepseek_harness(&DeepSeekHarnessProcessState::default()).is_err());

    let fixture = harness_restart_fixture();
    let old_pid = fixture.state.status().unwrap().pid;
    let snapshot = fixture.state.process.lock().unwrap().as_ref().unwrap().launch.clone();
    let status = restart_managed_deepseek_harness_with(
        &fixture.state,
        |child| {
            assert!(fixture.state.process.try_lock().is_err());
            terminate_deepseek_harness_process_tree(child)
        },
        |executable, directory, arguments| {
            assert!(fixture.state.process.try_lock().is_err());
            assert_eq!((executable, directory, arguments), (snapshot.executable.as_path(), snapshot.working_directory.as_path(), snapshot.arguments.as_slice()));
            spawn_managed_deepseek_harness(executable, directory, arguments)
        },
    )
    .unwrap();
    assert!(status.running && status.pid != old_pid);
    wait_for_harness_launches(&fixture, 2);
    let lines: Vec<_> = fs::read_to_string(fixture.dir.path().join("launches.txt")).unwrap().lines().map(str::to_string).collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], lines[1]);
    let options = fixture.state.process.lock().unwrap().as_ref().unwrap().launch.options.clone().unwrap();
    assert_eq!((options.web_port, options.trusted_hosts, options.patches), (Some(0), vec!["localhost".into()], vec!["preserve a value with spaces".into()]));

    // Stop failure retains process; non-web mode rejects without stopping.
    let pid = fixture.state.status().unwrap().pid;
    assert_eq!(
        restart_managed_deepseek_harness_with(&fixture.state, |_| Err("stop failed".into()), |_, _, _| panic!("must not spawn")).unwrap_err(),
        "stop failed"
    );
    assert_eq!(fixture.state.status().unwrap().pid, pid);

    fixture.state.process.lock().unwrap().as_mut().unwrap().mode = "headless".into();
    assert!(restart_managed_deepseek_harness(&fixture.state).unwrap_err().contains("Web"));
    assert_eq!(fixture.state.status().unwrap().pid, pid);

    // Spawn failure transitions state to stopped.
    fixture.state.process.lock().unwrap().as_mut().unwrap().mode = "web".into();
    assert_eq!(
        restart_managed_deepseek_harness_with(&fixture.state, terminate_deepseek_harness_process_tree, |_, _, _| Err("spawn failed".into())).unwrap_err(),
        "spawn failed"
    );
    assert!(!fixture.state.status().unwrap().running);
}

#[test]
fn launch_directories_terminals_targets_and_deepseek_arguments() {
    assert_eq!(normalize_agent_terminal("missing-terminal"), DEFAULT_AGENT_TERMINAL);
    assert_eq!(normalize_agent_terminal(" auto "), "auto");
    assert!(resolve_launch_directory(Some("relative/project"), Path::new("/fallback")).unwrap_err().contains("absolute path"));
    let fallback = if cfg!(target_os = "windows") { Path::new(r"C:\Users\tester") } else { Path::new("/home/tester") };
    assert_eq!(resolve_launch_directory(None, fallback).unwrap(), fallback);

    assert_eq!(agent_cli_launch_arguments(AgentClient::DeepSeekHarness, None).unwrap(), ["web"]);
    assert!(agent_cli_launch_arguments(AgentClient::Codex, None).unwrap().is_empty());
    let dsh = agent_launch_targets(AgentClient::DeepSeekHarness, Some(Path::new("dsh")), Some("0.1.2-rc.1"), false);
    assert_eq!((dsh.len(), dsh[0].id.as_str(), dsh[0].label.as_str(), dsh[0].detail.as_str()), (1, "cli", "DeepSeek Harness Web", "dsh web"));

    let mut web = deepseek_harness_options("web");
    web.web_host = Some("127.0.0.1".into());
    web.web_port = Some(0);
    web.open_browser = Some(false);
    web.trusted_hosts = vec!["localhost:3000".into(), "example.test".into()];
    web.patches = vec!["./extra.yml".into()];
    assert_eq!(
        build_deepseek_harness_launch_arguments(Some(&web)).unwrap(),
        ["web", "--patch", "./extra.yml", "--host", "127.0.0.1", "--port", "0", "--no-open", "--trusted-host", "localhost:3000", "--trusted-host", "example.test"]
    );
    for mode in ["acp", "sdk", "sdk-minimal"] {
        assert_eq!(build_deepseek_harness_launch_arguments(Some(&deepseek_harness_options(mode))).unwrap(), ["--profile", mode]);
    }
    let mut headless = deepseek_harness_options("headless");
    assert!(build_deepseek_harness_launch_arguments(Some(&headless)).is_err());
    headless.task = Some("review this repository".into());
    assert_eq!(build_deepseek_harness_launch_arguments(Some(&headless)).unwrap(), ["--profile", "headless", "review this repository"]);

    let mut custom = deepseek_harness_options("custom");
    assert!(build_deepseek_harness_launch_arguments(Some(&custom)).is_err());
    custom.profile = Some("tui-dev".into());
    assert_eq!(build_deepseek_harness_launch_arguments(Some(&custom)).unwrap(), ["--profile", "tui-dev"]);
    assert!(agent_cli_launch_arguments(AgentClient::Codex, Some(&web)).is_err());

    // Port availability checks
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut occupied = deepseek_harness_options("web");
    occupied.web_port = Some(listener.local_addr().unwrap().port());
    assert!(ensure_deepseek_harness_web_endpoint_available(Some(&occupied)).unwrap_err().contains("is in use"));
    ensure_deepseek_harness_web_endpoint_available(Some(&web)).unwrap();

    // Launch targets matrix
    let ids = |targets: Vec<ecpa_core::AgentLaunchTarget>| targets.into_iter().map(|t| t.id).collect::<Vec<_>>();
    assert_eq!(ids(agent_launch_targets(AgentClient::Codex, Some(Path::new("codex")), Some("1.0.0"), true)), ["app", "cli"]);
    let oc_app = agent_launch_targets(AgentClient::OpenCode, None, None, true);
    assert_eq!((oc_app[0].id.as_str(), oc_app[0].label.as_str()), ("app", "OpenCode Desktop"));
    assert_eq!(ids(agent_launch_targets(AgentClient::OpenCode, Some(Path::new("opencode")), None, true)), ["cli", "app"]);
    assert_eq!(ids(agent_launch_targets(AgentClient::ZCode, Some(Path::new("agent")), Some("1.0.0"), false)), ["app"]);
    assert_eq!(ids(agent_launch_targets(AgentClient::KimiCode, Some(Path::new("agent")), None, false)), ["cli"]);

    // macOS ps bundle scoping
    let app = Path::new("/Applications/Claude Desktop.app/Contents/MacOS/Claude");
    let ps = "10 /Applications/Claude Desktop.app/Contents/MacOS/Claude\n11 /Applications/Claude Desktop.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper\n12 /Applications/Claude Desktop.app.old/Contents/MacOS/Claude\n13 /Users/test/Claude Desktop.app/Contents/MacOS/Claude\n14 /usr/local/bin/claude\n";
    assert_eq!(desktop_process_ids_from_ps(ps, app), vec![10, 11]);
    assert!(desktop_process_ids_from_ps("bad input\n-1 /opt/desktop", Path::new("/opt/desktop")).is_empty());
}

#[test]
fn managed_deepseek_harness_state_stops_only_its_tracked_process() {
    #[cfg(windows)]
    let child = {
        let mut c = Command::new(windows_powershell_executable());
        c.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 30"]);
        configure_background_command(&mut c);
        c.spawn().unwrap()
    };
    #[cfg(unix)]
    let child = {
        use std::os::unix::process::CommandExt;
        Command::new("sh").args(["-c", "sleep 30"]).process_group(0).spawn().unwrap()
    };
    let state = DeepSeekHarnessProcessState::default();
    let pid = child.id();
    *state.process.lock().unwrap() = Some(ManagedDeepSeekHarnessProcess {
        child,
        mode: "test".into(),
        launch: DeepSeekHarnessLaunchSnapshot { executable: PathBuf::new(), working_directory: PathBuf::new(), arguments: Vec::new(), options: None },
    });
    let running = state.status().unwrap();
    assert!((running.running, running.pid, running.mode.as_deref()) == (true, Some(pid), Some("test")));
    stop_managed_deepseek_harness(&state).unwrap();
    assert!(!state.status().unwrap().running);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_desktop_stop_spec_and_process_termination() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let dir = TestDir::new("linux-stop-spec");
    let bin_dir = dir.path().join("usr/bin");
    let lib_dir = dir.path().join("usr/lib/chatgpt");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&lib_dir).unwrap();
    let gui_binary = lib_dir.join("ChatGPT");
    fs::write(&gui_binary, b"stub").unwrap();
    let canonical_gui = fs::canonicalize(&gui_binary).unwrap();
    let mut cache = HashMap::new();

    // Case 1: Bash wrapper -> exec ChatGPT + "(deleted)" suffix
    let wrapper = write_exec_script(&bin_dir, "chatgpt", &format!("exec \"{}\" --ozone-platform=wayland \"$@\"", gui_binary.display()));
    let spec = LinuxDesktopStopSpec::for_application(&wrapper);
    assert!(linux_process_matches_spec_parts(Some(&canonical_gui), &[canonical_gui.as_path()], None, &spec, &mut cache));
    let deleted = PathBuf::from(format!("{} (deleted)", canonical_gui.display()));
    assert!(linux_process_matches_spec_parts(Some(&deleted), &[], None, &spec, &mut cache));
    assert!(!linux_process_matches_spec_parts(Some(Path::new("/usr/bin/codex")), &[Path::new("/usr/bin/codex")], None, &spec, &mut cache));

    // Case 2: Symlink -> codex-launcher sibling discovery
    let launcher = write_exec_script(&lib_dir, "codex-launcher", "launcher_dir=\"$(dirname \"$(readlink -f \"$0\")\")\"\nexec \"${launcher_dir}/ChatGPT\" \"$@\"");
    let official_link = bin_dir.join("chatgpt-official");
    symlink(&launcher, &official_link).unwrap();
    let official_spec = LinuxDesktopStopSpec::for_application(&official_link);
    assert!(linux_process_matches_spec_parts(Some(&canonical_gui), &[], None, &official_spec, &mut cache));

    // Case 3: System-Electron wrapper matches only its app.asar payload
    let claude_dir = dir.path().join("usr/lib/claude-desktop");
    fs::create_dir_all(&claude_dir).unwrap();
    let claude_asar = claude_dir.join("app.asar");
    fs::write(&claude_asar, b"asar").unwrap();
    let canonical_asar = fs::canonicalize(&claude_asar).unwrap();
    let claude_wrapper = write_exec_script(&bin_dir, "claude-desktop", &format!("exec /usr/bin/electron34 \"{}\" \"$@\"", claude_asar.display()));
    let claude_spec = LinuxDesktopStopSpec::for_application(&claude_wrapper);
    assert!(linux_process_matches_spec_parts(Some(Path::new("/usr/bin/electron34")), &[Path::new("/usr/bin/electron34"), canonical_asar.as_path()], None, &claude_spec, &mut cache));
    assert!(!linux_process_matches_spec_parts(Some(Path::new("/usr/bin/electron34")), &[Path::new("/usr/bin/electron34"), Path::new("/usr/lib/other-app/app.asar")], None, &claude_spec, &mut cache));

    // Case 4: Flatpak export binary extracts app ID
    let flatpak_bin = dir.path().join("flatpak/exports/bin/com.openai.chatgpt");
    fs::create_dir_all(flatpak_bin.parent().unwrap()).unwrap();
    fs::write(&flatpak_bin, b"#!/bin/sh\n").unwrap();
    assert_eq!(LinuxDesktopStopSpec::for_application(&flatpak_bin).flatpak_app_id.as_deref(), Some("com.openai.chatgpt"));

    // Case 5: Live AppImage stop via APPIMAGE env
    let appimage = dir.path().join("opencode-desktop-linux-amd64.AppImage");
    fs::write(&appimage, []).unwrap();
    let mut appimage_child = Command::new("sleep").arg("30").env("APPIMAGE", &appimage).spawn().unwrap();
    thread::sleep(Duration::from_millis(100));
    stop_desktop_target(AgentClient::OpenCode, &DesktopAppTarget::Application(appimage), "OpenCode Desktop").unwrap();
    appimage_child.wait().unwrap();
    assert!(appimage_child.try_wait().unwrap().is_some());

    // Case 6: Live wrapper stop
    let sleep_path = Path::new("/bin/sleep").is_file().then(|| PathBuf::from("/bin/sleep")).unwrap_or_else(|| PathBuf::from("/usr/bin/sleep"));
    let fake_chatgpt = lib_dir.join("ChatGPT");
    fs::copy(&sleep_path, &fake_chatgpt).unwrap();
    fs::set_permissions(&fake_chatgpt, fs::Permissions::from_mode(0o755)).unwrap();
    let exec_wrapper = write_exec_script(&bin_dir, "chatgpt-live", &format!("exec \"{}\" \"$@\"", fake_chatgpt.display()));
    let mut wrapper_child = Command::new(&exec_wrapper).arg("30").spawn().unwrap();
    thread::sleep(Duration::from_millis(120));
    stop_desktop_target(AgentClient::Codex, &DesktopAppTarget::Application(exec_wrapper), "Codex App").unwrap();
    wrapper_child.wait().unwrap();
    assert!(wrapper_child.try_wait().unwrap().is_some());
}

#[test]
fn pi_launch_strips_conflicting_env_vars_only_when_configured() {
    assert_eq!(pi_launch_env_remove(true), &["CLIPROXYAPI_API_KEY", "CLIPROXYAPI_BASE_URL"]);
    assert!(pi_launch_env_remove(false).is_empty());

    let cmd_line = windows_terminal_cmd_line_with_env_remove(Path::new(r"C:\Tools\pi.cmd"), pi_launch_env_remove(true));
    assert_eq!(cmd_line, r#"set CLIPROXYAPI_API_KEY=& set CLIPROXYAPI_BASE_URL=& call "C:\Tools\pi.cmd""#);

    let exe_line = windows_terminal_cmd_line_with_env_remove(Path::new(r"C:\Tools\pi.exe"), pi_launch_env_remove(true));
    assert_eq!(exe_line, r#"set CLIPROXYAPI_API_KEY=& set CLIPROXYAPI_BASE_URL=& "C:\Tools\pi.exe""#);

    let ps_script = windows_powershell_cli_script_with_env_remove(
        Path::new(r"C:\Tools\pi.exe"),
        Path::new(r"C:\Work"),
        &[],
        pi_launch_env_remove(true),
    );
    assert!(ps_script.starts_with(
        "Remove-Item -LiteralPath 'Env:CLIPROXYAPI_API_KEY' -ErrorAction SilentlyContinue; \
         Remove-Item -LiteralPath 'Env:CLIPROXYAPI_BASE_URL' -ErrorAction SilentlyContinue; "
    ));
    assert_eq!(
        windows_powershell_cli_script_with_env_remove(Path::new(r"C:\Tools\pi.exe"), Path::new(r"C:\Work"), &[], &[]),
        windows_powershell_cli_script(Path::new(r"C:\Tools\pi.exe"), Path::new(r"C:\Work"), &[]),
    );
}

#[cfg(target_os = "linux")]
#[test]
fn pi_launch_linux_terminal_removes_conflicting_env_vars_when_configured() {
    let recorder = ArgumentRecorder::new();
    let terminal = recorder.script("terminal", "shift; exec \"$@\"");
    let executable = recorder.script(
        "pi-recorder",
        "printf '%s\\0' \"${CLIPROXYAPI_API_KEY-unset}\" \"${CLIPROXYAPI_BASE_URL-unset}\" > env",
    );

    let mut clean_cmd = linux_cli_terminal_command(
        &terminal,
        &["-e"],
        &executable,
        recorder.0.path(),
        &[],
        pi_launch_env_remove(true),
        &[],
    );
    let removed: Vec<&std::ffi::OsStr> = clean_cmd
        .get_envs()
        .filter_map(|(k, v)| v.is_none().then_some(k))
        .collect();
    assert!(removed.contains(&std::ffi::OsStr::new("CLIPROXYAPI_API_KEY")));
    assert!(removed.contains(&std::ffi::OsStr::new("CLIPROXYAPI_BASE_URL")));
    assert!(clean_cmd.status().unwrap().success());
    assert_eq!(recorder.read("env"), ["unset", "unset"]);

    let mut unconfigured_cmd = linux_cli_terminal_command(
        &terminal,
        &["-e"],
        &executable,
        recorder.0.path(),
        &[],
        pi_launch_env_remove(false),
        &[],
    );
    let unconfigured_removed: Vec<&std::ffi::OsStr> = unconfigured_cmd
        .get_envs()
        .filter_map(|(k, v)| v.is_none().then_some(k))
        .collect();
    assert!(!unconfigured_removed.contains(&std::ffi::OsStr::new("CLIPROXYAPI_API_KEY")));
    assert!(!unconfigured_removed.contains(&std::ffi::OsStr::new("CLIPROXYAPI_BASE_URL")));
    unconfigured_cmd
        .env("CLIPROXYAPI_API_KEY", "custom-key")
        .env("CLIPROXYAPI_BASE_URL", "http://127.0.0.1:9999");
    assert!(unconfigured_cmd.status().unwrap().success());
    assert_eq!(recorder.read("env"), ["custom-key", "http://127.0.0.1:9999"]);
}
