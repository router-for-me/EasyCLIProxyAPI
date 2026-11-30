//! JavaScript patcher for the extracted `app.asar` of the isolated Antigravity CPA copy.
//!
//! Injects the embedded EasyCLIProxyAPI bridge runtime into `dist/ecpa-bridge/` and wires
//! `main.js`, `paths.js`, `languageServer.js`, `menu.js`, and `updater.js`.

use serde_json::json;
use std::fs;
use std::path::Path;

const BRIDGE_RUNTIME_FILES: &[(&str, &str)] = &[
    ("main.cjs", include_str!("bridge_runtime/main.cjs")),
    ("bridge-config.cjs", include_str!("bridge_runtime/bridge-config.cjs")),
    ("cloud-proxy.cjs", include_str!("bridge_runtime/cloud-proxy.cjs")),
    ("cloud-inventory.cjs", include_str!("bridge_runtime/cloud-inventory.cjs")),
    ("native-route.cjs", include_str!("bridge_runtime/native-route.cjs")),
    ("native-models.cjs", include_str!("bridge_runtime/native-models.cjs")),
    ("native-signatures.cjs", include_str!("bridge_runtime/native-signatures.cjs")),
    ("provider.cjs", include_str!("bridge_runtime/provider.cjs")),
    ("provider-wire.cjs", include_str!("bridge_runtime/provider-wire.cjs")),
    ("responses.cjs", include_str!("bridge_runtime/responses.cjs")),
    ("reasoning.cjs", include_str!("bridge_runtime/reasoning.cjs")),
    ("prompt-stability.cjs", include_str!("bridge_runtime/prompt-stability.cjs")),
    ("unoffered-tools.cjs", include_str!("bridge_runtime/unoffered-tools.cjs")),
    ("prefix-shape.cjs", include_str!("bridge_runtime/prefix-shape.cjs")),
    ("shared-config.cjs", include_str!("bridge_runtime/shared-config.cjs")),
    ("history-sync.cjs", include_str!("bridge_runtime/history-sync.cjs")),
    ("ls-restart.cjs", include_str!("bridge_runtime/ls-restart.cjs")),
];

fn replace_once(text: &str, expected: &str, replacement: &str, description: &str) -> Result<String, String> {
    let count = text.matches(expected).count();
    if count != 1 {
        return Err(format!(
            "Unsupported runtime: expected 1 {description}, found {count}"
        ));
    }
    Ok(text.replacen(expected, replacement, 1))
}

fn update_file(
    path: &Path,
    transform: impl FnOnce(String) -> Result<String, String>,
) -> Result<(), String> {
    let original = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
    // Normalize CRLF to LF for deterministic anchor matching
    let normalized = original.replace("\r\n", "\n");
    let updated = transform(normalized)?;
    fs::write(path, updated)
        .map_err(|e| format!("Failed to write '{}': {e}", path.display()))
}

fn patch_main(app_root: &Path) -> Result<(), String> {
    let path = app_root.join("dist/main.js");
    let bootstrap = r#""use strict";
{
    const app = require("electron").app;
    if (process.platform === "win32") app.setAppUserModelId("com.ecpa.antigravity");
    const path = require("node:path");
    const fs = require("node:fs");
    let target = {};
    try {
        target = JSON.parse(fs.readFileSync(path.join(__dirname, "ecpa-bridge", "bridge-target.json"), "utf8"));
    } catch {}
    const profile = target.profileDir
        ? path.resolve(target.profileDir)
        : path.join(path.dirname(process.execPath), "profile");
    const session = path.join(profile, "Session Data");
    const logs = path.join(profile, "logs");
    for (const dir of [profile, session, logs]) fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    app.setName("Antigravity CPA");
    app.setPath("userData", profile);
    app.setPath("sessionData", session);
    app.setPath("logs", logs);
}
"#;
    let lock_guard = "if (!gotTheLock) {\n    electron_1.app.quit();\n    process.exit(0);\n}";
    let lock_init = format!(
        "{lock_guard}\ntry {{\n    require(\"./ecpa-bridge/main.cjs\");\n}} catch (error) {{\n    console.error('[ecpa-antigravity] startup failed:', error);\n    electron_1.app.once('ready', () => {{\n        try {{\n            electron_1.dialog.showErrorBox('Antigravity CPA 无法启动', error.message);\n        }} finally {{\n            electron_1.app.exit(1);\n        }}\n    }});\n    return;\n}}"
    );
    update_file(&path, |mut source| {
        source = replace_once(&source, "\"use strict\";\n", bootstrap, "main strict directive")?;
        source = replace_once(
            &source,
            lock_guard,
            &lock_init,
            "bridge initialization after single-instance lock",
        )?;
        source = replace_once(
            &source,
            "        await (0, ideInstall_1.maybeShowIdeInstallWizard)(storageManager);",
            "        // The independent copy has no IDE data migration.",
            "IDE migration wizard",
        )?;
        source = replace_once(
            &source,
            "const PROTOCOL = (0, signInReturn_1.protocolSchemeFor)(electron_1.app.getName());",
            "const PROTOCOL = 'ecpa-agy';",
            "protocol selection",
        )?;
        source = replace_once(
            &source,
            "        });\n        // The app menu bar isn't reachable on Windows (hidden title bar), so",
            "        });\n        if (process.platform === \"win32\") require('./ecpa-bridge/main.cjs').addTrayMenu(tray_1.insertTrayMenuItem);\n        // The app menu bar isn't reachable on Windows (hidden title bar), so",
            "Windows tray insertion point",
        )?;
        Ok(source)
    })
}

fn patch_paths(app_root: &Path) -> Result<(), String> {
    let path = app_root.join("dist/paths.js");
    update_file(&path, |mut source| {
        source = replace_once(
            &source,
            "function getAppDataDirName() {\n    if (!electron_1.app.isPackaged) {\n        return 'antigravity-dev';\n    }\n    return electron_1.app.getName().toLowerCase().replace(/\\s+/g, '');\n}",
            "function getAppDataDirName() {\n    return 'ecpa-antigravity';\n}",
            "application data directory",
        )?;
        source = replace_once(
            &source,
            "return path_1.default.join(os_1.default.homedir(), '.gemini', getAppDataDirName());",
            "return path_1.default.join(electron_1.app.getPath('userData'), 'gemini', getAppDataDirName());",
            "application data path",
        )?;
        source = replace_once(
            &source,
            "return path_1.default.join(os_1.default.homedir(), '.gemini', 'config', 'config.json');",
            "return path_1.default.join(electron_1.app.getPath('userData'), 'gemini', 'config', 'config.json');",
            "settings path",
        )?;
        Ok(source)
    })
}

fn patch_language_server(app_root: &Path) -> Result<(), String> {
    let path = app_root.join("dist/languageServer.js");
    update_file(&path, |mut source| {
        source = replace_once(
            &source,
            "            '--enable_sidecars',",
            "            '--gemini_dir',\n            require(\"path\").join(require(\"electron\").app.getPath(\"userData\"), \"gemini\"),\n            '--config_dir',\n            'config',\n            '--enable_sidecars',",
            "language-server argument list",
        )?;
        source = replace_once(
            &source,
            "    const loginShellEnv = await shellEnvReads.take();",
            "    const loginShellEnv = await shellEnvReads.take();\n    const bridgeCloudEndpoint = await require('./ecpa-bridge/cloud-proxy.cjs').cloudEndpoint(lsDefaults_1.LS_CLOUD_CODE_ENDPOINT);",
            "language-server startup",
        )?;
        source = replace_once(
            &source,
            "            '--enable_sidecars',\n        ];",
            "            '--enable_sidecars',\n        ];\n        const bridgeCloudFlag = args.indexOf('--cloud_code_endpoint');\n        if (bridgeCloudFlag < 0) throw new Error('Language server arguments have no Cloud Code endpoint');\n        args[bridgeCloudFlag + 1] = bridgeCloudEndpoint;",
            "language-server cloud endpoint",
        )?;
        source = replace_once(
            &source,
            "        const env = { ...process.env, ...loginShellEnv };",
            "        const env = { ...process.env, ...loginShellEnv };\n        env['ANTIGRAVITY_AUTH_SUCCESS_APP'] = 'ecpa-agy';",
            "language-server environment",
        )?;
        source = replace_once(
            &source,
            "        const isSelfRestart = code === LS_RESTART_EXIT_CODE && !signal;",
            "        const isSelfRestart = (code === LS_RESTART_EXIT_CODE && !signal) || await require('./ecpa-bridge/ls-restart.cjs').beforeRestart();",
            "language-server restart request",
        )?;
        Ok(source)
    })
}

fn patch_menu(app_root: &Path) -> Result<(), String> {
    let path = app_root.join("dist/menu.js");
    update_file(&path, |source| {
        let start = "    // Add \"Check for Updates\" to the application menu on macOS.\n";
        let end = "    // Adds Docs to the Help menu.\n";
        if source.matches(start).count() != 1 || source.matches(end).count() != 1 {
            return Err("Unsupported runtime: updater menu is unrecognized".to_string());
        }
        let (before, remainder) = source.split_once(start).unwrap();
        let (_, after) = remainder.split_once(end).unwrap();
        let combined = format!("{before}{end}{after}");
        let marker = "    electron_1.Menu.setApplicationMenu(menu);";
        if combined.matches(marker).count() != 2 {
            return Err("Unsupported runtime: expected 2 application menu hooks".to_string());
        }
        Ok(combined.replace(
            marker,
            &format!("    require('./ecpa-bridge/main.cjs').addModelMenu(menu);\n{marker}"),
        ))
    })
}

fn patch_updater(app_root: &Path) -> Result<(), String> {
    let path = app_root.join("dist/updater.js");
    let guards = [
        ("function initAutoUpdater(isHeadless, settingsService) {", "return;"),
        ("function checkForUpdates(isManual = false) {", "return;"),
        ("async function quitAndInstall(isSilent = false) {", "return;"),
        ("function applyHostUpdate() {", "return false;"),
        ("function headlessQuitAndInstall(downloadedFilePath) {", "return;"),
    ];
    update_file(&path, |mut source| {
        for (sig, guard) in guards {
            source = replace_once(
                &source,
                sig,
                &format!("{sig}\n    {guard} // This independent copy is managed by EasyCLIProxyAPI."),
                &format!("updater {sig}"),
            )?;
        }
        Ok(source)
    })
}

/// Applies macOS-specific development Electron runtime shims (`isPackaged`, `resourcesPath`, protocol).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn patch_macos_development_runtime(app_root: &Path) -> Result<(), String> {
    const RESOURCES_EXPRESSION: &str =
        r#"require("path").dirname(require("electron").app.getAppPath())"#;
    const PACKAGED_FILES: &[&str] = &[
        "cablev2.js",
        "computer/index.js",
        "computer/permissionsIpc.js",
        "debugConsole.js",
        "keybindings.js",
        "languageServer.js",
        "main.js",
        "paths.js",
        "updater.js",
        "utils.js",
    ];
    let dist = app_root.join("dist");
    for name in PACKAGED_FILES {
        let path = dist.join(name);
        if path.is_file() {
            update_file(&path, |source| {
                Ok(source
                    .replace("electron_1.app?.isPackaged", "true")
                    .replace("electron_1.app.isPackaged", "true")
                    .replace("process.resourcesPath", RESOURCES_EXPRESSION))
            })?;
        }
    }
    let main = dist.join("main.js");
    update_file(&main, |source| {
        replace_once(
            &source,
            "if (!electron_1.app.isDefaultProtocolClient(PROTOCOL, ...protocolClientArgs)) {\n    electron_1.app.setAsDefaultProtocolClient(PROTOCOL, ...protocolClientArgs);\n}",
            "// The application launcher owns this copy's URL scheme.",
            "protocol registration",
        )
    })
}

/// Installs the embedded bridge runtime into `app_root/dist/ecpa-bridge`, writes `bridge-target.json`,
/// and applies all JS patches + `package.json` branding.
pub(crate) fn install_bridge_runtime(
    app_root: &Path,
    bridge_config_path: &Path,
    diagnostics_dir: &Path,
    profile_dir: &Path,
) -> Result<(), String> {
    let runtime_dir = app_root.join("dist/ecpa-bridge");
    fs::create_dir_all(&runtime_dir)
        .map_err(|e| format!("Failed to create dist/ecpa-bridge directory: {e}"))?;
    for (name, contents) in BRIDGE_RUNTIME_FILES {
        fs::write(runtime_dir.join(name), contents)
            .map_err(|e| format!("Failed to write bridge runtime file '{name}': {e}"))?;
    }
    let target = json!({
        "bridgeConfigPath": bridge_config_path.to_string_lossy(),
        "diagnosticsDir": diagnostics_dir.to_string_lossy(),
        "profileDir": profile_dir.to_string_lossy(),
    });
    fs::write(
        runtime_dir.join("bridge-target.json"),
        serde_json::to_string_pretty(&target)
            .map_err(|e| format!("Failed to serialize bridge-target.json: {e}"))?,
    )
    .map_err(|e| format!("Failed to write bridge-target.json: {e}"))?;

    patch_main(app_root)?;
    patch_paths(app_root)?;
    patch_language_server(app_root)?;
    patch_menu(app_root)?;
    patch_updater(app_root)?;

    let pkg_path = app_root.join("package.json");
    let pkg_raw = fs::read_to_string(&pkg_path)
        .map_err(|e| format!("Failed to read package.json: {e}"))?;
    let mut pkg: serde_json::Value = serde_json::from_str(&pkg_raw)
        .map_err(|e| format!("Failed to parse package.json: {e}"))?;
    if let Some(obj) = pkg.as_object_mut() {
        obj.insert("productName".to_string(), json!("Antigravity CPA"));
    }
    fs::write(
        &pkg_path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&pkg)
                .map_err(|e| format!("Failed to serialize package.json: {e}"))?
        ),
    )
    .map_err(|e| format!("Failed to write package.json: {e}"))?;

    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn write_synthetic_app_tree(app_root: &Path, version: &str) {
        let dist = app_root.join("dist");
        fs::create_dir_all(&dist).unwrap();
        fs::write(
            app_root.join("package.json"),
            format!(r#"{{"name":"antigravity","version":"{version}","productName":"Antigravity"}}"#),
        )
        .unwrap();
        fs::write(
            dist.join("main.js"),
            "\"use strict\";\nconst PROTOCOL = (0, signInReturn_1.protocolSchemeFor)(electron_1.app.getName());\nif (!gotTheLock) {\n    electron_1.app.quit();\n    process.exit(0);\n}\nasync function init() {\n        await (0, ideInstall_1.maybeShowIdeInstallWizard)(storageManager);\n        });\n        // The app menu bar isn't reachable on Windows (hidden title bar), so\n}\n",
        )
        .unwrap();
        fs::write(
            dist.join("paths.js"),
            "function getAppDataDirName() {\n    if (!electron_1.app.isPackaged) {\n        return 'antigravity-dev';\n    }\n    return electron_1.app.getName().toLowerCase().replace(/\\s+/g, '');\n}\nfunction a(){ return path_1.default.join(os_1.default.homedir(), '.gemini', getAppDataDirName()); }\nfunction b(){ return path_1.default.join(os_1.default.homedir(), '.gemini', 'config', 'config.json'); }\n",
        )
        .unwrap();
        fs::write(
            dist.join("languageServer.js"),
            "async function start() {\n    const loginShellEnv = await shellEnvReads.take();\n    const args = [\n            '--cloud_code_endpoint', lsDefaults_1.LS_CLOUD_CODE_ENDPOINT,\n            '--enable_sidecars',\n        ];\n        const env = { ...process.env, ...loginShellEnv };\n        const isSelfRestart = code === LS_RESTART_EXIT_CODE && !signal;\n}\n",
        )
        .unwrap();
        fs::write(
            dist.join("menu.js"),
            "function buildMenu() {\n    // Add \"Check for Updates\" to the application menu on macOS.\n    addUpdaterItem();\n    // Adds Docs to the Help menu.\n    electron_1.Menu.setApplicationMenu(menu);\n    electron_1.Menu.setApplicationMenu(menu);\n}\n",
        )
        .unwrap();
        fs::write(
            dist.join("updater.js"),
            "function initAutoUpdater(isHeadless, settingsService) {\n}\nfunction checkForUpdates(isManual = false) {\n}\nasync function quitAndInstall(isSilent = false) {\n}\nfunction applyHostUpdate() {\n    return true;\n}\nfunction headlessQuitAndInstall(downloadedFilePath) {\n}\n",
        )
        .unwrap();
    }

    #[test]
    fn js_patcher_installs_runtime_and_patches_all_anchors() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-js-patch");
        let app_root = root.join("app");
        write_synthetic_app_tree(&app_root, "2.36.0");

        let bridge_cfg = root.join("bridge-config.json");
        let diag_dir = root.join("diagnostics");
        let profile_dir = root.join("profile");
        install_bridge_runtime(&app_root, &bridge_cfg, &diag_dir, &profile_dir).unwrap();

        assert!(app_root.join("dist/ecpa-bridge/cloud-proxy.cjs").is_file());
        assert!(app_root.join("dist/ecpa-bridge/unoffered-tools.cjs").is_file());
        assert!(app_root.join("dist/ecpa-bridge/history-sync.cjs").is_file());
        assert!(app_root.join("dist/ecpa-bridge/bridge-target.json").is_file());
        let target: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(app_root.join("dist/ecpa-bridge/bridge-target.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(target["profileDir"].as_str(), Some(profile_dir.to_string_lossy().as_ref()));

        let main_js = fs::read_to_string(app_root.join("dist/main.js")).unwrap();
        assert!(main_js.contains("com.ecpa.antigravity"));
        assert!(main_js.contains("const PROTOCOL = 'ecpa-agy';"));
        assert!(main_js.contains("target.profileDir"));
        assert!(!main_js.contains("app.getPath(\"appData\")"));
        assert!(main_js.contains("addTrayMenu"));
        let lock_pos = main_js.find("if (!gotTheLock)").unwrap();
        let bridge_init_pos = main_js.find("require(\"./ecpa-bridge/main.cjs\")").unwrap();
        assert!(bridge_init_pos > lock_pos);
        assert!(main_js.contains("electron_1.app.once('ready'"));

        let ls_js = fs::read_to_string(app_root.join("dist/languageServer.js")).unwrap();
        assert!(ls_js.contains("cloud-proxy.cjs"));
        assert!(ls_js.contains("args[bridgeCloudFlag + 1] = bridgeCloudEndpoint;"));
        assert!(ls_js.contains("ANTIGRAVITY_AUTH_SUCCESS_APP"));

        let updater_js = fs::read_to_string(app_root.join("dist/updater.js")).unwrap();
        assert!(updater_js.contains("return false; // This independent copy is managed by EasyCLIProxyAPI."));

        let pkg: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(app_root.join("package.json")).unwrap()).unwrap();
        assert_eq!(pkg["productName"], "Antigravity CPA");

        let _ = fs::remove_dir_all(&root);
    }
}
