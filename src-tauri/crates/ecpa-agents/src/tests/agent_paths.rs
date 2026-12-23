use super::support::*;
use super::*;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};

fn assert_has_rel(dirs: &[PathBuf], base: &Path, rels: &[&str]) {
    for rel in rels {
        let path = base.join(rel);
        assert!(dirs.contains(&path), "missing {}", path.display());
    }
}

fn env_lookup<'a>(entries: &'a [(&'a str, OsString)]) -> impl Fn(&str) -> Option<OsString> + 'a {
    move |name| entries.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())
}

fn write_gui_trap(home: &TestHome, rel: &str, marker: &Path) -> PathBuf {
    home.write_exec(rel, &format!("#!/bin/sh\ntouch \"{}\"\necho 9.9.9\n", marker.display()))
}

#[test]
fn installation_detection_separates_executables_from_version_metadata() {
    for client in [
        AgentClient::ClaudeCode, AgentClient::Codex, AgentClient::OpenCode,
        AgentClient::OpenClaw, AgentClient::Hermes, AgentClient::DeepSeekHarness,
        AgentClient::KimiCode, AgentClient::GrokBuild, AgentClient::Omp,
    ] {
        assert!(agent_installation_detected(client, None, true, false));
        assert!(!agent_installation_detected(client, None, false, false));
        assert!(!agent_installation_detected(client, Some("1.0.0"), false, false));
    }
    assert!(agent_installation_detected(AgentClient::Codex, None, false, true));
    assert!(agent_installation_detected(AgentClient::ClaudeDesktop, Some("1.0.0"), false, false));
    assert!(agent_installation_detected(AgentClient::ZCode, None, true, false));
    assert!(!agent_installation_detected(AgentClient::ZCode, None, false, false));
    let targets = agent_launch_targets(AgentClient::ZCode, Some(Path::new("ZCode.exe")), None, false);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].id, "app");
}

#[test]
fn executable_directories_preserve_path_precedence_and_package_manager_locations() {
    let home = TestHome::new("agent-search-environment");
    let (inherited, registered) = (home.join("inherited"), home.join("registered"));
    let env_entries = [
        ("PATH", env::join_paths([&inherited, &inherited.join(".")]).unwrap()),
        ("NPM_CONFIG_PREFIX", home.join("custom-npm").into_os_string()),
        ("UV_TOOL_BIN_DIR", home.join("custom-uv").into_os_string()),
        ("VOLTA_HOME", home.join("custom-volta").into_os_string()),
        ("BUN_INSTALL", OsString::new()),
    ];
    let dirs = agent_executable_directories_from_environment(
        &home, env_lookup(&env_entries), &[registered.clone(), inherited.clone(), PathBuf::new()],
    );
    assert_eq!(&dirs[..2], &[inherited.clone(), registered]);
    assert_eq!(dirs.iter().filter(|p| **p == inherited).count(), 1);
    let npm_rel = if cfg!(target_os = "windows") { "custom-npm" } else { "custom-npm/bin" };
    assert_has_rel(&dirs, &home, &[npm_rel, "custom-uv", "custom-volta/bin"]);
    assert!(dirs.iter().all(|p| p.is_absolute()));
}

#[test]
fn manual_executable_overrides_cover_opencode_and_pi() {
    let home = TestHome::new("manual-executable-enable");
    let (cli_name, desktop_name) = if cfg!(target_os = "windows") {
        ("opencode.exe", "OpenCode-2.0.26.exe")
    } else {
        ("opencode", "opencode-desktop-2.0.26")
    };
    let (cli, desktop) = (home.write(cli_name, "cli fixture"), home.write(desktop_name, "desktop fixture"));
    let overrides = HashMap::from([("opencode".into(), path_to_string(&cli)), ("opencode:app".into(), path_to_string(&desktop))]);
    assert_eq!(agent_executable_overrides(&overrides, AgentClient::OpenCode), (Some(cli.as_path()), Some(desktop.as_path())));
    let desktop_only = HashMap::from([("opencode:app".into(), path_to_string(&desktop))]);
    assert!(
        validate_agent_can_enable(AgentClient::OpenCode, &home, 8317, "test-key", Some(&desktop_only)).is_ok(),
        "a manually selected desktop application must satisfy the enable check"
    );

    let pi_home = TestHome::new("pi-manual-executable");
    let pi_cli = pi_home.write(if cfg!(target_os = "windows") { "pi.exe" } else { "pi" }, "pi fixture");
    let pi_overrides = HashMap::from([(PI_AGENT_ID.into(), path_to_string(&pi_cli))]);
    assert_eq!(resolve_pi_executable(&pi_home, Some(&pi_overrides)), Some(pi_cli.clone()));
    assert_eq!(pi_executable_override(Some(&pi_overrides)), Some(pi_cli.as_path()));
    assert!(pi_executable_override(Some(&HashMap::new())).is_none());
    let missing = pi_home.join("missing-pi");
    let stale = HashMap::from([(PI_AGENT_ID.into(), path_to_string(&missing))]);
    assert_ne!(resolve_pi_executable(&pi_home, Some(&stale)), Some(missing.clone()));
    // The raw override is passed through unfiltered; consumers ignore it when it is not a file.
    assert_eq!(pi_executable_override(Some(&stale)), Some(missing.as_path()));
}

#[cfg(target_os = "windows")]
#[test]
fn windows_cli_search_skips_shell_stubs_and_finds_runnable_shims() {
    let home = TestHome::new("agent-search-shims");
    let (first, second) = (home.join("first"), home.join("second"));
    home.mkdir("first/agent.exe");
    home.write("first/agent", "shell stub");
    home.write("first/agent.ps1", "powershell stub");
    let executable = home.write("second/agent.cmd", "@exit /b 1\r\n");
    assert_eq!(find_named_agent_executable_in_directories(&[first, second], &["agent"]), Some(executable.clone()));
    let version = read_agent_version(&executable, &home);
    assert_eq!(version, None);
    assert!(agent_installation_detected(AgentClient::ClaudeCode, version.as_deref(), agent_cli_executable(&executable), false));
}

#[cfg(unix)]
#[test]
fn unix_cli_search_requires_executable_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let home = TestHome::new("agent-search-permissions");
    let executable = home.write("agent", "exit 1\n");
    let dirs = [home.path().to_path_buf()];
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(find_named_agent_executable_in_directories(&dirs, &["agent"]), None);
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(find_named_agent_executable_in_directories(&dirs, &["agent"]), Some(executable));
}

#[test]
fn configuration_paths_ignore_inherited_environment() {
    let home = TestHome::new("isolated-paths");
    for client in [
        "claude-code", "claude-desktop", "codex", "opencode", "openclaw", "hermes",
        "deepseek-harness", "zcode", "workbuddy", "antigravity-cli", "kimi-code", "grok-build", "pi",
    ] {
        let paths = config_paths(client, &home).unwrap();
        assert!(!paths.is_empty() && paths.iter().all(|p| p.starts_with(&home)), "{client}: {paths:?}");
    }
    if env::var_os("CPA_PATH_ISOLATION_CHILD").is_none() {
        let outside = home.join("inherited-environment");
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.args(["--exact", "tests::agent_paths::configuration_paths_ignore_inherited_environment", "--nocapture"])
            .env("CPA_PATH_ISOLATION_CHILD", "1");
        for var in [
            "LOCALAPPDATA", "APPDATA", "XDG_CONFIG_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME",
            "HERMES_HOME", "OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR", "KIMI_CODE_HOME",
            "KIMI_SHARE_DIR", "GROK_HOME", "DSH_HOME", "ZCODE_HOME", "COPILOT_HOME",
            "WORKBUDDY_CONFIG_DIR", "CODEBUDDY_CONFIG_DIR", "WORKBUDDY_INSTALL_DIR",
            "STEP_CODING_AGENT_DIR", "STEPCODE_CONFIG_DIR", "PI_CODING_AGENT_DIR",
            "PI_CONFIG_DIR", "OMP_PROFILE", "PI_PROFILE",
        ] {
            cmd.env(var, &outside);
        }
        configure_background_command(&mut cmd);
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(!outside.exists());
    }
}

#[cfg(target_os = "windows")]
#[test]
fn zcode_windows_registration_parsing_and_display_name_matching() {
    let home = TestHome::new("zcode-custom-installation");
    let executable = home.write("自定义应用 [桌面]/ZCode's directory/ZCode.exe", b"");
    let dir = executable.parent().unwrap();
    let (icon, uninstaller) = (dir.join("uninstallerIcon.ico"), dir.join("Uninstall ZCode.exe"));
    for (kind, value) in [
        ("executable", path_to_string(&executable)),
        ("executable", format!("\"{}\"", executable.display())),
        ("directory", path_to_string(dir)),
        ("icon", path_to_string(&icon)),
        ("icon", format!("{},0", executable.display())),
        ("icon", format!("\"{}\",-123", executable.display())),
        ("uninstaller", format!("\"{}\" /currentuser", uninstaller.display())),
        ("uninstaller", format!("{} /allusers", uninstaller.display())),
    ] {
        assert_eq!(parse_windows_zcode_registration(kind, &value), Some(executable.clone()), "kind={kind}, value={value}");
    }
    for (name, expected) in [("ZCode", true), ("ZCode (64-bit)", true), ("ZCode Desktop", true), ("ZCodeHelper", false), ("MyZCode", false)] {
        assert_eq!(windows_display_name_matches_zcode(name), expected, "{name}");
    }

    let stale_home = TestHome::new("zcode-stale-registration");
    let unrelated = stale_home.write("Uninstall ZCode.exe", b"");
    let valid = stale_home.write("valid/ZCode.exe", b"");
    for (kind, value) in [
        ("directory", path_to_string(&stale_home)), ("executable", path_to_string(&unrelated)),
        ("executable", path_to_string(&stale_home.join("missing/ZCode.exe"))),
        ("executable", "ZCode.exe".into()), ("executable", "\"unterminated".into()),
        ("unknown", path_to_string(&valid)),
    ] {
        assert_eq!(parse_windows_zcode_registration(kind, &value), None, "kind={kind}, value={value}");
    }
    assert_eq!(parse_windows_zcode_registration("executable", &path_to_string(&valid)), Some(valid));
}

#[cfg(target_os = "windows")]
#[test]
fn zcode_windows_status_refresh_does_not_launch_path_candidates() {
    let home = TestHome::new("zcode-status-no-launch");
    let marker = home.join("launched.txt");
    let executable = home.write("ZCode.cmd", format!("@echo off\r\necho launched > \"{}\"\r\necho 3.15.3\r\n", marker.display()));
    if env::var_os("CPA_ZCODE_STATUS_CHILD").is_none() {
        // Isolate PATH in a child so parallel tests and real installations are unaffected.
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.args(["--exact", "tests::agent_paths::zcode_windows_status_refresh_does_not_launch_path_candidates", "--nocapture"])
            .env("CPA_ZCODE_STATUS_CHILD", "1");
        configure_background_command(&mut cmd);
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    } else {
        env::set_var("PATH", home.path());
        assert_eq!(find_named_agent_executable(&home, &["zcode"]), Some(home.join("zcode.cmd")));
        let other = home.join("OtherZCode.cmd");
        fs::copy(&executable, &other).unwrap();
        // Cover both case differences for the same file and a separate installation.
        for selected in [&executable, &other] {
            let status = inspect_agent_config_with_executables(AgentClient::ZCode, &home, 8317, "test-key", Some(selected.as_path()), None);
            assert!(!marker.exists(), "status refresh launched the application");
            assert!(status.installed && status.cli_version.is_none() && status.app_version.is_none());
            assert_eq!(status.launch_targets.len(), 1);
            assert_eq!(status.launch_targets[0].id, "app");
        }
    }
}

#[cfg(target_os = "windows")]
#[test]
fn zcode_windows_version_discovery_does_not_launch_the_application() {
    let home = TestHome::new("zcode-version-no-launch");
    let marker = home.join("launched.txt");
    let executable = home.write("zcode.cmd", format!("@echo off\r\necho launched > \"{}\"\r\necho 1.0.0\r\n", marker.display()));
    assert_eq!(read_desktop_executable_version(&executable), None);
    assert!(!marker.exists(), "version discovery launched the application");
}

#[test]
fn executable_directories_include_version_managers_and_tool_env_vars() {
    let home = TestHome::new("agent-search-managers");
    for rel in [
        ".local/share/mise/installs/node/22.10.0/bin", "custom-mise/installs/node/23.1.0/bin",
        "custom-nvm/versions/node/v22.5.0/bin", ".local/share/fnm/node-versions/v20.11.0/installation/bin",
        "custom-fnm/node-versions/v22.0.0/installation/bin",
    ] {
        home.mkdir(rel);
    }
    let env_entries = [
        ("MISE_DATA_DIR", home.join("custom-mise").into_os_string()),
        ("ASDF_DATA_DIR", home.join("custom-asdf").into_os_string()),
        ("NVM_DIR", home.join("custom-nvm").into_os_string()),
        ("FNM_DIR", home.join("custom-fnm").into_os_string()),
        ("XDG_BIN_DIR", home.join("custom-xdg-bin").into_os_string()),
        ("GOPATH", env::join_paths([home.join("go-ws-1"), home.join("go-ws-2")]).unwrap()),
        ("PNPM_HOME", home.join("custom-pnpm").into_os_string()),
    ];
    let dirs = agent_executable_directories_from_environment(&home, env_lookup(&env_entries), &[]);
    assert_has_rel(&dirs, &home, &[
        ".local/share/mise/shims", ".config/mise/shims", ".local/share/mise/installs/node/22.10.0/bin",
        "custom-mise/shims", "custom-mise/installs/node/23.1.0/bin", ".asdf/shims", "custom-asdf/shims",
        "n/bin", ".npm-packages/bin", ".nvm/current/bin", "custom-nvm/current/bin",
        "custom-nvm/versions/node/v22.5.0/bin", ".local/share/fnm/node-versions/v20.11.0/installation/bin",
        "custom-pnpm", "custom-xdg-bin", "go/bin", "go-ws-1/bin", "go-ws-2/bin",
    ]);
    #[cfg(not(target_os = "windows"))]
    assert_has_rel(&dirs, &home, &["custom-fnm/node-versions/v22.0.0/installation/bin", "custom-pnpm/bin"]);
    assert!(dirs.iter().all(|p| p.is_absolute()));
}

#[test]
fn windows_cli_manager_search_directories_alias_filter_and_env_expansion() {
    let home = TestHome::new("windows-cli-managers");
    home.mkdir("custom-nvm/v22.11.0");
    home.mkdir("AppData/Roaming/Python/Python313/Scripts");
    let vars = [
        ("APPDATA", "AppData/Roaming"), ("LOCALAPPDATA", "AppData/Local"), ("ProgramData", "ProgramData"),
        ("NVM_HOME", "custom-nvm"), ("SCOOP", "custom-scoop"), ("SCOOP_GLOBAL", "global-scoop"), ("FNM_DIR", "custom-fnm"),
    ];
    let dirs = windows_cli_manager_search_directories(&home, &|name| {
        vars.iter().find(|(k, _)| *k == name).map(|(_, v)| home.join(v).into_os_string())
    });
    assert_has_rel(&dirs, &home, &[
        "AppData/Local/Yarn/bin", "custom-fnm/aliases/default", ".fnm/aliases/default",
        "AppData/Roaming/fnm/aliases/default", "custom-nvm", "custom-nvm/v22.11.0",
        "custom-scoop/shims", "global-scoop/shims", "scoop/shims", "ProgramData/scoop/shims",
        "AppData/Roaming/Python/Python313/Scripts",
    ]);
    assert!(!dirs.iter().any(|d| is_windows_app_execution_alias_dir(d)));
    for (path, expected) in [
        (r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps", true),
        ("C:/Users/alice/AppData/Local/Microsoft/WindowsApps/", true),
        (r"C:\Users\alice\AppData\Local\Programs\claude", false),
    ] {
        assert_eq!(is_windows_app_execution_alias_dir(Path::new(path)), expected, "{path}");
    }

    let mut expanding = Vec::new();
    let expanded = expand_windows_env_vars_with_lookup(
        r"%PROC_DIR%;%PNPM_HOME%;%UNKNOWN_VAR%;%CYCLE_A%",
        &|name| (name == "PROC_DIR").then(|| r"C:\ProcessBin".into()),
        &|name| match name {
            "PNPM_HOME" => Some(r"%USER_ROOT%\pnpm".into()),
            "USER_ROOT" => Some(r"D:\Users\alice".into()),
            "CYCLE_A" => Some("%CYCLE_B%".into()),
            "CYCLE_B" => Some("%CYCLE_A%".into()),
            _ => None,
        },
        &mut expanding,
    );
    assert_eq!(expanded, r"C:\ProcessBin;D:\Users\alice\pnpm;%UNKNOWN_VAR%;%CYCLE_A%");
}

#[cfg(not(target_os = "windows"))]
#[test]
fn unix_login_shell_helpers_and_env_parser() {
    for (shell, expected) in [("/bin/zsh", true), ("/usr/bin/bash", true), ("/opt/homebrew/bin/fish", true), ("/tmp/evil-shell", false)] {
        assert_eq!(is_valid_login_shell(shell), expected, "{shell}");
    }
    for (shell, expected) in [("/bin/sh", "-c"), ("/bin/dash", "-c"), ("/opt/homebrew/bin/fish", "-lc"), ("/bin/zsh", "-lic")] {
        assert_eq!(login_shell_flag(shell), expected, "{shell}");
    }
    let path_out = format!("Welcome to zsh!\n{LOGIN_SHELL_PATH_MARKER}OTHER=1\0PATH=/opt/homebrew/bin:relative/path:/usr/local/bin\0");
    assert_eq!(parse_login_shell_path_output(&path_out), vec![PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);

    let env_out = format!(
        "motd banner\n{LOGIN_SHELL_PATH_MARKER}UNRELATED=ignored\0\
         PATH=/opt/tool/bin:relative/dir:/opt/tool/bin:/usr/bin\0VP_HOME=/home/alice/.vp\0\
         XDG_DATA_HOME=/home/alice/.local/share\0NVM_DIR=/home/alice/.nvm\0OPENCODE_INSTALL_DIR=/home/alice/opencode\0"
    );
    let parsed = parse_login_shell_env_output(&env_out);
    assert_eq!(parsed.path_directories, vec![PathBuf::from("/opt/tool/bin"), PathBuf::from("/usr/bin")]);
    for (k, v) in [
        ("VP_HOME", "/home/alice/.vp"), ("XDG_DATA_HOME", "/home/alice/.local/share"),
        ("NVM_DIR", "/home/alice/.nvm"), ("OPENCODE_INSTALL_DIR", "/home/alice/opencode"),
    ] {
        assert_eq!(parsed.vars.get(k).map(String::as_str), Some(v), "{k}");
    }
    assert!(!parsed.vars.contains_key("UNRELATED"));
}

#[test]
fn per_agent_managed_paths_and_windows_shim_filters_resolve_expected_installations() {
    let home = TestHome::new("per-agent-parity");
    let (opencode_custom, xdg_bin) = (home.join("custom-opencode"), home.join("xdg-bin"));
    assert_eq!(
        opencode_managed_directories_from_environment(&home, Some(&opencode_custom), Some(&xdg_bin)),
        vec![opencode_custom, xdg_bin, home.join(".opencode/bin")]
    );

    // OpenCode Windows Desktop sidecar resolution & GUI guard.
    let gui_exe = home.write("opencode-desktop-sidecar/opencode.exe", b"");
    let sidecar_exe = home.write("opencode-desktop-sidecar/opencode-cli.exe", b"");
    assert_eq!(resolve_windows_opencode_executable(&gui_exe), Some(sidecar_exe));
    let bundled_gui = home.write("opencode-desktop-bundled/opencode.exe", b"");
    let bundled_sidecar = home.write("opencode-desktop-bundled/resources/opencode-cli.exe", b"");
    assert_eq!(resolve_windows_opencode_executable(&bundled_gui), Some(bundled_sidecar));
    let gui_only_exe = home.write("opencode-desktop-gui-only/opencode.exe", b"");
    home.write("opencode-desktop-gui-only/resources/app.asar", b"");
    assert_eq!(resolve_windows_opencode_executable(&gui_only_exe), None);
    let standalone_exe = home.write("opencode-standalone/opencode.exe", b"");
    assert_eq!(resolve_windows_opencode_executable(&standalone_exe), Some(standalone_exe));

    // Kimi & Grok custom env dirs precede default home dirs.
    let (kimi_install, grok_bin) = (home.join("custom-kimi"), home.join("custom-grok-bin"));
    assert_eq!(kimi_managed_directories_from_environment(&home, Some(&kimi_install)), vec![kimi_install.join("bin"), home.join(".kimi-code/bin")]);
    assert_eq!(grok_managed_directories_from_environment(&home, Some(&grok_bin)), vec![grok_bin, home.join(".grok/bin")]);

    // Foreign pip pi.exe and VS Code copilot-shim filters.
    for (path, expected) in [
        (r"C:\Users\alice\AppData\Local\Programs\Python\Python311\Scripts\pi.exe", true),
        (r"C:\Users\alice\AppData\Roaming\npm\pi.cmd", false),
        (r"C:\Users\alice\.pi\agent\bin\pi.exe", false),
    ] {
        assert_eq!(is_foreign_pip_pi_launcher(Path::new(path)), expected, "{path}");
    }
    for (path, expected) in [
        (r"C:\Users\alice\AppData\Local\Programs\Microsoft VS Code\bin\copilot-shim\copilot.exe", true),
        (r"C:\Users\alice\AppData\Roaming\npm\copilot.cmd", false),
    ] {
        assert_eq!(is_vscode_copilot_shim(Path::new(path)), expected, "{path}");
    }

    // Antigravity CLI desktop bundled `.gemini/bin/agy` and Pi managed bin `~/.pi/agent/bin/pi`.
    let agy_bin = home.write_exec(if cfg!(target_os = "windows") { ".gemini/bin/agy.exe" } else { ".gemini/bin/agy" }, "#!/bin/sh\n");
    assert_eq!(find_antigravity_cli_in_native_dirs(&home, &home.join("AppData/Local")), Some(agy_bin));
    let pi_bin = home.write_exec(if cfg!(target_os = "windows") { ".pi/agent/bin/pi.cmd" } else { ".pi/agent/bin/pi" }, "#!/bin/sh\n");
    assert_eq!(find_pi_executable(&home), Some(pi_bin));
}

#[test]
fn omp_agent_directory_supports_profiles_and_config_dir() {
    let home = TestHome::new("omp-profiles");
    let (derived_work, explicit_agent) = (home.join(".omp/profiles/work/agent"), home.join("explicit-omp-agent"));
    for (cfg_dir, profile, inherited_profile, inherited_dir, expected) in [
        (None, None, None, None, home.join(".omp/agent")),
        (Some(".custom-omp"), Some("work"), None, None, home.join(".custom-omp/profiles/work/agent")),
        (None, Some("CON"), None, None, home.join(".omp/agent")),
        (None, Some("../escape"), None, None, home.join(".omp/agent")),
        (None, Some("default"), Some("work"), Some(derived_work.as_path()), home.join(".omp/agent")),
        (None, None, None, Some(explicit_agent.as_path()), explicit_agent.clone()),
    ] {
        assert_eq!(omp_agent_directory_from_environment(&home, cfg_dir, profile, inherited_profile, inherited_dir), expected);
    }
}

#[test]
fn claude_desktop_detection_covers_squirrel_msix_data_dir_and_flatpak() {
    let home = TestHome::new("claude-desktop-parity");

    // Linux Flatpak sandbox ignores rewritten XDG_CONFIG_HOME.
    let sandbox_xdg = home.join("var/app/io.example/config");
    assert_eq!(linux_claude_desktop_config_dir_from_home(&home, Some(&sandbox_xdg), false), sandbox_xdg);
    assert_eq!(linux_claude_desktop_config_dir_from_home(&home, Some(&sandbox_xdg), true), home.join(".config"));

    // Windows AppX, display name, and data-dir filters.
    for (name, expected) in [("AnthropicPBC.Claude_1.2.3", true), ("ClaudeCanary_abc", true), ("ClaudeCode_1.0", false)] {
        assert_eq!(claude_desktop_appx_name_matches(name), expected, "{name}");
    }
    for (name, expected) in [("Claude", true), ("Anthropic Claude (x64)", true), ("Claude Code", false)] {
        assert_eq!(windows_display_name_matches_claude_desktop(name), expected, "{name}");
    }
    for (name, allow_3p, expected) in [
        ("Claude-Canary", false, true), ("Claude-3p-Canary", true, true),
        ("claude-code", false, false), ("claude-cli", false, false),
    ] {
        assert_eq!(is_windows_claude_desktop_data_dir_name(name, allow_3p), expected, "{name}");
    }

    // Windows Squirrel version sorting and extraction.
    home.write("AppData/Local/AnthropicClaude/app-1.2.0/Claude.exe", b"");
    let newer_exe = home.write("AppData/Local/AnthropicClaude/app-1.10.0/Claude.exe", b"");
    let detected = find_windows_claude_desktop_executable_in_roots(&home.join("AppData/Local"), &[]).unwrap();
    assert_eq!(detected, newer_exe);
    assert_eq!(extract_windows_squirrel_claude_version(&detected).as_deref(), Some("1.10.0"));

    // Non-ASCII parent directories and model names must not panic on UTF-8 boundaries.
    let cjk_exe = home.write("工具/Claude.exe", b"");
    assert_eq!(extract_windows_squirrel_claude_version(&cjk_exe), None);
    assert_eq!(strip_claude_code_context_suffix("测试"), "测试");
    assert_eq!(strip_claude_code_context_suffix("模型ab"), "模型ab");
    assert_eq!(strip_claude_code_context_suffix("测试[1m]"), "测试");
    assert_eq!(strip_claude_code_context_suffix("测试[1M][1m]"), "测试");

    // MSIX package data and platform data-dir inference (macOS ignores leftover data dir).
    let msix_local = home.join("msix-local");
    home.mkdir("msix-local/Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude");
    assert!(has_windows_claude_desktop_msix_package_data(&msix_local));
    let paths = claude_desktop_config_paths_from_local_app_data(&msix_local);
    assert!(!detect_claude_desktop_data_directory_for_platform(true, &paths, None, Some(&msix_local)));
    assert!(detect_claude_desktop_data_directory_for_platform(false, &paths, None, Some(&msix_local)));
}

#[cfg(unix)]
#[test]
fn unix_isolated_probe_completes_interactive_shell_and_cleans_up_timeout_group() {
    let shell = ["/bin/bash", "/usr/bin/bash", "/bin/sh"].into_iter().find(|p| Path::new(p).is_file()).unwrap();
    let mut interactive = Command::new(shell);
    interactive.arg(login_shell_flag(shell)).arg("printf 'ISOLATED_OK'");
    let output = command_output_with_timeout_and_process_group(&mut interactive, Duration::from_secs(5), true)
        .unwrap()
        .expect("interactive shell with setsid isolation must not stop on TTY signals");
    assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("ISOLATED_OK"));

    let mut slow = Command::new("/bin/sh");
    slow.args(["-c", "(sleep 30) & sleep 30"]);
    let started = Instant::now();
    assert!(command_output_with_timeout_and_process_group(&mut slow, Duration::from_millis(200), true).unwrap().is_none());
    assert!(started.elapsed() < Duration::from_secs(2), "timed out isolated probe must return promptly without blocking on child pipes");
}

#[test]
fn linux_appimage_environment_sanitization_strips_mount_root() {
    let home = TestHome::new("appimage-sanitize");
    let mount_root = home.join(".mount_ECPA_1234");
    assert_eq!(appimage_mount_root_from(Some(OsString::from("/opt/ECPA.AppImage")), Some(mount_root.clone().into_os_string())), Some(mount_root.clone()));
    assert_eq!(appimage_mount_root_from(Some(OsString::from("/opt/ECPA.AppImage")), Some(OsString::from("relative/mount"))), None);

    let (host_bin, host_python, host_share) = (home.join("host-bin"), home.join("host-python"), home.join("host-share"));
    let mut command = Command::new("true");
    let env_entries = [
        ("LD_LIBRARY_PATH", env::join_paths([mount_root.join("usr/lib")]).unwrap()),
        ("PATH", env::join_paths([mount_root.join("usr/bin"), host_bin.clone()]).unwrap()),
        ("XDG_DATA_DIRS", env::join_paths([mount_root.join("usr/share"), host_share.clone()]).unwrap()),
        ("PYTHONHOME", mount_root.join("usr").into_os_string()),
        ("PYTHONPATH", env::join_paths([&host_python]).unwrap()),
        ("GDK_BACKEND", OsString::from("x11")),
        ("GTK_THEME", OsString::from("Adwaita")),
    ];
    sanitize_appimage_environment_on_command(&mut command, &mount_root, &env_lookup(&env_entries));
    let envs: HashMap<_, _> = command.get_envs().collect();
    for (key, expected) in [
        ("LD_LIBRARY_PATH", None), ("PATH", Some(host_bin.as_os_str())),
        ("XDG_DATA_DIRS", Some(host_share.as_os_str())), ("PYTHONHOME", None),
        ("PYTHONPATH", Some(host_python.as_os_str())), ("GDK_BACKEND", None), ("GTK_THEME", None),
    ] {
        assert_eq!(envs.get(OsStr::new(key)), Some(&expected), "{key}");
    }

    // Executable search directories must also drop AppImage mount-root entries.
    let dir_env = [
        ("APPIMAGE", OsString::from("/opt/ECPA.AppImage")),
        ("APPDIR", mount_root.clone().into_os_string()),
        ("PATH", env::join_paths([mount_root.join("usr/bin"), host_bin.clone()]).unwrap()),
    ];
    let dirs = agent_executable_directories_from_environment(&home, env_lookup(&dir_env), &[mount_root.join("usr/sbin")]);
    assert!(dirs.contains(&host_bin) && !dirs.iter().any(|d| d.starts_with(&mount_root)));
}

#[cfg(unix)]
#[test]
fn unix_path_precedence_defers_bare_system_dirs_and_sorts_versions_naturally() {
    let home = TestHome::new("unix-path-precedence");
    let (v8, v18, v22, v24) = (
        home.mkdir(".nvm/versions/node/v8.17.0/bin"), home.mkdir(".nvm/versions/node/v18.20.0/bin"),
        home.mkdir(".nvm/versions/node/v22.14.0/bin"), home.mkdir(".nvm/versions/node/v24.0.0/bin"),
    );
    home.write(".nvm/alias/default", "lts/*\n");
    home.write(".nvm/alias/lts/*", "lts/jod\n");
    home.write(".nvm/alias/lts/jod", "v22.14.0\n");
    assert_eq!(resolve_nvm_default_bin(&home.join(".nvm")), Some(v22.clone()));

    let pos = |dirs: &[PathBuf], target: &Path| {
        dirs.iter().position(|d| d == target).unwrap_or_else(|| panic!("missing {}", target.display()))
    };
    let bare_path = [("PATH", OsString::from("/usr/local/bin:/usr/bin:/bin"))];
    let login_tool = home.join("login-shell-bin");
    let dirs = agent_executable_directories_from_environment(&home, env_lookup(&bare_path), &[login_tool.clone(), PathBuf::from("/usr/bin")]);
    assert!(pos(&dirs, &login_tool) < pos(&dirs, Path::new("/usr/bin")));
    assert!(pos(&dirs, &v22) < pos(&dirs, &v24), "NVM default alias must precede other installed versions");
    assert!(pos(&dirs, &v24) < pos(&dirs, &v18));
    assert!(pos(&dirs, &v18) < pos(&dirs, &v8), "natural version sort must rank v18 above v8");

    let fb_env = [("PATH", OsString::from("/usr/local/bin:/usr/bin:/bin")), ("XDG_DATA_HOME", home.join("xdg-data").into_os_string())];
    let fallback = agent_executable_directories_from_environment(&home, env_lookup(&fb_env), &[]);
    assert!(pos(&fallback, &home.join(".local/bin")) < pos(&fallback, Path::new("/usr/bin")));
    assert!(pos(&fallback, &v22) < pos(&fallback, Path::new("/usr/bin")));
    assert_has_rel(&fallback, &home, &["xdg-data/mise/shims", ".deno/bin", ".yarn/bin"]);
    #[cfg(target_os = "linux")]
    {
        assert_has_rel(&fallback, &home, &[".nix-profile/bin", ".local/share/flatpak/exports/bin"]);
        assert!(fallback.contains(&PathBuf::from("/home/linuxbrew/.linuxbrew/bin")) && fallback.contains(&PathBuf::from("/snap/bin")));
    }
}

#[test]
fn linux_opencode_cli_guard_and_desktop_entry_resolution() {
    let home = TestHome::new("linux-opencode-desktop-exec");

    // 1. OpenCode Electron GUI guard prefers sidecar and skips GUI-only bundles.
    let gui_bin = home.write_exec("opencode-sidecar/opencode", "#!/bin/sh\n");
    let sidecar_bin = home.write_exec("opencode-sidecar/opencode-cli", "#!/bin/sh\n");
    assert_eq!(resolve_linux_opencode_executable(&gui_bin), Some(fs::canonicalize(&sidecar_bin).unwrap_or(sidecar_bin)));
    let gui_only_bin = home.write("opencode-gui-only/opencode", "#!/bin/sh\n");
    home.write("opencode-gui-only/resources/app.asar", b"");
    assert_eq!(resolve_linux_opencode_executable(&gui_only_bin), None);
    let standalone_bin = home.write("opencode-standalone/opencode", "#!/bin/sh\n");
    assert_eq!(resolve_linux_opencode_executable(&standalone_bin), Some(standalone_bin));

    // 2. Flatpak and Snap .desktop Exec parsing & resolution.
    let flatpak_export = home.write(".local/share/flatpak/exports/bin/ai.opencode.Desktop", "#!/bin/sh\n");
    let flatpak_target = parse_linux_desktop_exec("[Desktop Entry]\nName=OpenCode\nExec=env GTK_THEME=Adwaita /usr/bin/flatpak run ai.opencode.Desktop %U\n").unwrap();
    assert_eq!(resolve_linux_desktop_exec_target(&home, &[], flatpak_target), Some(flatpak_export));
    let snap_workbuddy = home.write("snap-bin/workbuddy", "#!/bin/sh\n");
    let snap_target = parse_linux_desktop_exec("[Desktop Entry]\nName=WorkBuddy\nExec=snap run workbuddy %U\n").unwrap();
    assert_eq!(resolve_linux_desktop_exec_target(&home, &[home.join("snap-bin")], snap_target), Some(snap_workbuddy));

    // 3. Broadened OpenCode AppImage names and version extraction.
    assert!(is_opencode_desktop_appimage(Path::new("OpenCode-1.2.3.AppImage")));
    assert!(is_opencode_desktop_appimage(Path::new("opencode-desktop-2.0.1-x86_64.AppImage")));
    assert_eq!(linux_opencode_desktop_version_from_path(Path::new("/home/u/Applications/OpenCode-1.2.3.AppImage")), Some("1.2.3".into()));
}

#[test]
fn linux_desktop_discovery_and_metadata_version_never_execute_gui_binary() {
    let home = TestHome::new("linux-desktop-metadata");

    // Valid minimal Electron ASAR containing package.json with version "1.9.4".
    let marker = home.join("gui-was-executed");
    let gui_binary = write_gui_trap(&home, "opt/Claude/claude-desktop", &marker);
    write_minimal_asar(home.join("opt/Claude/resources/app.asar"), br#"{"name":"claude-desktop","version":"1.9.4"}"#);
    assert_eq!(read_linux_desktop_metadata_version(&gui_binary, &["claude"], &[]), Some("1.9.4".into()));
    assert!(!marker.exists(), "Linux desktop version detection must read metadata only and never execute GUI binaries");

    // Even when metadata is unreadable, an Electron GUI binary must never be executed.
    let no_meta_marker = home.join("unreadable-gui-was-executed");
    let no_meta_gui = write_gui_trap(&home, "opt/ClaudeUnreadable/claude-desktop", &no_meta_marker);
    home.write("opt/ClaudeUnreadable/resources/app.asar", b"not-valid-asar");
    assert!(is_linux_electron_gui_binary(&no_meta_gui));
    #[cfg(target_os = "linux")]
    {
        assert_eq!(read_claude_desktop_version_with_executable(&home, Some(&no_meta_gui)), None);
        assert!(!no_meta_marker.exists());
    }

    // Claude Desktop matchers must reject Claude Code CLI entries.
    for (file, body, expected) in [
        ("claude-desktop.desktop", "[Desktop Entry]\nName=Claude\n", true),
        ("claude-code.desktop", "[Desktop Entry]\nName=Claude Code\n", false),
    ] {
        assert_eq!(is_claude_desktop_linux_entry(Path::new(file), body), expected, "{file}");
    }
    for (name, expected) in [("Claude-Desktop-0.12.3.AppImage", true), ("claude-code-1.0.0.AppImage", false)] {
        assert_eq!(is_claude_desktop_appimage(Path::new(name)), expected, "{name}");
    }

    // DeepSeek Harness, StepCode, WorkBuddy & ZCode AppImage discovery.
    let dsh_appimage = home.write("Applications/DeepSeek-Harness-1.4.0-x86_64.AppImage", b"appimage");
    assert_eq!(find_linux_deepseek_harness_desktop_in_roots(&home, &[], &[], &[], &[home.join("Applications")]), Some(dsh_appimage.clone()));
    assert_eq!(read_linux_desktop_metadata_version(&dsh_appimage, &["deepseek-harness"], &[]), Some("1.4.0".into()));
    for (filename, matcher) in [
        ("StepCode-0.8.2.AppImage", is_stepcode_appimage as fn(&Path) -> bool),
        ("WorkBuddy-5.5.0.AppImage", is_workbuddy_appimage as fn(&Path) -> bool),
        ("ZCode-2.1.0.AppImage", is_zcode_appimage as fn(&Path) -> bool),
    ] {
        assert!(matcher(&home.write(format!("Applications/{filename}"), b"appimage")), "matcher must accept {filename}");
    }
}

#[test]
fn per_agent_config_paths_cover_env_tilde_yaml_profiles_and_legacy_fallbacks() {
    let home = TestHome::new("per-agent-path-enhancements");

    assert_eq!(expand_home_relative_path(&home, Path::new("~")), home.path());
    assert_eq!(expand_home_relative_path(&home, Path::new("  ~/custom-dir  ")), home.join("custom-dir"));

    assert_eq!(claude_code_config_directory_from_environment(&home, Some(Path::new("~/claude-work"))), home.join("claude-work"));
    assert_eq!(claude_code_config_directory_from_environment(&home, Some(Path::new("   "))), home.join(".claude"));
    assert!(claude_code_local_directories(&home).contains(&home.join(".claude/local")));

    let oc_jsonc = home.write("custom-opencode-dir/opencode.jsonc", "{}");
    assert_eq!(opencode_config_path_from_environment_with_dir(&home, None, Some(Path::new("~/custom-opencode-dir")), None), oc_jsonc);
    assert_eq!(
        opencode_config_path_from_environment_with_dir(&home, Some(Path::new("~/explicit-opencode.json")), Some(oc_jsonc.parent().unwrap()), None),
        home.join("explicit-opencode.json")
    );

    let (omp_models, omp_cfg) = (home.write(".omp/agent/models.yaml", "providers: {}\n"), home.write(".omp/agent/config.yaml", "model: test\n"));
    assert_eq!(agent_config_paths(AgentClient::Omp, &home), vec![omp_models, omp_cfg]);

    let dsh_web = home.write(".dsh/profiles/web/cordis.patch.yml", "[]\n");
    home.write(".dsh/profiles/headless/cordis.patch.yml", "[]\n");
    assert_eq!(deepseek_harness_config_paths(&home)[0], dsh_web);

    home.write(".kimi/config.toml", "");
    assert_eq!(kimi_code_home(&home), home.join(".kimi"));

    assert_eq!(workbuddy_home_from_environment(&home, Some(Path::new("  ~/wb-custom  ")), None, None), home.join("wb-custom"));
    home.write(".workbuddy/models.json", "{}");
    assert_eq!(workbuddy_home_from_environment(&home, None, None, None), home.join(".workbuddy"));

    let hermes_dirs = hermes_managed_directories(&home);
    for needle in ["/hermes-agent/venv/", "/.local/pipx/venvs/hermes-agent/"] {
        assert!(hermes_dirs.iter().any(|d| d.to_string_lossy().replace('\\', "/").contains(needle)), "{needle}");
    }
    for (pathext, expected) in [(Some(".CMD;.EXE;.BAT"), true), (Some(".COM;.EXE;.BAT;.CMD"), false), (None, false)] {
        assert_eq!(windows_pathext_prefers_cmd_over_exe(pathext), expected);
    }
}

#[cfg(unix)]
#[test]
fn cli_candidate_probe_skips_broken_shims_and_filters_foreign_unix_pip_pi() {
    let home = TestHome::new("cli-fallback-and-unix-pi");
    let broken = home.write_exec("shims/tool", "#!/bin/sh\necho 'mise ERROR broken shim' >&2\nexit 1\n");
    let healthy = home.write_exec("real/tool", "#!/bin/sh\necho '2.5.0'\n");
    assert_eq!(resolve_cli_executable_and_version(vec![broken.clone(), healthy.clone()], &home), (Some(healthy), Some("2.5.0".into())));
    assert_eq!(resolve_cli_executable_and_version(vec![broken.clone()], &home), (Some(broken), None));

    let pip_pi = home.write_exec("pip-bin/pi", "#!/usr/bin/env python3\nfrom pi.cli import main\nmain()\n");
    let real_pi = home.write_exec("npm-bin/pi", "#!/usr/bin/env node\nconsole.log('1.0.0')\n");
    assert!(is_foreign_unix_pip_pi_launcher(&pip_pi) && !is_foreign_unix_pip_pi_launcher(&real_pi));
}

#[cfg(unix)]
#[test]
fn linux_codex_desktop_discovery_wrapper_version_and_false_positive_guards() {
    use std::os::unix::fs::symlink;
    let home = TestHome::new("linux-codex-desktop");

    // 1. Wrapper script installation reads version from app.asar / owl-app.ini without executing GUI.
    let marker = home.join("chatgpt-gui-executed");
    let gui_binary = write_gui_trap(&home, "usr/lib/chatgpt/ChatGPT", &marker);
    write_minimal_asar(
        home.join("usr/lib/chatgpt/resources/app.asar"),
        br#"{"name":"openai-codex-electron","productName":"Codex","version":"26.1123.101703","codexBuildNumber":"33106"}"#,
    );
    let wrapper = home.write_exec("usr/bin/chatgpt", &format!("#!/bin/bash\nexec \"{}\" --ozone-platform=wayland \"$@\"\n", gui_binary.display()));
    let codex_link = home.join("usr/bin/codex-desktop");
    symlink(&wrapper, &codex_link).unwrap();

    let unrelated_cli = home.write_exec("local-bin/chatgpt", "#!/usr/bin/env python3\nprint('cli')\n");
    assert!(!is_linux_codex_desktop_executable(&unrelated_cli));
    let found = find_linux_codex_app_installation_in_roots(&home, &[home.join("local-bin"), home.join("usr/bin")], &[], &[], &[]);
    assert_eq!(found, Some(wrapper.clone()));
    assert_eq!(read_linux_codex_desktop_version(&wrapper), Some("26.1123.101703".into()));
    assert_eq!(read_linux_codex_desktop_version(&codex_link), Some("26.1123.101703".into()));
    assert!(!marker.exists(), "Codex Desktop Linux version reading must never execute GUI binaries");

    home.write("usr/lib/chatgpt/resources/owl-app.ini", "[Owl]\nAppVersion=26.1201.41126\n");
    assert_eq!(read_linux_codex_desktop_version(&wrapper), Some("26.1201.41126".into()));

    // 2. Official symlink layout (/usr/bin/chatgpt -> ../lib/chatgpt/codex-launcher using relative exec).
    let official_gui = home.write("official/lib/chatgpt/ChatGPT", b"ELF-stub");
    write_minimal_asar(home.join("official/lib/chatgpt/resources/app.asar"), br#"{"name":"openai-codex-electron","version":"26.1123.101703"}"#);
    let codex_launcher = home.write_exec(
        "official/lib/chatgpt/codex-launcher",
        "#!/bin/sh\nlauncher_dir=\"$(dirname \"$(readlink -f \"$0\")\")\"\nexec \"${launcher_dir}/ChatGPT\" \"$@\"\n",
    );
    let official_entry = home.mkdir("official/bin").join("chatgpt");
    symlink(&codex_launcher, &official_entry).unwrap();
    assert_eq!(resolve_linux_wrapper_targets(&official_entry), vec![fs::canonicalize(&official_gui).unwrap()]);
    assert_eq!(read_linux_codex_desktop_version(&official_entry), Some("26.1123.101703".into()));

    // 3. Desktop entry & AppImage matchers reject browser webapps and codex-cli.
    for (file, body, expected) in [
        ("chatgpt.desktop", "[Desktop Entry]\nName=ChatGPT\nExec=chatgpt %U\n", true),
        ("chatgpt.desktop", "[Desktop Entry]\nName=ChatGPT\nExec=chromium --app=https://chatgpt.com\n", false),
        ("chatgpt.desktop", "[Desktop Entry]\nName=ChatGPT\nExec=omarchy-launch-webapp https://chatgpt.com\n", false),
        ("codex-cli.desktop", "[Desktop Entry]\nName=Codex CLI\nExec=codex\n", false),
    ] {
        assert_eq!(is_codex_desktop_linux_entry(Path::new(file), body), expected, "{file}: {body}");
    }
    for (name, expected) in [("Codex-Desktop-26.1123.101703.AppImage", true), ("codex-cli-1.0.0.AppImage", false)] {
        assert_eq!(is_codex_desktop_appimage(Path::new(name)), expected, "{name}");
    }

    // 4. System-Electron wrapper referencing a direct app.asar reads metadata version cleanly.
    let claude_asar = home.join("usr/lib/claude-desktop/app.asar");
    write_minimal_asar(&claude_asar, br#"{"name":"claude-desktop","version":"0.14.2"}"#);
    let claude_wrapper = home.write("usr/bin/claude-desktop", format!("#!/bin/sh\nexec /usr/bin/electron34 \"{}\" \"$@\"\n", claude_asar.display()));
    assert_eq!(read_linux_desktop_metadata_version(&claude_wrapper, &["claude"], &[]), Some("0.14.2".into()));
}

#[test]
fn claude_code_keeps_using_the_path_that_owns_active_state() {
    let home = TestHome::new("claude-path-state");
    home.write(".claude/settings.json", b"{}\n");
    let legacy = home.write(".claude/claude.json", b"{}\n");
    write_file(agent_state_path(std::slice::from_ref(&legacy)).unwrap(), b"{}\n");
    assert_eq!(agent_config_paths(AgentClient::ClaudeCode, &home), vec![legacy]);
}
