//! Server-side filesystem browsing for the headless WebUI path picker.

use serde::{Deserialize, Serialize};
use std::{fs, path::{Path, PathBuf}};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseServerPathRequest {
    pub path: Option<String>,
    #[serde(default)]
    pub directories_only: bool,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub show_hidden: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPathEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseServerPathResult {
    pub current_path: String,
    pub parent_path: Option<String>,
    pub entries: Vec<ServerPathEntry>,
    pub roots: Vec<String>,
}

const MAX_BROWSE_ENTRIES: usize = 500;

fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") { return format!(r"\\{rest}"); }
    else if let Some(rest) = raw.strip_prefix(r"\\?\") { return rest.to_string(); }
    raw.into_owned()
}

fn push_unique_root(roots: &mut Vec<String>, value: String) {
    #[cfg(windows)]
    let exists = roots.iter().any(|r| r.eq_ignore_ascii_case(&value));
    #[cfg(not(windows))]
    let exists = roots.iter().any(|r| r == &value);
    if !exists { roots.push(value); }
}

fn default_roots() -> Vec<String> {
    let mut roots = Vec::new();
    for dir in [crate::runtime::resolve_home_dir(), crate::core_runtime::core_base_dir()].into_iter().flatten() {
        push_unique_root(&mut roots, dir.to_string_lossy().into_owned());
    }
    #[cfg(unix)]
    for p in ["/", "/etc", "/opt", "/var"] {
        if Path::new(p).is_dir() { push_unique_root(&mut roots, p.to_string()); }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        // Avoid probing disconnected network/optical drives (`is_dir()` can block for 30s+).
        const DRIVE_FIXED: u32 = 3;
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26u32 {
            if (mask & (1 << i)) == 0 { continue; }
            let drive = format!("{}:\\", (b'A' + i as u8) as char);
            let wide: Vec<u16> = std::ffi::OsStr::new(&drive).encode_wide().chain(Some(0)).collect();
            if unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_FIXED { push_unique_root(&mut roots, drive); }
        }
    }
    roots
}

fn default_start_dir() -> Result<PathBuf, String> {
    crate::runtime::resolve_home_dir().or_else(|_| crate::core_runtime::core_base_dir())
}

fn expand_home_path(path: &str) -> Result<PathBuf, String> {
    match path {
        "~" => crate::runtime::resolve_home_dir(),
        path if path.starts_with("~/") || path.starts_with("~\\") => Ok(crate::runtime::resolve_home_dir()?.join(&path[2..])),
        path => Ok(PathBuf::from(path)),
    }
}

fn expand_start_path(raw: Option<&str>) -> Result<PathBuf, String> {
    let raw = raw.filter(|s| !s.trim().is_empty());
    let mut candidate = match raw {
        None => default_start_dir()?,
        Some(path) => expand_home_path(path)?,
    };
    // Existing entry paths are exact. Retain the pasted-input convenience only
    // when that exact path lookup fails, so a real suffix is never removed.
    if let Some(path) = raw {
        let trimmed = path.trim();
        if trimmed != path && fs::symlink_metadata(&candidate).is_err() {
            candidate = expand_home_path(trimmed)?;
        }
    }
    if candidate.is_dir() { return Ok(candidate); }
    for ancestor in candidate.ancestors().skip(1) {
        if ancestor.is_dir() { return Ok(ancestor.to_path_buf()); }
    }
    default_start_dir()
}

fn extension_matches(path: &Path, normalized_exts: &[String]) -> bool {
    normalized_exts.is_empty()
        || path.extension().and_then(|e| e.to_str())
            .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
            .is_some_and(|e| normalized_exts.iter().any(|allowed| allowed == &e))
}

#[ecpa_macros::ecpa_command]
pub fn browse_server_path(
    path: Option<String>,
    directories_only: Option<bool>,
    extensions: Option<Vec<String>>,
    show_hidden: Option<bool>,
) -> Result<BrowseServerPathResult, String> {
    browse_server_path_inner(BrowseServerPathRequest {
        path,
        directories_only: directories_only.unwrap_or(false),
        extensions: extensions.unwrap_or_default(),
        show_hidden: show_hidden.unwrap_or(true),
    })
}

pub fn browse_server_path_inner(req: BrowseServerPathRequest) -> Result<BrowseServerPathResult, String> {
    let dir = expand_start_path(req.path.as_deref())?;
    let current = fs::canonicalize(&dir).unwrap_or(dir);
    let parent_path = current.parent().filter(|p| *p != current.as_path()).map(display_path);
    let exts: Vec<String> = req.extensions.iter()
        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .collect();
    let read_dir = fs::read_dir(&current)
        .map_err(|error| format!("Failed to list directory {}: {error}", display_path(&current)))?;
    let mut entries: Vec<ServerPathEntry> = read_dir.flatten().filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !req.show_hidden && name.starts_with('.') { return None; }
        let path = entry.path();
        let meta = fs::metadata(&path).ok()?;
        let is_dir = meta.is_dir();
        if (req.directories_only && !is_dir) || (!is_dir && !extension_matches(&path, &exts)) { return None; }
        Some(ServerPathEntry { name, path: display_path(&path), is_dir, size: (!is_dir).then_some(meta.len()) })
    }).collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())).then_with(|| a.name.cmp(&b.name)));
    entries.truncate(MAX_BROWSE_ENTRIES);
    Ok(BrowseServerPathResult { current_path: display_path(&current), parent_path, entries, roots: default_roots() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn assert_trailing_whitespace_directory(suffix: &str) {
        let root = crate::unique_test_temp_path("ecpa-browse-whitespace");
        let ordinary = root.join("workspace");
        let selected = root.join(format!("workspace{suffix}"));
        fs::create_dir_all(&ordinary).unwrap();
        fs::create_dir_all(&selected).unwrap();
        fs::write(ordinary.join("wrong.txt"), "neighbor").unwrap();
        fs::write(selected.join("selected.txt"), "selected").unwrap();
        let expected = display_path(&fs::canonicalize(&selected).unwrap());

        let result = browse_server_path(Some(display_path(&selected)), Some(false), None, None);
        fs::remove_dir_all(&root).unwrap();

        let result = result.unwrap();
        assert_eq!(result.current_path, expected);
        assert_eq!(result.entries.len(), 1);
        assert_eq!(result.entries[0].name, "selected.txt");
    }

    #[test]
    #[cfg(unix)]
    fn browse_server_path_keeps_a_directory_name_ending_in_a_space() {
        assert_trailing_whitespace_directory(" ");
    }

    #[test]
    #[cfg(unix)]
    fn browse_server_path_keeps_a_directory_name_ending_in_a_tab() {
        assert_trailing_whitespace_directory("\t");
    }

    #[test]
    #[cfg(unix)]
    fn browse_server_path_falls_back_to_an_ancestor_with_trailing_whitespace() {
        let root = crate::unique_test_temp_path("ecpa-browse-whitespace-ancestor");
        let selected = root.join("workspace ");
        fs::create_dir_all(&selected).unwrap();
        let expected = selected.clone();
        let result = expand_start_path(selected.join("missing.txt").to_str());
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(result.unwrap(), expected);
    }

    #[test]
    fn browse_server_path_keeps_blank_input_as_the_default_directory() {
        assert_eq!(expand_start_path(Some(" \t ")).unwrap(), default_start_dir().unwrap());
    }

    #[test]
    fn browse_server_path_accepts_pasted_padding_when_no_exact_path_exists() {
        let root = crate::unique_test_temp_path("ecpa-browse-pasted-path");
        fs::create_dir_all(&root).unwrap();
        let padded = format!(" \t{}\t ", root.display());
        let result = expand_start_path(Some(&padded));
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(result.unwrap(), root);
    }

    #[test]
    fn browse_server_path_lists_directories_before_files_and_filters_extensions() {
        let root = crate::unique_test_temp_path("ecpa-browse-test");
        fs::create_dir_all(root.join("sub_dir")).unwrap();
        fs::write(root.join("cert.pem"), "pem").unwrap();
        fs::write(root.join("notes.txt"), "txt").unwrap();
        let s = root.to_string_lossy().into_owned();

        let all = browse_server_path(Some(s.clone()), Some(false), Some(vec!["pem".into()]), Some(true)).unwrap();
        assert!(!all.current_path.starts_with(r"\\?\") && all.entries.len() == 2);
        assert_eq!((all.entries[0].is_dir, all.entries[0].name.as_str()), (true, "sub_dir"));
        assert_eq!((all.entries[1].is_dir, all.entries[1].name.as_str()), (false, "cert.pem"));

        let dirs = browse_server_path(Some(s), Some(true), Some(vec![]), Some(true)).unwrap();
        assert_eq!((dirs.entries.len(), dirs.entries[0].name.as_str()), (1, "sub_dir"));
        let _ = fs::remove_dir_all(&root);
    }
}
