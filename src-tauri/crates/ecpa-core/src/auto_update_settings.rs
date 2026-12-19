use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    env,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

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

/// Shared mutual-exclusion lock coordinating manual core installs and automatic updates.
#[derive(Clone, Default)]
pub struct AutoUpdateOperationLock { operation: Arc<tokio::sync::Mutex<()>> }

impl AutoUpdateOperationLock {
    pub fn try_operation(&self) -> Result<tokio::sync::OwnedMutexGuard<()>, String> {
        self.operation.clone().try_lock_owned().map_err(|_| "Another update is in progress".into())
    }
}

pub fn is_semver_newer(current: &str, candidate: &str) -> bool {
    let parse = |v: &str| semver::Version::parse(v.trim().trim_start_matches('v')).ok();
    parse(current).zip(parse(candidate)).is_some_and(|(cur, cand)| cand.cmp_precedence(&cur).is_gt())
}

pub const IN_PLACE_UPDATE_FINALIZE_ENV: &str = "ECPA_PORTABLE_UPDATE_FINALIZE";

fn is_valid_update_temp_file_in(path: &Path, filename: &str, temp_dir: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(temp_dir) else {
        return false;
    };
    let mut components = rel.components();
    let (Some(Component::Normal(dir)), Some(Component::Normal(file)), None) =
        (components.next(), components.next(), components.next())
    else {
        return false;
    };
    file.to_str() == Some(filename)
        && dir
            .to_str()
            .is_some_and(|v| v.starts_with("EasyCLIProxyAPI-update-"))
}

fn is_valid_update_temp_file(path: &Path, filename: &str) -> bool {
    is_valid_update_temp_file_in(path, filename, &env::temp_dir())
}

pub fn is_valid_in_place_update_descriptor_path(path: &Path) -> bool {
    is_valid_update_temp_file(path, "update-descriptor.json")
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
            return is_valid_update_temp_file(&path, "update-started.ack").then_some(path);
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

const MAX_HTTPS_REDIRECTS: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RedirectDecision {
    Follow,
    Stop,
    TooManyRedirects,
}

fn evaluate_https_redirect(
    url: &reqwest::Url,
    previous_count: usize,
    allowed: &[&str],
    custom: &HashSet<String>,
) -> RedirectDecision {
    if previous_count >= MAX_HTTPS_REDIRECTS {
        return RedirectDecision::TooManyRedirects;
    }
    let trusted = url
        .host_str()
        .is_some_and(|h| allowed.contains(&h) || custom.contains(h));
    if url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && trusted
    {
        RedirectDecision::Follow
    } else {
        RedirectDecision::Stop
    }
}

fn https_host_redirect_policy(
    allowed: &'static [&'static str],
    custom: HashSet<String>,
) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        match evaluate_https_redirect(attempt.url(), attempt.previous().len(), allowed, &custom) {
            RedirectDecision::Follow => attempt.follow(),
            RedirectDecision::Stop => attempt.stop(),
            RedirectDecision::TooManyRedirects => attempt.error("too many redirects"),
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
    fn in_place_update_descriptor_path_validation_enforces_temp_bounds() {
        let tmp = env::temp_dir();
        for (path, expected) in [
            (
                tmp.join("EasyCLIProxyAPI-update-1.2.3-42")
                    .join("update-descriptor.json"),
                true,
            ),
            (
                tmp.join("EasyCLIProxyAPI-update-1.2.3-42")
                    .join("other.json"),
                false,
            ),
            (
                tmp.join("other-update-dir").join("update-descriptor.json"),
                false,
            ),
            (
                PathBuf::from("/opt/ecpa/EasyCLIProxyAPI-update-1.2.3/update-descriptor.json"),
                false,
            ),
            (
                tmp.join("..")
                    .join("etc")
                    .join("EasyCLIProxyAPI-update-1.2.3")
                    .join("update-descriptor.json"),
                false,
            ),
            (
                tmp.join("nested")
                    .join("EasyCLIProxyAPI-update-1.2.3")
                    .join("update-descriptor.json"),
                false,
            ),
            (
                tmp.join("EasyCLIProxyAPI-update-1.2.3")
                    .join("sub")
                    .join("..")
                    .join("update-descriptor.json"),
                false,
            ),
        ] {
            assert_eq!(
                is_valid_in_place_update_descriptor_path(&path),
                expected,
                "{path:?}"
            );
        }
    }

    #[test]
    fn https_redirect_policy_bounds_hops_and_checks_hosts() {
        let allowed = &["github.com", "objects.githubusercontent.com"];
        let custom = HashSet::from(["mirror.example.com".to_string()]);
        let allowed_url = reqwest::Url::parse("https://github.com/org/repo/releases").unwrap();
        let custom_url = reqwest::Url::parse("https://mirror.example.com/archive.zip").unwrap();
        let http_url = reqwest::Url::parse("http://github.com/org/repo").unwrap();
        let untrusted_url = reqwest::Url::parse("https://evil.example.com/payload").unwrap();

        assert_eq!(
            evaluate_https_redirect(&allowed_url, 0, allowed, &custom),
            RedirectDecision::Follow
        );
        assert_eq!(
            evaluate_https_redirect(&custom_url, MAX_HTTPS_REDIRECTS - 1, allowed, &custom),
            RedirectDecision::Follow
        );
        assert_eq!(
            evaluate_https_redirect(&allowed_url, MAX_HTTPS_REDIRECTS, allowed, &custom),
            RedirectDecision::TooManyRedirects
        );
        assert_eq!(
            evaluate_https_redirect(&http_url, 0, allowed, &custom),
            RedirectDecision::Stop
        );
        assert_eq!(
            evaluate_https_redirect(&untrusted_url, 0, allowed, &custom),
            RedirectDecision::Stop
        );
    }
}
