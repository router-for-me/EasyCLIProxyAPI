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
            "CODEX_HOME",
            "HERMES_HOME",
            "OPENCODE_CONFIG",
            "KIMI_CODE_HOME",
            "GROK_HOME",
            "DSH_HOME",
            "WORKBUDDY_CONFIG_DIR",
            "CODEBUDDY_CONFIG_DIR",
            "WORKBUDDY_INSTALL_DIR",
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
