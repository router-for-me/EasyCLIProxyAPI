use super::*;
use windows_sys::Win32::{
    Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
    System::{
        Environment::ExpandEnvironmentStringsW,
        Registry::{
            RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
            HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ,
        },
    },
};

const CURRENT_VERSION: &str = r"Software\Microsoft\Windows\CurrentVersion";
const CURRENT_VERSION_WOW: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion";
const APPX_PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";
const CODEX_APPX_PREFIXES: &[&str] = &["OpenAI.Codex", "OpenAI.CodexBeta", "OpenAI.ChatGPT"];

#[derive(Clone, Copy)]
struct RegistryRoot { hive: HKEY, prefix: &'static str }

const CURRENT_VERSION_ROOTS: [RegistryRoot; 4] = [
    RegistryRoot { hive: HKEY_CURRENT_USER, prefix: CURRENT_VERSION },
    RegistryRoot { hive: HKEY_CURRENT_USER, prefix: CURRENT_VERSION_WOW },
    RegistryRoot { hive: HKEY_LOCAL_MACHINE, prefix: CURRENT_VERSION },
    RegistryRoot { hive: HKEY_LOCAL_MACHINE, prefix: CURRENT_VERSION_WOW },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowsZcodeRegistration { pub(crate) kind: &'static str, pub(crate) value: String }

#[derive(Clone, Debug)]
pub(crate) struct WindowsUninstallEntry {
    pub(crate) display_name: String,
    pub(crate) install_location: Option<String>,
    pub(crate) display_icon: Option<String>,
    pub(crate) uninstall_string: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct WindowsAppxPackage {
    pub(crate) full_name: String,
    pub(crate) family_name: String,
    pub(crate) version: String,
    pub(crate) install_location: PathBuf,
}

struct RegistryKey { handle: HKEY }

impl RegistryKey {
    fn open(hive: HKEY, path: &str) -> Option<Self> {
        let mut handle = std::ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(hive, to_wide(path).as_ptr(), 0, KEY_READ, &mut handle) };
        (status == ERROR_SUCCESS && !handle.is_null()).then_some(Self { handle })
    }

    fn string(&self, name: &str) -> Option<String> {
        let name = to_wide(name);
        let (mut value_type, mut size) = (0, 0);
        let status = unsafe {
            RegQueryValueExW(self.handle, name.as_ptr(), std::ptr::null_mut(), &mut value_type, std::ptr::null_mut(), &mut size)
        };
        if status != ERROR_SUCCESS || size == 0 { return None; }
        let mut buf = vec![0_u8; size as usize];
        let status = unsafe {
            RegQueryValueExW(self.handle, name.as_ptr(), std::ptr::null_mut(), &mut value_type, buf.as_mut_ptr(), &mut size)
        };
        if status != ERROR_SUCCESS { return None; }
        buf.truncate(size as usize);
        decode_registry_string(value_type, &buf)
    }

    fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0.. {
            let mut buf = vec![0_u16; 256];
            let mut len = buf.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(self.handle, index, buf.as_mut_ptr(), &mut len, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
            };
            match status {
                ERROR_SUCCESS => { buf.truncate(len as usize); names.push(from_wide(&buf)); }
                ERROR_MORE_DATA => {
                    buf.resize(len.max(1) as usize, 0);
                    let mut retry = buf.len() as u32;
                    let s = unsafe {
                        RegEnumKeyExW(self.handle, index, buf.as_mut_ptr(), &mut retry, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
                    };
                    if s != ERROR_SUCCESS { break; }
                    buf.truncate(retry as usize);
                    names.push(from_wide(&buf));
                }
                ERROR_NO_MORE_ITEMS | _ => break,
            }
        }
        names
    }
}

impl Drop for RegistryKey {
    fn drop(&mut self) { unsafe { RegCloseKey(self.handle); } }
}

fn to_wide(value: &str) -> Vec<u16> { value.encode_utf16().chain([0]).collect() }

fn from_wide(value: &[u16]) -> String {
    let end = value.iter().position(|u| *u == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

fn decode_registry_string(value_type: u32, buf: &[u8]) -> Option<String> {
    if !matches!(value_type, REG_SZ | REG_EXPAND_SZ) || buf.len() < 2 { return None; }
    let units: Vec<u16> = buf.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let val = from_wide(&units);
    if val.is_empty() { return None; }
    Some(if value_type == REG_EXPAND_SZ { expand_environment_strings(&val).unwrap_or(val) } else { val })
}

fn expand_environment_strings(value: &str) -> Option<String> {
    let src = to_wide(value);
    let mut size = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), std::ptr::null_mut(), 0) };
    if size == 0 { return None; }
    let mut buf = vec![0_u16; size as usize];
    size = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), size) };
    (size > 0).then(|| from_wide(&buf[..size as usize]))
}

pub(crate) fn windows_registered_path_directories() -> Vec<PathBuf> {
    let user_key = RegistryKey::open(HKEY_CURRENT_USER, r"Environment");
    let machine_key = RegistryKey::open(HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
    let expand = |raw: &str| {
        let mut expanding = Vec::new();
        let expanded = expand_windows_env_vars_with_lookup(
            raw, &|n| env::var(n).ok(),
            &|n| user_key.as_ref().and_then(|k| k.string(n)).or_else(|| machine_key.as_ref().and_then(|k| k.string(n))),
            &mut expanding,
        );
        expand_environment_strings(&expanded).unwrap_or(expanded)
    };
    let mut paths = Vec::new();
    for key in [user_key.as_ref(), machine_key.as_ref()].into_iter().flatten() {
        if let Some(val) = key.string("Path") {
            paths.extend(env::split_paths(&expand(&val)).filter(|p| p.is_absolute()));
        }
    }
    paths
}

pub(crate) fn windows_app_path_executable(file_name: &str) -> Option<PathBuf> {
    CURRENT_VERSION_ROOTS.into_iter().find_map(|root| {
        let raw = RegistryKey::open(root.hive, &format!(r"{}\App Paths\{file_name}", root.prefix))?.string("")?;
        let path = PathBuf::from(raw.trim().trim_matches('"'));
        (path.is_absolute() && path.is_file()).then_some(path)
    })
}

pub(crate) fn collect_windows_zcode_registrations() -> Vec<WindowsZcodeRegistration> {
    collect_windows_desktop_registrations("ZCode.exe", windows_display_name_matches_zcode)
}

pub(crate) fn scan_windows_uninstall_entries() -> Vec<WindowsUninstallEntry> {
    let mut entries = Vec::new();
    for root in CURRENT_VERSION_ROOTS {
        let Some(uninstall) = RegistryKey::open(root.hive, &format!(r"{}\Uninstall", root.prefix)) else { continue };
        for subkey in uninstall.subkeys() {
            let Some(entry) = RegistryKey::open(root.hive, &format!(r"{}\Uninstall\{subkey}", root.prefix)) else { continue };
            let Some(display_name) = entry.string("DisplayName") else { continue };
            entries.push(WindowsUninstallEntry {
                display_name,
                install_location: entry.string("InstallLocation"),
                display_icon: entry.string("DisplayIcon"),
                uninstall_string: entry.string("UninstallString"),
            });
        }
    }
    entries
}

pub(crate) fn collect_windows_desktop_registrations(executable: &str, matches_name: fn(&str) -> bool) -> Vec<WindowsZcodeRegistration> {
    let mut regs = Vec::new();
    for root in CURRENT_VERSION_ROOTS {
        if let Some(path) = RegistryKey::open(root.hive, &format!(r"{}\App Paths\{executable}", root.prefix)).and_then(|k| k.string("")) {
            regs.push(WindowsZcodeRegistration { kind: "executable", value: path });
        }
    }
    let uninstall = active_discovery_context()
        .map(|ctx| ctx.windows_uninstall_entries())
        .unwrap_or_else(|| Arc::new(scan_windows_uninstall_entries()));
    for entry in uninstall.iter().filter(|e| matches_name(&e.display_name)) {
        for (kind, val) in [
            ("directory", &entry.install_location), ("icon", &entry.display_icon), ("uninstaller", &entry.uninstall_string),
        ] {
            if let Some(v) = val { regs.push(WindowsZcodeRegistration { kind, value: v.clone() }); }
        }
    }
    regs
}

pub(crate) fn windows_display_name_matches_zcode(name: &str) -> bool {
    name.strip_prefix("ZCode").is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '(']))
}

pub(crate) fn parse_windows_zcode_registration(kind: &str, value: &str) -> Option<PathBuf> {
    parse_windows_desktop_registration(kind, value, "ZCode.exe")
}

fn extract_windows_registration_path<'a>(kind: &str, value: &'a str) -> Option<&'a str> {
    let value = value.trim();
    if let Some(quoted) = value.strip_prefix('"') {
        quoted.split_once('"').map(|(p, _)| p)
    } else if kind == "uninstaller" {
        let end = value.to_ascii_lowercase().match_indices(".exe").find_map(|(i, ext)| {
            let e = i + ext.len();
            (value[e..].is_empty() || value[e..].starts_with(char::is_whitespace)).then_some(e)
        })?;
        Some(&value[..end])
    } else if kind == "icon" {
        Some(value.rsplit_once(',').filter(|(_, i)| i.trim().parse::<i32>().is_ok()).map_or(value, |(p, _)| p.trim()))
    } else {
        Some(value)
    }
}

pub(crate) fn parse_windows_desktop_registration(kind: &str, value: &str, executable_name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(extract_windows_registration_path(kind, value)?);
    if !path.is_absolute() { return None; }
    let exe = match kind {
        "executable" => path,
        "directory" => path.join(executable_name),
        "icon" | "uninstaller" => path.parent()?.join(executable_name),
        _ => return None,
    };
    (exe.file_name()?.to_str()?.eq_ignore_ascii_case(executable_name) && exe.is_file()).then_some(exe)
}

pub(crate) fn find_windows_registered_zcode_executable() -> Option<PathBuf> {
    collect_windows_zcode_registrations().into_iter().find_map(|r| parse_windows_zcode_registration(r.kind, &r.value))
}

#[cfg(not(test))]
pub(crate) fn find_windows_registered_workbuddy_executable() -> Option<PathBuf> {
    ["WorkBuddyAI.exe", "WorkBuddy.exe"].into_iter().find_map(|exe| {
        collect_windows_desktop_registrations(exe, |name| {
            ["WorkBuddyAI", "WorkBuddy AI", "WorkBuddy"].iter()
                .any(|p| name.strip_prefix(p).is_some_and(|r| r.is_empty() || r.starts_with([' ', '('])))
        }).into_iter().find_map(|r| parse_windows_desktop_registration(r.kind, &r.value, exe))
    })
}

pub(crate) fn find_windows_registered_claude_desktop_executable() -> Option<PathBuf> {
    collect_windows_desktop_registrations("Claude.exe", windows_display_name_matches_claude_desktop)
        .into_iter().find_map(|r| {
            let raw = extract_windows_registration_path(r.kind, &r.value).map(PathBuf::from).filter(|p| p.is_absolute());
            let dir = match r.kind {
                "directory" => raw,
                "icon" | "uninstaller" => raw.and_then(|p| p.parent().map(Path::to_path_buf)),
                _ => None,
            };
            dir.filter(|d| d.is_dir()).and_then(|d| find_windows_squirrel_claude_executable(&d))
                .or_else(|| parse_windows_desktop_registration(r.kind, &r.value, "Claude.exe"))
        })
}

pub(crate) fn read_windows_executable_version(path: &Path) -> Option<String> {
    let wide = to_wide(&path_to_string(path));
    let mut handle = 0;
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle) };
    if size == 0 { return None; }
    let mut buf = vec![0_u8; size as usize];
    if unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr().cast()) } == 0 { return None; }
    read_version_string(&buf, r"\StringFileInfo\040904B0\ProductVersion")
        .or_else(|| read_version_string(&buf, r"\StringFileInfo\000004B0\ProductVersion"))
        .or_else(|| version_translations(&buf)?.into_iter().find_map(|(lang, cp)| {
            read_version_string(&buf, &format!(r"\StringFileInfo\{lang:04X}{cp:04X}\ProductVersion"))
        }))
        .and_then(|v| normalize_detected_agent_version(&v))
}

fn ver_query_u16<'a>(buf: &'a [u8], path: &str) -> Option<&'a [u16]> {
    let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
    let query = to_wide(path);
    let found = unsafe { VerQueryValueW(buf.as_ptr().cast(), query.as_ptr(), &mut ptr, &mut len) };
    if found == 0 || ptr.is_null() || len == 0 { return None; }
    Some(unsafe { std::slice::from_raw_parts(ptr.cast::<u16>(), len as usize) })
}

fn read_version_string(buf: &[u8], path: &str) -> Option<String> {
    let val = from_wide(ver_query_u16(buf, path)?);
    (!val.is_empty()).then_some(val)
}

fn version_translations(buf: &[u8]) -> Option<Vec<(u16, u16)>> {
    let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
    let query = to_wide(r"\VarFileInfo\Translation");
    let found = unsafe { VerQueryValueW(buf.as_ptr().cast(), query.as_ptr(), &mut ptr, &mut len) };
    if found == 0 || ptr.is_null() || len < 4 { return None; }
    let units = unsafe { std::slice::from_raw_parts(ptr.cast::<u16>(), (len as usize) / 2) };
    Some(units.chunks_exact(2).map(|c| (c[0], c[1])).collect())
}

fn family_name_from_full_name(full_name: &str) -> Option<String> {
    let pkg = full_name.split('_').next().map(str::trim).filter(|s| !s.is_empty())?;
    let pub_id = full_name.rsplit('_').next().map(str::trim).filter(|s| !s.is_empty())?;
    (pub_id != pkg).then(|| format!("{pkg}_{pub_id}"))
}

fn compare_dotted_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let parse = |v: &str| v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (l, r) = (parse(left), parse(right));
    (0..l.len().max(r.len()))
        .find_map(|i| {
            let ord = l.get(i).copied().unwrap_or(0).cmp(&r.get(i).copied().unwrap_or(0));
            (ord != std::cmp::Ordering::Equal).then_some(ord)
        })
        .unwrap_or(std::cmp::Ordering::Equal)
}

pub(crate) fn scan_windows_appx_packages() -> Vec<WindowsAppxPackage> {
    let Some(key) = RegistryKey::open(HKEY_CURRENT_USER, APPX_PACKAGES) else { return Vec::new() };
    let mut pkgs = Vec::new();
    for full_name in key.subkeys() {
        let Some(family_name) = family_name_from_full_name(&full_name) else { continue };
        let Some(pkg) = RegistryKey::open(HKEY_CURRENT_USER, &format!("{APPX_PACKAGES}\\{full_name}")) else { continue };
        let Some(install_location) = pkg.string("PackageRootFolder").or_else(|| pkg.string("InstallLocation"))
            .map(PathBuf::from).filter(|p| p.is_absolute()) else { continue };
        let version = full_name.split('_').nth(1).map(str::trim).filter(|v| !v.is_empty()).unwrap_or_default().to_string();
        pkgs.push(WindowsAppxPackage { version, full_name, family_name, install_location });
    }
    pkgs
}

fn package_matches_prefixes(full_name: &str, prefixes: &[&str]) -> bool {
    let lower_full = full_name.to_ascii_lowercase();
    let lower_fam = family_name_from_full_name(full_name).map(|f| f.to_ascii_lowercase());
    prefixes.iter().any(|p| {
        let lp = p.to_ascii_lowercase();
        let pu = format!("{lp}_");
        lower_full == lp || lower_full.starts_with(&pu)
            || lower_fam.as_deref().is_some_and(|f| f == lp || f.starts_with(&pu))
    })
}

pub(crate) fn find_windows_appx_packages(prefixes: &[&str]) -> Vec<WindowsAppxPackage> {
    let all = active_discovery_context()
        .map(|ctx| ctx.windows_appx_packages())
        .unwrap_or_else(|| Arc::new(scan_windows_appx_packages()));
    let mut pkgs: Vec<_> = all.iter().filter(|p| package_matches_prefixes(&p.full_name, prefixes)).cloned().collect();
    pkgs.sort_by(|l, r| compare_dotted_versions(&r.version, &l.version));
    pkgs
}

fn xml_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let rest = &tag[tag.find(&needle)? + needle.len()..];
    Some(&rest[..rest.find('"')?])
}

fn find_xml_application_attr(content: &str, attr: &str, match_id: Option<&str>) -> Option<String> {
    let mut search = content;
    while let Some(start) = search.find('<') {
        let rest = &search[start + 1..];
        if rest.starts_with(['/', '!', '?']) { search = rest; continue; }
        let name_end = rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(rest.len());
        let tag_name = &rest[..name_end];
        let local = tag_name.rsplit_once(':').map_or(tag_name, |(_, n)| n);
        if local.eq_ignore_ascii_case("Application") {
            let close = rest.find('>')?;
            let tag = &rest[..close];
            if match_id.is_none_or(|expected| xml_attr(tag, "Id") == Some(expected)) {
                return xml_attr(tag, attr).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
            }
            search = &rest[close..];
            continue;
        }
        search = rest;
    }
    None
}

pub(crate) fn windows_appx_app_id(package: &WindowsAppxPackage) -> Option<String> {
    let app_id = fs::read_to_string(package.install_location.join("AppxManifest.xml")).ok()
        .as_deref().and_then(|c| find_xml_application_attr(c, "Id", None))
        .unwrap_or_else(|| "App".to_string());
    (!app_id.is_empty()).then(|| format!("{}!{app_id}", package.family_name))
}

pub(crate) fn windows_appx_executable(package: &WindowsAppxPackage, application_id: Option<&str>) -> Option<PathBuf> {
    let content = fs::read_to_string(package.install_location.join("AppxManifest.xml")).ok()?;
    let rel = find_xml_application_attr(&content, "Executable", application_id)?;
    let path = package.install_location.join(rel.replace('/', "\\"));
    path.is_file().then_some(path)
}

pub(crate) fn find_windows_appx_app_id(prefixes: &[&str]) -> Option<String> {
    find_windows_appx_packages(prefixes).into_iter().find_map(|p| windows_appx_app_id(&p))
}

pub fn find_windows_claude_app_id() -> Option<String> { find_windows_appx_app_id(CLAUDE_DESKTOP_APPX_PREFIXES) }

pub(crate) fn read_windows_claude_desktop_store_version() -> Option<String> {
    find_windows_appx_packages(CLAUDE_DESKTOP_APPX_PREFIXES).into_iter().find_map(|p| normalize_detected_agent_version(&p.version))
}

pub(crate) fn find_windows_codex_app_id_via_registry() -> Option<String> { find_windows_appx_app_id(CODEX_APPX_PREFIXES) }

pub(crate) fn windows_codex_store_app_id_parts(app_id: &str) -> Option<(&str, &str)> {
    let (fam, app) = app_id.split_once('!')?;
    (!fam.is_empty() && !app.is_empty()).then_some((fam, app))
}

pub(crate) fn find_windows_codex_store_executable(app_id: &str) -> Option<PathBuf> {
    let (fam, app) = windows_codex_store_app_id_parts(app_id)?;
    find_windows_appx_packages(CODEX_APPX_PREFIXES).into_iter()
        .find(|p| p.family_name.eq_ignore_ascii_case(fam))
        .and_then(|p| windows_appx_executable(&p, Some(app)))
}

pub(crate) fn find_windows_registered_codex_app_installation() -> Option<DesktopAppTarget> {
    if let Some(app_id) = find_windows_codex_app_id_via_registry() {
        return Some(DesktopAppTarget::WindowsAppId(app_id));
    }
    for name in ["ChatGPT.exe", "Codex.exe"] {
        if let Some(path) = windows_app_path_executable(name) {
            let lowered = path_to_string(&path).to_ascii_lowercase();
            if name.eq_ignore_ascii_case("Codex.exe")
                && ["\\bin\\", "\\node_modules\\", "\\.vscode\\extensions\\"].iter().any(|m| lowered.contains(m))
            { continue; }
            return Some(DesktopAppTarget::Application(path));
        }
    }
    None
}

pub(crate) fn windows_path_key(path: &Path) -> String {
    path_to_string(path).trim_end_matches(['\\', '/']).replace('/', "\\").to_ascii_lowercase()
}

pub fn windows_process_matches_stop_target(
    process_path: &Path, executable: Option<&Path>, install_root: Option<&Path>, image_names: &[&str],
) -> bool {
    if !image_names.is_empty() {
        let fname = process_path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !image_names.iter().any(|n| fname.eq_ignore_ascii_case(n)) { return false; }
    }
    let pk = windows_path_key(process_path);
    if executable.is_some_and(|e| pk == windows_path_key(e)) { return true; }
    install_root.is_some_and(|r| {
        let rk = windows_path_key(r);
        !rk.is_empty() && (pk == rk || pk.starts_with(&format!("{rk}\\")))
    })
}

pub fn windows_desktop_stop_target(target: &DesktopAppTarget) -> Result<(Option<PathBuf>, Option<PathBuf>), String> {
    match target {
        DesktopAppTarget::Application(path) => Ok((Some(path.clone()), None)),
        DesktopAppTarget::WindowsAppId(app_id) => {
            let fam = app_id.split('!').next().unwrap_or(app_id);
            find_windows_appx_packages(&[fam]).into_iter()
                .find(|p| p.family_name.eq_ignore_ascii_case(fam))
                .map(|p| (None, Some(p.install_location)))
                .ok_or_else(|| "Application package directory was not found".into())
        }
    }
}

pub(crate) fn find_windows_matching_process_ids(
    executable: Option<&Path>, install_root: Option<&Path>, image_names: &[&str],
) -> Vec<u32> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE { return Vec::new(); }
    let mut entry = unsafe { std::mem::zeroed::<PROCESSENTRY32W>() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ids = Vec::new();
    if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
        loop {
            if entry.th32ProcessID != 0 {
                if let Some(path) = process_executable_path(entry.th32ProcessID) {
                    if windows_process_matches_stop_target(&path, executable, install_root, image_names) {
                        ids.push(entry.th32ProcessID);
                    }
                }
            }
            if unsafe { Process32NextW(snapshot, &mut entry) } == 0 { break; }
        }
    }
    unsafe { windows_sys::Win32::Foundation::CloseHandle(snapshot); }
    ids
}

pub fn stop_windows_matching_processes(
    executable: Option<&Path>, install_root: Option<&Path>, image_names: &[&str], label: &str,
) -> Result<(), String> {
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = find_windows_matching_process_ids(executable, install_root, image_names);
        if remaining.is_empty() { return Ok(()); }
        if Instant::now() >= deadline {
            let ids = remaining.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            return Err(format!("{label} did not close completely; remaining process IDs: {ids}"));
        }
        for pid in remaining {
            let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
            if !handle.is_null() {
                unsafe { TerminateProcess(handle, 1); windows_sys::Win32::Foundation::CloseHandle(handle); }
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}
