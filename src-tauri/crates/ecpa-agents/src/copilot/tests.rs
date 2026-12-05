use super::*;

#[test]
fn copilot_vscode_template_rejects_missing_or_rotated_credentials_without_writes() {
    let home = Home::new();
    let path = copilot_config_paths(AgentClient::VscodeCopilot, &home.0).remove(0);
    let template = |key: &str| build_copilot_updates(AgentClient::VscodeCopilot, &home.0,
        "http://127.0.0.1:8317/v1", key, "model", &[], true);
    assert_eq!(template("first-key").err().as_deref(), Some("COPILOT_SETUP_REQUIRED"));
    assert!(!path.exists());
    let cache = path.parent().unwrap().join("ezcpa-copilot/credential.json");
    home.save(&cache, &json!({"keyHash": sha256_bytes(b"first-key"),
        "secretReference": "${input:chat.lm.secret.first}"}));
    let updates = template("first-key").unwrap();
    home.save(&path, &serde_json::from_str::<Value>(&updates[0].after).unwrap());
    let before = fs::read(&path).unwrap();
    let cache_before = fs::read(&cache).unwrap();
    assert_eq!(template("rotated-key").err().as_deref(), Some("COPILOT_SETUP_REQUIRED"));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::read(&cache).unwrap(), cache_before);
    home.save(&cache, &json!({"keyHash": sha256_bytes(b"rotated-key"),
        "secretReference": "${input:chat.lm.secret.rotated}"}));
    let updated: Value = serde_json::from_str(&template("rotated-key").unwrap()[0].after).unwrap();
    assert_eq!(updated[0]["apiKey"], "${input:chat.lm.secret.rotated}");
    assert_eq!(fs::read(&path).unwrap(), before);
}

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        let path = crate::unique_test_temp_path("cpa-copilot-test");
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn save(&self, path: &Path, value: &Value) {
        assert!(path.starts_with(&self.0));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    }
    fn apply(&self, client: AgentClient, model: &str) {
        let paths = config_paths(client.id(), &self.0).unwrap();
        let before = config_images(&paths).unwrap();
        let updates = build_copilot_updates(
            client,
            &self.0,
            "http://127.0.0.1:8317/v1",
            "fixture-key",
            model,
            &[],
            false,
        )
        .unwrap();
        config_updates(
            client.id(),
            &self.0,
            &before,
            &updates,
            "update",
            Some(model.into()),
            None,
        )
        .unwrap();
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn copilot_cli_apply_inspect_update_and_restore() {
    let home = Home::new();
    let client = AgentClient::CopilotCli;
    let paths = copilot_config_paths(client, &home.0);
    home.save(&paths[0], &json!({"custom": true}));
    home.apply(client, "first-model");
    assert_eq!(
        inspect_copilot_config(client, &paths, 8317, "fixture-key").unwrap(),
        (true, Some("first-model".into()))
    );
    assert!(
        !inspect_copilot_config(client, &paths, 8318, "fixture-key")
            .unwrap()
            .0
    );
    home.apply(client, "second-model");
    let current = config_images(&paths).unwrap();
    let restored = prepare_recorded_integration_restore(client, &paths, &current)
        .unwrap()
        .unwrap();
    assert_eq!(
        parse(&paths[0], text(restored[0].1.as_deref()).unwrap()).unwrap(),
        json!({"custom": true})
    );
}

#[test]
fn copilot_vscode_preserves_provider_groups_and_secret_references() {
    let home = Home::new();
    let client = AgentClient::VscodeCopilot;
    let path = copilot_config_paths(client, &home.0).remove(0);
    let other =
        json!({"name": "User models", "vendor": "openai", "apiKey": "${input:user-secret}"});
    home.save(&path, &json!([other]));
    home.apply(client, "first-model");
    let mut root = read_groups(&path, read_optional_text(&path).unwrap().as_deref()).unwrap();
    assert_eq!(root[0], other);
    assert!(root[1].get("apiKey").is_none());
    assert!(
        !inspect_copilot_config(client, &[path.clone()], 8317, "fixture-key")
            .unwrap()
            .0
    );
    root[1]["apiKey"] = json!("${input:chat.lm.secret.fixture}");
    home.save(&path, &root);
    home.save(&path.parent().unwrap().join("ezcpa-copilot/credential.json"),
        &json!({"keyHash": sha256_bytes(b"fixture-key"), "secretReference": "${input:chat.lm.secret.fixture}"}));
    home.apply(client, "second-model");
    let mut root = read_groups(&path, read_optional_text(&path).unwrap().as_deref()).unwrap();
    assert_eq!(root[1]["apiKey"], "${input:chat.lm.secret.fixture}");
    assert_eq!(root[1]["models"][0]["id"], "second-model");
    assert!(!serde_json::to_string(&root)
        .unwrap()
        .contains("fixture-key"));
    assert!(
        inspect_copilot_config(client, &[path.clone()], 8317, "fixture-key")
            .unwrap()
            .0
    );
    root[0]["custom"] = json!("external-edit");
    root.as_array_mut()
        .unwrap()
        .push(json!({"name": "New provider", "vendor": "ollama"}));
    home.save(&path, &root);
    let current = config_images(&[path.clone()]).unwrap();
    let restored = prepare_recorded_integration_restore(client, &[path.clone()], &current)
        .unwrap()
        .unwrap();
    let value = read_groups(&path, text(restored[0].1.as_deref()).unwrap()).unwrap();
    assert_eq!(value.as_array().unwrap().len(), 2);
    assert_eq!(value[0]["custom"], "external-edit");
    assert_eq!(value[1]["vendor"], "ollama");
}

#[test]
fn copilot_vscode_rejects_invalid_roots_without_overwriting() {
    let home = Home::new();
    let client = AgentClient::VscodeCopilot;
    let path = copilot_config_paths(client, &home.0).remove(0);
    home.save(&path, &json!({"keep": true}));
    assert!(build_copilot_updates(
        client,
        &home.0,
        "http://localhost/v1",
        "key",
        "model",
        &[],
        false
    )
    .is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "{\"keep\":true}");
}

#[test]
fn copilot_helper_uses_environment_without_putting_key_in_arguments() {
    let home = Home::new();
    home.apply(AgentClient::CopilotCli, "model with spaces");
    let path = copilot_config_paths(AgentClient::CopilotCli, &home.0).remove(0);
    #[cfg(not(unix))]
    let executable = env::current_exe().unwrap();
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        let executable = home.0.join("copilot argv recorder");
        fs::write(&executable, "#!/bin/sh\nprintf '%s\\0' \"$@\"; printf '%s\\0' \"$COPILOT_MODEL\" \"$COPILOT_PROVIDER_API_KEY\" \"${COPILOT_PROVIDER_BEARER_TOKEN-unset}\"\n").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        executable
    };
    let args = [
        "ezcpa".into(),
        "--cpa-copilot-cli".into(),
        path.into_os_string(),
        executable.into_os_string(),
        "--help".into(),
        "two words".into(),
        "".into(),
        "$(literal); & | %PATH% !bang! 日本語".into(),
        "--cpa-antigravity-cli".into(),
        "--cpa-copilot-cli".into(),
        "--portable-update-helper".into(),
        "a\"b".into(),
        "C:\\Work files\\".into(),
        "--verbose".into(),
        "--verbose".into(),
    ];
    let mut command = copilot_helper_command(&args).unwrap();
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        args.iter().skip(4).map(|value| value.as_os_str()).collect::<Vec<_>>()
    );
    let environment = command
        .get_envs()
        .collect::<std::collections::HashMap<_, _>>();
    assert_eq!(
        environment[std::ffi::OsStr::new("COPILOT_MODEL")],
        Some(std::ffi::OsStr::new("model with spaces"))
    );
    assert_eq!(
        environment[std::ffi::OsStr::new("COPILOT_PROVIDER_API_KEY")],
        Some(std::ffi::OsStr::new("fixture-key"))
    );
    assert_eq!(
        environment[std::ffi::OsStr::new("COPILOT_PROVIDER_BEARER_TOKEN")],
        None
    );
    #[cfg(unix)]
    {
        let expected = args.iter().skip(4).map(|value| value.to_str().unwrap().to_string())
            .chain(["model with spaces".into(), "fixture-key".into(), "unset".into()]).collect::<Vec<_>>();
        let output = command.output().unwrap();
        assert!(output.status.success());
        let received = output.stdout.strip_suffix(&[0]).unwrap().split(|byte| *byte == 0)
            .map(|value| String::from_utf8(value.to_vec()).unwrap()).collect::<Vec<_>>();
        assert_eq!(received, expected);
    }
}

#[test]
fn copilot_detection_requires_product_identity_and_actual_chat_extension() {
    assert_eq!(
        copilot_cli_version_output(
            "GitHub Copilot CLI 1.0.96.\nRun 'copilot update' to check for updates."
        ),
        Some("1.0.96".into())
    );
    for output in ["1.141.0", "Cannot find GitHub Copilot CLI (https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli)\nInstall GitHub Copilot CLI? (y/N):", "GitHub Copilot CLI is not installed", "GitHub Copilot CLI 1.0.96. Install now?"] {
        assert_eq!(copilot_cli_version_output(output), None);
    }
    for client in [AgentClient::CopilotCli] {
        assert!(!agent_installation_detected(client, None, true, true));
        assert!(!agent_installation_detected(
            client,
            Some("1.0.96"),
            false,
            false
        ));
        assert!(agent_installation_detected(
            client,
            Some("1.0.96"),
            true,
            false
        ));
    }
}

#[cfg(target_os = "windows")]
#[test]
fn copilot_detection_separates_vscode_installation_from_chat_plugin() {
    let home = Home::new();
    let shim = home.0.join("copilot.cmd");
    fs::write(&shim, "@echo off\r\necho Cannot find GitHub Copilot CLI\r\necho Install GitHub Copilot CLI? (y/N):\r\nexit /b 0\r\n").unwrap();
    let status = inspect_agent_config_with_executables(
        AgentClient::CopilotCli,
        &home.0,
        8317,
        "fixture",
        Some(&shim),
        None,
    );
    assert!(!status.installed);
    assert!(status.version.is_none());
    assert!(status.launch_targets.is_empty());
    fs::write(
        &shim,
        "@echo off\r\necho GitHub Copilot CLI 1.0.96.\r\nexit /b 1\r\n",
    )
    .unwrap();
    assert!(detect_copilot_cli(&home.0, Some(&shim)).is_none());
    fs::write(
        &shim,
        "@echo off\r\necho GitHub Copilot CLI 1.0.96.\r\nexit /b 0\r\n",
    )
    .unwrap();
    let status = inspect_agent_config_with_executables(
        AgentClient::CopilotCli,
        &home.0,
        8317,
        "fixture",
        Some(&shim),
        None,
    );
    assert!(status.installed);
    assert_eq!(status.version.as_deref(), Some("1.0.96"));
    assert_eq!(status.launch_targets.len(), 1);
}

#[test]
fn copilot_native_credential_rotation_and_template_preserve_user_models() {
    let home = Home::new();
    let path = copilot_config_paths(AgentClient::VscodeCopilot, &home.0).remove(0);
    let cache = path.parent().unwrap().join("ezcpa-copilot").join("credential.json");
    let reference = "${input:chat.lm.secret.fixture-native}";
    home.save(&cache, &json!({"keyHash": sha256_bytes(b"fixture-key"), "secretReference": reference}));
    home.save(&path, &json!([{"vendor": "ollama", "name": "Keep me", "models": []}]));
    home.apply(AgentClient::VscodeCopilot, "native-model");
    let content = read_optional_text(&path).unwrap().unwrap();
    assert!(!content.contains("fixture-key"));
    let root = read_groups(&path, Some(&content)).unwrap();
    assert_eq!(root[1]["apiKey"], reference);
    assert!(inspect_copilot_config(AgentClient::VscodeCopilot, &[path.clone()], 8317, "fixture-key").unwrap().0);
    assert!(!inspect_copilot_config(AgentClient::VscodeCopilot, &[path.clone()], 8317, "rotated-key").unwrap().0);
    assert!(setup::cached_vscode_secret(&path, "rotated-key").is_none());
    let updates = build_copilot_updates(AgentClient::VscodeCopilot, &home.0,
        "http://127.0.0.1:8317/v1", "fixture-key", "new-model", &[], true).unwrap();
    let updated = read_groups(&path, Some(&updates[0].after)).unwrap();
    assert_eq!(updated[0], root[0]);
    assert_eq!(updated[1]["apiKey"], reference);
    assert_eq!(updated[1]["models"][0]["id"], "new-model");
}

#[cfg(windows)]
#[test]
fn copilot_windows_status_never_executes_wrappers_even_on_repeated_failure() {
    let home = Home::new();
    let root = home.0.join("Microsoft VS Code");
    let cli = root.join("bin/code.cmd");
    let exe = root.join("Code.exe");
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    let marker = home.0.join("unexpected-launch");
    fs::write(&cli, format!("@echo off\r\necho launched>\"{}\"\r\n", marker.display())).unwrap();
    fs::write(&exe, "not executable").unwrap();
    let app = root.join("resources/app");
    home.save(&app.join("product.json"), &json!({"applicationName":"code"}));
    home.save(&app.join("package.json"), &json!({"version":"1.142.0"}));
    let package = app.join("extensions/copilot/package.json");
    home.save(&package, &json!({"publisher":"GitHub","name":"copilot-chat","version":"0.69.0"}));
    for path in [&exe, &cli] {
        for _ in 0..2 {
            let status = inspect_agent_config_with_executables(
                AgentClient::VscodeCopilot, &home.0, 8317, "fixture", Some(path), None);
            assert_eq!(status.app_version.as_deref(), Some("1.142.0"));
            assert_eq!(status.plugin_version.as_deref(), Some("0.69.0"));
            assert!(status.installed);
        }
    }
    fs::remove_file(app.join("product.json")).unwrap();
    for _ in 0..2 {
        assert!(read_vscode_version(&cli, &home.0).is_none());
        assert!(read_vscode_copilot_version(&cli, &home.0).is_none());
    }
    assert!(!marker.exists(), "status detection executed the wrapper");
}

#[test]
fn copilot_metadata_reads_macos_and_linux_layouts_without_executing() {
    let home = Home::new();
    for (directory, gui_path, cli_path, app_path) in [
        ("mac/Visual Studio Code.app", "Contents/MacOS/Electron", "Contents/Resources/app/bin/code", "Contents/Resources/app"),
        ("linux/usr/share/code", "code", "bin/code", "resources/app"),
        ("linux-tar/VSCode-linux-x64", "code", "bin/code", "resources/app"),
    ] {
        let root = home.0.join(directory);
        let app = root.join(app_path);
        let marker = home.0.join("unexpected-unix-launch");
        let script = format!("#!/bin/sh\nprintf launched > '{}'\n", marker.display());
        let gui = root.join(gui_path);
        let cli = root.join(cli_path);
        for path in [&gui, &cli] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, &script).unwrap();
            #[cfg(unix)] {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        home.save(&app.join("product.json"), &json!({"applicationName":"code"}));
        home.save(&app.join("package.json"), &json!({"version":"1.142.0"}));
        home.save(&app.join("extensions/copilot/package.json"),
            &json!({"publisher":"GitHub","name":"copilot-chat","version":"0.70.0"}));
        for path in [&gui, &cli] {
            for _ in 0..2 {
                assert_eq!(read_vscode_version(path, &home.0).as_deref(), Some("1.142.0"));
                assert_eq!(read_vscode_copilot_version(path, &home.0).as_deref(), Some("0.70.0"));
            }
        }
        #[cfg(unix)] {
            let link = root.join("code-link");
            std::os::unix::fs::symlink(&cli, &link).unwrap();
            assert_eq!(read_vscode_version(&link, &home.0).as_deref(), Some("1.142.0"));
        }
        fs::write(app.join("product.json"), "invalid JSON").unwrap();
        for _ in 0..2 {
            assert!(read_vscode_version(&cli, &home.0).is_none());
            assert!(read_vscode_copilot_version(&gui, &home.0).is_none());
        }
        assert!(!marker.exists());
    }
}

#[test]
fn copilot_macos_insiders_uses_adjacent_portable_extensions() {
    let home = Home::new();
    let bundle = home.0.join("Applications/Visual Studio Code - Insiders.app");
    let exe = bundle.join("Contents/MacOS/Electron");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, "must not execute").unwrap();
    home.save(&bundle.join("Contents/Resources/app/product.json"), &json!({"applicationName":"code-insiders"}));
    let extensions = home.0.join("Applications/code-insiders-portable-data/extensions");
    home.save(&extensions.join("extensions.json"), &json!([{
        "identifier":{"id":"github.copilot-chat"}, "version":"0.71.0",
        "relativeLocation":"github.copilot-chat-0.71.0"
    }]));
    home.save(&extensions.join("github.copilot-chat-0.71.0/package.json"),
        &json!({"publisher":"GitHub","name":"copilot-chat","version":"0.71.0"}));
    assert_eq!(read_vscode_copilot_version(&exe, &home.0).as_deref(), Some("0.71.0"));
}

#[cfg(windows)]
#[test]
fn copilot_windows_metadata_selects_active_update_and_extension_registry() {
    let home = Home::new();
    let root = home.0.join("VS Code Insiders");
    let exe = root.join("Code - Insiders.exe");
    let cli = root.join("bin/code-insiders.cmd");
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::write(&exe, "not executable").unwrap();
    fs::write(&cli, "@echo off\r\n\"%~dp0..\\Code - Insiders.exe\" \"%~dp0..\\0123456789\\resources\\app\\out\\cli.js\" %*\r\n").unwrap();
    let app = root.join("0123456789/resources/app");
    for path in [&app, &root.join("resources/app")] {
        home.save(&path.join("product.json"), &json!({"applicationName":"code-insiders"}));
        home.save(&path.join("package.json"), &json!({"version":"1.143.0"}));
    }
    assert_eq!(read_vscode_version(&exe, &home.0).as_deref(), Some("1.143.0"));
    let extensions = home.0.join(".vscode-insiders/extensions");
    let package = extensions.join("github.copilot-chat-0.70.0/package.json");
    home.save(&package, &json!({"publisher":"GitHub","name":"copilot-chat","version":"0.70.0"}));
    assert!(read_vscode_copilot_version(&exe, &home.0).is_none());
    home.save(&extensions.join("extensions.json"), &json!([{
        "identifier":{"id":"GitHub.copilot-chat"}, "version":"0.70.0",
        "relativeLocation":"github.copilot-chat-0.70.0"
    }]));
    assert_eq!(read_vscode_copilot_version(&exe, &home.0).as_deref(), Some("0.70.0"));
    // Portable installations must not borrow extensions from the user's profile.
    fs::create_dir_all(root.join("data/extensions")).unwrap();
    assert!(read_vscode_copilot_version(&exe, &home.0).is_none());
    let portable = root.join("data/extensions");
    home.save(&portable.join("extensions.json"), &json!([{
        "identifier":{"id":"github.copilot-chat"}, "version":"0.71.0",
        "relativeLocation":"github.copilot-chat-0.71.0"
    }]));
    let portable_package = portable.join("github.copilot-chat-0.71.0/package.json");
    home.save(&portable_package, &json!({"publisher":"GitHub","name":"copilot-chat","version":"0.71.0"}));
    assert_eq!(read_vscode_copilot_version(&exe, &home.0).as_deref(), Some("0.71.0"));
    fs::remove_file(portable_package).unwrap();
    assert!(read_vscode_copilot_version(&exe, &home.0).is_none());
    fs::remove_file(app.join("product.json")).unwrap();
    assert!(read_vscode_version(&exe, &home.0).is_none(), "must not use stale root metadata");
}

#[test]
fn copilot_vscode_registers_all_models_with_individual_capabilities() {
    let path = Path::new("chatLanguageModels.json");
    let mut models = ["gpt-model", "claude-model", "gemini-model", "custom-alias", "unknown-model"]
        .map(|name| AgentModelOption {
            name: name.into(), alias: None, is_alias: false, context_window: None,
            input_modalities: None, harness_metadata: None, reasoning_levels: Vec::new(),
        }).to_vec();
    models[0].context_window = Some(256_000);
    models[0].input_modalities = Some(vec!["text".into(), "image".into()]);
    models[1].context_window = Some(200_000);
    models[1].input_modalities = Some(vec!["text".into()]);
    models[2].context_window = Some(1_000_000);
    models[2].input_modalities = Some(vec![]);
    models[3].is_alias = true;
    models[3].alias = Some("upstream-model".into());
    models[3].context_window = Some(8_192);
    models[4].context_window = Some(0);
    models.push(models[0].clone());
    let other = json!({"vendor": "openai", "name": "User provider", "models": [{"id": "user-model"}]});
    let before = json!([other, {"vendor": "customendpoint", "name": GROUP_NAME,
        "apiKey": "${input:chat.lm.secret.fixture}", "models": [{"id": "stale-model"}]}]).to_string();
    let build = |existing: &str, selected: &str| build_copilot_config(
        AgentClient::VscodeCopilot, path, Some(existing), "http://localhost/v1/",
        "plaintext-key", selected, &models).unwrap();
    let content = build(&before, "claude-model");
    let root: Value = serde_json::from_str(&content).unwrap();
    assert_eq!(root[0], other);
    assert_eq!(root.as_array().unwrap().len(), 2);
    assert_eq!(root[1]["apiKey"], "${input:chat.lm.secret.fixture}");
    assert!(!content.contains("plaintext-key"));
    let entries = root[1]["models"].as_array().unwrap();
    assert_eq!(entries.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(),
        ["claude-model", "gpt-model", "gemini-model", "custom-alias", "unknown-model"]);
    for (entry, (context, vision)) in entries.iter().zip([
        (200_000, false), (256_000, true), (1_000_000, true), (8_192, true), (128_000, true),
    ]) {
        assert_eq!(entry["contextWindow"], context);
        assert_eq!(entry["vision"], vision);
        assert_eq!(entry["url"], "http://localhost/v1/chat/completions");
        assert_eq!(entry["apiType"], "chat-completions");
        assert_eq!(entry["toolCalling"], true);
        assert!(entry["maxOutputTokens"].as_u64().unwrap() < context as u64);
        assert!(entry.get("maxInputTokens").is_none());
    }
    assert_eq!(build(&content, "claude-model"), content);
    let switched: Value = serde_json::from_str(&build(&content, "gemini-model")).unwrap();
    assert_eq!(switched[1]["models"][0]["id"], "gemini-model");
    assert_eq!(switched[1]["models"].as_array().unwrap().len(), 5);
}

#[test]
fn copilot_vscode_keeps_uncatalogued_selection_and_defaults_to_vision() {
    let path = Path::new("chatLanguageModels.json");
    for models in [vec![], vec![AgentModelOption {
        name: "available-model".into(), alias: None, is_alias: false,
        context_window: None, input_modalities: None, harness_metadata: None, reasoning_levels: Vec::new(),
    }]] {
        let content = build_copilot_config(AgentClient::VscodeCopilot, path, None,
            "http://localhost/v1", "key", "selected-model", &models).unwrap();
        let root: Value = serde_json::from_str(&content).unwrap();
        let entries = root[0]["models"].as_array().unwrap();
        assert_eq!(entries.len(), models.len() + 1);
        assert_eq!(entries[0]["id"], "selected-model");
        assert_eq!(entries[0]["vision"], true);
        assert_eq!(entries[0]["contextWindow"], 128_000);
    }
}

#[test]
fn copilot_vscode_uses_codex_context_parameters_and_reserves_output_budget() {
    let home = Home::new();
    let path = copilot_config_paths(AgentClient::VscodeCopilot, &home.0).remove(0);
    let mut runtime = codex_catalog::parse_runtime_models(&json!({"models": [
        {"slug": "large-model", "context_window": 1_000_000},
        {"slug": "limited-model", "context_window": 200_000},
        {"slug": "small-model", "max_context_window": 8_192},
        {"slug": "gpt-6-sol", "context_window": 272_000, "max_context_window": 872_000}
    ]})).unwrap();
    codex_catalog::apply_configured_context_limits(&mut runtime,
        "codex-api-key:\n  - models:\n      - name: upstream\n        alias: limited-model\n        max-context-length: 64000\n").unwrap();
    let mut models = ["large-model", "limited-model", "small-model", "gpt-6-sol"].map(|name| AgentModelOption {
        name: name.into(), alias: None, is_alias: false, context_window: None,
        input_modalities: None, harness_metadata: None, reasoning_levels: Vec::new(),
    });
    enrich_vscode_context_windows(&mut models, &runtime).unwrap();
    for (name, expected) in [("large-model", 1_000_000_u64), ("limited-model", 64_000), ("small-model", 8_192), ("gpt-6-sol", 272_000)] {
        let content = build_copilot_config(AgentClient::VscodeCopilot, &path, None,
            "http://localhost/v1", "${input:chat.lm.secret.fixture}", name, &models).unwrap();
        let root: Value = serde_json::from_str(&content).unwrap();
        let model = &root[0]["models"][0];
        assert_eq!(model["contextWindow"], expected);
        // Omitting maxInputTokens lets VS Code reserve output within the full window.
        assert!(model.get("maxInputTokens").is_none());
        let output = model["maxOutputTokens"].as_u64().unwrap();
        assert!(output > 0 && output < expected);
    }
}

#[cfg(unix)]
#[test]
fn linux_copilot_shim_symlink_and_snap_vscode_detection() {
    use std::os::unix::fs::symlink;

    let home = Home::new();
    let shim_target = home.0.join("code/bin/copilot-shim/copilot");
    fs::create_dir_all(shim_target.parent().unwrap()).unwrap();
    fs::write(&shim_target, "#!/bin/sh\n").unwrap();
    let symlink_path = home.0.join("usr-bin/copilot");
    fs::create_dir_all(symlink_path.parent().unwrap()).unwrap();
    symlink(&shim_target, &symlink_path).unwrap();
    assert!(
        is_vscode_copilot_shim(&symlink_path),
        "symlink pointing into copilot-shim must be recognized as a VS Code shim"
    );

    let snap_root = home.0.join("snap");
    let snap_bin = snap_root.join("bin/code");
    fs::create_dir_all(snap_bin.parent().unwrap()).unwrap();
    fs::write(&snap_bin, "#!/bin/sh\n").unwrap();
    let snap_app = snap_root.join("code/current/usr/share/code/resources/app");
    fs::create_dir_all(&snap_app).unwrap();
    fs::write(
        snap_app.join("product.json"),
        json!({"applicationName": "code"}).to_string(),
    )
    .unwrap();
    fs::write(
        snap_app.join("package.json"),
        json!({"version": "1.99.2"}).to_string(),
    )
    .unwrap();
    let (root, app, product) =
        detection::resolve_snap_vscode_installation_in_root(&snap_bin, &snap_root)
            .expect("Snap VS Code launcher must resolve to snap current app directory");
    assert_eq!(root, snap_root.join("code/current/usr/share/code"));
    assert_eq!(app, snap_app);
    assert_eq!(product["applicationName"], "code");
}

#[test]
fn vscode_copilot_config_path_falls_back_to_insiders_and_linux_flatpak() {
    let home = Home::new();
    let config_base = home.0.join("cfg");
    fs::create_dir_all(&config_base).unwrap();

    // Greenfield defaults to Stable Code/User.
    assert_eq!(
        vscode_copilot_config_path_in_base(&home.0, &config_base),
        config_base.join("Code/User/chatLanguageModels.json")
    );

    // Linux Flatpak VS Code directory is used when neither native Stable nor Insiders exists.
    let flatpak_user = home.0.join(".var/app/com.visualstudio.code/config/Code/User");
    fs::create_dir_all(&flatpak_user).unwrap();
    assert_eq!(
        vscode_copilot_config_path_in_base(&home.0, &config_base),
        flatpak_user.join("chatLanguageModels.json")
    );

    // Native Insiders beats Flatpak when Stable does not exist.
    let insiders_user = config_base.join("Code - Insiders/User");
    fs::create_dir_all(&insiders_user).unwrap();
    assert_eq!(
        vscode_copilot_config_path_in_base(&home.0, &config_base),
        insiders_user.join("chatLanguageModels.json")
    );

    // Native Stable always wins when present.
    let stable_user = config_base.join("Code/User");
    fs::create_dir_all(&stable_user).unwrap();
    assert_eq!(
        vscode_copilot_config_path_in_base(&home.0, &config_base),
        stable_user.join("chatLanguageModels.json")
    );
}
