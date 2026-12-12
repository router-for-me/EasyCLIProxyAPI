//! JavaScript patcher for the extracted `app.asar` of the isolated Antigravity CPA copy.

use crate::StrErr;
use serde_json::json;
use std::fs;
use std::path::Path;

const BRIDGE_RUNTIME_FILES: &[(&str, &str)] = &[
    ("bridge-config.cjs", include_str!("bridge_runtime/bridge-config.cjs")),
    ("canonical-json.cjs", include_str!("bridge_runtime/canonical-json.cjs")),
    ("cloud-inventory.cjs", include_str!("bridge_runtime/cloud-inventory.cjs")),
    ("cloud-proxy.cjs", include_str!("bridge_runtime/cloud-proxy.cjs")),
    ("generation-body.cjs", include_str!("bridge_runtime/generation-body.cjs")),
    ("history-projects.cjs", include_str!("bridge_runtime/history-projects.cjs")),
    ("history-sync.cjs", include_str!("bridge_runtime/history-sync.cjs")),
    ("http-body.cjs", include_str!("bridge_runtime/http-body.cjs")),
    ("ls-restart.cjs", include_str!("bridge_runtime/ls-restart.cjs")),
    ("main.cjs", include_str!("bridge_runtime/main.cjs")),
    ("mcp-json.cjs", include_str!("bridge_runtime/mcp-json.cjs")),
    ("mcp-sync.cjs", include_str!("bridge_runtime/mcp-sync.cjs")),
    ("model-provider-error.cjs", include_str!("bridge_runtime/model-provider-error.cjs")),
    ("native-models.cjs", include_str!("bridge_runtime/native-models.cjs")),
    ("native-route.cjs", include_str!("bridge_runtime/native-route.cjs")),
    ("native-signatures.cjs", include_str!("bridge_runtime/native-signatures.cjs")),
    ("orchestrator-roles.cjs", include_str!("bridge_runtime/orchestrator-roles.cjs")),
    ("prefix-shape.cjs", include_str!("bridge_runtime/prefix-shape.cjs")),
    ("prompt-history.cjs", include_str!("bridge_runtime/prompt-history.cjs")),
    ("prompt-stability.cjs", include_str!("bridge_runtime/prompt-stability.cjs")),
    ("provider-stream.cjs", include_str!("bridge_runtime/provider-stream.cjs")),
    ("provider-transport.cjs", include_str!("bridge_runtime/provider-transport.cjs")),
    ("provider-usage.cjs", include_str!("bridge_runtime/provider-usage.cjs")),
    ("provider-wire.cjs", include_str!("bridge_runtime/provider-wire.cjs")),
    ("provider.cjs", include_str!("bridge_runtime/provider.cjs")),
    ("reasoning.cjs", include_str!("bridge_runtime/reasoning.cjs")),
    ("responses-diagnostics.cjs", include_str!("bridge_runtime/responses-diagnostics.cjs")),
    ("responses-output.cjs", include_str!("bridge_runtime/responses-output.cjs")),
    ("responses.cjs", include_str!("bridge_runtime/responses.cjs")),
    ("shared-config.cjs", include_str!("bridge_runtime/shared-config.cjs")),
    ("unoffered-tools.cjs", include_str!("bridge_runtime/unoffered-tools.cjs")),
];

const MAIN_BOOTSTRAP: &str = r#""use strict";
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

const MAIN_LOCK_GUARD: &str = "if (!gotTheLock) {\n    electron_1.app.quit();\n    process.exit(0);\n}";
const MAIN_LOCK_INIT: &str = "if (!gotTheLock) {\n    electron_1.app.quit();\n    process.exit(0);\n}\ntry {\n    require(\"./ecpa-bridge/main.cjs\");\n} catch (error) {\n    console.error('[ecpa-antigravity] startup failed:', error);\n    electron_1.app.once('ready', () => {\n        try {\n            electron_1.dialog.showErrorBox('Antigravity CPA 无法启动', error.message);\n        } finally {\n            electron_1.app.exit(1);\n        }\n    });\n    return;\n}";

const TRAY_VARIANTS: &[(&str, &str)] = &[
    (
        "        });\n        // The app menu bar isn't reachable on Windows (hidden title bar), so",
        "        });\n        if (process.platform === \"win32\") require('./ecpa-bridge/main.cjs').addTrayMenu(tray_1.insertTrayMenuItem);\n        // The app menu bar isn't reachable on Windows (hidden title bar), so",
    ),
    (
        "                });\n                // The app menu bar isn't reachable on Windows (hidden title bar), so",
        "                });\n                if (process.platform === \"win32\") require('./ecpa-bridge/main.cjs').addTrayMenu(tray_1.insertTrayMenuItem);\n                // The app menu bar isn't reachable on Windows (hidden title bar), so",
    ),
];

const LS_STARTUP_VARIANTS: &[(&str, &str)] = &[
    (
        "    const loginShellEnv = await shellEnvReads.take();",
        "    const loginShellEnv = await shellEnvReads.take();\n    const bridgeCloudEndpoint = await require('./ecpa-bridge/cloud-proxy.cjs').cloudEndpoint(lsDefaults_1.LS_CLOUD_CODE_ENDPOINT);",
    ),
    (
        "            : Promise.resolve(''),\n    ]);",
        "            : Promise.resolve(''),\n    ]);\n    const bridgeCloudEndpoint = await require('./ecpa-bridge/cloud-proxy.cjs').cloudEndpoint(lsDefaults_1.LS_CLOUD_CODE_ENDPOINT);",
    ),
];

const PATCH_TABLES: &[(&str, &[(&str, &str, &str)])] = &[
    ("dist/main.js", &[
        ("\"use strict\";\n", MAIN_BOOTSTRAP, "main strict directive"),
        (MAIN_LOCK_GUARD, MAIN_LOCK_INIT, "bridge initialization after single-instance lock"),
        ("        await (0, ideInstall_1.maybeShowIdeInstallWizard)(storageManager);", "        // The independent copy has no IDE data migration.", "IDE migration wizard"),
        ("const PROTOCOL = (0, signInReturn_1.protocolSchemeFor)(electron_1.app.getName());", "const PROTOCOL = 'ecpa-agy';", "protocol selection"),
    ]),
    ("dist/paths.js", &[
        (
            "function getAppDataDirName() {\n    if (!electron_1.app.isPackaged) {\n        return 'antigravity-dev';\n    }\n    return electron_1.app.getName().toLowerCase().replace(/\\s+/g, '');\n}",
            "function getAppDataDirName() {\n    return 'ecpa-antigravity';\n}",
            "application data directory",
        ),
        ("return path_1.default.join(os_1.default.homedir(), '.gemini', getAppDataDirName());", "return path_1.default.join(electron_1.app.getPath('userData'), 'gemini', getAppDataDirName());", "application data path"),
        ("return path_1.default.join(os_1.default.homedir(), '.gemini', 'config', 'config.json');", "return path_1.default.join(electron_1.app.getPath('userData'), 'gemini', 'config', 'config.json');", "settings path"),
    ]),
    ("dist/languageServer.js", &[
        (
            "            '--enable_sidecars',",
            "            '--gemini_dir',\n            require(\"path\").join(require(\"electron\").app.getPath(\"userData\"), \"gemini\"),\n            '--config_dir',\n            'config',\n            '--enable_sidecars',",
            "language-server argument list",
        ),
        (
            "            '--enable_sidecars',\n        ];",
            "            '--enable_sidecars',\n        ];\n        const bridgeCloudFlag = args.indexOf('--cloud_code_endpoint');\n        if (bridgeCloudFlag < 0) throw new Error('Language server arguments have no Cloud Code endpoint');\n        args[bridgeCloudFlag + 1] = bridgeCloudEndpoint;",
            "language-server cloud endpoint",
        ),
        (
            "        const env = { ...process.env, ...loginShellEnv };",
            "        const env = { ...process.env, ...loginShellEnv };\n        env['ANTIGRAVITY_AUTH_SUCCESS_APP'] = 'antigravity-cli';",
            "language-server environment",
        ),
        (
            "        const isSelfRestart = code === LS_RESTART_EXIT_CODE && !signal;",
            "        const isSelfRestart = (code === LS_RESTART_EXIT_CODE && !signal) || await require('./ecpa-bridge/ls-restart.cjs').beforeRestart();",
            "language-server restart request",
        ),
    ]),
];

const UPDATER_GUARDS: &[(&str, &str)] = &[
    ("function initAutoUpdater(isHeadless, settingsService) {", "return;"),
    ("function checkForUpdates(isManual = false) {", "return;"),
    ("async function quitAndInstall(isSilent = false) {", "return;"),
    ("function applyHostUpdate() {", "return false;"),
    ("function headlessQuitAndInstall(downloadedFilePath) {", "return;"),
];

const OPTIONAL_UPDATER_GUARDS: &[(&str, &str)] = &[
    ("function getHostUpdateStatus() {", "return null;"),
];

fn replace_once(text: &str, expected: &str, replacement: &str, desc: &str) -> Result<String, String> {
    let count = text.matches(expected).count();
    if count != 1 {
        return Err(format!("Unsupported runtime: expected 1 {desc}, found {count}"));
    }
    Ok(text.replacen(expected, replacement, 1))
}

fn replace_variant(text: &str, variants: &[(&str, &str)], desc: &str) -> Result<String, String> {
    let mut matched: Option<(&str, &str)> = None;
    for &(expected, replacement) in variants {
        let count = text.matches(expected).count();
        if count == 0 {
            continue;
        }
        if count > 1 || matched.is_some() {
            return Err(format!("Unsupported runtime: expected 1 {desc}, found multiple matches"));
        }
        matched = Some((expected, replacement));
    }
    let (expected, replacement) =
        matched.ok_or_else(|| format!("Unsupported runtime: expected 1 {desc}, found 0"))?;
    Ok(text.replacen(expected, replacement, 1))
}

fn update_file(path: &Path, transform: impl FnOnce(String) -> Result<String, String>) -> Result<(), String> {
    let original = fs::read_to_string(path).path_ctx("read", path)?;
    fs::write(path, transform(original.replace("\r\n", "\n"))?).path_ctx("write", path)
}

/// Installs the embedded bridge runtime into `app_root/dist/ecpa-bridge` and patches JS + `package.json`.
pub(crate) fn install_bridge_runtime(
    app_root: &Path,
    bridge_config_path: &Path,
    diagnostics_dir: &Path,
    profile_dir: &Path,
) -> Result<(), String> {
    let runtime_dir = app_root.join("dist/ecpa-bridge");
    fs::create_dir_all(&runtime_dir).ctx("Failed to create dist/ecpa-bridge directory")?;
    for &(name, contents) in BRIDGE_RUNTIME_FILES {
        fs::write(runtime_dir.join(name), contents).ctx(&format!("Failed to write bridge runtime file '{name}'"))?;
    }
    let target = json!({
        "bridgeConfigPath": bridge_config_path.to_string_lossy(),
        "diagnosticsDir": diagnostics_dir.to_string_lossy(),
        "profileDir": profile_dir.to_string_lossy(),
    });
    fs::write(
        runtime_dir.join("bridge-target.json"),
        serde_json::to_string_pretty(&target).ctx("Failed to serialize bridge-target.json")?,
    )
    .ctx("Failed to write bridge-target.json")?;

    for &(rel, replacements) in PATCH_TABLES {
        update_file(&app_root.join(rel), |mut src| {
            for &(expected, replacement, desc) in replacements {
                src = replace_once(&src, expected, replacement, desc)?;
            }
            if rel == "dist/main.js" {
                src = replace_variant(&src, TRAY_VARIANTS, "Windows tray insertion point")?;
            } else if rel == "dist/languageServer.js" {
                src = replace_variant(&src, LS_STARTUP_VARIANTS, "language-server startup")?;
            }
            Ok(src)
        })?;
    }
    update_file(&app_root.join("dist/menu.js"), |source| {
        let (start, end) = ("    // Add \"Check for Updates\" to the application menu on macOS.\n", "    // Adds Docs to the Help menu.\n");
        if source.matches(start).count() != 1 || source.matches(end).count() != 1 {
            return Err("Unsupported runtime: updater menu is unrecognized".to_string());
        }
        let (before, rem) = source.split_once(start).unwrap();
        let combined = format!("{before}{end}{}", rem.split_once(end).unwrap().1);
        let marker = "    electron_1.Menu.setApplicationMenu(menu);";
        if combined.matches(marker).count() != 2 {
            return Err("Unsupported runtime: expected 2 application menu hooks".to_string());
        }
        Ok(combined.replace(marker, &format!("    require('./ecpa-bridge/main.cjs').addModelMenu(menu);\n{marker}")))
    })?;
    update_file(&app_root.join("dist/updater.js"), |mut src| {
        for &(sig, guard) in UPDATER_GUARDS {
            let rep = format!("{sig}\n    {guard} // This independent copy is managed by EasyCLIProxyAPI.");
            src = replace_once(&src, sig, &rep, &format!("updater {sig}"))?;
        }
        for &(sig, guard) in OPTIONAL_UPDATER_GUARDS {
            if src.contains(sig) {
                let rep = format!("{sig}\n    {guard} // This independent copy is managed by EasyCLIProxyAPI.");
                src = replace_once(&src, sig, &rep, &format!("optional updater {sig}"))?;
            }
        }
        Ok(src)
    })?;

    let pkg_path = app_root.join("package.json");
    let mut pkg: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&pkg_path).ctx("Failed to read package.json")?)
            .ctx("Failed to parse package.json")?;
    if let Some(obj) = pkg.as_object_mut() {
        obj.insert("productName".into(), json!("Antigravity CPA"));
    }
    let out = format!("{}\n", serde_json::to_string_pretty(&pkg).ctx("Failed to serialize package.json")?);
    fs::write(&pkg_path, out).ctx("Failed to write package.json")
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
        assert!(app_root.join("dist/ecpa-bridge/history-projects.cjs").is_file());
        assert!(app_root.join("dist/ecpa-bridge/mcp-sync.cjs").is_file());
        assert!(app_root.join("dist/ecpa-bridge/orchestrator-roles.cjs").is_file());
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
        assert!(ls_js.contains("env['ANTIGRAVITY_AUTH_SUCCESS_APP'] = 'antigravity-cli';"));

        let updater_js = fs::read_to_string(app_root.join("dist/updater.js")).unwrap();
        assert!(updater_js.contains("return false; // This independent copy is managed by EasyCLIProxyAPI."));

        let pkg: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(app_root.join("package.json")).unwrap()).unwrap();
        assert_eq!(pkg["productName"], "Antigravity CPA");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn js_patcher_supports_2_38_and_2_39_anchor_variants() {
        let root = ecpa_core::unique_test_temp_path("cpa-agy-js-patch-239");
        let app_root = root.join("app");
        write_synthetic_app_tree(&app_root, "2.39.0");
        let dist = app_root.join("dist");
        fs::write(
            dist.join("main.js"),
            "\"use strict\";\nconst PROTOCOL = (0, signInReturn_1.protocolSchemeFor)(electron_1.app.getName());\nif (!gotTheLock) {\n    electron_1.app.quit();\n    process.exit(0);\n}\nasync function init() {\n        await (0, ideInstall_1.maybeShowIdeInstallWizard)(storageManager);\n                });\n                // The app menu bar isn't reachable on Windows (hidden title bar), so\n}\n",
        )
        .unwrap();
        fs::write(
            dist.join("languageServer.js"),
            "async function start() {\n    const [loginShellEnv] = await Promise.all([\n        shellEnvReads.take(),\n        cond\n            ? readOther()\n            : Promise.resolve(''),\n    ]);\n    const args = [\n            '--cloud_code_endpoint', lsDefaults_1.LS_CLOUD_CODE_ENDPOINT,\n            '--enable_sidecars',\n        ];\n        const env = { ...process.env, ...loginShellEnv };\n        const isSelfRestart = code === LS_RESTART_EXIT_CODE && !signal;\n}\n",
        )
        .unwrap();
        fs::write(
            dist.join("updater.js"),
            "function initAutoUpdater(isHeadless, settingsService) {\n}\nfunction checkForUpdates(isManual = false) {\n}\nasync function quitAndInstall(isSilent = false) {\n}\nfunction applyHostUpdate() {\n    return true;\n}\nfunction headlessQuitAndInstall(downloadedFilePath) {\n}\nfunction getHostUpdateStatus() {\n    return { state: 'available' };\n}\n",
        )
        .unwrap();

        install_bridge_runtime(&app_root, &root.join("cfg.json"), &root.join("diag"), &root.join("profile")).unwrap();

        let main_js = fs::read_to_string(dist.join("main.js")).unwrap();
        assert!(main_js.contains("                if (process.platform === \"win32\") require('./ecpa-bridge/main.cjs').addTrayMenu"));
        let ls_js = fs::read_to_string(dist.join("languageServer.js")).unwrap();
        assert!(ls_js.contains("const bridgeCloudEndpoint = await require('./ecpa-bridge/cloud-proxy.cjs')"));
        let updater_js = fs::read_to_string(dist.join("updater.js")).unwrap();
        assert!(updater_js.contains("function getHostUpdateStatus() {\n    return null;"));

        let _ = fs::remove_dir_all(&root);
    }
}
