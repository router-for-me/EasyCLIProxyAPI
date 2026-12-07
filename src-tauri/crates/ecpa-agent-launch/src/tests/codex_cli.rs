use super::support::*;
use super::*;

#[test]
fn codex_cli_windows_batch_arguments_preserve_spaces_and_shell_mode() {
    assert_eq!(windows_batch_command_arguments(false), ["/D", "/C", "call"]);
    assert_eq!(windows_batch_command_arguments(true), ["/D", "/K", "call"]);
    for ext in ["cmd", "bat"] {
        let p = format!(r"C:\CLI tools\codex.{ext}");
        assert_eq!(windows_batch_executable_argument(Path::new(&p)), format!(r#""{p}""#));
    }
}

#[cfg(unix)]
mod unix {
    use super::*;

    fn counted_fixture(directory: &Path, version: &str) -> PathBuf {
        write_exec_script(
            directory,
            "codex",
            &format!(
                "printf '%s\\n' \"$*\" >> \"$0.calls\"\nif [ \"$1\" = --version ]; then printf '{version}\\n'; else printf 'launched:%s\\n' \"$0\"; fi"
            ),
        )
    }

    fn calls(path: &Path) -> Vec<String> {
        fs::read_to_string(format!("{}.calls", path.display()))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn isolated_test(name: &str, environment_override: &str, test: impl FnOnce(&Path)) {
        if let Some(home) = env::var_os("CPA_CODEX_CLI_TEST_HOME") {
            test(Path::new(&home));
            return;
        }
        let home = TestDir::new("codex-cli-isolated");
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", &format!("tests::codex_cli::unix::{name}"), "--nocapture"])
            .env_clear()
            .env("CPA_CODEX_CLI_TEST_HOME", home.path())
            .env("HOME", home.path())
            .env("CODEX_HOME", home.path().join(".codex"))
            .env("XDG_CONFIG_HOME", home.path().join(".config"))
            .env("PATH", home.path().join("path"))
            .env("CODEX_CLI_PATH", environment_override)
            .current_dir(home.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn codex_cli_whitespace_environment_override_uses_path() {
        isolated_test("codex_cli_whitespace_environment_override_uses_path", " \t\n ", |home| {
            let cli = counted_fixture(&home.join("path"), "codex-cli 1.2.3");
            let (status, executable) = inspect_agent_config_and_executable(AgentClient::Codex, home, 8317, "fixture-key", None, None);
            let plan = prepare_codex_cli_launch(home, &status, executable, &[]).unwrap();
            assert_eq!(plan.executable, cli);
            assert!(plan.arguments.is_empty());
            assert_eq!(calls(&cli), ["--version"]);
        });
    }

    #[test]
    fn codex_cli_environment_override_prepares_launch_without_probing_path_installation() {
        isolated_test("codex_cli_environment_override_prepares_launch_without_probing_path_installation", "environment/codex", |home| {
            let cli = counted_fixture(&home.join("environment"), "codex-cli 2.0.0");
            let fallback = counted_fixture(&home.join("path"), "codex-cli 1.0.0");
            let (status, executable) = inspect_agent_config_and_executable(AgentClient::Codex, home, 8317, "fixture-key", None, None);
            let plan = prepare_codex_cli_launch(home, &status, executable, &[]).unwrap();
            assert_eq!(status.cli_version.as_deref(), Some("codex-cli 2.0.0"));
            assert_eq!(plan.executable, cli);
            assert!(plan.arguments.is_empty());
            assert_eq!(env::split_paths(&plan.environment_path).next().unwrap(), home.join("environment"));
            assert_eq!(calls(&cli), ["--version"]);
            assert!(calls(&fallback).is_empty());
        });
    }

    #[test]
    fn codex_cli_failed_overrides_cannot_prepare_another_installation() {
        isolated_test("codex_cli_failed_overrides_cannot_prepare_another_installation", "broken/codex", |home| {
            let fallback = counted_fixture(&home.join("path"), "codex-cli 1.0.0");
            let broken = write_exec_script(&home.join("broken"), "codex", "printf '%s\\n' \"$*\" >> \"$0.calls\"\nexit 1");
            let missing = home.join("missing");
            for manual in [Some(missing.as_path()), Some(broken.as_path()), None] {
                let (status, executable) = inspect_agent_config_and_executable(AgentClient::Codex, home, 8317, "fixture-key", manual, None);
                let error = prepare_codex_cli_launch(home, &status, executable, &[]).unwrap_err();
                assert!(error.contains("configured CLI path"), "{error}");
                assert!(calls(&fallback).is_empty());
            }
            assert_eq!(calls(&broken), ["--version", "--version"]);
        });
    }

    #[test]
    fn codex_cli_path_wins_and_private_desktop_bins_are_not_scanned() {
        let home = TestDir::new("codex-cli-private");
        let desktop_dir = home.path().join("AppData/Local/OpenAI/Codex/bin/private-version");
        let desktop = counted_fixture(&desktop_dir, "codex-cli 9.9.9");
        write_exec_script(&desktop_dir, "codex.exe", "printf 'codex-cli 9.9.9\\n'");
        let path_dir = home.path().join("terminal bin");
        let cli = counted_fixture(&path_dir, "codex-cli 1.2.3");
        let path = env::join_paths([&path_dir]).unwrap();
        let dirs = agent_executable_directories_from_environment(home.path(), |n| (n == "PATH").then(|| path.clone()), &[]);

        let resolved = resolve_codex_cli_in_directories(home.path(), None, None, &dirs).unwrap().unwrap();
        assert_eq!((resolved.path, resolved.version.as_str()), (cli.clone(), "codex-cli 1.2.3"));
        assert!(calls(&desktop).is_empty());

        fs::remove_file(&cli).unwrap();
        assert!(resolve_codex_cli_in_directories(home.path(), None, None, &dirs).unwrap().is_none());
        assert_eq!(resolve_codex_cli_in_directories(home.path(), None, None, &[desktop_dir]).unwrap().unwrap().path, desktop);
    }

    #[test]
    fn codex_cli_priority_shims_and_invalid_overrides() {
        let home = TestDir::new("codex-cli-priority");
        let manual = counted_fixture(&home.path().join("manual bin"), "codex-cli 3.0.0");
        let env_cli = counted_fixture(&home.path().join("environment"), "codex-cli 2.0.0");
        let path_cli = counted_fixture(&home.path().join("path"), "codex-cli 1.0.0");
        let dirs = [path_cli.parent().unwrap().to_path_buf()];
        let resolve = |m: Option<&Path>, e: Option<&Path>| resolve_codex_cli_in_directories(home.path(), m, e, &dirs);

        assert_eq!(resolve(Some(&manual), Some(&env_cli)).unwrap().unwrap().path, manual);
        assert!(calls(&env_cli).is_empty());
        assert_eq!(resolve(None, Some(&env_cli)).unwrap().unwrap().path, env_cli);

        let broken = write_exec_script(&home.path().join("broken"), "codex", "printf 'codex-cli 0.0.0\\n' >&2; exit 1");
        assert!(resolve(Some(&broken), Some(&env_cli)).is_err());
        assert!(resolve(None, Some(&broken)).is_err());
        assert!(resolve(Some(&home.path().join("missing")), None).is_err());
        assert!(calls(&path_cli).is_empty());
        assert_eq!(resolve(None, None).unwrap().unwrap().path, path_cli);

        let first = counted_fixture(&home.path().join("first"), "codex-cli 1.0.0");
        let later = counted_fixture(&home.path().join("later"), "codex-cli 2.0.0");
        let shim_dirs = [&broken, &first, &later].map(|p| p.parent().unwrap().to_path_buf());
        let resolved = resolve_codex_cli_in_directories(home.path(), None, None, &shim_dirs).unwrap().unwrap();
        assert_eq!(resolved.path, first);
        assert_eq!(calls(&first), ["--version"]);
        assert!(calls(&later).is_empty());
        assert!(resolve_codex_cli_in_directories(home.path(), None, None, &shim_dirs[..1]).unwrap().is_none());
    }

    #[test]
    fn codex_cli_status_and_launch_preparation_share_one_probe_and_target() {
        isolated_test("codex_cli_status_and_launch_preparation_share_one_probe_and_target", "environment/codex", |home| {
            let cli = write_exec_script(&home.join("CLI with spaces"), "codex", "printf '%s\\n' \"$*\" >> \"$0.calls\"\nnode \"$0\" \"$@\"");
            let node = write_exec_script(
                &home.join(".nvm/versions/node/fixture/bin"),
                "node",
                "if [ \"$2\" = --version ]; then printf 'codex-cli 1.2.3\\n'; else printf 'launched:%s\\n' \"$1\"; shift; printf 'PATH:%s\\n' \"$PATH\"; printf 'arg:%s\\n' \"$@\"; fi",
            );
            let env_cli = counted_fixture(&home.join("environment"), "codex-cli 2.0.0");
            let fallback = counted_fixture(&home.join("path"), "codex-cli 1.0.0");

            let (status, executable) = inspect_agent_config_and_executable(AgentClient::Codex, home, 8317, "fixture-key", Some(&cli), None);
            assert_eq!(status.cli_version.as_deref(), Some("codex-cli 1.2.3"));
            assert!(status.launch_targets.iter().any(|t| t.id == "cli"));
            let arguments = vec!["fixture-launch".into(), "two words".into(), "&literal".into(), "\"quoted\"".into(), String::new()];
            let plan = prepare_codex_cli_launch(home, &status, executable, &arguments).unwrap();
            assert_eq!((&plan.executable, &plan.arguments), (&cli, &arguments));

            let dirs: Vec<_> = env::split_paths(&plan.environment_path).collect();
            assert_eq!(dirs[0], cli.parent().unwrap());
            assert_eq!(dirs.iter().filter(|d| *d == cli.parent().unwrap()).count(), 1);
            assert!(dirs.contains(&node.parent().unwrap().to_path_buf()) && dirs.contains(&home.join("path")));
            assert_eq!(calls(&cli), ["--version"]);

            let output = Command::new(&plan.executable)
                .args(&plan.arguments)
                .env_clear()
                .env("PATH", &plan.environment_path)
                .current_dir(home)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let mut expected = vec![format!("launched:{}", cli.display()), format!("PATH:{}", plan.environment_path.to_string_lossy())];
            expected.extend(arguments.iter().map(|a| format!("arg:{a}")));
            assert_eq!(String::from_utf8_lossy(&output.stdout).lines().collect::<Vec<_>>(), expected);
            assert_eq!(calls(&cli), ["--version", &arguments.join(" ")]);
            assert!(calls(&env_cli).is_empty() && calls(&fallback).is_empty());
        });
    }

    #[test]
    fn codex_cli_status_refresh_concurrency_and_streams() {
        let home = TestDir::new("codex-cli-refresh");
        let (status, executable) = inspect_agent_config_and_executable(
            AgentClient::Codex, home.path(), 8317, "fixture-key", Some(&home.path().join("missing")), None,
        );
        assert!(executable.is_none() && status.cli_version.is_none());
        assert!(!status.launch_targets.iter().any(|t| t.id == "cli"));
        assert!(status.error.unwrap().contains("configured CLI path"));

        let dir = home.path().join("bin");
        let cli = counted_fixture(&dir, "codex-cli 1.0.0");
        let inspect = || inspect_agent_config_with_executables(AgentClient::Codex, home.path(), 8317, "fixture-key", Some(&cli), None);
        assert_eq!(inspect().cli_version.as_deref(), Some("codex-cli 1.0.0"));
        counted_fixture(&dir, "codex-cli 2.0.0");
        assert_eq!(inspect().cli_version.as_deref(), Some("codex-cli 2.0.0"));
        assert_eq!(calls(&cli), ["--version", "--version"]);

        let other = counted_fixture(&home.path().join("other"), "codex-cli 3.0.0");
        assert_eq!(resolve_codex_cli_in_directories(home.path(), None, Some(&other), &[]).unwrap().unwrap().path, other);
        assert_eq!(resolve_codex_cli_in_directories(home.path(), None, None, &[other.parent().unwrap().into(), dir]).unwrap().unwrap().path, other);

        let concurrent = counted_fixture(&home.path().join("conc"), "codex-cli 1.0.0");
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let res = resolve_codex_cli_in_directories(home.path(), Some(&concurrent), None, &[]).unwrap().unwrap();
                    assert_eq!((res.path, res.version.as_str()), (concurrent.clone(), "codex-cli 1.0.0"));
                });
            }
        });
        assert_eq!(calls(&concurrent), vec!["--version"; 4]);

        for (name, stream) in [("stdout", ""), ("stderr", ">&2")] {
            let probe = write_exec_script(&home.path().join(name), "codex", &format!("if read input; then exit 9; fi\nprintf 'codex-cli 1.2.3\\n' {stream}"));
            assert_eq!(read_agent_version(&probe, home.path()).as_deref(), Some("codex-cli 1.2.3"));
        }
        let empty = write_exec_script(&home.path().join("empty"), "codex", "exit 0");
        assert!(resolve_codex_cli_in_directories(home.path(), Some(&empty), None, &[]).is_err());
    }

    #[test]
    fn codex_cli_probe_keeps_five_second_timeout_and_skips_timed_out_candidate() {
        let home = TestDir::new("codex-cli-timeout");
        let slow = write_exec_script(&home.path().join("slow"), "codex", "/bin/sleep 15");
        let valid = counted_fixture(&home.path().join("valid"), "codex-cli 1.0.0");
        let started = Instant::now();
        let result = resolve_codex_cli_in_directories(
            home.path(), None, None, &[slow.parent().unwrap().into(), valid.parent().unwrap().into()],
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.path, valid);
        assert!(started.elapsed() >= Duration::from_secs(5) && started.elapsed() < Duration::from_secs(8));
    }
}
