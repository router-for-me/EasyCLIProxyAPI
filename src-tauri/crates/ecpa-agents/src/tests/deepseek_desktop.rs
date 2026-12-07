#[cfg(any(target_os = "windows", target_os = "macos"))]
use super::support::*;
use super::*;

#[test]
fn deepseek_desktop_launch_targets_are_independent_of_cli_and_version() {
    let client = AgentClient::DeepSeekHarness;
    assert!(agent_installation_detected(client, None, false, true));
    let desktop = agent_launch_targets(client, None, None, true);
    assert_eq!(desktop.len(), 1);
    assert_eq!(desktop[0].id, "app");
    let both: Vec<_> = agent_launch_targets(client, Some(Path::new("dsh")), None, true)
        .into_iter().map(|target| target.id).collect();
    assert_eq!(both, ["cli", "app"]);
    // An installed profile alone must not create a Desktop launch target.
    assert!(agent_launch_targets(client, None, Some("0.2.0"), false).is_empty());
    assert!(!agent_installation_detected(client, None, false, false));
}

#[cfg(target_os = "windows")]
#[test]
fn deepseek_desktop_windows_finds_custom_and_default_installations() {
    let home = TestHome::new("deepseek-desktop-discovery");
    let local = home.join("local");
    let custom = home.write("custom/DeepSeek Harness.exe", b"");
    let custom_dir = custom.parent().unwrap();
    for (kind, value) in [
        ("directory", path_to_string(custom_dir)),
        ("icon", format!("\"{}\",0", path_to_string(&custom))),
        ("uninstaller", format!("\"{}\" /S", path_to_string(&custom_dir.join("Uninstall DeepSeek Harness.exe")))),
    ] {
        let entries = [WindowsZcodeRegistration { kind, value }];
        assert_eq!(find_windows_deepseek_harness_desktop(&local, &[], &entries), Some(custom.clone()));
    }
    fs::remove_file(&custom).unwrap();
    let stale = [WindowsZcodeRegistration { kind: "executable", value: path_to_string(&custom) }];
    assert_eq!(find_windows_deepseek_harness_desktop(&local, &[], &stale), None);
    let default = home.write("local/Programs/DeepSeek Harness/DeepSeek Harness.exe", b"");
    assert_eq!(find_windows_deepseek_harness_desktop(&local, &[], &stale), Some(default));
}

#[cfg(target_os = "windows")]
#[test]
fn deepseek_desktop_windows_registration_name_is_specific() {
    for (name, expected) in [
        ("DeepSeek Harness", true), ("DeepSeek Harness 0.2.0-rc.2", true), ("deepseek harness (user)", true),
        ("DeepSeek", false), ("DeepSeek HarnessHelper", false), ("Other DeepSeek Harness", false),
    ] {
        assert_eq!(windows_display_name_matches_deepseek_harness(name), expected, "{name}");
    }
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "Requires DeepSeek Harness Desktop installed on the host"]
fn deepseek_desktop_installed_host_probe() {
    let regs = collect_windows_desktop_registrations("DeepSeek Harness.exe", windows_display_name_matches_deepseek_harness);
    let local = PathBuf::from(env::var_os("LOCALAPPDATA").unwrap());
    let app = find_windows_deepseek_harness_desktop(&local, &[], &regs).expect("installed Desktop should be detected");
    let version = read_deepseek_harness_desktop_version(&app).expect("Desktop version");
    println!("DeepSeek Harness Desktop: {} ({version})", app.display());
}

#[cfg(target_os = "macos")]
#[test]
fn deepseek_desktop_macos_finds_default_and_user_installations() {
    let home = TestHome::new("deepseek-desktop-macos");
    let roots = [home.join("Applications"), home.join("user/Applications")];
    assert_eq!(find_macos_deepseek_harness_desktop_in_roots(&roots), None);
    let user_app = home.mkdir("user/Applications/DeepSeek Harness.app");
    assert_eq!(find_macos_deepseek_harness_desktop_in_roots(&roots), Some(user_app));
    let system_app = home.mkdir("Applications/DeepSeek Harness.app");
    assert_eq!(find_macos_deepseek_harness_desktop_in_roots(&roots), Some(system_app));
}

#[cfg(target_os = "macos")]
#[test]
fn deepseek_harness_managed_executable_finds_bundled_and_home_cli() {
    let home = TestHome::new("deepseek-cli-macos");
    let app_roots = [home.join("Applications")];
    let user_dsh = home.write_exec(".dsh/bin/dsh", "#!/bin/sh\n");
    assert_eq!(find_deepseek_harness_managed_executable_in_roots(&home, &app_roots), Some(user_dsh.clone()));
    let bundled = home.write_exec("Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh", "#!/bin/sh\n");
    fs::remove_file(&user_dsh).unwrap();
    assert_eq!(find_deepseek_harness_managed_executable_in_roots(&home, &app_roots), Some(bundled));
}

#[cfg(target_os = "macos")]
#[test]
fn deepseek_desktop_macos_host_app_is_detected() {
    let app = Path::new("/Applications/DeepSeek Harness.app");
    if !app.is_dir() {
        return;
    }
    let home = TestHome::new("deepseek-desktop-macos-host");
    assert_eq!(find_deepseek_harness_desktop_application(&home), Some(app.to_path_buf()));
    assert!(read_deepseek_harness_desktop_version(app).is_some());
    assert!(find_deepseek_harness_executable(&home).is_some());
}
