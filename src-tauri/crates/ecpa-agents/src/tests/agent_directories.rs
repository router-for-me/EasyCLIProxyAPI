use super::support::*;
use super::*;

fn dir_map<V: Into<String>>(entries: impl IntoIterator<Item = (&'static str, V)>) -> AgentConfigDirectories {
    entries.into_iter().map(|(k, v)| (k.into(), v.into())).collect()
}

#[test]
fn custom_directories_resolve_files_and_restore_defaults_for_every_client() {
    let home = TestHome::new("custom-directories");
    for client in [
        AgentClient::ClaudeCode, AgentClient::ClaudeDesktop, AgentClient::Codex,
        AgentClient::OpenCode, AgentClient::OpenClaw, AgentClient::Hermes,
        AgentClient::DeepSeekHarness, AgentClient::WorkBuddy, AgentClient::AntigravityCli,
        AgentClient::CopilotCli, AgentClient::VscodeCopilot, AgentClient::ZCode,
        AgentClient::KimiCode, AgentClient::GrokBuild, AgentClient::Omp,
    ] {
        let original = agent_config_paths(client, &home);
        let dir = home.join("custom").join(client.id());
        AGENT_CONFIG_DIRECTORIES.sync_scope(dir_map([(client.id(), path_to_string(&dir))]), || {
            let paths = agent_config_paths(client, &home);
            assert!(!paths.is_empty() && paths.iter().all(|p| p.starts_with(&dir)), "{}: {paths:?}", client.id());
            if client.supported_platform() {
                assert!(config_paths(client.id(), &home).unwrap().iter().all(|p| p.starts_with(&dir)));
            }
        });
        assert_eq!(agent_config_paths(client, &home), original);
    }
    let pi_dir = home.join("pi-custom");
    AGENT_CONFIG_DIRECTORIES.sync_scope(dir_map([("pi", path_to_string(&pi_dir))]), || {
        assert_eq!(pi_provider_config_path(&home), pi_dir.join(PI_AGENT_CONFIG_FILE));
        assert_eq!(pi_provider_settings_path(&home), pi_dir.join(PI_AGENT_SETTINGS_FILE));
        assert!(pi_provider_models_cache_path(&home).starts_with(&pi_dir));
    });
}

#[test]
fn custom_directory_preserves_legacy_and_jsonc_selection() {
    let home = TestHome::new("custom-directory-formats");
    let dir = home.mkdir("custom");
    home.write("custom/claude.json", "{}");
    home.write("custom/opencode.jsonc", "{ /* keep */ }");
    let dirs = dir_map([("claude-code", path_to_string(&dir)), ("opencode", path_to_string(&dir))]);
    AGENT_CONFIG_DIRECTORIES.sync_scope(dirs, || {
        assert_eq!(agent_config_paths(AgentClient::ClaudeCode, &home), vec![dir.join("claude.json")]);
        assert_eq!(opencode_config_path(&home), dir.join("opencode.jsonc"));
    });
}

#[test]
fn custom_directory_apply_backup_and_clear_leave_host_configuration_untouched() {
    let home = TestHome::new("custom-directory-transaction");
    let original = r#"{"env":{"KEEP":"yes"},"permissions":{"allow":[]}}"#;
    let custom_path = home.write("wsl-home/.claude/settings.json", original);
    let host_path = home.write(".claude/settings.json", "host configuration");
    let models = test_agent_models(&["test-model"]);
    let dirs = dir_map([("claude-code", path_to_string(custom_path.parent().unwrap()))]);
    AGENT_CONFIG_DIRECTORIES.sync_scope(dirs, || {
        let backup = create_backup("claude-code", &home).unwrap();
        apply_agent_configuration(AgentClient::ClaudeCode, &home, 8317, "test-key", "test-model", &models, None).unwrap();
        let rendered = read_text(&custom_path);
        assert!(rendered.contains("test-key") && rendered.contains("KEEP"));
        test_restore_backup(AgentClient::ClaudeCode, &home, &backup.id);
        assert_eq!(read_json(&custom_path), parse_json(original));
        apply_agent_configuration(AgentClient::ClaudeCode, &home, 8317, "test-key", "test-model", &models, None).unwrap();
        create_backup("claude-code", &home).unwrap();
        assert!(test_backup_count(AgentClient::ClaudeCode, &home) > 0);
        clear_agent_managed_configuration(AgentClient::ClaudeCode, &home, 8317).unwrap();
        assert_eq!(read_json(&custom_path), parse_json(original));
    });
    assert_eq!(read_text(host_path), "host configuration");
}

#[test]
fn directory_validation_rejects_relative_parent_and_file_paths() {
    let home = TestHome::new("directory-validation");
    let file = home.write("file", "{}");
    for path in ["relative".into(), path_to_string(&home.join("../escape")), path_to_string(&file)] {
        assert!(validate_agent_config_directories(Some(dir_map([("codex", path)]))).is_err());
    }
    let valid = validate_agent_config_directories(Some(dir_map([
        ("codex", format!(" {} ", home.display())),
        ("pi", " ".into()),
    ]))).unwrap();
    assert_eq!(valid.len(), 1);
    assert_eq!(valid["codex"], path_to_string(&home));
}

#[tokio::test]
async fn directory_overrides_are_isolated_between_concurrent_requests() {
    tokio::join!(
        AGENT_CONFIG_DIRECTORIES.scope(dir_map([("codex", "first")]), async {
            tokio::task::yield_now().await;
            assert_eq!(agent_config_directory("codex"), Some(PathBuf::from("first")));
        }),
        AGENT_CONFIG_DIRECTORIES.scope(dir_map([("codex", "second")]), async {
            tokio::task::yield_now().await;
            assert_eq!(agent_config_directory("codex"), Some(PathBuf::from("second")));
        }),
    );
    assert_eq!(agent_config_directory("codex"), None);
}

#[test]
fn wsl_unc_detection_matches_only_wsl_servers() {
    for (path, expected) in [
        (r"\\wsl$\Ubuntu\home\user\.claude", true), (r"\\WSL.LOCALHOST\Debian\home\user", true),
        (r"\\?\UNC\wsl$\Ubuntu\home\user", true), ("//wsl.localhost/Ubuntu/home/user", true),
        (r"C:\Users\user", false), (r"\\server\share", false),
        (r"\\wsl$.example\share", false), (r"\\wsl$\", false), ("/home/user", false),
    ] {
        assert_eq!(is_wsl_path(Path::new(path)), expected, "{path}");
    }
}

#[test]
fn atomic_configuration_write_replaces_existing_contents() {
    let home = TestHome::new("directory-atomic-write");
    let path = home.join("custom/settings.json");
    write_bytes_atomically(&path, b"old").unwrap();
    write_bytes_atomically(&path, b"new").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
#[ignore = "Requires a writable WSL UNC directory in ECPA_TEST_WSL_CONFIG_ROOT"]
fn atomic_configuration_write_replaces_existing_wsl_unc_file() {
    let root = PathBuf::from(env::var_os("ECPA_TEST_WSL_CONFIG_ROOT").unwrap());
    assert!(is_wsl_path(&root));
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = root.join(format!("ecpa-write-test-{}-{unique}", std::process::id()));
    let path = dir.join("settings.json");
    write_bytes_atomically(&path, b"old").unwrap();
    write_bytes_atomically(&path, b"new").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"new");
    fs::remove_dir_all(dir).unwrap();
}
