use super::*;
use serde_json::json;

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        let path = crate::unique_test_temp_path("cpa-backups");
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn paths(&self, client: &str) -> Vec<PathBuf> { config_paths(client, &self.0).unwrap() }
    fn apply(&self, client: AgentClient, model: &str) -> Result<AgentConfigActionResult, String> {
        self.apply_with(client, 8317, "test-secret", model)
    }
    fn apply_with(&self, client: AgentClient, port: u16, key: &str, model: &str) -> Result<AgentConfigActionResult, String> {
        let (cat, map) = (catalog(model), ClaudeDesktopModelMappings::all(model));
        apply_agent_configuration_with_oauth(client, &self.0, port, key, model, AgentConfigurationOptions {
            models: &models(), codex_catalog: Some(&cat), oauth_configuration: false,
            claude_code_model_mappings: Some(&map),
            claude_desktop_model_mappings: (client == AgentClient::ClaudeDesktop).then_some(&map),
        })
    }
    fn template(&self, client: AgentClient) -> Result<AgentConfigActionResult, String> {
        let (cat, map) = (catalog("gpt-one"), ClaudeDesktopModelMappings::all("gpt-one"));
        reset_agent_configuration_to_default_with_oauth(AgentDefaultConfiguration {
            client, home: &self.0, port: 8317, api_key: "test-secret", model: "gpt-one",
            models: &models(), codex_catalog: Some(&cat), oauth_configuration: false,
            claude_code_model_mappings: Some(&map),
            claude_desktop_model_mappings: (client == AgentClient::ClaudeDesktop).then_some(&map),
        })
    }
    fn clear(&self, client: AgentClient, port: u16) -> Result<AgentConfigActionResult, String> {
        clear_agent_managed_configuration(client, &self.0, port)
    }
}
impl Drop for Home {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn save(path: &Path, content: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}
fn imgs(paths: &[PathBuf]) -> Images { config_images(paths).unwrap() }
fn parsed(path: &Path) -> Value { parse(path, text(read_agent_bytes(path).unwrap().as_deref()).unwrap()).unwrap() }
fn json_file(path: &Path) -> Value { serde_json::from_slice(&fs::read(path).unwrap()).unwrap() }
fn set_custom(paths: &[PathBuf], key: &str, val: Value) {
    for p in paths {
        let mut root = parsed(p);
        root[key] = val.clone();
        save(p, render(p, &root).unwrap());
    }
}
fn save_pkg(path: &Path, payload: BackupVersion, checksum: Option<String>) {
    let checksum = checksum.unwrap_or_else(|| sha256_bytes(&serde_json::to_vec(&payload).unwrap()));
    save(path, serde_json::to_vec(&BackupPackage { payload, checksum }).unwrap());
}
fn models() -> Vec<AgentModelOption> {
    ["gpt-one", "gpt-two"].into_iter().map(|name| AgentModelOption {
        input_modalities: None, reasoning_levels: Vec::new(), harness_metadata: None,
        name: name.into(), alias: None, is_alias: false, context_window: Some(200_000),
    }).collect()
}
fn catalog(model: &str) -> String {
    let runtime = codex_catalog::parse_runtime_models(&json!({"models":[{"id":model}]})).unwrap();
    codex_catalog::prepare_catalog(&runtime).unwrap().json
}
fn clients() -> Vec<AgentClient> {
    use AgentClient::*;
    [ClaudeCode, ClaudeDesktop, Codex, OpenCode, OpenClaw, Hermes, DeepSeekHarness, ZCode, WorkBuddy, KimiCode, GrokBuild, Omp]
        .into_iter().filter(|c| c.supported_platform()).collect()
}

#[test]
fn all_client_updates_preserve_custom_settings_and_create_no_backups() {
    for client in clients() {
        let home = Home::new();
        home.apply(client, "gpt-one").unwrap_or_else(|e| panic!("{} initial: {e}", client.id()));
        let paths = home.paths(client.id());
        set_custom(&paths, "custom", json!({"nested": {"array": [1, "two", false], "secret": "keep-me"}}));
        home.apply(client, "gpt-two").unwrap_or_else(|e| panic!("{} update: {e}", client.id()));
        for p in &paths { assert_eq!(parsed(p)["custom"]["nested"]["secret"], "keep-me", "{}", client.id()); }
        let before = imgs(&paths);
        assert_eq!(home.apply(client, "gpt-two").unwrap().outcome, "unchanged", "{}", client.id());
        assert_eq!(before, imgs(&paths));
        assert!(!agent_data_directory(&paths).unwrap().join("backups").exists());
    }
}

#[test]
fn codex_catalog_reset_removes_managed_fields_and_preserves_extensions_on_disk() {
    for sync in [false, true] {
        let home = Home::new();
        home.apply(AgentClient::Codex, "gpt-6-astra").unwrap();
        let (paths, cat_path) = (home.paths("codex"), codex_model_catalog_path(&home.0));
        let runtime = codex_catalog::parse_runtime_models(&json!({"models": [{"id": "gpt-6-astra"}]})).unwrap();
        let defaults = codex_catalog::prepare_catalog(&runtime).unwrap();
        let mut expected: Value = serde_json::from_str(&defaults.json).unwrap();
        assert!(expected["models"][0].get("effective_context_window_percent").is_none());
        expected["custom"] = json!({"keep": true});
        expected["models"][0]["extensions"] = json!({"headers": {"custom": "keep"}, "options": [1, 2]});
        let mut customized = expected.clone();
        customized["models"][0]["effective_context_window_percent"] = json!(80);
        save(&cat_path, serde_json::to_vec(&customized).unwrap());
        let before = imgs(&paths);
        let update = || if sync {
            sync_codex_model_catalog_if_configured(&home.0, 8317, "test-secret", &defaults.models, &defaults.json).unwrap()
        } else {
            home.apply(AgentClient::Codex, "gpt-6-astra").unwrap().outcome == "updated"
        };
        assert!(update(), "sync={sync}");
        assert_eq!(json_file(&cat_path), expected, "sync={sync}");
        for (p, bytes) in before { if p != cat_path { assert_eq!(read_agent_bytes(&p).unwrap(), bytes); } }
        let restored = imgs(&paths);
        assert!(!update(), "a repeated reset must be a no-op, sync={sync}");
        assert_eq!(imgs(&paths), restored);
        assert_eq!(test_backup_count(AgentClient::Codex, &home.0), 0);
    }
}

#[test]
fn all_templates_repair_corrupt_files_and_restore_exact_manual_backup() {
    for client in clients() {
        let home = Home::new();
        home.template(client).unwrap_or_else(|e| panic!("{}: {e}", client.id()));
        let paths = home.paths(client.id());
        set_custom(&paths, "custom", json!({"keep": true}));
        let original = imgs(&paths);
        let version = create_backup(client.id(), &home.0).unwrap();
        assert!(version.restorable, "{}: {:?}", client.id(), version.error);
        for p in &paths { save(p, b"{{broken test-secret"); }
        let broken = imgs(&paths);
        assert!(!home.apply(client, "gpt-two").unwrap_err().contains("test-secret") && imgs(&paths) == broken);
        home.template(client).unwrap();
        for p in &paths { assert!(parsed(p).get("custom").is_none()); }
        test_restore_backup(client, &home.0, &version.id);
        assert_eq!((original, test_backup_count(client, &home.0)), (imgs(&paths), 1));
    }
}

#[test]
fn backup_restores_absence_and_does_not_touch_other_files_or_versions() {
    for client in clients() {
        let home = Home::new();
        let paths = home.paths(client.id());
        save(&paths[0], render(&paths[0], &json!({"custom":"original"})).unwrap());
        let original = imgs(&paths);
        let (first, second) = (create_backup(client.id(), &home.0).unwrap(), create_backup(client.id(), &home.0).unwrap());
        assert_ne!(first.id, second.id);
        let unrelated = paths[0].parent().unwrap().join("unmanaged.txt");
        save(&unrelated, "untouched");
        home.template(client).unwrap();
        test_restore_backup(client, &home.0, &first.id);
        assert_eq!(original, imgs(&paths));
        delete_backup(client.id(), &home.0, &first.id).unwrap();
        assert_eq!((original, fs::read_to_string(&unrelated).unwrap()), (imgs(&paths), "untouched".into()));
        assert_eq!(list_backups(client.id(), &home.0).unwrap().versions[0].id, second.id);
    }
}

#[test]
fn backup_formats_corrupt_files_legacy_history_and_path_errors() {
    let home = Home::new();
    let paths = home.paths("codex");
    for raw in [b"invalid test-secret".to_vec(), vec![0xff, 0xfe, 0x00]] {
        save(&paths[0], &raw);
        let b = create_backup("codex", &home.0).unwrap();
        assert!(!b.restorable && !b.error.as_ref().unwrap().contains("test-secret"));
        assert_eq!(read_version("codex", &paths, &b.id).unwrap().files[0].bytes, Some(raw));
        assert!(preview("codex", &paths, &b.id).is_err());
        delete_backup("codex", &home.0, &b.id).unwrap();
    }
    let wh = Home::new();
    let wpaths = wh.paths("workbuddy");
    let orig = b"[\n  {\"id\":\"user-model\",\"apiKey\":\"private-key\"}\n]\n";
    save(&wpaths[0], orig);
    let wb = create_backup("workbuddy", &wh.0).unwrap();
    assert!(wb.restorable);
    wh.apply(AgentClient::WorkBuddy, "gpt-one").unwrap();
    wh.template(AgentClient::WorkBuddy).unwrap();
    test_restore_backup(AgentClient::WorkBuddy, &wh.0, &wb.id);
    assert_eq!(fs::read(&wpaths[0]).unwrap(), orig);

    for (client, restorable) in [("claude-code", false), ("opencode", true), ("openclaw", true), ("pi", false)] {
        let ch = Home::new();
        let cpaths = ch.paths(client);
        save(&cpaths[0], "// JSON5\n{custom:'keep'}\n");
        let b = create_backup(client, &ch.0).unwrap();
        assert_eq!(b.restorable, restorable, "{client}");
        assert_eq!(read_version(client, &cpaths, &b.id).unwrap().files[0].bytes, Some(b"// JSON5\n{custom:'keep'}\n".to_vec()));
    }
    let oh = Home::new();
    let opaths = oh.paths("opencode");
    let old = opaths[0].parent().unwrap().join(".cpa-config-history/opencode/old/1.json");
    let legacy = opaths[0].with_file_name(format!("{}.cpa-gui.backup", opaths[0].file_name().unwrap().to_str().unwrap()));
    save(&old, "old history");
    save(&legacy, "old backup");
    assert!(list_backups("opencode", &oh.0).unwrap().versions.is_empty());
    oh.apply(AgentClient::OpenCode, "gpt-one").unwrap();
    assert_eq!((fs::read_to_string(old).unwrap(), fs::read_to_string(legacy).unwrap()), ("old history".into(), "old backup".into()));

    let dh = Home::new();
    let dpaths = dh.paths("codex");
    fs::create_dir_all(&dpaths[0]).unwrap();
    assert!(config_images(&dpaths).is_err());
}

#[test]
fn damaged_packages_traversal_previews_and_unwritable_backup_dir() {
    let home = Home::new();
    let paths = home.paths("codex");
    let b = create_backup("codex", &home.0).unwrap();
    let pkg_path = version_path("codex", &paths, &b.id).unwrap();
    let package: BackupPackage = serde_json::from_slice(&fs::read(&pkg_path).unwrap()).unwrap();
    for tampering in ["checksum", "path", "missing", "hash", "mapping"] {
        let mut changed = package.payload.clone();
        match tampering {
            "path" => changed.files[0].path = home.0.join("outside"),
            "missing" => { changed.files.pop(); }
            "hash" => changed.files[0].bytes = Some(b"secret".to_vec()),
            "mapping" => changed.mappings = Some(ClaudeDesktopModelMappings::all("other")),
            _ => {}
        }
        save_pkg(&pkg_path, changed, matches!(tampering, "checksum" | "mapping").then(|| "wrong".into()));
        assert!(preview("codex", &paths, &b.id).is_err() && !list_backups("codex", &home.0).unwrap().versions[0].restorable);
    }
    save(&pkg_path, "not a package");
    assert_eq!(list_backups("codex", &home.0).unwrap().versions.len(), 1);
    for id in ["../escape", "..\\escape", "C:/escape", "", "1/2"] {
        assert!(delete_backup("codex", &home.0, id).is_err() && read_version("codex", &paths, id).is_err());
    }
    delete_backup("codex", &home.0, &b.id).unwrap();

    let ph = Home::new();
    let ppaths = ph.paths("codex");
    ph.apply(AgentClient::Codex, "gpt-one").unwrap();
    let pb = create_backup("codex", &ph.0).unwrap();
    ph.apply(AgentClient::Codex, "gpt-two").unwrap();
    let first = preview("codex", &ppaths, &pb.id).unwrap().0;
    assert!(!serde_json::to_string(&first).unwrap().contains("test-secret"));
    save(&ppaths[0], "invalid test-secret");
    let next = preview("codex", &ppaths, &pb.id).unwrap().0;
    assert_ne!(first.revision, next.revision);
    let mut ver = read_version("codex", &ppaths, &pb.id).unwrap();
    ver.created_at = "2020-01-01T00:00:00Z".into();
    save_pkg(&version_path("codex", &ppaths, &pb.id).unwrap(), ver, None);
    assert_ne!(next.revision, preview("codex", &ppaths, &pb.id).unwrap().0.revision);

    let uh = Home::new();
    let data = agent_data_directory(&uh.paths("codex")).unwrap();
    save(&data.join("backups"), "blocked");
    uh.apply(AgentClient::Codex, "gpt-one").unwrap();
    assert!(create_backup("codex", &uh.0).is_err());
    uh.apply(AgentClient::Codex, "gpt-two").unwrap();
    sync_codex_model_catalog_if_configured(&uh.0, 8317, "test-secret", &models(), &catalog("gpt-two")).unwrap();
    clear_codex_config_files(&uh.0).unwrap();
    uh.template(AgentClient::Codex).unwrap();
    assert_eq!(fs::read_to_string(data.join("backups")).unwrap(), "blocked");
}

#[test]
fn clear_integration_needs_no_backup_and_removes_state_for_each_client() {
    for client in clients().into_iter().filter(|&c| c != AgentClient::Codex) {
        let home = Home::new();
        let paths = home.paths(client.id());
        home.apply(client, "gpt-one").unwrap();
        set_custom(&paths, "user_setting", json!({"keep": true}));
        let state = agent_state_path(&paths).unwrap();
        save(&state, "old state without a usable backup");
        let extra = match client {
            AgentClient::ClaudeDesktop => Some(desktop_mapping_path(&paths).unwrap()),
            AgentClient::DeepSeekHarness => Some(deepseek_harness_catalog_state_path(&paths).unwrap()),
            _ => None,
        };
        if let Some(p) = &extra { save(p, "stale state"); }
        let manual = paths[0].with_extension("manual.bak");
        save(&manual, "keep manual backup");
        assert!(!home.clear(client, 8317).unwrap().enabled, "{}", client.id());
        assert!(!state.exists() && extra.is_none_or(|p| !p.exists()));
        assert_eq!(fs::read_to_string(manual).unwrap(), "keep manual backup");
        assert!(!agent_has_managed_marker(client, &paths).unwrap());
        for p in &paths { assert_eq!(parsed(p)["user_setting"], json!({"keep": true}), "{}", client.id()); }
        let again = home.clear(client, 8317).unwrap();
        assert!(!again.enabled && again.changed_files.is_empty(), "{}", client.id());
        assert!(list_backups(client.id(), &home.0).unwrap().versions.is_empty());
        home.apply(client, "gpt-two").unwrap();
        assert!(agent_has_managed_marker(client, &paths).unwrap());
    }
}

#[test]
fn clear_integration_client_specific_preservation_and_endpoints() {
    let zh = Home::new();
    let zpaths = zh.paths("zcode");
    let zorig = json!({"schemaVersion": 1, "config": {
        "providerConfigRules": {"providerRules": [{"providerId": "other", "providerName": "Other", "config": {
            "group": "standard-personal", "access": {"type": "api-key", "apiKey": "other-secret"},
            "api": {"type": "anthropic-messages", "baseUrl": "https://example.com/api"}, "personalModelIds": ["other-model"]
        }}]},
        "modelConfigRules": {"providerModelRules": [], "manualProviderModelRules": []},
        "defaultModelSelection": {"providerId": "other", "modelId": "other-model"}
    }});
    save(&zpaths[0], render(&zpaths[0], &zorig).unwrap());
    zh.apply(AgentClient::ZCode, "gpt-one").unwrap();
    let applied = parsed(&zpaths[0]);
    assert_eq!((&applied["config"]["defaultModelSelection"]["providerId"], applied["config"]["providerConfigRules"]["providerRules"].as_array().unwrap().len()),
        (&json!("cpa-gui"), 2));
    zh.clear(AgentClient::ZCode, 8317).unwrap();
    assert_eq!(parsed(&zpaths[0]), zorig);

    let (ch, cc) = (Home::new(), AgentClient::ClaudeCode);
    let cpaths = ch.paths("claude-code");
    let orig = json!({"permissions": {"allow": ["Read"]}, "env": {"KEEP": "yes", "ANTHROPIC_CUSTOM_MODEL_OPTION_2": "user-model"}});
    save(&cpaths[0], orig.to_string());
    ch.apply(cc, "gpt-one").unwrap();
    ch.clear(cc, 8317).unwrap();
    assert_eq!(parsed(&cpaths[0]), orig);

    ch.apply(cc, "gpt-one").unwrap();
    let mut edited = parsed(&cpaths[0]);
    edited["model"] = json!("user-model");
    save(&cpaths[0], edited.to_string());
    ch.clear(cc, 8317).unwrap();
    assert_eq!(parsed(&cpaths[0])["model"], "user-model");

    let external = r#"{"env":{"ANTHROPIC_BASE_URL":"https://api.example.com","ANTHROPIC_AUTH_TOKEN":"other"},"model":"external"}"#;
    save(&cpaths[0], external);
    ch.clear(cc, 8317).unwrap();
    assert_eq!(fs::read_to_string(&cpaths[0]).unwrap(), external);

    for url in [
        "http://localhost:11434", "http://127.0.0.1:11434", "http://127.0.0.1:83170",
        "http://127.0.0.1:8317/other-proxy", "http://127.0.0.1:8317?route=other", "http://127.0.0.1:8317#other",
        "http://other:secret@127.0.0.1:8317", "http://127.0.0.1.example.com:8317", "https://127.0.0.1:8317",
    ] {
        let raw = json!({"model": "local-model", "permissions": {"allow": ["Read"]},
            "env": {"ANTHROPIC_BASE_URL": url, "ANTHROPIC_AUTH_TOKEN": "other-key", "ANTHROPIC_MODEL": "local-model"}}).to_string();
        save(&cpaths[0], &raw);
        assert!(ch.clear(cc, 8317).unwrap().changed_files.is_empty() && fs::read_to_string(&cpaths[0]).unwrap() == raw, "{url}");
    }
    for (port, auto_mode) in [(8317, "0"), (9527, "1")] {
        let url = format!("http://127.0.0.1:{port}/");
        let original = json!({"env":{"KEEP":"yes", "CLAUDE_CODE_AUTO_MODE_SERVER": auto_mode}});
        save(&cpaths[0], build_claude_agent_config(Some(&original.to_string()), &url, "test-secret", "gpt-one", &models(), None).unwrap());
        ch.clear(cc, port).unwrap();
        assert_eq!(parsed(&cpaths[0]), original);
    }
    for url in ["https://[::1]:9527", "https://192.168.1.10:9527"] {
        save(&cpaths[0], build_claude_agent_config(None, url, "test-secret", "gpt-one", &models(), None).unwrap());
        assert_eq!(prepare_claude_code_managed_removal(&cpaths, url).unwrap(), vec![(cpaths[0].clone(), None)], "{url}");
    }
}

#[test]
fn claude_auto_mode_is_optional_and_survives_repair_and_disconnect() {
    let client = AgentClient::ClaudeCode;
    for setting in [None, Some(json!("0")), Some(json!("1"))] {
        let home = Home::new();
        let path = &home.paths(client.id())[0];
        home.apply(client, "gpt-one").unwrap();
        let mut config = parsed(path);
        assert!(config["env"].get(CLAUDE_CODE_AUTO_MODE_SERVER_ENV).is_none());
        if let Some(value) = &setting {
            config["env"][CLAUDE_CODE_AUTO_MODE_SERVER_ENV] = value.clone();
            save(path, config.to_string());
        }
        assert!(inspect_claude_agent_config(path, 8317, "test-secret").unwrap().0);
        assert!(!inspect_claude_agent_config(path, 8317, "new-key").unwrap().0);
        home.apply_with(client, 8317, "new-key", "gpt-two").unwrap();
        assert!(inspect_claude_agent_config(path, 8317, "new-key").unwrap().0);
        assert_eq!(parsed(path)["env"].get(CLAUDE_CODE_AUTO_MODE_SERVER_ENV), setting.as_ref());
        home.clear(client, 8317).unwrap();
        assert_eq!(parsed(path)["env"].get(CLAUDE_CODE_AUTO_MODE_SERVER_ENV), setting.as_ref());
    }
}

#[test]
fn claude_auto_mode_legacy_override_restores_original_unless_deleted() {
    let client = AgentClient::ClaudeCode;
    for deleted in [false, true] {
        let home = Home::new();
        let paths = home.paths(client.id());
        let path = &paths[0];
        let original = json!({"env": {"CLAUDE_CODE_AUTO_MODE_SERVER": "1", "KEEP": "yes"}});
        save(path, original.to_string());
        let mut legacy = json!({"env": {
            "ANTHROPIC_BASE_URL": "http://127.0.0.1:8317", "ANTHROPIC_AUTH_TOKEN": "test-secret",
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY": "1", "CLAUDE_CODE_AUTO_MODE_SERVER": "0", "KEEP": "yes"
        }});
        let after = vec![(path.clone(), Some(legacy.to_string().into_bytes()))];
        commit_config(client.id(), &paths, &imgs(&paths), &after, "update", None).unwrap();
        if deleted {
            legacy["env"].as_object_mut().unwrap().remove(CLAUDE_CODE_AUTO_MODE_SERVER_ENV);
            save(path, legacy.to_string());
        }
        assert!(inspect_claude_agent_config(path, 8317, "test-secret").unwrap().0);
        home.apply(client, "gpt-two").unwrap();
        let auto_mode = CLAUDE_CODE_AUTO_MODE_SERVER_ENV;
        assert_eq!(parsed(path)["env"].get(auto_mode), legacy["env"].get(auto_mode));
        home.clear(client, 8317).unwrap();
        assert_eq!(parsed(path), if deleted { json!({"env": {"KEEP": "yes"}}) } else { original });
    }
}

#[test]
fn claude_custom_fields_survive_update_close_and_reconnect() {
    let check = |client: AgentClient, idx: usize, set: fn(&mut Value), get: fn(&Value) -> &Value, val: Value, removed: &[&str]| {
        if !client.supported_platform() { return; }
        let home = Home::new();
        let paths = home.paths(client.id());
        home.apply(client, "gpt-one").unwrap();
        let mut connected = parsed(&paths[idx]);
        set(&mut connected);
        save(&paths[idx], render(&paths[idx], &connected).unwrap());
        home.apply(client, "gpt-two").unwrap();
        assert_eq!(get(&parsed(&paths[idx])), &val);
        home.clear(client, 8317).unwrap();
        let closed = parsed(&paths[idx]);
        assert_eq!(get(&closed), &val);
        for ptr in removed { assert!(closed.pointer(ptr).is_none(), "{ptr}"); }
        home.apply(client, "gpt-one").unwrap();
        assert_eq!(get(&parsed(&paths[idx])), &val);
    };
    check(AgentClient::ClaudeCode, 0,
        |v| v["env"]["CLAUDE_CODE_SUBAGENT_MODEL"] = json!("user-subagent-model"),
        |v| &v["env"]["CLAUDE_CODE_SUBAGENT_MODEL"], json!("user-subagent-model"), &["/model", "/env/ANTHROPIC_BASE_URL"]);
    check(AgentClient::ClaudeDesktop, 2,
        |v| v["coworkEgressAllowedHosts"] = json!(["*"]),
        |v| &v["coworkEgressAllowedHosts"], json!(["*"]), &["/inferenceGatewayBaseUrl"]);
}

#[test]
fn clear_integration_handles_inline_mixed_and_empty_toml_tables() {
    let cases = [
        (AgentClient::GrokBuild, "# custom settings\nmodels = { default = \"cpa-gui/gpt-one\", keep = true }\nmodel = { \"cpa-gui/gpt-one\" = { model = \"gpt-one\", base_url = \"http://127.0.0.1:8317/v1\", api_key = \"test-secret\" }, other = { model = \"other\", api_key = \"keep-secret\" } }\n",
            Some(json!({"models":{"keep":true},"model":{"other":{"model":"other","api_key":"keep-secret"}}}))),
        (AgentClient::GrokBuild, "# custom settings\nmodel = { \"cpa-gui/gpt-one\" = { model = \"gpt-one\" }, other = { model = \"other\" } }\n[models]\ndefault = \"other\"\n",
            Some(json!({"models":{"default":"other"},"model":{"other":{"model":"other"}}}))),
        (AgentClient::KimiCode, "default_model = \"cpa-gui/gpt-one\"\n# custom settings\nproviders = { \"cpa-gui\" = { type = \"openai\", base_url = \"http://127.0.0.1:8317/v1\", api_key = \"test-secret\" }, other = { api_key = \"keep-secret\" } }\nmodels = { \"cpa-gui/gpt-one\" = { provider = \"cpa-gui\", model = \"gpt-one\" }, other = { provider = \"other\", model = \"other\" } }\n",
            Some(json!({"providers":{"other":{"api_key":"keep-secret"}},"models":{"other":{"provider":"other","model":"other"}}}))),
        (AgentClient::KimiCode, "# custom settings\ndefault_model = \"other\"\nproviders = { \"cpa-gui\" = { api_key = \"test-secret\" }, other = { api_key = \"keep-secret\" } }\n[models.\"cpa-gui/gpt-one\"]\nprovider = \"cpa-gui\"\nmodel = \"gpt-one\"\n[models.other]\nprovider = \"other\"\nmodel = \"other\"\n",
            Some(json!({"default_model":"other","providers":{"other":{"api_key":"keep-secret"}},"models":{"other":{"provider":"other","model":"other"}}}))),
        (AgentClient::GrokBuild, "models = { default = \"cpa-gui/gpt-one\" }\nmodel = { \"cpa-gui/gpt-one\" = { model = \"gpt-one\", api_key = \"test-secret\" } }\n", None),
        (AgentClient::KimiCode, "default_model = \"cpa-gui/gpt-one\"\nproviders = { \"cpa-gui\" = { api_key = \"test-secret\" } }\nmodels = { \"cpa-gui/gpt-one\" = { provider = \"cpa-gui\", model = \"gpt-one\" } }\n", None),
    ];
    for (client, content, expected) in cases {
        let home = Home::new();
        let paths = home.paths(client.id());
        save(&paths[0], content);
        let res = home.clear(client, 8317).unwrap();
        if let Some(exp) = expected {
            assert!(!res.enabled && res.changed_files == vec![path_to_string(&paths[0])]);
            let rendered = fs::read_to_string(&paths[0]).unwrap();
            assert_eq!(parse(&paths[0], Some(&rendered)).unwrap(), exp);
            assert!(rendered.contains("# custom settings") && !agent_has_connection_evidence(client, &paths).unwrap());
            assert!(home.clear(client, 8317).unwrap().changed_files.is_empty());
        } else { assert!(!paths[0].exists()); }
    }
}

#[test]
fn clear_integration_and_partial_writes_reject_invalid_and_roll_back() {
    let dh = Home::new();
    let dpaths = dh.paths("deepseek-harness");
    dh.apply(AgentClient::DeepSeekHarness, "gpt-one").unwrap();
    save(&dpaths[1], "refs: [invalid");
    let before = imgs(&dpaths);
    assert!(dh.clear(AgentClient::DeepSeekHarness, 8317).is_err() && imgs(&dpaths) == before);

    let ch = Home::new();
    let cpaths = ch.paths("claude-code");
    ch.apply(AgentClient::ClaudeCode, "gpt-one").unwrap();
    let state = agent_state_path(&cpaths).unwrap();
    save(&state, "legacy state");
    let (before, after) = (imgs(&cpaths), cpaths.iter().map(|p| (p.clone(), None)).collect());
    let mut first = true;
    let err = commit_config_with_writer("claude-code", &cpaths, &before, &after, "clear-integration", None, None, &mut |c, im| {
        write_config_images(c, im)?;
        if std::mem::take(&mut first) { Err("injected failure".into()) } else { Ok(()) }
    }).unwrap_err();
    assert!(err.contains("rolled back") && imgs(&cpaths) == before && fs::read_to_string(state).unwrap() == "legacy state");

    let home = Home::new();
    let paths = home.paths("codex");
    save(&paths[0], "model = 'old'\n");
    let before = imgs(&paths);
    let mut after = before.clone();
    after[0].1 = Some(b"model = 'new'\n".to_vec());
    after[1].1 = Some(b"{}".to_vec());
    for silent in [false, true] {
        let mut first = true;
        let err = commit_config_with_writer("codex", &paths, &before, &after, "update", None, None, &mut |c, im| {
            if std::mem::take(&mut first) {
                write_config_images(c, &vec![im[0].clone()])?;
                return if silent { Ok(()) } else { Err("failure secret-token".into()) };
            }
            write_config_images(c, im)
        }).unwrap_err();
        assert!(err.contains("rolled back") && !err.contains("secret-token") && before == imgs(&paths));
    }
    let err = commit_config_with_writer("codex", &paths, &before, &after, "update", None, None, &mut |_, _| Err("secret-token".into())).unwrap_err();
    assert!(err.contains("rollback both failed") && !err.contains("secret-token") && list_backups("codex", &home.0).unwrap().versions.is_empty());
    save(&paths[0], "external = true");
    assert!(commit_config("codex", &paths, &before, &after, "update", None).unwrap_err().contains("another program"));
    assert_eq!(fs::read_to_string(&paths[0]).unwrap(), "external = true");
}

#[test]
fn pi_template_backup_and_cli_free_connection() {
    let home = Home::new();
    let paths = home.paths("pi");
    for p in &paths[..2] { save(p, "invalid"); }
    let pkg = home.0.join("installed-package");
    save(&pkg, "package contents");
    let updates = build_pi_template_updates(&home.0, 8317, "secret", "gpt-one").unwrap();
    config_updates("pi", &home.0, &imgs(&paths), &updates, "template", None, None).unwrap();
    assert!(pi_provider_package_installed(&home.0).unwrap());
    let (first, original) = (create_backup("pi", &home.0).unwrap(), imgs(&paths));
    repair_pi_provider_inner(&home.0, 8318, "other-secret", "gpt-two").unwrap();
    let (_, before, after) = preview("pi", &paths, &first.id).unwrap();
    commit_config("pi", &paths, &before, &after, "restore", None).unwrap();
    assert_eq!((original, fs::read_to_string(pkg).unwrap(), list_backups("pi", &home.0).unwrap().versions.len()),
        (imgs(&paths), "package contents".into(), 1));

    let h2 = Home::new();
    save(&h2.paths("pi")[0], "{}\n");
    let b = inspect_pi_provider_status_with_executable(&h2.0, 8317, "test-key", None);
    assert!(b.config_exists && !b.plugin_installed);
    configure_pi_provider_without_cli_inner(&h2.0, 8317, "test-key", "gpt-one").unwrap();
    let c = inspect_pi_provider_status_with_executable(&h2.0, 8317, "test-key", None);
    assert!(c.configured && c.plugin_installed && c.current_model.as_deref() == Some("gpt-one"));
}

#[test]
fn claude_desktop_hybrid_legacy_mapping_and_context_flag_invariants() {
    let cd = AgentClient::ClaudeDesktop;
    if !cd.supported_platform() { return; }

    let home = Home::new();
    let paths = home.paths("claude-desktop");
    let pointer = json!({"bootstrapUrl":"https://config.example.test"});
    for p in &paths[..2] { save(p, r#"{"deploymentMode":"3p"}"#); }
    save(&paths[3], json!({"appliedId":"other", "hybridPointer":pointer, "entries":[{"id":"other","name":"Original"}], "custom":true}).to_string());
    let original = imgs(&paths);
    home.apply(cd, "gpt-one").unwrap();
    let mut conn = json_file(&paths[3]);
    assert!(conn.get("hybridPointer").is_none() && conn["appliedId"] == CLAUDE_DESKTOP_PROFILE_ID && conn["custom"] == true);
    let restored = prepare_recorded_integration_restore(cd, &paths, &imgs(&paths)).unwrap().unwrap();
    for ((p, r), (_, o)) in restored.iter().zip(&original) {
        assert_eq!(r.is_some(), o.is_some());
        assert_eq!(parse(p, text(r.as_deref()).unwrap()).unwrap(), parse(p, text(o.as_deref()).unwrap()).unwrap());
    }
    conn["hybridPointer"] = pointer.clone();
    save(&paths[3], conn.to_string());
    assert!(!inspect_claude_desktop_agent_config(&paths, 8317, "test-secret").unwrap().0);
    home.clear(cd, 8317).unwrap();
    assert_eq!((json_file(&paths[3])["hybridPointer"].clone(), json_file(&paths[1])["deploymentMode"].clone()), (pointer, json!("3p")));

    let lh = Home::new();
    let lpaths = lh.paths("claude-desktop");
    let (legacy_id, named_id) = ("fbd7eef8-4705-47c7-a5a7-a44b2952afe1", "d186251a-0529-4dc7-bab8-81f391d975ce");
    let initial = json!({"appliedId": legacy_id, "custom": {"keep": true}, "entries": [
        {"id": legacy_id, "custom": [1, 2]}, {"id": named_id, "name": "My gateway", "custom": true}
    ]});
    save(&lpaths[3], initial.to_string());
    let other_profile = lpaths[3].parent().unwrap().join(format!("{legacy_id}.json"));
    let other_content = "{\"inferenceGatewayBaseUrl\":\"https://example.test\"}\n";
    save(&other_profile, other_content);
    lh.apply(cd, "gpt-one").unwrap();
    let repaired = json_file(&lpaths[3]);
    assert!(repaired["entries"].as_array().unwrap().iter().all(|e| e["id"].is_string() && e["name"].is_string()));
    assert_eq!((&repaired["entries"][0]["name"], &repaired["entries"][0]["custom"], &repaired["entries"][1], &repaired["custom"]),
        (&json!(format!("Configuration {legacy_id}")), &initial["entries"][0]["custom"], &initial["entries"][1], &initial["custom"]));
    assert_eq!(fs::read_to_string(other_profile).unwrap(), other_content);
    let before = imgs(&lpaths);
    lh.apply(cd, "gpt-one").unwrap();
    assert_eq!(before, imgs(&lpaths));
    for idx in [0, 1] {
        let mut changed = repaired.clone();
        changed["entries"][idx]["name"] = json!("Unexpected rename");
        assert!(prepare_config_updates("claude-desktop", &lpaths, &before, &[AgentFileUpdate { path: lpaths[3].clone(), after: changed.to_string() }], false).is_err());
    }

    let mh = Home::new();
    let mpaths = mh.paths("claude-desktop");
    mh.apply(cd, "gpt-one").unwrap();
    let (orig, b) = (imgs(&mpaths), create_backup("claude-desktop", &mh.0).unwrap());
    let rev = preview("claude-desktop", &mpaths, &b.id).unwrap().0.revision;
    mh.apply(cd, "gpt-two").unwrap();
    assert_ne!(orig, imgs(&mpaths));
    assert_ne!(rev, preview("claude-desktop", &mpaths, &b.id).unwrap().0.revision);
    delete_backup("claude-desktop", &mh.0, &b.id).unwrap();
    let persisted: DesktopMappingState = serde_json::from_slice(&fs::read(desktop_mapping_path(&mpaths).unwrap()).unwrap()).unwrap();
    assert_eq!((current_desktop_mappings(&mh.0).unwrap().opus, persisted.mappings.opus), ("gpt-two".into(), "gpt-two".into()));
    save(&mpaths[2], "{\"inferenceModels\":[]}");
    assert!(current_desktop_mappings(&mh.0).is_none());

    let fh = Home::new();
    let fpaths = fh.paths("claude-desktop");
    let mut map_1m = ClaudeDesktopModelMappings::all("gpt-one");
    map_1m.opus_1m = true;
    let apply_map = |m| apply_agent_configuration_with_oauth(cd, &fh.0, 8317, "secret", "gpt-one",
        AgentConfigurationOptions { models: &[], codex_catalog: None, oauth_configuration: false, claude_code_model_mappings: None, claude_desktop_model_mappings: Some(m) }).unwrap();
    apply_map(&map_1m);
    let mut val = json_file(&fpaths[2]);
    val["inferenceModels"][0]["custom"] = json!({"keep": true});
    val["inferenceModels"][0]["contextWindow"] = json!(1_000_000);
    save(&fpaths[2], val.to_string());
    apply_map(&ClaudeDesktopModelMappings::all("gpt-one"));
    let m0 = &json_file(&fpaths[2])["inferenceModels"][0];
    assert!(m0["custom"]["keep"] == true && m0.get("contextWindow").is_none() && m0.get("supports1m").is_none() && m0.get("prefer1m").is_none());
}

#[test]
fn semantic_noop_keeps_original_comments_and_guard_rejects_dropped_custom_values() {
    let home = Home::new();
    let paths = home.paths("opencode");
    save(&paths[0], "// comment\n{model:'old', custom:{nested:true}}\n");
    let before = imgs(&paths);
    let upd = |after: &str| config_updates("opencode", &home.0, &before,
        &[AgentFileUpdate { path: paths[0].clone(), after: after.into() }], "update", None, None);
    assert_eq!(upd("{\"model\":\"old\",\"custom\":{\"nested\":true}}").unwrap().outcome, "unchanged");
    assert_eq!(before, imgs(&paths));
    assert!(upd("{}").is_err());
}

#[cfg(windows)]
#[test]
fn occupied_file_rejects_write_and_preserves_original() {
    use std::os::windows::fs::OpenOptionsExt;
    let home = Home::new();
    let paths = home.paths("codex");
    save(&paths[0], "model='old'");
    let before = imgs(&paths);
    let mut after = before.clone();
    after[0].1 = Some(b"model='new'".to_vec());
    let _occupied = fs::OpenOptions::new().read(true).share_mode(1).open(&paths[0]).unwrap();
    assert!(commit_config("codex", &paths, &before, &after, "update", None).is_err() && before == imgs(&paths));
}

fn link_directory(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let output = Command::new("cmd.exe").args(["/C", "mklink", "/J"]).arg(link).arg(target)
            .creation_flags(0x08000000).output().unwrap();
        assert!(output.status.success(), "temporary junction creation failed");
    }
}

#[test]
fn linked_configuration_and_backup_directories_are_rejected() {
    let (home, outside) = (Home::new(), Home::new());
    let paths = home.paths("codex");
    save(&outside.0.join("config.toml"), "custom='outside'");
    let link = paths[0].parent().unwrap();
    link_directory(&outside.0, link);
    assert!(create_backup("codex", &home.0).is_err() && home.template(AgentClient::Codex).is_err());
    assert_eq!(fs::read_to_string(outside.0.join("config.toml")).unwrap(), "custom='outside'");
    #[cfg(unix)]
    let unlink = |path: &Path| fs::remove_file(path).unwrap();
    #[cfg(windows)]
    let unlink = |path: &Path| fs::remove_dir(path).unwrap();
    unlink(link);
    let data = agent_data_directory(&paths).unwrap();
    fs::create_dir_all(&data).unwrap();
    link_directory(&outside.0, &data.join("backups"));
    assert!(create_backup("codex", &home.0).is_err() && list_backups("codex", &home.0).is_err() && delete_backup("codex", &home.0, "1").is_err());
    unlink(&data.join("backups"));
}

#[tokio::test]
async fn restore_rejects_configuration_or_backup_changes_since_confirmation() {
    let home = Home::new();
    let (paths, config) = (home.paths("codex"), GuiConfigFile::default());
    home.template(AgentClient::Codex).unwrap();
    let b = create_backup("codex", &home.0).unwrap();
    let plan = prepare_restore_plan(&config, "codex", &home.0, &b.id).await.unwrap();
    let rev = plan.preview.revision.clone();
    save(&paths[0], "external='keep'");
    let current = imgs(&paths);
    assert!(execute_restore_plan(&config, plan, &rev).await.is_err() && current == imgs(&paths));
    let plan = prepare_restore_plan(&config, "codex", &home.0, &b.id).await.unwrap();
    let rev = plan.preview.revision.clone();
    let mut ver = read_version("codex", &paths, &b.id).unwrap();
    ver.created_at = "2021-01-01T00:00:00Z".into();
    save_pkg(&version_path("codex", &paths, &b.id).unwrap(), ver, None);
    assert!(execute_restore_plan(&config, plan, &rev).await.is_err() && current == imgs(&paths));
}

#[test]
fn nested_model_options_and_third_party_providers_survive_all_updates() {
    use AgentClient::*;
    for client in clients() {
        let home = Home::new();
        home.apply(client, "gpt-one").unwrap();
        let paths = home.paths(client.id());
        let mut touched = Vec::new();
        for p in &paths {
            let mut root = parsed(p);
            let container = match client {
                Codex if p == &paths[0] => Some("/model_providers"),
                ZCode if p == &paths[0] => None,
                OpenCode | ZCode => Some("/provider"),
                OpenClaw => Some("/models/providers"),
                DeepSeekHarness if p == &paths[0] => Some("/llm-pi-ai/providers"),
                KimiCode => Some("/providers"),
                _ => None,
            };
            if let Some(ptr) = container {
                let tp = json!({"key":"keep-secret","nested":{"enabled":true}});
                root.pointer_mut(ptr).unwrap().as_object_mut().unwrap().insert("third-party".into(), tp.clone());
                touched.push((p.clone(), format!("{ptr}/third-party"), tp));
            }
            let inventory = match client {
                ClaudeDesktop if p == &paths[2] => Some("/inferenceModels/0".into()),
                ZCode if p == &paths[0] => None,
                OpenCode | ZCode => Some("/provider/cpa-gui/models/gpt-one".into()),
                OpenClaw => Some("/models/providers/cpa-gui/models/0".into()),
                Hermes => Some("/custom_providers/0/models/gpt-one".into()),
                DeepSeekHarness if p == &paths[0] => Some(format!("/llm-pi-ai/providers/{DEEPSEEK_HARNESS_PROVIDER_ID}/models/0")),
                KimiCode => Some("/models/cpa-gui~1gpt-one".into()),
                GrokBuild => Some("/model/cpa-gui~1gpt-one".into()),
                _ => None,
            };
            if let Some(ptr) = inventory {
                let ext = json!({"headers":{"custom":"keep"},"array":[1,2]});
                root.pointer_mut(&ptr).unwrap().as_object_mut().unwrap().insert("extensions".into(), ext.clone());
                touched.push((p.clone(), format!("{ptr}/extensions"), ext));
            }
            if client == ZCode && p == &paths[0] {
                let rptr = "/config/providerConfigRules/providerRules";
                let tp = json!({"providerId": "third-party", "providerName": "Third Party", "config": {
                    "group": "standard-personal", "access": {"type": "api-key", "apiKey": "keep-secret"},
                    "api": {"type": "anthropic-messages", "baseUrl": "https://example.com/api"}, "personalModelIds": ["third-model"]
                }});
                let rules = root.pointer_mut(rptr).unwrap().as_array_mut().unwrap();
                touched.push((p.clone(), format!("{rptr}/{}", rules.len()), tp.clone()));
                rules.push(tp);
                let pptr = "/config/modelConfigRules/providerModelRules/0/config/properties";
                root.pointer_mut(pptr).unwrap().as_object_mut().unwrap().insert("supportsToolCall".into(), json!(true));
                touched.push((p.clone(), format!("{pptr}/supportsToolCall"), json!(true)));
            }
            save(p, render(p, &root).unwrap());
        }
        home.apply_with(client, 8318, "new-secret", "gpt-one").unwrap_or_else(|e| panic!("{}: {e}", client.id()));
        for (p, ptr, exp) in touched { assert_eq!(parsed(&p).pointer(&ptr), Some(&exp), "{} {ptr}", client.id()); }
        assert!(list_backups(client.id(), &home.0).unwrap().versions.is_empty());
    }
}

#[test]
fn antigravity_backup_history_keeps_legacy_versions_bound_to_original_files() {
    let home = Home::new();
    let client = AgentClient::AntigravityCli;
    let paths = home.paths(client.id());
    let old = legacy_antigravity_paths(&paths);
    save(&old[0], r#"{"model":"personal"}"#);
    let legacy = make_version(client.id(), &old, &imgs(&old));
    write_version(&old, &legacy).unwrap();
    home.apply(client, "gpt-one").unwrap();
    let session = create_backup(client.id(), &home.0).unwrap();
    assert_eq!(test_backup_count(client, &home.0), 2);
    let selected = paths_for_backup(client.id(), &home.0, &legacy.id).unwrap();
    assert_eq!(preview(client.id(), &selected, &legacy.id).unwrap().0.files[0].path, path_to_string(&old[0]));
    save(&old[0], r#"{"model":"updated"}"#);
    test_restore_backup(client, &home.0, &legacy.id);
    assert_eq!(parsed(&old[0]), json!({"model":"personal"}));
    assert!(!paths[1].exists());
    test_restore_backup(client, &home.0, &session.id);
    assert_eq!(parsed(&paths[0])["model"], "CPA - gpt-one");
    assert_eq!(parsed(&old[0]), json!({"model":"personal"}));
    delete_backup(client.id(), &home.0, &legacy.id).unwrap();
    assert_eq!(test_backup_count(client, &home.0), 1);
}
