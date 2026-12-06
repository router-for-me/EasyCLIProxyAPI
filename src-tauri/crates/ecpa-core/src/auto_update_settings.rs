use serde::{Deserialize, Serialize};
use std::{collections::HashSet, env, path::PathBuf, sync::Arc};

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

    /// Disarms a selection that can never approve anything: updating is on but
    /// no target is chosen, so `includes()` is false everywhere.
    pub fn without_unreachable_target(&self) -> Option<Self> {
        if !self.enabled || self.update_app || self.update_core {
            return None;
        }
        Some(Self {
            enabled: false,
            ..self.clone()
        })
    }

    pub fn includes(&self, target: &str) -> bool {
        self.enabled
            && if target == "core" {
                self.update_core
            } else {
                self.update_app
            }
    }
}

pub fn write_auto_update_settings(
    root: &mut toml_edit::Table,
    settings: &AutoUpdateSettings,
) -> Result<(), String> {
    use toml_edit::{value, Item, Table};
    let section = root
        .entry("auto-update")
        .or_insert(Item::Table(Table::new()));
    if !section.is_table() {
        *section = Item::Table(Table::new());
    }
    let section = match section.as_table_mut() {
        Some(section) => section,
        None => {
            *section = Item::Table(Table::new());
            section
                .as_table_mut()
                .ok_or("Automatic update settings could not be written")?
        }
    };
    for key in [
        "updateApp",
        "updateCore",
        "window-enabled",
        "windowEnabled",
        "start-time",
        "startTime",
        "end-time",
        "endTime",
        "install-on-startup",
        "installOnStartup",
        "idle-enabled",
        "idleEnabled",
        "idle-minutes",
        "idleMinutes",
    ] {
        section.remove(key);
    }
    section.insert("enabled", value(settings.enabled));
    section.insert("update-app", value(settings.update_app));
    section.insert("update-core", value(settings.update_core));
    Ok(())
}

/// Shared mutual-exclusion lock coordinating manual core installs and automatic
/// app/core updates across `ecpa-core` and `ecpa-updater`.
#[derive(Clone, Default)]
pub struct AutoUpdateOperationLock {
    operation: Arc<tokio::sync::Mutex<()>>,
}

impl AutoUpdateOperationLock {
    pub fn try_operation(&self) -> Result<tokio::sync::OwnedMutexGuard<()>, String> {
        self.operation
            .clone()
            .try_lock_owned()
            .map_err(|_| "Another update is in progress".into())
    }
}

pub fn is_semver_newer(current: &str, candidate: &str) -> bool {
    let parse = |version: &str| semver::Version::parse(version.trim().trim_start_matches('v')).ok();
    match (parse(current), parse(candidate)) {
        (Some(current), Some(candidate)) => candidate.cmp_precedence(&current).is_gt(),
        _ => false,
    }
}

pub const IN_PLACE_UPDATE_FINALIZE_ENV: &str = "ECPA_PORTABLE_UPDATE_FINALIZE";

pub fn is_valid_in_place_update_descriptor_path(path: &std::path::Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let valid_name =
        path.file_name().and_then(|value| value.to_str()) == Some("update-descriptor.json");
    let valid_parent = parent.starts_with(env::temp_dir())
        && parent
            .file_name()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.starts_with("EasyCLIProxyAPI-update-"));
    valid_name && valid_parent
}

pub fn in_place_update_finalize_argument() -> Option<PathBuf> {
    let raw = env::var_os(IN_PLACE_UPDATE_FINALIZE_ENV)?;
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    (is_valid_in_place_update_descriptor_path(&path) && path.is_file()).then_some(path)
}

pub fn portable_update_ack_argument() -> Option<PathBuf> {
    let mut args = env::args_os();
    while let Some(argument) = args.next() {
        if argument == "--portable-update-ack" {
            let path = PathBuf::from(args.next()?);
            let parent = path.parent()?;
            let valid_name =
                path.file_name().and_then(|value| value.to_str()) == Some("update-started.ack");
            let valid_parent = parent.starts_with(env::temp_dir())
                && parent
                    .file_name()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value.starts_with("EasyCLIProxyAPI-update-"));
            return (valid_name && valid_parent).then_some(path);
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

pub fn configured_gitcode_repository(
    repository: Option<&'static str>,
) -> Option<&'static str> {
    let repository = repository?.trim();
    let mut parts = repository.split('/');
    let valid_part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    };
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(repo), None) if valid_part(owner) && valid_part(repo) => {
            Some(repository)
        }
        _ => None,
    }
}

pub fn validate_release_tag(tag: &str) -> Result<(), String> {
    semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .map(|_| ())
        .map_err(|error| format!("invalid release tag {tag}: {error}"))
}

pub fn gitcode_release_attachment_url(
    repository: &str,
    tag: &str,
    filename: &str,
) -> String {
    format!(
        "https://api.gitcode.com/api/v5/repos/{repository}/releases/{tag}/attach_files/{filename}/download"
    )
}

pub fn release_https_redirect_policy_with_mirrors(
    custom_mirrors: &[String],
) -> reqwest::redirect::Policy {
    let custom_hosts = custom_mirrors
        .iter()
        .filter_map(|value| reqwest::Url::parse(value).ok())
        .filter_map(|url| url.host_str().map(str::to_string))
        .collect::<HashSet<_>>();
    reqwest::redirect::Policy::custom(move |attempt| {
        let url = attempt.url();
        let trusted_host = matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "objects.githubusercontent.com"
                    | "release-assets.githubusercontent.com"
                    | "api.gitcode.com"
                    | "gitcode.com"
                    | "file-cdn.gitcode.com"
                    | "gh-proxy.com"
                    | "ghfast.top"
            )
        ) || url
            .host_str()
            .is_some_and(|host| custom_hosts.contains(host));
        if url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && trusted_host
        {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

pub fn github_https_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let url = attempt.url();
        let trusted_host = matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "raw.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "release-assets.githubusercontent.com"
            )
        );
        if url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && trusted_host
        {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_place_update_descriptor_path_validation_enforces_temp_bounds() {
        let valid = env::temp_dir()
            .join("EasyCLIProxyAPI-update-1.2.3-42")
            .join("update-descriptor.json");
        assert!(is_valid_in_place_update_descriptor_path(&valid));

        let wrong_file = env::temp_dir()
            .join("EasyCLIProxyAPI-update-1.2.3-42")
            .join("other.json");
        assert!(!is_valid_in_place_update_descriptor_path(&wrong_file));

        let wrong_dir = env::temp_dir()
            .join("other-update-dir")
            .join("update-descriptor.json");
        assert!(!is_valid_in_place_update_descriptor_path(&wrong_dir));

        let outside_temp = PathBuf::from("/opt/ecpa/EasyCLIProxyAPI-update-1.2.3/update-descriptor.json");
        assert!(!is_valid_in_place_update_descriptor_path(&outside_temp));
    }
}
