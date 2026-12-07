use super::*;
#[cfg(any(target_os = "linux", test))]
use std::ffi::{OsStr, OsString};

#[cfg(any(target_os = "linux", test))]
const APPIMAGE_PATH_LIST_VARS: &[&str] = &[
    "LD_LIBRARY_PATH", "PATH", "PYTHONPATH", "PERLLIB", "XDG_DATA_DIRS",
    "GI_TYPELIB_PATH", "GIO_EXTRA_MODULES", "QT_PLUGIN_PATH",
    "GST_PLUGIN_SYSTEM_PATH", "GST_PLUGIN_SYSTEM_PATH_1_0",
];
#[cfg(any(target_os = "linux", test))]
const APPIMAGE_SINGLE_PATH_VARS: &[&str] = &[
    "PYTHONHOME", "GTK_DATA_PREFIX", "GTK_EXE_PREFIX", "GTK_PATH",
    "GTK_IM_MODULE_FILE", "GSETTINGS_SCHEMA_DIR", "GDK_PIXBUF_MODULE_FILE",
];
#[cfg(any(target_os = "linux", test))]
const APPIMAGE_FORCED_VARS: &[&str] = &["GDK_BACKEND", "GTK_THEME"];

#[cfg(any(target_os = "linux", test))]
pub(crate) fn appimage_mount_root_from(appimage: Option<OsString>, appdir: Option<OsString>) -> Option<PathBuf> {
    let (appimage, appdir) = (appimage?, appdir?);
    if appimage.is_empty() || appdir.is_empty() { return None; }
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
    let kept: Vec<_> = env::split_paths(value)
        .filter(|s| !s.as_os_str().is_empty() && !path_within_root(s, root))
        .collect();
    (!kept.is_empty()).then(|| env::join_paths(kept).ok()).flatten()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn sanitize_appimage_environment_on_command(
    command: &mut Command, root: &Path, env_lookup: &impl Fn(&str) -> Option<OsString>,
) {
    for var in APPIMAGE_PATH_LIST_VARS {
        if let Some(val) = env_lookup(var) {
            match strip_root_from_path_list(&val, root) {
                Some(cleaned) => { command.env(var, cleaned); }
                None => { command.env_remove(var); }
            }
        }
    }
    for var in APPIMAGE_SINGLE_PATH_VARS {
        if env_lookup(var).is_some_and(|v| path_within_root(Path::new(&v), root)) { command.env_remove(var); }
    }
    for var in APPIMAGE_FORCED_VARS {
        if env_lookup(var).is_some() { command.env_remove(var); }
    }
}

/// Removes Linux AppImage mount-root pollution from external host child processes.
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
    home: &Path, xdg_data_home: Option<&Path>, xdg_data_dirs: Option<&OsStr>, appimage_root: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |p: PathBuf| {
        if p.is_absolute() && appimage_root.is_none_or(|r| !path_within_root(&p, r)) && !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    push(xdg_data_home.filter(|p| p.is_absolute()).map(Path::to_path_buf).unwrap_or_else(|| home.join(".local/share")));
    if let Some(raw) = xdg_data_dirs { env::split_paths(raw).for_each(&mut push); }
    for fallback in [
        PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share"),
        home.join(".local/share/flatpak/exports/share"),
        PathBuf::from("/var/lib/flatpak/exports/share"), PathBuf::from("/var/lib/snapd/desktop"),
    ] { push(fallback); }
    dirs
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_desktop_data_directories(home: &Path) -> Vec<PathBuf> {
    linux_desktop_data_directories_from_environment(
        home,
        agent_lookup_environment_path("XDG_DATA_HOME").as_deref(),
        agent_lookup_environment_os("XDG_DATA_DIRS").as_deref(),
        appimage_mount_root().as_deref(),
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_desktop_appimage_directories(home: &Path) -> Vec<PathBuf> {
    ["Applications", ".local/Applications", "AppImages", "Downloads", "Desktop"]
        .into_iter().map(|rel| home.join(rel)).collect()
}

#[cfg(any(target_os = "linux", test))]
pub fn is_safe_linux_package_id(value: &str) -> bool {
    !value.is_empty() && value != "." && value != ".." && !value.contains(['/', '\\', '\0'])
        && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone)]
pub(crate) enum LinuxDesktopExecTarget {
    Command(String),
    FlatpakApp(String),
    SnapApp(String),
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_linux_desktop_exec(content: &str) -> Option<LinuxDesktopExecTarget> {
    let mut in_entry = false;
    for line in content.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line.eq_ignore_ascii_case("[Desktop Entry]");
            continue;
        }
        if !in_entry { continue; }
        let Some((key, value)) = line.split_once('=') else { continue };
        if !key.trim().eq_ignore_ascii_case("Exec") { continue; }
        let tokens = tokenize_linux_desktop_exec(value.trim());
        let mut idx = 0;
        if tokens.first().and_then(|t| Path::new(t).file_name()?.to_str()) == Some("env") {
            idx += 1;
            while tokens.get(idx).is_some_and(|t| t.contains('=') || t == "-u" || t.starts_with("--unset=")) {
                idx += if tokens[idx] == "-u" { 2 } else { 1 };
            }
        }
        let command = tokens.get(idx)?.trim();
        if command.is_empty() || command.starts_with('%') { return None; }
        let basename = Path::new(command).file_name().and_then(|n| n.to_str()).unwrap_or(command);
        return match basename {
            "flatpak" | "snap" => {
                let run_idx = idx + 1 + tokens[idx + 1..].iter().position(|t| t == "run")?;
                let id = tokens[run_idx + 1..].iter().find(|t| !t.starts_with('-') && !t.starts_with('%'))?;
                is_safe_linux_package_id(id).then(|| if basename == "flatpak" {
                    LinuxDesktopExecTarget::FlatpakApp(id.clone())
                } else {
                    LinuxDesktopExecTarget::SnapApp(id.clone())
                })
            }
            "gtk-launch" | "sh" | "bash" => None,
            _ => Some(LinuxDesktopExecTarget::Command(command.to_string())),
        };
    }
    None
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn resolve_linux_desktop_exec_target(
    home: &Path, executable_directories: &[PathBuf], target: LinuxDesktopExecTarget,
) -> Option<PathBuf> {
    match target {
        LinuxDesktopExecTarget::Command(cmd) => resolve_linux_desktop_command(home, executable_directories, &cmd),
        LinuxDesktopExecTarget::FlatpakApp(id) => [
            home.join(".local/share/flatpak/exports/bin").join(&id),
            PathBuf::from("/var/lib/flatpak/exports/bin").join(&id),
        ].into_iter().find(|p| p.is_file())
            .or_else(|| executable_directories.iter().map(|d| d.join(&id)).find(|p| p.is_file())),
        LinuxDesktopExecTarget::SnapApp(name) => Some(PathBuf::from("/snap/bin").join(&name))
            .filter(|p| p.is_file())
            .or_else(|| executable_directories.iter().map(|d| d.join(&name)).find(|p| p.is_file())),
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy)]
pub(crate) struct LinuxDesktopSpec {
    pub(crate) executable_names: &'static [&'static str],
    pub(crate) file_excludes: &'static [&'static str],
    pub(crate) file_exact: &'static [&'static str],
    pub(crate) file_contains: &'static [&'static str],
    pub(crate) name_exact: &'static [&'static str],
    pub(crate) name_prefixes: &'static [&'static str],
    pub(crate) icon_exact: &'static [&'static str],
    pub(crate) icon_prefixes: &'static [&'static str],
    pub(crate) icon_contains: &'static [&'static str],
    pub(crate) appimage_excludes: &'static [&'static str],
    pub(crate) appimage_exact: &'static [&'static str],
    pub(crate) appimage_prefixes: &'static [&'static str],
    pub(crate) reject_browser_exec: bool,
}

#[cfg(any(target_os = "linux", test))]
impl LinuxDesktopSpec {
    pub(crate) fn matches_entry(&self, file_lower: &str, fields: &[(String, String)], exec: Option<&LinuxDesktopExecTarget>) -> bool {
        if self.file_excludes.iter().any(|s| file_lower.contains(s)) { return false; }
        if self.reject_browser_exec {
            if let Some(LinuxDesktopExecTarget::Command(cmd)) = exec {
                if is_linux_browser_or_webapp_launcher(cmd) { return false; }
            }
        }
        if self.file_exact.contains(&file_lower) || self.file_contains.iter().any(|s| file_lower.contains(s)) {
            return true;
        }
        fields.iter().any(|(k, v)| match k.as_str() {
            "Name" => self.name_exact.contains(&v.as_str()) || self.name_prefixes.iter().any(|p| v.starts_with(p)),
            "Icon" | "StartupWMClass" => self.icon_exact.contains(&v.as_str())
                || self.icon_prefixes.iter().any(|p| v.starts_with(p))
                || self.icon_contains.iter().any(|s| v.contains(s)),
            _ => false,
        })
    }

    #[cfg(test)]
    pub(crate) fn matches_entry_raw(&self, path: &Path, content: &str) -> bool {
        let lower = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
        let exec = self.reject_browser_exec.then(|| parse_linux_desktop_exec(content)).flatten();
        self.matches_entry(&lower, &desktop_entry_fields(content), exec.as_ref())
    }

    pub(crate) fn matches_appimage(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
        let lower = name.to_ascii_lowercase();
        lower.ends_with(".appimage")
            && !self.appimage_excludes.iter().any(|s| lower.contains(s))
            && (self.appimage_exact.contains(&lower.as_str()) || self.appimage_prefixes.iter().any(|p| lower.starts_with(p)))
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) const LINUX_CLAUDE_DESKTOP_SPEC: LinuxDesktopSpec = LinuxDesktopSpec {
    executable_names: &["claude-desktop", "claude-desktop-native"],
    file_excludes: &["claude-code", "claude-cli"], file_exact: &["claude.desktop"],
    file_contains: &["claude-desktop", "anthropic.claude"],
    name_exact: &["claude", "claude desktop", "anthropic claude"], name_prefixes: &["claude desktop "],
    icon_exact: &["claude", "claude-desktop", "claude desktop"], icon_prefixes: &[], icon_contains: &[],
    appimage_excludes: &["claude-code", "claude-cli"], appimage_exact: &[],
    appimage_prefixes: &["claude-desktop", "claude_", "claude-"], reject_browser_exec: false,
};

#[cfg(any(target_os = "linux", test))]
pub(crate) const LINUX_DEEPSEEK_HARNESS_SPEC: LinuxDesktopSpec = LinuxDesktopSpec {
    executable_names: &["deepseek-harness", "deepseek-harness-desktop", "DeepSeek-Harness"],
    file_excludes: &[], file_exact: &[], file_contains: &["deepseek-harness", "deepseek_harness"],
    name_exact: &["deepseek harness"], name_prefixes: &["deepseek harness "],
    icon_exact: &["deepseek harness"], icon_prefixes: &[], icon_contains: &["deepseek-harness"],
    appimage_excludes: &[], appimage_exact: &[],
    appimage_prefixes: &["deepseek-harness", "deepseek_harness", "deepseek harness", "dsh-desktop"],
    reject_browser_exec: false,
};

#[cfg(any(target_os = "linux", test))]
pub(crate) const LINUX_STEPCODE_SPEC: LinuxDesktopSpec = LinuxDesktopSpec {
    executable_names: &["stepcode", "StepCode"],
    file_excludes: &[], file_exact: &[], file_contains: &["stepcode"],
    name_exact: &["stepcode"], name_prefixes: &["stepcode "],
    icon_exact: &["stepcode"], icon_prefixes: &[], icon_contains: &["stepcode"],
    appimage_excludes: &[], appimage_exact: &["stepcode.appimage"],
    appimage_prefixes: &["stepcode-", "stepcode_"], reject_browser_exec: false,
};

#[cfg(any(target_os = "linux", test))]
pub(crate) const LINUX_WORKBUDDY_SPEC: LinuxDesktopSpec = LinuxDesktopSpec {
    executable_names: &["workbuddy", "workbuddy-ai", "WorkBuddy", "WorkBuddyAI"],
    file_excludes: &[], file_exact: &[], file_contains: &["workbuddy"],
    name_exact: &["workbuddy", "workbuddy ai"], name_prefixes: &["workbuddy "],
    icon_exact: &[], icon_prefixes: &[], icon_contains: &["workbuddy"],
    appimage_excludes: &[], appimage_exact: &[], appimage_prefixes: &["workbuddy"],
    reject_browser_exec: false,
};

#[cfg(any(target_os = "linux", test))]
pub(crate) const LINUX_ZCODE_SPEC: LinuxDesktopSpec = LinuxDesktopSpec {
    executable_names: &["zcode", "ZCode"],
    file_excludes: &[], file_exact: &[], file_contains: &["zcode"],
    name_exact: &["zcode"], name_prefixes: &["zcode "],
    icon_exact: &["zcode"], icon_prefixes: &[], icon_contains: &["zcode"],
    appimage_excludes: &[], appimage_exact: &["zcode.appimage"],
    appimage_prefixes: &["zcode-", "zcode_"], reject_browser_exec: false,
};

#[cfg(any(target_os = "linux", test))]
pub(crate) const LINUX_OPENCODE_SPEC: LinuxDesktopSpec = LinuxDesktopSpec {
    executable_names: &[
        "ai.opencode.desktop", "ai.opencode.desktop.beta", "ai.opencode.desktop.dev",
        "opencode-desktop", "@opencode-aidesktop", "OpenCode", "OpenCode Desktop",
    ],
    file_excludes: &[], file_exact: &[], file_contains: &["opencode"],
    name_exact: &["opencode"], name_prefixes: &["opencode beta", "opencode dev"],
    icon_exact: &["@opencode-aidesktop", "opencode"], icon_prefixes: &["ai.opencode.desktop"], icon_contains: &[],
    appimage_excludes: &[], appimage_exact: &["opencode.appimage"],
    appimage_prefixes: &["opencode-desktop", "opencode_", "opencode-"], reject_browser_exec: false,
};

#[cfg(any(target_os = "linux", test))]
pub(crate) const LINUX_CODEX_DESKTOP_SPEC: LinuxDesktopSpec = LinuxDesktopSpec {
    executable_names: &["chatgpt", "codex-desktop"],
    file_excludes: &["codex-cli", "codex_cli"],
    file_exact: &["chatgpt.desktop", "com.openai.chatgpt.desktop", "codex.desktop"],
    file_contains: &["codex-desktop", "codex_desktop", "openai-codex"],
    name_exact: &["chatgpt", "codex", "codex desktop", "openai codex"],
    name_prefixes: &["chatgpt ", "codex desktop "],
    icon_exact: &["chatgpt", "com.openai.chatgpt", "codex", "codex-desktop", "openai-codex-electron"],
    icon_prefixes: &[], icon_contains: &["codex-desktop"],
    appimage_excludes: &["codex-cli", "codex_cli"],
    appimage_exact: &["chatgpt.appimage", "codex.appimage"],
    appimage_prefixes: &["chatgpt-", "chatgpt_", "codex-desktop", "codex_desktop", "openai-codex", "codex-", "codex_"],
    reject_browser_exec: true,
};

#[cfg(any(target_os = "linux", test))]
fn find_direct_or_exec(
    executable_directories: &[PathBuf], spec: &LinuxDesktopSpec, direct_candidates: &[PathBuf], validate: fn(&Path) -> bool,
) -> Option<PathBuf> {
    for dir in executable_directories {
        for name in spec.executable_names {
            let candidate = dir.join(name);
            if validate(&candidate) { return Some(candidate); }
        }
    }
    direct_candidates.iter().find(|p| validate(p)).cloned()
}

#[cfg(any(target_os = "linux", test))]
fn match_spec_in_index(
    home: &Path, executable_directories: &[PathBuf], spec: &LinuxDesktopSpec, index: &LinuxDesktopIndex, validate: fn(&Path) -> bool,
) -> Option<PathBuf> {
    for entry in &index.entries {
        if !spec.matches_entry(&entry.file_name_lower, &entry.fields, entry.exec_target.as_ref()) { continue; }
        let Some(target) = entry.exec_target.clone() else { continue };
        if let Some(app) = resolve_linux_desktop_exec_target(home, executable_directories, target) {
            if validate(&app) { return Some(app); }
        }
    }
    index.appimages.iter().find(|p| spec.matches_appimage(p)).cloned()
}

#[cfg(target_os = "linux")]
pub(crate) fn find_linux_desktop_for_home(
    home: &Path, spec: &LinuxDesktopSpec, extra_exec_dirs: &[&str], direct_candidates: &[PathBuf], validate_exec: fn(&Path) -> bool,
) -> Option<PathBuf> {
    let base_dirs = agent_executable_directories_arc(home);
    let mut owned_dirs;
    let exec_dirs: &[PathBuf] = if extra_exec_dirs.is_empty() {
        &base_dirs
    } else {
        owned_dirs = (*base_dirs).clone();
        for d in extra_exec_dirs {
            let p = PathBuf::from(d);
            if !owned_dirs.contains(&p) { owned_dirs.push(p); }
        }
        &owned_dirs
    };
    if let Some(found) = find_direct_or_exec(exec_dirs, spec, direct_candidates, validate_exec) {
        return Some(found);
    }
    if let Some(ctx) = active_discovery_context_for(home) {
        return match_spec_in_index(home, exec_dirs, spec, &ctx.linux_desktop_index(), validate_exec);
    }
    let data_dirs = linux_desktop_data_directories(home);
    let appimage_dirs = linux_desktop_appimage_directories(home);
    let index = LinuxDesktopIndex::scan(&data_dirs, &appimage_dirs);
    match_spec_in_index(home, exec_dirs, spec, &index, validate_exec)
}

#[cfg(test)]
pub(crate) fn find_linux_desktop_spec_in_roots(
    home: &Path, executable_directories: &[PathBuf], spec: &LinuxDesktopSpec, direct_candidates: &[PathBuf],
    data_directories: &[PathBuf], appimage_directories: &[PathBuf], validate_exec: fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(found) = find_direct_or_exec(executable_directories, spec, direct_candidates, validate_exec) {
        return Some(found);
    }
    if data_directories.is_empty() && appimage_directories.is_empty() { return None; }
    let index = LinuxDesktopIndex::scan(data_directories, appimage_directories);
    match_spec_in_index(home, executable_directories, spec, &index, validate_exec)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn desktop_entry_fields(content: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut in_entry = false;
    for line in content.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line.eq_ignore_ascii_case("[Desktop Entry]");
        } else if in_entry {
            if let Some((k, v)) = line.split_once('=') {
                fields.push((k.trim().to_string(), v.trim().to_ascii_lowercase()));
            }
        }
    }
    fields
}

#[cfg(test)] pub(crate) fn is_claude_desktop_linux_entry(path: &Path, content: &str) -> bool { LINUX_CLAUDE_DESKTOP_SPEC.matches_entry_raw(path, content) }
#[cfg(test)] pub(crate) fn is_claude_desktop_appimage(path: &Path) -> bool { LINUX_CLAUDE_DESKTOP_SPEC.matches_appimage(path) }
#[cfg(test)] pub(crate) fn is_stepcode_appimage(path: &Path) -> bool { LINUX_STEPCODE_SPEC.matches_appimage(path) }
#[cfg(test)] pub(crate) fn is_workbuddy_appimage(path: &Path) -> bool { LINUX_WORKBUDDY_SPEC.matches_appimage(path) }
#[cfg(test)] pub(crate) fn is_zcode_appimage(path: &Path) -> bool { LINUX_ZCODE_SPEC.matches_appimage(path) }
#[cfg(test)] pub(crate) fn is_codex_desktop_linux_entry(path: &Path, content: &str) -> bool { LINUX_CODEX_DESKTOP_SPEC.matches_entry_raw(path, content) }
#[cfg(test)] pub(crate) fn is_codex_desktop_appimage(path: &Path) -> bool { LINUX_CODEX_DESKTOP_SPEC.matches_appimage(path) }

#[cfg(any(target_os = "linux", test))]
fn is_linux_browser_or_webapp_launcher(command: &str) -> bool {
    let base = Path::new(command).file_name().and_then(|n| n.to_str()).unwrap_or(command).to_ascii_lowercase();
    matches!(base.as_str(),
        "chromium" | "chromium-browser" | "google-chrome" | "google-chrome-stable" | "google-chrome-beta"
        | "google-chrome-unstable" | "brave" | "brave-browser" | "firefox" | "firefox-esr" | "microsoft-edge"
        | "microsoft-edge-stable" | "vivaldi" | "vivaldi-stable" | "opera" | "zen" | "zen-browser" | "librewolf"
        | "floorp" | "epiphany" | "falkon" | "qutebrowser" | "xdg-open" | "omarchy-launch-webapp"
    ) || base.ends_with("-webapp")
}

#[cfg(any(target_os = "linux", test))]
fn is_linux_system_helper_executable(path: &Path) -> bool {
    let ps = path.to_string_lossy();
    if ["/dev/", "/proc/", "/sys/", "/etc/", "/run/"].iter().any(|p| ps.starts_with(p)) { return true; }
    if path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(
        e.to_ascii_lowercase().as_str(),
        "conf" | "cfg" | "ini" | "env" | "log" | "txt" | "md" | "lock" | "pid" | "sock" | "png" | "svg" | "ico" | "desktop" | "wav" | "xml"
    )) { return true; }
    let Some(lower) = path.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase) else { return true };
    matches!(lower.as_str(),
        "sh" | "bash" | "dash" | "zsh" | "fish" | "env" | "dirname" | "basename" | "readlink" | "realpath"
        | "printf" | "echo" | "cat" | "grep" | "sed" | "awk" | "tr" | "cut" | "head" | "tail" | "sort" | "uniq"
        | "wc" | "test" | "true" | "false" | "id" | "uname" | "mkdir" | "rm" | "cp" | "mv" | "ln" | "chmod"
        | "chown" | "touch" | "sleep" | "kill" | "pgrep" | "pkill" | "which" | "command" | "nohup" | "setsid"
        | "dbus-run-session" | "xdg-open" | "notify-send" | "zenity" | "kdialog" | "node" | "nodejs" | "electron"
        | "flatpak" | "snap" | "bwrap"
    ) || lower.strip_prefix("electron").is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.'))
      || lower.strip_prefix("python").is_some_and(|s| s.is_empty() || s.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

#[cfg(any(target_os = "linux", test))]
fn is_safe_relative_wrapper_suffix(suffix: &str) -> bool {
    !suffix.is_empty() && !suffix.contains(['$', '{', '}', '(', ')', '*', '?', ';', '|', '&', '<', '>', '`', '\0'])
        && Path::new(suffix).components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_shell_wrapper_targets(script_path: &Path) -> Vec<PathBuf> {
    let Ok(meta) = fs::metadata(script_path) else { return Vec::new() };
    if !meta.is_file() || meta.len() == 0 || meta.len() > 32 * 1024 { return Vec::new(); }
    let Ok(bytes) = fs::read(script_path) else { return Vec::new() };
    if !bytes.starts_with(b"#!") || bytes.contains(&0) { return Vec::new(); }
    let Ok(content) = std::str::from_utf8(&bytes) else { return Vec::new() };
    let script_parent = script_path.parent();
    let (mut dir_vars, mut targets) = (Vec::<(String, PathBuf)>::new(), Vec::<PathBuf>::new());
    let mut push_target = |candidate: PathBuf| {
        if !candidate.is_file() { return; }
        let resolved = fs::canonicalize(&candidate).unwrap_or(candidate);
        if resolved != script_path && !is_linux_system_helper_executable(&resolved) && !targets.contains(&resolved) {
            targets.push(resolved);
        }
    };
    let is_ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    for line in content.lines().skip(1).map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let tokens = tokenize_linux_desktop_exec(line);
        if let Some((var, val)) = tokens.first().and_then(|t| t.split_once('=')) {
            let (var, val) = (var.trim(), val.trim());
            if is_ident(var) && val.starts_with('/') {
                let dir = PathBuf::from(val);
                if dir.is_dir() { dir_vars.push((var.to_string(), dir)); }
            }
        }
        for raw in tokens {
            let tok = raw.trim();
            if tok.is_empty() || tok.starts_with('#') { continue; }
            let val = tok.split_once('=').filter(|(k, _)| is_ident(k)).map_or(tok, |(_, v)| v);
            if val.starts_with('/') && !val.contains(['$', '`', '*', '?']) {
                push_target(PathBuf::from(val));
                continue;
            }
            let mut expanded = false;
            for (var, dir) in &dir_vars {
                for prefix in [format!("${{{var}}}/"), format!("${var}/")] {
                    if let Some(suf) = val.strip_prefix(&prefix).filter(|s| is_safe_relative_wrapper_suffix(s)) {
                        push_target(dir.join(suf));
                        expanded = true;
                    }
                }
            }
            if !expanded {
                if let Some(parent) = script_parent {
                    let rel = val.rsplit_once(")/").or_else(|| val.rsplit_once("}/")).map(|(_, s)| s)
                        .or_else(|| val.starts_with('$').then(|| val.split_once('/').map(|(_, s)| s)).flatten());
                    if let Some(suf) = rel.filter(|s| is_safe_relative_wrapper_suffix(s)) { push_target(parent.join(suf)); }
                }
            }
        }
    }
    targets
}

/// Follows small POSIX `#!` wrapper scripts (up to 3 hops, never executing them).
#[cfg(any(target_os = "linux", test))]
pub fn resolve_linux_wrapper_targets(executable: &Path) -> Vec<PathBuf> {
    let start = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let (mut visited, mut frontier, mut targets) = (vec![start.clone()], vec![start], Vec::new());
    for _ in 0..3 {
        let mut next = Vec::new();
        for cur in frontier {
            for target in parse_linux_shell_wrapper_targets(&cur) {
                if !targets.contains(&target) { targets.push(target.clone()); }
                if !visited.contains(&target) { visited.push(target.clone()); next.push(target); }
            }
        }
        if next.is_empty() { break; }
        frontier = next;
    }
    targets
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_desktop_installation_roots(executable: &Path) -> Vec<PathBuf> {
    let resolved = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let mut roots = Vec::new();
    let mut push_from = |path: &Path| {
        let Some(parent) = path.parent() else { return };
        let pb = parent.to_path_buf();
        if !roots.contains(&pb) { roots.push(pb); }
        if parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("bin") || n.eq_ignore_ascii_case("resources")) {
            if let Some(gp) = parent.parent().map(Path::to_path_buf) {
                if !roots.contains(&gp) { roots.push(gp); }
            }
        }
    };
    for target in resolve_linux_wrapper_targets(&resolved) { push_from(&target); }
    push_from(&resolved);
    roots
}

#[cfg(any(target_os = "linux", test))]
fn linux_root_has_electron_markers(root: &Path) -> bool {
    [
        "resources/app.asar", "resources/app/package.json", "resources/owl-app.ini",
        "resources/owl-electron-app.json", "app.asar", "chrome-sandbox",
        "icudtl.dat", "resources.pak", "libffmpeg.so",
    ].into_iter().any(|rel| root.join(rel).is_file())
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_linux_codex_desktop_executable(path: &Path) -> bool {
    if !path.is_file() { return false; }
    if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("appimage")) { return true; }
    let ps = path.to_string_lossy();
    if ps.contains("/flatpak/exports/bin/") || ps.starts_with("/snap/bin/") || is_linux_electron_gui_binary(path) {
        return true;
    }
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let fname = |p: &Path| p.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase);
    if matches!(fname(&resolved).as_deref(), Some("codex-desktop" | "codex-launcher")) { return true; }
    if let Some(parent) = resolved.parent() {
        let is_chatgpt = fname(&resolved).as_deref() == Some("chatgpt");
        if (!is_chatgpt && parent.join("ChatGPT").is_file())
            || ["resources/owl-app.ini", "resources/owl-electron-app.json", "resources/linux-package-metadata.json"]
                .into_iter().any(|r| parent.join(r).is_file())
        { return true; }
    }
    resolve_linux_wrapper_targets(&resolved).into_iter().any(|t| {
        t.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("asar"))
            || matches!(fname(&t).as_deref(), Some("chatgpt" | "codex-desktop" | "codex-launcher"))
            || t.parent().is_some_and(linux_root_has_electron_markers)
    })
}

#[cfg(test)]
pub(crate) fn find_linux_codex_app_installation_in_roots(
    home: &Path, executable_directories: &[PathBuf], direct_candidates: &[PathBuf],
    data_directories: &[PathBuf], appimage_directories: &[PathBuf],
) -> Option<PathBuf> {
    find_linux_desktop_spec_in_roots(
        home, executable_directories, &LINUX_CODEX_DESKTOP_SPEC, direct_candidates,
        data_directories, appimage_directories, is_linux_codex_desktop_executable,
    )
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_linux_codex_desktop_version(executable: &Path) -> Option<String> {
    for root in linux_desktop_installation_roots(executable) {
        if let Some(v) = fs::read_to_string(root.join("resources/owl-app.ini")).ok().and_then(|c| parse_codex_owl_app_version(&c)) {
            return Some(v);
        }
    }
    read_linux_desktop_metadata_version(
        executable, &["chatgpt", "codex"],
        &["chatgpt", "chatgpt-bin", "chatgpt-desktop", "openai-codex-desktop", "codex-desktop", "codex-desktop-linux"],
    )
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn resolve_linux_opencode_executable(path: &Path) -> Option<PathBuf> {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if resolved.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("opencode")) {
        for root in linux_desktop_installation_roots(&resolved) {
            for sidecar in [root.join("opencode-cli"), root.join("resources/opencode-cli")] {
                if agent_cli_executable(&sidecar) { return Some(sidecar); }
            }
            if root.join("resources/app.asar").is_file() { return None; }
        }
    }
    Some(path.to_path_buf())
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_linux_electron_gui_binary(executable: &Path) -> bool {
    executable.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("appimage"))
        || linux_desktop_installation_roots(executable).into_iter().any(|r| linux_root_has_electron_markers(&r))
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn linux_desktop_version_from_path(application: &Path, keywords: &[&str]) -> Option<String> {
    let mut components = Vec::new();
    if let Some(n) = application.file_name().and_then(|v| v.to_str()) { components.push(n); }
    if let Some(parent) = application.parent() {
        if let Some(pn) = parent.file_name().and_then(|v| v.to_str()) {
            components.push(pn);
            if pn.eq_ignore_ascii_case("bin") {
                if let Some(gn) = parent.parent().and_then(Path::file_name).and_then(|v| v.to_str()) { components.push(gn); }
            }
        }
    }
    components.into_iter().find_map(|comp| {
        let lower = comp.to_ascii_lowercase();
        if !keywords.is_empty() && !keywords.iter().any(|k| lower.contains(k)) { return None; }
        let comp = if lower.ends_with(".appimage") { &comp[..comp.len() - ".appimage".len()] } else { comp };
        comp.split(['-', '_', ' ']).find_map(|tok| {
            let v = tok.strip_prefix('v').unwrap_or(tok);
            (v.starts_with(|c: char| c.is_ascii_digit()) && v.contains('.')
                && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '~'))).then(|| v.to_string())
        })
    })
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_linux_desktop_metadata_version(
    executable: &Path, path_keywords: &[&str], package_names: &[&str],
) -> Option<String> {
    let resolved = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    for target in resolve_linux_wrapper_targets(&resolved) {
        if target.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("asar")) {
            if let Some(v) = read_electron_asar_version(&target) { return Some(v); }
        }
    }
    for root in linux_desktop_installation_roots(&resolved) {
        let res = root.join("resources");
        if let Some(v) = read_package_json_version(&res.join("app/package.json")).and_then(|v| normalize_detected_agent_version(&v))
            .or_else(|| read_electron_asar_version(&res.join("app.asar")))
            .or_else(|| read_electron_asar_version(&root.join("app.asar")))
            .or_else(|| read_package_json_version(&res.join("app.asar.unpacked/package.json")).and_then(|v| normalize_detected_agent_version(&v)))
            .or_else(|| read_package_json_version(&res.join("app.asar.unpacked/cli/product.json")).and_then(|v| normalize_detected_agent_version(&v)))
        { return Some(v); }
    }
    if let Some(v) = linux_desktop_version_from_path(executable, path_keywords) { return Some(v); }
    #[cfg(all(target_os = "linux", not(test)))]
    if !package_names.is_empty() && ["/usr", "/opt", "/bin", "/lib"].iter().any(|p| resolved.starts_with(p))
        && !executable.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("appimage"))
    {
        return read_linux_package_version(package_names);
    }
    #[cfg(not(all(target_os = "linux", not(test))))]
    let _ = package_names;
    None
}

#[cfg(all(target_os = "linux", not(test)))]
#[derive(Clone, Copy)]
enum LinuxPkgManager { Dpkg, Rpm, Pacman }

#[cfg(all(target_os = "linux", not(test)))]
fn detect_linux_pkg_manager() -> Option<LinuxPkgManager> {
    static PKG_MANAGER: std::sync::OnceLock<Option<LinuxPkgManager>> = std::sync::OnceLock::new();
    *PKG_MANAGER.get_or_init(|| {
        [("dpkg-query", LinuxPkgManager::Dpkg), ("rpm", LinuxPkgManager::Rpm), ("pacman", LinuxPkgManager::Pacman)]
            .into_iter().find_map(|(cmd, mgr)| program_on_path(cmd).is_some().then_some(mgr))
    })
}

#[cfg(all(target_os = "linux", not(test)))]
pub(crate) fn read_linux_package_version(package_names: &[&str]) -> Option<String> {
    if package_names.is_empty() { return None; }
    let mgr = detect_linux_pkg_manager()?;
    let (program, args): (&str, &[&str]) = match mgr {
        LinuxPkgManager::Dpkg => ("dpkg-query", &["--show", "--showformat=${Package}\\t${db:Status-Status}\\t${Version}\\n"]),
        LinuxPkgManager::Rpm => ("rpm", &["--query", "--queryformat", "%{NAME}\\t%{VERSION}\\n"]),
        LinuxPkgManager::Pacman => ("pacman", &["--query"]),
    };
    let mut cmd = Command::new(program);
    cmd.args(args).args(package_names);
    configure_background_command(&mut cmd);
    sanitize_host_command_environment(&mut cmd);
    let output = command_output_with_timeout_and_process_group(&mut cmd, AGENT_VERSION_PROBE_TIMEOUT, true).ok()??;
    String::from_utf8_lossy(&output.stdout).lines().find_map(|line| {
        let trimmed = line.trim();
        let (pkg, ver) = match mgr {
            LinuxPkgManager::Dpkg => {
                let mut parts = trimmed.split('\t');
                let (p, status, v) = (parts.next()?.trim(), parts.next()?.trim(), parts.next()?.trim());
                if status != "installed" { return None; }
                (p, v)
            }
            LinuxPkgManager::Rpm => trimmed.split_once('\t')?,
            LinuxPkgManager::Pacman => trimmed.split_once(' ')?,
        };
        package_names.contains(&pkg.trim()).then(|| normalize_detected_agent_version(ver.trim())).flatten()
    })
}
