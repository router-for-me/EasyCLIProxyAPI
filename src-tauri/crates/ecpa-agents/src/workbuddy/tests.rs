use super::*;

const URL8317: &str = "http://127.0.0.1:8317/v1";
const URL8318: &str = "http://127.0.0.1:8318/v1";

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        let path = crate::unique_test_temp_path("cpa-workbuddy-test");
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf { self.0.join(".workbuddy-ai/models.json") }
    fn write(&self, path: &Path, content: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    fn save(&self, value: &Value) { self.write(&self.path(), serde_json::to_string_pretty(value).unwrap()); }
    fn read(&self) -> Value { parse_workbuddy_config(read_optional_text(&self.path()).unwrap().as_deref()).unwrap() }
    fn apply(&self, model: &str) -> Result<AgentConfigActionResult, String> {
        apply_agent_configuration_with_oauth(AgentClient::WorkBuddy, &self.0, 8317, "test-key", model, AgentConfigurationOptions {
            models: &[], codex_catalog: None, oauth_configuration: false,
            claude_code_model_mappings: None, claude_desktop_model_mappings: None,
        })
    }
    fn clear(&self) { clear_agent_managed_configuration(AgentClient::WorkBuddy, &self.0, 8317).unwrap(); }
    fn inspect(&self, port: u16, key: &str) -> (bool, Option<String>) {
        inspect_workbuddy_agent_config(&self.path(), port, key).unwrap()
    }
    fn assert_idempotent(&self, model: &str) {
        let bytes = fs::read(self.path()).unwrap();
        assert!(self.apply(model).unwrap().outcome == "unchanged" && fs::read(self.path()).unwrap() == bytes);
    }
}
impl Drop for Home {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn model_opt(name: &str, alias: Option<&str>, ctx: Option<u64>, mods: Option<&[&str]>, levels: &[&str]) -> AgentModelOption {
    AgentModelOption {
        name: name.into(), alias: alias.map(Into::into), is_alias: alias.is_some(),
        context_window: ctx, input_modalities: mods.map(|m| m.iter().map(|s| (*s).into()).collect()),
        reasoning_levels: levels.iter().map(|s| (*s).into()).collect(), harness_metadata: None,
    }
}
fn build_cfg(existing: Option<&Value>, url: &str, key: &str, model: &str, models: &[AgentModelOption]) -> Value {
    let text = existing.map(ToString::to_string);
    parse_workbuddy_config(Some(&build_workbuddy_agent_config(text.as_deref(), url, key, model, models).unwrap())).unwrap()
}

#[test]
fn workbuddy_formats_round_trip_through_update_backup_and_disable() {
    for original in [
        json!([]), json!({}), json!({"models": []}),
        json!([{"id":"my-model","url":"https://example.test/v1/chat/completions","apiKey":"private"}]),
        json!({"models":[{"id":"my-model","extensions":{"keep":true}}],"availableModels":["my-model"],"custom":true}),
        json!({"availableModels":["gpt-one","my-model"]}),
    ] {
        let home = Home::new();
        home.save(&original);
        home.apply("gpt-one").unwrap();
        assert_eq!(home.inspect(8317, "test-key"), (true, Some("gpt-one".into())));
        home.assert_idempotent("gpt-one");
        assert_eq!(serde_json::to_value(create_backup("workbuddy", &home.0).unwrap()).unwrap()["restorable"], true);
        home.clear();
        assert_eq!(home.read(), original);
    }
}

#[test]
fn workbuddy_switching_and_disable_keep_external_models_and_settings() {
    for array in [false, true] {
        let home = Home::new();
        home.save(&if array { json!([]) } else { json!({"availableModels":["built-in"]}) });
        home.apply("gpt-one").unwrap();
        let mut edited = home.read();
        let mut entries = workbuddy_models(&edited).to_vec();
        entries[0]["temperature"] = json!(0.2);
        let first = entries[0].clone();
        let user = json!({"id":"user-added","apiKey":"user-key","extra":{"a":[1,2]}});
        entries.push(user.clone());
        set_workbuddy_models(&mut edited, entries);
        home.save(&edited);
        home.apply("gpt-two").unwrap();
        let updated = home.read();
        assert!(workbuddy_models(&updated).len() == 3 && workbuddy_models(&updated).contains(&first));
        assert_eq!(home.inspect(8317, "test-key"), (true, Some("gpt-two".into())));
        if !array { assert_eq!(updated["availableModels"], json!(["built-in", "gpt-one", "gpt-two"])); }
        let second = workbuddy_models(&updated).iter().find(|m| m["id"] == "gpt-two").unwrap().clone();
        home.apply("gpt-one").unwrap();
        let back = home.read();
        assert!(workbuddy_models(&back).len() == 3 && workbuddy_models(&back).contains(&first) && workbuddy_models(&back).contains(&second));
        assert_eq!(home.inspect(8317, "test-key"), (true, Some("gpt-one".into())));
        home.assert_idempotent("gpt-one");
        home.clear();
        assert_eq!(workbuddy_models(&home.read()), &[user]);
        if !array { assert_eq!(home.read()["availableModels"], json!(["built-in"])); }
    }
}

#[test]
fn workbuddy_status_checks_endpoint_key_visibility_tool_support_and_cli_free_setup() {
    let home = Home::new();
    home.apply("gpt-one").unwrap();
    assert!(!home.inspect(8318, "test-key").0 && !home.inspect(8317, "wrong-key").0);
    let original = home.read();
    for (pointer, value) in [
        ("/availableModels", json!(["hidden"])), ("/models/0/disabled", json!(true)),
        ("/models/0/supportsToolCall", json!(false)), ("/models/0/url", json!(URL8317)),
    ] {
        let mut changed = original.clone();
        if pointer == "/availableModels" { changed["availableModels"] = value; }
        else { *changed.pointer_mut(pointer).unwrap() = value; }
        home.save(&changed);
        assert!(!home.inspect(8317, "test-key").0 && workbuddy_has_managed_marker(&home.path()).unwrap());
    }
    let mut prefixed = original;
    prefixed["availableModels"] = json!(["custom-local:gpt-one"]);
    home.save(&prefixed);
    assert!(home.inspect(8317, "test-key").0);

    let no_app = Home::new();
    no_app.save(&json!({}));
    let st = inspect_agent_config_with_executables(AgentClient::WorkBuddy, &no_app.0, 8317, "test-key", None, None);
    assert!(!st.installed && st.config_exists && st.config_valid && st.launch_targets.is_empty());
    assert!(validate_agent_can_enable(AgentClient::WorkBuddy, &no_app.0, 8317, "test-key", None).is_ok());
    no_app.apply("gpt-one").unwrap();
    let conn = inspect_agent_config_with_executables(AgentClient::WorkBuddy, &no_app.0, 8317, "test-key", None, None);
    assert!(!conn.installed && conn.configured && conn.current_model.as_deref() == Some("gpt-one"));
}

#[test]
fn workbuddy_visibility_rules_handle_edits_filters_clearing_and_detachment() {
    let setup_two = |init: &Value| {
        let h = Home::new();
        h.save(init);
        h.apply("gpt-one").unwrap();
        h.apply("gpt-two").unwrap();
        h
    };
    for external_edit in [false, true] {
        let h = setup_two(&json!({"availableModels":["gpt-one","built-in"]}));
        if external_edit {
            let mut cur = h.read();
            cur["availableModels"] = json!(["gpt-two", "user-added"]);
            h.save(&cur);
        }
        h.clear();
        assert_eq!(h.read()["availableModels"], if external_edit { json!(["user-added"]) } else { json!(["gpt-one", "built-in"]) });
    }
    for original in [json!({}), json!({"availableModels": []}), json!([])] {
        for reapply in [false, true] {
            for (visible, expected) in [
                (json!(["gpt-one"]), json!([])),
                (json!(["custom-local:gpt-one", "custom-local:gpt-two", "built-in"]), json!(["built-in"])),
            ] {
                let h = setup_two(&original);
                let cur = h.read();
                let mut cur = if cur.is_array() { json!({"models": cur}) } else { cur };
                cur["availableModels"] = visible;
                h.save(&cur);
                if reapply { h.apply("gpt-two").unwrap(); }
                h.clear();
                let restored = h.read();
                assert!(workbuddy_models(&restored).is_empty() && restored["availableModels"] == expected);
            }
        }
    }
    for reapply in [false, true] {
        for remove_field in [false, true] {
            let h = setup_two(&json!({"availableModels": ["gpt-one", "built-in"]}));
            let mut cur = h.read();
            if remove_field { cur.as_object_mut().unwrap().remove("availableModels"); } else { cur["availableModels"] = json!([]); }
            h.save(&cur);
            if reapply { h.apply("gpt-two").unwrap(); }
            h.clear();
            let restored = h.read();
            assert!(workbuddy_models(&restored).is_empty());
            if remove_field { assert!(restored.get("availableModels").is_none()); } else { assert_eq!(restored["availableModels"], json!([])); }
        }
        let h = Home::new();
        h.apply("gpt-one").unwrap();
        let mut cur = h.read();
        cur["models"][0]["vendor"] = json!("user-provider");
        cur["availableModels"] = json!(["custom-local:gpt-one", "built-in"]);
        h.save(&cur);
        if reapply { h.apply("gpt-two").unwrap(); }
        h.clear();
        assert_eq!(h.read(), cur);
    }
}

#[test]
fn workbuddy_guards_and_rejects_collisions_and_malformed_configs() {
    let before = json!({"availableModels":["user-model"]});
    let mut after = build_cfg(Some(&before), URL8317, "key", "gpt-one", &[]);
    validate_workbuddy_unmanaged_preserved(&before, &after).unwrap();
    after["availableModels"] = json!(["gpt-one"]);
    assert!(validate_workbuddy_unmanaged_preserved(&before, &after).is_err());

    for value in [
        json!([{"id":"gpt-one","apiKey":"user-key"}]), json!({"models":[{"id":"custom-local:gpt-one","apiKey":"user-key"}]}),
        json!({"models":{}}), json!({"availableModels":false}), json!({"models":[{"id":"same"},{"id":"custom-local:same"}]}),
    ] {
        let home = Home::new();
        home.save(&value);
        let bytes = fs::read(home.path()).unwrap();
        assert!(home.apply("gpt-one").is_err() && fs::read(home.path()).unwrap() == bytes);
    }
}

#[test]
fn workbuddy_switch_refreshes_retained_credentials_metadata_and_extensions() {
    let vision = [model_opt("vision", None, Some(128_000), Some(&["text", "image"]), &[])];
    let mut initial = build_cfg(None, URL8317, "key", "vision", &vision);
    assert_eq!((&initial["models"][0]["maxInputTokens"], &initial["models"][0]["supportsImages"], &initial["models"][0]["url"]),
        (&json!(128_000), &json!(true), &json!("http://127.0.0.1:8317/v1/chat/completions")));
    initial["models"][0]["temperature"] = json!(0.2);
    assert_eq!(build_cfg(Some(&initial), URL8318, "new", "vision", &[])["models"][0]["temperature"], 0.2);

    let home = Home::new();
    home.apply("vision").unwrap();
    let mut cur = home.read();
    cur["models"][0]["id"] = json!("custom-local:vision");
    cur["models"][0]["temperature"] = json!(0.2);
    cur["availableModels"] = json!(["custom-local:vision"]);
    let updated = build_cfg(Some(&cur), URL8318, "new-key", "gpt-two", &vision);
    assert!(updated["availableModels"] == json!(["custom-local:vision", "gpt-two"]) && workbuddy_models(&updated).len() == 2);
    let r = &updated["models"][1];
    assert_eq!((&r["id"], &r["maxInputTokens"], &r["supportsImages"], &r["temperature"]),
        (&json!("custom-local:vision"), &json!(128_000), &json!(true), &json!(0.2)));
    for e in workbuddy_models(&updated) {
        assert_eq!((&e["url"], &e["apiKey"]), (&json!("http://127.0.0.1:8318/v1/chat/completions"), &json!("new-key")));
    }
    home.save(&updated);
    assert_eq!(home.inspect(8318, "new-key"), (true, Some("gpt-two".into())));
    for (field, val) in [
        ("apiKey", json!("old-key")), ("url", json!("http://127.0.0.1:8317/v1/chat/completions")),
        ("disabled", json!(true)), ("supportsToolCall", json!(false)),
    ] {
        let mut stale = updated.clone();
        stale["models"][1][field] = val;
        home.save(&stale);
        assert_eq!(home.inspect(8318, "new-key"), (false, Some("gpt-two".into())));
    }
    let back = build_cfg(Some(&updated), URL8318, "new-key", "vision", &[]);
    assert_eq!((workbuddy_models(&back).len(), &back["models"][0]["id"], &back["models"][0]["temperature"], &back["availableModels"]),
        (2, &json!("vision"), &json!(0.2), &updated["availableModels"]));
    home.save(&back);
    assert_eq!(home.inspect(8318, "new-key"), (true, Some("vision".into())));
}

#[test]
fn workbuddy_paths_and_macos_bundle_executable_resolution() {
    let home = Home::new();
    let exe = home.0.join("install/WorkBuddyAI.exe");
    home.write(&workbuddy_resources(&exe).unwrap().join("app.asar.unpacked/cli/product.json"), r#"{"dataFolderName":".workbuddy-enterprise"}"#);
    let resolve = |wb, cb| workbuddy_home_from_environment(&home.0, wb, cb, Some(&exe));
    assert_eq!((resolve(None, None), resolve(Some(&home.0), None), resolve(None, Some(&home.0)), resolve(Some(&home.0), Some(Path::new("unused")))),
        (home.0.join(".workbuddy-enterprise"), home.0.clone(), home.0.clone(), home.0.clone()));

    let outside = home.0.join("outside");
    home.write(&outside, "outside");
    let cases = [
        ("WorkBuddy", Some("Electron".into()), true), ("WorkBuddy AI", Some("Electron".into()), true),
        ("WorkBuddy", None, false), ("WorkBuddy AI", Some("Electron".into()), false),
        ("WorkBuddy", Some("../outside".into()), false), ("WorkBuddy AI", Some(".".into()), false),
        ("WorkBuddy", Some(outside.to_string_lossy().into_owned()), false),
    ];
    for (idx, (app, declared, has_el)) in cases.into_iter().enumerate() {
        let root = home.0.join(format!("install-{idx}"));
        let bundle = root.join(format!("{app}.app"));
        let macos = bundle.join("Contents/MacOS");
        if let Some(d) = declared { home.write(&bundle.join("Contents/Info.plist"), d); }
        home.write(&bundle.join("Contents/outside"), "outside");
        let fallback = macos.join(app);
        home.write(&fallback, "legacy");
        let expected = if has_el { let el = macos.join("Electron"); home.write(&el, "electron"); el } else { fallback };
        assert_eq!(find_workbuddy_macos_executable_in_roots(&[root], |p| fs::read_to_string(p).ok()), Some(expected));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn workbuddy_reads_xml_and_binary_bundle_executable() {
    let home = Home::new();
    let xml = home.0.join("Info.xml.plist");
    home.write(&xml, concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
        "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Electron</string></dict></plist>",
    ));
    assert_eq!(read_macos_plist_string(&xml, "CFBundleExecutable").as_deref(), Some("Electron"));
    let binary = home.0.join("Info.binary.plist");
    assert!(Command::new("/usr/bin/plutil").args(["-convert", "binary1", "-o"]).arg(&binary).arg(&xml).status().unwrap().success());
    assert_eq!(read_macos_plist_string(&binary, "CFBundleExecutable").as_deref(), Some("Electron"));
}

#[cfg(target_os = "windows")]
#[test]
fn workbuddy_detects_local_install_without_launching_it() {
    let home = Home::new();
    let exe = home.0.join("AppData/Local/Programs/WorkBuddyAI/WorkBuddyAI.exe");
    home.write(&exe, "not an executable");
    assert_eq!(find_workbuddy_desktop_executable(&home.0), Some(exe.clone()));
    assert!(agent_installation_detected(AgentClient::WorkBuddy, None, true, false));
    assert!(!should_probe_primary_agent_executable_version(AgentClient::WorkBuddy) && read_workbuddy_app_version(&exe).is_none());
    let targets = agent_launch_targets(AgentClient::WorkBuddy, Some(&exe), None, false);
    assert!(targets.len() == 1 && targets[0].id == "app");
    assert_eq!(parse_windows_desktop_registration("icon", &format!("\"{}\",0", exe.display()), "WorkBuddyAI.exe"), Some(exe));
}

#[test]
fn workbuddy_display_name_and_reasoning_fields() {
    let levels = ["max", "xhigh", "high"];
    let models = [
        model_opt("tc-glm-5.3-flash", Some("GLM-5.3-Flash (腾讯 TokenHub)"), Some(128_000), None, &levels),
        model_opt("tc-deepseek-flash", None, Some(128_000), None, &levels),
        model_opt("plain-model", None, Some(128_000), None, &[]),
    ];
    let mut value = build_cfg(None, URL8317, "key", "tc-glm-5.3-flash", &models);
    let glm = &workbuddy_models(&value)[0];
    assert_eq!((&glm["name"], &glm["supportsReasoning"], &glm["onlyReasoning"],
        &glm["reasoning"]["defaultEffort"], &glm["reasoning"]["supportedEfforts"], &glm["reasoning"]["canDisableThinking"]),
        (&json!("GLM-5.3-Flash (腾讯 TokenHub)"), &json!(true), &json!(true), &json!("xhigh"), &json!(levels), &json!(false)));

    value["models"][0]["name"] = json!("My Favorite Flash");
    value["models"][0]["reasoning"]["defaultEffort"] = json!("high");
    let next = build_cfg(Some(&value), URL8317, "key", "tc-glm-5.3-flash", &models);
    let m0 = &workbuddy_models(&next)[0];
    assert_eq!((&m0["name"], &m0["reasoning"]["defaultEffort"], &m0["reasoning"]["supportedEfforts"]),
        (&json!("My Favorite Flash"), &json!("high"), &json!(levels)));

    let with_second = build_cfg(Some(&next), URL8317, "key", "tc-deepseek-flash", &models);
    let names: Vec<_> = workbuddy_models(&with_second).iter().filter_map(|m| m["name"].as_str()).collect();
    assert!(names.contains(&"CPA / tc-deepseek-flash") && !names.contains(&"CPA"));

    let plain = build_cfg(None, URL8317, "key", "plain-model", &models[2..]);
    let entry = &workbuddy_models(&plain)[0];
    assert!(entry.get("supportsReasoning").is_none() && entry.get("onlyReasoning").is_none() && entry.get("reasoning").is_none());
}
