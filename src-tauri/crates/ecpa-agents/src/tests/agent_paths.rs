use super::support::*;
use super::*;
use std::collections::HashMap;

#[test]
fn installation_detection_separates_executables_from_version_metadata() {
    for client in [
        AgentClient::ClaudeCode,
        AgentClient::Codex,
        AgentClient::OpenCode,
        AgentClient::OpenClaw,
        AgentClient::Hermes,
        AgentClient::DeepSeekHarness,
        AgentClient::KimiCode,
        AgentClient::GrokBuild,
        AgentClient::Omp,
    ] {
        assert!(agent_installation_detected(client, None, true, false));
        assert!(!agent_installation_detected(client, None, false, false));
        assert!(!agent_installation_detected(
            client,
            Some("1.0.0"),
            false,
            false
        ));
    }
    assert!(agent_installation_detected(
        AgentClient::Codex,
        None,
        false,
        true
    ));
    assert!(agent_installation_detected(
        AgentClient::ClaudeDesktop,
        Some("1.0.0"),
        false,
        false,
    ));
}

#[test]
fn executable_directories_preserve_path_precedence_and_package_manager_locations() {
    let home = agent_test_home("agent-search-environment");
    let inherited = home.join("inherited");
    let registered = home.join("registered");
    let npm = home.join("custom-npm");
    let uv = home.join("custom-uv");
    let volta = home.join("custom-volta");
    let directories = agent_executable_directories_from_environment(
        &home,
        |name| match name {
            "PATH" => Some(env::join_paths([&inherited, &inherited.join(".")]).unwrap()),
            "NPM_CONFIG_PREFIX" => Some(npm.clone().into_os_string()),
            "UV_TOOL_BIN_DIR" => Some(uv.clone().into_os_string()),
            "VOLTA_HOME" => Some(volta.clone().into_os_string()),
            "BUN_INSTALL" => Some(std::ffi::OsString::new()),
            _ => None,
        },
        &[registered.clone(), inherited.clone(), PathBuf::new()],
    );
    assert_eq!(&directories[..2], &[inherited.clone(), registered]);
    assert_eq!(
        directories
            .iter()
            .filter(|path| **path == inherited)
            .count(),
        1
    );
    let npm_bin = if cfg!(target_os = "windows") {
        npm
    } else {
        npm.join("bin")
    };
    assert!(directories.contains(&npm_bin));
    assert!(directories.contains(&uv));
    assert!(directories.contains(&volta.join("bin")));
    assert!(directories.iter().all(|path| path.is_absolute()));
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn manual_executable_overrides_satisfy_the_agent_enable_check() {
    let home = agent_test_home("manual-executable-enable");
    let (cli_name, desktop_name) = if cfg!(target_os = "windows") {
        ("opencode.exe", "OpenCode-2.0.26.exe")
    } else {
        ("opencode", "opencode-desktop-2.0.26")
    };
    let cli = home.join(cli_name);
    let desktop = home.join(desktop_name);
    fs::write(&cli, "cli fixture").unwrap();
    fs::write(&desktop, "desktop fixture").unwrap();

    let overrides = HashMap::from([
        ("opencode".to_string(), path_to_string(&cli)),
        ("opencode:app".to_string(), path_to_string(&desktop)),
    ]);
    let (cli_override, desktop_override) =
        agent_executable_overrides(&overrides, AgentClient::OpenCode);
    assert_eq!(cli_override, Some(cli.as_path()));
    assert_eq!(desktop_override, Some(desktop.as_path()));

    let desktop_only =
        HashMap::from([("opencode:app".to_string(), path_to_string(&desktop))]);
    assert!(
        validate_agent_can_enable(AgentClient::OpenCode, &home, 8317, "test-key", Some(&desktop_only))
            .is_ok(),
        "a manually selected desktop application must satisfy the enable check"
    );
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn manual_pi_executable_override_wins_over_automatic_detection() {
    let home = agent_test_home("pi-manual-executable");
    let cli_name = if cfg!(target_os = "windows") { "pi.exe" } else { "pi" };
    let cli = home.join(cli_name);
    fs::write(&cli, "pi fixture").unwrap();
    let overrides = HashMap::from([(PI_AGENT_ID.to_string(), path_to_string(&cli))]);

    assert_eq!(resolve_pi_executable(&home, Some(&overrides)), Some(cli.clone()));
    assert_eq!(pi_executable_override(Some(&overrides)), Some(cli.as_path()));
    assert!(pi_executable_override(Some(&HashMap::new())).is_none());

    let missing = home.join("missing-pi");
    let stale = HashMap::from([(PI_AGENT_ID.to_string(), path_to_string(&missing))]);
    assert_ne!(resolve_pi_executable(&home, Some(&stale)), Some(missing.clone()));
    // The raw override is passed through unfiltered; consumers ignore it when it is not a file.
    assert_eq!(pi_executable_override(Some(&stale)), Some(missing.as_path()));
    fs::remove_dir_all(home).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn windows_cli_search_skips_shell_stubs_and_finds_runnable_shims() {
    let home = agent_test_home("agent-search-shims");
    let first = home.join("first");
    let second = home.join("second");
    fs::create_dir_all(first.join("agent.exe")).unwrap();
    fs::create_dir_all(&second).unwrap();
    fs::write(first.join("agent"), "shell stub").unwrap();
    fs::write(first.join("agent.ps1"), "powershell stub").unwrap();
    let executable = second.join("agent.cmd");
    fs::write(&executable, "@exit /b 1\r\n").unwrap();
    assert_eq!(
        find_named_agent_executable_in_directories(&[first, second], &["agent"]),
        Some(executable.clone()),
    );
    let version = read_agent_version(&executable, &home);
    assert_eq!(version, None);
    assert!(agent_installation_detected(
        AgentClient::ClaudeCode,
        version.as_deref(),
        agent_cli_executable(&executable),
        false,
    ));
    fs::remove_dir_all(home).unwrap();
}

#[cfg(unix)]
#[test]
fn unix_cli_search_requires_executable_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let home = agent_test_home("agent-search-permissions");
    let executable = home.join("agent");
    fs::write(&executable, "exit 1\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        find_named_agent_executable_in_directories(&[home.clone()], &["agent"]),
        None
    );
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        find_named_agent_executable_in_directories(&[home.clone()], &["agent"]),
        Some(executable)
    );
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn configuration_paths_ignore_inherited_environment() {
    let home = agent_test_home("isolated-paths");
    for client in [
        "claude-code",
        "claude-desktop",
        "codex",
        "opencode",
        "openclaw",
        "hermes",
        "deepseek-harness",
        "zcode",
        "workbuddy",
        "antigravity-cli",
        "kimi-code",
        "grok-build",
        "pi",
    ] {
        let paths = config_paths(client, &home).unwrap();
        assert!(!paths.is_empty(), "{client}");
        assert!(
            paths.iter().all(|path| path.starts_with(&home)),
            "{client}: {paths:?}"
        );
    }
    if env::var_os("CPA_PATH_ISOLATION_CHILD").is_none() {
        let outside = home.join("inherited-environment");
        let mut command = Command::new(env::current_exe().unwrap());
        command.args([
            "--exact",
            "tests::agent_paths::configuration_paths_ignore_inherited_environment",
            "--nocapture",
        ]);
        command.env("CPA_PATH_ISOLATION_CHILD", "1");
        for variable in [
            "LOCALAPPDATA",
            "APPDATA",
            "XDG_CONFIG_HOME",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "HERMES_HOME",
            "OPENCODE_CONFIG",
            "OPENCODE_CONFIG_DIR",
            "KIMI_CODE_HOME",
            "KIMI_SHARE_DIR",
            "GROK_HOME",
            "DSH_HOME",
            "ZCODE_HOME",
            "COPILOT_HOME",
            "WORKBUDDY_CONFIG_DIR",
            "CODEBUDDY_CONFIG_DIR",
            "WORKBUDDY_INSTALL_DIR",
            "STEP_CODING_AGENT_DIR",
            "STEPCODE_CONFIG_DIR",
            "PI_CODING_AGENT_DIR",
            "PI_CONFIG_DIR",
            "OMP_PROFILE",
            "PI_PROFILE",
        ] {
            command.env(variable, &outside);
        }
        configure_background_command(&mut command);
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!outside.exists());
    }
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn zcode_installation_does_not_require_version_metadata() {
    assert!(agent_installation_detected(
        AgentClient::ZCode,
        None,
        true,
        false,
    ));
    assert!(!agent_installation_detected(
        AgentClient::ZCode,
        None,
        false,
        false,
    ));
    let targets = agent_launch_targets(
        AgentClient::ZCode,
        Some(Path::new("ZCode.exe")),
        None,
        false,
    );
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].id, "app");
}

#[cfg(target_os = "windows")]
#[test]
fn zcode_windows_finds_custom_installations_from_registered_paths() {
    let home = agent_test_home("zcode-custom-installation");
    let directory = home.join("自定义应用 [桌面]/ZCode's directory");
    let executable = directory.join("ZCode.exe");
    fs::create_dir_all(&directory).unwrap();
    fs::write(&executable, []).unwrap();
    let icon = directory.join("uninstallerIcon.ico");
    let uninstaller = directory.join("Uninstall ZCode.exe");
    for (kind, value) in [
        ("executable", path_to_string(&executable)),
        ("executable", format!("\"{}\"", executable.display())),
        ("directory", path_to_string(&directory)),
        ("icon", path_to_string(&icon)),
        ("icon", format!("{},0", executable.display())),
        ("icon", format!("\"{}\",-123", executable.display())),
        (
            "uninstaller",
            format!("\"{}\" /currentuser", uninstaller.display()),
        ),
        (
            "uninstaller",
            format!("{} /allusers", uninstaller.display()),
        ),
    ] {
        assert_eq!(
            parse_windows_zcode_registration(kind, &value),
            Some(executable.clone()),
            "kind={kind}, value={value}",
        );
    }
    fs::remove_dir_all(home).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn zcode_windows_display_name_matches_installer_variants() {
    assert!(windows_display_name_matches_zcode("ZCode"));
    assert!(windows_display_name_matches_zcode("ZCode (64-bit)"));
    assert!(windows_display_name_matches_zcode("ZCode Desktop"));
    assert!(!windows_display_name_matches_zcode("ZCodeHelper"));
    assert!(!windows_display_name_matches_zcode("MyZCode"));
}

#[cfg(target_os = "windows")]
#[test]
fn zcode_windows_skips_stale_and_unrelated_registration_entries() {
    let home = agent_test_home("zcode-stale-registration");
    let unrelated = home.join("Uninstall ZCode.exe");
    fs::write(&unrelated, []).unwrap();
    let executable = home.join("valid/ZCode.exe");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    fs::write(&executable, []).unwrap();
    for (kind, value) in [
        ("directory", path_to_string(&home)),
        ("executable", path_to_string(&unrelated)),
        (
            "executable",
            path_to_string(&home.join("missing/ZCode.exe")),
        ),
        ("executable", "ZCode.exe".to_string()),
        ("executable", "\"unterminated".to_string()),
        ("unknown", path_to_string(&executable)),
    ] {
        assert_eq!(
            parse_windows_zcode_registration(kind, &value),
            None,
            "kind={kind}, value={value}",
        );
    }
    assert_eq!(
        parse_windows_zcode_registration("executable", &path_to_string(&executable)),
        Some(executable),
    );
    fs::remove_dir_all(home).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn zcode_windows_status_refresh_does_not_launch_path_candidates() {
    let home = agent_test_home("zcode-status-no-launch");
    let executable = home.join("ZCode.cmd");
    let marker = home.join("launched.txt");
    fs::write(
        &executable,
        format!("@echo off\r\necho launched > \"{}\"\r\necho 3.15.3\r\n", marker.display()),
    )
    .unwrap();

    if env::var_os("CPA_ZCODE_STATUS_CHILD").is_none() {
        // Isolate PATH in a child so parallel tests and real installations are unaffected.
        let mut command = Command::new(env::current_exe().unwrap());
        command.args([
            "--exact",
            "tests::agent_paths::zcode_windows_status_refresh_does_not_launch_path_candidates",
            "--nocapture",
        ]);
        command.env("CPA_ZCODE_STATUS_CHILD", "1");
        configure_background_command(&mut command);
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr));
    } else {
        env::set_var("PATH", &home);
        assert_eq!(find_named_agent_executable(&home, &["zcode"]), Some(home.join("zcode.cmd")));
        let other = home.join("OtherZCode.cmd");
        fs::copy(&executable, &other).unwrap();
        // Cover both case differences for the same file and a separate installation.
        for selected in [&executable, &other] {
            let status = inspect_agent_config_with_executables(
                AgentClient::ZCode, &home, 8317, "test-key", Some(selected), None,
            );
            assert!(!marker.exists(), "status refresh launched the application");
            assert!(status.installed);
            assert_eq!(status.cli_version, None);
            assert_eq!(status.app_version, None);
            assert_eq!(status.launch_targets.len(), 1);
            assert_eq!(status.launch_targets[0].id, "app");
        }
    }
    fs::remove_dir_all(home).unwrap();
}

#[cfg(target_os = "windows")]
#[test]
fn zcode_windows_version_discovery_does_not_launch_the_application() {
    let home = agent_test_home("zcode-version-no-launch");
    let executable = home.join("zcode.cmd");
    let marker = home.join("launched.txt");
    fs::write(
        &executable,
        format!(
            "@echo off\r\necho launched > \"{}\"\r\necho 1.0.0\r\n",
            marker.display()
        ),
    )
    .unwrap();
    assert_eq!(read_desktop_executable_version(&executable), None);
    assert!(
        !marker.exists(),
        "version discovery launched the application"
    );
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn executable_directories_include_version_managers_and_tool_env_vars() {
    let home = agent_test_home("agent-search-managers");
    let mise_node = home.join(".local/share/mise/installs/node/22.10.0/bin");
    let custom_mise = home.join("custom-mise");
    let custom_mise_node = custom_mise.join("installs/node/23.1.0/bin");
    let custom_asdf = home.join("custom-asdf");
    let custom_nvm = home.join("custom-nvm");
    let custom_nvm_node = custom_nvm.join("versions/node/v22.5.0/bin");
    let home_fnm_node = home.join(".local/share/fnm/node-versions/v20.11.0/installation/bin");
    let custom_fnm = home.join("custom-fnm");
    let custom_fnm_node = custom_fnm.join("node-versions/v22.0.0/installation/bin");
    let xdg_bin = home.join("custom-xdg-bin");
    let go_one = home.join("go-ws-1");
    let go_two = home.join("go-ws-2");
    let pnpm_home = home.join("custom-pnpm");

    for dir in [
        &mise_node,
        &custom_mise_node,
        &custom_nvm_node,
        &home_fnm_node,
        &custom_fnm_node,
    ] {
        fs::create_dir_all(dir).unwrap();
    }

    let gopath = env::join_paths([&go_one, &go_two]).unwrap();
    let directories = agent_executable_directories_from_environment(
        &home,
        |name| match name {
            "MISE_DATA_DIR" => Some(custom_mise.clone().into_os_string()),
            "ASDF_DATA_DIR" => Some(custom_asdf.clone().into_os_string()),
            "NVM_DIR" => Some(custom_nvm.clone().into_os_string()),
            "FNM_DIR" => Some(custom_fnm.clone().into_os_string()),
            "XDG_BIN_DIR" => Some(xdg_bin.clone().into_os_string()),
            "GOPATH" => Some(gopath.clone()),
            "PNPM_HOME" => Some(pnpm_home.clone().into_os_string()),
            _ => None,
        },
        &[],
    );

    assert!(directories.contains(&home.join(".local/share/mise/shims")));
    assert!(directories.contains(&home.join(".config/mise/shims")));
    assert!(directories.contains(&mise_node));
    assert!(directories.contains(&custom_mise.join("shims")));
    assert!(directories.contains(&custom_mise_node));
    assert!(directories.contains(&home.join(".asdf/shims")));
    assert!(directories.contains(&custom_asdf.join("shims")));
    assert!(directories.contains(&home.join("n/bin")));
    assert!(directories.contains(&home.join(".npm-packages/bin")));
    assert!(directories.contains(&home.join(".nvm/current/bin")));
    assert!(directories.contains(&custom_nvm.join("current/bin")));
    assert!(directories.contains(&custom_nvm_node));
    assert!(directories.contains(&home_fnm_node));
    #[cfg(not(target_os = "windows"))]
    {
        assert!(directories.contains(&custom_fnm_node));
        assert!(directories.contains(&pnpm_home.join("bin")));
    }
    assert!(directories.contains(&pnpm_home));
    assert!(directories.contains(&xdg_bin));
    assert!(directories.contains(&home.join("go/bin")));
    assert!(directories.contains(&go_one.join("bin")));
    assert!(directories.contains(&go_two.join("bin")));
    assert!(directories.iter().all(|path| path.is_absolute()));
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn windows_cli_manager_search_directories_and_alias_filter_cover_common_installers() {
    let home = agent_test_home("windows-cli-managers");
    let app_data = home.join("AppData/Roaming");
    let local_data = home.join("AppData/Local");
    let program_data = home.join("ProgramData");
    let nvm_home = home.join("custom-nvm");
    let nvm_v22 = nvm_home.join("v22.11.0");
    let roaming_python_scripts = app_data.join("Python/Python313/Scripts");
    let scoop = home.join("custom-scoop");
    let scoop_global = home.join("global-scoop");
    let fnm_dir = home.join("custom-fnm");

    fs::create_dir_all(&nvm_v22).unwrap();
    fs::create_dir_all(&roaming_python_scripts).unwrap();

    let directories = windows_cli_manager_search_directories(&home, &|name| match name {
        "APPDATA" => Some(app_data.clone().into_os_string()),
        "LOCALAPPDATA" => Some(local_data.clone().into_os_string()),
        "ProgramData" => Some(program_data.clone().into_os_string()),
        "NVM_HOME" => Some(nvm_home.clone().into_os_string()),
        "SCOOP" => Some(scoop.clone().into_os_string()),
        "SCOOP_GLOBAL" => Some(scoop_global.clone().into_os_string()),
        "FNM_DIR" => Some(fnm_dir.clone().into_os_string()),
        _ => None,
    });

    assert!(directories.contains(&local_data.join("Yarn/bin")));
    assert!(directories.contains(&fnm_dir.join("aliases/default")));
    assert!(directories.contains(&home.join(".fnm/aliases/default")));
    assert!(directories.contains(&app_data.join("fnm/aliases/default")));
    assert!(directories.contains(&nvm_home));
    assert!(directories.contains(&nvm_v22));
    assert!(directories.contains(&scoop.join("shims")));
    assert!(directories.contains(&scoop_global.join("shims")));
    assert!(directories.contains(&home.join("scoop/shims")));
    assert!(directories.contains(&program_data.join("scoop/shims")));
    assert!(directories.contains(&roaming_python_scripts));
    assert!(!directories.iter().any(|dir| is_windows_app_execution_alias_dir(dir)));

    assert!(is_windows_app_execution_alias_dir(Path::new(
        r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps"
    )));
    assert!(is_windows_app_execution_alias_dir(Path::new(
        "C:/Users/alice/AppData/Local/Microsoft/WindowsApps/"
    )));
    assert!(!is_windows_app_execution_alias_dir(Path::new(
        r"C:\Users\alice\AppData\Local\Programs\claude"
    )));

    fs::remove_dir_all(home).unwrap();
}

#[test]
fn windows_env_var_expansion_resolves_process_and_nested_registry_vars_without_cycles() {
    let mut expanding = Vec::new();
    let expanded = expand_windows_env_vars_with_lookup(
        r"%PROC_DIR%;%PNPM_HOME%;%UNKNOWN_VAR%;%CYCLE_A%",
        &|name| (name == "PROC_DIR").then(|| r"C:\ProcessBin".to_string()),
        &|name| match name {
            "PNPM_HOME" => Some(r"%USER_ROOT%\pnpm".to_string()),
            "USER_ROOT" => Some(r"D:\Users\alice".to_string()),
            "CYCLE_A" => Some("%CYCLE_B%".to_string()),
            "CYCLE_B" => Some("%CYCLE_A%".to_string()),
            _ => None,
        },
        &mut expanding,
    );
    assert_eq!(
        expanded,
        r"C:\ProcessBin;D:\Users\alice\pnpm;%UNKNOWN_VAR%;%CYCLE_A%"
    );
}

#[cfg(not(target_os = "windows"))]
#[test]
fn unix_login_shell_helpers_validate_shells_and_parse_marked_path() {
    assert!(is_valid_login_shell("/bin/zsh"));
    assert!(is_valid_login_shell("/usr/bin/bash"));
    assert!(is_valid_login_shell("/opt/homebrew/bin/fish"));
    assert!(!is_valid_login_shell("/tmp/evil-shell"));

    assert_eq!(login_shell_flag("/bin/sh"), "-c");
    assert_eq!(login_shell_flag("/bin/dash"), "-c");
    assert_eq!(login_shell_flag("/opt/homebrew/bin/fish"), "-lc");
    assert_eq!(login_shell_flag("/bin/zsh"), "-lic");

    let output = format!(
        "Welcome to zsh!\n{LOGIN_SHELL_PATH_MARKER}OTHER=1\0PATH=/opt/homebrew/bin:relative/path:/usr/local/bin\0"
    );
    assert_eq!(
        parse_login_shell_path_output(&output),
        vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]
    );
}

#[test]
fn per_agent_managed_paths_and_windows_shim_filters_resolve_expected_installations() {
    let home = agent_test_home("per-agent-parity");

    let opencode_custom = home.join("custom-opencode");
    let xdg_bin = home.join("xdg-bin");
    assert_eq!(
        opencode_managed_directories_from_environment(
            &home,
            Some(&opencode_custom),
            Some(&xdg_bin),
        ),
        vec![
            opencode_custom.clone(),
            xdg_bin.clone(),
            home.join(".opencode/bin"),
        ]
    );

    // OpenCode Windows Desktop sidecar resolution & GUI guard.
    let desktop_root = home.join("opencode-desktop-sidecar");
    fs::create_dir_all(&desktop_root).unwrap();
    let gui_exe = desktop_root.join("opencode.exe");
    let sidecar_exe = desktop_root.join("opencode-cli.exe");
    fs::write(&gui_exe, []).unwrap();
    fs::write(&sidecar_exe, []).unwrap();
    assert_eq!(resolve_windows_opencode_executable(&gui_exe), Some(sidecar_exe));

    let bundled_root = home.join("opencode-desktop-bundled");
    fs::create_dir_all(bundled_root.join("resources")).unwrap();
    let bundled_gui = bundled_root.join("opencode.exe");
    let bundled_sidecar = bundled_root.join("resources/opencode-cli.exe");
    fs::write(&bundled_gui, []).unwrap();
    fs::write(&bundled_sidecar, []).unwrap();
    assert_eq!(
        resolve_windows_opencode_executable(&bundled_gui),
        Some(bundled_sidecar)
    );

    let gui_only_root = home.join("opencode-desktop-gui-only");
    fs::create_dir_all(gui_only_root.join("resources")).unwrap();
    let gui_only_exe = gui_only_root.join("opencode.exe");
    fs::write(&gui_only_exe, []).unwrap();
    fs::write(gui_only_root.join("resources/app.asar"), []).unwrap();
    assert_eq!(resolve_windows_opencode_executable(&gui_only_exe), None);

    let standalone_root = home.join("opencode-standalone");
    fs::create_dir_all(&standalone_root).unwrap();
    let standalone_exe = standalone_root.join("opencode.exe");
    fs::write(&standalone_exe, []).unwrap();
    assert_eq!(
        resolve_windows_opencode_executable(&standalone_exe),
        Some(standalone_exe)
    );

    // Kimi & Grok custom env dirs precede default home dirs.
    let kimi_install = home.join("custom-kimi");
    assert_eq!(
        kimi_managed_directories_from_environment(&home, Some(&kimi_install)),
        vec![kimi_install.join("bin"), home.join(".kimi-code/bin")]
    );
    let grok_bin = home.join("custom-grok-bin");
    assert_eq!(
        grok_managed_directories_from_environment(&home, Some(&grok_bin)),
        vec![grok_bin, home.join(".grok/bin")]
    );

    // Foreign pip pi.exe and VS Code copilot-shim filters.
    assert!(is_foreign_pip_pi_launcher(Path::new(
        r"C:\Users\alice\AppData\Local\Programs\Python\Python311\Scripts\pi.exe"
    )));
    assert!(!is_foreign_pip_pi_launcher(Path::new(
        r"C:\Users\alice\AppData\Roaming\npm\pi.cmd"
    )));
    assert!(!is_foreign_pip_pi_launcher(Path::new(
        r"C:\Users\alice\.pi\agent\bin\pi.exe"
    )));
    assert!(is_vscode_copilot_shim(Path::new(
        r"C:\Users\alice\AppData\Local\Programs\Microsoft VS Code\bin\copilot-shim\copilot.exe"
    )));
    assert!(!is_vscode_copilot_shim(Path::new(
        r"C:\Users\alice\AppData\Roaming\npm\copilot.cmd"
    )));

    // Antigravity CLI desktop bundled `.gemini/bin/agy`.
    let gemini_bin = home.join(".gemini/bin");
    fs::create_dir_all(&gemini_bin).unwrap();
    #[cfg(target_os = "windows")]
    let agy_bin = gemini_bin.join("agy.exe");
    #[cfg(not(target_os = "windows"))]
    let agy_bin = gemini_bin.join("agy");
    fs::write(&agy_bin, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&agy_bin, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        find_antigravity_cli_in_native_dirs(&home, &home.join("AppData/Local")),
        Some(agy_bin)
    );

    // Pi managed bin `~/.pi/agent/bin/pi`.
    let pi_bin_dir = home.join(".pi/agent/bin");
    fs::create_dir_all(&pi_bin_dir).unwrap();
    #[cfg(target_os = "windows")]
    let pi_bin = pi_bin_dir.join("pi.cmd");
    #[cfg(not(target_os = "windows"))]
    let pi_bin = pi_bin_dir.join("pi");
    fs::write(&pi_bin, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&pi_bin, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(find_pi_executable(&home), Some(pi_bin));

    fs::remove_dir_all(home).unwrap();
}

#[test]
fn omp_agent_directory_supports_profiles_and_config_dir() {
    let home = agent_test_home("omp-profiles");
    assert_eq!(
        omp_agent_directory_from_environment(&home, None, None, None, None),
        home.join(".omp/agent")
    );
    assert_eq!(
        omp_agent_directory_from_environment(&home, Some(".custom-omp"), Some("work"), None, None),
        home.join(".custom-omp/profiles/work/agent")
    );
    // Invalid or Windows-reserved profile names are ignored.
    assert_eq!(
        omp_agent_directory_from_environment(&home, None, Some("CON"), None, None),
        home.join(".omp/agent")
    );
    assert_eq!(
        omp_agent_directory_from_environment(&home, None, Some("../escape"), None, None),
        home.join(".omp/agent")
    );
    // Explicit default mode ignores an inherited derived profile directory.
    let derived_work = home.join(".omp/profiles/work/agent");
    assert_eq!(
        omp_agent_directory_from_environment(
            &home,
            None,
            Some("default"),
            Some("work"),
            Some(&derived_work),
        ),
        home.join(".omp/agent")
    );
    let explicit_agent = home.join("explicit-omp-agent");
    assert_eq!(
        omp_agent_directory_from_environment(
            &home,
            None,
            None,
            None,
            Some(&explicit_agent),
        ),
        explicit_agent
    );
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn claude_desktop_detection_covers_squirrel_msix_data_dir_and_flatpak() {
    let home = agent_test_home("claude-desktop-parity");

    // Linux Flatpak sandbox ignores rewritten XDG_CONFIG_HOME.
    let sandbox_xdg = home.join("var/app/io.example/config");
    assert_eq!(
        linux_claude_desktop_config_dir_from_home(&home, Some(&sandbox_xdg), false),
        sandbox_xdg
    );
    assert_eq!(
        linux_claude_desktop_config_dir_from_home(&home, Some(&sandbox_xdg), true),
        home.join(".config")
    );

    // Windows AppX, display name, and data-dir filters.
    assert!(claude_desktop_appx_name_matches("AnthropicPBC.Claude_1.2.3"));
    assert!(claude_desktop_appx_name_matches("ClaudeCanary_abc"));
    assert!(!claude_desktop_appx_name_matches("ClaudeCode_1.0"));
    assert!(windows_display_name_matches_claude_desktop("Claude"));
    assert!(windows_display_name_matches_claude_desktop("Anthropic Claude (x64)"));
    assert!(!windows_display_name_matches_claude_desktop("Claude Code"));
    assert!(is_windows_claude_desktop_data_dir_name("Claude-Canary", false));
    assert!(is_windows_claude_desktop_data_dir_name("Claude-3p-Canary", true));
    assert!(!is_windows_claude_desktop_data_dir_name("claude-code", false));
    assert!(!is_windows_claude_desktop_data_dir_name("claude-cli", false));

    // Windows Squirrel version sorting and extraction.
    let local = home.join("AppData/Local");
    let squirrel = local.join("AnthropicClaude");
    let older = squirrel.join("app-1.2.0");
    let newer = squirrel.join("app-1.10.0");
    fs::create_dir_all(&older).unwrap();
    fs::create_dir_all(&newer).unwrap();
    fs::write(older.join("Claude.exe"), []).unwrap();
    fs::write(newer.join("Claude.exe"), []).unwrap();
    let detected = find_windows_claude_desktop_executable_in_roots(&local, &[]).unwrap();
    assert_eq!(detected, newer.join("Claude.exe"));
    assert_eq!(
        extract_windows_squirrel_claude_version(&detected).as_deref(),
        Some("1.10.0")
    );

    // MSIX package data and platform data-dir inference (macOS ignores leftover data dir).
    let msix_local = home.join("msix-local");
    fs::create_dir_all(msix_local.join("Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude"))
        .unwrap();
    assert!(has_windows_claude_desktop_msix_package_data(&msix_local));
    let paths = claude_desktop_config_paths_from_local_app_data(&msix_local);
    assert!(!detect_claude_desktop_data_directory_for_platform(
        true,
        &paths,
        None,
        Some(&msix_local),
    ));
    assert!(detect_claude_desktop_data_directory_for_platform(
        false,
        &paths,
        None,
        Some(&msix_local),
    ));

    fs::remove_dir_all(home).unwrap();
}

#[cfg(not(target_os = "windows"))]
#[test]
fn unix_login_shell_env_parser_extracts_path_and_allowlisted_vars() {
    let output = format!(
        "motd banner\n{LOGIN_SHELL_PATH_MARKER}\
         UNRELATED=ignored\0\
         PATH=/opt/tool/bin:relative/dir:/opt/tool/bin:/usr/bin\0\
         VP_HOME=/home/alice/.vp\0\
         XDG_DATA_HOME=/home/alice/.local/share\0\
         NVM_DIR=/home/alice/.nvm\0\
         OPENCODE_INSTALL_DIR=/home/alice/opencode\0"
    );
    let parsed = parse_login_shell_env_output(&output);
    assert_eq!(
        parsed.path_directories,
        vec![PathBuf::from("/opt/tool/bin"), PathBuf::from("/usr/bin")]
    );
    assert_eq!(parsed.vars.get("VP_HOME").map(String::as_str), Some("/home/alice/.vp"));
    assert_eq!(
        parsed.vars.get("XDG_DATA_HOME").map(String::as_str),
        Some("/home/alice/.local/share")
    );
    assert_eq!(parsed.vars.get("NVM_DIR").map(String::as_str), Some("/home/alice/.nvm"));
    assert_eq!(
        parsed.vars.get("OPENCODE_INSTALL_DIR").map(String::as_str),
        Some("/home/alice/opencode")
    );
    assert!(!parsed.vars.contains_key("UNRELATED"));
}

#[cfg(unix)]
#[test]
fn unix_isolated_probe_completes_interactive_shell_and_cleans_up_timeout_group() {
    let shell = ["/bin/bash", "/usr/bin/bash", "/bin/sh"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .unwrap();
    let flag = login_shell_flag(shell);
    let mut interactive = Command::new(shell);
    interactive.arg(flag).arg("printf 'ISOLATED_OK'");
    let output = command_output_with_timeout_and_process_group(
        &mut interactive,
        Duration::from_secs(5),
        true,
    )
    .unwrap()
    .expect("interactive shell with setsid isolation must not stop on TTY signals");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("ISOLATED_OK"));

    let mut slow = Command::new("/bin/sh");
    slow.args(["-c", "(sleep 30) & sleep 30"]);
    let started = Instant::now();
    let timed_out = command_output_with_timeout_and_process_group(
        &mut slow,
        Duration::from_millis(200),
        true,
    )
    .unwrap();
    assert!(timed_out.is_none());
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "timed out isolated probe must return promptly without blocking on child pipes"
    );
}

#[test]
fn linux_appimage_environment_sanitization_strips_mount_root() {
    let home = agent_test_home("appimage-sanitize");
    let mount_root = home.join(".mount_ECPA_1234");
    assert_eq!(
        appimage_mount_root_from(
            Some(std::ffi::OsString::from("/opt/ECPA.AppImage")),
            Some(mount_root.clone().into_os_string()),
        ),
        Some(mount_root.clone())
    );
    assert_eq!(
        appimage_mount_root_from(
            Some(std::ffi::OsString::from("/opt/ECPA.AppImage")),
            Some(std::ffi::OsString::from("relative/mount")),
        ),
        None
    );

    let host_bin = home.join("host-bin");
    let host_python = home.join("host-python");
    let host_share = home.join("host-share");
    let mut command = Command::new("true");
    let env_map: HashMap<&str, std::ffi::OsString> = HashMap::from([
        (
            "LD_LIBRARY_PATH",
            env::join_paths([mount_root.join("usr/lib")]).unwrap(),
        ),
        (
            "PATH",
            env::join_paths([mount_root.join("usr/bin"), host_bin.clone()]).unwrap(),
        ),
        (
            "XDG_DATA_DIRS",
            env::join_paths([mount_root.join("usr/share"), host_share.clone()]).unwrap(),
        ),
        ("PYTHONHOME", mount_root.join("usr").into_os_string()),
        ("PYTHONPATH", env::join_paths([&host_python]).unwrap()),
        ("GDK_BACKEND", std::ffi::OsString::from("x11")),
        ("GTK_THEME", std::ffi::OsString::from("Adwaita")),
    ]);
    sanitize_appimage_environment_on_command(&mut command, &mount_root, &|name| {
        env_map.get(name).cloned()
    });
    let envs: HashMap<_, _> = command.get_envs().collect();
    assert_eq!(envs.get(std::ffi::OsStr::new("LD_LIBRARY_PATH")), Some(&None));
    assert_eq!(
        envs.get(std::ffi::OsStr::new("PATH")),
        Some(&Some(host_bin.as_os_str()))
    );
    assert_eq!(
        envs.get(std::ffi::OsStr::new("XDG_DATA_DIRS")),
        Some(&Some(host_share.as_os_str()))
    );
    assert_eq!(envs.get(std::ffi::OsStr::new("PYTHONHOME")), Some(&None));
    assert_eq!(
        envs.get(std::ffi::OsStr::new("PYTHONPATH")),
        Some(&Some(host_python.as_os_str()))
    );
    assert_eq!(envs.get(std::ffi::OsStr::new("GDK_BACKEND")), Some(&None));
    assert_eq!(envs.get(std::ffi::OsStr::new("GTK_THEME")), Some(&None));

    // Executable search directories must also drop AppImage mount-root entries.
    let directories = agent_executable_directories_from_environment(
        &home,
        |name| match name {
            "APPIMAGE" => Some(std::ffi::OsString::from("/opt/ECPA.AppImage")),
            "APPDIR" => Some(mount_root.clone().into_os_string()),
            "PATH" => Some(env::join_paths([mount_root.join("usr/bin"), host_bin.clone()]).unwrap()),
            _ => None,
        },
        &[mount_root.join("usr/sbin")],
    );
    assert!(directories.contains(&host_bin));
    assert!(!directories.iter().any(|dir| dir.starts_with(&mount_root)));

    fs::remove_dir_all(home).unwrap();
}

#[cfg(unix)]
#[test]
fn unix_path_precedence_defers_bare_system_dirs_and_sorts_versions_naturally() {
    let home = agent_test_home("unix-path-precedence");
    let nvm_root = home.join(".nvm");
    let v8 = nvm_root.join("versions/node/v8.17.0/bin");
    let v18 = nvm_root.join("versions/node/v18.20.0/bin");
    let v22 = nvm_root.join("versions/node/v22.14.0/bin");
    let v24 = nvm_root.join("versions/node/v24.0.0/bin");
    for dir in [&v8, &v18, &v22, &v24] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::create_dir_all(nvm_root.join("alias/lts")).unwrap();
    fs::write(nvm_root.join("alias/default"), "lts/*\n").unwrap();
    fs::write(nvm_root.join("alias/lts/*"), "lts/jod\n").unwrap();
    fs::write(nvm_root.join("alias/lts/jod"), "v22.14.0\n").unwrap();

    assert_eq!(resolve_nvm_default_bin(&nvm_root), Some(v22.clone()));

    // Bare GUI system PATH must not shadow login-shell or user manager directories.
    let login_tool = home.join("login-shell-bin");
    let directories = agent_executable_directories_from_environment(
        &home,
        |name| match name {
            "PATH" => Some(std::ffi::OsString::from("/usr/local/bin:/usr/bin:/bin")),
            _ => None,
        },
        &[login_tool.clone(), PathBuf::from("/usr/bin")],
    );
    let pos = |target: &Path| {
        directories
            .iter()
            .position(|dir| dir == target)
            .unwrap_or_else(|| panic!("missing {}", target.display()))
    };
    assert!(pos(&login_tool) < pos(Path::new("/usr/bin")));
    assert!(pos(&v22) < pos(&v24), "NVM default alias must precede other installed versions");
    assert!(pos(&v24) < pos(&v18));
    assert!(pos(&v18) < pos(&v8), "natural version sort must rank v18 above v8");

    // When login-shell probe returns empty, user/manager dirs still precede bare /usr/bin.
    let fallback_dirs = agent_executable_directories_from_environment(
        &home,
        |name| match name {
            "PATH" => Some(std::ffi::OsString::from("/usr/local/bin:/usr/bin:/bin")),
            "XDG_DATA_HOME" => Some(home.join("xdg-data").into_os_string()),
            _ => None,
        },
        &[],
    );
    let fpos = |target: &Path| {
        fallback_dirs
            .iter()
            .position(|dir| dir == target)
            .unwrap_or_else(|| panic!("missing {}", target.display()))
    };
    assert!(fpos(&home.join(".local/bin")) < fpos(Path::new("/usr/bin")));
    assert!(fpos(&v22) < fpos(Path::new("/usr/bin")));
    assert!(fallback_dirs.contains(&home.join("xdg-data/mise/shims")));
    assert!(fallback_dirs.contains(&home.join(".deno/bin")));
    assert!(fallback_dirs.contains(&home.join(".yarn/bin")));
    #[cfg(target_os = "linux")]
    {
        assert!(fallback_dirs.contains(&PathBuf::from("/home/linuxbrew/.linuxbrew/bin")));
        assert!(fallback_dirs.contains(&home.join(".nix-profile/bin")));
        assert!(fallback_dirs.contains(&home.join(".local/share/flatpak/exports/bin")));
        assert!(fallback_dirs.contains(&PathBuf::from("/snap/bin")));
    }

    fs::remove_dir_all(home).unwrap();
}

#[test]
fn linux_opencode_cli_guard_and_desktop_entry_resolution() {
    let home = agent_test_home("linux-opencode-desktop-exec");

    // 1. OpenCode Electron GUI guard prefers sidecar and skips GUI-only bundles.
    let sidecar_root = home.join("opencode-sidecar");
    fs::create_dir_all(&sidecar_root).unwrap();
    let gui_bin = sidecar_root.join("opencode");
    let sidecar_bin = sidecar_root.join("opencode-cli");
    fs::write(&gui_bin, "#!/bin/sh\n").unwrap();
    fs::write(&sidecar_bin, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&gui_bin, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&sidecar_bin, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        resolve_linux_opencode_executable(&gui_bin),
        Some(fs::canonicalize(&sidecar_bin).unwrap_or(sidecar_bin))
    );

    let gui_only_root = home.join("opencode-gui-only");
    fs::create_dir_all(gui_only_root.join("resources")).unwrap();
    let gui_only_bin = gui_only_root.join("opencode");
    fs::write(&gui_only_bin, "#!/bin/sh\n").unwrap();
    fs::write(gui_only_root.join("resources/app.asar"), []).unwrap();
    assert_eq!(resolve_linux_opencode_executable(&gui_only_bin), None);

    let standalone_root = home.join("opencode-standalone");
    fs::create_dir_all(&standalone_root).unwrap();
    let standalone_bin = standalone_root.join("opencode");
    fs::write(&standalone_bin, "#!/bin/sh\n").unwrap();
    assert_eq!(
        resolve_linux_opencode_executable(&standalone_bin),
        Some(standalone_bin)
    );

    // 2. Flatpak and Snap .desktop Exec parsing & resolution.
    let flatpak_export = home.join(".local/share/flatpak/exports/bin/ai.opencode.Desktop");
    fs::create_dir_all(flatpak_export.parent().unwrap()).unwrap();
    fs::write(&flatpak_export, "#!/bin/sh\n").unwrap();
    let flatpak_target = parse_linux_desktop_exec(
        "[Desktop Entry]\nName=OpenCode\nExec=env GTK_THEME=Adwaita /usr/bin/flatpak run ai.opencode.Desktop %U\n",
    )
    .unwrap();
    assert_eq!(
        resolve_linux_desktop_exec_target(&home, &[], flatpak_target),
        Some(flatpak_export)
    );

    let snap_bin_dir = home.join("snap-bin");
    fs::create_dir_all(&snap_bin_dir).unwrap();
    let snap_workbuddy = snap_bin_dir.join("workbuddy");
    fs::write(&snap_workbuddy, "#!/bin/sh\n").unwrap();
    let snap_target =
        parse_linux_desktop_exec("[Desktop Entry]\nName=WorkBuddy\nExec=snap run workbuddy %U\n")
            .unwrap();
    assert_eq!(
        resolve_linux_desktop_exec_target(&home, &[snap_bin_dir], snap_target),
        Some(snap_workbuddy)
    );

    // 3. Broadened OpenCode AppImage names and version extraction.
    assert!(is_opencode_desktop_appimage(Path::new("OpenCode-1.2.3.AppImage")));
    assert!(is_opencode_desktop_appimage(Path::new(
        "opencode-desktop-2.0.1-x86_64.AppImage"
    )));
    assert_eq!(
        linux_opencode_desktop_version_from_path(Path::new("/home/u/Applications/OpenCode-1.2.3.AppImage")),
        Some("1.2.3".to_string())
    );

    fs::remove_dir_all(home).unwrap();
}

#[test]
fn linux_desktop_discovery_and_metadata_version_never_execute_gui_binary() {
    let home = agent_test_home("linux-desktop-metadata");

    // Build a valid minimal Electron ASAR containing package.json with version "1.9.4".
    let app_dir = home.join("opt/Claude");
    let resources = app_dir.join("resources");
    fs::create_dir_all(&resources).unwrap();
    let marker = home.join("gui-was-executed");
    let gui_binary = app_dir.join("claude-desktop");
    fs::write(
        &gui_binary,
        format!("#!/bin/sh\ntouch \"{}\"\necho 9.9.9\n", marker.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&gui_binary, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let pkg = br#"{"name":"claude-desktop","version":"1.9.4"}"#;
    let header_json = format!(
        r#"{{"files":{{"package.json":{{"size":{},"offset":"0"}}}}}}"#,
        pkg.len()
    );
    let header_bytes = header_json.as_bytes();
    let padded_len = (header_bytes.len() + 3) & !3;
    let string_size = header_bytes.len() as u32;
    let pickle_size = (4 + padded_len) as u32;
    let header_size = pickle_size + 4;
    let mut asar = Vec::new();
    asar.extend_from_slice(&4u32.to_le_bytes());
    asar.extend_from_slice(&header_size.to_le_bytes());
    asar.extend_from_slice(&pickle_size.to_le_bytes());
    asar.extend_from_slice(&string_size.to_le_bytes());
    asar.extend_from_slice(header_bytes);
    asar.resize(16 + padded_len, 0);
    asar.extend_from_slice(pkg);
    fs::write(resources.join("app.asar"), asar).unwrap();

    assert_eq!(
        read_linux_desktop_metadata_version(&gui_binary, &["claude"], &[]),
        Some("1.9.4".to_string())
    );
    assert!(
        !marker.exists(),
        "Linux desktop version detection must read metadata only and never execute GUI binaries"
    );

    // Even when metadata is unreadable, an Electron GUI binary must never be executed.
    let no_meta_dir = home.join("opt/ClaudeUnreadable");
    fs::create_dir_all(no_meta_dir.join("resources")).unwrap();
    let no_meta_marker = home.join("unreadable-gui-was-executed");
    let no_meta_gui = no_meta_dir.join("claude-desktop");
    fs::write(
        &no_meta_gui,
        format!(
            "#!/bin/sh\ntouch \"{}\"\necho 9.9.9\n",
            no_meta_marker.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&no_meta_gui, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(no_meta_dir.join("resources/app.asar"), b"not-valid-asar").unwrap();
    assert!(is_linux_electron_gui_binary(&no_meta_gui));
    #[cfg(target_os = "linux")]
    {
        assert_eq!(
            read_claude_desktop_version_with_executable(&home, Some(&no_meta_gui)),
            None
        );
        assert!(!no_meta_marker.exists());
    }

    // Claude Desktop matchers must reject Claude Code CLI entries.
    assert!(is_claude_desktop_linux_entry(
        Path::new("claude-desktop.desktop"),
        "[Desktop Entry]\nName=Claude\n"
    ));
    assert!(!is_claude_desktop_linux_entry(
        Path::new("claude-code.desktop"),
        "[Desktop Entry]\nName=Claude Code\n"
    ));
    assert!(is_claude_desktop_appimage(Path::new(
        "Claude-Desktop-0.12.3.AppImage"
    )));
    assert!(!is_claude_desktop_appimage(Path::new(
        "claude-code-1.0.0.AppImage"
    )));

    // DeepSeek Harness Desktop AppImage & .desktop discovery.
    let appimages = home.join("Applications");
    fs::create_dir_all(&appimages).unwrap();
    let dsh_appimage = appimages.join("DeepSeek-Harness-1.4.0-x86_64.AppImage");
    fs::write(&dsh_appimage, b"appimage").unwrap();
    let found_dsh = find_linux_deepseek_harness_desktop_in_roots(
        &home,
        &[],
        &[],
        &[],
        &[appimages.clone()],
    );
    assert_eq!(found_dsh, Some(dsh_appimage.clone()));
    assert_eq!(
        read_linux_desktop_metadata_version(&dsh_appimage, &["deepseek-harness"], &[]),
        Some("1.4.0".to_string())
    );

    // StepCode & WorkBuddy & ZCode AppImage discovery.
    for (filename, matcher) in [
        ("StepCode-0.8.2.AppImage", is_stepcode_appimage as fn(&Path) -> bool),
        ("WorkBuddy-5.5.0.AppImage", is_workbuddy_appimage as fn(&Path) -> bool),
        ("ZCode-2.1.0.AppImage", is_zcode_appimage as fn(&Path) -> bool),
    ] {
        let candidate = appimages.join(filename);
        fs::write(&candidate, b"appimage").unwrap();
        assert!(matcher(&candidate), "matcher must accept {filename}");
    }

    fs::remove_dir_all(home).unwrap();
}

#[test]
fn per_agent_config_paths_cover_env_tilde_yaml_profiles_and_legacy_fallbacks() {
    let home = agent_test_home("per-agent-path-enhancements");

    // 1. Tilde expansion & whitespace trimming.
    assert_eq!(expand_home_relative_path(&home, Path::new("~")), home);
    assert_eq!(
        expand_home_relative_path(&home, Path::new("  ~/custom-dir  ")),
        home.join("custom-dir")
    );

    // 2. Claude Code CLAUDE_CONFIG_DIR & local migration install dir.
    assert_eq!(
        claude_code_config_directory_from_environment(&home, Some(Path::new("~/claude-work"))),
        home.join("claude-work")
    );
    assert_eq!(
        claude_code_config_directory_from_environment(&home, Some(Path::new("   "))),
        home.join(".claude")
    );
    assert!(claude_code_local_directories(&home).contains(&home.join(".claude/local")));

    // 3. OpenCode OPENCODE_CONFIG & OPENCODE_CONFIG_DIR with jsonc and tilde.
    let oc_dir = home.join("custom-opencode-dir");
    fs::create_dir_all(&oc_dir).unwrap();
    fs::write(oc_dir.join("opencode.jsonc"), "{}").unwrap();
    assert_eq!(
        opencode_config_path_from_environment_with_dir(
            &home,
            None,
            Some(Path::new("~/custom-opencode-dir")),
            None,
        ),
        oc_dir.join("opencode.jsonc")
    );
    assert_eq!(
        opencode_config_path_from_environment_with_dir(
            &home,
            Some(Path::new("~/explicit-opencode.json")),
            Some(&oc_dir),
            None,
        ),
        home.join("explicit-opencode.json")
    );

    // 4. OMP selects existing .yaml files when .yml is absent.
    let omp_dir = home.join(".omp/agent");
    fs::create_dir_all(&omp_dir).unwrap();
    fs::write(omp_dir.join("models.yaml"), "providers: {}\n").unwrap();
    fs::write(omp_dir.join("config.yaml"), "model: test\n").unwrap();
    assert_eq!(
        agent_config_paths(AgentClient::Omp, &home),
        vec![omp_dir.join("models.yaml"), omp_dir.join("config.yaml")]
    );

    // 5. DeepSeek Harness selects profiles/web when multiple profiles exist without desktop.
    let dsh_web = home.join(".dsh/profiles/web/cordis.patch.yml");
    let dsh_headless = home.join(".dsh/profiles/headless/cordis.patch.yml");
    fs::create_dir_all(dsh_web.parent().unwrap()).unwrap();
    fs::create_dir_all(dsh_headless.parent().unwrap()).unwrap();
    fs::write(&dsh_web, "[]\n").unwrap();
    fs::write(&dsh_headless, "[]\n").unwrap();
    assert_eq!(deepseek_harness_config_paths(&home)[0], dsh_web);

    // 6. Kimi Code falls back to legacy ~/.kimi when ~/.kimi/config.toml exists.
    let legacy_kimi = home.join(".kimi");
    fs::create_dir_all(&legacy_kimi).unwrap();
    fs::write(legacy_kimi.join("config.toml"), "").unwrap();
    assert_eq!(kimi_code_home(&home), legacy_kimi);

    // 7. WorkBuddy trims/expands env overrides and falls back to legacy ~/.workbuddy/models.json.
    assert_eq!(
        workbuddy_home_from_environment(&home, Some(Path::new("  ~/wb-custom  ")), None, None),
        home.join("wb-custom")
    );
    let legacy_wb = home.join(".workbuddy");
    fs::create_dir_all(&legacy_wb).unwrap();
    fs::write(legacy_wb.join("models.json"), "{}").unwrap();
    assert_eq!(
        workbuddy_home_from_environment(&home, None, None, None),
        legacy_wb
    );

    // 8. Hermes managed venv/pipx dirs & Windows PATHEXT ordering.
    let hermes_dirs = hermes_managed_directories(&home);
    assert!(hermes_dirs.iter().any(|dir| {
        dir.to_string_lossy()
            .replace('\\', "/")
            .contains("/hermes-agent/venv/")
    }));
    assert!(hermes_dirs.iter().any(|dir| {
        dir.to_string_lossy()
            .replace('\\', "/")
            .contains("/.local/pipx/venvs/hermes-agent/")
    }));
    assert!(windows_pathext_prefers_cmd_over_exe(Some(".CMD;.EXE;.BAT")));
    assert!(!windows_pathext_prefers_cmd_over_exe(Some(".COM;.EXE;.BAT;.CMD")));
    assert!(!windows_pathext_prefers_cmd_over_exe(None));

    fs::remove_dir_all(home).unwrap();
}

#[cfg(unix)]
#[test]
fn cli_candidate_probe_skips_broken_shims_and_filters_foreign_unix_pip_pi() {
    use std::os::unix::fs::PermissionsExt;

    let home = agent_test_home("cli-fallback-and-unix-pi");
    let broken = home.join("shims/tool");
    let healthy = home.join("real/tool");
    fs::create_dir_all(broken.parent().unwrap()).unwrap();
    fs::create_dir_all(healthy.parent().unwrap()).unwrap();
    fs::write(&broken, "#!/bin/sh\necho 'mise ERROR broken shim' >&2\nexit 1\n").unwrap();
    fs::write(&healthy, "#!/bin/sh\necho '2.5.0'\n").unwrap();
    fs::set_permissions(&broken, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&healthy, fs::Permissions::from_mode(0o755)).unwrap();

    // Skips broken shim and picks the first working installation.
    assert_eq!(
        resolve_cli_executable_and_version(vec![broken.clone(), healthy.clone()], &home),
        (Some(healthy), Some("2.5.0".to_string()))
    );
    // When only a broken candidate exists, keep it without discarding detection.
    assert_eq!(
        resolve_cli_executable_and_version(vec![broken.clone()], &home),
        (Some(broken), None)
    );

    // Foreign Python PyPI `pi` launcher is skipped on Unix; real Node/CLI launcher is kept.
    let pip_pi = home.join("pip-bin/pi");
    let real_pi = home.join("npm-bin/pi");
    fs::create_dir_all(pip_pi.parent().unwrap()).unwrap();
    fs::create_dir_all(real_pi.parent().unwrap()).unwrap();
    fs::write(
        &pip_pi,
        "#!/usr/bin/env python3\nfrom pi.cli import main\nmain()\n",
    )
    .unwrap();
    fs::write(&real_pi, "#!/usr/bin/env node\nconsole.log('1.0.0')\n").unwrap();
    fs::set_permissions(&pip_pi, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&real_pi, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(is_foreign_unix_pip_pi_launcher(&pip_pi));
    assert!(!is_foreign_unix_pip_pi_launcher(&real_pi));

    fs::remove_dir_all(home).unwrap();
}

#[cfg(any(target_os = "linux", test))]
fn write_minimal_test_asar(path: &Path, package_json: &[u8]) {
    let header_json = format!(
        r#"{{"files":{{"package.json":{{"size":{},"offset":"0"}}}}}}"#,
        package_json.len()
    );
    let header_bytes = header_json.as_bytes();
    let padded_len = (header_bytes.len() + 3) & !3;
    let string_size = header_bytes.len() as u32;
    let pickle_size = (4 + padded_len) as u32;
    let header_size = pickle_size + 4;
    let mut asar = Vec::new();
    asar.extend_from_slice(&4u32.to_le_bytes());
    asar.extend_from_slice(&header_size.to_le_bytes());
    asar.extend_from_slice(&pickle_size.to_le_bytes());
    asar.extend_from_slice(&string_size.to_le_bytes());
    asar.extend_from_slice(header_bytes);
    asar.resize(16 + padded_len, 0);
    asar.extend_from_slice(package_json);
    fs::write(path, asar).unwrap();
}

#[cfg(unix)]
#[test]
fn linux_codex_desktop_discovery_wrapper_version_and_false_positive_guards() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let home = agent_test_home("linux-codex-desktop");

    // 1. Wrapper script installation (e.g. /usr/bin/chatgpt -> exec /usr/lib/chatgpt/ChatGPT,
    //    /usr/bin/codex-desktop -> chatgpt) reads version from app.asar / owl-app.ini without executing GUI.
    let bin_dir = home.join("usr/bin");
    let lib_dir = home.join("usr/lib/chatgpt");
    let resources_dir = lib_dir.join("resources");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::create_dir_all(&resources_dir).unwrap();

    let marker = home.join("chatgpt-gui-executed");
    let gui_binary = lib_dir.join("ChatGPT");
    fs::write(
        &gui_binary,
        format!("#!/bin/sh\ntouch \"{}\"\necho 9.9.9\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&gui_binary, fs::Permissions::from_mode(0o755)).unwrap();

    write_minimal_test_asar(
        &resources_dir.join("app.asar"),
        br#"{"name":"openai-codex-electron","productName":"Codex","version":"26.1123.101703","codexBuildNumber":"33106"}"#,
    );

    let wrapper = bin_dir.join("chatgpt");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/bash\nexec \"{}\" --ozone-platform=wayland \"$@\"\n",
            gui_binary.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let codex_link = bin_dir.join("codex-desktop");
    symlink(&wrapper, &codex_link).unwrap();

    // Unrelated chatgpt CLI earlier on PATH must be ignored in favor of the desktop wrapper.
    let unrelated_bin = home.join("local-bin");
    fs::create_dir_all(&unrelated_bin).unwrap();
    let unrelated_cli = unrelated_bin.join("chatgpt");
    fs::write(&unrelated_cli, "#!/usr/bin/env python3\nprint('cli')\n").unwrap();
    fs::set_permissions(&unrelated_cli, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!is_linux_codex_desktop_executable(&unrelated_cli));

    let found = find_linux_codex_app_installation_in_roots(
        &home,
        &[unrelated_bin, bin_dir.clone()],
        &[],
        &[],
        &[],
    );
    assert_eq!(found, Some(wrapper.clone()));
    assert_eq!(
        read_linux_codex_desktop_version(&wrapper),
        Some("26.1123.101703".to_string())
    );
    assert_eq!(
        read_linux_codex_desktop_version(&codex_link),
        Some("26.1123.101703".to_string())
    );
    assert!(
        !marker.exists(),
        "Codex Desktop Linux version reading must never execute GUI binaries"
    );

    // owl-app.ini takes precedence over app.asar when present (matching Windows behavior).
    fs::write(
        resources_dir.join("owl-app.ini"),
        "[Owl]\nAppVersion=26.1201.41126\n",
    )
    .unwrap();
    assert_eq!(
        read_linux_codex_desktop_version(&wrapper),
        Some("26.1201.41126".to_string())
    );

    // 2. Official symlink layout (/usr/bin/chatgpt -> ../lib/chatgpt/codex-launcher using relative exec).
    let official_bin = home.join("official/bin");
    let official_lib = home.join("official/lib/chatgpt");
    let official_res = official_lib.join("resources");
    fs::create_dir_all(&official_bin).unwrap();
    fs::create_dir_all(&official_res).unwrap();
    let official_gui = official_lib.join("ChatGPT");
    fs::write(&official_gui, b"ELF-stub").unwrap();
    write_minimal_test_asar(
        &official_res.join("app.asar"),
        br#"{"name":"openai-codex-electron","version":"26.1123.101703"}"#,
    );
    let codex_launcher = official_lib.join("codex-launcher");
    fs::write(
        &codex_launcher,
        "#!/bin/sh\nlauncher_dir=\"$(dirname \"$(readlink -f \"$0\")\")\"\nexec \"${launcher_dir}/ChatGPT\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&codex_launcher, fs::Permissions::from_mode(0o755)).unwrap();
    let official_entry = official_bin.join("chatgpt");
    symlink(&codex_launcher, &official_entry).unwrap();

    assert_eq!(
        resolve_linux_wrapper_targets(&official_entry),
        vec![fs::canonicalize(&official_gui).unwrap()]
    );
    assert_eq!(
        read_linux_codex_desktop_version(&official_entry),
        Some("26.1123.101703".to_string())
    );

    // 3. Desktop entry & AppImage matchers reject browser webapps and codex-cli.
    assert!(is_codex_desktop_linux_entry(
        Path::new("chatgpt.desktop"),
        "[Desktop Entry]\nName=ChatGPT\nExec=chatgpt %U\n"
    ));
    assert!(!is_codex_desktop_linux_entry(
        Path::new("chatgpt.desktop"),
        "[Desktop Entry]\nName=ChatGPT\nExec=chromium --app=https://chatgpt.com\n"
    ));
    assert!(!is_codex_desktop_linux_entry(
        Path::new("chatgpt.desktop"),
        "[Desktop Entry]\nName=ChatGPT\nExec=omarchy-launch-webapp https://chatgpt.com\n"
    ));
    assert!(!is_codex_desktop_linux_entry(
        Path::new("codex-cli.desktop"),
        "[Desktop Entry]\nName=Codex CLI\nExec=codex\n"
    ));
    assert!(is_codex_desktop_appimage(Path::new(
        "Codex-Desktop-26.1123.101703.AppImage"
    )));
    assert!(!is_codex_desktop_appimage(Path::new(
        "codex-cli-1.0.0.AppImage"
    )));

    // 4. System-Electron wrapper referencing a direct app.asar reads metadata version cleanly.
    let claude_lib = home.join("usr/lib/claude-desktop");
    fs::create_dir_all(&claude_lib).unwrap();
    let claude_asar = claude_lib.join("app.asar");
    write_minimal_test_asar(&claude_asar, br#"{"name":"claude-desktop","version":"0.14.2"}"#);
    let claude_wrapper = bin_dir.join("claude-desktop");
    fs::write(
        &claude_wrapper,
        format!("#!/bin/sh\nexec /usr/bin/electron34 \"{}\" \"$@\"\n", claude_asar.display()),
    )
    .unwrap();
    assert_eq!(
        read_linux_desktop_metadata_version(&claude_wrapper, &["claude"], &[]),
        Some("0.14.2".to_string())
    );

    fs::remove_dir_all(home).unwrap();
}
