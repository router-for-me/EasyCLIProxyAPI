use super::support::*;
use super::*;

struct TempHome(PathBuf);
impl TempHome {
    fn new(name: &str) -> Self { Self(agent_test_home(name)) }
    fn config_path(&self) -> PathBuf { self.0.join("config.toml") }
}
impl Drop for TempHome {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn write_and_read(config: &GuiConfigFile, path: &Path) -> String {
    write_gui_config_to_path(config, path).unwrap();
    fs::read_to_string(path).unwrap()
}

#[test]
fn image_generation_preference_round_trips_without_leaking_into_kernel_yaml() {
    let home = TempHome::new("image-generation-preference");
    let path = home.config_path();
    let mut config: GuiConfigFile = toml::from_str("").unwrap();
    assert!(!config.image_generation_user_selected);
    assert!(!write_and_read(&config, &path).contains("image-generation-user-selected"));

    config.image_generation_user_selected = true;
    let content = write_and_read(&config, &path);
    assert!(content.contains("image-generation-user-selected = true"));
    let restored: GuiConfigFile = toml::from_str(&content).unwrap();
    assert!(restored.image_generation_user_selected);
    let template = "config-version: 8\nmultimedia: {disable-image-generation: false}\napi-keys: {codex: [{keys: [{api-key: test-key}]}]}\n";
    let merged = merge_core_config_yaml(template, Some(template), &restored).unwrap();
    let document: serde_norway::Value = serde_norway::from_str(&merged).unwrap();
    assert_eq!(document["multimedia"]["disable-image-generation"], false);
    assert!(!merged.contains("image-generation-user-selected"));

    config.image_generation_user_selected = false;
    assert!(!write_and_read(&config, &path).contains("image-generation-user-selected"));
}

#[test]
fn usage_statistics_opt_out_is_removed_when_reenabled() {
    let home = TempHome::new("usage-opt-out");
    let path = home.config_path();
    let mut config = GuiConfigFile { usage_statistics_disabled: Some(true), ..Default::default() };
    let content = write_and_read(&config, &path);
    assert!(content.contains("usage_statistics_disabled = true"));
    assert_eq!(toml::from_str::<GuiConfigFile>(&content).unwrap().usage_statistics_disabled, Some(true));
    config.usage_statistics_disabled = None;
    assert!(!write_and_read(&config, &path).contains("usage_statistics_disabled"));
}

#[test]
fn usage_statistics_startup_repairs_stale_values_unless_explicitly_disabled() {
    for preference in ["", "usage_statistics_disabled = false\n", "usage_statistics_disabled = true\n"] {
        let config: GuiConfigFile = toml::from_str(&format!("usage-statistics-enabled = false\n{preference}")).unwrap();
        for template in ["usage-statistics-enabled: false\n", "config-version: 8\nobservability: {usage: {usage-statistics-enabled: false}}\n"] {
            for current in [None, Some("usage-statistics-enabled: false\n"), Some(template)] {
                let merged = merge_core_config_yaml(template, current, &config).unwrap();
                let settings = core_config_settings_from_value(&serde_norway::from_str(&merged).unwrap()).unwrap();
                assert_eq!(settings.usage_statistics_enabled, config.usage_statistics_disabled != Some(true));
                assert!(!merged.contains("usage_statistics_disabled"));
            }
        }
    }
}

#[test]
fn gui_field_edit_preserves_comments_and_unknown_configuration() {
    let home = TempHome::new("gui-field-edit");
    let path = home.config_path();
    fs::write(
        &path,
        "# keep this comment\ncustom-option = \"keep\"\ncodex-session-repair-on-launch = true\nclaude-code-working-directory = \"legacy\"\nclaude-code-working-directory-prompt-disabled = true\nport = 7000\n\n[third-party]\nenabled = true\n",
    )
    .unwrap();
    let config = GuiConfigFile {
        port: 9527, host: "0.0.0.0".into(), allow_lan: true, silent_start: true,
        auth_dir: path_to_string(&home.0.join("custom-auth")), management_secret_key: "custom-secret".into(),
        usage_statistics_enabled: false, disable_cooling: true,
        download_source: VersionDownloadSource::Gitcode, prefer_gitcode_downloads: true,
        ..Default::default()
    };
    let content = write_and_read(&config, &path);
    for expected in [
        "# keep this comment", "custom-option = \"keep\"", "[third-party]", "port = 9527",
        "host = \"0.0.0.0\"", "silent-start = true", "management-secret-key = \"custom-secret\"",
        "usage-statistics-enabled = false", "disable-cooling = true",
        "download-source = \"gitcode\"", "prefer-gitcode-downloads = true",
    ] {
        assert!(content.contains(expected), "{expected}");
    }
    for removed in ["codex-session-repair-on-launch", "claude-code-working-directory"] {
        assert!(!content.contains(removed), "{removed}");
    }
}

#[test]
fn app_update_channel_round_trips_through_gui_config_writes() {
    let home = TempHome::new("app-version-channel");
    let path = home.config_path();
    let mut config = GuiConfigFile::default();
    for channel in ["stable", "preview", "preview-20261103-1929", "stable"] {
        config.update_channel = channel.into();
        let loaded: GuiConfigFile = toml::from_str(&write_and_read(&config, &path)).unwrap();
        assert_eq!(loaded.update_channel, channel);
    }
}

#[test]
fn software_write_hash_suppresses_only_the_matching_file_content() {
    let home = TempHome::new("write-hash");
    let path = home.config_path();
    write_bytes_directly(&path, b"port = 8317\n").unwrap();
    assert!(consume_software_write(&path) && !consume_software_write(&path));
    write_bytes_directly(&path, b"port = 8317\n").unwrap();
    fs::write(&path, b"port = 9000\n").unwrap();
    assert!(!consume_software_write(&path));
    fs::write(&path, b"port = 8317\n").unwrap();
    assert!(!consume_software_write(&path));
}

#[test]
fn gui_config_defaults_are_stable() {
    let config = GuiConfigFile::default();
    let content = toml::to_string_pretty(&config).unwrap();
    let secret = format!("management-secret-key = \"{LEGACY_DEFAULT_MANAGEMENT_SECRET_KEY}\"");
    for expected in [
        "port = 8317", "allow-lan = false", "run-on-startup = false", "start-core-on-launch = true",
        "silent-start = false", "close-behavior = \"ask\"", "default-terminal = \"auto\"",
        "window-width = 1280", "window-height = 800", "auth-dir = \"../oauth\"", "[[api-keys]]",
        "key = \"123456\"", "remark = \"Default key\"", secret.as_str(), "plugins-enabled = true",
        "routing-strategy = \"round-robin\"", "download-source = \"github\"",
        "prefer-gitcode-downloads = false", "request-retry = 3", "max-retry-credentials = 0",
        "max-retry-interval = 30", "transient-error-cooldown-seconds = -1", "streaming-bootstrap-retries = 0",
    ] {
        assert!(content.contains(expected), "{expected}");
    }
    assert_eq!(config.default_terminal, DEFAULT_AGENT_TERMINAL);
    assert_eq!(config.transient_error_cooldown_seconds, DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS);
}

#[test]
fn gui_window_size_round_trips_through_portable_config() {
    let config = GuiConfigFile { window_width: Some(1440), window_height: Some(900), ..Default::default() };
    let content = toml::to_string_pretty(&config).unwrap();
    let restored: GuiConfigFile = toml::from_str(&content).unwrap();
    assert!(content.contains("window-width = 1440") && content.contains("window-height = 900"));
    assert_eq!(configured_window_size(&restored), Some(SavedWindowSize { width: 1440, height: 900 }));
}

#[test]
fn silent_start_defaults_off_and_requires_tray_support() {
    let legacy: GuiConfigFile = toml::from_str("port = 8317\n").unwrap();
    assert!(legacy.start_core_on_launch && !legacy.silent_start && !should_start_hidden(&legacy));
    let enabled = GuiConfigFile { silent_start: true, ..Default::default() };
    let desktop = cfg!(any(target_os = "linux", target_os = "macos", target_os = "windows"));
    assert_eq!(should_start_hidden_for_launch(&enabled, true), desktop);
    assert_eq!(
        should_start_hidden_for_launch(&enabled, false),
        desktop && !cfg!(target_os = "linux"),
        "on Linux a launch from the app menu or a shortcut must show the window"
    );
    assert!(!should_start_hidden_for_launch(&legacy, true));
}

#[test]
fn gui_window_position_round_trips_and_can_be_cleared_in_portable_config() {
    let home = TempHome::new("window-position");
    let path = home.config_path();
    fs::write(&path, "# retained\ncustom-option = 'keep'\n").unwrap();
    let mut config = GuiConfigFile { window_x: Some(-1800), window_y: Some(120), ..Default::default() };
    let content = write_and_read(&config, &path);
    for expected in ["window-x = -1800", "window-y = 120", "# retained", "custom-option = 'keep'"] {
        assert!(content.contains(expected), "{expected}");
    }
    let restored: GuiConfigFile = toml::from_str(&content).unwrap();
    assert_eq!((restored.window_x, restored.window_y), (Some(-1800), Some(120)));
    (config.window_x, config.window_y) = (None, None);
    let cleared = write_and_read(&config, &path);
    assert!(!cleared.contains("window-x") && !cleared.contains("window-y"));
}

#[test]
fn gui_window_position_is_optional_and_requires_both_coordinates() {
    let mut config: GuiConfigFile = toml::from_str("port = 8317\n").unwrap();
    assert_eq!((config.window_x, config.window_y), (None, None));
    for (x, y) in [(Some(0), None), (None, Some(-100))] {
        (config.window_x, config.window_y) = (x, y);
        assert!(sanitize_gui_config(&mut config).unwrap());
        assert_eq!((config.window_x, config.window_y), (None, None));
    }
    (config.window_x, config.window_y) = (Some(0), Some(0));
    assert_eq!((config.window_x, config.window_y), (Some(0), Some(0)));
}

#[test]
fn core_start_on_launch_defaults_on_and_can_be_disabled() {
    let legacy: GuiConfigFile = toml::from_str("port = 8317\n").unwrap();
    assert!(should_start_core_on_launch(&legacy));
    let disabled = GuiConfigFile { start_core_on_launch: false, run_on_startup: false, ..Default::default() };
    assert!(!should_start_core_on_launch(&disabled));
}

#[test]
fn core_start_on_launch_restores_previous_running_state() {
    for start_core_on_launch in [false, true] {
        for run_on_startup in [false, true] {
            let config = GuiConfigFile { start_core_on_launch, run_on_startup, ..Default::default() };
            assert_eq!(should_start_core_on_launch(&config), start_core_on_launch || run_on_startup);
        }
    }
}

#[test]
fn gui_window_size_is_clamped_and_requires_both_dimensions() {
    let mut config = GuiConfigFile { window_width: Some(320), window_height: Some(30_000), ..Default::default() };
    assert!(sanitize_gui_config(&mut config).unwrap());
    assert_eq!((config.window_width, config.window_height), (Some(MIN_MAIN_WINDOW_WIDTH), Some(MAX_SAVED_WINDOW_DIMENSION)));
    config.window_height = None;
    assert!(sanitize_gui_config(&mut config).unwrap());
    assert_eq!((config.window_width, config.window_height), (None, None));
}

#[test]
fn legacy_default_window_size_migrates_to_current_default() {
    let mut config = GuiConfigFile {
        window_width: Some(LEGACY_DEFAULT_MAIN_WINDOW_WIDTH),
        window_height: Some(LEGACY_DEFAULT_MAIN_WINDOW_HEIGHT),
        ..Default::default()
    };
    assert!(sanitize_gui_config(&mut config).unwrap());
    assert_eq!((config.window_width, config.window_height), (Some(DEFAULT_MAIN_WINDOW_WIDTH), Some(DEFAULT_MAIN_WINDOW_HEIGHT)));
}
