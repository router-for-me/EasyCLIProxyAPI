use super::*;

// Status detection must never execute an editor binary or shell wrapper.
fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn strip_bin_dir(parent: &Path) -> Option<&Path> {
    if parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("bin")) {
        parent.parent()
    } else {
        Some(parent)
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn resolve_snap_vscode_installation_in_root(executable: &Path, snap_root: &Path) -> Option<(PathBuf, PathBuf, Value)> {
    let name = executable.file_name()?.to_str()?;
    let snap = if name.eq_ignore_ascii_case("code") {
        "code"
    } else if name.eq_ignore_ascii_case("code-insiders") {
        "code-insiders"
    } else {
        return None;
    };
    let bin_dir = executable.parent()?;
    if bin_dir.file_name().and_then(|v| v.to_str()) != Some("bin") || bin_dir.parent() != Some(snap_root) {
        return None;
    }
    let root = snap_root.join(snap).join("current/usr/share").join(snap);
    installation_at(&root, root.join("resources/app"))
}

fn installation(executable: &Path) -> Option<(PathBuf, PathBuf, Value)> {
    #[cfg(target_os = "linux")]
    if let Some(found) = resolve_snap_vscode_installation_in_root(executable, Path::new("/snap")) {
        return Some(found);
    }
    let executable = fs::canonicalize(executable).ok()?;
    for contents in executable.ancestors().skip(1).take(5) {
        if contents.file_name().and_then(|n| n.to_str()) == Some("Contents") {
            let bundle = contents.parent()?;
            if bundle.extension().and_then(|n| n.to_str()) == Some("app") {
                return installation_at(bundle, contents.join("Resources/app"));
            }
        }
    }
    let root = strip_bin_dir(executable.parent()?)?;
    let insiders = executable.file_name()?.to_string_lossy().to_ascii_lowercase().contains("insiders");
    let cli = root.join("bin").join(if insiders { "code-insiders.cmd" } else { "code.cmd" });
    let script = fs::read_to_string(cli).ok().unwrap_or_default();
    static WINDOWS_COMMIT_CLI_RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)%~dp0\.\.\\([0-9a-f]{10,40})\\resources\\app\\out\\cli\.js"#).expect("valid vscode commit regex")
    });
    let app = match WINDOWS_COMMIT_CLI_RE.captures(&script) {
        Some(c) => root.join(&c[1]).join("resources/app"),
        None => root.join("resources/app"),
    };
    if let Some(found) = installation_at(root, app) { return Some(found); }
    #[cfg(target_os = "linux")]
    for target in resolve_linux_wrapper_targets(&executable) {
        if let Some(target_root) = target.parent().and_then(|p| strip_bin_dir(p).or(Some(p))) {
            if let Some(found) = installation_at(target_root, target_root.join("resources/app")) {
                return Some(found);
            }
        }
    }
    None
}

fn installation_at(root: &Path, app: PathBuf) -> Option<(PathBuf, PathBuf, Value)> {
    let product = read_json(&app.join("product.json"))?;
    matches!(product.get("applicationName").and_then(Value::as_str), Some("code" | "code-insiders"))
        .then(|| (root.to_path_buf(), app, product))
}

#[cfg(test)]
pub(crate) fn read_vscode_version(executable: &Path, _home: &Path) -> Option<String> {
    vscode_version_from_app(&installation(executable)?.1)
}

fn vscode_version_from_app(app: &Path) -> Option<String> {
    copilot_version_number(read_json(&app.join("package.json"))?.get("version")?.as_str()?)
}

pub(crate) fn read_vscode_and_copilot_versions(executable: &Path, home: &Path) -> (Option<String>, Option<String>) {
    let Some((root, app, product)) = installation(executable) else { return (None, None); };
    (vscode_version_from_app(&app), copilot_version_from_installation(&root, &app, &product, home))
}

fn chat_version(package: &Path) -> Option<String> {
    let v = read_json(package)?;
    if !v.get("publisher")?.as_str()?.eq_ignore_ascii_case("github") || v.get("name")?.as_str()? != "copilot-chat" {
        return None;
    }
    copilot_version_number(v.get("version")?.as_str()?)
}

fn external_version(directory: &Path) -> Option<String> {
    read_json(&directory.join("extensions.json"))?.as_array()?.iter().find_map(|entry| {
        if !entry.pointer("/identifier/id")?.as_str()?.eq_ignore_ascii_case("github.copilot-chat") {
            return None;
        }
        let rel = Path::new(entry.get("relativeLocation")?.as_str()?);
        let mut comps = rel.components();
        if !matches!(comps.next(), Some(std::path::Component::Normal(_))) || comps.next().is_some() {
            return None;
        }
        let version = chat_version(&directory.join(rel).join("package.json"))?;
        (entry.get("version")?.as_str()? == version).then_some(version)
    })
}

#[cfg(test)]
pub(crate) fn read_vscode_copilot_version(executable: &Path, home: &Path) -> Option<String> {
    let (root, app, product) = installation(executable)?;
    copilot_version_from_installation(&root, &app, &product, home)
}

fn copilot_version_from_installation(root: &Path, app: &Path, product: &Value, home: &Path) -> Option<String> {
    let insiders = product["applicationName"] == "code-insiders";
    let default_portable = if root.extension().and_then(|n| n.to_str()) == Some("app") {
        root.parent()?.join(if insiders { "code-insiders-portable-data" } else { "code-portable-data" })
    } else {
        root.join("data")
    };
    let portable = agent_configuration_environment("VSCODE_PORTABLE").filter(|p| p.is_absolute()).unwrap_or(default_portable);
    let extensions = if portable.is_dir() {
        portable.join("extensions")
    } else if let Some(dir) = agent_configuration_environment("VSCODE_EXTENSIONS").filter(|p| p.is_absolute()) {
        dir
    } else {
        home.join(if insiders { ".vscode-insiders" } else { ".vscode" }).join("extensions")
    };
    external_version(&extensions).or_else(|| {
        ["copilot", "github.copilot-chat"].into_iter().find_map(|n| chat_version(&app.join("extensions").join(n).join("package.json")))
    })
}
