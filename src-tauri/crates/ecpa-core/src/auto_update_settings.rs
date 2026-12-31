use serde::{Deserialize, Serialize};
use std::{collections::HashSet, env, path::{Path, PathBuf}, sync::Arc};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio_util::sync::CancellationToken;

/// Persisted automatic-update configuration stored inside `config.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AutoUpdateSettings {
    pub enabled: bool,
    #[serde(alias = "update-app")]
    pub update_app: bool,
    #[serde(alias = "update-core")]
    pub update_core: bool,
}

impl AutoUpdateSettings {
    pub fn validate(&self) -> Result<(), String> {
        if self.enabled && !self.update_app && !self.update_core {
            return Err("Select at least one automatic update target".into());
        }
        Ok(())
    }

    pub fn without_unreachable_target(&self) -> Option<Self> {
        (self.enabled && !self.update_app && !self.update_core).then(|| Self { enabled: false, ..self.clone() })
    }

    pub fn includes(&self, target: &str) -> bool {
        self.enabled && if target == "core" { self.update_core } else { self.update_app }
    }
}

pub fn write_auto_update_settings(root: &mut toml_edit::Table, settings: &AutoUpdateSettings) -> Result<(), String> {
    use toml_edit::{value, Item, Table};
    let section = root.entry("auto-update").or_insert(Item::Table(Table::new()));
    if !section.is_table() { *section = Item::Table(Table::new()); }
    let section = section.as_table_mut().ok_or("Automatic update settings could not be written")?;
    for key in [
        "updateApp", "updateCore", "window-enabled", "windowEnabled", "start-time", "startTime",
        "end-time", "endTime", "install-on-startup", "installOnStartup", "idle-enabled", "idleEnabled",
        "idle-minutes", "idleMinutes",
    ] {
        section.remove(key);
    }
    section.insert("enabled", value(settings.enabled));
    section.insert("update-app", value(settings.update_app));
    section.insert("update-core", value(settings.update_core));
    Ok(())
}

const UPDATE_BUSY: &str = "Another update is in progress";

/// The operation guard covers all file access, including cancellation cleanup.
/// The download gate reserves the next operation for a manual request during cleanup.
#[derive(Clone, Default)]
pub struct AutoUpdateOperationLock {
    operation: Arc<Mutex<()>>,
    download: Arc<Mutex<Option<CancellationToken>>>,
}

impl AutoUpdateOperationLock {
    pub fn try_operation(&self) -> Result<OwnedMutexGuard<()>, String> {
        self.try_start(None)
    }

    pub fn try_download(&self, token: CancellationToken) -> Result<OwnedMutexGuard<()>, String> {
        self.try_start(Some(token))
    }

    fn try_start(&self, token: Option<CancellationToken>) -> Result<OwnedMutexGuard<()>, String> {
        let mut download = self.download.try_lock().map_err(|_| UPDATE_BUSY)?;
        let guard = self.operation.clone().try_lock_owned().map_err(|_| UPDATE_BUSY)?;
        *download = token;
        Ok(guard)
    }

    pub async fn manual_operation(&self) -> Result<OwnedMutexGuard<()>, String> {
        let mut download = self.download.lock().await;
        if let Ok(guard) = self.operation.clone().try_lock_owned() {
            *download = None;
            return Ok(guard);
        }
        let token = download.as_ref().ok_or(UPDATE_BUSY)?;
        token.cancel();
        let guard = self.operation.clone().lock_owned().await;
        *download = None;
        Ok(guard)
    }

    /// Called with the operation guard held, before committing an automatic install.
    pub async fn begin_install(&self, token: &CancellationToken) -> Result<(), String> {
        // A manual request may hold the gate until this download has exited.
        tokio::select! {
            biased;
            _ = token.cancelled() => Err("Automatic update canceled".into()),
            mut download = self.download.lock() => {
                *download = None;
                Ok(())
            }
        }
    }
}

pub fn is_semver_newer(current: &str, candidate: &str) -> bool {
    let parse = |v: &str| semver::Version::parse(v.trim().trim_start_matches('v')).ok();
    parse(current).zip(parse(candidate)).is_some_and(|(cur, cand)| cand.cmp_precedence(&cur).is_gt())
}

pub const IN_PLACE_UPDATE_FINALIZE_ENV: &str = "ECPA_PORTABLE_UPDATE_FINALIZE";

pub const WEB_UPDATE_CACHE_DIR: &str = "automatic-web-updates";

pub fn web_update_cache_root() -> Result<PathBuf, String> {
    let data_dir = crate::core_runtime::core_base_dir()?.canonicalize().map_err(|e| e.to_string())?;
    Ok(data_dir.join(WEB_UPDATE_CACHE_DIR))
}

fn is_valid_update_file(path: &Path, filename: &str, allow_web_cache: bool) -> bool {
    let Some(parent) = path.parent() else { return false };
    path.file_name().and_then(|v| v.to_str()) == Some(filename)
        && !path.components().any(|part| part == std::path::Component::ParentDir)
        && (parent.starts_with(env::temp_dir())
            || (allow_web_cache && web_update_cache_root().is_ok_and(|root| parent.parent() == Some(root.as_path()))))
        && parent.file_name().and_then(|v| v.to_str()).is_some_and(|v| v.starts_with("EasyCLIProxyAPI-update-"))
}

pub fn is_valid_in_place_update_descriptor_path(path: &Path) -> bool {
    is_valid_update_file(path, "update-descriptor.json", true)
}

pub fn in_place_update_finalize_argument() -> Option<PathBuf> {
    let path = PathBuf::from(env::var_os(IN_PLACE_UPDATE_FINALIZE_ENV).filter(|v| !v.is_empty())?);
    (is_valid_in_place_update_descriptor_path(&path) && path.is_file()).then_some(path)
}

pub fn portable_update_ack_argument() -> Option<PathBuf> {
    let mut args = env::args_os();
    while let Some(arg) = args.next() {
        if arg == "--portable-update-ack" {
            let path = PathBuf::from(args.next()?);
            return is_valid_update_file(&path, "update-started.ack", false).then_some(path);
        }
    }
    None
}

pub fn configured_gitcode_gui_repository() -> Option<&'static str> {
    configured_gitcode_repository(crate::build_info().gitcode_gui_repository)
}

pub fn configured_gitcode_core_repository() -> Option<&'static str> {
    configured_gitcode_repository(crate::build_info().gitcode_core_repository)
}

pub fn configured_gitcode_repository(repository: Option<&'static str>) -> Option<&'static str> {
    let repository = repository?.trim();
    let mut parts = repository.split('/');
    let valid = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    match (parts.next(), parts.next(), parts.next()) {
        (Some(o), Some(r), None) if valid(o) && valid(r) => Some(repository),
        _ => None,
    }
}

pub fn validate_release_tag(tag: &str) -> Result<(), String> {
    semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).map(|_| ()).map_err(|e| format!("invalid release tag {tag}: {e}"))
}

pub fn gitcode_release_attachment_url(repository: &str, tag: &str, filename: &str) -> String {
    format!("https://api.gitcode.com/api/v5/repos/{repository}/releases/{tag}/attach_files/{filename}/download")
}

fn https_host_redirect_policy(allowed: &'static [&'static str], custom: HashSet<String>) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        let u = attempt.url();
        let trusted = u.host_str().is_some_and(|h| allowed.contains(&h) || custom.contains(h));
        if u.scheme() == "https" && u.port().is_none() && u.username().is_empty() && u.password().is_none() && trusted {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

pub fn release_https_redirect_policy_with_mirrors(custom_mirrors: &[String]) -> reqwest::redirect::Policy {
    const ALLOWED: &[&str] = &[
        "github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com",
        "api.gitcode.com", "gitcode.com", "file-cdn.gitcode.com", "gh-proxy.com", "ghfast.top",
    ];
    let custom = custom_mirrors.iter().filter_map(|v| reqwest::Url::parse(v).ok()).filter_map(|u| u.host_str().map(str::to_string)).collect();
    https_host_redirect_policy(ALLOWED, custom)
}

pub fn github_https_redirect_policy() -> reqwest::redirect::Policy {
    const ALLOWED: &[&str] = &["github.com", "raw.githubusercontent.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];
    https_host_redirect_policy(ALLOWED, HashSet::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistent_update_descriptors_must_be_directly_under_the_cache() {
        let root = web_update_cache_root().unwrap();
        let work = root.join("EasyCLIProxyAPI-update-1.2.3-42");
        assert!(is_valid_in_place_update_descriptor_path(&work.join("update-descriptor.json")));
        assert!(!is_valid_in_place_update_descriptor_path(&work.join("other.json")));
        assert!(!is_valid_in_place_update_descriptor_path(&root.join("unrelated/update-descriptor.json")));
        assert!(!is_valid_in_place_update_descriptor_path(&root.join("../EasyCLIProxyAPI-update-42/update-descriptor.json")));
    }

    #[test]
    fn in_place_update_descriptor_path_validation_enforces_temp_bounds() {
        let tmp = env::temp_dir();
        for (path, expected) in [
            (tmp.join("EasyCLIProxyAPI-update-1.2.3-42").join("update-descriptor.json"), true),
            (tmp.join("EasyCLIProxyAPI-update-1.2.3-42").join("other.json"), false),
            (tmp.join("other-update-dir").join("update-descriptor.json"), false),
            (PathBuf::from("/opt/ecpa/EasyCLIProxyAPI-update-1.2.3/update-descriptor.json"), false),
        ] {
            assert_eq!(is_valid_in_place_update_descriptor_path(&path), expected, "{path:?}");
        }
    }
}
