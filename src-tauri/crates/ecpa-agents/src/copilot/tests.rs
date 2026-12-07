use super::*;
use std::ffi::OsStr;

const VS: AgentClient = AgentClient::VscodeCopilot;
const CLI: AgentClient = AgentClient::CopilotCli;

struct Home(PathBuf);
impl Home {
    fn new() -> Self {
        let path = crate::unique_test_temp_path("cpa-copilot-test");
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, path: &Path, data: impl AsRef<[u8]>) {
        assert!(path.starts_with(&self.0));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fn save(&self, path: &Path, value: &Value) { self.write(path, serde_json::to_vec(value).unwrap()); }
    fn vscode_path(&self) -> PathBuf { copilot_config_paths(VS, &self.0).remove(0) }
    fn cred_path(p: &Path) -> PathBuf { p.parent().unwrap().join("ezcpa-copilot/credential.json") }
    fn save_cred(&self, p: &Path, key: &str, secret_ref: &str) {
        self.save(&Self::cred_path(p), &json!({"keyHash": sha256_bytes(key.as_bytes()), "secretReference": secret_ref}));
    }
    fn save_vscode_app(&self, app: &Path, name: &str, ver: &str, ext_ver: Option<&str>) {
        self.save(&app.join("product.json"), &json!({"applicationName": name}));
        self.save(&app.join("package.json"), &json!({"version": ver}));
        if let Some(v) = ext_ver {
            self.save(&app.join("extensions/copilot/package.json"), &json!({"publisher": "GitHub", "name": "copilot-chat", "version": v}));
        }
    }
    fn save_ext_pkg(&self, dir: &Path, ver: &str) -> PathBuf {
        let p = dir.join(format!("github.copilot-chat-{ver}/package.json"));
        self.save(&p, &json!({"publisher": "GitHub", "name": "copilot-chat", "version": ver}));
        p
    }
    fn save_ext_index(&self, dir: &Path, id: &str, ver: &str) {
        self.save(&dir.join("extensions.json"), &json!([{"identifier": {"id": id}, "version": ver, "relativeLocation": format!("github.copilot-chat-{ver}")}]));
    }
    fn groups(&self, path: &Path) -> Value { read_groups(path, read_optional_text(path).unwrap().as_deref()).unwrap() }
    fn vs_updates(&self, key: &str, model: &str, template: bool) -> Result<Vec<AgentFileUpdate>, String> {
        build_copilot_updates(VS, &self.0, "http://127.0.0.1:8317/v1", key, model, &[], template)
    }
    fn apply(&self, client: AgentClient, model: &str) {
        let paths = config_paths(client.id(), &self.0).unwrap();
        let before = config_images(&paths).unwrap();
        let updates = build_copilot_updates(client, &self.0, "http://127.0.0.1:8317/v1", "fixture-key", model, &[], false).unwrap();
        config_updates(client.id(), &self.0, &before, &updates, "update", Some(model.into()), None).unwrap();
    }
}
impl Drop for Home {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn model_with(name: &str, ctx: Option<u64>, mods: Option<&[&str]>, alias: Option<&str>) -> AgentModelOption {
    AgentModelOption {
        name: name.into(), alias: alias.map(Into::into), is_alias: alias.is_some(), context_window: ctx,
        input_modalities: mods.map(|m| m.iter().map(|s| (*s).into()).collect()),
        harness_metadata: None, reasoning_levels: Vec::new(),
    }
}

#[test]
fn copilot_vscode_template_and_credential_rotation_preserve_user_models() {
    let home = Home::new();
    let (path, cache) = (home.vscode_path(), Home::cred_path(&home.vscode_path()));
    assert_eq!(home.vs_updates("first-key", "model", true).err().as_deref(), Some("COPILOT_SETUP_REQUIRED"));
    assert!(!path.exists());
    home.save_cred(&path, "first-key", "${input:chat.lm.secret.first}");
    let updates = home.vs_updates("first-key", "model", true).unwrap();
    home.save(&path, &serde_json::from_str::<Value>(&updates[0].after).unwrap());
    let (before, cache_before) = (fs::read(&path).unwrap(), fs::read(&cache).unwrap());
    assert_eq!(home.vs_updates("rotated-key", "model", true).err().as_deref(), Some("COPILOT_SETUP_REQUIRED"));
    assert_eq!((fs::read(&path).unwrap(), fs::read(&cache).unwrap()), (before.clone(), cache_before));
    home.save_cred(&path, "rotated-key", "${input:chat.lm.secret.rotated}");
    let updated: Value = serde_json::from_str(&home.vs_updates("rotated-key", "model", true).unwrap()[0].after).unwrap();
    assert!(updated[0]["apiKey"] == "${input:chat.lm.secret.rotated}" && fs::read(&path).unwrap() == before);

    let h2 = Home::new();
    let p2 = h2.vscode_path();
    let reference = "${input:chat.lm.secret.fixture-native}";
    h2.save_cred(&p2, "fixture-key", reference);
    h2.save(&p2, &json!([{"vendor": "ollama", "name": "Keep me", "models": []}]));
    h2.apply(VS, "native-model");
    let content = read_optional_text(&p2).unwrap().unwrap();
    assert!(!content.contains("fixture-key"));
    let root = read_groups(&p2, Some(&content)).unwrap();
    assert_eq!(root[1]["apiKey"], reference);
    assert!(inspect_copilot_config(VS, &[p2.clone()], 8317, "fixture-key").unwrap().0);
    assert!(!inspect_copilot_config(VS, &[p2.clone()], 8317, "rotated-key").unwrap().0);
    assert!(setup::cached_vscode_secret(&p2, "rotated-key").is_none());
    let updated = read_groups(&p2, Some(&h2.vs_updates("fixture-key", "new-model", true).unwrap()[0].after)).unwrap();
    assert_eq!((&updated[0], &updated[1]["apiKey"], &updated[1]["models"][0]["id"]), (&root[0], &json!(reference), &json!("new-model")));
}

#[test]
fn copilot_cli_and_vscode_apply_inspect_update_restore_and_reject_invalid() {
    let home = Home::new();
    let paths = copilot_config_paths(CLI, &home.0);
    home.save(&paths[0], &json!({"custom": true}));
    home.apply(CLI, "first-model");
    assert_eq!(inspect_copilot_config(CLI, &paths, 8317, "fixture-key").unwrap(), (true, Some("first-model".into())));
    assert!(!inspect_copilot_config(CLI, &paths, 8318, "fixture-key").unwrap().0);
    home.apply(CLI, "second-model");
    let restored = prepare_recorded_integration_restore(CLI, &paths, &config_images(&paths).unwrap()).unwrap().unwrap();
    assert_eq!(parse(&paths[0], text(restored[0].1.as_deref()).unwrap()).unwrap(), json!({"custom": true}));

    let path = home.vscode_path();
    let other = json!({"name": "User models", "vendor": "openai", "apiKey": "${input:user-secret}"});
    home.save(&path, &json!([other]));
    home.apply(VS, "first-model");
    let mut root = home.groups(&path);
    assert!(root[0] == other && root[1].get("apiKey").is_none() && !inspect_copilot_config(VS, &[path.clone()], 8317, "fixture-key").unwrap().0);
    root[1]["apiKey"] = json!("${input:chat.lm.secret.fixture}");
    home.save(&path, &root);
    home.save_cred(&path, "fixture-key", "${input:chat.lm.secret.fixture}");
    home.apply(VS, "second-model");
    let mut root = home.groups(&path);
    assert_eq!((&root[1]["apiKey"], &root[1]["models"][0]["id"]), (&json!("${input:chat.lm.secret.fixture}"), &json!("second-model")));
    assert!(!serde_json::to_string(&root).unwrap().contains("fixture-key") && inspect_copilot_config(VS, &[path.clone()], 8317, "fixture-key").unwrap().0);
    root[0]["custom"] = json!("external-edit");
    root.as_array_mut().unwrap().push(json!({"name": "New provider", "vendor": "ollama"}));
    home.save(&path, &root);
    let restored = prepare_recorded_integration_restore(VS, &[path.clone()], &config_images(&[path.clone()]).unwrap()).unwrap().unwrap();
    let val = read_groups(&path, text(restored[0].1.as_deref()).unwrap()).unwrap();
    assert_eq!((val.as_array().unwrap().len(), &val[0]["custom"], &val[1]["vendor"]), (2, &json!("external-edit"), &json!("ollama")));

    let bad = Home::new();
    let bp = bad.vscode_path();
    bad.save(&bp, &json!({"keep": true}));
    assert!(build_copilot_updates(VS, &bad.0, "http://localhost/v1", "key", "model", &[], false).is_err());
    assert_eq!(fs::read_to_string(bp).unwrap(), "{\"keep\":true}");
}

#[test]
fn copilot_helper_uses_environment_without_putting_key_in_arguments() {
    let home = Home::new();
    home.apply(CLI, "model with spaces");
    let path = copilot_config_paths(CLI, &home.0).remove(0);
    #[cfg(not(unix))]
    let executable = env::current_exe().unwrap();
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        let exe = home.0.join("copilot argv recorder");
        home.write(&exe, "#!/bin/sh\nprintf '%s\\0' \"$@\"; printf '%s\\0' \"$COPILOT_MODEL\" \"$COPILOT_PROVIDER_API_KEY\" \"${COPILOT_PROVIDER_BEARER_TOKEN-unset}\"\n");
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        exe
    };
    let extra = ["--help", "two words", "", "$(literal); & | %PATH% !bang! 日本語",
        "--cpa-antigravity-cli", "--cpa-copilot-cli", "--portable-update-helper", "a\"b", "C:\\Work files\\", "--verbose", "--verbose"];
    let mut args = vec!["ezcpa".into(), "--cpa-copilot-cli".into(), path.into_os_string(), executable.into_os_string()];
    args.extend(extra.iter().map(|s| (*s).into()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut cmd = copilot_helper_command(&args).unwrap();
    assert_eq!(cmd.get_args().collect::<Vec<_>>(), extra.iter().map(|s| OsStr::new(*s)).collect::<Vec<_>>());
    let env: std::collections::HashMap<_, _> = cmd.get_envs().collect();
    assert_eq!((env[OsStr::new("COPILOT_MODEL")], env[OsStr::new("COPILOT_PROVIDER_API_KEY")], env[OsStr::new("COPILOT_PROVIDER_BEARER_TOKEN")]),
        (Some(OsStr::new("model with spaces")), Some(OsStr::new("fixture-key")), None));
    #[cfg(unix)]
    {
        let expected: Vec<String> = extra.iter().map(|s| (*s).into()).chain(["model with spaces".into(), "fixture-key".into(), "unset".into()]).collect();
        let output = cmd.output().unwrap();
        assert!(output.status.success());
        let received: Vec<String> = output.stdout.strip_suffix(&[0]).unwrap().split(|&b| b == 0).map(|v| String::from_utf8(v.to_vec()).unwrap()).collect();
        assert_eq!(received, expected);
    }
}

#[test]
fn copilot_detection_requires_product_identity_and_actual_chat_extension() {
    assert_eq!(copilot_cli_version_output("GitHub Copilot CLI 1.0.96.\nRun 'copilot update' to check for updates."), Some("1.0.96".into()));
    for out in [
        "1.141.0",
        "Cannot find GitHub Copilot CLI (https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli)\nInstall GitHub Copilot CLI? (y/N):",
        "GitHub Copilot CLI is not installed", "GitHub Copilot CLI 1.0.96. Install now?",
    ] { assert_eq!(copilot_cli_version_output(out), None); }
    assert!(!agent_installation_detected(CLI, None, true, true) && !agent_installation_detected(CLI, Some("1.0.96"), false, false)
        && agent_installation_detected(CLI, Some("1.0.96"), true, false));
}

#[cfg(target_os = "windows")]
#[test]
fn copilot_detection_separates_vscode_installation_from_chat_plugin() {
    let home = Home::new();
    let shim = home.0.join("copilot.cmd");
    home.write(&shim, "@echo off\r\necho Cannot find GitHub Copilot CLI\r\necho Install GitHub Copilot CLI? (y/N):\r\nexit /b 0\r\n");
    let st = inspect_agent_config_with_executables(CLI, &home.0, 8317, "fixture", Some(&shim), None);
    assert!(!st.installed && st.version.is_none() && st.launch_targets.is_empty());
    home.write(&shim, "@echo off\r\necho GitHub Copilot CLI 1.0.96.\r\nexit /b 1\r\n");
    assert!(detect_copilot_cli(&home.0, Some(&shim)).is_none());
    home.write(&shim, "@echo off\r\necho GitHub Copilot CLI 1.0.96.\r\nexit /b 0\r\n");
    let st = inspect_agent_config_with_executables(CLI, &home.0, 8317, "fixture", Some(&shim), None);
    assert!(st.installed && st.version.as_deref() == Some("1.0.96") && st.launch_targets.len() == 1);
}

#[cfg(windows)]
#[test]
fn copilot_windows_status_never_executes_wrappers_even_on_repeated_failure() {
    let home = Home::new();
    let root = home.0.join("Microsoft VS Code");
    let (cli, exe, marker) = (root.join("bin/code.cmd"), root.join("Code.exe"), home.0.join("unexpected-launch"));
    home.write(&cli, format!("@echo off\r\necho launched>\"{}\"\r\n", marker.display()));
    home.write(&exe, "not executable");
    let app = root.join("resources/app");
    home.save_vscode_app(&app, "code", "1.142.0", Some("0.69.0"));
    for p in [&exe, &cli] {
        for _ in 0..2 {
            let st = inspect_agent_config_with_executables(VS, &home.0, 8317, "fixture", Some(p), None);
            assert!(st.installed && st.app_version.as_deref() == Some("1.142.0") && st.plugin_version.as_deref() == Some("0.69.0"));
        }
    }
    fs::remove_file(app.join("product.json")).unwrap();
    for _ in 0..2 { assert!(read_vscode_version(&cli, &home.0).is_none() && read_vscode_copilot_version(&cli, &home.0).is_none()); }
    assert!(!marker.exists(), "status detection executed the wrapper");
}

#[test]
fn copilot_metadata_reads_macos_linux_and_portable_layouts_without_executing() {
    let home = Home::new();
    for (dir, gui_rel, cli_rel, app_rel) in [
        ("mac/Visual Studio Code.app", "Contents/MacOS/Electron", "Contents/Resources/app/bin/code", "Contents/Resources/app"),
        ("linux/usr/share/code", "code", "bin/code", "resources/app"),
        ("linux-tar/VSCode-linux-x64", "code", "bin/code", "resources/app"),
    ] {
        let root = home.0.join(dir);
        let (app, gui, cli, marker) = (root.join(app_rel), root.join(gui_rel), root.join(cli_rel), home.0.join("unexpected-unix-launch"));
        let script = format!("#!/bin/sh\nprintf launched > '{}'\n", marker.display());
        for p in [&gui, &cli] {
            home.write(p, &script);
            #[cfg(unix)]
            fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        home.save_vscode_app(&app, "code", "1.142.0", Some("0.70.0"));
        for p in [&gui, &cli] {
            for _ in 0..2 {
                assert_eq!((read_vscode_version(p, &home.0).as_deref(), read_vscode_copilot_version(p, &home.0).as_deref()), (Some("1.142.0"), Some("0.70.0")));
            }
        }
        #[cfg(unix)] {
            let link = root.join("code-link");
            std::os::unix::fs::symlink(&cli, &link).unwrap();
            assert_eq!(read_vscode_version(&link, &home.0).as_deref(), Some("1.142.0"));
        }
        fs::write(app.join("product.json"), "invalid JSON").unwrap();
        for _ in 0..2 { assert!(read_vscode_version(&cli, &home.0).is_none() && read_vscode_copilot_version(&gui, &home.0).is_none()); }
        assert!(!marker.exists());
    }
    let ih = Home::new();
    let bundle = ih.0.join("Applications/Visual Studio Code - Insiders.app");
    let exe = bundle.join("Contents/MacOS/Electron");
    ih.write(&exe, "must not execute");
    ih.save(&bundle.join("Contents/Resources/app/product.json"), &json!({"applicationName": "code-insiders"}));
    let ext = ih.0.join("Applications/code-insiders-portable-data/extensions");
    ih.save_ext_index(&ext, "github.copilot-chat", "0.71.0");
    ih.save_ext_pkg(&ext, "0.71.0");
    assert_eq!(read_vscode_copilot_version(&exe, &ih.0).as_deref(), Some("0.71.0"));
}

#[cfg(windows)]
#[test]
fn copilot_windows_metadata_selects_active_update_and_extension_registry() {
    let home = Home::new();
    let root = home.0.join("VS Code Insiders");
    let (exe, cli) = (root.join("Code - Insiders.exe"), root.join("bin/code-insiders.cmd"));
    home.write(&exe, "not executable");
    home.write(&cli, "@echo off\r\n\"%~dp0..\\Code - Insiders.exe\" \"%~dp0..\\0123456789\\resources\\app\\out\\cli.js\" %*\r\n");
    let app = root.join("0123456789/resources/app");
    for p in [&app, &root.join("resources/app")] { home.save_vscode_app(p, "code-insiders", "1.143.0", None); }
    assert_eq!(read_vscode_version(&exe, &home.0).as_deref(), Some("1.143.0"));
    let ext = home.0.join(".vscode-insiders/extensions");
    home.save_ext_pkg(&ext, "0.70.0");
    assert!(read_vscode_copilot_version(&exe, &home.0).is_none());
    home.save_ext_index(&ext, "GitHub.copilot-chat", "0.70.0");
    assert_eq!(read_vscode_copilot_version(&exe, &home.0).as_deref(), Some("0.70.0"));
    let portable = root.join("data/extensions");
    fs::create_dir_all(&portable).unwrap();
    assert!(read_vscode_copilot_version(&exe, &home.0).is_none());
    home.save_ext_index(&portable, "github.copilot-chat", "0.71.0");
    let portable_pkg = home.save_ext_pkg(&portable, "0.71.0");
    assert_eq!(read_vscode_copilot_version(&exe, &home.0).as_deref(), Some("0.71.0"));
    fs::remove_file(portable_pkg).unwrap();
    assert!(read_vscode_copilot_version(&exe, &home.0).is_none());
    fs::remove_file(app.join("product.json")).unwrap();
    assert!(read_vscode_version(&exe, &home.0).is_none(), "must not use stale root metadata");
}

#[test]
fn copilot_vscode_model_capabilities_defaults_and_codex_context_windows() {
    let path = Path::new("chatLanguageModels.json");
    let mut models = vec![
        model_with("gpt-model", Some(256_000), Some(&["text", "image"]), None),
        model_with("claude-model", Some(200_000), Some(&["text"]), None),
        model_with("gemini-model", Some(1_000_000), Some(&[]), None),
        model_with("custom-alias", Some(8_192), None, Some("upstream-model")),
        model_with("unknown-model", Some(0), None, None),
    ];
    models.push(models[0].clone());
    let other = json!({"vendor": "openai", "name": "User provider", "models": [{"id": "user-model"}]});
    let before = json!([other, {"vendor": "customendpoint", "name": GROUP_NAME,
        "apiKey": "${input:chat.lm.secret.fixture}", "models": [{"id": "stale-model"}]}]).to_string();
    let build = |existing: Option<&str>, selected: &str, list: &[AgentModelOption]| {
        build_copilot_config(VS, path, existing, "http://localhost/v1/", "plaintext-key", selected, list).unwrap()
    };
    let content = build(Some(&before), "claude-model", &models);
    let root: Value = serde_json::from_str(&content).unwrap();
    assert!(root[0] == other && root.as_array().unwrap().len() == 2 && root[1]["apiKey"] == "${input:chat.lm.secret.fixture}" && !content.contains("plaintext-key"));
    let entries = root[1]["models"].as_array().unwrap();
    assert_eq!(entries.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(),
        ["claude-model", "gpt-model", "gemini-model", "custom-alias", "unknown-model"]);
    for (e, (ctx, vision)) in entries.iter().zip([(200_000, false), (256_000, true), (1_000_000, true), (8_192, true), (128_000, true)]) {
        assert_eq!((&e["contextWindow"], &e["vision"], &e["url"], &e["apiType"], &e["toolCalling"]),
            (&json!(ctx), &json!(vision), &json!("http://localhost/v1/chat/completions"), &json!("chat-completions"), &json!(true)));
        assert!(e["maxOutputTokens"].as_u64().unwrap() < ctx as u64 && e.get("maxInputTokens").is_none());
    }
    assert_eq!(build(Some(&content), "claude-model", &models), content);
    let switched: Value = serde_json::from_str(&build(Some(&content), "gemini-model", &models)).unwrap();
    assert!(switched[1]["models"][0]["id"] == "gemini-model" && switched[1]["models"].as_array().unwrap().len() == 5);

    for list in [vec![], vec![model_with("available-model", None, None, None)]] {
        let root: Value = serde_json::from_str(&build(None, "selected-model", &list)).unwrap();
        let e = root[0]["models"].as_array().unwrap();
        assert_eq!((e.len(), &e[0]["id"], &e[0]["vision"], &e[0]["contextWindow"]), (list.len() + 1, &json!("selected-model"), &json!(true), &json!(128_000)));
    }

    let home = Home::new();
    let vpath = home.vscode_path();
    let mut runtime = codex_catalog::parse_runtime_models(&json!({"models": [
        {"slug": "large-model", "context_window": 1_000_000}, {"slug": "limited-model", "context_window": 200_000},
        {"slug": "small-model", "max_context_window": 8_192}, {"slug": "gpt-6-sol", "context_window": 272_000, "max_context_window": 872_000}
    ]})).unwrap();
    codex_catalog::apply_configured_context_limits(&mut runtime,
        "codex-api-key:\n  - models:\n      - name: upstream\n        alias: limited-model\n        max-context-length: 64000\n").unwrap();
    let mut enriched = ["large-model", "limited-model", "small-model", "gpt-6-sol"].map(|n| model_with(n, None, None, None));
    enrich_vscode_context_windows(&mut enriched, &runtime).unwrap();
    for (name, expected) in [("large-model", 1_000_000_u64), ("limited-model", 64_000), ("small-model", 8_192), ("gpt-6-sol", 272_000)] {
        let content = build_copilot_config(VS, &vpath, None, "http://localhost/v1", "${input:chat.lm.secret.fixture}", name, &enriched).unwrap();
        let m = &serde_json::from_str::<Value>(&content).unwrap()[0]["models"][0];
        let out = m["maxOutputTokens"].as_u64().unwrap();
        assert!(m["contextWindow"] == expected && m.get("maxInputTokens").is_none() && out > 0 && out < expected);
    }
}

#[cfg(unix)]
#[test]
fn linux_copilot_shim_symlink_and_snap_vscode_detection() {
    let home = Home::new();
    let shim_target = home.0.join("code/bin/copilot-shim/copilot");
    home.write(&shim_target, "#!/bin/sh\n");
    let link = home.0.join("usr-bin/copilot");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&shim_target, &link).unwrap();
    assert!(is_vscode_copilot_shim(&link), "symlink pointing into copilot-shim must be recognized as a VS Code shim");

    let snap_root = home.0.join("snap");
    let (snap_bin, snap_app) = (snap_root.join("bin/code"), snap_root.join("code/current/usr/share/code/resources/app"));
    home.write(&snap_bin, "#!/bin/sh\n");
    home.save_vscode_app(&snap_app, "code", "1.99.2", None);
    let (root, app, product) = detection::resolve_snap_vscode_installation_in_root(&snap_bin, &snap_root)
        .expect("Snap VS Code launcher must resolve to snap current app directory");
    assert_eq!((root, app, &product["applicationName"]), (snap_root.join("code/current/usr/share/code"), snap_app, &json!("code")));
}

#[test]
fn vscode_copilot_config_path_falls_back_to_insiders_and_linux_flatpak() {
    let home = Home::new();
    let base = home.0.join("cfg");
    fs::create_dir_all(&base).unwrap();
    let (flatpak, insiders, stable) = (home.0.join(".var/app/com.visualstudio.code/config/Code/User"), base.join("Code - Insiders/User"), base.join("Code/User"));
    for (create, expected_dir) in [(None, &stable), (Some(&flatpak), &flatpak), (Some(&insiders), &insiders), (Some(&stable), &stable)] {
        if let Some(dir) = create { fs::create_dir_all(dir).unwrap(); }
        assert_eq!(vscode_copilot_config_path_in_base(&home.0, &base), expected_dir.join("chatLanguageModels.json"));
    }
}
