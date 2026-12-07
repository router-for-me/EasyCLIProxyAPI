pub mod agent_skills;
pub mod desktop_theme;
pub mod mcp_servers;

use ecpa_core::write_bytes_atomically;
use serde_json::{Map, Value};
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn home_directory() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

pub(crate) fn read_openclaw_config(path: &Path) -> Result<Map<String, Value>, String> {
    if !path.exists() { return Ok(Map::new()); }
    let content = fs::read_to_string(path).map_err(|e| format!("Failed to read OpenClaw config file: {e}"))?;
    let trimmed = content.trim();
    if trimmed.is_empty() { return Ok(Map::new()); }
    match serde_json::from_str::<Value>(trimmed).or_else(|_| json5::from_str(trimmed))
        .map_err(|e| format!("Corrupt OpenClaw configuration file: {e}"))?
    {
        Value::Object(map) => Ok(map),
        _ => Err("Corrupt OpenClaw configuration file: root must be an object".into()),
    }
}

pub(crate) fn write_openclaw_config(path: &Path, root: &Map<String, Value>) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(root).map_err(|e| format!("Failed to serialize OpenClaw configuration: {e}"))?;
    write_bytes_atomically(path, &bytes)
}

pub(crate) fn validate_openclaw_entry_name<'a>(name: &'a str, kind: &str) -> Result<&'a str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() { return Err(format!("{kind} name cannot be empty")); }
    if trimmed == "__proto__" { return Err(format!("{kind} name cannot be '__proto__'")); }
    Ok(trimmed)
}

pub(crate) fn slugify(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    if slug.ends_with('-') { slug.pop(); }
    slug
}

pub(crate) fn deduplicate_with(base: &str, mut exists: impl FnMut(&str) -> bool) -> String {
    if !exists(base) { return base.to_string(); }
    (2usize..).map(|n| format!("{base}-{n}")).find(|cand| !exists(cand)).unwrap()
}

pub(crate) fn cmp_ignore_case(a: &str, b: &str) -> Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

#[cfg(test)]
pub(crate) static TEST_HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    pub(crate) struct TempDir(pub(crate) PathBuf);

    impl TempDir {
        pub(crate) fn new(name: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "cpa_tools_test_{name}_{}_{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        pub(crate) fn path(&self) -> &Path { &self.0 }
    }

    impl Drop for TempDir {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    pub(crate) struct TempHomeGuard {
        dir: TempDir,
        prev_home: Option<std::ffi::OsString>,
        prev_userprofile: Option<std::ffi::OsString>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl TempHomeGuard {
        pub(crate) fn new(name: &str) -> Self {
            let lock = crate::TEST_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir = TempDir::new(name);
            let (prev_home, prev_userprofile) = (std::env::var_os("HOME"), std::env::var_os("USERPROFILE"));
            std::env::set_var("HOME", dir.path());
            std::env::set_var("USERPROFILE", dir.path());
            Self { dir, prev_home, prev_userprofile, _lock: lock }
        }
        pub(crate) fn home(&self) -> &Path { self.dir.path() }
    }

    impl Drop for TempHomeGuard {
        fn drop(&mut self) {
            for (k, v) in [("HOME", &self.prev_home), ("USERPROFILE", &self.prev_userprofile)] {
                match v { Some(val) => std::env::set_var(k, val), None => std::env::remove_var(k) }
            }
        }
    }
}
