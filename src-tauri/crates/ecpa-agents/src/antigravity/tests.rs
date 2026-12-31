use super::*;
use std::ffi::OsStr;

const CLI: AgentClient = AgentClient::AntigravityCli;

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        let path = crate::unique_test_temp_path("cpa-antigravity-test");
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn paths(&self) -> Vec<PathBuf> { config_paths(CLI.id(), &self.0).unwrap() }
    fn save(&self, path: &Path, value: &Value) {
        assert!(path.starts_with(&self.0));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    }
    fn parsed(&self, path: &Path) -> Value { parse(path, read_optional_text(path).unwrap().as_deref()).unwrap() }
    fn apply(&self, model: &str) {
        let paths = self.paths();
        apply_agent_configuration(CLI, &self.0, 8317, "test-key", model, &[], None).unwrap();
        assert_eq!(inspect_antigravity_config(CLI, &paths, 8317, "test-key").unwrap(), (true, Some(model.into())));
    }
}
impl Drop for Home {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[test]
fn antigravity_cli_paths_targets_and_template() {
    let home = Home::new();
    assert_eq!(antigravity_config_paths(CLI, &home.0), [home.0.join(".gemini/antigravity-cli/cpa-settings.json"), home.0.join(".gemini/antigravity-cli/cpa-connection.json")]);
    let targets = agent_launch_targets(CLI, Some(Path::new("fixture")), None, false);
    assert!(targets.len() == 1 && targets[0].id == "cli" && should_probe_primary_agent_executable_version(CLI));

    let updates = build_agent_template_updates(AgentDefaultConfiguration {
        client: CLI, home: &home.0, port: 8317, api_key: "key", model: "model", models: &[],
        codex_catalog: None, oauth_configuration: false, claude_code_model_mappings: None, claude_desktop_model_mappings: None,
    }).unwrap();
    let paths = home.paths();
    assert_eq!(updates.len(), 2);
    prepare_config_updates("antigravity-cli", &paths, &config_images(&paths).unwrap(), &updates, true).unwrap();
}

#[test]
fn antigravity_updates_disable_backup_and_removal_preserve_external_settings() {
    let home = Home::new();
    let paths = home.paths();
    let original = json!({
        "modelProvider": "original", "colorScheme": "dark",
        "customModelsConfig": {"customModels": {"User Model": {"modelName": "user"}, LEGACY_MODEL_LABEL: {"modelName": "original", "maxTokens": 123}}}
    });
    home.save(&paths[0], &original);
    home.apply("model-one");
    let status = inspect_agent_config_with_executables(CLI, &home.0, 8317, "test-key", None, None);
    assert_eq!(status.current_base_url.as_deref(), Some("http://127.0.0.1:8317"));
    assert_eq!(status.current_api_key.as_deref(), Some("test-key"));
    let applied = config_images(&paths).unwrap();
    home.apply("model-one");
    assert_eq!(config_images(&paths).unwrap(), applied);
    let mut current = home.parsed(&paths[0]);
    current["user-added"] = json!({"keep": [1, 2]});
    home.save(&paths[0], &current);
    home.apply("model-two");
    assert!(!inspect_antigravity_config(CLI, &paths, 8318, "test-key").unwrap().0 && !inspect_antigravity_config(CLI, &paths, 8317, "other-key").unwrap().0);
    clear_agent_managed_configuration(CLI, &home.0, 8317).unwrap();
    let mut expected = original;
    expected["user-added"] = json!({"keep": [1, 2]});
    assert!(home.parsed(&paths[0]) == expected && !paths[1].exists() && !antigravity_has_marker(CLI, &paths).unwrap());

    let bh = Home::new();
    bh.apply("model-one");
    let (bpaths, snap, backup) = (bh.paths(), config_images(&bh.paths()).unwrap(), create_backup("antigravity-cli", &bh.0).unwrap());
    bh.apply("model-two");
    test_restore_backup(CLI, &bh.0, &backup.id);
    assert_eq!(config_images(&bpaths).unwrap(), snap);
    clear_agent_managed_configuration(CLI, &bh.0, 8317).unwrap();

    let rh = Home::new();
    rh.apply("model-one");
    let rpaths = antigravity_config_paths(CLI, &rh.0);
    let mut settings = rh.parsed(&rpaths[0]);
    settings["externalSetting"] = json!(42);
    rh.save(&rpaths[0], &settings);
    let removals = prepare_antigravity_removal(CLI, &rpaths).unwrap();
    assert_eq!(parse(&rpaths[0], Some(std::str::from_utf8(removals[0].1.as_ref().unwrap()).unwrap())).unwrap(), json!({"externalSetting": 42}));
    assert!(removals[1].1.is_none());
}

#[test]
fn antigravity_rejects_malformed_containers_and_managed_option_overrides() {
    for input in [json!({"customModelsConfig": []}), json!({"customModelsConfig": {"customModels": false}})] {
        let home = Home::new();
        home.save(&home.paths()[0], &input);
        assert!(build_antigravity_updates(CLI, &home.0, "http://127.0.0.1:8317", "test-key", "model-one", &[], false).is_err());
    }
    let home = Home::new();
    for option in ["--model", "--gemini_dir", "--model=other", "--gemini_dir=elsewhere", "--settings", "--settings=xyz", "--server",
        "--no-server=false", "--app_data_dir=other", "--remote-agent", "-settings=other"] {
        assert!(validate_managed_antigravity_arguments(&[option.into()]).is_err());
        let mut args = vec![std::ffi::OsString::from("cpa")];
        args.extend(antigravity_cli_helper_arguments(&home.0, Path::new("agy")).into_iter().map(Into::into));
        args.push(option.into());
        assert!(antigravity_helper_command(&args).unwrap_err().contains("cannot be overridden"));
    }
    validate_managed_antigravity_arguments(&["--cpa-antigravity-cli".into(), "--cpa-copilot-cli".into(), "--portable-update-helper".into(), "--model-name=literal".into()]).unwrap();
    assert!(!antigravity_helper_requested(&["cpa".into(), "ordinary".into(), "--cpa-antigravity-cli".into()]));
}

#[test]
fn antigravity_cli_helper_uses_managed_credentials_and_model() {
    let home = Home::new();
    home.apply("model-one");
    let binary = home.0.join(if cfg!(windows) { "AppData/Local/agy/bin/agy.exe" } else { ".local/bin/agy" });
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(&binary, []).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&binary, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let extra = ["--print=hello", "", "two words 日本語 $(literal); & | %PATH% !bang!", "a\"b", "C:\\Work files\\", "--verbose", "--verbose"];
    let mut args = vec![std::ffi::OsString::from("cpa")];
    args.extend(antigravity_cli_helper_arguments(&home.0, &binary).into_iter().map(Into::into));
    args.extend(extra.iter().map(|s| (*s).into()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut cmd = antigravity_helper_command(&args).unwrap();
    assert_eq!(Path::new(cmd.get_program()), binary.as_path());
    let gdir = format!("--gemini_dir={}", home.0.join(".gemini").display());
    let session = path_to_string(&home.paths()[0]);
    let expected_args: Vec<&OsStr> = [gdir.as_str(), "--app_data_dir=antigravity-cli-cpa", "--no-server", "--settings", &session]
        .into_iter().chain(extra).map(OsStr::new).collect();
    assert_eq!(cmd.get_args().collect::<Vec<_>>(), expected_args);
    let web_args = ["cpa".into(), "--cpa-antigravity-cli".into(), home.0.clone().into_os_string(), "--config-dir".into(),
        home.paths()[0].parent().unwrap().as_os_str().to_owned(), "-p".into(), "test".into()];
    let web_cmd = antigravity_helper_command(&web_args).unwrap();
    assert_eq!(web_cmd.get_program(), binary.as_os_str());
    assert_eq!(web_cmd.get_args().take(5).collect::<Vec<_>>(), &expected_args[..5]);
    let vars: std::collections::HashMap<_, _> = cmd.get_envs().collect();
    assert_eq!(vars[OsStr::new("AGY_ADC_AUTH")], None);
    assert_eq!((vars[OsStr::new("GEMINI_API_KEY")], vars[OsStr::new("GOOGLE_GEMINI_BASE_URL")], vars[OsStr::new("GOOGLE_API_KEY")]),
        (Some(OsStr::new("test-key")), Some(OsStr::new("http://127.0.0.1:8317")), None));
    #[cfg(unix)]
    {
        fs::write(&binary, "#!/bin/sh\nprintf '%s\\0' \"$@\"; printf '%s\\0' \"$GEMINI_API_KEY\" \"$GOOGLE_GEMINI_BASE_URL\" \"${GOOGLE_API_KEY-unset}\"\n").unwrap();
        let expected: Vec<String> = cmd.get_args().map(|v| v.to_str().unwrap().to_string()).chain(["test-key".into(), "http://127.0.0.1:8317".into(), "unset".into()]).collect();
        let output = cmd.output().unwrap();
        assert!(output.status.success());
        let received: Vec<String> = output.stdout.strip_suffix(&[0]).unwrap().split(|&b| b == 0).map(|v| String::from_utf8(v.to_vec()).unwrap()).collect();
        assert_eq!(received, expected);
    }
    let paths = antigravity_config_paths(CLI, &home.0);
    let valid = fs::read_to_string(&paths[1]).unwrap();
    for key in ["apiKey", "baseUrl", "model", "provider"] {
        let mut conn: Value = serde_json::from_str(&valid).unwrap();
        conn[key] = json!("");
        home.save(&paths[1], &conn);
        assert!(antigravity_helper_command(&args).is_err(), "{key}");
    }
    fs::write(&paths[1], valid).unwrap();
    home.save(&paths[0], &json!({"modelProvider": "other"}));
    assert!(antigravity_helper_command(&args).is_err());
}


#[test]
fn multi_model_catalog_syncs_defaults_aliases_and_removals_without_touching_personal_settings() {
    let home = Home::new();
    let paths = home.paths();
    let personal = paths[0].with_file_name("settings.json");
    home.save(&personal, &json!({"model": "Personal", "trustedWorkspaces": ["my-workspace"]}));
    let original = fs::read(&personal).unwrap();
    let models = parse_agent_model_options(&json!({"data":[
        {"id":"first"}, {"id":"FIRST"}, {"id":"real-model", "alias":"team/alias"}, {"id":"third"}
    ]})).unwrap();
    apply_agent_configuration(CLI, &home.0, 8317, "test-key", "team/alias", &models, None).unwrap();
    let mut settings = home.parsed(&paths[0]);
    assert_eq!(settings["model"], "CPA - team/alias");
    assert_eq!(settings["customModelsConfig"]["customModels"], json!({
        "CPA - first": {"modelName":"first"}, "CPA - team/alias": {"modelName":"team/alias"},
        "CPA - third": {"modelName":"third"}
    }));
    assert!(!settings.to_string().contains("test-key"));
    assert_eq!(home.parsed(&paths[1])["models"], json!(["team/alias","first","third"]));
    assert_eq!(inspect_antigravity_config(CLI, &paths, 8317, "test-key").unwrap(), (true, Some("team/alias".into())));
    settings["customModelsConfig"]["customModels"]["CPA - first"]["modelName"] = json!("wrong");
    home.save(&paths[0], &settings);
    assert!(!inspect_antigravity_config(CLI, &paths, 8317, "test-key").unwrap().0);
    apply_agent_configuration(CLI, &home.0, 8317, "test-key", "first", &models[..2], None).unwrap();
    let updated = home.parsed(&paths[0]);
    assert_eq!(updated["model"], "CPA - first");
    assert_eq!(updated["customModelsConfig"]["customModels"].as_object().unwrap().len(), 2);
    assert!(updated["customModelsConfig"]["customModels"].get("CPA - third").is_none());
    assert_eq!(fs::read(&personal).unwrap(), original);
    clear_agent_managed_configuration(CLI, &home.0, 8317).unwrap();
    assert_eq!(fs::read(personal).unwrap(), original);
}

#[test]
fn legacy_migration_restores_original_provider_and_preserves_user_edits() {
    for clear in [false, true] {
        let home = Home::new();
        let paths = home.paths();
        let old = [paths[0].with_file_name("settings.json"), paths[1].clone()];
        let mut original = json!({"modelProvider":"gemini","model":"Personal","colorScheme":"dark",
            "customModelsConfig":{"customModels":{LEGACY_MODEL_LABEL:{"modelName":"previous"}}}});
        home.save(&old[0], &original);
        let before = config_images(&old).unwrap();
        let mut legacy = original.clone();
        legacy["customModelsConfig"]["customModels"][LEGACY_MODEL_LABEL]["modelName"] = json!("old");
        let conn = json!({"provider":MANAGED_AGENT_PROVIDER_ID, "model":"old","baseUrl":"http://127.0.0.1:8317","apiKey":"test-key"});
        let after = vec![(old[0].clone(), Some(legacy.to_string().into_bytes())), (old[1].clone(), Some(conn.to_string().into_bytes()))];
        commit_config(CLI.id(), &old, &before, &after, "update", Some("old".into())).unwrap();
        legacy["colorScheme"] = json!("light");
        home.save(&old[0], &legacy);
        assert!(!inspect_antigravity_config(CLI, &paths, 8317, "test-key").unwrap().0);
        if !clear { home.apply("new"); }
        original["colorScheme"] = json!("light");
        assert_eq!(home.parsed(&old[0]), if clear { legacy } else { original.clone() });
        clear_agent_managed_configuration(CLI, &home.0, 8317).unwrap();
        assert_eq!(home.parsed(&old[0]), original);
        assert!(!paths[0].exists() && !paths[1].exists());
    }
}

#[test]
fn legacy_without_snapshot_only_removes_matching_fields() {
    for id in ["old", "user-changed"] {
        let home = Home::new();
        let paths = home.paths();
        let personal = paths[0].with_file_name("settings.json");
        let value = json!({"modelProvider":"gemini","model":"personal",
            "customModelsConfig":{"customModels":{LEGACY_MODEL_LABEL:{"modelName":id}}}});
        home.save(&personal, &value);
        home.save(&paths[1], &json!({"provider":MANAGED_AGENT_PROVIDER_ID, "model":"old"}));
        home.apply("new");
        assert_eq!(home.parsed(&personal), if id == "old" { json!({"model":"personal"}) } else { value });
    }
}

#[test]
fn helper_uses_configured_directory_and_executable_outside_detection_scope() {
    let home = Home::new();
    let dir = home.0.join("custom config");
    let binary = home.0.join("custom agy");
    fs::write(&binary, []).unwrap();
    let mut args = vec![std::ffi::OsString::from("cpa")];
    AGENT_CONFIG_DIRECTORIES.sync_scope([(CLI.id().to_string(), path_to_string(&dir))].into(), || {
        home.apply("abc");
        args.extend(antigravity_cli_helper_arguments(&home.0, &binary).into_iter().map(Into::into));
    });
    let command = antigravity_helper_command(&args).unwrap();
    assert_eq!(command.get_program(), binary.as_os_str());
    assert_eq!(command.get_args().last(), Some(dir.join(SESSION_FILE).as_os_str()));
}
