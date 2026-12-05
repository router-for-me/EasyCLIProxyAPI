use super::*;
#[cfg(any(target_os = "linux", test))]
use std::ffi::{OsStr, OsString};

#[cfg(any(target_os = "linux", test))]
const APPIMAGE_PATH_LIST_VARS: &[&str] = &[
    "LD_LIBRARY_PATH",
    "PATH",
    "PYTHONPATH",
    "PERLLIB",
    "XDG_DATA_DIRS",
    "GI_TYPELIB_PATH",
    "GIO_EXTRA_MODULES",
    "QT_PLUGIN_PATH",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
];

#[cfg(any(target_os = "linux", test))]
const APPIMAGE_SINGLE_PATH_VARS: &[&str] = &[
    "PYTHONHOME",
    "GTK_DATA_PREFIX",
    "GTK_EXE_PREFIX",
    "GTK_PATH",
    "GTK_IM_MODULE_FILE",
    "GSETTINGS_SCHEMA_DIR",
    "GDK_PIXBUF_MODULE_FILE",
];

#[cfg(any(target_os = "linux", test))]
const APPIMAGE_FORCED_VARS: &[&str] = &["GDK_BACKEND", "GTK_THEME"];

#[cfg(any(target_os = "linux", test))]
pub(crate) fn appimage_mount_root_from(
    appimage: Option<OsString>,
    appdir: Option<OsString>,
) -> Option<PathBuf> {
    let (appimage, appdir) = (appimage?, appdir?);
    if appimage.is_empty() || appdir.is_empty() {
        return None;
    }
    let root = PathBuf::from(appdir);
    root.is_absolute().then_some(root)
}

#[cfg(target_os = "linux")]
pub(crate) fn appimage_mount_root() -> Option<PathBuf> {
    appimage_mount_root_from(env::var_os("APPIMAGE"), env::var_os("APPDIR"))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn path_within_root(path: &Path, root: &Path) -> bool {
    path == root || path.starts_with(root)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn strip_root_from_path_list(value: &OsStr, root: &Path) -> Option<OsString> {
    let kept = env::split_paths(value)
        .filter(|segment| !segment.as_os_str().is_empty() && !path_within_root(segment, root))
        .collect::<Vec<_>>();
    if kept.is_empty() {
        None
    } else {
        env::join_paths(kept).ok()
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn sanitize_appimage_environment_on_command(
    command: &mut Command,
    root: &Path,
    env_lookup: &impl Fn(&str) -> Option<OsString>,
) {
    for var in APPIMAGE_PATH_LIST_VARS {
        let Some(value) = env_lookup(var) else {
            continue;
        };
        match strip_root_from_path_list(&value, root) {
            Some(cleaned) => {
                command.env(var, cleaned);
            }
            None => {
                command.env_remove(var);
            }
        }
    }
    for var in APPIMAGE_SINGLE_PATH_VARS {
        if let Some(value) = env_lookup(var) {
            if path_within_root(Path::new(&value), root) {
                command.env_remove(var);
            }
        }
    }
    for var in APPIMAGE_FORCED_VARS {
        if env_lookup(var).is_some() {
            command.env_remove(var);
        }
    }
}

/// Removes Linux AppImage mount-root pollution (`LD_LIBRARY_PATH`, `PYTHONHOME`,
/// `PATH`, `XDG_DATA_DIRS`, etc.) from external host child processes so bundled
/// libraries never break host shells, CLI tools, or desktop apps.
pub fn sanitize_host_command_environment(command: &mut Command) {
    #[cfg(target_os = "linux")]
    if let Some(root) = appimage_mount_root() {
        sanitize_appimage_environment_on_command(command, &root, &|name| env::var_os(name));
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_desktop_data_directories_from_environment(
    home: &Path,
    xdg_data_home: Option<&Path>,
    xdg_data_dirs: Option<&OsStr>,
    appimage_root: Option<&Path>,
) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    let mut push = |path: PathBuf| {
        if path.is_absolute()
            && appimage_root.is_none_or(|root| !path_within_root(&path, root))
            && !directories.contains(&path)
        {
            directories.push(path);
        }
    };

    let data_home = xdg_data_home
        .filter(|path| path.is_absolute())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".local/share"));
    push(data_home);

    if let Some(raw) = xdg_data_dirs {
        for directory in env::split_paths(raw) {
            push(directory);
        }
    }
    for fallback in [
        PathBuf::from("/usr/local/share"),
        PathBuf::from("/usr/share"),
        home.join(".local/share/flatpak/exports/share"),
        PathBuf::from("/var/lib/flatpak/exports/share"),
        PathBuf::from("/var/lib/snapd/desktop"),
    ] {
        push(fallback);
    }
    directories
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_desktop_data_directories(home: &Path) -> Vec<PathBuf> {
    let xdg_data_home = agent_lookup_environment_path("XDG_DATA_HOME");
    let xdg_data_dirs = agent_lookup_environment_os("XDG_DATA_DIRS");
    let appimage_root = appimage_mount_root();
    linux_desktop_data_directories_from_environment(
        home,
        xdg_data_home.as_deref(),
        xdg_data_dirs.as_deref(),
        appimage_root.as_deref(),
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_desktop_appimage_directories(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join("Applications"),
        home.join(".local/Applications"),
        home.join("AppImages"),
        home.join("Downloads"),
        home.join("Desktop"),
    ]
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_safe_linux_package_id(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.contains(['/', '\\', '\0'])
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) enum LinuxDesktopExecTarget {
    Command(String),
    FlatpakApp(String),
    SnapApp(String),
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_linux_desktop_exec(content: &str) -> Option<LinuxDesktopExecTarget> {
    let mut in_desktop_entry = false;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line.eq_ignore_ascii_case("[Desktop Entry]");
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("Exec") {
            continue;
        }
        let tokens = tokenize_linux_desktop_exec(value.trim());
        let mut index = 0;
        if tokens.first().is_some_and(|token| {
            Path::new(token)
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name == "env")
        }) {
            index += 1;
            while tokens.get(index).is_some_and(|token| {
                token.contains('=') || token == "-u" || token.starts_with("--unset=")
            }) {
                if tokens[index] == "-u" {
                    index += 2;
                } else {
                    index += 1;
                }
            }
        }
        let command = tokens.get(index)?.trim();
        if command.is_empty() || command.starts_with('%') {
            return None;
        }
        let basename = Path::new(command)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(command);
        match basename {
            "flatpak" => {
                let run_index = tokens[index + 1..]
                    .iter()
                    .position(|token| token == "run")
                    .map(|offset| index + 1 + offset)?;
                let app_id = tokens[run_index + 1..]
                    .iter()
                    .find(|token| !token.starts_with('-') && !token.starts_with('%'))?;
                return is_safe_linux_package_id(app_id)
                    .then(|| LinuxDesktopExecTarget::FlatpakApp(app_id.clone()));
            }
            "snap" => {
                let run_index = tokens[index + 1..]
                    .iter()
                    .position(|token| token == "run")
                    .map(|offset| index + 1 + offset)?;
                let snap_name = tokens[run_index + 1..]
                    .iter()
                    .find(|token| !token.starts_with('-') && !token.starts_with('%'))?;
                return is_safe_linux_package_id(snap_name)
                    .then(|| LinuxDesktopExecTarget::SnapApp(snap_name.clone()));
            }
            "gtk-launch" | "sh" | "bash" => return None,
            _ => return Some(LinuxDesktopExecTarget::Command(command.to_string())),
        }
    }
    None
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn resolve_linux_desktop_exec_target(
    home: &Path,
    executable_directories: &[PathBuf],
    target: LinuxDesktopExecTarget,
) -> Option<PathBuf> {
    match target {
        LinuxDesktopExecTarget::Command(command) => {
            resolve_linux_desktop_command(home, executable_directories, &command)
        }
        LinuxDesktopExecTarget::FlatpakApp(app_id) => {
            let candidates = [
                home.join(".local/share/flatpak/exports/bin").join(&app_id),
                PathBuf::from("/var/lib/flatpak/exports/bin").join(&app_id),
            ];
            candidates
                .into_iter()
                .find(|path| path.is_file())
                .or_else(|| {
                    executable_directories
                        .iter()
                        .map(|directory| directory.join(&app_id))
                        .find(|path| path.is_file())
                })
        }
        LinuxDesktopExecTarget::SnapApp(snap_name) => {
            let snap_bin = PathBuf::from("/snap/bin").join(&snap_name);
            if snap_bin.is_file() {
                return Some(snap_bin);
            }
            executable_directories
                .iter()
                .map(|directory| directory.join(&snap_name))
                .find(|path| path.is_file())
        }
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn find_linux_desktop_application_in_roots(
    home: &Path,
    executable_directories: &[PathBuf],
    executable_names: &[&str],
    direct_candidates: &[PathBuf],
    data_directories: &[PathBuf],
    appimage_directories: &[PathBuf],
    matches_desktop_entry: impl Fn(&Path, &str) -> bool,
    matches_appimage: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    for directory in executable_directories {
        for name in executable_names {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Some(direct) = direct_candidates.iter().find(|path| path.is_file()) {
        return Some(direct.clone());
    }

    for data_directory in data_directories {
        let applications = data_directory.join("applications");
        let mut entries = fs::read_dir(applications)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("desktop"))
            })
            .collect::<Vec<_>>();
        entries.sort();

        for entry in entries {
            let Ok(content) = fs::read_to_string(&entry) else {
                continue;
            };
            if !matches_desktop_entry(&entry, &content) {
                continue;
            }
            let Some(target) = parse_linux_desktop_exec(&content) else {
                continue;
            };
            if let Some(application) =
                resolve_linux_desktop_exec_target(home, executable_directories, target)
            {
                return Some(application);
            }
        }
    }

    appimage_directories.iter().find_map(|directory| {
        let mut candidates = fs::read_dir(directory)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && matches_appimage(path))
            .collect::<Vec<_>>();
        candidates.sort();
        candidates.into_iter().next()
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn desktop_entry_fields(content: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut in_desktop_entry = false;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line.eq_ignore_ascii_case("[Desktop Entry]");
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            fields.push((key.trim().to_string(), value.trim().to_ascii_lowercase()));
        }
    }
    fields
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_claude_desktop_linux_entry(path: &Path, content: &str) -> bool {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if file_name.contains("claude-code") || file_name.contains("claude-cli") {
        return false;
    }
    if file_name == "claude.desktop"
        || file_name.contains("claude-desktop")
        || file_name.contains("anthropic.claude")
    {
        return true;
    }
    desktop_entry_fields(content)
        .into_iter()
        .any(|(key, value)| match key.as_str() {
            "Name" => {
                value == "claude"
                    || value == "claude desktop"
                    || value.starts_with("claude desktop ")
                    || value == "anthropic claude"
            }
            "Icon" | "StartupWMClass" => {
                value == "claude" || value == "claude-desktop" || value == "claude desktop"
            }
            _ => false,
        })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_claude_desktop_appimage(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".appimage")
        && !lower.contains("claude-code")
        && !lower.contains("claude-cli")
        && (lower.starts_with("claude-desktop")
            || lower.starts_with("claude_")
            || lower.starts_with("claude-"))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_deepseek_harness_desktop_entry(path: &Path, content: &str) -> bool {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if file_name.contains("deepseek-harness") || file_name.contains("deepseek_harness") {
        return true;
    }
    desktop_entry_fields(content)
        .into_iter()
        .any(|(key, value)| match key.as_str() {
            "Name" => value == "deepseek harness" || value.starts_with("deepseek harness "),
            "Icon" | "StartupWMClass" => {
                value.contains("deepseek-harness") || value == "deepseek harness"
            }
            _ => false,
        })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_deepseek_harness_appimage(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".appimage")
        && (lower.starts_with("deepseek-harness")
            || lower.starts_with("deepseek_harness")
            || lower.starts_with("deepseek harness")
            || lower.starts_with("dsh-desktop"))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_stepcode_desktop_entry(path: &Path, content: &str) -> bool {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if file_name.contains("stepcode") {
        return true;
    }
    desktop_entry_fields(content)
        .into_iter()
        .any(|(key, value)| match key.as_str() {
            "Name" => value == "stepcode" || value.starts_with("stepcode "),
            "Icon" | "StartupWMClass" => value == "stepcode" || value.contains("stepcode"),
            _ => false,
        })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_stepcode_appimage(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".appimage")
        && (lower.starts_with("stepcode-")
            || lower.starts_with("stepcode_")
            || lower == "stepcode.appimage")
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_workbuddy_desktop_entry(path: &Path, content: &str) -> bool {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if file_name.contains("workbuddy") {
        return true;
    }
    desktop_entry_fields(content)
        .into_iter()
        .any(|(key, value)| match key.as_str() {
            "Name" => {
                value == "workbuddy"
                    || value == "workbuddy ai"
                    || value.starts_with("workbuddy ")
            }
            "Icon" | "StartupWMClass" => value.contains("workbuddy"),
            _ => false,
        })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_workbuddy_appimage(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".appimage") && lower.starts_with("workbuddy")
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_zcode_desktop_entry(path: &Path, content: &str) -> bool {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if file_name.contains("zcode") {
        return true;
    }
    desktop_entry_fields(content)
        .into_iter()
        .any(|(key, value)| match key.as_str() {
            "Name" => value == "zcode" || value.starts_with("zcode "),
            "Icon" | "StartupWMClass" => value == "zcode" || value.contains("zcode"),
            _ => false,
        })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_zcode_appimage(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".appimage")
        && (lower.starts_with("zcode-")
            || lower.starts_with("zcode_")
            || lower == "zcode.appimage")
}

/// On Linux, avoid selecting an Electron OpenCode Desktop binary as the CLI
/// executable. Prefer a bundled `opencode-cli` sidecar when present; otherwise
/// skip the GUI binary if `resources/app.asar` marks a desktop bundle.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn resolve_linux_opencode_executable(path: &Path) -> Option<PathBuf> {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if resolved
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("opencode"))
    {
        if let Some(parent) = resolved.parent() {
            let sidecar = parent.join("opencode-cli");
            if agent_cli_executable(&sidecar) {
                return Some(sidecar);
            }
            let resources = parent.join("resources");
            let bundled_sidecar = resources.join("opencode-cli");
            if agent_cli_executable(&bundled_sidecar) {
                return Some(bundled_sidecar);
            }
            if resources.join("app.asar").is_file() {
                return None;
            }
        }
    }
    Some(path.to_path_buf())
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_linux_electron_gui_binary(executable: &Path) -> bool {
    if executable
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("appimage"))
    {
        return true;
    }
    let resolved = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let Some(parent) = resolved.parent() else {
        return false;
    };
    let mut roots = vec![parent.to_path_buf()];
    if parent
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
    {
        if let Some(grandparent) = parent.parent() {
            roots.push(grandparent.to_path_buf());
        }
    }
    roots.into_iter().any(|root| {
        let resources = root.join("resources");
        resources.join("app.asar").is_file()
            || resources.join("app/package.json").is_file()
            || root.join("chrome-sandbox").is_file()
            || root.join("icudtl.dat").is_file()
            || root.join("resources.pak").is_file()
            || root.join("libffmpeg.so").is_file()
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_desktop_version_from_path(
    application: &Path,
    keywords: &[&str],
) -> Option<String> {
    let mut components = Vec::new();
    if let Some(name) = application.file_name().and_then(|value| value.to_str()) {
        components.push(name);
    }
    if let Some(parent) = application.parent() {
        if let Some(parent_name) = parent.file_name().and_then(|value| value.to_str()) {
            components.push(parent_name);
            if parent_name.eq_ignore_ascii_case("bin") {
                if let Some(grandparent_name) = parent
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|value| value.to_str())
                {
                    components.push(grandparent_name);
                }
            }
        }
    }
    components.into_iter().find_map(|component| {
        let lower = component.to_ascii_lowercase();
        if !keywords.is_empty() && !keywords.iter().any(|keyword| lower.contains(keyword)) {
            return None;
        }
        let component = lower
            .strip_suffix(".appimage")
            .map(|_| &component[..component.len() - ".appimage".len()])
            .unwrap_or(component);
        component.split(['-', '_', ' ']).find_map(|token| {
            let version = token.strip_prefix('v').unwrap_or(token);
            (version.starts_with(|character: char| character.is_ascii_digit())
                && version.contains('.')
                && version.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '.' | '+' | '~')
                }))
            .then(|| version.to_string())
        })
    })
}

/// Safely extracts a Linux desktop application version from installation
/// metadata (Electron `resources/app/package.json`, `resources/app.asar`,
/// unpacked product metadata, path/AppImage version, or optional distro package
/// manager query) without ever executing the GUI binary.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_linux_desktop_metadata_version(
    executable: &Path,
    path_keywords: &[&str],
    package_names: &[&str],
) -> Option<String> {
    let resolved = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let mut roots = Vec::new();
    if let Some(parent) = resolved.parent() {
        roots.push(parent.to_path_buf());
        if parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
        {
            if let Some(grandparent) = parent.parent() {
                roots.push(grandparent.to_path_buf());
            }
        }
    }

    for root in roots {
        let resources = root.join("resources");
        if let Some(version) = read_package_json_version(&resources.join("app/package.json"))
            .and_then(|value| normalize_detected_agent_version(&value))
        {
            return Some(version);
        }
        if let Some(version) = read_electron_asar_version(&resources.join("app.asar")) {
            return Some(version);
        }
        if let Some(version) =
            read_package_json_version(&resources.join("app.asar.unpacked/package.json"))
                .and_then(|value| normalize_detected_agent_version(&value))
        {
            return Some(version);
        }
        if let Some(version) =
            read_package_json_version(&resources.join("app.asar.unpacked/cli/product.json"))
                .and_then(|value| normalize_detected_agent_version(&value))
        {
            return Some(version);
        }
    }

    if let Some(version) = linux_desktop_version_from_path(executable, path_keywords) {
        return Some(version);
    }

    #[cfg(all(target_os = "linux", not(test)))]
    if !package_names.is_empty()
        && is_linux_system_package_path(&resolved)
        && !executable
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("appimage"))
    {
        return read_linux_package_version(package_names);
    }
    #[cfg(not(all(target_os = "linux", not(test))))]
    let _ = package_names;

    None
}

#[cfg(all(target_os = "linux", not(test)))]
fn is_linux_system_package_path(path: &Path) -> bool {
    ["/usr", "/opt", "/bin", "/lib"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

#[cfg(all(target_os = "linux", not(test)))]
pub(crate) fn read_linux_package_version(package_names: &[&str]) -> Option<String> {
    if package_names.is_empty() {
        return None;
    }

    let mut dpkg = Command::new("dpkg-query");
    dpkg.args(["--show", "--showformat=${Package}\\t${db:Status-Status}\\t${Version}\\n"])
        .args(package_names);
    if let Some(version) = linux_dpkg_version_from_command(&mut dpkg, package_names) {
        return Some(version);
    }

    let mut rpm = Command::new("rpm");
    rpm.args(["--query", "--queryformat", "%{NAME}\\t%{VERSION}\\n"])
        .args(package_names);
    if let Some(version) = linux_package_version_from_command(&mut rpm, '\t', package_names) {
        return Some(version);
    }

    let mut pacman = Command::new("pacman");
    pacman.arg("--query").args(package_names);
    linux_package_version_from_command(&mut pacman, ' ', package_names)
}

#[cfg(all(target_os = "linux", not(test)))]
fn linux_dpkg_version_from_command(
    command: &mut Command,
    package_names: &[&str],
) -> Option<String> {
    configure_background_command(command);
    sanitize_host_command_environment(command);
    let output = command_output_with_timeout_and_process_group(
        command,
        AGENT_VERSION_PROBE_TIMEOUT,
        true,
    )
    .ok()??;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| {
            let mut parts = line.trim().split('\t');
            let package = parts.next()?.trim();
            let status = parts.next()?.trim();
            let version = parts.next()?.trim();
            (status == "installed" && package_names.contains(&package))
                .then(|| normalize_detected_agent_version(version))
                .flatten()
        })
}

#[cfg(all(target_os = "linux", not(test)))]
fn linux_package_version_from_command(
    command: &mut Command,
    separator: char,
    package_names: &[&str],
) -> Option<String> {
    configure_background_command(command);
    sanitize_host_command_environment(command);
    let output = command_output_with_timeout_and_process_group(
        command,
        AGENT_VERSION_PROBE_TIMEOUT,
        true,
    )
    .ok()??;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| {
            let (package, version) = line.trim().split_once(separator)?;
            let package = package.trim();
            let version = version.trim();
            package_names
                .contains(&package)
                .then(|| normalize_detected_agent_version(version))
                .flatten()
        })
}
