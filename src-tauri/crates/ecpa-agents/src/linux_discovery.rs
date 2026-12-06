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
pub fn is_safe_linux_package_id(value: &str) -> bool {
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

#[cfg(any(target_os = "linux", test))]
fn is_linux_browser_or_webapp_launcher(command: &str) -> bool {
    let basename = Path::new(command)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(command)
        .to_ascii_lowercase();
    matches!(
        basename.as_str(),
        "chromium"
            | "chromium-browser"
            | "google-chrome"
            | "google-chrome-stable"
            | "google-chrome-beta"
            | "google-chrome-unstable"
            | "brave"
            | "brave-browser"
            | "firefox"
            | "firefox-esr"
            | "microsoft-edge"
            | "microsoft-edge-stable"
            | "vivaldi"
            | "vivaldi-stable"
            | "opera"
            | "zen"
            | "zen-browser"
            | "librewolf"
            | "floorp"
            | "epiphany"
            | "falkon"
            | "qutebrowser"
            | "xdg-open"
            | "omarchy-launch-webapp"
    ) || basename.ends_with("-webapp")
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_codex_desktop_linux_entry(path: &Path, content: &str) -> bool {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if file_name.contains("codex-cli") || file_name.contains("codex_cli") {
        return false;
    }
    if let Some(LinuxDesktopExecTarget::Command(command)) = parse_linux_desktop_exec(content) {
        if is_linux_browser_or_webapp_launcher(&command) {
            return false;
        }
    }
    if file_name == "chatgpt.desktop"
        || file_name == "com.openai.chatgpt.desktop"
        || file_name == "codex.desktop"
        || file_name.contains("codex-desktop")
        || file_name.contains("codex_desktop")
        || file_name.contains("openai-codex")
    {
        return true;
    }
    desktop_entry_fields(content)
        .into_iter()
        .any(|(key, value)| match key.as_str() {
            "Name" => {
                value == "chatgpt"
                    || value.starts_with("chatgpt ")
                    || value == "codex"
                    || value == "codex desktop"
                    || value.starts_with("codex desktop ")
                    || value == "openai codex"
            }
            "Icon" | "StartupWMClass" => {
                value == "chatgpt"
                    || value == "com.openai.chatgpt"
                    || value == "codex"
                    || value == "codex-desktop"
                    || value == "openai-codex-electron"
                    || value.contains("codex-desktop")
            }
            _ => false,
        })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_codex_desktop_appimage(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".appimage")
        && !lower.contains("codex-cli")
        && !lower.contains("codex_cli")
        && (lower == "chatgpt.appimage"
            || lower.starts_with("chatgpt-")
            || lower.starts_with("chatgpt_")
            || lower == "codex.appimage"
            || lower.starts_with("codex-desktop")
            || lower.starts_with("codex_desktop")
            || lower.starts_with("openai-codex")
            || lower.starts_with("codex-")
            || lower.starts_with("codex_"))
}

#[cfg(any(target_os = "linux", test))]
fn is_linux_system_helper_executable(path: &Path) -> bool {
    let path_str = path.to_string_lossy();
    if [
        "/dev/", "/proc/", "/sys/", "/etc/", "/run/",
    ]
    .iter()
    .any(|prefix| path_str.starts_with(prefix))
    {
        return true;
    }
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "conf"
                    | "cfg"
                    | "ini"
                    | "env"
                    | "log"
                    | "txt"
                    | "md"
                    | "lock"
                    | "pid"
                    | "sock"
                    | "png"
                    | "svg"
                    | "ico"
                    | "desktop"
                    | "wav"
                    | "xml"
            )
        })
    {
        return true;
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return true;
    };
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "sh"
            | "bash"
            | "dash"
            | "zsh"
            | "fish"
            | "env"
            | "dirname"
            | "basename"
            | "readlink"
            | "realpath"
            | "printf"
            | "echo"
            | "cat"
            | "grep"
            | "sed"
            | "awk"
            | "tr"
            | "cut"
            | "head"
            | "tail"
            | "sort"
            | "uniq"
            | "wc"
            | "test"
            | "true"
            | "false"
            | "id"
            | "uname"
            | "mkdir"
            | "rm"
            | "cp"
            | "mv"
            | "ln"
            | "chmod"
            | "chown"
            | "touch"
            | "sleep"
            | "kill"
            | "pgrep"
            | "pkill"
            | "which"
            | "command"
            | "nohup"
            | "setsid"
            | "dbus-run-session"
            | "xdg-open"
            | "notify-send"
            | "zenity"
            | "kdialog"
            | "node"
            | "nodejs"
            | "electron"
            | "flatpak"
            | "snap"
            | "bwrap"
    ) {
        return true;
    }
    lower
        .strip_prefix("electron")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit() || c == '.'))
        || lower
            .strip_prefix("python")
            .is_some_and(|suffix| suffix.is_empty() || suffix.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

#[cfg(any(target_os = "linux", test))]
fn is_safe_relative_wrapper_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && !suffix.contains(['$', '{', '}', '(', ')', '*', '?', ';', '|', '&', '<', '>', '`', '\0'])
        && Path::new(suffix)
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_shell_wrapper_targets(script_path: &Path) -> Vec<PathBuf> {
    let Ok(metadata) = fs::metadata(script_path) else {
        return Vec::new();
    };
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > 32 * 1024 {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(script_path) else {
        return Vec::new();
    };
    if !bytes.starts_with(b"#!") || bytes.contains(&0) {
        return Vec::new();
    }
    let Ok(content) = std::str::from_utf8(&bytes) else {
        return Vec::new();
    };
    let script_parent = script_path.parent();
    let mut dir_vars: Vec<(String, PathBuf)> = Vec::new();
    let mut targets = Vec::new();
    let mut push_target = |candidate: PathBuf| {
        if !candidate.is_file() {
            return;
        }
        let resolved = fs::canonicalize(&candidate).unwrap_or(candidate);
        if resolved != script_path
            && !is_linux_system_helper_executable(&resolved)
            && !targets.contains(&resolved)
        {
            targets.push(resolved);
        }
    };

    for line in content.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let tokens = tokenize_linux_desktop_exec(trimmed);
        if let Some(first) = tokens.first() {
            if let Some((var, value)) = first.split_once('=') {
                let var = var.trim();
                let value = value.trim();
                if !var.is_empty()
                    && var
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric() || character == '_')
                    && value.starts_with('/')
                {
                    let dir = PathBuf::from(value);
                    if dir.is_dir() {
                        dir_vars.push((var.to_string(), dir));
                    }
                }
            }
        }

        for raw_token in tokens {
            let token = raw_token.trim();
            if token.is_empty() || token.starts_with('#') {
                continue;
            }
            let value = token
                .split_once('=')
                .filter(|(key, _)| {
                    !key.is_empty()
                        && key
                            .chars()
                            .all(|character| character.is_ascii_alphanumeric() || character == '_')
                })
                .map(|(_, val)| val)
                .unwrap_or(token);

            if value.starts_with('/') && !value.contains(['$', '`', '*', '?']) {
                push_target(PathBuf::from(value));
                continue;
            }

            let mut expanded = false;
            for (var, dir) in &dir_vars {
                for prefix in [format!("${{{var}}}/"), format!("${var}/")] {
                    if let Some(suffix) = value.strip_prefix(&prefix) {
                        if is_safe_relative_wrapper_suffix(suffix) {
                            push_target(dir.join(suffix));
                            expanded = true;
                        }
                    }
                }
            }
            if expanded {
                continue;
            }

            if let Some(parent) = script_parent {
                let relative = value
                    .rsplit_once(")/")
                    .map(|(_, suffix)| suffix)
                    .or_else(|| value.rsplit_once("}/").map(|(_, suffix)| suffix))
                    .or_else(|| {
                        value
                            .starts_with('$')
                            .then(|| value.split_once('/').map(|(_, suffix)| suffix))
                            .flatten()
                    });
                if let Some(suffix) = relative.filter(|suffix| is_safe_relative_wrapper_suffix(suffix))
                {
                    push_target(parent.join(suffix));
                }
            }
        }
    }

    targets
}

/// Follows small POSIX `#!` wrapper scripts (up to 3 hops, never executing
/// them) to discover underlying Linux desktop binaries and `.asar` payloads.
#[cfg(any(target_os = "linux", test))]
pub fn resolve_linux_wrapper_targets(executable: &Path) -> Vec<PathBuf> {
    let start = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let mut visited = vec![start.clone()];
    let mut frontier = vec![start];
    let mut targets = Vec::new();

    for _ in 0..3 {
        let mut next = Vec::new();
        for current in frontier {
            for target in parse_linux_shell_wrapper_targets(&current) {
                if !targets.contains(&target) {
                    targets.push(target.clone());
                }
                if !visited.contains(&target) {
                    visited.push(target.clone());
                    next.push(target);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }

    targets
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_desktop_installation_roots(executable: &Path) -> Vec<PathBuf> {
    let resolved = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let mut roots = Vec::new();
    let mut push_from_path = |path: &Path| {
        let Some(parent) = path.parent() else {
            return;
        };
        let parent_buf = parent.to_path_buf();
        if !roots.contains(&parent_buf) {
            roots.push(parent_buf);
        }
        if parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.eq_ignore_ascii_case("bin") || name.eq_ignore_ascii_case("resources")
            })
        {
            if let Some(grandparent) = parent.parent() {
                let grandparent_buf = grandparent.to_path_buf();
                if !roots.contains(&grandparent_buf) {
                    roots.push(grandparent_buf);
                }
            }
        }
    };

    for target in resolve_linux_wrapper_targets(&resolved) {
        push_from_path(&target);
    }
    push_from_path(&resolved);
    roots
}

#[cfg(any(target_os = "linux", test))]
fn linux_root_has_electron_markers(root: &Path) -> bool {
    let resources = root.join("resources");
    resources.join("app.asar").is_file()
        || resources.join("app/package.json").is_file()
        || resources.join("owl-app.ini").is_file()
        || resources.join("owl-electron-app.json").is_file()
        || root.join("app.asar").is_file()
        || root.join("chrome-sandbox").is_file()
        || root.join("icudtl.dat").is_file()
        || root.join("resources.pak").is_file()
        || root.join("libffmpeg.so").is_file()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_linux_codex_desktop_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("appimage"))
    {
        return true;
    }
    let path_str = path.to_string_lossy();
    if path_str.contains("/flatpak/exports/bin/") || path_str.starts_with("/snap/bin/") {
        return true;
    }
    if is_linux_electron_gui_binary(path) {
        return true;
    }
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if resolved
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "codex-desktop" | "codex-launcher"
            )
        })
    {
        return true;
    }
    if let Some(parent) = resolved.parent() {
        let same_case_insensitive_chatgpt = resolved
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("chatgpt"));
        if (!same_case_insensitive_chatgpt && parent.join("ChatGPT").is_file())
            || parent.join("resources/owl-app.ini").is_file()
            || parent.join("resources/owl-electron-app.json").is_file()
            || parent.join("resources/linux-package-metadata.json").is_file()
        {
            return true;
        }
    }
    resolve_linux_wrapper_targets(&resolved).into_iter().any(|target| {
        target
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("asar"))
            || target
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    matches!(
                        name.to_ascii_lowercase().as_str(),
                        "chatgpt" | "codex-desktop" | "codex-launcher"
                    )
                })
            || target.parent().is_some_and(linux_root_has_electron_markers)
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn find_linux_codex_app_installation_in_roots(
    home: &Path,
    executable_directories: &[PathBuf],
    direct_candidates: &[PathBuf],
    data_directories: &[PathBuf],
    appimage_directories: &[PathBuf],
) -> Option<PathBuf> {
    for directory in executable_directories {
        for name in ["chatgpt", "codex-desktop"] {
            let candidate = directory.join(name);
            if is_linux_codex_desktop_executable(&candidate) {
                return Some(candidate);
            }
        }
    }

    if let Some(direct) = direct_candidates
        .iter()
        .find(|path| is_linux_codex_desktop_executable(path))
    {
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
            if !is_codex_desktop_linux_entry(&entry, &content) {
                continue;
            }
            let Some(target) = parse_linux_desktop_exec(&content) else {
                continue;
            };
            if let Some(application) =
                resolve_linux_desktop_exec_target(home, executable_directories, target)
            {
                if is_linux_codex_desktop_executable(&application) {
                    return Some(application);
                }
            }
        }
    }

    appimage_directories.iter().find_map(|directory| {
        let mut candidates = fs::read_dir(directory)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && is_codex_desktop_appimage(path))
            .collect::<Vec<_>>();
        candidates.sort();
        candidates.into_iter().next()
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_linux_codex_desktop_version(executable: &Path) -> Option<String> {
    for root in linux_desktop_installation_roots(executable) {
        let owl_ini = root.join("resources/owl-app.ini");
        if let Some(version) = fs::read_to_string(&owl_ini)
            .ok()
            .and_then(|content| parse_codex_owl_app_version(&content))
        {
            return Some(version);
        }
    }
    read_linux_desktop_metadata_version(
        executable,
        &["chatgpt", "codex"],
        &[
            "chatgpt",
            "chatgpt-bin",
            "chatgpt-desktop",
            "openai-codex-desktop",
            "codex-desktop",
            "codex-desktop-linux",
        ],
    )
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
        for root in linux_desktop_installation_roots(&resolved) {
            let sidecar = root.join("opencode-cli");
            if agent_cli_executable(&sidecar) {
                return Some(sidecar);
            }
            let resources = root.join("resources");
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
    linux_desktop_installation_roots(executable)
        .into_iter()
        .any(|root| linux_root_has_electron_markers(&root))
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
    for target in resolve_linux_wrapper_targets(&resolved) {
        if target
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("asar"))
        {
            if let Some(version) = read_electron_asar_version(&target) {
                return Some(version);
            }
        }
    }

    for root in linux_desktop_installation_roots(&resolved) {
        let resources = root.join("resources");
        if let Some(version) = read_package_json_version(&resources.join("app/package.json"))
            .and_then(|value| normalize_detected_agent_version(&value))
        {
            return Some(version);
        }
        if let Some(version) = read_electron_asar_version(&resources.join("app.asar")) {
            return Some(version);
        }
        if let Some(version) = read_electron_asar_version(&root.join("app.asar")) {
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
