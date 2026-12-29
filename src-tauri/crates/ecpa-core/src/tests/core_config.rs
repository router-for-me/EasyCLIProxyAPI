use super::support::*;
use super::*;
use serde_norway::Value as Yaml;

const SAMPLE_BCRYPT: &str = "$2a$10$abcdefghijklmnopqrstuuuuuuuuuuuuuuuuuuuuuuuuuuuuu";

struct TestDir(PathBuf);
impl TestDir {
    fn new(name: &str) -> Self { Self(agent_test_home(name)) }
    fn join(&self, p: impl AsRef<Path>) -> PathBuf { self.0.join(p) }
    fn core_dirs(&self) -> (PathBuf, PathBuf) { (self.join("cpa-core"), self.join(OAUTH_DIR_NAME)) }
}
impl Drop for TestDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn parse_yaml(s: &str) -> Yaml {
    serde_norway::from_str(s).unwrap_or_else(|e| panic!("invalid YAML: {e}\n{s}"))
}
fn parse_settings(s: &str) -> CoreConfigSettings {
    core_config_settings_from_value(&parse_yaml(s)).unwrap()
}
fn write_file(path: &Path, data: impl AsRef<[u8]>) {
    if let Some(p) = path.parent() { fs::create_dir_all(p).unwrap(); }
    fs::write(path, data).unwrap();
}
fn gui_with_auth_dir(auth_dir: impl Into<String>) -> GuiConfigFile {
    GuiConfigFile { auth_dir: auth_dir.into(), ..GuiConfigFile::default() }
}
fn assert_contains_all(haystack: &str, needles: &[&str]) {
    for n in needles { assert!(haystack.contains(n), "missing {n:?} in:\n{haystack}"); }
}

#[test]
fn usage_queue_defaults_to_one_hour_and_preserves_saved_retention() {
    for (input, expected) in [("", 3600), ("redis-usage-queue-retention-seconds = 60", 60),
        ("redis-usage-queue-retention-seconds = 600", 600)] {
        let config: GuiConfigFile = toml::from_str(input).unwrap();
        let merged = merge_core_config_yaml(
            "config-version: 8\nobservability:\n  usage:\n    redis-usage-queue-retention-seconds: 60\n",
            None, &config,
        ).unwrap();
        assert_eq!(parse_yaml(&merged)["observability"]["usage"]["redis-usage-queue-retention-seconds"], Yaml::from(expected));
    }
}

#[test]
fn plugins_default_to_enabled_and_preserve_explicit_disable() {
    for (input, enabled) in [("", true), ("plugins-enabled = true", true), ("plugins-enabled = false", false)] {
        let config: GuiConfigFile = toml::from_str(input).unwrap();
        assert_eq!(config.plugins_enabled, enabled);
        let merged = merge_core_config_yaml("plugins:\n  enabled: false\n", None, &config).unwrap();
        assert_eq!(parse_yaml(&merged)["plugins"]["enabled"].as_bool(), Some(enabled));
    }
    for (input, enabled) in [("{}", true), ("plugins: {}", true), ("plugins: {enabled: true}", true), ("plugins: {enabled: false}", false)] {
        assert_eq!(parse_settings(input).plugins_enabled, enabled);
    }
}

#[test]
fn legacy_string_api_keys_keep_custom_keys_without_special_protection() {
    let legacy = "port = 8317\nallow-lan = false\nrun-on-startup = false\nauth-dir = \"/tmp/oauth\"\napi-keys = [\"123456\", \"custom-key\"]\nmanagement-secret-key = \"123456\"\nplugins-enabled = false\nrouting-strategy = \"round-robin\"\n";
    let mut config: GuiConfigFile = toml::from_str(legacy).unwrap();
    assert!(!sanitize_gui_config(&mut config).unwrap());
    assert_eq!(gui_api_key_values(&config.api_keys), vec!["123456", "custom-key"]);
    assert!(config.api_keys.iter().all(|e| e.remark.is_empty()));
    let serialized = toml::to_string_pretty(&config).unwrap();
    assert!(serialized.contains("[[api-keys]]"));
    assert_eq!(toml::from_str::<GuiConfigFile>(&serialized).unwrap().api_keys, config.api_keys);
}

#[test]
fn api_key_remarks_follow_matching_core_keys() {
    let existing = vec![default_api_key_entry(), GuiApiKeyEntry { key: "custom-key".into(), remark: "Development environment".into() }];
    let merged = merge_core_api_keys_with_gui_metadata(&existing, &["custom-key".into(), "new-key".into()], None);
    assert_eq!(gui_api_key_values(&merged), vec!["custom-key", "new-key"]);
    assert_eq!((merged[0].remark.as_str(), merged[1].remark.as_str()), ("Development environment", ""));
}

#[test]
fn explicit_empty_api_key_list_stays_empty() {
    assert!(merge_core_api_keys_with_gui_metadata(&[default_api_key_entry()], &[], None).is_empty());
    let mut config = GuiConfigFile { api_keys: Vec::new(), ..GuiConfigFile::default() };
    sanitize_gui_config(&mut config).unwrap();
    assert!(config.api_keys.is_empty());
    assert!(toml::from_str::<GuiConfigFile>(&toml::to_string_pretty(&config).unwrap()).unwrap().api_keys.is_empty());
}

#[test]
fn fresh_config_keeps_initial_default_unless_core_has_real_keys() {
    assert!(!should_import_core_api_keys(false, &[]));
    assert!(should_import_core_api_keys(false, &["existing-key".into()]));
    assert!(should_import_core_api_keys(true, &[]));
}

#[test]
fn initial_default_api_key_can_be_edited_and_deleted() {
    let mut keys = vec![DEFAULT_API_KEY.to_string()];
    replace_core_api_key_value(&mut keys, DEFAULT_API_KEY, "custom-key".into()).unwrap();
    assert_eq!(keys, vec!["custom-key"]);
    remove_core_api_key_value(&mut keys, "custom-key").unwrap();
    assert!(keys.is_empty());
}

#[test]
fn core_config_view_exposes_api_key_metadata_for_the_webview() {
    let view = serde_json::to_value(CoreConfigView::from(&GuiConfigFile::default())).unwrap();
    assert_eq!(view["apiKeys"][0]["apiKey"], DEFAULT_API_KEY);
    assert_eq!(view["apiKeys"][0]["remark"], DEFAULT_API_KEY_INITIAL_REMARK);
    assert!(view["apiKeys"][0].get("builtIn").is_none() && view.get("managementSecretKey").is_none());
    for (k, v) in [
        ("managementSecretConfigured", serde_json::json!(true)),
        ("managementSecretIsLegacyDefault", serde_json::json!(true)),
        ("managementSecretReadable", serde_json::json!(true)),
        ("managementSecretMasked", serde_json::json!("12••••••56")),
        ("debug", serde_json::json!(false)),
        ("commercialMode", serde_json::json!(false)),
        ("loggingToFile", serde_json::json!(false)),
        ("logsMaxTotalSizeMb", serde_json::json!(0)),
        ("errorLogsMaxFiles", serde_json::json!(10)),
        ("usageStatisticsEnabled", serde_json::json!(true)),
        ("redisUsageQueueRetentionSeconds", serde_json::json!(3600)),
        ("requestLog", serde_json::json!(false)),
    ] {
        assert_eq!(view[k], v, "{k}");
    }
}

#[test]
fn fresh_config_generates_strong_unique_random_api_and_management_keys() {
    let (first, second) = (GuiConfigFile::fresh_with_random_secrets().unwrap(), GuiConfigFile::fresh_with_random_secrets().unwrap());
    assert_eq!((first.api_keys.len(), first.api_keys[0].key.len()), (1, 51));
    assert!(first.api_keys[0].key.starts_with("sk-") && first.api_keys[0].key != DEFAULT_API_KEY && first.api_keys[0].key != second.api_keys[0].key);
    assert_eq!(first.api_keys[0].remark, DEFAULT_API_KEY_INITIAL_REMARK);
    assert!(first.management_secret_key.starts_with("webui-") && first.management_secret_key.len() == 54);
    assert_ne!(first.management_secret_key, LEGACY_DEFAULT_MANAGEMENT_SECRET_KEY);
    assert_ne!(first.management_secret_key, second.management_secret_key);
    assert_ne!(first.management_secret_key, first.api_keys[0].key);
    let view = serde_json::to_value(CoreConfigView::from(&first)).unwrap();
    assert_eq!((&view["managementSecretConfigured"], &view["managementSecretIsLegacyDefault"], &view["managementSecretReadable"]), (&serde_json::json!(true), &serde_json::json!(false), &serde_json::json!(true)));
    assert!(view["managementSecretMasked"].as_str().unwrap().contains("••••••") && view.get("managementSecretKey").is_none());
}

#[test]
fn webui_management_secret_requires_a_non_empty_plaintext_value() {
    assert_eq!(normalize_management_secret_key("  new-webui-secret  ".into()).unwrap(), "new-webui-secret");
    assert_eq!(normalize_management_secret_key("  123456  ".into()).unwrap(), "123456");
    for bad in ["   ", SAMPLE_BCRYPT, "bad\nsecret"] {
        assert!(normalize_management_secret_key(bad.into()).is_err(), "{bad}");
    }
}

#[test]
fn management_secret_recovery_synchronizes_kernel_and_request_credentials() {
    let check_sync = |secret: &str| {
        let config = GuiConfigFile { management_secret_key: secret.into(), ..GuiConfigFile::default() };
        for (tpl, sec) in [("remote-management: {secret-key: stale}\n", "remote-management"), ("config-version: 8\nmanagement: {secret-key: stale}\n", "management")] {
            assert_eq!(parse_yaml(&apply_gui_managed_settings(tpl, &config).unwrap())[sec]["secret-key"], secret);
        }
        if !secret.is_empty() {
            assert_eq!(management_api::management_authorization(&config).unwrap(), format!("Bearer {secret}"));
        }
    };
    for (imp, saved, kern, exp) in [
        (SAMPLE_BCRYPT, Some("known-secret"), None, "known-secret"),
        ("", Some("known-secret"), None, "known-secret"),
        ("", Some(""), None, ""),
        ("", Some(""), Some(""), ""),
        ("", Some(""), Some("kernel-secret"), "kernel-secret"),
        ("new-secret", Some("old-secret"), Some(SAMPLE_BCRYPT), "new-secret"),
        ("123456", Some("123456"), None, "123456"),
    ] {
        let (rec, gen) = recover_management_secret(imp, saved, kern).unwrap();
        assert!(!gen && rec == exp);
        check_sync(&rec);
    }
    for (imp, saved, kern) in [("", None, None), (SAMPLE_BCRYPT, None, None), (SAMPLE_BCRYPT, Some(SAMPLE_BCRYPT), None), ("bad\nkey", None, None), ("", Some(""), Some(SAMPLE_BCRYPT))] {
        let (rec, gen) = recover_management_secret(imp, saved, kern).unwrap();
        assert!(gen && rec.starts_with("webui-") && rec.len() == 54 && rec != LEGACY_DEFAULT_MANAGEMENT_SECRET_KEY);
        check_sync(&rec);
    }
}

#[test]
fn management_secret_key_is_preserved_and_written_to_core() {
    let mut config = GuiConfigFile { management_secret_key: "old-management-secret".into(), ..GuiConfigFile::default() };
    assert!(!sanitize_gui_config(&mut config).unwrap());
    assert_eq!(config.management_secret_key, "old-management-secret");
    let merged = merge_core_config_yaml("remote-management:\n  secret-key: stale-secret\n", None, &config).unwrap();
    assert_eq!(parse_yaml(&merged)["remote-management"]["secret-key"], "old-management-secret");
}

#[test]
fn custom_auth_directory_is_preserved_and_written_to_core_config() {
    let mut config = gui_with_auth_dir("/tmp/user-selected-auth");
    assert!(validate_gui_config(&config).is_ok() && !sanitize_gui_config(&mut config).unwrap());
    assert_eq!(config.auth_dir, "/tmp/user-selected-auth");
    let merged = merge_core_config_yaml("auth-dir: ~/.cli-proxy-api\n", None, &config).unwrap();
    assert_eq!(parse_yaml(&merged)["auth-dir"], config.auth_dir);
}

#[test]
fn default_auth_directory_is_relative_and_legacy_absolute_value_is_migrated() {
    let root = TestDir::new("relative-default-auth-dir");
    assert_eq!(auth_dir_path_for_core(DEFAULT_AUTH_DIR, &root.join("cpa-core")).unwrap(), root.join(OAUTH_DIR_NAME));
    let mut config = GuiConfigFile { auth_dir: path_to_string(&fixed_oauth_dir().unwrap()), auth_dir_user_selected: false, ..GuiConfigFile::default() };
    assert!(sanitize_gui_config(&mut config).unwrap());
    assert_eq!(config.auth_dir, DEFAULT_AUTH_DIR);
}

#[test]
fn path_configuration_expands_auth_home() {
    let user_home = PathBuf::from(env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap());
    let root = TestDir::new("auth-home-path");
    assert_eq!(auth_dir_path_for_core("~/.cli-proxy-api", &root.join("cpa-core")).unwrap(), user_home.join(".cli-proxy-api"));
}

#[test]
fn path_configuration_uses_existing_core_logs() {
    let root = TestDir::new("existing-core-logs");
    let install_dir = root.join("cpa-core");
    let logs_dir = install_dir.join("logs");
    write_file(&logs_dir.join("main.log"), b"existing-log");
    assert_eq!(core_logs_dir_path_with_base(DEFAULT_AUTH_DIR, &install_dir, None).unwrap(), logs_dir);
    assert_eq!(fs::read(logs_dir.join("main.log")).unwrap(), b"existing-log");
    assert_eq!(fs::read_dir(&logs_dir).unwrap().count(), 1);
}

#[test]
fn path_configuration_respects_log_base_and_fallbacks() {
    let root = TestDir::new("core-log-base");
    let install_dir = root.join("cpa-core");
    fs::create_dir_all(&install_dir).unwrap();
    let fallback = root.join("oauth/logs");
    assert_eq!(core_logs_dir_path_with_base(DEFAULT_AUTH_DIR, &install_dir, None).unwrap(), fallback);
    write_file(&install_dir.join("logs"), b"not a directory");
    assert_eq!(core_logs_dir_path_with_base(DEFAULT_AUTH_DIR, &install_dir, None).unwrap(), fallback);
    fs::remove_file(install_dir.join("logs")).unwrap();
    fs::create_dir(install_dir.join("logs")).unwrap();
    for base in [" ../shared logs/./ ".to_string(), path_to_string(&root.join("shared logs"))] {
        assert_eq!(core_logs_dir_path_with_base(DEFAULT_AUTH_DIR, &install_dir, Some(&base)).unwrap(), root.join("shared logs/logs"));
    }
}

#[test]
fn path_configuration_normalizes_auth_paths_and_rejects_missing_home() {
    let root = TestDir::new("core-auth-normalization");
    let (install_dir, user_home) = (root.join("cpa-core"), root.join("home"));
    for auth_dir in ["~/.cli-proxy-api", r"~\.cli-proxy-api", ""] {
        assert_eq!(auth_dir_path_for_core_with_home(auth_dir, &install_dir, Some(&user_home)).unwrap(), user_home.join(".cli-proxy-api"));
    }
    assert_eq!(auth_dir_path_for_core_with_home("~", &install_dir, Some(&user_home)).unwrap(), user_home);
    assert_eq!(auth_dir_path_for_core("missing/../oauth/./", &install_dir).unwrap(), install_dir.join("oauth"));
    assert!(auth_dir_path_for_core_with_home("~/oauth", &install_dir, None).is_err());
}

#[test]
fn path_configuration_writes_effective_tls_fields_without_version_marker() {
    let settings = CoreTlsSettings { enabled: true, cert: "certs/new.crt".into(), key: "certs/new.key".into() };
    for input in [
        "server:\n  tls: {enable: true, cert: old.crt, key: old.key}\n",
        "server: {tls: {enable: false}}\n",
        "tls: {enable: false, cert: legacy.crt, key: legacy.key}\nserver: {tls: {enable: false}}\n",
    ] {
        let patched = patch_core_tls_settings_yaml(input, &settings).unwrap().unwrap();
        let doc = parse_yaml(&patched);
        let eff = core_tls_settings_from_value(&doc).unwrap();
        assert!(eff.enabled && eff.cert == settings.cert && eff.key == settings.key);
        if let Some(legacy) = doc.get("tls") { assert_eq!(legacy["cert"].as_str(), Some(settings.cert.as_str())); }
        assert!(patch_core_tls_settings_yaml(&patched, &settings).unwrap().is_none());
    }
}

#[test]
fn tls_patch_preserves_null_legacy_fields_with_v8_settings() {
    let settings = CoreTlsSettings { enabled: false, cert: "certs/new.crt".into(), key: "certs/new.key".into() };
    for marker in ["config-version: 8\n", ""] {
        let input = format!("{marker}tls: null\nserver:\n  tls:\n    enable: true\n    cert: old.crt\n    key: old.key\n");
        let patched = patch_core_tls_settings_yaml(&input, &settings).unwrap().expect("TLS settings should change");
        let doc = parse_yaml(&patched);
        assert_eq!(doc.get("tls"), Some(&Yaml::Null));
        let eff = core_tls_settings_from_value(&doc).unwrap();
        assert_eq!((eff.enabled, eff.cert, eff.key), (settings.enabled, settings.cert.clone(), settings.key.clone()));
        assert!(patch_core_tls_settings_yaml(&patched, &settings).unwrap().is_none());
    }
}

#[test]
fn path_configuration_writes_effective_logging_fields_without_version_marker() {
    let config = GuiConfigFile { logging_to_file: true, logs_max_total_size_mb: 123, ..GuiConfigFile::default() };
    let settings = CoreConfigSettings::from(&config);
    for input in [
        "observability:\n  logs: {logging-to-file: false, logs-max-total-size-mb: 0}\n",
        "logging-to-file: false\nobservability:\n  logs: {logging-to-file: false}\n",
    ] {
        for patched in [
            apply_gui_managed_settings(input, &config).unwrap(),
            patch_core_yaml_document(input, |d| apply_core_logging_settings(d, &settings)).unwrap().unwrap(),
        ] {
            let doc = parse_yaml(&patched);
            let eff = core_config_settings_from_value(&doc).unwrap();
            assert!(eff.logging_to_file && eff.logs_max_total_size_mb == 123);
            if let Some(legacy) = doc.get("logging-to-file") { assert_eq!(legacy.as_bool(), Some(true)); }
        }
    }
}

#[test]
fn relative_oauth_dir_recovers_existing_persistent_credentials() {
    let root = TestDir::new("relative-oauth-dir");
    let (install_dir, persistent) = root.core_dirs();
    let misplaced = install_dir.join(OAUTH_DIR_NAME);
    write_file(&persistent.join("account.json"), b"existing-credential");
    write_file(&misplaced.join("core-start-output.log"), b"log");
    let mut config = gui_with_auth_dir(OAUTH_DIR_NAME);
    assert!(recover_relative_oauth_dir(&mut config, &install_dir, &persistent).unwrap());
    assert_eq!(config.auth_dir, DEFAULT_AUTH_DIR);
    assert_eq!(auth_dir_path_for_core(&config.auth_dir, &install_dir).unwrap(), persistent);
    assert_eq!(fs::read(persistent.join("account.json")).unwrap(), b"existing-credential");
    assert!(!misplaced.join("account.json").exists());
}

#[test]
fn oauth_recovery_accepts_equivalent_directory_paths() {
    let root = TestDir::new("oauth-equivalent-paths");
    let (install_dir, persistent) = root.core_dirs();
    write_file(&persistent.join("account.json"), b"credential");
    for auth_dir in [
        "./oauth".into(), "oauth/./".into(), "../cpa-core/oauth".into(), path_to_string(&install_dir.join(OAUTH_DIR_NAME)),
        #[cfg(windows)] r".\oauth".into(),
        #[cfg(windows)] r"..\cpa-core\oauth".into(),
    ] {
        let mut config = gui_with_auth_dir(auth_dir.clone());
        assert!(recover_relative_oauth_dir(&mut config, &install_dir, &persistent).unwrap(), "failed for {auth_dir}");
        assert_eq!(config.auth_dir, DEFAULT_AUTH_DIR);
    }
}

#[test]
fn oauth_recovery_preserves_credentials_behind_parent_components() {
    let root = TestDir::new("oauth-parent-components");
    let (install_dir, persistent) = root.core_dirs();
    let active = install_dir.join(OAUTH_DIR_NAME);
    write_file(&active.join("current.json"), b"current-credential");
    write_file(&persistent.join("old.json"), b"old-credential");
    for auth_dir in [
        "missing/../oauth".into(), path_to_string(&install_dir.join("missing/../oauth")),
        #[cfg(windows)] r"missing\..\oauth".into(),
    ] {
        #[cfg(unix)]
        assert_eq!(fs::read_dir(install_dir.join(&auth_dir)).unwrap_err().kind(), io::ErrorKind::NotFound);
        let mut config = gui_with_auth_dir(auth_dir.clone());
        assert!(!migrate_auth_dir_at(&mut config, &install_dir, &persistent).unwrap());
        assert_eq!(config.auth_dir, auth_dir);
    }
    assert_eq!(fs::read(active.join("current.json")).unwrap(), b"current-credential");
    assert_eq!(fs::read(persistent.join("old.json")).unwrap(), b"old-credential");
    assert!(!install_dir.join("missing").exists());
}

#[test]
fn oauth_directory_write_updates_the_effective_v8_field_without_version_marker() {
    for input in ["oauth: {auth-dir: oauth}\n", "auth-dir: ../oauth\noauth: {auth-dir: oauth}\n"] {
        let updated = apply_gui_managed_settings(input, &GuiConfigFile::default()).unwrap();
        assert_eq!(parse_settings(&updated).auth_dir, DEFAULT_AUTH_DIR);
    }
}

#[test]
fn oauth_recovery_survives_config_reload_and_v8_upgrade() {
    for input in [
        "auth-dir: oauth\n",
        "config-version: 8\noauth:\n  auth-dir: oauth\n",
        "oauth:\n  auth-dir: ./oauth\n",
        "auth-dir: ../oauth\noauth: {auth-dir: oauth}\n",
    ] {
        let root = TestDir::new("oauth-recovery-reload");
        let (install_dir, persistent) = root.core_dirs();
        let (core_path, gui_path, cred_path) = (install_dir.join(CORE_CONFIG_FILE), root.join(GUI_CONFIG_FILE), persistent.join("account.json"));
        write_file(&cred_path, b"existing-credential");
        write_file(&core_path, format!("# user comment\n{input}"));
        let mut config = gui_with_auth_dir(parse_settings(input).auth_dir);
        write_gui_config_to_path(&config, &gui_path).unwrap();

        assert!(sanitize_gui_config_at(&mut config, &install_dir, &persistent).unwrap());
        let patched = fs::read_to_string(&core_path).unwrap();
        assert!(patched.contains("# user comment"));
        let doc = parse_yaml(&patched);
        assert_eq!(core_config_settings_from_value(&doc).unwrap().auth_dir, DEFAULT_AUTH_DIR);
        if let Some(legacy) = doc.get("auth-dir") { assert_eq!(legacy.as_str(), Some(DEFAULT_AUTH_DIR)); }

        write_gui_config_to_path(&config, &gui_path).unwrap();
        let mut reloaded: GuiConfigFile = toml::from_str(&fs::read_to_string(&gui_path).unwrap()).unwrap();
        assert_eq!(reloaded.auth_dir, DEFAULT_AUTH_DIR);
        assert!(!sanitize_gui_config_at(&mut reloaded, &install_dir, &persistent).unwrap());
        assert_eq!(fs::read_to_string(&core_path).unwrap(), patched);

        let staging = root.join("next-core");
        write_file(&staging.join(CORE_EXAMPLE_CONFIG_FILE), "config-version: 8\noauth:\n  auth-dir: oauth\n");
        migrate_core_config_for_update(&install_dir, &staging).unwrap();
        let started = apply_gui_managed_settings(&fs::read_to_string(staging.join(CORE_CONFIG_FILE)).unwrap(), &reloaded).unwrap();
        let eff = parse_settings(&started);
        assert_eq!(eff.auth_dir, DEFAULT_AUTH_DIR);
        assert_eq!(auth_dir_path_for_core(&eff.auth_dir, &install_dir).unwrap(), persistent);
        assert_eq!(fs::read(&cred_path).unwrap(), b"existing-credential");
        assert!(!install_dir.join(OAUTH_DIR_NAME).join("account.json").exists());
    }
}

#[test]
fn oauth_recovery_preserves_config_when_inspection_or_patch_fails() {
    for failure in ["invalid-yaml", "unreadable-config", "invalid-auth-directory"] {
        let root = TestDir::new("oauth-recovery-failure");
        let (install_dir, persistent) = root.core_dirs();
        let core_path = install_dir.join(CORE_CONFIG_FILE);
        write_file(&persistent.join("account.json"), b"existing-credential");
        match failure {
            "invalid-yaml" => write_file(&core_path, "oauth: [\n"),
            "unreadable-config" => fs::create_dir_all(&core_path).unwrap(),
            _ => { write_file(&core_path, "auth-dir: oauth\n"); write_file(&install_dir.join(OAUTH_DIR_NAME), b"not a directory"); }
        }
        let mut config = GuiConfigFile { auth_dir: OAUTH_DIR_NAME.into(), port: 9123, ..GuiConfigFile::default() };
        let (orig_cfg, orig_yaml) = (toml::to_string(&config).unwrap(), fs::read(&core_path).ok());
        assert!(migrate_auth_dir_at(&mut config, &install_dir, &persistent).is_err());
        assert_eq!((toml::to_string(&config).unwrap(), fs::read(&core_path).ok()), (orig_cfg.clone(), orig_yaml.clone()));
        assert!(!sanitize_gui_config_at(&mut config, &install_dir, &persistent).unwrap());
        assert_eq!((toml::to_string(&config).unwrap(), fs::read(&core_path).ok()), (orig_cfg, orig_yaml));
        assert_eq!(fs::read(persistent.join("account.json")).unwrap(), b"existing-credential");
    }
}

#[test]
fn oauth_recovery_requires_existing_persistent_credentials() {
    let root = TestDir::new("oauth-recovery-empty");
    let (install_dir, persistent) = root.core_dirs();
    let mut config = gui_with_auth_dir(OAUTH_DIR_NAME);
    assert!(!migrate_auth_dir_at(&mut config, &install_dir, &persistent).unwrap());
    write_file(&persistent.join("core.log"), b"log");
    write_file(&persistent.join("nested/account.json"), b"nested");
    assert!(!migrate_auth_dir_at(&mut config, &install_dir, &persistent).unwrap());
    assert_eq!(config.auth_dir, OAUTH_DIR_NAME);
}

#[cfg(unix)]
#[test]
fn oauth_recovery_preserves_active_linked_credentials() {
    let root = TestDir::new("oauth-recovery-symlink");
    let (install_dir, persistent) = root.core_dirs();
    let active = install_dir.join(OAUTH_DIR_NAME);
    fs::create_dir_all(&active).unwrap();
    let cred = persistent.join("account.json");
    write_file(&cred, b"existing-credential");
    std::os::unix::fs::symlink(&cred, active.join("linked.json")).unwrap();
    let mut config = gui_with_auth_dir(OAUTH_DIR_NAME);
    assert!(!migrate_auth_dir_at(&mut config, &install_dir, &persistent).unwrap());
    assert_eq!(config.auth_dir, OAUTH_DIR_NAME);
    assert_eq!(fs::read(active.join("linked.json")).unwrap(), b"existing-credential");
}

#[test]
fn relative_oauth_dir_preserves_populated_or_custom_paths() {
    let root = TestDir::new("relative-oauth-dir-custom");
    let (install_dir, persistent) = root.core_dirs();
    let active = install_dir.join(OAUTH_DIR_NAME);
    write_file(&persistent.join("old.json"), b"old-credential");
    write_file(&active.join("current.json"), b"current-credential");
    let mut config = gui_with_auth_dir(OAUTH_DIR_NAME);
    assert!(!recover_relative_oauth_dir(&mut config, &install_dir, &persistent).unwrap());
    assert_eq!(config.auth_dir, OAUTH_DIR_NAME);
    fs::remove_file(active.join("current.json")).unwrap();
    config.auth_dir = "other/oauth".into();
    assert!(!recover_relative_oauth_dir(&mut config, &install_dir, &persistent).unwrap());
    assert_eq!(config.auth_dir, "other/oauth");
}

#[test]
#[cfg(not(target_os = "macos"))]
fn oauth_recovery_preserves_app_named_custom_directories_on_other_platforms() {
    let root = TestDir::new("oauth-custom-app-directory");
    let (install_dir, persistent) = root.core_dirs();
    let custom = root.join("Custom.app/Contents").join(OAUTH_DIR_NAME);
    write_file(&custom.join("current.json"), b"current-credential");
    write_file(&persistent.join("old.json"), b"old-credential");
    let configured = path_to_string(&custom);
    let mut config = gui_with_auth_dir(configured.clone());
    assert!(!sanitize_gui_config_at(&mut config, &install_dir, &persistent).unwrap());
    assert_eq!(config.auth_dir, configured);
    assert!(!persistent.join("current.json").exists());
    assert_eq!(fs::read(custom.join("current.json")).unwrap(), b"current-credential");
}

#[test]
fn packaged_macos_auth_directory_is_copied_before_config_is_repointed() {
    let root = TestDir::new("packaged-macos-auth-migration");
    let contents = root.join("EasyCLIProxyAPI.app/Contents");
    let (source, configured) = (contents.join("MacOS/oauth"), contents.join("MacOS/unused/../oauth"));
    let persistent = root.join("Library/Application Support/com.cpa.gui");
    let (dest, install_dir) = (persistent.join(OAUTH_DIR_NAME), persistent.join("cpa-core"));
    write_file(&source.join("account.json"), b"oauth-account");
    write_file(&source.join("nested/token.json"), b"oauth-token");
    let mut config = gui_with_auth_dir(path_to_string(&configured));
    assert!(auth_dir_is_inside_macos_app_bundle(&configured));
    assert!(migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap());
    assert_eq!(config.auth_dir, DEFAULT_AUTH_DIR);
    assert_eq!(fs::read(dest.join("account.json")).unwrap(), b"oauth-account");
    assert_eq!(fs::read(dest.join("nested/token.json")).unwrap(), b"oauth-token");
    assert_eq!(fs::read(source.join("account.json")).unwrap(), b"oauth-account");
    config.auth_dir = path_to_string(&configured);
    assert!(migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap());
    assert_eq!(config.auth_dir, DEFAULT_AUTH_DIR);
}

#[test]
fn packaged_macos_auth_migration_recovers_the_replaced_app_backup() {
    let root = TestDir::new("macos-auth-update-backup");
    let rel = Path::new("Contents/MacOS/oauth");
    let app = root.join("Applications/EasyCLIProxyAPI.app");
    let source = app.join(rel);
    let old_auth = root.join("Applications/.EasyCLIProxyAPI.app.update-backup").join(rel);
    let persistent = root.join("Library/Application Support/com.cpa.gui");
    let (install_dir, dest) = (persistent.join("cpa-core"), persistent.join(OAUTH_DIR_NAME));
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    write_file(&old_auth.join("account.json"), b"existing-credential");
    write_file(&old_auth.join("logs/archive/core.log"), b"historical-log");
    let mut config = gui_with_auth_dir(path_to_string(&source));
    assert!(migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap());
    assert_eq!(config.auth_dir, DEFAULT_AUTH_DIR);
    assert_eq!(fs::read(dest.join("account.json")).unwrap(), b"existing-credential");
    assert_eq!(fs::read(dest.join("logs/archive/core.log")).unwrap(), b"historical-log");
    assert_eq!(fs::read(old_auth.join("account.json")).unwrap(), b"existing-credential");

    config.auth_dir = path_to_string(&source);
    write_file(&dest.join("account.json"), b"different-credential");
    let err = migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap_err();
    assert!(err.contains("not overwritten"), "{err}");
    assert_eq!(config.auth_dir, path_to_string(&source));
    assert_eq!(fs::read(dest.join("account.json")).unwrap(), b"different-credential");
    assert_eq!(fs::read(old_auth.join("account.json")).unwrap(), b"existing-credential");

    write_file(&source.join("account.json"), b"different-credential");
    assert!(migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap());
    assert_eq!(fs::read(dest.join("account.json")).unwrap(), b"different-credential");
}

#[test]
fn packaged_macos_auth_migration_recovers_backup_when_new_directory_is_empty() {
    let root = TestDir::new("macos-auth-empty-update-directory");
    let rel = Path::new("Contents/MacOS/oauth");
    let source = root.join("Applications/EasyCLIProxyAPI.app").join(rel);
    let backup = root.join("Applications/.EasyCLIProxyAPI.app.update-backup").join(rel);
    let persistent = root.join("Library/Application Support/com.cpa.gui");
    let (install_dir, dest) = (persistent.join("cpa-core"), persistent.join(OAUTH_DIR_NAME));
    fs::create_dir_all(&source).unwrap();
    write_file(&backup.join("account.json"), b"existing-credential");
    let mut config = gui_with_auth_dir(path_to_string(&source));
    assert!(migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap());
    assert_eq!(fs::read(dest.join("account.json")).unwrap(), b"existing-credential");
    assert_eq!(fs::read(backup.join("account.json")).unwrap(), b"existing-credential");
    assert_eq!(config.auth_dir, DEFAULT_AUTH_DIR);
}

#[test]
fn packaged_macos_auth_migration_does_not_overwrite_conflicting_credentials() {
    let root = TestDir::new("packaged-macos-auth-conflict");
    let source = root.join("EasyCLIProxyAPI.app/Contents/MacOS/oauth");
    let persistent = root.join("persistent");
    let (dest, install_dir) = (persistent.join(OAUTH_DIR_NAME), persistent.join("cpa-core"));
    write_file(&source.join("account.json"), b"old-app-credential");
    write_file(&dest.join("account.json"), b"persistent-credential");
    let orig = path_to_string(&source);
    let mut config = gui_with_auth_dir(orig.clone());
    let err = migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap_err();
    assert!(err.contains("not overwritten"), "{err}");
    assert_eq!(config.auth_dir, orig);
    assert_eq!(fs::read(dest.join("account.json")).unwrap(), b"persistent-credential");
}

#[test]
fn missing_packaged_macos_auth_directory_is_repointed_to_persistent_storage() {
    let root = TestDir::new("missing-packaged-macos-auth");
    let source = root.join("EasyCLIProxyAPI.app/Contents/MacOS/oauth");
    let persistent = root.join("persistent");
    let (dest, install_dir) = (persistent.join(OAUTH_DIR_NAME), persistent.join("cpa-core"));
    let mut config = gui_with_auth_dir(path_to_string(&source));
    assert!(migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap());
    assert_eq!(config.auth_dir, DEFAULT_AUTH_DIR);
    assert!(dest.is_dir());
}

#[test]
fn external_custom_auth_directory_is_not_migrated() {
    let root = TestDir::new("external-custom-auth");
    let (install_dir, dest) = root.core_dirs();
    let custom = root.join("custom-auth");
    let mut config = gui_with_auth_dir(path_to_string(&custom));
    assert!(!migrate_auth_dir_from_macos_app_bundle(&mut config, &install_dir, &dest).unwrap());
    assert_eq!(config.auth_dir, path_to_string(&custom));
    assert!(!dest.exists());
}

#[test]
fn legacy_gui_config_can_seed_managed_core_settings() {
    let legacy = "port: 8317\nallow-lan: false\nrun-on-startup: true\n";
    let mut config: GuiConfigFile = serde_norway::from_str(legacy).unwrap();
    let p: GuiConfigPresence = serde_norway::from_str(legacy).unwrap();
    assert!(p.api_keys.is_none() && p.management_secret_key.is_none() && p.debug.is_none() && p.commercial_mode.is_none()
        && p.logging_to_file.is_none() && p.logs_max_total_size_mb.is_none() && p.error_logs_max_files.is_none()
        && p.redis_usage_queue_retention_seconds.is_none() && p.request_log.is_none() && p.plugins_enabled.is_none() && p.routing_strategy.is_none());
    let core_settings = CoreConfigSettings {
        host: "0.0.0.0".into(), port: 9000, auth_dir: "/tmp/external-auth".into(), api_keys: vec!["existing-key".into()],
        auth_dir_configured: true, api_keys_configured: true, management_secret_configured: true, debug: true,
        commercial_mode: true, logging_to_file: true, logs_max_total_size_mb: 256, error_logs_max_files: 24,
        usage_statistics_enabled: false, redis_usage_queue_retention_seconds: 120, request_log: true, plugins_enabled: true,
        routing_strategy: "fill-first".into(), proxy_url: "http://127.0.0.1:8080".into(), routing_session_affinity: true,
        routing_session_affinity_ttl: "45m".into(), disable_cooling: true, request_retry: 1, max_retry_credentials: 2,
        max_retry_interval: 5, transient_error_cooldown_seconds: 30, streaming_bootstrap_retries: 1,
        management_secret_key: Some("management-secret".into()),
    };
    apply_core_settings_to_gui_config(&mut config, &core_settings);
    assert_eq!(gui_api_key_values(&config.api_keys), vec!["existing-key"]);
    assert_eq!((config.management_secret_key.as_str(), config.host.as_str(), config.port, config.auth_dir.as_str()), ("management-secret", "0.0.0.0", 9000, "/tmp/external-auth"));
    assert!(config.disable_cooling && config.debug && config.commercial_mode && config.logging_to_file && !config.usage_statistics_enabled && config.request_log && config.plugins_enabled && config.routing_session_affinity && config.run_on_startup);
    assert_eq!((config.logs_max_total_size_mb, config.error_logs_max_files, config.redis_usage_queue_retention_seconds), (256, 24, 120));
    assert_eq!((config.routing_strategy.as_str(), config.proxy_url.as_str(), config.routing_session_affinity_ttl.as_str()), ("fill-first", "", "45m"));
    assert_eq!((config.request_retry, config.max_retry_credentials, config.max_retry_interval, config.streaming_bootstrap_retries), (1, 2, 5, 1));
}

#[test]
fn kernel_config_without_auth_dir_or_api_keys_keeps_gui_values() {
    let base_gui = || GuiConfigFile {
        auth_dir: "/srv/cpa-auth".into(),
        api_keys: vec![GuiApiKeyEntry { key: "gui-key".into(), remark: "laptop".into() }],
        ..GuiConfigFile::default()
    };
    let apply = |input: &str| {
        let mut config = base_gui();
        apply_core_settings_to_gui_config(&mut config, &parse_settings(input));
        config
    };
    for input in ["port: 8317\n", "port: 8317\napi-keys:\n  - your-api-key-1\n  - your-api-key-2\n"] {
        let c = apply(input);
        assert_eq!((c.auth_dir, c.api_keys), ("/srv/cpa-auth".into(), base_gui().api_keys), "{input}");
    }
    let c = apply("oauth:\n  auth-dir: ~/.cli-proxy-api\naccess:\n  api-keys: [core-key]\n");
    assert_eq!((c.auth_dir.as_str(), gui_api_key_values(&c.api_keys)), ("~/.cli-proxy-api", vec!["core-key".to_string()]));
    let c = apply("auth-dir: /tmp/external-auth\napi-keys: []\n");
    assert_eq!(c.auth_dir, "/tmp/external-auth");
    assert!(c.api_keys.is_empty());
}

#[test]
fn external_core_proxy_changes_become_manual_overrides() {
    let detected = "http://127.0.0.1:7890";
    let mut unchanged = GuiConfigFile { proxy_url: detected.into(), proxy_override: false, ..GuiConfigFile::default() };
    apply_external_core_proxy_override(&mut unchanged, &parse_settings(&format!("proxy-url: \"{detected}\"\n"))).unwrap();
    assert!(!unchanged.proxy_override);
    let mut custom = unchanged.clone();
    apply_external_core_proxy_override(&mut custom, &parse_settings("proxy-url: \"socks5://127.0.0.1:1080\"\n")).unwrap();
    assert!(custom.proxy_override && custom.proxy_url == "socks5://127.0.0.1:1080");
    let mut direct = unchanged;
    apply_external_core_proxy_override(&mut direct, &parse_settings("proxy-url: \"\"\n")).unwrap();
    assert!(direct.proxy_override && direct.proxy_url.is_empty() && validate_gui_config(&direct).is_ok());
}

#[test]
fn example_api_keys_are_not_persisted_as_gui_settings() {
    let settings = parse_settings("api-keys:\n  - your-api-key-1\n  - real-key\nremote-management:\n  secret-key: plain-management-secret\nplugins:\n  enabled: true\nrouting:\n  strategy: fill-first\n");
    let mut config = GuiConfigFile::default();
    apply_core_settings_to_gui_config(&mut config, &settings);
    assert_eq!((settings.api_keys, gui_api_key_values(&config.api_keys)), (vec!["real-key".into()], vec!["real-key".into()]));
    assert_eq!((settings.management_secret_key.as_deref(), config.management_secret_key.as_str()), (Some("plain-management-secret"), "plain-management-secret"));
    assert!(validate_core_api_key("your-api-key-3").is_err());
}

#[test]
fn hashed_management_secret_is_detected_without_replacing_known_plaintext() {
    let settings = parse_settings(&format!("remote-management:\n  secret-key: {SAMPLE_BCRYPT}\n"));
    assert!(settings.management_secret_key.as_deref().is_some_and(is_hashed_management_secret_key) && settings.management_secret_configured);
    let mut config = GuiConfigFile { management_secret_key: "known-plaintext".into(), ..GuiConfigFile::default() };
    apply_core_settings_to_gui_config(&mut config, &settings);
    assert_eq!(config.management_secret_key, "known-plaintext");
}

#[test]
fn management_api_requires_an_available_plaintext_secret() {
    let mut config = GuiConfigFile { management_secret_key: String::new(), ..GuiConfigFile::default() };
    assert!(management_authorization(&config).is_err());
    config.management_secret_key = SAMPLE_BCRYPT.into();
    assert!(management_authorization(&config).is_err());
    config.management_secret_key = "known-plaintext".into();
    assert_eq!(management_authorization(&config).unwrap(), "Bearer known-plaintext");
}

#[test]
fn runtime_network_patch_preserves_comments_and_other_settings() {
    let config = GuiConfigFile { locale: "zh-CN".into(), port: 9527, allow_lan: true, host: "0.0.0.0".into(), run_on_startup: false, ..GuiConfigFile::default() };
    let input = "# Bind address\nhost: 127.0.0.1 # local only\n\n# Service port\nport: 8317 # default\ndebug: true\n";
    let updated = patch_core_network_yaml(input, &config).unwrap().expect("network settings should change");
    assert_eq!(updated, "# Bind address\nhost: 0.0.0.0 # local only\n\n# Service port\nport: 9527 # default\ndebug: true\n");
    let doc = parse_yaml(&updated);
    assert_eq!((&doc["host"], &doc["port"]), (&Yaml::String("0.0.0.0".into()), &Yaml::Number(9527.into())));
}

#[test]
fn runtime_network_patch_skips_unchanged_yaml() {
    assert!(patch_core_network_yaml("host: 127.0.0.1\nport: 8317\n", &GuiConfigFile::default()).unwrap().is_none());
}

#[test]
fn confirmed_network_routing_patch_updates_all_fields_together() {
    let config = GuiConfigFile {
        port: 9527, allow_lan: true, host: "0.0.0.0".into(), proxy_url: "socks5://127.0.0.1:7890".into(),
        routing_session_affinity: true, routing_session_affinity_ttl: "2h".into(), disable_cooling: true,
        request_retry: 1, max_retry_credentials: 2, max_retry_interval: 5, streaming_bootstrap_retries: 1,
        ..GuiConfigFile::default()
    };
    let input = "# network\nhost: 127.0.0.1\nport: 8317\nproxy-url: \"\"\n# routing\nrouting:\n  strategy: round-robin\n# unrelated\ndebug: true\n";
    let updated = patch_core_network_routing_yaml(input, &config).unwrap().expect("confirmed settings should change");
    assert_contains_all(&updated, &["# network", "# routing", "# unrelated"]);
    let doc = parse_yaml(&updated);
    assert_eq!((&doc["host"], &doc["port"], &doc["proxy-url"]), (&Yaml::from("0.0.0.0"), &Yaml::from(9527), &Yaml::from("socks5://127.0.0.1:7890")));
    assert_eq!((&doc["routing"]["session-affinity"], &doc["routing"]["session-affinity-ttl"], &doc["routing"]["strategy"]), (&Yaml::from(true), &Yaml::from("2h"), &Yaml::from("round-robin")));
    assert_eq!((&doc["disable-cooling"], &doc["request-retry"], &doc["max-retry-credentials"], &doc["max-retry-interval"], &doc["streaming"]["bootstrap-retries"], &doc["debug"]), (&Yaml::from(true), &Yaml::from(1), &Yaml::from(2), &Yaml::from(5), &Yaml::from(1), &Yaml::from(true)));
}

#[test]
fn independent_network_modules_only_patch_their_own_fields() {
    let config = GuiConfigFile {
        host: "192.168.1.20".into(), port: 9527, proxy_url: "socks5://127.0.0.1:7890".into(),
        routing_session_affinity: true, routing_session_affinity_ttl: "2h".into(), disable_cooling: true,
        request_retry: 7, max_retry_credentials: 8, max_retry_interval: 9, streaming_bootstrap_retries: 10,
        ..GuiConfigFile::default()
    };
    let input = "host: 127.0.0.1\nport: 8317\nproxy-url: \"\"\nrouting:\n  session-affinity: false\n  session-affinity-ttl: 1h\ndisable-cooling: false\nrequest-retry: 1\nmax-retry-credentials: 2\nmax-retry-interval: 3\nstreaming:\n  bootstrap-retries: 4\n";
    let net = parse_yaml(&patch_core_network_endpoint_yaml(input, &config).unwrap().unwrap());
    assert_eq!((&net["host"], &net["port"], &net["proxy-url"], &net["disable-cooling"], &net["request-retry"], &net["routing"]["session-affinity"]), (&Yaml::from("192.168.1.20"), &Yaml::from(9527), &Yaml::from("socks5://127.0.0.1:7890"), &Yaml::from(false), &Yaml::from(1), &Yaml::from(false)));
    let retry = parse_yaml(&patch_core_retry_yaml(input, &config).unwrap().unwrap());
    assert_eq!((&retry["disable-cooling"], &retry["request-retry"], &retry["max-retry-credentials"], &retry["max-retry-interval"], &retry["streaming"]["bootstrap-retries"], &retry["host"]), (&Yaml::from(true), &Yaml::from(7), &Yaml::from(8), &Yaml::from(9), &Yaml::from(10), &Yaml::from("127.0.0.1")));
    let routing = parse_yaml(&patch_core_session_routing_yaml(input, &config).unwrap().unwrap());
    assert_eq!((&routing["routing"]["session-affinity"], &routing["routing"]["session-affinity-ttl"], &routing["request-retry"]), (&Yaml::from(true), &Yaml::from("2h"), &Yaml::from(1)));
}

#[test]
fn core_config_controls_preserve_comments_and_unrelated_values() {
    let input = "# Client authentication\napi-keys:\n  - old-key\n\n# Plugin runtime\nplugins:\n  enabled: false # global switch\n  dir: plugins\n\n# Credential routing\nrouting:\n  strategy: round-robin # current strategy\n  session-affinity: true\n\ndebug: true # untouched\n";
    let mut updated = parse_yaml(input);
    set_core_api_keys(&mut updated, vec!["old-key".into(), "new-key".into()]).unwrap();
    set_nested_yaml_value(&mut updated, &["plugins", "enabled"], true).unwrap();
    set_nested_yaml_value(&mut updated, &["routing", "strategy"], "fill-first".to_string()).unwrap();
    let rendered = render_updated_core_yaml(input, updated).unwrap();
    assert_contains_all(&rendered, &["# Client authentication", "# Plugin runtime", "# global switch", "# Credential routing", "# current strategy", "debug: true # untouched"]);
    let doc = parse_yaml(&rendered);
    let s = core_config_settings_from_value(&doc).unwrap();
    assert_eq!((s.api_keys, s.plugins_enabled, s.routing_strategy.as_str()), (vec!["old-key".into(), "new-key".into()], true, "fill-first"));
    assert_eq!((&doc["plugins"]["dir"], &doc["routing"]["session-affinity"]), (&Yaml::from("plugins"), &Yaml::from(true)));
}

fn serialized_v8_yaml_with_multi_word_keys() -> String {
    let flow = "config-version: 8\noauth:\n  providers:\n    antigravity:\n      sensitive-words-replace: {\"first: key\": \"val 1\", \"second key\": \"val 2\", \"third key\": \"val 3\"}\n      antigravity-credits: true\napi-keys:\n  codex:\n    - name: test-upstream\n      models: [{name: model-one}]\n      keys: [{api-key: upstream-test}]\nserver:\n  port: 8317\n";
    let serialized = serde_norway::to_string(&parse_yaml(flow)).unwrap();
    assert_contains_all(&serialized, &["second key: val 2", "third key: val 3"]);
    serialized
}

#[test]
fn render_updated_core_yaml_preserves_serialized_v8_multi_word_keys() {
    let input = serialized_v8_yaml_with_multi_word_keys();
    let mut expected = parse_yaml(&input);
    set_core_yaml_path_value(&mut expected, &["server", "port"], 9527.into()).unwrap();
    assert_eq!(parse_yaml(&render_updated_core_yaml(&input, expected.clone()).unwrap()), expected);
}

#[test]
fn desktop_alias_sync_preserves_serialized_v8_multi_word_keys() {
    let mut input = management_v8_yaml_to_legacy_view(&serialized_v8_yaml_with_multi_word_keys()).unwrap();
    assert!(input.contains("second key: val 2"));
    let original = parse_yaml(&input);
    let alias = "claude-sonnet-5-cc";
    let mut expected = original.clone();
    expected["codex-api-key"][0]["models"].as_sequence_mut().unwrap().push(parse_yaml(&format!(
        "name: model-one\nalias: {alias}\ndisplay-name: EasyCLIProxyAPI managed Claude Desktop mapping\n"
    )));
    for (alias, expected) in [(alias, expected), ("", original)] {
        let mappings = ClaudeDesktopModelMappings {
            desktop_models: Some(vec![ClaudeDesktopModelMapping { model: "model-one".into(), alias: alias.into(), context_1m: false }]),
            ..ClaudeDesktopModelMappings::all("model-one")
        };
        let rendered = ensure_claude_desktop_model_aliases_with_oauth_definitions_and_routes_in_yaml(
            &input, &mappings, &[], &[], [CLAUDE_DESKTOP_OPUS_MODEL_ID, CLAUDE_DESKTOP_SONNET_MODEL_ID, CLAUDE_DESKTOP_HAIKU_MODEL_ID],
        ).unwrap();
        assert_eq!(parse_yaml(&rendered), expected);
        input = rendered;
    }
}

#[test]
fn render_updated_core_yaml_rejects_lossy_edits() {
    let error = render_updated_core_yaml("server: {port: 8317}\n", parse_yaml("server: {port: 8317}\ncustom: !example value\n")).unwrap_err();
    assert_contains_all(&error, &["does not match the expected value", "write rejected"]);
}

#[test]
fn yaml_edit_runtime_patches_supported_fields_without_reflowing_yaml() {
    let input = "# Client authentication\napi-keys:\n  - old-key\n\n# Plugin runtime\nplugins:\n  enabled: false # global switch\n  dir: plugins\n\n# Credential routing\nrouting:\n  strategy: round-robin # current strategy\n  session-affinity: true\n\ndebug: true # untouched\n";
    let file = input.parse::<yaml_edit::YamlFile>().unwrap();
    let doc = file.document().unwrap();
    assert!(set_yaml_edit_nested_value(&doc, "plugins", "enabled", true));
    assert!(set_yaml_edit_nested_value(&doc, "routing", "strategy", "fill-first".to_string()));
    let rendered = patch_core_api_keys_yaml(&file.to_string(), &["new-key".into(), "backup-key".into()]).unwrap();
    assert_contains_all(&rendered, &["# Client authentication", "# Plugin runtime", "# global switch", "# Credential routing", "# current strategy", "debug: true # untouched", "dir: plugins", "session-affinity: true"]);
    let s = parse_settings(&rendered);
    assert_eq!((s.api_keys, s.plugins_enabled, s.routing_strategy.as_str()), (vec!["new-key".into(), "backup-key".into()], true, "fill-first"));
}

#[test]
fn yaml_edit_sequence_shrink_keeps_following_top_level_key_valid() {
    let input = "# API keys for authentication\napi-keys:\n  - first-key\n  - second-key\n  - third-key\n\n# Enable debug logging\ndebug: false\n";
    let original = parse_yaml(input);
    let mut updated = original.clone();
    set_core_api_keys(&mut updated, vec!["first-key".into()]).unwrap();
    let rendered = render_yaml_value_changes(input, &original, &updated).unwrap();
    let parsed = parse_yaml(&rendered);
    assert_eq!((&parsed["api-keys"][0], parsed["api-keys"].as_sequence().unwrap().len(), &parsed["debug"]), (&Yaml::from("first-key"), 1, &Yaml::from(false)));
    assert!(rendered.find("api-keys:").unwrap() < rendered.find("debug:").unwrap());
}

#[test]
fn runtime_yaml_ast_patch_handles_core_comments_around_nested_mapping() {
    let input = "host: 127.0.0.1\nremote-management:\n# Whether to allow remote access.\n  allow-remote: false\n# Management key.\n# All requests require this key.\n  secret-key: old\n# Disable panel.\n  disable-control-panel: false\nauth-dir: /tmp/old\napi-keys:\n  - old-key\n";
    let rendered = patch_core_yaml_document(input, |doc| {
        Ok(set_core_yaml_auth_dir(doc, "/tmp/new")? | set_core_yaml_nested_value(doc, "remote-management", "secret-key", Yaml::String("123456".into()))?)
    }).unwrap().unwrap();
    let parsed = parse_yaml(&rendered);
    assert_eq!((&parsed["auth-dir"], &parsed["remote-management"]["secret-key"]), (&Yaml::from("/tmp/new"), &Yaml::from("123456")));
    assert_contains_all(&rendered, &["# All requests require this key.", "disable-control-panel: false"]);
}

#[test]
fn yaml_edit_runtime_patch_removes_empty_keys_and_skips_unsupported_sections() {
    let rendered = patch_core_api_keys_yaml("# Client authentication\napi-keys:\n  - old-key\nplugins:\n  enabled: true\nrouting:\n  strategy: fill-first\n", &[]).unwrap();
    let parsed = parse_yaml(&rendered);
    assert!(yaml_mapping_value(parsed.as_mapping().unwrap(), "api-keys").is_none() && core_config_settings_from_value(&parsed).unwrap().api_keys.is_empty());

    let missing = "host: 127.0.0.1\nport: 8317\n";
    let rendered = patch_core_api_keys_yaml(missing, &["new-key".into(), "backup-key".into()]).unwrap();
    assert_eq!(parse_settings(&rendered).api_keys, vec!["new-key", "backup-key"]);
    assert_contains_all(&rendered, &["host: 127.0.0.1", "port: 8317"]);

    let file = missing.parse::<yaml_edit::YamlFile>().unwrap();
    let doc = file.document().unwrap();
    assert!(!set_yaml_edit_nested_value(&doc, "plugins", "enabled", true));
    assert!(!set_yaml_edit_nested_value(&doc, "routing", "strategy", "fill-first".to_string()));
    assert_eq!(file.to_string(), missing);
}

#[test]
fn yaml_edit_runtime_patch_recreates_api_keys_after_delete_all() {
    let cleared = patch_core_api_keys_yaml("# Client authentication\napi-keys:\n  - old-key\nplugins:\n  enabled: true\n", &[]).unwrap();
    let rendered = patch_core_api_keys_yaml(&cleared, &["restored-key".into()]).unwrap();
    assert!(rendered.contains("# Client authentication"));
    assert_eq!(parse_settings(&rendered).api_keys, vec!["restored-key"]);
}

#[test]
fn yaml_edit_runtime_patch_adds_api_keys_to_core_style_config() {
    let input = "host: 127.0.0.1\nremote-management:\n# nested setting comment\n  allow-remote: false\nauth-dir: /tmp/oauth\n# API keys for authentication\n# Enable debug logging\ndebug: false\n\n# Optional payload configuration\n# payload:\n#   filter:\n#     - models:\n#         - name: \"gemini-2.5-pro\"\n#       params:\n#         - \"generationConfig.responseJsonSchema\"\n";
    let rendered = patch_core_api_keys_yaml(input, &["new-key".into(), "backup-key".into()]).unwrap();
    assert_eq!(parse_settings(&rendered).api_keys, vec!["new-key", "backup-key"]);
    assert_contains_all(&rendered, &["# Optional payload configuration", "generationConfig.responseJsonSchema"]);
    assert!(rendered.find("auth-dir: /tmp/oauth").unwrap() < rendered.find("api-keys:").unwrap() && rendered.find("api-keys:").unwrap() < rendered.find("debug: false").unwrap());
}

#[test]
fn yaml_edit_runtime_patch_updates_existing_real_core_config() {
    let input = "host: 0.0.0.0\nremote-management:\n# nested comment\n  allow-remote: false\nauth-dir: /tmp/oauth\n# API keys for authentication\napi-keys:\n  - '123456'\n# Enable debug logging\ndebug: false\n\n# payload:\n#   filter:\n#     - models:\n#         - name: gemini\n";
    let rendered = patch_core_api_keys_yaml(input, &[DEFAULT_API_KEY.into(), "new-key".into()]).unwrap();
    assert_eq!(parse_settings(&rendered).api_keys, vec![DEFAULT_API_KEY, "new-key"]);
}

#[test]
fn api_key_updates_replace_the_entire_sequence_and_preserve_neighbors() {
    for indent in ["  ", ""] {
        for separator in ["", "\n", "# divider\n", "\n# divider\n\n", "   \n", "  # inner\n"] {
            for eol in ["\n", "\r\n"] {
                let input = format!("host: localhost\napi-keys: # active\n{indent}- old-a\n{separator}{indent}- old-b\n\n# Next section\n  # port details\nport: 8317\nother:\n  - keep\n").replace('\n', eol);
                for keys in [vec!["new".to_string()], vec![]] {
                    let output = patch_core_api_keys_yaml(&input, &keys).unwrap();
                    assert_eq!(parse_settings(&output).api_keys, keys, "{input:?}");
                    assert!(!output.contains("old-"), "{output:?}");
                    assert_contains_all(&output, &["# Next section", "# port details"]);
                    let mut expected = parse_yaml("host: localhost\nport: 8317\nother: [keep]");
                    if !keys.is_empty() { expected["api-keys"] = parse_yaml("[new]"); }
                    assert_eq!(parse_yaml(&output), expected);
                    assert_eq!(patch_core_api_keys_yaml(&output, &keys).unwrap(), output);
                }
            }
        }
    }
}

#[test]
fn api_key_edits_respect_yaml_key_identity_and_collection_style() {
    for input in [
        "\"api-keys\":\n  - old\nport: 8317\n",
        "api-keys : [old]\nport: 8317\n",
        "api-keys: [\n  old,\n  older\n]\nport: 8317\n",
        "api-keys:extra: keep\napi-keys: [old]\nport: 8317\n",
        "api-keys:extra: keep\nport: 8317\n",
        "{api-keys: [old], port: 8317}\n",
        "api-keys: [old]\n",
        "access:\n  'api-keys': [old, older]\nport: 8317\n",
        "access:\n  api-keys:\n    - old\n# divider\n    - older\nport: 8317\n",
    ] {
        for keys in [vec!["new".to_string()], vec![]] {
            let mut expected = parse_yaml(input);
            let output = patch_core_api_keys_yaml(input, &keys).unwrap();
            let values = serde_norway::to_value(&keys).unwrap();
            if expected.get("access").is_some() { expected["access"]["api-keys"] = values; }
            else if keys.is_empty() { expected.as_mapping_mut().unwrap().remove("api-keys"); }
            else { expected["api-keys"] = values; }
            assert_eq!(parse_yaml(&output), expected, "{input}");
        }
    }
}

#[test]
fn runtime_api_key_patch_replaces_indentationless_core_sequence() {
    let rendered = patch_core_api_keys_yaml("host: 0.0.0.0\nport: 8317\nauth-dir: /tmp/oauth\napi-keys:\n- '123456'\ndebug: false\n", &[DEFAULT_API_KEY.into()]).unwrap();
    assert_eq!(parse_settings(&rendered).api_keys, vec![DEFAULT_API_KEY]);
    assert_eq!(rendered.matches("- '123456'").count(), 1);
    assert!(rendered.contains("debug: false"));
}

#[test]
fn yaml_edit_runtime_patch_migrates_legacy_api_key_entries() {
    let rendered = patch_core_api_keys_yaml("auth:\n  providers:\n    config-api-key:\n      api-key-entries:\n        - api-key: first-key\n        - key: second-key\nplugins:\n  enabled: false\n", &["migrated-key".into()]).unwrap();
    let parsed = parse_yaml(&rendered);
    assert_eq!(core_config_settings_from_value(&parsed).unwrap().api_keys, vec!["migrated-key"]);
    assert!(nested_yaml_value(parsed.as_mapping().unwrap(), &["auth", "providers", "config-api-key", "api-key-entries"]).is_none());
}

#[test]
fn core_config_reads_legacy_api_key_entries() {
    let s = parse_settings("auth:\n  providers:\n    config-api-key:\n      api-key-entries:\n        - api-key: first-key\n        - key: second-key\nplugins:\n  enabled: false\nrouting:\n  strategy: round-robin\n");
    assert_eq!((s.api_keys, s.plugins_enabled, s.routing_strategy.as_str()), (vec!["first-key".into(), "second-key".into()], false, "round-robin"));
}

#[test]
fn core_config_reads_logging_settings_and_applies_defaults() {
    let s = parse_settings("debug: true\ncommercial-mode: true\nlogging-to-file: true\nlogs-max-total-size-mb: 512\nerror-logs-max-files: 25\nusage-statistics-enabled: false\nredis-usage-queue-retention-seconds: 7200\nrequest-log: true\n");
    assert!(s.debug && s.commercial_mode && s.logging_to_file && !s.usage_statistics_enabled && s.request_log);
    assert_eq!((s.logs_max_total_size_mb, s.error_logs_max_files, s.redis_usage_queue_retention_seconds), (512, 25, 3600));
    let d = parse_settings("{}");
    assert!(!d.debug && !d.commercial_mode && !d.logging_to_file && !d.usage_statistics_enabled && !d.request_log);
    assert_eq!((d.logs_max_total_size_mb, d.error_logs_max_files, d.redis_usage_queue_retention_seconds), (DEFAULT_LOGS_MAX_TOTAL_SIZE_MB, DEFAULT_ERROR_LOGS_MAX_FILES, DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS));
    assert_eq!(parse_settings("redis-usage-queue-retention-seconds: 0\n").redis_usage_queue_retention_seconds, 60);
}

#[test]
fn v8_core_config_reads_and_writes_canonical_nested_fields() {
    let input = "config-version: 8\nserver:\n  host: 0.0.0.0\n  port: 9527\n  commercial-mode: true\n  tls: {enable: true, cert: cert.pem, key: key.pem}\nmanagement: {secret-key: management-key}\naccess: {api-keys: [client-key]}\noauth: {auth-dir: oauth-data}\nrequests:\n  proxy-url: direct\n  streaming: {bootstrap-retries: 4}\nrouting:\n  strategy: fill-first\n  retry: {request-retry: 5, max-retry-credentials: 6, max-retry-interval: 7}\n  cooldown: {disable-cooling: true}\nobservability:\n  logs: {debug: true, logging-to-file: true, logs-max-total-size-mb: 128, error-logs-max-files: 12, request-log: true}\n  usage: {usage-statistics-enabled: false, redis-usage-queue-retention-seconds: 90}\nplugins: {enabled: true}\n";
    let s = parse_settings(input);
    assert_eq!((s.host.as_str(), s.port, s.api_keys, s.management_secret_key.as_deref(), s.proxy_url.as_str()), ("0.0.0.0", 9527, vec!["client-key".into()], Some("management-key"), "direct"));
    assert_eq!((s.request_retry, s.max_retry_credentials, s.max_retry_interval, s.streaming_bootstrap_retries), (5, 6, 7, 4));
    assert!(s.debug && s.commercial_mode && s.request_log);
    let config = GuiConfigFile {
        host: "127.0.0.1".into(), port: 8318, management_secret_key: "new-management-key".into(),
        api_keys: vec![GuiApiKeyEntry { key: "new-client-key".into(), remark: String::new() }],
        proxy_url: "socks5://127.0.0.1:1080".into(), request_retry: 2, ..GuiConfigFile::default()
    };
    let u = parse_yaml(&apply_gui_managed_settings(input, &config).unwrap());
    assert_eq!((&u["server"]["host"], &u["server"]["port"], &u["management"]["secret-key"], &u["access"]["api-keys"][0], &u["requests"]["proxy-url"], &u["routing"]["retry"]["request-retry"]), (&Yaml::from("127.0.0.1"), &Yaml::from(8318), &Yaml::from("new-management-key"), &Yaml::from("new-client-key"), &Yaml::from("socks5://127.0.0.1:1080"), &Yaml::from(2)));
    for legacy in ["host", "port", "remote-management", "proxy-url", "request-retry"] {
        assert!(u.get(legacy).is_none(), "legacy field leaked: {legacy}");
    }
}

fn assert_v8_management_hash_preserved(input: &str) -> (String, Yaml) {
    let config = GuiConfigFile { management_secret_key: "plaintext-management-key".into(), ..GuiConfigFile::default() };
    let updated = apply_gui_managed_settings(input, &config).unwrap();
    let parsed = parse_yaml(&updated);
    assert_eq!(parsed["management"]["secret-key"], SAMPLE_BCRYPT);
    (updated, parsed)
}

#[test]
fn v8_inline_management_hash_is_preserved_without_duplicate_section() {
    assert_v8_management_hash_preserved(&format!("config-version: 8\nserver: {{host: 127.0.0.1, port: 8317}}\nmanagement: {{secret-key: {SAMPLE_BCRYPT}}}\naccess: {{api-keys: [client-key]}}\nrequests: {{proxy-url: direct}}\n"));
}

#[test]
fn v8_multiline_management_hash_with_comments_is_preserved() {
    let (_, parsed) = assert_v8_management_hash_preserved(&format!("# generated by CLIProxyAPI\n# keep this comment\nconfig-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\nmanagement:\n  secret-key: {SAMPLE_BCRYPT}\n  allow-remote: false\naccess:\n  api-keys:\n    - client-key\nrequests:\n  proxy-url: direct\n"));
    assert_eq!(parsed["management"]["allow-remote"], false);
}

#[test]
fn gui_start_preserves_hashed_v8_management_key() {
    let (updated, _) = assert_v8_management_hash_preserved(&format!("config-version: 8\nserver: {{host: 127.0.0.1, port: 8317}}\nmanagement: {{secret-key: {SAMPLE_BCRYPT}}}\naccess: {{api-keys: [client-key]}}\nrequests: {{proxy-url: direct}}\n"));
    assert!(!updated.contains("plaintext-management-key"));
}

#[test]
fn v8_omitted_fields_use_runtime_defaults_instead_of_gui_presets() {
    let s = parse_settings("config-version: 8\nserver: {port: 8317}\n");
    assert_eq!((s.host.as_str(), s.usage_statistics_enabled, s.request_retry, s.max_retry_interval), ("", false, 0, 0));
}

#[test]
fn v8_settings_can_populate_null_sections_without_losing_siblings() {
    let input = "config-version: 8\nserver: null\nmanagement: null\naccess: null\noauth: null\nrequests: null\nrouting: null\nobservability: null\nplugins: null\napi-keys: {codex: [{name: keep, keys: [{api-key: test-key}]}]}\n";
    let doc = parse_yaml(&apply_gui_managed_settings(input, &GuiConfigFile::default()).unwrap());
    assert_eq!((&doc["server"]["port"], &doc["api-keys"]["codex"][0]["name"]), (&Yaml::from(8317), &Yaml::from("keep")));
    assert!(apply_gui_managed_settings("config-version: 8\nrequests: broken\n", &GuiConfigFile::default()).is_err());
}

#[test]
fn v8_sensitive_words_fall_back_per_field_and_clear_legacy_values() {
    let input = "config-version: 8\nantigravity: {sensitive-words: [old]}\ndevin: {sensitive-words: [old-devin]}\noauth:\n  providers:\n    antigravity: {signature-cache-enabled: true}\n    devin: {sensitive-words: [new-devin]}\n";
    let s = core_sensitive_words_settings_from_value(&parse_yaml(input)).unwrap();
    assert_eq!((s.antigravity_sensitive_words, s.devin_sensitive_words), (vec!["old".into()], vec!["new-devin".into()]));
    let doc = parse_yaml(&patch_core_sensitive_words_yaml(input, &CoreSensitiveWordsSettings::default()).unwrap().unwrap());
    for path in [vec!["antigravity"], vec!["devin"], vec!["oauth", "providers", "antigravity"], vec!["oauth", "providers", "devin"]] {
        assert!(nested_yaml_value(doc.as_mapping().unwrap(), &path).unwrap()["sensitive-words"].as_sequence().unwrap().is_empty());
    }
    assert_eq!(doc["oauth"]["providers"]["antigravity"]["signature-cache-enabled"], true);
}

#[test]
fn v8_tls_reads_mixed_layout_per_field() {
    let s = core_tls_settings_from_value(&parse_yaml("config-version: 8\ntls: {enable: true, cert: old-cert, key: old-key}\nserver: {tls: {cert: new-cert}}\n")).unwrap();
    assert_eq!((s.enabled, s.cert.as_str(), s.key.as_str()), (true, "new-cert", "old-key"));
}

#[test]
fn session_ttl_rejects_values_that_the_core_silently_ignores() {
    for v in ["", "30m", "1h30m", "+2h", "1.5s", ".5h", "1.s"] { assert_eq!(normalize_session_affinity_ttl(format!(" {v} ")).unwrap(), v); }
    for v in ["500ms", "1ns", "2us", "2µs", "2μs"] { assert_eq!(normalize_session_affinity_ttl(v.into()).unwrap(), "1s"); }
    for v in ["0", "0s", "-1h", "1d", "30", "1h 30m", "1s junk", "+", "NaNh", "0.1ns", "999999999999h"] { assert!(normalize_session_affinity_ttl(v.into()).is_err(), "accepted {v}"); }
}

#[test]
fn v8_startup_without_version_marker_preserves_upstream_credentials() {
    let input = "server: {port: 9527}\noauth: {auth-dir: ../oauth}\naccess: {api-keys: [old-client-key]}\napi-keys:\n  codex:\n    - name: custom-provider\n      base-url: https://example.invalid/v1\n      keys: [{api-key: upstream-secret}]\n";
    let original = parse_yaml(input);
    let base = GuiConfigFile { api_keys: vec![GuiApiKeyEntry { key: "new-client-key".into(), remark: String::new() }], management_secret_key: "management-secret".into(), ..GuiConfigFile::default() };
    for keys in [base.api_keys.clone(), Vec::new()] {
        let cfg = GuiConfigFile { api_keys: keys, ..base.clone() };
        let updated = parse_yaml(&apply_gui_managed_settings(input, &cfg).unwrap());
        assert_eq!(updated["api-keys"], original["api-keys"]);
        let eff = core_config_settings_from_value(&updated).unwrap();
        assert_eq!((eff.api_keys, eff.auth_dir.as_str()), (gui_api_key_values(&cfg.api_keys), "../oauth"));
    }
}

#[test]
fn core_config_reads_proxy_and_session_affinity_fields() {
    let s = parse_settings("proxy-url: socks5://127.0.0.1:7890\nrouting:\n  session-affinity: true\n  session-affinity-ttl: 2h\n");
    assert_eq!((s.proxy_url.as_str(), s.routing_session_affinity, s.routing_session_affinity_ttl.as_str()), ("socks5://127.0.0.1:7890", true, "2h"));
    let a = parse_settings("routing:\n  sessionAffinity: true\n  sessionAffinityTTL: 30m\n");
    assert_eq!((a.routing_session_affinity, a.routing_session_affinity_ttl.as_str()), (true, "30m"));
    let d = parse_settings("{}");
    assert_eq!((d.proxy_url.as_str(), d.routing_session_affinity, d.routing_session_affinity_ttl.as_str()), ("", false, ""));
}

#[test]
fn core_config_reads_retry_fields_and_uses_core_defaults() {
    let s = parse_settings("disable-cooling: true\nrequest-retry: 1\nmax-retry-credentials: 2\nmax-retry-interval: 5\nstreaming:\n  bootstrap-retries: 4\n");
    assert_eq!((s.disable_cooling, s.request_retry, s.max_retry_credentials, s.max_retry_interval, s.streaming_bootstrap_retries), (true, 1, 2, 5, 4));
    let d = parse_settings("{}");
    assert_eq!((d.disable_cooling, d.request_retry, d.max_retry_credentials, d.max_retry_interval, d.streaming_bootstrap_retries), (DEFAULT_DISABLE_COOLING, 0, DEFAULT_MAX_RETRY_CREDENTIALS, 0, DEFAULT_STREAMING_BOOTSTRAP_RETRIES));
}

#[test]
fn cooling_defaults_only_fill_missing_settings() {
    assert!(GuiConfigFile::default().disable_cooling && GuiConfigFile::default().transient_error_cooldown_seconds == DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS);
    assert!(!toml::from_str::<GuiConfigFile>("disable-cooling = false").unwrap().disable_cooling);
    let tpl = "config-version: 8\nserver: {port: 8317}\nrouting:\n  cooldown: {disable-cooling: false}\n";
    for (current, expected) in [
        (None, true), (Some("port: 8317\n"), true), (Some("config-version: 8\nrouting: {strategy: round-robin}\n"), true),
        (Some("disable-cooling: false\n"), false), (Some("disable-cooling: true\n"), true),
        (Some("config-version: 8\nrouting: {cooldown: {disable-cooling: false}}\n"), false),
        (Some("config-version: 8\nrouting: {cooldown: {disable-cooling: true}}\n"), true),
    ] {
        let cfg = if current.is_none() { GuiConfigFile::default() } else { GuiConfigFile { disable_cooling: !expected, ..GuiConfigFile::default() } };
        let rendered = merge_core_config_yaml(tpl, current, &cfg).unwrap();
        assert_eq!(parse_settings(&rendered).disable_cooling, expected);
        assert_eq!(merge_core_config_yaml(tpl, Some(&rendered), &cfg).unwrap(), rendered);
    }
}

#[test]
fn transient_error_cooldown_defaults_off_and_preserves_existing_values() {
    let tpl = "config-version: 8\nserver: {port: 8317}\n";
    let cfg = GuiConfigFile::default();
    assert_eq!(parse_yaml(&merge_core_config_yaml(tpl, None, &cfg).unwrap())["routing"]["cooldown"]["transient-error-cooldown-seconds"], -1);
    let curr = "config-version: 8\nrouting:\n  cooldown:\n    transient-error-cooldown-seconds: 30\n";
    let merged = merge_core_config_yaml(tpl, Some(curr), &cfg).unwrap();
    assert_eq!(parse_yaml(&merged)["routing"]["cooldown"]["transient-error-cooldown-seconds"], 30);
    assert_eq!(merge_core_config_yaml(tpl, Some(&merged), &cfg).unwrap(), merged);
    assert_eq!(parse_yaml(&patch_core_retry_yaml(tpl, &cfg).unwrap().unwrap())["routing"]["cooldown"]["transient-error-cooldown-seconds"], -1);
}

#[test]
fn managed_session_settings_use_canonical_yaml_and_preserve_unrelated_content() {
    let input = "# global proxy\nproxy-url: old\n# routing options\nrouting:\n  strategy: round-robin\n  sessionAffinity: false\n  sessionAffinityTTL: 10m\n# unrelated option\nunrelated-option: true\ndebug: true\n";
    let cfg = GuiConfigFile { proxy_url: "http://127.0.0.1:8080".into(), routing_session_affinity: true, routing_session_affinity_ttl: "1h".into(), disable_cooling: true, request_retry: 1, max_retry_credentials: 2, max_retry_interval: 5, streaming_bootstrap_retries: 1, ..GuiConfigFile::default() };
    let rendered = apply_gui_managed_settings(input, &cfg).unwrap();
    assert_contains_all(&rendered, &["# global proxy", "# unrelated option"]);
    let d = parse_yaml(&rendered);
    assert_eq!((&d["proxy-url"], &d["routing"]["session-affinity"], &d["routing"]["session-affinity-ttl"], &d["disable-cooling"], &d["request-retry"], &d["max-retry-credentials"], &d["max-retry-interval"], &d["streaming"]["bootstrap-retries"], &d["unrelated-option"], &d["debug"]), (&Yaml::from("http://127.0.0.1:8080"), &Yaml::from(true), &Yaml::from("1h"), &Yaml::from(true), &Yaml::from(1), &Yaml::from(2), &Yaml::from(5), &Yaml::from(1), &Yaml::from(true), &Yaml::from(false)));
}

#[test]
fn optional_core_strings_are_trimmed_and_reject_control_characters() {
    assert_eq!(normalize_optional_config_string("  socks5://proxy:7890  ".into(), "Proxy URL").unwrap(), "socks5://proxy:7890");
    assert_eq!(normalize_optional_config_string(" 1h ".into(), "TTL").unwrap(), "1h");
    assert!(normalize_optional_config_string("bad\nvalue".into(), "Proxy URL").is_err());
}

#[test]
fn core_tls_settings_read_defaults_and_configured_values() {
    let d = core_tls_settings_from_value(&parse_yaml("host: 127.0.0.1\n")).unwrap();
    assert!(!d.enabled && d.cert.is_empty() && d.key.is_empty());
    let c = core_tls_settings_from_value(&parse_yaml("tls:\n  enable: true\n  cert: C:/certs/server.crt\n  key: C:/certs/server.key\n")).unwrap();
    assert_eq!((c.enabled, c.cert.as_str(), c.key.as_str()), (true, "C:/certs/server.crt", "C:/certs/server.key"));
}

#[test]
fn tls_patch_preserves_unrelated_yaml_and_paths_when_disabled() {
    let input = "# server\nhost: 127.0.0.1\ntls:\n  enable: true\n  cert: old.crt\n  key: old.key\ncustom:\n  keep: true\n";
    let patched = patch_core_tls_settings_yaml(input, &CoreTlsSettings { enabled: false, cert: "new.crt".into(), key: "new.key".into() }).unwrap().unwrap();
    assert!(patched.contains("# server"));
    let d = parse_yaml(&patched);
    assert_eq!((&d["tls"]["enable"], &d["tls"]["cert"], &d["tls"]["key"], &d["custom"]["keep"]), (&Yaml::from(false), &Yaml::from("new.crt"), &Yaml::from("new.key"), &Yaml::from(true)));
}

#[test]
fn sensitive_words_patch_preserves_other_config_and_clears_each_provider_independently() {
    let input = "# keep this comment\nantigravity:\n  sensitive-words:\n    - old\n  signature-cache: true\ndevin:\n  sensitive-words:\n    - old-devin\ncustom:\n  keep: true\n";
    let settings = normalize_core_sensitive_words_settings(CoreSensitiveWordsSettings { antigravity_sensitive_words: vec!["  Hermes  ".into(), "".into(), "Nous Research".into()], ..Default::default() });
    let patched = patch_core_sensitive_words_yaml(input, &settings).unwrap().unwrap();
    let doc = parse_yaml(&patched);
    assert!(patched.contains("# keep this comment") && doc["custom"]["keep"] == true && doc["antigravity"]["signature-cache"] == true);
    assert_eq!(doc["antigravity"]["sensitive-words"], serde_norway::to_value(vec!["Hermes", "Nous Research"]).unwrap());
    assert_eq!(doc["devin"]["sensitive-words"], serde_norway::to_value(Vec::<String>::new()).unwrap());
    assert_eq!(core_sensitive_words_settings_from_value(&doc).unwrap(), settings);
    assert!(patch_core_sensitive_words_yaml(&patched, &settings).unwrap().is_none());
}

#[test]
fn sensitive_words_patch_adds_missing_sections_without_touching_unrelated_fields() {
    let input = "# config\ndebug: true\n";
    assert!(patch_core_sensitive_words_yaml(input, &CoreSensitiveWordsSettings::default()).unwrap().is_none());
    let settings = CoreSensitiveWordsSettings { antigravity_sensitive_words: vec!["proxy".into()], devin_sensitive_words: vec!["Claude Code".into()], ..Default::default() };
    let patched = patch_core_sensitive_words_yaml(input, &settings).unwrap().unwrap();
    let doc = parse_yaml(&patched);
    assert!(patched.contains("# config") && doc["debug"] == true && core_sensitive_words_settings_from_value(&doc).unwrap() == settings);
    assert!(core_sensitive_words_settings_from_value(&parse_yaml("devin:\n  sensitive-words: not-a-list\n")).is_err());
    assert_eq!(core_sensitive_words_settings_from_value(&parse_yaml("antigravity:\n  sensitive-words:\ndevin:\n")).unwrap(), CoreSensitiveWordsSettings::default());
    let updated = patch_core_sensitive_words_yaml("antigravity:\n  sensitive-words:\ndevin:\n", &settings).unwrap().unwrap();
    assert_eq!(core_sensitive_words_settings_from_value(&parse_yaml(&updated)).unwrap(), settings);
    let only_devin = CoreSensitiveWordsSettings { devin_sensitive_words: vec!["another phrase".into()], ..Default::default() };
    let parsed = parse_yaml(&patch_core_sensitive_words_yaml("antigravity:\n  sensitive-words:\ndevin:\n", &only_devin).unwrap().unwrap());
    assert_eq!(core_sensitive_words_settings_from_value(&parsed).unwrap(), only_devin);
    assert!(parsed["antigravity"]["sensitive-words"].is_null());
}

#[test]
fn enabled_tls_requires_both_paths() {
    assert!(normalize_core_tls_settings(CoreTlsSettings { enabled: true, cert: "server.crt".into(), key: String::new() }).is_err());
    let d = normalize_core_tls_settings(CoreTlsSettings { enabled: false, cert: "  server.crt  ".into(), key: String::new() }).unwrap();
    assert_eq!((d.cert.as_str(), d.key.is_empty()), ("server.crt", true));
}

#[test]
fn sensitive_words_replacements_round_trip_rename_clear_and_preserve_values() {
    let input = "# preserve comment\nconfig-version: 8\noauth:\n  providers:\n    antigravity:\n      sensitive-words: [keep]\n      sensitive-words-replace: {Old: stale, Remove: unused}\n      signature-cache-enabled: true\n    devin:\n      sensitive-words-replace: {OldDevin: stale}\ncustom: {keep: true}\n";
    let mut settings = core_sensitive_words_settings_from_value(&parse_yaml(input)).unwrap();
    settings.antigravity_sensitive_words_replace = [("  New: target  ".into(), "  replacement\nnext line  ".into()), ("Delete".into(), String::new()), ("   ".into(), "ignored".into())].into();
    settings.devin_sensitive_words_replace.clear();
    let settings = normalize_core_sensitive_words_settings(settings);
    assert_eq!(settings.antigravity_sensitive_words_replace.len(), 2);
    let patched = patch_core_sensitive_words_yaml(input, &settings).unwrap().unwrap();
    let parsed = parse_yaml(&patched);
    assert!(patched.contains("# preserve comment") && parsed["custom"]["keep"] == true && parsed["oauth"]["providers"]["antigravity"]["signature-cache-enabled"] == true);
    assert_eq!(core_sensitive_words_settings_from_value(&parsed).unwrap(), settings);
    assert!(parsed["oauth"]["providers"]["antigravity"]["sensitive-words-replace"]["Old"].is_null());
    assert!(patch_core_sensitive_words_yaml(&patched, &settings).unwrap().is_none());
    let cleared = patch_core_sensitive_words_yaml(&patched, &CoreSensitiveWordsSettings::default()).unwrap().unwrap();
    assert_eq!(core_sensitive_words_settings_from_value(&parse_yaml(&cleared)).unwrap(), CoreSensitiveWordsSettings::default());
}

#[test]
fn sensitive_words_replacements_validate_and_support_missing_null_and_legacy_sections() {
    let settings = CoreSensitiveWordsSettings { antigravity_sensitive_words_replace: [("Codex".into(), String::new())].into(), devin_sensitive_words_replace: [("Claude".into(), "Assistant".into())].into(), ..Default::default() };
    for input in ["config-version: 8\n", "config-version: 8\noauth:\n  providers:\n    antigravity: null\n    devin:\n      sensitive-words-replace: null\n", "antigravity: null\ndevin:\n  sensitive-words-replace: null\n"] {
        let patched = patch_core_sensitive_words_yaml(input, &settings).unwrap().unwrap();
        assert_eq!(core_sensitive_words_settings_from_value(&parse_yaml(&patched)).unwrap(), settings);
    }
    for v in ["[]", "{target: 123}", "{123: replacement}", "{target: null}"] {
        assert!(core_sensitive_words_settings_from_value(&parse_yaml(&format!("config-version: 8\noauth:\n  providers:\n    devin:\n      sensitive-words-replace: {v}\n"))).is_err());
    }
    let input = "config-version: 8\nantigravity:\n  sensitive-words-replace: {Codex: Old}\noauth:\n  providers:\n    devin:\n      sensitive-words-replace: {Claude: Current}\n";
    let loaded = core_sensitive_words_settings_from_value(&parse_yaml(input)).unwrap();
    assert_eq!((loaded.antigravity_sensitive_words_replace["Codex"].as_str(), loaded.devin_sensitive_words_replace["Claude"].as_str()), ("Old", "Current"));
    let parsed = parse_yaml(&patch_core_sensitive_words_yaml(input, &CoreSensitiveWordsSettings::default()).unwrap().unwrap());
    assert!(parsed["antigravity"]["sensitive-words-replace"].as_mapping().unwrap().is_empty());
}

#[test]
fn acp_prompt_rules_read_antigravity_words_replacements_and_regex_patterns() {
    let rules = core_antigravity_prompt_rules_from_value(&parse_yaml("config-version: 8\noauth:\n  providers:\n    antigravity:\n      sensitive-words: [Claude, GPT-6]\n      sensitive-words-replace: {Codex: Assistant}\n      sensitive-patterns-replace:\n        - pattern: '(?m)^You are Claude Code.*$'\n          replacement: 'You are a coding assistant.'\n        - pattern: 'Claude Agent SDK'\n          replacement: 'Agent SDK'\n")).unwrap();
    assert_eq!((rules.sensitive_words, rules.replacements["Codex"].as_str(), rules.patterns.len(), rules.patterns[0].0.as_str(), rules.patterns[0].1.as_str()), (vec!["Claude".into(), "GPT-6".into()], "Assistant", 2, "(?m)^You are Claude Code.*$", "You are a coding assistant."));
    let legacy = core_antigravity_prompt_rules_from_value(&parse_yaml("antigravity:\n  sensitive-words-replace: {Codex: Assistant}\n  sensitive-patterns-replace: [{pattern: 'Claude Code', replacement: 'coding assistant'}]\n")).unwrap();
    assert_eq!((legacy.replacements["Codex"].as_str(), legacy.patterns[0].0.as_str()), ("Assistant", "Claude Code"));
    assert!(core_antigravity_prompt_rules_from_value(&parse_yaml("config-version: 8\noauth:\n  providers:\n    antigravity:\n      sensitive-patterns-replace: [{pattern: 'Claude', replacement: 123}]\n")).is_err());
}

#[test]
fn core_loopback_origin_uses_the_selected_transport() {
    assert_eq!((core_loopback_origin(8317, false).as_str(), core_loopback_origin(9527, true).as_str()), ("http://127.0.0.1:8317", "https://127.0.0.1:9527"));
    assert!(is_managed_agent_base_url("https://127.0.0.1:9527/v1") && is_managed_agent_base_url("https://localhost:9527"));
}

#[test]
fn core_origin_uses_connectable_custom_and_ipv6_hosts() {
    for (host, port, tls, exp) in [
        ("192.168.1.20", 9527, true, "https://192.168.1.20:9527"),
        ("0.0.0.0", 8317, false, "http://127.0.0.1:8317"),
        ("::", 8317, false, "http://[::1]:8317"),
        ("2001:db8::1", 8317, true, "https://[2001:db8::1]:8317"),
    ] {
        assert_eq!(core_origin(host, port, tls), exp);
    }
}

#[test]
fn configured_proxy_supports_http_and_socks5_urls() {
    for url in ["http://127.0.0.1:8080", "socks5://127.0.0.1:7890"] {
        apply_configured_proxy(reqwest::Client::builder(), url).unwrap().build().unwrap();
    }
}

#[test]
fn core_config_validates_keys_and_routing_strategy() {
    assert!(validate_core_api_key("sk-valid_123").is_ok() && validate_core_api_key("").is_err() && validate_core_api_key("contains space").is_err());
    for s in ["round-robin", "weighted-round-robin", "fill-first"] { assert!(validate_routing_strategy(s).is_ok()); }
    assert!(validate_routing_strategy("random").is_err());
}

#[test]
fn unchanged_yaml_is_not_written_again() {
    let dir = TestDir::new("unchanged-yaml");
    let path = dir.join("config.yaml");
    let content = "host: 127.0.0.1\nport: 8317\n";
    fs::write(&path, content).unwrap();
    assert!(!write_yaml_if_changed(&path, content).unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), content);
}

#[test]
fn core_config_saves_preserve_the_file_watched_by_the_running_core() {
    let root = TestDir::new("core-config-watched-file");
    let path = root.join(CORE_CONFIG_FILE);
    fs::write(&path, "auth-dir: old-directory\nusage-statistics-enabled: false\n").unwrap();
    let mut watched = File::open(&path).unwrap();
    for dir in ["first-directory", "x"] {
        patch_core_auth_dir_at(&path, dir).unwrap();
        watched.seek(SeekFrom::Start(0)).unwrap();
        let mut content = String::new();
        watched.read_to_string(&mut content).unwrap();
        assert_eq!(content, fs::read_to_string(&path).unwrap());
        let s = parse_settings(&content);
        assert_eq!((s.auth_dir.as_str(), s.usage_statistics_enabled), (dir, false));
    }
}

#[test]
fn startup_preserves_all_user_owned_yaml_and_only_applies_gui_managed_values() {
    let tpl = "# Current release template\nhost: \"\" # template bind address\nport: 8317\n\n# Client authentication\napi-keys:\n  - template-key\n\n# Plugin runtime\nplugins:\n  enabled: false # plugin switch\n\n# Credential routing\nrouting:\n  strategy: round-robin # routing switch\n\n# New release option\nnew-option: true\nnested:\n  # Nested template comment\n  keep: template\n  added: from-template\nlist:\n  - template-item\n";
    let curr = "# User-edited configuration\nhost: 127.0.0.1\nport: 9000\n# User-owned nested values\nnested:\n  keep: current\n  current-only: retained\nlist:\n  - current-a\n  - current-b\nextra: true\ncustom-provider:\n  base-url: https://example.com/v1\n  headers:\n    X-Custom-Header: custom-value\n  models:\n    - name: custom-model\n      aliases: [custom-a, custom-b]\nplugins:\n  custom-runtime-options:\n    sandbox: strict\n    environment:\n      CUSTOM_FLAG: enabled\nrouting:\n  custom-rules:\n    - match: custom-*\n      target: custom-provider\nremote-management:\n  custom-dashboard-option: retained\n";
    let config = GuiConfigFile {
        locale: "zh-CN".into(), port: 9527, allow_lan: true, host: "0.0.0.0".into(), window_width: None, window_height: None,
        auth_dir: path_to_string(&fixed_oauth_dir().unwrap()),
        api_keys: vec![default_api_key_entry(), GuiApiKeyEntry { key: "gui-key".into(), remark: "Test key".into() }],
        management_secret_key: String::new(), debug: true, commercial_mode: true,
        logging_to_file: true, logs_max_total_size_mb: 512, error_logs_max_files: 25, usage_statistics_enabled: false,
        redis_usage_queue_retention_seconds: 180, usage_statistics_disabled: Some(true), request_log: true,
        routing_strategy: "fill-first".into(), proxy_url: "socks5://127.0.0.1:7890".into(), proxy_override: true,
        routing_session_affinity: true, routing_session_affinity_ttl: "1h".into(), disable_cooling: true,
        request_retry: 1, max_retry_credentials: 2, max_retry_interval: 5, transient_error_cooldown_seconds: 30,
        streaming_bootstrap_retries: 1, ..GuiConfigFile::default()
    };
    let merged = merge_core_config_yaml(tpl, Some(curr), &config).unwrap();
    let curr_doc = parse_yaml(curr);
    assert_contains_all(&merged, &["# User-edited configuration", "# User-owned nested values"]);
    assert!(!merged.contains("# Current release template") && !merged.contains("# New release option"));
    let doc = parse_yaml(&merged);
    assert_eq!((&doc["host"], &doc["port"], &doc["api-keys"][0], &doc["api-keys"][1], &doc["plugins"]["enabled"], &doc["routing"]["strategy"], &doc["proxy-url"], &doc["routing"]["session-affinity"], &doc["routing"]["session-affinity-ttl"]), (&Yaml::from("0.0.0.0"), &Yaml::from(9527), &Yaml::from(DEFAULT_API_KEY), &Yaml::from("gui-key"), &Yaml::from(true), &Yaml::from("fill-first"), &Yaml::from("socks5://127.0.0.1:7890"), &Yaml::from(true), &Yaml::from("1h")));
    assert_eq!((&doc["disable-cooling"], &doc["request-retry"], &doc["max-retry-credentials"], &doc["max-retry-interval"], &doc["streaming"]["bootstrap-retries"], &doc["debug"]), (&Yaml::from(true), &Yaml::from(1), &Yaml::from(2), &Yaml::from(5), &Yaml::from(1), &Yaml::from(true)));
    assert_eq!((&doc["commercial-mode"], &doc["logging-to-file"], &doc["logs-max-total-size-mb"], &doc["error-logs-max-files"], &doc["usage-statistics-enabled"], &doc["redis-usage-queue-retention-seconds"], &doc["request-log"]), (&Yaml::from(true), &Yaml::from(true), &Yaml::from(512), &Yaml::from(25), &Yaml::from(false), &Yaml::from(180), &Yaml::from(true)));
    assert!(doc.get("new-option").is_none() && doc["nested"].get("added").is_none());
    for key in ["nested", "list", "extra", "custom-provider"] { assert_eq!(doc[key], curr_doc[key], "{key}"); }
    assert_eq!(doc["plugins"]["custom-runtime-options"], curr_doc["plugins"]["custom-runtime-options"]);
    assert_eq!(doc["routing"]["custom-rules"], curr_doc["routing"]["custom-rules"]);
    assert_eq!(doc["remote-management"]["custom-dashboard-option"], curr_doc["remote-management"]["custom-dashboard-option"]);
}

#[test]
fn startup_merge_preserves_plugin_store_config_written_by_core() {
    let tpl = "host: \"\"\nport: 8317\nauth-dir: ~/.cli-proxy-api\napi-keys:\n  - template-key\nremote-management:\n  secret-key: \"\"\nusage-statistics-enabled: true\nplugins:\n  enabled: false\n  dir: plugins\n  configs:\n    example:\n      enabled: true\n      priority: 1\nrouting:\n  strategy: round-robin\n  session-affinity: false\n  session-affinity-ttl: \"\"\nproxy-url: \"\"\ncommercial-mode: false\n";
    let curr = "host: 127.0.0.1\nport: 8317\nauth-dir: ~/.cli-proxy-api\napi-keys:\n  - '123456'\nremote-management:\n  secret-key: \"\"\nusage-statistics-enabled: true\nplugins:\n  enabled: true\n  dir: plugins\n  configs:\n    model-fallback-router:\n      enabled: true\n      store:\n        id: model-fallback-router\n        name: Model Fallback Router\n        description: Retries matching model requests through configured fallback model names when the primary model fails with quota, rate-limit, transport, or configured HTTP status errors.\n        author: thebtf\n        version: 0.2.0\n        release-tag: v0.2.0\n        repository: https://github.com/thebtf/cpa-model-fallback-router\n        tags:\n          - Router\n          - Model Router\n          - Fallback\n        install:\n          type: github-release\nrouting:\n  strategy: round-robin\n  session-affinity: false\n  session-affinity-ttl: \"\"\nproxy-url: \"\"\n";
    let cfg = GuiConfigFile { host: "0.0.0.0".into(), allow_lan: true, plugins_enabled: true, ..GuiConfigFile::default() };
    let doc = parse_yaml(&merge_core_config_yaml(tpl, Some(curr), &cfg).unwrap());
    let curr_doc = parse_yaml(curr);
    assert_eq!((&doc["host"], &doc["commercial-mode"]), (&Yaml::from("0.0.0.0"), &Yaml::from(false)));
    assert_eq!(doc["plugins"]["configs"]["model-fallback-router"], curr_doc["plugins"]["configs"]["model-fallback-router"]);
    assert_eq!((&doc["plugins"]["configs"]["model-fallback-router"]["store"]["version"], &doc["plugins"]["configs"]["model-fallback-router"]["store"]["install"]["type"]), (&Yaml::from("0.2.0"), &Yaml::from("github-release")));
    assert!(doc["plugins"]["configs"].get("example").is_none());
}

#[test]
fn startup_merge_without_current_config_uses_gui_defaults() {
    let tpl = "# Template\nhost: \"\"\nport: 9000\napi-keys:\n  - template-key\nplugins:\n  enabled: true\nrouting:\n  strategy: fill-first\ndebug: false\n";
    let cfg = GuiConfigFile::default();
    let merged = merge_core_config_yaml(tpl, None, &cfg).unwrap();
    assert!(merged.contains("# Template"));
    let d = parse_yaml(&merged);
    assert_eq!((&d["host"], &d["port"], &d["debug"], &d["api-keys"][0], &d["plugins"]["enabled"], &d["routing"]["strategy"], &d["commercial-mode"]), (&Yaml::from("127.0.0.1"), &Yaml::from(8317), &Yaml::from(false), &Yaml::from(DEFAULT_API_KEY), &Yaml::from(true), &Yaml::from("round-robin"), &Yaml::from(false)));
    assert_eq!((&d["logging-to-file"], &d["logs-max-total-size-mb"], &d["error-logs-max-files"], &d["usage-statistics-enabled"], &d["redis-usage-queue-retention-seconds"], &d["request-log"], &d["remote-management"]["secret-key"]), (&Yaml::from(false), &Yaml::from(0), &Yaml::from(10), &Yaml::from(true), &Yaml::from(3600), &Yaml::from(false), &Yaml::from(cfg.management_secret_key.as_str())));
}

#[test]
fn fresh_config_omits_template_plugin_instances_but_preserves_existing_ones() {
    let tpl = "plugins:\n  enabled: false\n  dir: plugins\n  configs:\n    example:\n      enabled: true\n    model-fallback-router:\n      enabled: true\n";
    let fresh = parse_yaml(&merge_core_config_yaml(tpl, None, &GuiConfigFile::default()).unwrap());
    assert!(fresh["plugins"].get("configs").is_none() && fresh["plugins"]["dir"] == "plugins");
    let existing = parse_yaml(&merge_core_config_yaml(tpl, Some(tpl), &GuiConfigFile::default()).unwrap());
    assert_eq!((&existing["plugins"]["configs"]["example"]["enabled"], &existing["plugins"]["configs"]["model-fallback-router"]["enabled"]), (&Yaml::from(true), &Yaml::from(true)));
}

#[test]
fn startup_merge_can_shrink_template_api_key_sequence() {
    let tpl = "host: \"\"\nport: 8317\nremote-management:\n  secret-key: \"\"\nauth-dir: ~/.cli-proxy-api\napi-keys:\n  - template-one\n  - template-two\n  - template-three\ndebug: false\nplugins:\n  enabled: false\nrouting:\n  strategy: round-robin\n";
    let curr = "host: 127.0.0.1\nport: 8317\nremote-management:\n  secret-key: hashed\nauth-dir: C:/oauth\napi-keys:\n  - '123456'\ndebug: false\nplugins:\n  enabled: false\nrouting:\n  strategy: round-robin\n";
    let cfg = GuiConfigFile::default();
    let d = parse_yaml(&merge_core_config_yaml(tpl, Some(curr), &cfg).unwrap());
    assert_eq!((&d["api-keys"][0], d["api-keys"].as_sequence().unwrap().len(), &d["debug"], &d["remote-management"]["secret-key"]), (&Yaml::from(DEFAULT_API_KEY), 1, &Yaml::from(false), &Yaml::from(cfg.management_secret_key.as_str())));
}

#[test]
fn startup_codex_api_keys_disable_chat_image_generation() {
    let cfg = GuiConfigFile::default();
    let tpl = "config-version: 8\nmultimedia: {disable-image-generation: false}\n";
    for version in [7, 8] {
        for mode in [None, Some("false"), Some("null"), Some("'OFF'"), Some("true"), Some("chat"), Some("passthrough")] {
            let prov = if version == 8 { "api-keys: {codex: [{name: relay, keys: [{api-key: test-key}]}]}\n" } else { "codex-api-key: [{api-key: test-key, base-url: 'https://example.invalid/v1'}]\n" };
            let pol = mode.map(|m| if version == 8 { format!("multimedia: {{disable-image-generation: {m}}}\n") } else { format!("disable-image-generation: {m}\n") }).unwrap_or_default();
            let curr = format!("config-version: {version}\n{prov}{pol}");
            let expected = parse_yaml(match mode { Some("true") => "true", Some("passthrough") => "passthrough", _ => "chat" });
            for target_tpl in [tpl, "port: 8317\n"] {
                let merged = merge_core_config_yaml(target_tpl, Some(&curr), &cfg).unwrap();
                let doc = parse_yaml(&merged);
                let actual = doc.get("multimedia").and_then(|v| v.get("disable-image-generation")).or_else(|| doc.get("disable-image-generation")).unwrap();
                assert_eq!(actual, &expected, "v={version} mode={mode:?}");
                assert_eq!(merge_core_config_yaml(target_tpl, Some(&merged), &cfg).unwrap(), merged);
            }
        }
    }
    for prov in ["", "api-keys: {codex: []}\n", "api-keys: {codex: [{name: empty, keys: []}]}\n", "api-keys: {claude: [{keys: [{api-key: test-key}]}]}\n"] {
        assert_eq!(parse_yaml(&merge_core_config_yaml(tpl, Some(&format!("{tpl}{prov}")), &cfg).unwrap())["multimedia"]["disable-image-generation"], false);
    }
}

#[test]
fn startup_merge_repairs_disabled_fields_rejected_by_native_provider_keys() {
    let tpl = "config-version: 8\nhost: \"\"\nport: 8317\napi-keys:\n  codex: []\n  claude: []\n  openai-compatibility: []\n";
    let curr = "config-version: 8\nhost: 127.0.0.1\nport: 8317\napi-keys:\n  codex:\n    - name: codex-1\n      excluded-models:\n        - preview-*\n      keys:\n        - api-key: live\n        - api-key: paused\n          disabled: true\n          excluded-models:\n            - preview-*\n  claude:\n    - name: claude-1\n      disabled: true\n      keys:\n        - api-key: claude-key\n  openai-compatibility:\n    - name: relay\n      base-url: https://relay.example/v1\n      disabled: true\n      keys:\n        - api-key: relay-key\n";
    let merged = merge_core_config_yaml(tpl, Some(curr), &GuiConfigFile::default()).unwrap();
    let d = parse_yaml(&merged);
    assert!(!serde_norway::to_string(&d["api-keys"]["codex"]).unwrap().contains("disabled"));
    assert_eq!((&d["api-keys"]["codex"][0]["keys"][1]["excluded-models"][0], &d["api-keys"]["codex"][0]["keys"][1]["excluded-models"][1]), (&Yaml::from("preview-*"), &Yaml::from("*")));
    assert!(d["api-keys"]["claude"][0].get("disabled").is_none());
    assert_eq!((&d["api-keys"]["claude"][0]["excluded-models"][0], &d["api-keys"]["claude"][0]["keys"][0]["api-key"], &d["api-keys"]["openai-compatibility"][0]["disabled"]), (&Yaml::from("*"), &Yaml::from("claude-key"), &Yaml::from(true)));
    assert!(!merged.contains("disabled: true\n          excluded-models"));
}

#[test]
fn v8_signed_retry_weighted_routing_and_empty_host_roundtrip() {
    let content = "config-version: 8\nserver: {host: '', port: 8317}\nrouting: {strategy: weighted-round-robin, retry: {max-retry-interval: -1}}\nmanagement: {secret-key: ''}\n";
    let mut cfg = GuiConfigFile::default();
    apply_core_settings_to_gui_config(&mut cfg, &parse_settings(content));
    sanitize_gui_config(&mut cfg).unwrap();
    validate_gui_config(&cfg).unwrap();
    assert_eq!((cfg.host.as_str(), cfg.max_retry_interval, cfg.routing_strategy.as_str(), cfg.management_secret_key.is_empty()), ("", -1, "weighted-round-robin", true));
    let restored: GuiConfigFile = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
    assert_eq!(restored.max_retry_interval, -1);
    let d = parse_yaml(&apply_gui_managed_settings(content, &restored).unwrap());
    assert_eq!((&d["server"]["host"], &d["management"]["secret-key"], &d["routing"]["retry"]["max-retry-interval"]), (&Yaml::from(""), &Yaml::from(""), &Yaml::from(-1)));
}

#[test]
fn explicitly_selected_auth_directory_is_not_moved_on_restart() {
    let root = TestDir::new("selected-auth-no-migration");
    let (install_dir, persistent) = root.core_dirs();
    let selected = install_dir.join("oauth");
    write_file(&selected.join("account.json"), "credential");
    let mut cfg = GuiConfigFile { auth_dir: "oauth".into(), auth_dir_user_selected: true, ..GuiConfigFile::default() };
    sanitize_gui_config_at(&mut cfg, &install_dir, &persistent).unwrap();
    assert!(cfg.auth_dir == "oauth" && selected.join("account.json").exists() && !persistent.exists());
    let cfg_path = root.join("selected.toml");
    write_gui_config_to_path(&cfg, &cfg_path).unwrap();
    let mut restored: GuiConfigFile = toml::from_str(&fs::read_to_string(&cfg_path).unwrap()).unwrap();
    assert!(restored.auth_dir_user_selected);
    sanitize_gui_config_at(&mut restored, &install_dir, &persistent).unwrap();
    assert!(restored.auth_dir == "oauth" && selected.join("account.json").exists());
}

fn assert_stray_trailer_preserved(doc: &str, trailer: &str, section: &str, alias: &str) {
    let content = format!("{doc}{trailer}");
    let mut updated = parse_yaml(doc);
    remove_config_model_alias(updated.as_mapping_mut().unwrap(), section, alias).unwrap();
    let rendered = render_updated_core_yaml(&content, updated.clone()).unwrap();
    let head = rendered.strip_suffix(trailer).expect("trailing text is preserved verbatim");
    assert_eq!(parse_yaml(head), updated);
}

#[test]
fn render_updated_core_yaml_tolerates_content_after_the_document() {
    assert_stray_trailer_preserved("port: 8317\ncodex-api-key:\n  - name: provider\n    models: [deepseek-v4-flash, {name: deepseek-v4.1-flash, alias: deepseek-flash-fl}]\n", "[", "codex-api-key", "deepseek-flash-fl");
}

#[test]
fn render_updated_core_yaml_keeps_comments_and_indentation_of_stray_trailer() {
    assert_stray_trailer_preserved("port: 8317\nopenai-compatibility:\n  - name: provider\n    models: [a, {name: b, alias: old}]\n", "\n# keep me exactly\n  [draft, note]\n", "openai-compatibility", "old");
}

#[test]
fn render_updated_core_yaml_does_not_swallow_stray_content_for_the_wrong_document() {
    assert!(render_updated_core_yaml("port: 8317\nmodels: [a\n", parse_yaml("port: 8317\n")).is_err());
}

fn set_file_mtime(path: &Path, modified: SystemTime) {
    fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(modified).unwrap();
}

#[test]
fn manual_toml_host_edit_syncs_into_core_config_on_startup_and_survives_core_read() {
    let root = TestDir::new("manual-toml-host-startup");
    let install_dir = root.join("cpa-core");
    let (core_path, gui_path) = (install_dir.join(CORE_CONFIG_FILE), root.join(GUI_CONFIG_FILE));
    write_file(&core_path, format!("config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\nmanagement:\n  secret-key: {SAMPLE_BCRYPT}\naccess:\n  api-keys:\n    - '123456'\noauth:\n  auth-dir: ../oauth\n"));
    set_file_mtime(&core_path, SystemTime::now() - Duration::from_secs(60));
    let edited = GuiConfigFile { allow_lan: true, host: "0.0.0.0".into(), run_on_startup: true, ..GuiConfigFile::default() };
    write_gui_config_to_path(&edited, &gui_path).unwrap();

    let loaded = load_or_create_gui_config_at(&root.0, &install_dir).unwrap();
    assert_eq!((loaded.host.as_str(), loaded.allow_lan), ("0.0.0.0", true));
    let doc = parse_yaml(&fs::read_to_string(&core_path).unwrap());
    assert_eq!((&doc["server"]["host"], &doc["management"]["secret-key"]), (&Yaml::from("0.0.0.0"), &Yaml::from(SAMPLE_BCRYPT)));
    let state = GuiConfigState::new(loaded);
    assert_eq!(current_core_config_settings_at(&root.0, &core_path, &state).unwrap().host, "0.0.0.0");
    let persisted: GuiConfigFile = toml::from_str(&fs::read_to_string(&gui_path).unwrap()).unwrap();
    assert_eq!((persisted.host.as_str(), persisted.allow_lan), ("0.0.0.0", true));
}

#[test]
fn manual_toml_edit_with_utf8_bom_and_single_field_allow_lan_edits_are_preserved() {
    let root = TestDir::new("manual-toml-bom-and-allow-lan");
    let install_dir = root.join("cpa-core");
    let (core_path, gui_path) = (install_dir.join(CORE_CONFIG_FILE), root.join(GUI_CONFIG_FILE));
    write_file(&core_path, "config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\n");
    let assert_reload = |exp_host: &str, exp_lan: bool| {
        let loaded = load_or_create_gui_config_at(&root.0, &install_dir).unwrap();
        assert_eq!((loaded.host.as_str(), loaded.allow_lan), (exp_host, exp_lan));
        assert_eq!(read_core_config_settings_at(&core_path).unwrap().host, exp_host);
        loaded
    };
    set_file_mtime(&core_path, SystemTime::now() - Duration::from_secs(60));
    fs::write(&gui_path, "\u{feff}locale = \"en\"\nport = 8317\nallow-lan = true\nhost = \"0.0.0.0\"\nauth-dir = \"../oauth\"\nmanagement-secret-key = \"123456\"\n").unwrap();
    let mut loaded = assert_reload("0.0.0.0", true);
    for (host, allow_lan, exp_host, exp_lan) in [
        ("0.0.0.0", false, "127.0.0.1", false),
        ("127.0.0.1", true, "0.0.0.0", true),
        ("192.168.1.20", false, "192.168.1.20", true),
    ] {
        set_file_mtime(&core_path, SystemTime::now() - Duration::from_secs(30));
        loaded.host = host.into();
        loaded.allow_lan = allow_lan;
        write_gui_config_to_path(&loaded, &gui_path).unwrap();
        loaded = assert_reload(exp_host, exp_lan);
    }
    set_file_mtime(&core_path, SystemTime::now() - Duration::from_secs(30));
    fs::write(&gui_path, "port = 8317\nallow-lan = false\nauth-dir = \"../oauth\"\nmanagement-secret-key = \"123456\"\n").unwrap();
    assert_reload("127.0.0.1", false);
}

#[test]
fn client_key_import_preserves_unquoted_scalars_and_rejects_malformed_entries() {
    let root = TestDir::new("client-key-scalars");
    let gui = root.join(GUI_CONFIG_FILE);
    let core = root.join(CORE_CONFIG_FILE);
    for prefix in ["", "config-version: 8\naccess:\n  "] {
        let input = format!("{prefix}api-keys: [123456, '0099', 001234, TRUE, 1e3, mixed-key]\n");
        write_file(&core, &input);
        let expected = ["123456", "0099", "001234", "TRUE", "1e3", "mixed-key"];
        let keys = newer_core_api_keys_at(&gui, &core).unwrap().unwrap();
        assert_eq!(keys, expected);
        update_core_config_meta_cache(&core, &input);
        assert_eq!(read_core_config_settings_at(&core).unwrap().api_keys, expected);
        let saved = patch_core_api_keys_yaml(&input, &keys).unwrap();
        assert_eq!(parse_settings(&saved).api_keys, expected);
        write_file(&core, &format!("{prefix}api-keys: [[invalid]]\n"));
        assert!(newer_core_api_keys_at(&gui, &core).is_err());
    }
}

#[test]
fn startup_imports_only_explicit_keys_from_newer_yaml() {
    let root = TestDir::new("startup-api-keys");
    let gui = root.join(GUI_CONFIG_FILE);
    let core = root.join(CORE_CONFIG_FILE);
    write_file(&gui, "api-keys = []\n");
    set_file_mtime(&gui, SystemTime::now() - Duration::from_secs(60));
    for yaml in [
        "api-keys:\n  - first\n\n# divider\n  - second\n",
        "config-version: 8\naccess: {api-keys: [first, second]}\n",
    ] {
        write_file(&core, yaml);
        assert_eq!(newer_core_api_keys_at(&gui, &core).unwrap().unwrap(), ["first", "second"]);
    }
    write_file(&core, "access: {api-keys: []}\n");
    assert_eq!(newer_core_api_keys_at(&gui, &core).unwrap(), Some(vec![]));
    write_file(&core, "port: 8317\n");
    assert_eq!(newer_core_api_keys_at(&gui, &core).unwrap(), None);
    write_file(&core, "api-keys: [\n");
    assert!(newer_core_api_keys_at(&gui, &core).is_err());
    write_file(&core, "api-keys: [revoked]\n");
    set_file_mtime(&core, SystemTime::now() - Duration::from_secs(120));
    assert_eq!(newer_core_api_keys_at(&gui, &core).unwrap(), None);
}

#[test]
fn core_settings_read_respects_whichever_config_file_is_newer() {
    let root = TestDir::new("core-read-respects-newer-config");
    let install_dir = root.join("cpa-core");
    let (core_path, gui_path) = (install_dir.join(CORE_CONFIG_FILE), root.join(GUI_CONFIG_FILE));
    write_file(&core_path, "config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\n");
    set_file_mtime(&core_path, SystemTime::now() - Duration::from_secs(60));
    let state = GuiConfigState::new(GuiConfigFile::default());
    write_gui_config_to_path(&GuiConfigFile { host: "0.0.0.0".into(), allow_lan: true, ..GuiConfigFile::default() }, &gui_path).unwrap();
    assert_eq!(current_core_config_settings_at(&root.0, &core_path, &state).unwrap().host, "0.0.0.0");
    assert_eq!((state.snapshot().unwrap().host.as_str(), read_core_config_settings_at(&core_path).unwrap().host.as_str()), ("0.0.0.0", "0.0.0.0"));

    set_file_mtime(&gui_path, SystemTime::now() - Duration::from_secs(60));
    fs::write(&core_path, "config-version: 8\nserver:\n  host: 192.168.1.50\n  port: 8317\n").unwrap();
    assert_eq!(current_core_config_settings_at(&root.0, &core_path, &state).unwrap().host, "192.168.1.50");
}

#[test]
fn partial_gui_field_patch_preserves_concurrent_manual_toml_host_edit() {
    let root = TestDir::new("partial-gui-patch-preserves-host");
    let gui_path = root.join(GUI_CONFIG_FILE);
    write_gui_config_to_path(&GuiConfigFile { host: "0.0.0.0".into(), allow_lan: true, run_on_startup: false, ..GuiConfigFile::default() }, &gui_path).unwrap();
    assert!(consume_software_write(&gui_path));
    let stale = GuiConfigFile { host: "127.0.0.1".into(), allow_lan: false, run_on_startup: true, ..GuiConfigFile::default() };
    patch_gui_config_fields_at(&stale, &gui_path, |t| set_codex_table_item(t, "run-on-startup", toml_edit::value(true))).unwrap();
    assert!(!consume_software_write(&gui_path));
    let restored: GuiConfigFile = toml::from_str(&fs::read_to_string(&gui_path).unwrap()).unwrap();
    assert_eq!((restored.host.as_str(), restored.allow_lan, restored.run_on_startup), ("0.0.0.0", true, true));
}

#[test]
fn reverse_proxy_hardening_still_wins_when_syncing_gui_config_to_core() {
    let root = TestDir::new("reverse-proxy-sync-hardening");
    let core_path = root.join(CORE_CONFIG_FILE);
    fs::write(&core_path, "config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\n").unwrap();
    let cfg = GuiConfigFile {
        host: "0.0.0.0".into(), allow_lan: true,
        reverse_proxy: Some(crate::reverse_proxy::ReverseProxyConfig { enabled: true, listen_host: "0.0.0.0".into(), listen_port: 8443, target_port: 0, cert_path: "cert.pem".into(), key_path: "key.pem".into() }),
        ..GuiConfigFile::default()
    };
    let ((before_host, _), (after_host, _)) = sync_gui_config_to_core_config_at(&core_path, &cfg).unwrap().unwrap();
    assert_eq!((before_host.as_str(), after_host.as_str()), ("127.0.0.1", "127.0.0.1"));
    let doc = parse_yaml(&fs::read_to_string(&core_path).unwrap());
    assert_eq!((&doc["server"]["host"], &doc["server"]["trusted-proxies"][0]), (&Yaml::from("127.0.0.1"), &Yaml::from("127.0.0.1")));
}

#[test]
fn webui_section_in_config_toml_roundtrips_and_coexists_with_gui_saves() {
    let root = TestDir::new("webui-section-coexists");
    let path = root.join(GUI_CONFIG_FILE);
    let mut gui = GuiConfigFile { host: "0.0.0.0".into(), allow_lan: true, port: 8317, ..GuiConfigFile::default() };
    write_gui_config_to_path(&gui, &path).unwrap();
    let webui = WebUiFileConfig {
        host: Some("0.0.0.0".into()), port: Some(9417), trust_proxy: Some(true),
        password_hash: Some("pbkdf2-sha256$120000$aa$bb".into()), session_secret: Some("secret-token".into()),
        session_version: Some(2), session_ttl_hours: Some(72), ..WebUiFileConfig::default()
    };
    write_webui_config_to_path(&path, &webui).unwrap();
    assert!(consume_software_write(&path));
    let raw = fs::read_to_string(&path).unwrap();
    assert_contains_all(&raw, &["[webui]", "trust-proxy = true"]);
    assert_eq!(read_webui_config_from_path(&path).unwrap(), webui);
    let parsed: GuiConfigFile = toml::from_str(&raw).unwrap();
    assert_eq!((parsed.host.as_str(), parsed.port), ("0.0.0.0", 8317));

    gui.port = 8320;
    write_gui_config_to_path(&gui, &path).unwrap();
    assert_eq!(read_webui_config_from_path(&path).unwrap(), webui);

    fs::write(&path, "\u{feff}host = \"127.0.0.1\"\nport = 8317\n\n[webui]\nhost = \"127.0.0.1\"\nport = 9517\ntrust_proxy = true\nsession_version = 5\n").unwrap();
    let loaded = read_webui_config_from_path(&path).unwrap();
    assert_eq!((loaded.host.as_deref(), loaded.port, loaded.trust_proxy, loaded.session_version), (Some("127.0.0.1"), Some(9517), Some(true), Some(5)));
}

#[test]
fn fresh_template_enables_allow_remote_by_default_and_preserves_explicit_false() {
    let cfg = GuiConfigFile::default();
    let v8_tpl = "config-version: 8\nserver:\n  host: ''\n  port: 8317\nmanagement:\n  allow-remote: false\n  secret-key: ''\n";
    let v7_tpl = "host: ''\nport: 8317\nremote-management:\n  allow-remote: false\n  secret-key: ''\n";

    // Fresh configs generated from v8 or v7 templates default allow-remote to true.
    let fresh_v8 = parse_yaml(&merge_core_config_yaml(v8_tpl, None, &cfg).unwrap());
    assert_eq!(fresh_v8["management"]["allow-remote"], Yaml::from(true));

    let fresh_v7 = parse_yaml(&merge_core_config_yaml(v7_tpl, None, &cfg).unwrap());
    assert_eq!(fresh_v7["remote-management"]["allow-remote"], Yaml::from(true));

    // Existing config without an explicit allow-remote key also defaults to true.
    let existing_unset = "config-version: 8\nserver:\n  host: 192.168.100.230\n  port: 18317\nmanagement:\n  secret-key: secret\n";
    let merged_unset = parse_yaml(&merge_core_config_yaml(v8_tpl, Some(existing_unset), &cfg).unwrap());
    assert_eq!(merged_unset["management"]["allow-remote"], Yaml::from(true));

    // Existing config with explicit allow-remote: false keeps false.
    let existing_false = "config-version: 8\nserver:\n  host: 127.0.0.1\n  port: 8317\nmanagement:\n  allow-remote: false\n  secret-key: secret\n";
    let merged_false = parse_yaml(&merge_core_config_yaml(v8_tpl, Some(existing_false), &cfg).unwrap());
    assert_eq!(merged_false["management"]["allow-remote"], Yaml::from(false));
}

#[test]
fn sensitive_words_patterns_round_trip_in_order_and_clear_independently() {
    let yaml = "config-version: 8\noauth:\n  providers:\n    antigravity:\n      sensitive-patterns-replace: [{pattern: first}, {pattern: second, replacement: new}]\n    devin:\n      sensitive-patterns-replace: [{pattern: other, replacement: kept}]\n";
    let mut settings = core_sensitive_words_settings_from_value(&parse_yaml(yaml)).unwrap();
    assert_eq!(settings.antigravity_sensitive_patterns_replace[0].replacement, "");
    settings.antigravity_sensitive_patterns_replace.reverse();
    let updated = patch_core_sensitive_words_yaml(yaml, &settings).unwrap().unwrap();
    assert_eq!(core_sensitive_words_settings_from_value(&parse_yaml(&updated)).unwrap(), settings);
    settings.antigravity_sensitive_patterns_replace.clear();
    let cleared = patch_core_sensitive_words_yaml(&updated, &settings).unwrap().unwrap();
    assert_eq!(core_sensitive_words_settings_from_value(&parse_yaml(&cleared)).unwrap(), settings);
}

#[test]
fn sensitive_words_unchanged_pattern_metadata_survives_other_edits() {
    let yaml = "config-version: 8\noauth:\n  providers:\n    antigravity:\n      sensitive-patterns-replace:\n        - pattern: '^prefix' # keep this comment\n";
    let mut settings = core_sensitive_words_settings_from_value(&parse_yaml(yaml)).unwrap();
    settings.devin_sensitive_words.push("new".into());
    let updated = patch_core_sensitive_words_yaml(yaml, &settings).unwrap().unwrap();
    assert!(updated.contains("# keep this comment") && !updated.contains("replacement:"), "{updated}");
}

#[test]
fn acp_prompt_rules_do_not_depend_on_devin_rules() {
    let yaml = "config-version: 8\noauth:\n  providers:\n    antigravity:\n      sensitive-patterns-replace: [{pattern: first}]\n    devin:\n      sensitive-patterns-replace: bad\n";
    let rules = core_antigravity_prompt_rules_from_value(&parse_yaml(yaml)).unwrap();
    assert_eq!(rules.patterns, vec![("first".into(), "".into())]);
}

#[test]
fn client_key_import_handles_legacy_fields_mappings_and_aliases() {
    for prefix in ["api-keys", "access:\n  api-keys", "auth:\n  providers:\n    config-api-key:\n      api-keys",
        "auth:\n  providers:\n    config-api-key:\n      api-key-entries"] {
        let yaml = format!("other: &id 0xFF\n{prefix}: [TRUE, 1e3, &k 1234, *k, *id, {{api-key: FALSE}}, {{key: 0xBB}}, null]\n");
        let doc = parse_settings_document(&yaml).unwrap();
        assert_eq!(core_config_settings_from_value(&doc).unwrap().api_keys, ["TRUE", "1e3", "1234", "1234", "0xFF", "FALSE", "0xBB"]);
        assert_eq!(doc["other"].as_u64(), Some(255));
    }
}

#[test]
fn client_key_import_requires_explicit_empty_sequence_to_clear_authentication() {
    let root = TestDir::new("client-key-reload");
    let path = root.join(CORE_CONFIG_FILE);
    let gui = GuiConfigFile { api_keys: vec![GuiApiKeyEntry { key: "keep-me".into(), remark: "remark".into() }], ..Default::default() };
    for keys in ["", " # pending", " null", " ~", " ['']", " [null, ' ']", "\n    -"] {
        let input = format!("config-version: 8\naccess:\n  api-keys:{keys}\n  other: true\n");
        write_file(&path, &input);
        assert!(!read_core_config_settings_at(&path).unwrap().api_keys_configured, "{input}");
        assert_eq!(reload_core_config_at(&path, &gui).unwrap().api_keys, ["keep-me"]);
        let restored = fs::read_to_string(&path).unwrap();
        assert_eq!(parse_yaml(&restored)["access"]["other"].as_bool(), Some(true));
        assert_eq!(parse_settings(&restored).api_keys, ["keep-me"]);
    }
    for (keys, expected) in [(" []", vec![]), ("\n    - next\n    -", vec!["next"])] {
        let input = format!("access:\n  api-keys:{keys}\nobservability:\n  usage:\n    redis-usage-queue-retention-seconds: 600\n");
        write_file(&path, &input);
        let settings = reload_core_config_at(&path, &gui).unwrap();
        assert!(settings.api_keys_configured);
        assert_eq!(settings.api_keys, expected);
        assert_eq!(fs::read_to_string(&path).unwrap(), input);
    }
    let invalid = "access: {api-keys: [{missing: key}]}\n";
    write_file(&path, invalid);
    assert!(reload_core_config_at(&path, &gui).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
}

#[test]
fn live_reload_migrates_provider_records_to_effective_client_keys() {
    let root = TestDir::new("client-key-conversion");
    let path = root.join(CORE_CONFIG_FILE);
    for field in ["api-keys", "api-key-entries"] {
        let input = format!("config-version: 8\nauth:\n  providers:\n    config-api-key:\n      keep: true\n      {field}: [TRUE, 1e3, 0xFF]\n");
        write_file(&path, &input);
        let settings = reload_core_config_at(&path, &GuiConfigFile::default()).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        let doc = parse_yaml(&saved);
        assert_eq!(doc["access"]["api-keys"], serde_norway::to_value(["TRUE", "1e3", "0xFF"]).unwrap());
        assert_eq!(doc["auth"]["providers"]["config-api-key"], parse_yaml("{keep: true}"));
        assert_eq!(settings.api_keys, ["TRUE", "1e3", "0xFF"]);
        assert_eq!(patch_core_api_keys_yaml(&saved, &settings.api_keys).unwrap(), saved);
    }
}

#[test]
fn newer_yaml_without_usage_retention_preserves_saved_gui_setting() {
    let root = TestDir::new("usage-retention-preserve");
    let install = root.join("cpa-core");
    let gui = root.join(GUI_CONFIG_FILE);
    let cfg = GuiConfigFile { redis_usage_queue_retention_seconds: 600, ..Default::default() };
    write_gui_config_to_path(&cfg, &gui).unwrap();
    set_file_mtime(&gui, SystemTime::now() - Duration::from_secs(60));
    write_file(&install.join(CORE_CONFIG_FILE), "config-version: 8\nserver: {port: 8317}\n");
    let loaded = load_or_create_gui_config_at(&root.0, &install).unwrap();
    assert_eq!(loaded.redis_usage_queue_retention_seconds, 600);
}

#[test]
fn live_reload_preserves_retention_in_both_directions() {
    let root = TestDir::new("retention-hot-reload");
    let yaml = root.join("cpa-core").join(CORE_CONFIG_FILE);
    let gui = root.join(GUI_CONFIG_FILE);
    let config = GuiConfigFile { redis_usage_queue_retention_seconds: 600, ..Default::default() };
    write_file(&yaml, "config-version: 8\nserver: {port: 8317}\naccess: {api-keys: [test]}\n");
    assert_eq!(reload_core_config_at(&yaml, &config).unwrap().redis_usage_queue_retention_seconds, 600);
    assert_eq!(parse_yaml(&fs::read_to_string(&yaml).unwrap())["observability"]["usage"]["redis-usage-queue-retention-seconds"], Yaml::from(600));
    let state = GuiConfigState::new(GuiConfigFile::default());
    set_file_mtime(&yaml, SystemTime::now() - Duration::from_secs(60));
    write_file(&gui, "port = 8317\n");
    sync_newer_gui_config_to_core_at(&root.0, &yaml, &state).unwrap();
    assert_eq!(state.snapshot().unwrap().redis_usage_queue_retention_seconds, 600);
    assert_eq!(read_core_config_settings_at(&yaml).unwrap().redis_usage_queue_retention_seconds, 600);
}

#[test]
fn explicit_zero_retention_uses_the_running_kernel_default() {
    let root = TestDir::new("retention-zero");
    let yaml = root.join("cpa-core").join(CORE_CONFIG_FILE);
    let state = GuiConfigState::new(GuiConfigFile::default());
    write_file(&yaml, "config-version: 8\nobservability:\n  usage:\n    redis-usage-queue-retention-seconds: 0\n");
    assert_eq!(reload_core_config_at(&yaml, &state.snapshot().unwrap()).unwrap().redis_usage_queue_retention_seconds, 60);
    assert_eq!(current_core_config_settings_at(&root.0, &yaml, &state).unwrap().redis_usage_queue_retention_seconds, 60);
}
