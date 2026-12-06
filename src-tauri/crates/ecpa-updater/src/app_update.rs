use super::app_version_series::{
    is_preview_package, preview_display_coordinate, preview_stamp, preview_version_stamp,
    AppVersionBaselines, AppVersionSeries,
};
use super::*;
use ecpa_core::fetch_agent_models_basic as fetch_agent_models;

pub(crate) const PORTABLE_UPDATE_HELPER_ACK_FILE: &str = "update-helper-started.ack";
const PORTABLE_UPDATE_HELPER_START_TIMEOUT: Duration = Duration::from_secs(10);
/// Internal marker for the rolling `preview` channel before it is resolved to
/// a concrete `preview-<stamp>` release tag.
pub(crate) const PREVIEW_CHANNEL_MARKER: &str = "preview";

#[derive(Serialize, Deserialize)]
struct UpdateRuntimeAck {
    schema_version: u32,
    version: String,
    gui_pid: u32,
    /// Present when the new process was expected to run a kernel at startup.
    core: Option<UpdateRuntimeCore>,
}

#[derive(Serialize, Deserialize)]
struct UpdateRuntimeCore {
    pid: u32,
    model_count: usize,
}

#[cfg(any(windows, target_os = "linux", target_os = "macos", all(unix, test)))]
pub(crate) fn wait_for_update_runtime_ack(
    child: &mut Child,
    ack_path: &Path,
    version: &str,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        // A stale receipt must never accept a process that has already exited.
        if child
            .try_wait()
            .map_err(|error| error.to_string())?
            .is_some()
        {
            return Err("New application exited before runtime acceptance".to_string());
        }
        if let Ok(bytes) = fs::read(ack_path) {
            if let Ok(ack) = serde_json::from_slice::<UpdateRuntimeAck>(&bytes) {
                if ack.schema_version == 1
                    && normalize_version(&ack.version) == normalize_version(version)
                    && ack.gui_pid == child.id()
                    && ack.core.as_ref().is_none_or(|core| core.pid > 0)
                {
                    return Ok(());
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("Timed out waiting for the updated application to accept its runtime".to_string());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn probe_updated_core_runtime(
    process_state: &CoreProcessState,
    config: &GuiConfigFile,
) -> Result<(u32, usize), String> {
    let probe = || {
        let status = current_core_status(Some(process_state), Some(config.port))?;
        if !status.ready {
            return Err("Updated kernel is not ready".to_string());
        }
        let core_pid = status.process_id.ok_or("Updated kernel PID is missing")?;
        let binary = status
            .binary_path
            .ok_or("Updated kernel executable is missing")?;
        if !process_executable_path(core_pid)
            .is_some_and(|path| executable_paths_match(Path::new(&binary), &path))
        {
            return Err("Updated kernel process identity changed".to_string());
        }
        let models = crate::runtime::async_runtime::block_on(fetch_agent_models(
            config.port,
            effective_agent_api_key(config),
        ))?;
        if !is_process_alive(core_pid) {
            return Err("Updated kernel exited during acceptance".to_string());
        }
        Ok((core_pid, models.len()))
    };
    // The listener can open before routes and credentials finish loading.
    retry_core_operation(6, Duration::from_millis(500), probe)
}

/// Publishes the update acceptance receipt once the new process is usable.
/// When a kernel was expected to run, it must be ready (running with its
/// management port open), be the configured executable and answer the model
/// list with the GUI key. An empty model list is accepted: a fresh setup has
/// no credentials yet.
pub(crate) fn acknowledge_update_runtime(
    ack_path: &Path,
    process_state: &CoreProcessState,
    config: &GuiConfigFile,
    core_expected: bool,
) -> Result<(), String> {
    acknowledge_update_runtime_with_probe(ack_path, core_expected, || {
        probe_updated_core_runtime(process_state, config)
    })
}

pub fn acknowledge_update_runtime_with_probe(
    ack_path: &Path,
    core_expected: bool,
    probe: impl FnOnce() -> Result<(u32, usize), String>,
) -> Result<(), String> {
    let core = if core_expected {
        let (pid, model_count) = probe()?;
        if pid == 0 {
            return Err("Updated kernel readiness probe returned no process".to_string());
        }
        Some(UpdateRuntimeCore { pid, model_count })
    } else {
        None
    };
    let ack = UpdateRuntimeAck {
        schema_version: 1,
        version: crate::app_version().to_string(),
        gui_pid: std::process::id(),
        core,
    };
    let bytes = serde_json::to_vec(&ack).map_err(|error| error.to_string())?;
    // Readers tolerate partial data, but publish only a complete receipt.
    let temporary = ack_path.with_extension("pending");
    fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
    fs::rename(&temporary, ack_path).map_err(|error| error.to_string())
}

pub(crate) fn deserialize_release_notes<'de, D>(
    deserializer: D,
) -> Result<HashMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    // Untagged legacy text and invalid entries cannot identify a translation.
    // Treat them as unavailable instead of failing the entire version check.
    let mut notes = HashMap::new();
    if let Some(translations) = value.as_object() {
        for locale in ["zh-CN", "zh-TW", "en", "ja", "ru", "pt-BR"] {
            if let Some(text) = translations.get(locale).and_then(|value| value.as_str()) {
                if !text.trim().is_empty() {
                    notes.insert(locale.to_string(), text.to_string());
                }
            }
        }
    }
    Ok(notes)
}

pub(crate) fn skipped_release_notes(
    history: &serde_json::Value,
    current_version: &str,
    target_version: &str,
) -> Vec<SkippedReleaseNotes> {
    let (Ok(current), Ok(target), Some(history)) = (
        semver::Version::parse(current_version.trim_start_matches('v')),
        semver::Version::parse(target_version.trim_start_matches('v')),
        history.as_object(),
    ) else {
        return Vec::new();
    };
    if !target.pre.is_empty() {
        return Vec::new();
    }
    let mut entries = history
        .iter()
        .filter_map(|(version, notes)| {
            let version = semver::Version::parse(version).ok()?;
            if !version.pre.is_empty()
                || !version.build.is_empty()
                || !version.cmp_precedence(&current).is_gt()
                || !version.cmp_precedence(&target).is_lt()
            {
                return None;
            }
            let notes = deserialize_release_notes(notes).ok()?;
            (!notes.is_empty()).then_some((version, notes))
        })
        .collect::<Vec<_>>();
    entries.sort_unstable_by(|(left, _), (right, _)| right.cmp(left));
    entries
        .into_iter()
        .map(|(version, release_notes)| SkippedReleaseNotes {
            version: version.to_string(),
            release_notes,
        })
        .collect()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_version_source_settings(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<VersionSourceSettings, String> {
    let config = gui_config_state.snapshot()?;
    Ok(version_source_settings(&config))
}

fn version_source_settings(config: &GuiConfigFile) -> VersionSourceSettings {
    VersionSourceSettings {
        source: config.selected_download_candidate().key(),
        gitcode_available: gitcode_version_source_available(),
        custom_mirrors: config.custom_download_mirrors.clone(),
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_download_source(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    source: String,
) -> Result<VersionSourceSettings, String> {
    let candidate = if let Some(url) = source.strip_prefix("custom:") {
        VersionDownloadCandidate::custom(&normalize_custom_download_mirror_url(url)?)
    } else {
        VersionDownloadCandidate::builtin(
            VersionDownloadSource::from_str(&source)
                .filter(|source| *source != VersionDownloadSource::Custom)
                .ok_or_else(|| "Unsupported download source".to_string())?,
        )
    };
    if candidate.source == VersionDownloadSource::Gitcode && !gitcode_version_source_available() {
        return Err("This build does not include complete GitCode application and kernel mirror sources".to_string());
    }
    let config = gui_config_state.set_download_candidate(candidate)?;
    Ok(version_source_settings(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn add_custom_download_mirror(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    url: String,
) -> Result<VersionSourceSettings, String> {
    let url = normalize_custom_download_mirror_url(&url)?;
    let config = gui_config_state.update(|config| {
        if !config.custom_download_mirrors.contains(&url) {
            if config.custom_download_mirrors.len() >= 12 {
                return Err("You can add up to 12 custom mirrors".to_string());
            }
            config.custom_download_mirrors.push(url.clone());
        }
        config.download_source = VersionDownloadSource::Custom;
        config.active_custom_download_mirror = url.clone();
        config.prefer_gitcode_downloads = false;
        Ok(())
    })?;
    Ok(version_source_settings(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn remove_custom_download_mirror(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    url: String,
) -> Result<VersionSourceSettings, String> {
    let url = normalize_custom_download_mirror_url(&url)?;
    let config = gui_config_state.update(|config| {
        config.custom_download_mirrors.retain(|item| item != &url);
        if config.download_source == VersionDownloadSource::Custom
            && config.active_custom_download_mirror == url
        {
            config.download_source = VersionDownloadSource::Github;
            config.active_custom_download_mirror.clear();
        }
        Ok(())
    })?;
    Ok(version_source_settings(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_prefer_gitcode_downloads(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    enabled: bool,
) -> Result<VersionSourceSettings, String> {
    let source = if enabled {
        VersionDownloadSource::Gitcode
    } else {
        VersionDownloadSource::Github
    };
    if enabled && !gitcode_version_source_available() {
        return Err("This build does not include complete GitCode application and kernel mirror sources".to_string());
    }
    let config = gui_config_state.set_download_source(source)?;
    Ok(version_source_settings(&config))
}

pub(crate) fn gitcode_version_source_available() -> bool {
    configured_gitcode_gui_repository().is_some() && configured_gitcode_core_repository().is_some()
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_external_url(app: crate::runtime::AppHandle, url: String) -> Result<(), String> {
    open_external_url_inner(&app, &url)
}

pub(crate) fn local_app_version_baselines() -> AppVersionBaselines {
    let info = crate::build_info();
    let family = info.release_family;
    let stable = info.stable_series_version;
    let preview = info.preview_series_version;
    let marker = if family.is_none() {
        read_local_portable_app_manifest().filter(|manifest| {
            manifest.schema_version == 1
                && matches!(
                    manifest.application.as_str(),
                    "EasyCLIProxyAPI" | "EasyCLIProxyAPI-web"
                )
                && portable_update_target().is_some_and(|(_, arch)| manifest.arch == arch)
                && Some(manifest.platform.as_str()) == portable_update_platform_key()
        })
    } else {
        None
    };
    AppVersionBaselines::from_local(
        family,
        stable,
        preview,
        info.app_version,
        marker.as_ref().map(|manifest| manifest.version.as_str()),
    )
}

fn apply_webui_version_baseline(
    app: &crate::runtime::AppHandle,
    baselines: &mut AppVersionBaselines,
) {
    let app_version = crate::app_version();
    if app.capabilities().mode == "webui"
        && baselines.stable.is_none()
        && baselines.installed_series != Some(AppVersionSeries::Preview)
        && AppVersionSeries::Stable.accepts(app_version)
    {
        baselines.stable = Some(normalize_version(app_version));
        if baselines.installed_series.is_none() {
            baselines.installed_series = Some(AppVersionSeries::Stable);
        }
    }
}

fn apply_host_update_capabilities(app: &crate::runtime::AppHandle, info: &mut AppUpdateInfo) {
    if !app.capabilities().can_self_update {
        info.auto_update_supported = false;
        info.install_available = false;
        info.preserve_core_supported = false;
        info.download_url = None;
        info.download_file_name = None;
        info.unsupported_reason = Some(
            "In-app self-update is disabled in headless WebUI mode; update the ecpa-web binary or container image instead".to_string(),
        );
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_app_version_baselines(app: crate::runtime::AppHandle) -> AppVersionBaselines {
    let mut baselines = local_app_version_baselines();
    apply_webui_version_baseline(&app, &mut baselines);
    baselines
}

pub(crate) fn validate_app_release_series(
    series: AppVersionSeries,
    requested_preview_tag: Option<&str>,
    latest_version: &str,
    release_tag: &str,
) -> Result<(), String> {
    let matches_request = match requested_preview_tag {
        Some(tag) if series == AppVersionSeries::Preview && tag == release_tag => {
            if let Some(stamp) = tag.strip_prefix("preview-").and_then(preview_stamp) {
                Some(stamp) == preview_version_stamp(latest_version)
            } else {
                is_preview_package(latest_version)
            }
        }
        None if series == AppVersionSeries::Stable => {
            series.accepts(latest_version)
                && normalize_version(release_tag) == normalize_version(latest_version)
        }
        _ => false,
    };
    if matches_request {
        Ok(())
    } else {
        Err(
            "The release manifest does not match the selected application version series or tag"
                .into(),
        )
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct AppUpdateAvailability {
    pub(crate) comparison_newer: bool,
    pub(crate) update_available: bool,
    pub(crate) install_available: bool,
}

pub(crate) fn app_update_availability(
    channel: &str,
    baselines: &AppVersionBaselines,
    package_version: &str,
    candidate: &str,
) -> AppUpdateAvailability {
    let series = AppVersionSeries::for_channel(channel);
    let is_pinned = channel.starts_with("preview-");
    if !series.accepts(candidate) && !(is_pinned && is_preview_package(candidate)) {
        return AppUpdateAvailability::default();
    }
    let comparison_newer = baselines
        .get(series)
        .is_some_and(|current| series.newer(current, candidate));
    let same_family = baselines.installed_series == Some(series);
    let already_running =
        same_family && normalize_version(package_version) == normalize_version(candidate);
    let update_available = same_family && comparison_newer && !already_running && !is_pinned;
    // A reference is not an installed package. Exact pins and explicit family
    // changes remain manual even when their comparator says "newer".
    let switching_family = baselines.installed_series.is_some() && !same_family;
    let install_available = !already_running && (update_available || switching_family || is_pinned);
    AppUpdateAvailability {
        comparison_newer,
        update_available,
        install_available,
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn check_app_update(
    app: crate::runtime::AppHandle,
    state: crate::runtime::State<'_, AppUpdateState>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<AppUpdateInfo, String> {
    let config = gui_config_state.snapshot()?;
    let (mut info, _) =
        resolve_app_update_for_variant(&config, AppUpdateVariant::from_app(&app)).await?;
    apply_host_update_capabilities(&app, &mut info);
    state.set_available(AppUpdateTask {
        phase: if info.update_available {
            "available".to_string()
        } else {
            "idle".to_string()
        },
        target_version: info.update_available.then(|| info.latest_version.clone()),
        total_bytes: info.download_size_bytes,
        ..AppUpdateTask::default()
    });
    Ok(info)
}

// A view selection overrides the release lookup on an owned snapshot only.
pub(crate) fn app_display_config(mut config: GuiConfigFile, series: &str) -> Result<GuiConfigFile, String> {
    if !matches!(series, "stable" | "preview") {
        return Err("Unsupported application version display series".into());
    }
    config.update_channel = series.to_string();
    Ok(config)
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn check_app_version_display(
    app: crate::runtime::AppHandle,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    series: String,
) -> Result<AppUpdateInfo, String> {
    let config = app_display_config(gui_config_state.snapshot()?, &series)?;
    let (mut info, _) =
        resolve_app_update_for_variant(&config, AppUpdateVariant::from_app(&app)).await?;
    apply_host_update_capabilities(&app, &mut info);
    Ok(info)
}

#[allow(dead_code)]
pub(crate) async fn resolve_app_update(
    config: &GuiConfigFile,
) -> Result<(AppUpdateInfo, Option<PendingAppUpdate>), String> {
    resolve_app_update_for_variant(config, AppUpdateVariant::Desktop).await
}

pub(crate) async fn resolve_app_update_for_variant(
    config: &GuiConfigFile,
    variant: AppUpdateVariant,
) -> Result<(AppUpdateInfo, Option<PendingAppUpdate>), String> {
    let _detection_guard = VERSION_SOURCE_DETECTION_LOCK.lock().await;
    let proxy_url = config.proxy_url.clone();
    let client = build_http_client_with_proxy(
        reqwest::Client::builder()
            .redirect(release_https_redirect_policy_with_mirrors(
                &config.custom_download_mirrors,
            ))
            .connect_timeout(Duration::from_secs(8))
            .read_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(20)),
        &proxy_url,
        "Failed to create version check client",
    )?;
    let requested_source = config.selected_download_candidate();
    let package_version = crate::app_version();
    let update_channel = normalize_update_channel(&config.update_channel);
    let mut channel_tag = update_channel_tag(&update_channel);
    validate_version_download_source(
        &requested_source,
        configured_gitcode_gui_repository().is_some() && channel_tag.is_none(),
    )?;
    if channel_tag.as_deref() == Some(PREVIEW_CHANNEL_MARKER) {
        let github_token = if requested_source.source == VersionDownloadSource::Github {
            gui_github_token(config).await
        } else {
            None
        };
        // Resolve the rolling preview channel to the newest timestamped release.
        // Never fall back to a fixed tag: a preview build must not be silently
        // offered the stable release, and a deleted rolling tag would otherwise
        // turn every update check into a 404.
        match fetch_latest_preview_tag(&client, github_token.as_deref(), &requested_source).await {
            Some(tag) => channel_tag = Some(tag),
            None => {
                return Err(format!(
                    "No preview release could be resolved from {}. Check the selected source and try again.",
                    requested_source.display_name(),
                ))
            }
        }
    }
    let series = AppVersionSeries::for_channel(&update_channel);
    let (manifest, resolved_source) =
        fetch_portable_update_manifest(&client, requested_source.clone(), channel_tag.as_deref())
            .await?;
    let latest_version = normalize_version(&manifest.version);
    let release_tag = manifest
        .release_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    validate_app_release_series(series, channel_tag.as_deref(), &latest_version, release_tag)?;
    let mut baselines = local_app_version_baselines();
    if variant == AppUpdateVariant::WebUi
        && baselines.stable.is_none()
        && baselines.installed_series != Some(AppVersionSeries::Preview)
        && AppVersionSeries::Stable.accepts(package_version)
    {
        baselines.stable = Some(normalize_version(package_version));
        if baselines.installed_series.is_none() {
            baselines.installed_series = Some(AppVersionSeries::Stable);
        }
    }
    let current_version = baselines.get(series).map(str::to_string);
    let AppUpdateAvailability {
        comparison_newer,
        update_available,
        install_available,
    } = app_update_availability(
        &update_channel,
        &baselines,
        package_version,
        &latest_version,
    );
    let is_test_env = is_test_or_prerelease_version(package_version)
        || read_local_portable_app_manifest().is_some_and(|manifest| {
            normalize_version(&manifest.version) != normalize_version(package_version)
        });
    let is_preview = series == AppVersionSeries::Preview;
    let format_build_date = |date: chrono::DateTime<chrono::Utc>| date.to_rfc3339();
    let (current_build_at, latest_build_at) = if is_preview {
        (
            current_version
                .as_deref()
                .and_then(preview_stamp)
                .map(format_build_date),
            preview_version_stamp(&latest_version).map(format_build_date),
        )
    } else {
        (None, None)
    };
    let target = portable_update_target();
    let asset = match variant {
        AppUpdateVariant::Desktop => {
            let asset_catalog = manifest.full_assets.as_ref().unwrap_or(&manifest.assets);
            target.and_then(|(key, _)| asset_catalog.get(key)).cloned()
        }
        AppUpdateVariant::WebUi => manifest
            .web_assets
            .as_ref()
            .and_then(|catalog| target.and_then(|(key, _)| catalog.get(key)).cloned()),
    };
    let download_url = asset
        .as_ref()
        .map(|value| portable_update_download_url(value, &resolved_source))
        .transpose()?;
    let download_file_name = download_url
        .as_deref()
        .and_then(portable_update_asset_file_name);
    let download_size_bytes = asset.as_ref().map(|value| value.size_bytes);
    let mut manifest_error = None;
    let portable_support = target.map(|(_, arch)| {
        match validate_local_portable_app_manifest_for_variant(arch, variant) {
            Ok(supported) => supported || (variant == AppUpdateVariant::Desktop && (is_preview || is_test_env)),
            Err(_) if variant == AppUpdateVariant::Desktop && (is_preview || is_test_env) => true,
            Err(error) => {
                manifest_error = Some(error);
                false
            }
        }
    });
    let auto_update_supported = portable_support == Some(true) && asset.is_some();
    let unsupported_reason = if auto_update_supported {
        None
    } else if let Some(error) = manifest_error {
        Some(error)
    } else if portable_support != Some(true) {
        Some(match variant {
            AppUpdateVariant::Desktop => "This application is not a portable version that supports automatic upgrades. Manually download the first supported version".to_string(),
            AppUpdateVariant::WebUi => "In-app self-update requires a writable EasyCLIProxyAPI-web portable installation; update the binary or container image instead".to_string(),
        })
    } else {
        Some(
            "The update manifest does not include the current platform or architecture".to_string(),
        )
    };

    let pending = if install_available && auto_update_supported {
        let (_, arch) = target.expect("portable target checked above");
        Some(PendingAppUpdate {
            version: latest_version.clone(),
            asset: asset.expect("portable asset checked above"),
            arch: arch.to_string(),
            variant,
        })
    } else {
        None
    };
    let skipped_release_notes = current_version
        .as_deref()
        .filter(|_| update_available && !is_preview)
        .map(|current| {
            skipped_release_notes(&manifest.release_notes_history, current, &latest_version)
        })
        .unwrap_or_default();
    let latest_series_version = match series {
        AppVersionSeries::Stable => Some(latest_version.clone()),
        AppVersionSeries::Preview => preview_display_coordinate(&latest_version),
    };
    let info = AppUpdateInfo {
        current_version,
        latest_series_version,
        latest_version,
        installed_series: baselines.installed_series,
        comparison_newer,
        update_available,
        install_available,
        release_url: manifest.release_url,
        release_notes: manifest.release_notes,
        skipped_release_notes,
        published_at: manifest.published_at,
        current_build_at,
        latest_build_at,
        auto_update_supported,
        preserve_core_supported: cfg!(any(windows, target_os = "macos")),
        download_url,
        download_file_name,
        download_size_bytes,
        unsupported_reason,
        update_channel: update_channel.clone(),
    };
    Ok((info, pending))
}

pub(crate) async fn fetch_portable_update_manifest(
    client: &reqwest::Client,
    source: VersionDownloadCandidate,
    channel_tag: Option<&str>,
) -> Result<(PortableUpdateManifest, VersionDownloadCandidate), String> {
    let gitcode_repository = configured_gitcode_gui_repository();
    validate_version_download_source(
        &source,
        gitcode_repository.is_some() && channel_tag.is_none(),
    )?;
    let result = match source.source {
        VersionDownloadSource::Gitcode => {
            fetch_portable_update_manifest_from_gitcode(
                client,
                gitcode_repository.expect("GitCode candidate requires a configured repository"),
            )
            .await
        }
        VersionDownloadSource::Github
        | VersionDownloadSource::GhProxy
        | VersionDownloadSource::GhFast
        | VersionDownloadSource::Custom => {
            let url = match channel_tag {
                Some(tag) => version_source_url(&source, &preview_manifest_url(tag)),
                None => version_source_url(&source, APP_UPDATE_MANIFEST_URL),
            };
            fetch_portable_update_manifest_url(client, &url).await
        }
    };
    result
        .map(|manifest| (manifest, source.clone()))
        .map_err(|error| {
            format!(
                "{} application version check failed: {error}",
                source.display_name()
            )
        })
}

pub(crate) async fn fetch_portable_update_manifest_from_gitcode(
    client: &reqwest::Client,
    repository: &str,
) -> Result<PortableUpdateManifest, String> {
    let release_url = format!("https://api.gitcode.com/api/v5/repos/{repository}/releases/latest");
    let release = app_update_metadata_request(client, &release_url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, app_user_agent())
        .send()
        .await
        .map_err(|error| format!("query GitCode latest release: {}", update_request_error(error)))?
        .error_for_status()
        .map_err(|error| format!("read GitCode latest release: {}", update_request_error(error)))?
        .json::<GitcodeRelease>()
        .await
        .map_err(|error| format!("parse GitCode latest release: {}", update_request_error(error)))?;
    validate_release_tag(&release.tag_name)?;
    let manifest_url =
        gitcode_release_attachment_url(repository, &release.tag_name, APP_UPDATE_MANIFEST_NAME);
    fetch_portable_update_manifest_url(client, &manifest_url).await
}

pub(crate) async fn fetch_portable_update_manifest_url(
    client: &reqwest::Client,
    url: &str,
) -> Result<PortableUpdateManifest, String> {
    let manifest = app_update_metadata_request(client, url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, app_user_agent())
        .send()
        .await
        .map_err(|error| format!("request update manifest: {}", update_request_error(error)))?
        .error_for_status()
        .map_err(|error| format!("read update manifest: {}", update_request_error(error)))?
        .json::<PortableUpdateManifest>()
        .await
        .map_err(|error| format!("parse update manifest: {}", update_request_error(error)))?;
    validate_portable_update_manifest(&manifest)?;
    Ok(manifest)
}

fn app_update_metadata_request(client: &reqwest::Client, url: &str) -> reqwest::RequestBuilder {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string();
    client
        .get(url)
        .query(&[("_", nonce)])
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .header(reqwest::header::PRAGMA, "no-cache")
}

/// Reads the configured GitHub token the same way the plugin store does, so a
/// panel update check does not spend the 60 anonymous requests per hour.
async fn gui_github_token(
    config: &GuiConfigFile,
) -> Option<String> {
    let response = management_http_client()
        .ok()?
        .get(management_endpoint(config, "config/server").ok()?)
        .header("Authorization", management_authorization(config).ok()?)
        .send()
        .await
        .ok()?;
    let settings = read_plugin_github_settings(response).await.ok()?;
    plugin_github_token(&settings, std::env::var("GITHUB_TOKEN").ok())
}

pub(crate) fn validate_portable_update_manifest(
    manifest: &PortableUpdateManifest,
) -> Result<(), String> {
    validate_portable_update_manifest_for_repository(manifest, configured_gitcode_gui_repository())
}

pub(crate) fn validate_portable_update_manifest_for_repository(
    manifest: &PortableUpdateManifest,
    repository: Option<&str>,
) -> Result<(), String> {
    if manifest.schema_version != 1 {
        return Err(format!(
            "Unsupported application update manifest version: {}",
            manifest.schema_version
        ));
    }
    semver::Version::parse(manifest.version.trim().trim_start_matches('v'))
        .map_err(|error| format!("Invalid application update version: {error}"))?;
    chrono::DateTime::parse_from_rfc3339(manifest.published_at.trim())
        .map_err(|error| format!("Invalid application update release date: {error}"))?;
    let release_url = reqwest::Url::parse(&manifest.release_url)
        .map_err(|_| "Invalid application update release URL".to_string())?;
    if release_url.scheme() != "https"
        || release_url.host_str() != Some("github.com")
        || release_url.port().is_some()
        || !release_url.username().is_empty()
        || release_url.password().is_some()
        || release_url.query().is_some()
        || release_url.fragment().is_some()
    {
        return Err("Untrusted application update release URL".to_string());
    }
    let release_tag = release_url
        .path()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();
    if !(release_tag.starts_with('v') || release_tag.starts_with("preview-")) {
        return Err("Untrusted application update release URL".to_string());
    }
    let (platform, display_platform, suffix) = portable_update_asset_platform()?;
    validate_portable_update_asset_catalog(
        &manifest.assets,
        manifest,
        platform,
        display_platform,
        suffix,
        AppUpdateVariant::Desktop.package_prefix(),
        platform == "windows",
        repository,
    )?;
    if let Some(full_assets) = &manifest.full_assets {
        validate_portable_update_asset_catalog(
            full_assets,
            manifest,
            platform,
            display_platform,
            suffix,
            AppUpdateVariant::Desktop.package_prefix(),
            false,
            repository,
        )?;
    }
    if let Some(web_assets) = &manifest.web_assets {
        let web_suffix = if platform == "windows" { "zip" } else { "tar.gz" };
        validate_portable_update_asset_catalog(
            web_assets,
            manifest,
            platform,
            display_platform,
            web_suffix,
            AppUpdateVariant::WebUi.package_prefix(),
            false,
            repository,
        )?;
    }
    Ok(())
}

pub(crate) fn portable_update_asset_platform(
) -> Result<(&'static str, &'static str, &'static str), String> {
    match portable_update_platform_key() {
        Some("windows") => Ok(("windows", "Windows", "zip")),
        Some("linux") => Ok(("linux", "Linux", "tar.gz")),
        Some("darwin") => Ok(("darwin", "Darwin", "dmg")),
        _ => Err("The current platform does not support in-app automatic upgrades".to_string()),
    }
}

fn validate_portable_update_asset_catalog(
    assets: &std::collections::HashMap<String, PortableUpdateAsset>,
    manifest: &PortableUpdateManifest,
    platform: &str,
    display_platform: &str,
    suffix: &str,
    package_prefix: &str,
    allow_windows_legacy: bool,
    repository: Option<&str>,
) -> Result<(), String> {
    if assets.is_empty() {
        return Err(format!(
            "The application update manifest has no {display_platform} assets"
        ));
    }
    let version = manifest.version.trim().trim_start_matches('v');
    let url_tag = manifest
        .release_url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();
    let tag = if url_tag.is_empty() {
        format!("v{version}")
    } else {
        url_tag
    };
    for (key, asset) in assets {
        let arch = key
            .strip_prefix(platform)
            .and_then(|suffix| suffix.strip_prefix('-'))
            .filter(|arch| matches!(*arch, "amd64" | "aarch64"))
            .ok_or_else(|| format!("Unexpected application update asset key: {key}"))?;
        validate_portable_update_asset(asset)?;
        let full_package_name =
            format!("{package_prefix}-v{version}-{display_platform}-{arch}.{suffix}");
        let full_package_url = format!("{APP_RELEASE_DOWNLOAD_PREFIX}{tag}/{full_package_name}");
        let legacy_package_name = format!("EasyCLIProxyAPI-update-v{version}-Windows-{arch}.zip");
        let legacy_package_url =
            format!("{APP_RELEASE_DOWNLOAD_PREFIX}{tag}/{legacy_package_name}");
        let is_expected = asset.url == full_package_url
            || (allow_windows_legacy && asset.url == legacy_package_url);
        if !is_expected {
            return Err(format!("Application update asset name does not match {key}"));
        }
        let mut expected_filenames = vec![full_package_name.as_str()];
        if allow_windows_legacy {
            expected_filenames.push(legacy_package_name.as_str());
        }
        validate_portable_update_asset_fallbacks_for_repository(
            asset,
            &tag,
            &expected_filenames,
            repository,
        )?;
    }
    Ok(())
}

pub(crate) fn portable_update_asset_file_name(url: &str) -> Option<String> {
    if let Ok(parsed) = reqwest::Url::parse(url) {
        if let Some(segments) = parsed.path_segments() {
            if let Some(name) = segments.rev().find(|segment| !segment.is_empty()) {
                return Some(name.to_string());
            }
        }
    }
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

pub(crate) fn validate_portable_update_asset(asset: &PortableUpdateAsset) -> Result<(), String> {
    let url = reqwest::Url::parse(&asset.url).map_err(|_| "Invalid application update download URL".to_string())?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !asset.url.starts_with(APP_RELEASE_DOWNLOAD_PREFIX)
    {
        return Err("Untrusted application update download URL".to_string());
    }
    if asset.size_bytes == 0 || asset.size_bytes > 512 * 1024 * 1024 {
        return Err("Invalid application update package size".to_string());
    }
    let digest = asset.sha256.trim().to_ascii_lowercase();
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Invalid application update SHA-256".to_string());
    }
    Ok(())
}

pub(crate) fn validate_portable_update_asset_fallbacks_for_repository(
    asset: &PortableUpdateAsset,
    tag: &str,
    expected_filenames: &[&str],
    repository: Option<&str>,
) -> Result<(), String> {
    if asset.fallback_urls.is_empty() {
        return Ok(());
    }
    let Some(repository) = repository else {
        return Ok(());
    };
    if asset.fallback_urls.len() != 1 {
        return Err("Software update assets may define only one fallback URL".to_string());
    }
    let fallback = &asset.fallback_urls[0];
    let trusted = expected_filenames
        .iter()
        .any(|filename| fallback == &gitcode_release_attachment_url(repository, tag, filename));
    if !trusted {
        return Err("Software update fallback URL is not trusted".to_string());
    }
    Ok(())
}

pub(crate) fn portable_update_target() -> Option<(&'static str, &'static str)> {
    let platform = portable_update_platform_key()?;
    let arch = match env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "aarch64",
        _ => return None,
    };
    match (platform, arch) {
        ("windows", "amd64") => Some(("windows-amd64", "amd64")),
        ("windows", "aarch64") => Some(("windows-aarch64", "aarch64")),
        ("linux", "amd64") => Some(("linux-amd64", "amd64")),
        ("linux", "aarch64") => Some(("linux-aarch64", "aarch64")),
        ("darwin", "amd64") => Some(("darwin-amd64", "amd64")),
        ("darwin", "aarch64") => Some(("darwin-aarch64", "aarch64")),
        _ => None,
    }
}

/// Returns the newest `preview-<stamp>` release tag from the GitHub releases list.
async fn fetch_latest_preview_tag(
    client: &reqwest::Client,
    token: Option<&str>,
    source: &VersionDownloadCandidate,
) -> Option<String> {
    if let Some(tag) = fetch_preview_tags_from_api(client, token, source).await {
        return Some(tag);
    }
    fetch_preview_tags_from_atom(client, source).await
}

async fn fetch_preview_tags_from_api(
    client: &reqwest::Client,
    token: Option<&str>,
    source: &VersionDownloadCandidate,
) -> Option<String> {
    let mut request = client
        .get(version_source_url(source, GUI_RELEASES_API_URL))
        .header(reqwest::header::USER_AGENT, "EasyCLIProxyAPI")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json");
    // Credentials belong to GitHub and must never be sent to a mirror.
    if let Some(token) = token.filter(|_| source.source == VersionDownloadSource::Github) {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let releases = response.json::<Vec<serde_json::Value>>().await.ok()?;
    let tags: Vec<String> = releases
        .iter()
        .filter_map(|release| release.get("tag_name")?.as_str().map(str::to_string))
        .collect();
    select_latest_preview_tag(&tags)
}

/// The REST API is rate limited to 60 requests an hour for anonymous callers, so
/// a failed or throttled lookup must not be reported as "no preview exists".
/// The Atom feed carries the same tags without that quota.
async fn fetch_preview_tags_from_atom(
    client: &reqwest::Client,
    source: &VersionDownloadCandidate,
) -> Option<String> {
    let response = client
        .get(version_source_url(source, GUI_RELEASES_ATOM_URL))
        .header(reqwest::header::USER_AGENT, "EasyCLIProxyAPI")
        .header(
            reqwest::header::ACCEPT,
            "application/atom+xml,application/xml,text/xml",
        )
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    let tags: Vec<String> = body
        .split("<entry>")
        .skip(1)
        .filter_map(|entry| {
            let entry = entry.split_once("</entry>")?.0;
            let path = entry.split_once("/releases/tag/")?.1;
            let tag = path
                .split(['"', '<', '?', '#'])
                .next()
                .unwrap_or_default()
                .trim_matches('/');
            (!tag.is_empty()).then(|| tag.to_string())
        })
        .collect();
    select_latest_preview_tag(&tags)
}

/// Picks the newest time-stamped preview tag, ignoring every other tag shape.
pub(crate) fn select_latest_preview_tag(tags: &[String]) -> Option<String> {
    tags.iter()
        .filter_map(|tag| {
            tag.strip_prefix("preview-")
                .and_then(preview_stamp)
                .map(|key| (key, tag))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, tag)| tag.clone())
}

/// Maps a configured update channel to the git tag carrying its manifest.
/// `stable` uses `releases/latest` and therefore has no tag.
pub(crate) fn update_channel_tag(channel: &str) -> Option<String> {
    let channel = channel.trim();
    if channel.eq_ignore_ascii_case("preview") {
        return Some(PREVIEW_CHANNEL_MARKER.to_string());
    }
    let lower = channel.to_ascii_lowercase();
    let rest = lower.strip_prefix("preview-")?.trim();
    if rest.is_empty()
        || rest.len() > 64
        || !rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
    {
        return None;
    }
    Some(format!("preview-{rest}"))
}

pub(crate) fn normalize_update_channel(channel: &str) -> String {
    let channel = channel.trim();
    if channel.is_empty() || channel.eq_ignore_ascii_case("stable") {
        return "stable".to_string();
    }
    match update_channel_tag(channel) {
        Some(tag) if tag == PREVIEW_CHANNEL_MARKER => "preview".to_string(),
        Some(tag) => tag,
        None => "stable".to_string(),
    }
}

fn preview_manifest_url(tag: &str) -> String {
    format!(
        "https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/{tag}/{}",
        APP_UPDATE_MANIFEST_FILE
    )
}

pub(crate) fn portable_update_platform_key() -> Option<&'static str> {
    match env::consts::OS {
        "windows" => Some("windows"),
        "linux" => Some("linux"),
        "macos" => Some("darwin"),
        _ => None,
    }
}

pub(crate) fn local_portable_app_manifest_path() -> Result<PathBuf, String> {
    let executable_dir = executable_dir()?;
    #[cfg(target_os = "macos")]
    if let Some(resources_dir) = macos_app_resources_dir(&executable_dir) {
        return Ok(resources_dir.join(PORTABLE_APP_MANIFEST_FILE));
    }
    Ok(executable_dir.join(PORTABLE_APP_MANIFEST_FILE))
}

pub(crate) fn read_local_portable_app_manifest() -> Option<PortableAppManifest> {
    let path = local_portable_app_manifest_path().ok()?;
    let contents = fs::read_to_string(path).ok()?;
    serde_json::from_str::<PortableAppManifest>(&contents).ok()
}

pub(crate) fn is_test_or_prerelease_version(version: &str) -> bool {
    let trimmed = version.trim().trim_start_matches('v');
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("preview")
        || lower.contains("pr.")
        || lower.contains("-pr")
        || lower.contains("dev")
        || lower.contains("test")
        || lower.contains("alpha")
        || lower.contains("beta")
        || lower.contains("rc")
        || lower.contains("dirty")
        || semver::Version::parse(trimmed)
            .map(|v| !v.pre.is_empty())
            .unwrap_or(false)
}

#[allow(dead_code)]
pub(crate) fn validate_local_portable_app_manifest(expected_arch: &str) -> Result<bool, String> {
    validate_local_portable_app_manifest_for_variant(expected_arch, AppUpdateVariant::Desktop)
}

pub(crate) fn validate_local_portable_app_manifest_for_variant(
    expected_arch: &str,
    variant: AppUpdateVariant,
) -> Result<bool, String> {
    let path = local_portable_app_manifest_path()?;
    if !path.is_file() {
        return Ok(false);
    }
    let contents =
        fs::read_to_string(&path).map_err(|error| format!("Failed to read portable version marker: {error}"))?;
    let manifest = serde_json::from_str::<PortableAppManifest>(&contents)
        .map_err(|error| format!("Failed to parse portable version marker: {error}"))?;
    let binary_version = crate::app_version();
    let version_matches = normalize_version(&manifest.version) == normalize_version(binary_version);
    let is_test_environment = is_test_or_prerelease_version(&manifest.version)
        || is_test_or_prerelease_version(binary_version)
        || !version_matches;
    let executable_matches = if variant == AppUpdateVariant::WebUi {
        env::current_exe()
            .ok()
            .and_then(|exe| exe.file_name().map(|name| name == variant.binary_name()))
            .unwrap_or(false)
    } else {
        true
    };

    let supported = manifest.schema_version == 1
        && manifest.application == variant.application_name()
        && Some(manifest.platform.as_str()) == portable_update_platform_key()
        && manifest.arch == expected_arch
        && manifest.auto_update
        && executable_matches
        && (version_matches || is_test_environment);

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    if supported && variant == AppUpdateVariant::WebUi {
        if let Some(app_dir) = path.parent() {
            preflight_portable_update_directory(app_dir)?;
        }
    }

    Ok(supported)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_app_update_task(state: crate::runtime::State<'_, AppUpdateState>) -> AppUpdateTask {
    let task = state.snapshot();
    if task.automatic { AppUpdateTask::default() } else { task }
}

#[ecpa_macros::ecpa_command]
pub(crate) fn cancel_app_update(state: crate::runtime::State<'_, AppUpdateState>) -> Result<(), String> {
    let task = state.snapshot();
    if !task.running || !task.cancellable {
        return Err("The current application update stage cannot be canceled".to_string());
    }
    state.cancel();
    Ok(())
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn start_app_update(
    app: crate::runtime::AppHandle,
    state: crate::runtime::State<'_, AppUpdateState>,
    preserve_core: Option<bool>,
    expected_channel: String,
    expected_version: String,
) -> Result<(), String> {
    if !app.capabilities().can_self_update {
        return Err(
            "In-app self-update is disabled in headless WebUI mode; update the ecpa-web binary or container image instead".to_string(),
        );
    }
    let preserve_core = preserve_core.unwrap_or(false);
    let update_operation = app.state::<auto_update::AutoUpdateState>().try_operation()?;
    if preserve_core && !cfg!(any(windows, target_os = "macos")) {
        return Err("Updating without restarting the kernel is not supported on this platform".to_string());
    }
    if portable_update_platform_key().is_none() {
        return Err("The current platform does not support in-app automatic upgrades".to_string());
    }
    let token = CancellationToken::new();
    state.start(token.clone())?;
    state.update_task(|task| task.preserve_core = preserve_core);
    let task = state.snapshot();
    let _ = app.emit(APP_UPDATE_PROGRESS_EVENT, task);
    let update_app = app.clone();
    crate::runtime::async_runtime::spawn(async move {
        let _update_operation = update_operation;
        let outcome = async {
            let state = update_app.state::<AppUpdateState>();
            let gui_config_state = update_app.state::<GuiConfigState>();
            // Pin the source for the whole operation, including manifest refresh
            // and archive download, even if settings change while checking.
            let config = gui_config_state.snapshot()?;
            // The confirmation names the explicitly displayed target. Never save
            // that choice as the channel for background updates.
            let config = if matches!(expected_channel.as_str(), "stable" | "preview") {
                app_display_config(config, &expected_channel)?
            } else if normalize_update_channel(&config.update_channel) == expected_channel {
                config
            } else {
                return Err("The selected application update channel changed. Check for updates again".to_string());
            };
            let variant = AppUpdateVariant::from_app(&update_app);
            let pending = refresh_app_update_for_install(state.inner(), &token, async {
                let (info, pending) =
                    resolve_app_update_for_variant(&config, variant).await?;
                if info.latest_version != expected_version {
                    return Err("The application update target changed. Check for updates again".to_string());
                }
                pending.ok_or_else(|| {
                    if info.install_available {
                        info.unsupported_reason
                            .unwrap_or_else(|| "The current version does not support automatic updates".to_string())
                    } else {
                        "No application update is currently available to install. Check for updates again".to_string()
                    }
                })
            })
            .await?;
            let _ = update_app.emit(APP_UPDATE_PROGRESS_EVENT, state.snapshot());
            download_and_stage_portable_app_update(
                &update_app,
                &pending,
                &token,
                &config.proxy_url,
                config.selected_download_candidate(),
                preserve_core,
                None,
            )
            .await
        }
        .await;
        if let Err(error) = outcome {
            let state = update_app.state::<AppUpdateState>();
            let cancelled = token.is_cancelled();
            let task = state.finish(
                if cancelled { "cancelled" } else { "failed" },
                Some(if cancelled {
                    "Application update download canceled".to_string()
                } else {
                    error
                }),
            );
            let _ = update_app.emit(APP_UPDATE_PROGRESS_EVENT, task);
        }
    });
    Ok(())
}

pub(crate) async fn refresh_app_update_for_install<F>(
    state: &AppUpdateState,
    token: &CancellationToken,
    refresh: F,
) -> Result<PendingAppUpdate, String>
where
    F: std::future::Future<Output = Result<PendingAppUpdate, String>>,
{
    let pending = tokio::select! {
        biased;
        _ = token.cancelled() => return Err("Application update download canceled".to_string()),
        result = refresh => result?,
    };
    state.start_download(&pending)?;
    Ok(pending)
}

pub(crate) async fn download_and_stage_portable_app_update(
    app: &crate::runtime::AppHandle,
    pending: &PendingAppUpdate,
    token: &CancellationToken,
    proxy_url: &str,
    download_source: VersionDownloadCandidate,
    preserve_core: bool,
    automatic_config: Option<&GuiConfigFile>,
) -> Result<(), String> {
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (
            app,
            pending,
            token,
            proxy_url,
            download_source,
            preserve_core,
            automatic_config,
        );
        Err("The current platform does not support in-app automatic upgrades".to_string())
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    {
        validate_portable_update_asset(&pending.asset)?;
        let work = portable_update_work_dir(&pending.version);
        fs::create_dir_all(&work).map_err(|error| {
            format!("Failed to create temporary application update directory: {error}")
        })?;
        let archive = work.join(match (env::consts::OS, pending.variant) {
            ("windows", _) => "update.zip",
            ("macos", AppUpdateVariant::Desktop) => "update.dmg",
            _ => "update.tar.gz",
        });
        let result = async {
            download_portable_update_archive(
                app,
                pending,
                token,
                &archive,
                proxy_url,
                &download_source,
            )
            .await?;
            update_app_task(app, |task| {
                task.cancellable = false;
                task.phase = "verifying".into();
                task.message = Some("Verifying application update package".into());
            });
            ensure_portable_update_download(token, &archive, pending)?;
            update_app_task(app, |task| {
                task.phase = "staging".into();
                task.message = Some("Preparing application update".into());
            });
            let current_exe = env::current_exe()
                .map_err(|error| format!("Failed to read current executable path: {error}"))?;
            let descriptor =
                stage_portable_update(&work, &archive, pending, current_exe, preserve_core)?;
            if let Some(config) = automatic_config {
                return auto_update::cache_application(app, &descriptor, config, token);
            }
            launch_prepared_portable_update(app, &descriptor).await
        }
        .await;
        if result.is_err() {
            #[cfg(target_os = "macos")]
            cleanup_macos_update_dmg(&work);
            if !cfg!(target_os = "macos") || !work.join("mount").exists() {
                let _ = fs::remove_dir_all(&work);
            }
        }
        result
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) type UpdateDescriptor = PortableUpdateDescriptor;

#[cfg(target_os = "macos")]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum UpdateDescriptor {
    Portable(PortableUpdateDescriptor),
    Macos(MacosUpdateDescriptor),
}

pub(crate) fn collect_relaunch_args_from<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut result = Vec::new();
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        let value = arg.as_ref();
        if value == "--preserve-core" {
            continue;
        }
        if value == "--portable-update-ack" || value == "--portable-update-helper" {
            let _ = iter.next();
            continue;
        }
        if value.starts_with("--portable-update-ack=")
            || value.starts_with("--portable-update-helper=")
        {
            continue;
        }
        result.push(value.to_string());
    }
    result
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn collect_relaunch_args() -> Vec<String> {
    collect_relaunch_args_from(env::args())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn relaunch_args_are_safe(args: &[String]) -> bool {
    args.iter().all(|arg| {
        arg != "--portable-update-helper"
            && arg != "--portable-update-ack"
            && !arg.starts_with("--portable-update-helper=")
            && !arg.starts_with("--portable-update-ack=")
    })
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(super) fn stage_portable_file_update(
    work: &Path,
    archive: &Path,
    pending: &PendingAppUpdate,
    current_exe: PathBuf,
    preserve_core: bool,
) -> Result<PortableUpdateDescriptor, String> {
    let variant = pending.variant;
    let staging = work.join("staging");
    #[cfg(windows)]
    let package = extract_portable_update_archive_for_variant(archive, &staging, variant)?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let package = extract_portable_update_tar_gz_for_variant(archive, &staging, variant)?;
    let expected_platform = portable_update_platform_key()
        .ok_or("The current platform does not support in-app automatic upgrades")?;
    if normalize_version(&package.manifest.version) != normalize_version(&pending.version)
        || package.manifest.platform != expected_platform
        || package.manifest.arch != pending.arch
    {
        return Err("Application update package version or architecture mismatch".into());
    }
    let app_dir = current_exe
        .parent()
        .ok_or("Current executable path has no parent directory")?;
    preflight_portable_update_directory(app_dir)?;
    let core_archive = match package.core_archive_name {
        Some(name) => name,
        #[cfg(windows)]
        None => stage_current_portable_core_payload(app_dir, &staging, &pending.arch)?,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        None => {
            return Err("Application update package is missing the bundled kernel".into())
        }
    };
    let target_core_archive = app_dir.join("cpa-core").join(&core_archive);
    let binary_name = variant.binary_name();
    let relaunch_args = if variant == AppUpdateVariant::WebUi {
        collect_relaunch_args()
    } else {
        Vec::new()
    };
    let descriptor = PortableUpdateDescriptor {
        parent_pid: std::process::id(),
        staged_exe: staging.join(binary_name),
        current_manifest: app_dir.join(PORTABLE_APP_MANIFEST_FILE),
        staged_manifest: staging.join(PORTABLE_APP_MANIFEST_FILE),
        backup_exe: app_dir.join(variant.backup_binary_name()),
        backup_manifest: app_dir.join(".portable-app.json.update-backup"),
        current_core_version: app_dir.join(CORE_VERSION_FILE),
        staged_core_version: staging.join(CORE_VERSION_FILE),
        backup_core_version: app_dir.join(".core-version.txt.update-backup"),
        staged_core_archive: staging.join("cpa-core").join(core_archive),
        install_core_archive: !target_core_archive.is_file(),
        target_core_archive,
        ack_path: work.join("update-started.ack"),
        work_dir: work.into(),
        target_version: pending.version.clone(),
        current_exe,
        preserve_core,
        application: (variant == AppUpdateVariant::WebUi)
            .then(|| variant.application_name().to_string()),
        relaunch_args,
    };
    fs::copy(&descriptor.current_exe, descriptor.portable_helper_path())
        .map_err(|error| format!("Failed to prepare application update helper: {error}"))?;
    Ok(descriptor)
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) fn stage_portable_update(
    work: &Path,
    archive: &Path,
    pending: &PendingAppUpdate,
    current_exe: PathBuf,
    preserve_core: bool,
) -> Result<UpdateDescriptor, String> {
    stage_portable_file_update(work, archive, pending, current_exe, preserve_core)
}

#[cfg(target_os = "macos")]
fn stage_portable_update(
    work: &Path,
    archive: &Path,
    pending: &PendingAppUpdate,
    current_exe: PathBuf,
    preserve_core: bool,
) -> Result<UpdateDescriptor, String> {
    if pending.variant == AppUpdateVariant::WebUi {
        return stage_portable_file_update(work, archive, pending, current_exe, preserve_core)
            .map(UpdateDescriptor::Portable);
    }
    let staged_app = work.join("staging/EasyCLIProxyAPI.app");
    stage_macos_application_from_dmg(archive, work, &staged_app)?;
    validate_macos_staged_application(&staged_app, pending)?;
    let current_app = macos_application_bundle_from_executable(&current_exe)?;
    preflight_macos_update_directory(&current_app)?;
    let executable_relative_path = current_exe
        .strip_prefix(&current_app)
        .map_err(|_| "Invalid macOS application path")?
        .to_path_buf();
    let backup_app = current_app
        .parent()
        .ok_or("macOS application path has no parent directory")?
        .join(".EasyCLIProxyAPI.app.update-backup");
    Ok(UpdateDescriptor::Macos(MacosUpdateDescriptor {
        parent_pid: std::process::id(),
        current_app,
        staged_app,
        backup_app,
        executable_relative_path,
        ack_path: work.join("update-started.ack"),
        work_dir: work.into(),
        target_version: pending.version.clone(),
        preserve_core,
    }))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn portable_update_work_dir(version: &str) -> PathBuf {
    env::temp_dir().join(format!(
        "EasyCLIProxyAPI-update-{}-{}-{}",
        version,
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn ensure_portable_update_download(
    token: &CancellationToken,
    archive_path: &Path,
    pending: &PendingAppUpdate,
) -> Result<(), String> {
    if token.is_cancelled() {
        return Err("Application update download canceled".to_string());
    }
    let actual_sha256 = sha256_file(archive_path)?;
    if actual_sha256 != pending.asset.sha256.trim().to_ascii_lowercase() {
        return Err("Application update package SHA-256 verification failed".to_string());
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_update_helper_path(current_exe: &Path) -> PathBuf {
    current_exe.to_path_buf()
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) async fn launch_prepared_portable_update(
    app: &crate::runtime::AppHandle,
    descriptor: &UpdateDescriptor,
) -> Result<(), String> {
    #[cfg(unix)]
    if app.capabilities().mode == "webui" && app.supports_reexec() {
        if let Some(portable) = descriptor
            .as_portable()
            .filter(|portable| portable.variant() == AppUpdateVariant::WebUi)
        {
            return launch_in_place_webui_update(app, portable).await;
        }
    }

    let work_dir = descriptor.work_dir();
    let descriptor_path = work_dir.join("update-descriptor.json");
    write_bytes_atomically(
        &descriptor_path,
        &serde_json::to_vec(descriptor).map_err(|error| {
            format!("Failed to serialize application update descriptor: {error}")
        })?,
    )?;
    let helper_ack_path = portable_update_helper_ack_path(work_dir);
    let _ = fs::remove_file(&helper_ack_path);
    let mut command = portable_update_helper_command(&descriptor.helper_path(), &descriptor_path);
    let mut child = command
        .spawn()
        .map_err(|error| format!("Failed to start application update helper: {error}"))?;
    wait_for_portable_update_helper_start(
        &mut child,
        &helper_ack_path,
        PORTABLE_UPDATE_HELPER_START_TIMEOUT,
    )
    .await?;
    update_app_task(app, |task| {
        task.cancellable = false;
        task.phase = "restarting".to_string();
        task.message = Some("Update is ready. The application will restart shortly".to_string());
    });
    if descriptor.preserve_core() {
        let process_state = app.state::<CoreProcessState>();
        if let Err(error) = prepare_core_for_app_update(process_state.inner()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    }
    app.exit(0);
    Ok(())
}

#[cfg(unix)]
const WEBUI_REPLACEMENT_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(unix)]
static IN_PLACE_UPDATE_LOCK: Mutex<()> = Mutex::new(());

#[cfg(unix)]
pub(crate) fn probe_webui_replacement_binary(
    binary: &Path,
    expected_version: &str,
) -> Result<(), String> {
    probe_webui_replacement_binary_with_timeout(
        binary,
        expected_version,
        WEBUI_REPLACEMENT_PROBE_TIMEOUT,
    )
}

#[cfg(unix)]
pub(crate) fn probe_webui_replacement_binary_with_timeout(
    binary: &Path,
    expected_version: &str,
    timeout: Duration,
) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    let mut command = Command::new(binary);
    command
        .arg("--version")
        .env_remove(ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        format!("Failed to execute replacement WebUI binary for verification: {error}")
    })?;
    let mut stdout = child.stdout.take().expect("stdout was piped");
    let mut stderr = child.stderr.take().expect("stderr was piped");
    let mut stdout_bytes = Vec::new();
    let mut stderr_bytes = Vec::new();
    let deadline = Instant::now() + timeout;
    let result = (|| -> Result<_, String> {
        set_macos_update_pipe_nonblocking(&stdout)
            .and_then(|_| set_macos_update_pipe_nonblocking(&stderr))
            .map_err(|error| format!("Failed to read replacement WebUI binary output: {error}"))?;
        let mut status = None;
        let mut stdout_eof = false;
        let mut stderr_eof = false;
        loop {
            if !stdout_eof {
                stdout_eof = drain_macos_update_output(&mut stdout, &mut stdout_bytes).map_err(
                    |error| format!("Failed to read replacement WebUI binary output: {error}"),
                )?;
            }
            if !stderr_eof {
                stderr_eof = drain_macos_update_output(&mut stderr, &mut stderr_bytes).map_err(
                    |error| format!("Failed to read replacement WebUI binary output: {error}"),
                )?;
            }
            if status.is_none() {
                status = child.try_wait().map_err(|error| {
                    format!("Failed to check replacement WebUI binary verification status: {error}")
                })?;
            }
            if stdout_eof && stderr_eof {
                if let Some(status) = status {
                    return Ok(status);
                }
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Replacement WebUI binary verification timed out after {}s",
                    timeout.as_secs()
                ));
            }
            thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        unsafe {
            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = result?;
    let stdout_text = String::from_utf8_lossy(&stdout_bytes);
    let stderr_text = String::from_utf8_lossy(&stderr_bytes);
    if !status.success() {
        let details = [stderr_text.trim(), stdout_text.trim()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        return Err(if details.is_empty() {
            format!("Replacement WebUI binary failed verification ({status})")
        } else {
            format!("Replacement WebUI binary failed verification ({status}): {details}")
        });
    }
    let expected = normalize_version(expected_version);
    let reported = stdout_text
        .trim()
        .strip_prefix("ecpa-web ")
        .map(normalize_version);
    if reported.as_deref() != Some(expected.as_str()) {
        return Err(format!(
            "Replacement WebUI binary version mismatch: expected ecpa-web {}, got '{}'",
            expected.trim_start_matches('v'),
            stdout_text.trim()
        ));
    }
    Ok(())
}

#[cfg(unix)]
async fn launch_in_place_webui_update(
    app: &crate::runtime::AppHandle,
    descriptor: &PortableUpdateDescriptor,
) -> Result<(), String> {
    let mut descriptor = descriptor.clone();
    descriptor.refresh();
    let descriptor_path = descriptor.work_dir.join("update-descriptor.json");
    write_bytes_atomically(
        &descriptor_path,
        &serde_json::to_vec(&descriptor).map_err(|error| {
            format!("Failed to serialize application update descriptor: {error}")
        })?,
    )?;
    validate_portable_update_descriptor(&descriptor_path, &descriptor)?;
    replace_portable_update_files_with_probe(&descriptor, |replacement_exe| {
        probe_webui_replacement_binary(replacement_exe, &descriptor.target_version)
    })?;
    if descriptor.preserve_core {
        let process_state = app.state::<CoreProcessState>();
        if let Err(error) = prepare_core_for_app_update(process_state.inner()) {
            let _ = restore_portable_update_backup(&descriptor);
            return Err(error);
        }
    }
    let mut args = descriptor.relaunch_args.clone();
    if descriptor.preserve_core {
        args.push("--preserve-core".to_string());
    }
    let request = ecpa_core::ReexecRequest {
        executable: descriptor.current_exe.clone(),
        args,
        env_set: vec![(
            ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string(),
            path_to_string(&descriptor_path),
        )],
        env_remove: Vec::new(),
        rollback_descriptor: Some(descriptor_path.clone()),
    };
    update_app_task(app, |task| {
        task.cancellable = false;
        task.phase = "restarting".to_string();
        task.message = Some("Update is ready. The application will restart shortly".to_string());
    });
    if !app.schedule_reexec(request) {
        let _ = restore_portable_update_backup(&descriptor);
        return Err("Host runtime does not support in-place WebUI restart".to_string());
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn validate_in_place_update_descriptor_for_process(
    descriptor_path: &Path,
    descriptor: &PortableUpdateDescriptor,
    current_pid: u32,
    current_exe: &Path,
    current_version: &str,
    require_target_version: bool,
) -> Result<(), String> {
    let work = validated_update_work_dir(&descriptor.work_dir)?;
    validate_descriptor_location(descriptor_path, &work)?;
    if descriptor.parent_pid == 0
        || descriptor.parent_pid != current_pid
        || descriptor.variant() != AppUpdateVariant::WebUi
        || semver::Version::parse(descriptor.target_version.trim().trim_start_matches('v')).is_err()
        || !relaunch_args_are_safe(&descriptor.relaunch_args)
    {
        return Err("Invalid in-place application update descriptor".to_string());
    }
    let variant = descriptor.variant();
    let binary_name = variant.binary_name();
    let app_dir = descriptor
        .current_exe
        .parent()
        .ok_or_else(|| "Invalid application update target path".to_string())?;
    if !descriptor.current_exe.is_absolute()
        || descriptor.current_exe != app_dir.join(binary_name)
        || descriptor.current_manifest != app_dir.join(PORTABLE_APP_MANIFEST_FILE)
        || descriptor.backup_exe != app_dir.join(variant.backup_binary_name())
        || descriptor.backup_manifest != app_dir.join(".portable-app.json.update-backup")
        || descriptor.current_core_version != app_dir.join(CORE_VERSION_FILE)
        || descriptor.backup_core_version != app_dir.join(".core-version.txt.update-backup")
    {
        return Err("Invalid application update target path".to_string());
    }
    let core_archive_name = descriptor
        .staged_core_archive
        .file_name()
        .ok_or_else(|| "Invalid application update bundled kernel filename".to_string())?;
    if descriptor.target_core_archive != app_dir.join("cpa-core").join(core_archive_name)
        || !core_archive_name
            .to_string_lossy()
            .starts_with("CLIProxyAPI_")
        || !core_archive_name
            .to_string_lossy()
            .ends_with(portable_update_core_archive_suffix())
        || !descriptor.target_core_archive.is_file()
    {
        return Err("Invalid application update bundled kernel target path".to_string());
    }
    if !descriptor.backup_exe.is_file()
        || !descriptor.backup_manifest.is_file()
        || !descriptor.backup_core_version.is_file()
    {
        return Err("Application update backup is incomplete".to_string());
    }
    let canonical_running = fs::canonicalize(current_exe)
        .map_err(|error| format!("Failed to resolve running executable path: {error}"))?;
    let canonical_target = fs::canonicalize(&descriptor.current_exe)
        .map_err(|error| format!("Failed to resolve updated executable path: {error}"))?;
    let canonical_backup = fs::canonicalize(&descriptor.backup_exe)
        .map_err(|error| format!("Failed to resolve backup executable path: {error}"))?;
    if require_target_version {
        if canonical_running != canonical_target
            || normalize_version(current_version) != normalize_version(&descriptor.target_version)
        {
            return Err("Running process does not match in-place update target".to_string());
        }
    } else if canonical_running == canonical_target {
        if normalize_version(current_version) != normalize_version(&descriptor.target_version) {
            return Err("Running updated process version mismatch".to_string());
        }
    } else if canonical_running != canonical_backup {
        return Err("Running process does not match in-place update target or backup".to_string());
    }
    Ok(())
}

#[cfg(unix)]
fn read_in_place_update_descriptor(
    descriptor_path: &Path,
) -> Result<PortableUpdateDescriptor, String> {
    let bytes = fs::read(descriptor_path)
        .map_err(|error| format!("Failed to read application update descriptor: {error}"))?;
    serde_json::from_slice::<PortableUpdateDescriptor>(&bytes)
        .map_err(|error| format!("Failed to parse application update descriptor: {error}"))
}

#[cfg(unix)]
pub(crate) fn finalize_in_place_update_for_process_with_probe(
    descriptor_path: &Path,
    current_pid: u32,
    current_exe: &Path,
    current_version: &str,
    core_expected: bool,
    probe: impl FnOnce() -> Result<(u32, usize), String>,
) -> Result<(), String> {
    if !descriptor_path.is_file() {
        return Ok(());
    }
    let descriptor = read_in_place_update_descriptor(descriptor_path)?;
    if let Err(error) = validate_in_place_update_descriptor_for_process(
        descriptor_path,
        &descriptor,
        current_pid,
        current_exe,
        current_version,
        true,
    ) {
        eprintln!("Ignoring unmatched in-place update descriptor: {error}");
        return Ok(());
    }
    if core_expected {
        let (pid, _) = probe()?;
        if pid == 0 {
            return Err("Updated kernel readiness probe returned no process".to_string());
        }
    }
    let _guard = IN_PLACE_UPDATE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !descriptor_path.is_file() {
        return Ok(());
    }
    let _ = fs::remove_file(&descriptor.backup_exe);
    let _ = fs::remove_file(&descriptor.backup_manifest);
    let _ = fs::remove_file(&descriptor.backup_core_version);
    cleanup_superseded_bundled_core_archives(&descriptor);
    cleanup_portable_update_payload(descriptor_path, &descriptor);
    let _ = fs::remove_dir_all(&descriptor.work_dir);
    eprintln!(
        "In-place WebUI update to {} finalized successfully.",
        normalize_version(&descriptor.target_version)
    );
    Ok(())
}

#[cfg(unix)]
pub fn finalize_in_place_update_with_probe(
    descriptor_path: &Path,
    core_expected: bool,
    probe: impl FnOnce() -> Result<(u32, usize), String>,
) -> Result<(), String> {
    let current_exe = env::current_exe()
        .map_err(|error| format!("Failed to read current executable path: {error}"))?;
    finalize_in_place_update_for_process_with_probe(
        descriptor_path,
        std::process::id(),
        &current_exe,
        crate::app_version(),
        core_expected,
        probe,
    )
}

#[cfg(not(unix))]
pub fn finalize_in_place_update_with_probe(
    _descriptor_path: &Path,
    _core_expected: bool,
    _probe: impl FnOnce() -> Result<(u32, usize), String>,
) -> Result<(), String> {
    Ok(())
}

pub(crate) fn finalize_in_place_update(
    descriptor_path: &Path,
    process_state: &CoreProcessState,
    config: &GuiConfigFile,
    core_expected: bool,
) -> Result<(), String> {
    finalize_in_place_update_with_probe(descriptor_path, core_expected, || {
        probe_updated_core_runtime(process_state, config)
    })
}

#[cfg(unix)]
pub(crate) fn rollback_in_place_update_for_process(
    descriptor_path: &Path,
    current_pid: u32,
    current_exe: &Path,
    current_version: &str,
    reason: &str,
) -> Option<ecpa_core::ReexecRequest> {
    let _guard = IN_PLACE_UPDATE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !descriptor_path.is_file() {
        return None;
    }
    let descriptor = match read_in_place_update_descriptor(descriptor_path) {
        Ok(descriptor) => descriptor,
        Err(error) => {
            eprintln!("Cannot roll back in-place update: {error}");
            return None;
        }
    };
    if let Err(error) = validate_in_place_update_descriptor_for_process(
        descriptor_path,
        &descriptor,
        current_pid,
        current_exe,
        current_version,
        false,
    ) {
        eprintln!("Ignoring unmatched in-place rollback descriptor: {error}");
        return None;
    }
    eprintln!(
        "Rolling back in-place WebUI update to {}: {reason}",
        normalize_version(&descriptor.target_version)
    );
    let restored = restore_portable_update_backup(&descriptor);
    cleanup_portable_update_payload(descriptor_path, &descriptor);
    let _ = fs::remove_dir_all(&descriptor.work_dir);
    if let Err(error) = restored {
        eprintln!("Failed to restore previous WebUI backup during rollback: {error}");
        return None;
    }
    let mut args = descriptor.relaunch_args;
    if descriptor.preserve_core {
        args.push("--preserve-core".to_string());
    }
    Some(ecpa_core::ReexecRequest {
        executable: descriptor.current_exe,
        args,
        env_set: Vec::new(),
        env_remove: vec![ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string()],
        rollback_descriptor: None,
    })
}

#[cfg(unix)]
pub fn rollback_in_place_update_for_reexec(
    descriptor_path: &Path,
    reason: &str,
) -> Option<ecpa_core::ReexecRequest> {
    let current_exe = env::current_exe().ok()?;
    rollback_in_place_update_for_process(
        descriptor_path,
        std::process::id(),
        &current_exe,
        crate::app_version(),
        reason,
    )
}

#[cfg(not(unix))]
pub fn rollback_in_place_update_for_reexec(
    _descriptor_path: &Path,
    _reason: &str,
) -> Option<ecpa_core::ReexecRequest> {
    None
}

pub fn rollback_in_place_update(
    app: &crate::runtime::AppHandle,
    descriptor_path: &Path,
    reason: &str,
) {
    if let Some(request) = rollback_in_place_update_for_reexec(descriptor_path, reason) {
        let _ = app.schedule_reexec(request);
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn portable_update_helper_command(helper_path: &Path, descriptor_path: &Path) -> Command {
    let mut command = Command::new(helper_path);
    command
        .arg("--portable-update-helper")
        .arg(descriptor_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    configure_background_command(&mut command);
    command
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
impl PortableUpdateDescriptor {
    #[cfg(target_os = "linux")]
    pub(crate) fn as_portable(&self) -> Option<&PortableUpdateDescriptor> {
        Some(self)
    }

    pub(crate) fn portable_helper_path(&self) -> PathBuf {
        self.work_dir.join(self.variant().updater_helper_name())
    }

    pub(crate) fn work_dir(&self) -> &Path {
        &self.work_dir
    }

    pub(crate) fn target_version(&self) -> &str {
        &self.target_version
    }

    pub(crate) fn preserve_core(&self) -> bool {
        self.preserve_core
    }

    pub(crate) fn helper_path(&self) -> PathBuf {
        self.portable_helper_path()
    }

    pub(crate) fn protected_files(&self) -> Vec<PathBuf> {
        vec![
            self.portable_helper_path(),
            self.staged_exe.clone(),
            self.staged_manifest.clone(),
            self.staged_core_version.clone(),
            self.staged_core_archive.clone(),
        ]
    }

    pub(crate) fn refresh(&mut self) {
        self.parent_pid = std::process::id();
        self.install_core_archive = !self.target_core_archive.is_file();
    }

    pub(crate) fn validate_cached(&self, executable: &Path) -> Result<(), String> {
        let work = validated_update_work_dir(&self.work_dir)?;
        if fs::canonicalize(&self.current_exe).map_err(|error| error.to_string())?
            != fs::canonicalize(executable).map_err(|error| error.to_string())?
        {
            return Err("Prepared application target changed".into());
        }
        let mut descriptor = self.clone();
        descriptor.refresh();
        let helper = self.portable_helper_path();
        if fs::canonicalize(&helper).map_err(|error| error.to_string())?
            != work.join(helper.file_name().unwrap())
        {
            return Err("Prepared application helper is out of bounds".into());
        }
        validate_portable_update_payload(&descriptor, &work)
    }
}

#[cfg(target_os = "macos")]
impl UpdateDescriptor {
    pub(crate) fn as_portable(&self) -> Option<&PortableUpdateDescriptor> {
        match self {
            Self::Portable(descriptor) => Some(descriptor),
            Self::Macos(_) => None,
        }
    }

    pub(crate) fn work_dir(&self) -> &Path {
        match self {
            Self::Portable(descriptor) => descriptor.work_dir(),
            Self::Macos(descriptor) => &descriptor.work_dir,
        }
    }

    pub(crate) fn target_version(&self) -> &str {
        match self {
            Self::Portable(descriptor) => descriptor.target_version(),
            Self::Macos(descriptor) => &descriptor.target_version,
        }
    }

    pub(crate) fn preserve_core(&self) -> bool {
        match self {
            Self::Portable(descriptor) => descriptor.preserve_core(),
            Self::Macos(descriptor) => descriptor.preserve_core,
        }
    }

    fn helper_path(&self) -> PathBuf {
        match self {
            Self::Portable(descriptor) => descriptor.portable_helper_path(),
            Self::Macos(descriptor) => {
                macos_update_helper_path(&descriptor.current_app.join(&descriptor.executable_relative_path))
            }
        }
    }

    pub(crate) fn protected_files(&self) -> Vec<PathBuf> {
        match self {
            Self::Portable(descriptor) => descriptor.protected_files(),
            Self::Macos(descriptor) => vec![
                macos_update_helper_path(
                    &descriptor.current_app.join(&descriptor.executable_relative_path),
                ),
                descriptor.staged_app.join(&descriptor.executable_relative_path),
                descriptor.staged_app.join("Contents/Info.plist"),
            ],
        }
    }

    pub(crate) fn refresh(&mut self) {
        match self {
            Self::Portable(descriptor) => descriptor.refresh(),
            Self::Macos(descriptor) => {
                descriptor.parent_pid = std::process::id();
            }
        }
    }

    pub(crate) fn validate_cached(&self, executable: &Path) -> Result<(), String> {
        match self {
            Self::Portable(descriptor) => descriptor.validate_cached(executable),
            Self::Macos(descriptor) => {
                let work = validated_update_work_dir(&descriptor.work_dir)?;
                let target = macos_update_helper_path(
                    &descriptor.current_app.join(&descriptor.executable_relative_path),
                );
                if fs::canonicalize(&target).map_err(|error| error.to_string())?
                    != fs::canonicalize(executable).map_err(|error| error.to_string())?
                {
                    return Err("Prepared application target changed".into());
                }
                let mut refreshed = descriptor.clone();
                refreshed.parent_pid = std::process::id();
                validate_macos_update_payload(&refreshed, &work)
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn validated_update_work_dir(work_dir: &Path) -> Result<PathBuf, String> {
    let work = fs::canonicalize(work_dir)
        .map_err(|error| format!("Failed to read application update temporary directory: {error}"))?;
    let temp = fs::canonicalize(env::temp_dir()).map_err(|error| error.to_string())?;
    if !work.starts_with(temp)
        || !work
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("EasyCLIProxyAPI-update-"))
    {
        return Err("Invalid application update working directory".into());
    }
    Ok(work)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn validate_descriptor_location(path: &Path, work: &Path) -> Result<(), String> {
    if fs::canonicalize(path).map_err(|error| error.to_string())?
        != work.join("update-descriptor.json")
    {
        return Err("Application update descriptor path is out of bounds".into());
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn portable_update_helper_ack_path(work_dir: &Path) -> PathBuf {
    work_dir.join(PORTABLE_UPDATE_HELPER_ACK_FILE)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn acknowledge_portable_update_helper_start(work_dir: &Path) -> Result<(), String> {
    fs::write(
        portable_update_helper_ack_path(work_dir),
        std::process::id().to_string(),
    )
    .map_err(|error| format!("Failed to write application update helper startup confirmation: {error}"))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
async fn wait_for_portable_update_helper_start(
    child: &mut Child,
    ack_path: &Path,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if ack_path.is_file() {
            return Ok(());
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("Failed to check application update helper status: {error}"))?
        {
            return Err(format!("Application update helper failed to start; exit status: {status}"));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "Application update helper did not confirm startup within {} seconds",
                timeout.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) async fn download_portable_update_archive(
    app: &crate::runtime::AppHandle,
    pending: &PendingAppUpdate,
    token: &CancellationToken,
    destination: &Path,
    proxy_url: &str,
    download_source: &VersionDownloadCandidate,
) -> Result<(), String> {
    let client = build_http_client_with_proxy(
        reqwest::Client::builder()
            .redirect(release_https_redirect_policy_with_mirrors(
                &download_source
                    .custom_url
                    .clone()
                    .into_iter()
                    .collect::<Vec<_>>(),
            ))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(15 * 60)),
        proxy_url,
        "Failed to create application update download client",
    )?;
    let url = portable_update_download_url(&pending.asset, download_source)?;
    update_app_task(app, |task| {
        task.downloaded_bytes = 0;
        task.percent = Some(0.0);
    });
    download_portable_update_archive_url(app, pending, token, destination, &client, &url).await
}

pub(crate) fn portable_update_download_url(
    asset: &PortableUpdateAsset,
    source: &VersionDownloadCandidate,
) -> Result<String, String> {
    portable_update_download_url_for_repository(asset, source, configured_gitcode_gui_repository())
}

pub(crate) fn portable_update_download_url_for_repository(
    asset: &PortableUpdateAsset,
    source: &VersionDownloadCandidate,
    repository: Option<&str>,
) -> Result<String, String> {
    validate_version_download_source(source, repository.is_some())?;
    // fallbackUrls remains part of the manifest format for older clients. It
    // supplies GitCode metadata only when the user explicitly selected GitCode.
    if source.source == VersionDownloadSource::Gitcode {
        return std::iter::once(&asset.url)
            .chain(asset.fallback_urls.iter())
            .find(|url| update_download_source_name(url) == "GitCode")
            .cloned()
            .ok_or_else(|| {
                "The selected GitCode source has no application update package".to_string()
            });
    }
    if update_download_source_name(&asset.url) != "GitHub" {
        return Err("The selected source has no GitHub application update package".to_string());
    }
    Ok(version_source_url(source, &asset.url))
}

pub(crate) fn update_download_source_name(url: &str) -> String {
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string));
    match host.as_deref() {
        Some("gh-proxy.com") => "gh-proxy.com".to_string(),
        Some("ghfast.top") => "ghfast.top".to_string(),
        Some(host) if host == "api.gitcode.com" || host.ends_with(".gitcode.com") => {
            "GitCode".to_string()
        }
        Some(
            "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com",
        ) => "GitHub".to_string(),
        Some(host) => host.to_string(),
        None => "GitHub".to_string(),
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) async fn download_portable_update_archive_url(
    app: &crate::runtime::AppHandle,
    pending: &PendingAppUpdate,
    token: &CancellationToken,
    destination: &Path,
    client: &reqwest::Client,
    url: &str,
) -> Result<(), String> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/octet-stream")
        .header(reqwest::header::USER_AGENT, app_user_agent())
        .send()
        .await
        .map_err(|error| format!("Failed to download application update: {}", update_request_error(error)))?
        .error_for_status()
        .map_err(|error| format!("Failed to download application update: {}", update_request_error(error)))?;
    let mut stream = response.bytes_stream();
    let mut file =
        File::create(destination).map_err(|error| format!("Failed to create temporary application update file: {error}"))?;
    let mut downloaded = 0_u64;
    let mut progress = crate::progress::ProgressThrottle::default();
    while let Some(chunk) = stream.next().await {
        if token.is_cancelled() {
            return Err("Application update download canceled".to_string());
        }
        let chunk = chunk.map_err(|error| format!("Failed to read application update download data: {}", update_request_error(error)))?;
        file.write_all(&chunk)
            .map_err(|error| format!("Failed to write temporary application update file: {error}"))?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > pending.asset.size_bytes {
            return Err("Application update package exceeds the size declared in the manifest".to_string());
        }
        if progress.ready(Instant::now(), downloaded == pending.asset.size_bytes) {
            update_app_task(app, |task| {
                task.downloaded_bytes = downloaded;
                task.total_bytes = Some(pending.asset.size_bytes);
                task.percent = Some((downloaded as f64 / pending.asset.size_bytes as f64) * 100.0);
                task.message = Some(format!(
                    "{} / {}",
                    format_byte_count(downloaded),
                    format_byte_count(pending.asset.size_bytes)
                ));
            });
        }
    }
    file.flush()
        .map_err(|error| format!("Failed to save temporary application update file: {error}"))?;
    if downloaded != pending.asset.size_bytes {
        return Err(format!(
            "Application update package size mismatch: expected {}, got {}",
            pending.asset.size_bytes, downloaded
        ));
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn update_app_task<F>(app: &crate::runtime::AppHandle, update: F)
where
    F: FnOnce(&mut AppUpdateTask),
{
    let state = app.state::<AppUpdateState>();
    let task = state.update_task(update);
    if !task.automatic {
        let _ = app.emit(APP_UPDATE_PROGRESS_EVENT, task);
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn format_byte_count(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0_usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(windows)]
#[allow(dead_code)]
pub(crate) fn extract_portable_update_archive(
    archive_path: &Path,
    staging_dir: &Path,
) -> Result<PortablePackagePayload, String> {
    extract_portable_update_archive_for_variant(archive_path, staging_dir, AppUpdateVariant::Desktop)
}

#[cfg(windows)]
pub(crate) fn extract_portable_update_archive_for_variant(
    archive_path: &Path,
    staging_dir: &Path,
    variant: AppUpdateVariant,
) -> Result<PortablePackagePayload, String> {
    let binary_name = variant.binary_name();
    fs::create_dir_all(staging_dir)
        .map_err(|error| format!("Failed to create application update staging directory: {error}"))?;
    let file = File::open(archive_path).map_err(|error| format!("Failed to open application update package: {error}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| format!("Failed to read application update ZIP: {error}"))?;
    let archive_names = archive
        .file_names()
        .map(|name| name.replace('\\', "/"))
        .collect::<Vec<_>>();
    let legacy_layout = variant == AppUpdateVariant::Desktop
        && archive_names.len() == 2
        && archive_names.iter().any(|name| name == binary_name)
        && archive_names
            .iter()
            .any(|name| name == PORTABLE_APP_MANIFEST_FILE);
    let mut package_root = None::<String>;
    let mut seen_binary = false;
    let mut seen_manifest = false;
    let mut seen_core_version = false;
    let mut core_archive_name = None::<String>;
    let mut regular_file_count = 0_u32;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("Failed to read application update ZIP entry: {error}"))?;
        let name = entry.name().replace('\\', "/");
        if entry.enclosed_name().is_none() {
            return Err("Application update package contains an unsafe path".to_string());
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("Application update package cannot contain symbolic links".to_string());
        }
        if entry.is_dir() {
            continue;
        }
        regular_file_count = regular_file_count.saturating_add(1);
        let relative;
        let relative_name;
        if legacy_layout {
            relative = Vec::new();
            relative_name = name.clone();
        } else {
            let mut components = name.split('/');
            let root = components
                .next()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "Application update package is missing a top-level directory".to_string())?;
            relative = components.collect::<Vec<_>>();
            if relative.is_empty() || relative.iter().any(|value| value.is_empty()) {
                return Err("Invalid application update package directory structure".to_string());
            }
            if package_root.as_deref().is_some_and(|value| value != root) {
                return Err("Application update package must contain exactly one top-level directory".to_string());
            }
            package_root.get_or_insert_with(|| root.to_string());
            relative_name = relative.join("/");
        }
        let destination = match relative_name.as_str() {
            name if name == binary_name && !seen_binary => {
                if entry.size() == 0 || entry.size() > 256 * 1024 * 1024 {
                    return Err("Invalid application updater size".to_string());
                }
                seen_binary = true;
                staging_dir.join(binary_name)
            }
            PORTABLE_APP_MANIFEST_FILE if !seen_manifest => {
                if entry.size() == 0 || entry.size() > 64 * 1024 {
                    return Err("Invalid application update marker size".to_string());
                }
                seen_manifest = true;
                staging_dir.join(PORTABLE_APP_MANIFEST_FILE)
            }
            CORE_VERSION_FILE if !seen_core_version => {
                if entry.size() == 0 || entry.size() > 1024 {
                    return Err("Invalid bundled kernel version file size in application update package".to_string());
                }
                seen_core_version = true;
                staging_dir.join(CORE_VERSION_FILE)
            }
            _ if relative.len() == 2
                && relative[0] == "cpa-core"
                && core_archive_name.is_none() =>
            {
                let filename = relative[1];
                if !filename.starts_with("CLIProxyAPI_")
                    || !filename.ends_with(".zip")
                    || filename.contains("_no-plugin")
                    || entry.size() == 0
                    || entry.size() > 512 * 1024 * 1024
                {
                    return Err("Invalid bundled kernel archive in application update package".to_string());
                }
                core_archive_name = Some(filename.to_string());
                let core_staging_dir = staging_dir.join("cpa-core");
                fs::create_dir_all(&core_staging_dir)
                    .map_err(|error| format!("Failed to create bundled kernel staging directory: {error}"))?;
                core_staging_dir.join(filename)
            }
            _ => return Err(format!("Application update package contains an unknown file: {name}")),
        };
        let mut output = File::create(&destination)
            .map_err(|error| format!("Failed to create application update staging file: {error}"))?;
        io::copy(&mut entry, &mut output)
            .map_err(|error| format!("Failed to extract application update file: {error}"))?;
        output
            .flush()
            .map_err(|error| format!("Failed to save application update staging file: {error}"))?;
    }
    let required_files_present = if legacy_layout {
        regular_file_count == 2 && seen_binary && seen_manifest
    } else {
        regular_file_count == 4 && seen_binary && seen_manifest && seen_core_version
    };
    if !required_files_present {
        return Err("Application update package is missing required files".to_string());
    }
    let manifest = fs::read_to_string(staging_dir.join(PORTABLE_APP_MANIFEST_FILE))
        .map_err(|error| format!("Failed to read application update marker: {error}"))?;
    let manifest = serde_json::from_str::<PortableAppManifest>(&manifest)
        .map_err(|error| format!("Failed to parse application update marker: {error}"))?;
    if manifest.schema_version != 1
        || manifest.application != variant.application_name()
        || !manifest.auto_update
    {
        return Err("Invalid application update marker".to_string());
    }
    if !legacy_layout {
        let expected_root = format!(
            "{}-v{}-Windows-{}",
            variant.package_prefix(),
            manifest.version.trim().trim_start_matches('v'),
            manifest.arch
        );
        if package_root.as_deref() != Some(expected_root.as_str()) {
            return Err("Application update package top-level directory does not match the version or architecture".to_string());
        }
        let core_version = fs::read_to_string(staging_dir.join(CORE_VERSION_FILE))
            .map_err(|error| format!("Failed to read bundled kernel version: {error}"))?;
        let core_version = core_version.trim().trim_start_matches('v');
        if core_version.is_empty()
            || !core_version.split('.').all(|segment| {
                !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return Err("Invalid bundled kernel version in application update package".to_string());
        }
        let expected_core_archive =
            format!("CLIProxyAPI_{core_version}_windows_{}.zip", manifest.arch);
        if core_archive_name.as_deref() != Some(expected_core_archive.as_str()) {
            return Err("Bundled kernel version or architecture mismatch in application update package".to_string());
        }
    }
    Ok(PortablePackagePayload {
        manifest,
        core_archive_name,
    })
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub(crate) fn extract_portable_update_tar_gz(
    archive_path: &Path,
    staging_dir: &Path,
) -> Result<PortablePackagePayload, String> {
    extract_portable_update_tar_gz_for_variant(archive_path, staging_dir, AppUpdateVariant::Desktop)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn extract_portable_update_tar_gz_for_variant(
    archive_path: &Path,
    staging_dir: &Path,
    variant: AppUpdateVariant,
) -> Result<PortablePackagePayload, String> {
    let binary_name = variant.binary_name();
    fs::create_dir_all(staging_dir)
        .map_err(|error| format!("Failed to create application update staging directory: {error}"))?;
    let file = File::open(archive_path).map_err(|error| format!("Failed to open application update package: {error}"))?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|error| format!("Failed to read application update TAR.GZ: {error}"))?;
    let mut package_root = None::<String>;
    let mut seen_binary = false;
    let mut seen_manifest = false;
    let mut seen_core_version = false;
    let mut core_archive_name = None::<String>;
    let mut regular_file_count = 0_u32;

    for entry in entries {
        let mut entry = entry.map_err(|error| format!("Failed to read application update entry: {error}"))?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            continue;
        }
        if !entry_type.is_file() {
            return Err("Application update package cannot contain links or special files".to_string());
        }
        let entry_path = entry
            .path()
            .map_err(|error| format!("Failed to read application update entry path: {error}"))?;
        let mut components = Vec::new();
        for component in entry_path.components() {
            match component {
                Component::Normal(value) => components.push(value.to_string_lossy().into_owned()),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err("Application update package contains an unsafe path".to_string());
                }
            }
        }
        if components.len() < 2 || components.iter().any(String::is_empty) {
            return Err("Invalid application update package directory structure".to_string());
        }
        let root = &components[0];
        if package_root.as_deref().is_some_and(|value| value != root) {
            return Err("Application update package must contain exactly one top-level directory".to_string());
        }
        package_root.get_or_insert_with(|| root.clone());
        let relative = &components[1..];
        let relative_name = relative.join("/");
        regular_file_count = regular_file_count.saturating_add(1);
        let size = entry.size();
        let destination = match relative_name.as_str() {
            name if name == binary_name && !seen_binary => {
                if size == 0 || size > 256 * 1024 * 1024 {
                    return Err("Invalid application updater size".to_string());
                }
                seen_binary = true;
                staging_dir.join(binary_name)
            }
            PORTABLE_APP_MANIFEST_FILE if !seen_manifest => {
                if size == 0 || size > 64 * 1024 {
                    return Err("Invalid application update marker size".to_string());
                }
                seen_manifest = true;
                staging_dir.join(PORTABLE_APP_MANIFEST_FILE)
            }
            CORE_VERSION_FILE if !seen_core_version => {
                if size == 0 || size > 1024 {
                    return Err("Invalid bundled kernel version file size in application update package".to_string());
                }
                seen_core_version = true;
                staging_dir.join(CORE_VERSION_FILE)
            }
            _ if relative.len() == 2
                && relative[0] == "cpa-core"
                && core_archive_name.is_none() =>
            {
                let filename = &relative[1];
                if !filename.starts_with("CLIProxyAPI_")
                    || !filename.ends_with(".tar.gz")
                    || filename.contains("_no-plugin")
                    || size == 0
                    || size > 512 * 1024 * 1024
                {
                    return Err("Invalid bundled kernel archive in application update package".to_string());
                }
                core_archive_name = Some(filename.clone());
                let core_staging_dir = staging_dir.join("cpa-core");
                fs::create_dir_all(&core_staging_dir)
                    .map_err(|error| format!("Failed to create bundled kernel staging directory: {error}"))?;
                core_staging_dir.join(filename)
            }
            _ => return Err(format!("Application update package contains an unknown file: {relative_name}")),
        };
        let mut output = File::create(&destination)
            .map_err(|error| format!("Failed to create application update staging file: {error}"))?;
        io::copy(&mut entry, &mut output)
            .map_err(|error| format!("Failed to extract application update file: {error}"))?;
        output
            .flush()
            .map_err(|error| format!("Failed to save application update staging file: {error}"))?;
    }
    if regular_file_count != 4
        || !seen_binary
        || !seen_manifest
        || !seen_core_version
        || core_archive_name.is_none()
    {
        return Err("Application update package is missing required files".to_string());
    }
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        staging_dir.join(binary_name),
        fs::Permissions::from_mode(0o755),
    )
    .map_err(|error| format!("Failed to set application updater permissions: {error}"))?;
    let manifest = fs::read_to_string(staging_dir.join(PORTABLE_APP_MANIFEST_FILE))
        .map_err(|error| format!("Failed to read application update marker: {error}"))?;
    let manifest = serde_json::from_str::<PortableAppManifest>(&manifest)
        .map_err(|error| format!("Failed to parse application update marker: {error}"))?;
    let expected_platform = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let display_platform = if cfg!(target_os = "macos") {
        "Darwin"
    } else {
        "Linux"
    };
    if manifest.schema_version != 1
        || manifest.application != variant.application_name()
        || manifest.platform != expected_platform
        || !manifest.auto_update
    {
        return Err("Invalid application update marker".to_string());
    }
    let expected_root = format!(
        "{}-v{}-{}-{}",
        variant.package_prefix(),
        manifest.version.trim().trim_start_matches('v'),
        display_platform,
        manifest.arch
    );
    if package_root.as_deref() != Some(expected_root.as_str()) {
        return Err("Application update package top-level directory does not match the version or architecture".to_string());
    }
    let core_version = fs::read_to_string(staging_dir.join(CORE_VERSION_FILE))
        .map_err(|error| format!("Failed to read bundled kernel version: {error}"))?;
    let core_version = core_version.trim().trim_start_matches('v');
    if core_version.is_empty()
        || !core_version
            .split('.')
            .all(|segment| !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err("Invalid bundled kernel version in application update package".to_string());
    }
    let expected_core_archive =
        format!("CLIProxyAPI_{core_version}_{expected_platform}_{}.tar.gz", manifest.arch);
    if core_archive_name.as_deref() != Some(expected_core_archive.as_str()) {
        return Err("Bundled kernel version or architecture mismatch in application update package".to_string());
    }
    Ok(PortablePackagePayload {
        manifest,
        core_archive_name,
    })
}

#[cfg(windows)]
pub(crate) fn stage_current_portable_core_payload(
    app_dir: &Path,
    staging_dir: &Path,
    arch: &str,
) -> Result<String, String> {
    let current_core_version = app_dir.join(CORE_VERSION_FILE);
    let core_version = fs::read_to_string(&current_core_version)
        .map_err(|error| format!("Failed to read current bundled kernel version: {error}"))?;
    let core_version = core_version.trim().trim_start_matches('v');
    if core_version.is_empty()
        || !core_version
            .split('.')
            .all(|segment| !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err("Current bundled kernel version is invalid and cannot support legacy update packages".to_string());
    }
    let core_archive_name = format!("CLIProxyAPI_{core_version}_windows_{arch}.zip");
    let current_core_archive = app_dir.join("cpa-core").join(&core_archive_name);
    if !current_core_archive.is_file() {
        return Err(format!(
            "Current portable version is missing bundled kernel archive {core_archive_name} and cannot support legacy update packages"
        ));
    }
    let staged_core_dir = staging_dir.join("cpa-core");
    fs::create_dir_all(&staged_core_dir)
        .map_err(|error| format!("Failed to create legacy update compatibility staging directory: {error}"))?;
    fs::copy(&current_core_version, staging_dir.join(CORE_VERSION_FILE))
        .map_err(|error| format!("Failed to stage current kernel version file: {error}"))?;
    fs::copy(
        current_core_archive,
        staged_core_dir.join(&core_archive_name),
    )
    .map_err(|error| format!("Failed to stage current bundled kernel archive: {error}"))?;
    Ok(core_archive_name)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn preflight_portable_update_directory(app_dir: &Path) -> Result<(), String> {
    if !app_dir.join(CORE_VERSION_FILE).is_file() || !app_dir.join("cpa-core").is_dir() {
        return Err("The current portable directory is incomplete. Download the latest full package to upgrade".to_string());
    }
    let probe = app_dir.join(format!(
        ".easycliproxy-update-write-test-{}",
        std::process::id()
    ));
    fs::write(&probe, b"update-write-test")
        .map_err(|error| format!("Application directory is not writable; automatic upgrade is unavailable: {error}"))?;
    fs::remove_file(&probe).map_err(|error| format!("Failed to clean up application update write test: {error}"))?;
    let core_probe = app_dir.join("cpa-core").join(format!(
        ".easycliproxy-update-write-test-{}",
        std::process::id()
    ));
    fs::write(&core_probe, b"update-write-test")
        .map_err(|error| format!("Bundled kernel directory is not writable; automatic upgrade is unavailable: {error}"))?;
    fs::remove_file(&core_probe)
        .map_err(|error| format!("Failed to clean up bundled kernel update write test: {error}"))?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn wait_for_windows_process_exit(
    process_id: u32,
    timeout: Duration,
) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_FAILED, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, WaitForSingleObject},
    };

    const SYNCHRONIZE_ACCESS: u32 = 0x0010_0000;
    let handle = unsafe { OpenProcess(SYNCHRONIZE_ACCESS, 0, process_id) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(87) {
            return Ok(());
        }
        return Err(format!("Failed to open legacy application process: {error}"));
    }
    let timeout_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
    let result = unsafe { WaitForSingleObject(handle, timeout_ms) };
    unsafe { CloseHandle(handle) };
    if result == WAIT_TIMEOUT {
        return Err("Timed out waiting for legacy application to exit".to_string());
    }
    if result == WAIT_FAILED {
        return Err(format!(
            "Failed while waiting for legacy application to exit: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn wait_for_portable_parent_exit(pid: u32, timeout: Duration) -> Result<(), String> {
    wait_for_windows_process_exit(pid, timeout)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn wait_for_portable_parent_exit(pid: u32, timeout: Duration) -> Result<(), String> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Err("Invalid application update parent process ID".to_string());
    }
    let deadline = Instant::now() + timeout;
    loop {
        let result = unsafe { libc::kill(pid as i32, 0) };
        if result != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            if error.raw_os_error() != Some(libc::EPERM) {
                return Err(format!("Failed to check legacy application process: {error}"));
            }
        }
        if Instant::now() >= deadline {
            return Err("Timed out waiting for legacy application to exit".to_string());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn validate_portable_update_descriptor(
    descriptor_path: &Path,
    descriptor: &PortableUpdateDescriptor,
) -> Result<(), String> {
    let work = validated_update_work_dir(&descriptor.work_dir)?;
    validate_descriptor_location(descriptor_path, &work)?;
    validate_portable_update_payload(descriptor, &work)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn validate_portable_update_payload(
    descriptor: &PortableUpdateDescriptor,
    work: &Path,
) -> Result<(), String> {
    if descriptor.parent_pid == 0
        || semver::Version::parse(descriptor.target_version.trim().trim_start_matches('v')).is_err()
        || !relaunch_args_are_safe(&descriptor.relaunch_args)
    {
        return Err("Invalid application update descriptor".to_string());
    }
    let variant = descriptor.variant();
    let binary_name = variant.binary_name();
    let app_dir = descriptor
        .current_exe
        .parent()
        .ok_or_else(|| "Invalid application update target path".to_string())?;
    if !descriptor.current_exe.is_absolute()
        || descriptor.current_exe != app_dir.join(binary_name)
        || descriptor.current_manifest != app_dir.join(PORTABLE_APP_MANIFEST_FILE)
        || descriptor.backup_exe != app_dir.join(variant.backup_binary_name())
        || descriptor.backup_manifest != app_dir.join(".portable-app.json.update-backup")
        || descriptor.current_core_version != app_dir.join(CORE_VERSION_FILE)
        || descriptor.backup_core_version != app_dir.join(".core-version.txt.update-backup")
    {
        return Err("Invalid application update target path".to_string());
    }
    let core_archive_name = descriptor
        .staged_core_archive
        .file_name()
        .ok_or_else(|| "Invalid application update bundled kernel filename".to_string())?;
    if descriptor.target_core_archive != app_dir.join("cpa-core").join(core_archive_name)
        || !core_archive_name
            .to_string_lossy()
            .starts_with("CLIProxyAPI_")
        || !core_archive_name
            .to_string_lossy()
            .ends_with(portable_update_core_archive_suffix())
        || descriptor.install_core_archive == descriptor.target_core_archive.is_file()
    {
        return Err("Invalid application update bundled kernel target path".to_string());
    }
    if descriptor.ack_path != descriptor.work_dir.join("update-started.ack") {
        return Err("Application update acknowledgement path is out of bounds".into());
    }
    for staged in [
        &descriptor.staged_exe,
        &descriptor.staged_manifest,
        &descriptor.staged_core_version,
        &descriptor.staged_core_archive,
    ] {
        let canonical = fs::canonicalize(staged)
            .map_err(|error| format!("Failed to read application update staging file: {error}"))?;
        if !canonical.starts_with(work) {
            return Err("Application update staging path is out of bounds".to_string());
        }
    }
    if descriptor.staged_exe
        != descriptor
            .work_dir
            .join("staging")
            .join(binary_name)
        || descriptor.staged_manifest
            != descriptor
                .work_dir
                .join("staging")
                .join(PORTABLE_APP_MANIFEST_FILE)
        || descriptor.staged_core_version
            != descriptor.work_dir.join("staging").join(CORE_VERSION_FILE)
        || descriptor.staged_core_archive
            != descriptor
                .work_dir
                .join("staging")
                .join("cpa-core")
                .join(core_archive_name)
    {
        return Err("Invalid application update staging path".to_string());
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn portable_update_core_archive_suffix() -> &'static str {
    if cfg!(windows) {
        ".zip"
    } else {
        ".tar.gz"
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn restore_portable_update_backup(
    descriptor: &PortableUpdateDescriptor,
) -> Result<(), String> {
    if !descriptor.backup_exe.is_file()
        || !descriptor.backup_manifest.is_file()
        || !descriptor.backup_core_version.is_file()
    {
        return Err("Application update backup is incomplete; cannot roll back".to_string());
    }
    if descriptor.current_exe.exists() {
        fs::remove_file(&descriptor.current_exe)
            .map_err(|error| format!("Failed to remove new application version: {error}"))?;
    }
    fs::rename(&descriptor.backup_exe, &descriptor.current_exe)
        .map_err(|error| format!("Failed to restore old application version: {error}"))?;
    if descriptor.current_manifest.exists() {
        fs::remove_file(&descriptor.current_manifest)
            .map_err(|error| format!("Failed to remove new portable version marker: {error}"))?;
    }
    fs::rename(&descriptor.backup_manifest, &descriptor.current_manifest)
        .map_err(|error| format!("Failed to restore old portable version marker: {error}"))?;
    if descriptor.current_core_version.exists() {
        fs::remove_file(&descriptor.current_core_version)
            .map_err(|error| format!("Failed to remove new kernel version file: {error}"))?;
    }
    fs::rename(
        &descriptor.backup_core_version,
        &descriptor.current_core_version,
    )
    .map_err(|error| format!("Failed to restore old kernel version file: {error}"))?;
    if descriptor.install_core_archive && descriptor.target_core_archive.exists() {
        fs::remove_file(&descriptor.target_core_archive)
            .map_err(|error| format!("Failed to remove new bundled kernel archive: {error}"))?;
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn replace_portable_update_files(
    descriptor: &PortableUpdateDescriptor,
) -> Result<(), String> {
    replace_portable_update_files_with_probe(descriptor, |_| Ok(()))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn replace_portable_update_files_with_probe<F>(
    descriptor: &PortableUpdateDescriptor,
    pre_swap_probe: F,
) -> Result<(), String>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    let app_dir = descriptor
        .current_exe
        .parent()
        .ok_or_else(|| "Invalid application update target path".to_string())?;
    let replacement_exe = app_dir.join(descriptor.variant().replacement_binary_name());
    let replacement_manifest = app_dir.join(".portable-app.json.update-new");
    let replacement_core_version = app_dir.join(".core-version.txt.update-new");
    let replacement_core_archive = app_dir.join(".cpa-core-archive.update-new");
    let _ = fs::remove_file(&replacement_exe);
    let _ = fs::remove_file(&replacement_manifest);
    let _ = fs::remove_file(&replacement_core_version);
    let _ = fs::remove_file(&replacement_core_archive);
    fs::copy(&descriptor.staged_exe, &replacement_exe)
        .map_err(|error| format!("Failed to prepare new application executable: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) =
            fs::set_permissions(&replacement_exe, fs::Permissions::from_mode(0o755))
        {
            let _ = fs::remove_file(&replacement_exe);
            return Err(format!(
                "Failed to set new application executable permissions: {error}"
            ));
        }
    }
    if let Err(error) = pre_swap_probe(&replacement_exe) {
        let _ = fs::remove_file(&replacement_exe);
        return Err(error);
    }
    if let Err(error) = fs::copy(&descriptor.staged_manifest, &replacement_manifest) {
        let _ = fs::remove_file(&replacement_exe);
        return Err(format!("Failed to prepare new portable version marker: {error}"));
    }
    if let Err(error) = fs::copy(&descriptor.staged_core_version, &replacement_core_version) {
        let _ = fs::remove_file(&replacement_exe);
        let _ = fs::remove_file(&replacement_manifest);
        return Err(format!("Failed to prepare new kernel version file: {error}"));
    }
    if descriptor.install_core_archive {
        if let Err(error) = fs::copy(&descriptor.staged_core_archive, &replacement_core_archive) {
            let _ = fs::remove_file(&replacement_exe);
            let _ = fs::remove_file(&replacement_manifest);
            let _ = fs::remove_file(&replacement_core_version);
            return Err(format!("Failed to prepare new bundled kernel archive: {error}"));
        }
    }

    let _ = fs::remove_file(&descriptor.backup_exe);
    let _ = fs::remove_file(&descriptor.backup_manifest);
    let _ = fs::remove_file(&descriptor.backup_core_version);
    if let Err(error) = fs::rename(&descriptor.current_exe, &descriptor.backup_exe) {
        let _ = fs::remove_file(&replacement_exe);
        let _ = fs::remove_file(&replacement_manifest);
        let _ = fs::remove_file(&replacement_core_version);
        let _ = fs::remove_file(&replacement_core_archive);
        return Err(format!("Failed to back up old application version: {error}"));
    }
    if let Err(error) = fs::rename(&descriptor.current_manifest, &descriptor.backup_manifest) {
        let _ = fs::rename(&descriptor.backup_exe, &descriptor.current_exe);
        let _ = fs::remove_file(&replacement_exe);
        let _ = fs::remove_file(&replacement_manifest);
        let _ = fs::remove_file(&replacement_core_version);
        let _ = fs::remove_file(&replacement_core_archive);
        return Err(format!("Failed to back up portable version marker: {error}"));
    }
    if let Err(error) = fs::rename(
        &descriptor.current_core_version,
        &descriptor.backup_core_version,
    ) {
        let _ = fs::rename(&descriptor.backup_manifest, &descriptor.current_manifest);
        let _ = fs::rename(&descriptor.backup_exe, &descriptor.current_exe);
        let _ = fs::remove_file(&replacement_exe);
        let _ = fs::remove_file(&replacement_manifest);
        let _ = fs::remove_file(&replacement_core_version);
        let _ = fs::remove_file(&replacement_core_archive);
        return Err(format!("Failed to back up old kernel version file: {error}"));
    }

    let replace_result = (|| -> Result<(), String> {
        fs::rename(&replacement_exe, &descriptor.current_exe)
            .map_err(|error| format!("Failed to replace application executable: {error}"))?;
        fs::rename(&replacement_manifest, &descriptor.current_manifest)
            .map_err(|error| format!("Failed to replace portable version marker: {error}"))?;
        fs::rename(&replacement_core_version, &descriptor.current_core_version)
            .map_err(|error| format!("Failed to replace kernel version file: {error}"))?;
        if descriptor.install_core_archive {
            fs::rename(&replacement_core_archive, &descriptor.target_core_archive)
                .map_err(|error| format!("Failed to install new bundled kernel archive: {error}"))?;
        }
        Ok(())
    })();
    if let Err(error) = replace_result {
        let _ = fs::remove_file(&replacement_exe);
        let _ = fs::remove_file(&replacement_manifest);
        let _ = fs::remove_file(&replacement_core_version);
        let _ = fs::remove_file(&replacement_core_archive);
        restore_portable_update_backup(descriptor)
            .map_err(|rollback| format!("{error}；{rollback}"))?;
        return Err(error);
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn cleanup_superseded_bundled_core_archives(descriptor: &PortableUpdateDescriptor) {
    let Some(core_dir) = descriptor.target_core_archive.parent() else {
        return;
    };
    let Some(current_name) = descriptor
        .target_core_archive
        .file_name()
        .and_then(|value| value.to_str())
    else {
        return;
    };
    let Ok(entries) = fs::read_dir(core_dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_file()
            && name != current_name
            && name.starts_with("CLIProxyAPI_")
            && name.ends_with(portable_update_core_archive_suffix())
            && !name.contains("_no-plugin")
        {
            if let Err(error) = fs::remove_file(&path) {
                eprintln!(
                    "Failed to clean up old bundled kernel archive {}: {error}",
                    path_to_string(&path)
                );
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn cleanup_portable_update_payload(
    descriptor_path: &Path,
    descriptor: &PortableUpdateDescriptor,
) {
    let _ = fs::remove_file(descriptor.work_dir.join(if cfg!(windows) {
        "update.zip"
    } else {
        "update.tar.gz"
    }));
    let _ = fs::remove_dir_all(descriptor.work_dir.join("staging"));
    let _ = fs::remove_file(&descriptor.ack_path);
    let _ = fs::remove_file(portable_update_helper_ack_path(&descriptor.work_dir));
    let _ = fs::remove_file(descriptor_path);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn spawn_portable_rollback(descriptor: &PortableUpdateDescriptor) {
    let mut rollback = Command::new(&descriptor.current_exe);
    rollback.args(&descriptor.relaunch_args);
    if descriptor.preserve_core {
        rollback.arg("--preserve-core");
    }
    rollback
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_background_command(&mut rollback);
    let _ = rollback.spawn();
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn run_portable_file_update_helper(
    descriptor_path: &Path,
    descriptor: PortableUpdateDescriptor,
) -> Result<(), String> {
    validate_portable_update_descriptor(descriptor_path, &descriptor)?;
    acknowledge_portable_update_helper_start(&descriptor.work_dir)?;
    if let Err(error) =
        wait_for_portable_parent_exit(descriptor.parent_pid, Duration::from_secs(120))
    {
        cleanup_portable_update_payload(descriptor_path, &descriptor);
        return Err(error);
    }

    if let Err(error) = replace_portable_update_files(&descriptor) {
        spawn_portable_rollback(&descriptor);
        cleanup_portable_update_payload(descriptor_path, &descriptor);
        return Err(error);
    }

    let _ = fs::remove_file(&descriptor.ack_path);
    let mut command = Command::new(&descriptor.current_exe);
    command.args(&descriptor.relaunch_args);
    if descriptor.preserve_core {
        command.arg("--preserve-core");
    }
    command
        .arg("--portable-update-ack")
        .arg(&descriptor.ack_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_background_command(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            restore_portable_update_backup(&descriptor)?;
            spawn_portable_rollback(&descriptor);
            cleanup_portable_update_payload(descriptor_path, &descriptor);
            return Err(format!("Failed to start new application version: {error}"));
        }
    };

    let confirmed = wait_for_update_runtime_ack(
        &mut child, &descriptor.ack_path, &descriptor.target_version, Duration::from_secs(60),
    ).is_ok();

    if confirmed {
        let _ = fs::remove_file(&descriptor.backup_exe);
        let _ = fs::remove_file(&descriptor.backup_manifest);
        let _ = fs::remove_file(&descriptor.backup_core_version);
        cleanup_superseded_bundled_core_archives(&descriptor);
        cleanup_portable_update_payload(descriptor_path, &descriptor);
        return Ok(());
    }

    let _ = child.kill();
    let _ = child.wait();
    restore_portable_update_backup(&descriptor)?;
    spawn_portable_rollback(&descriptor);
    cleanup_portable_update_payload(descriptor_path, &descriptor);
    Err(format!(
        "New application version {} did not confirm startup within 60 seconds; rolled back",
        descriptor.target_version
    ))
}

#[cfg(any(windows, target_os = "linux"))]
pub fn run_portable_update_helper(descriptor_path: &Path) -> Result<(), String> {
    let descriptor = serde_json::from_slice::<PortableUpdateDescriptor>(
        &fs::read(descriptor_path).map_err(|error| format!("Failed to read application update descriptor: {error}"))?,
    )
    .map_err(|error| format!("Failed to parse application update descriptor: {error}"))?;
    run_portable_file_update_helper(descriptor_path, descriptor)
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_update_command_timeout(command: &Command) -> Duration {
    let program = command.get_program();
    if program == "diskutil" {
        return Duration::from_secs(10);
    }
    if program == "hdiutil"
        && command
            .get_args()
            .next()
            .is_some_and(|arg| arg == "detach")
    {
        return Duration::from_secs(15);
    }
    Duration::from_secs(120)
}

// Commands can leave descendants holding their output pipes after exiting. Read
// nonblocking pipes on the calling thread so the same deadline covers both the
// process and EOF, without leaving detached reader threads behind.
#[cfg(unix)]
fn set_macos_update_pipe_nonblocking(pipe: &impl std::os::fd::AsRawFd) -> std::io::Result<()> {
    let fd = pipe.as_raw_fd();
    // SAFETY: the pipe owns a live descriptor for the duration of both calls.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(any(unix, test))]
pub(crate) fn drain_macos_update_output(
    pipe: &mut impl std::io::Read,
    output: &mut Vec<u8>,
) -> std::io::Result<bool> {
    let mut buffer = [0; 4096];
    // Bound both retained diagnostics and work per poll. A continuously writing
    // process must not starve the other pipe or the deadline check.
    for _ in 0..16 {
        match pipe.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                let keep = count.min((64 * 1024usize).saturating_sub(output.len()));
                output.extend_from_slice(&buffer[..keep]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

#[cfg(any(target_os = "macos", all(unix, test)))]
pub(crate) fn run_macos_update_command_with_timeout(
    command: &mut Command,
    action: &str,
    timeout: Duration,
) -> Result<(), String> {
    use std::os::unix::process::CommandExt;

    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("Failed to {action}: {error}"))?;
    let mut stdout = child.stdout.take().expect("stdout was piped");
    let mut stderr = child.stderr.take().expect("stderr was piped");
    let mut stdout_bytes = Vec::new();
    let mut stderr_bytes = Vec::new();
    let deadline = Instant::now() + timeout;
    let result = (|| -> Result<_, String> {
        set_macos_update_pipe_nonblocking(&stdout)
            .and_then(|_| set_macos_update_pipe_nonblocking(&stderr))
            .map_err(|error| format!("Failed to read {action} output: {error}"))?;
        let mut status = None;
        let mut stdout_eof = false;
        let mut stderr_eof = false;
        loop {
            if !stdout_eof {
                stdout_eof = drain_macos_update_output(&mut stdout, &mut stdout_bytes)
                    .map_err(|error| format!("Failed to read {action} output: {error}"))?;
            }
            if !stderr_eof {
                stderr_eof = drain_macos_update_output(&mut stderr, &mut stderr_bytes)
                    .map_err(|error| format!("Failed to read {action} output: {error}"))?;
            }
            if status.is_none() {
                status = child
                    .try_wait()
                    .map_err(|error| format!("Failed to {action}: {error}"))?;
            }
            if stdout_eof && stderr_eof {
                if let Some(status) = status {
                    return Ok(status);
                }
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Failed to {action}: timed out after {}s",
                    timeout.as_secs_f64()
                ));
            }
            thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        // The group is private to this command. Kill descendants too, including
        // when the direct child has already exited but a pipe is still open.
        // SAFETY: spawn succeeded with process_group(0), so this is its group ID.
        unsafe {
            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = result?;
    if status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let details = [stderr.trim(), stdout.trim()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    Err(format!("Failed to {action} ({status}): {details}"))
}

#[cfg(target_os = "macos")]
fn run_macos_update_command(command: &mut Command, action: &str) -> Result<(), String> {
    let timeout = macos_update_command_timeout(command);
    run_macos_update_command_with_timeout(command, action, timeout)
}

#[cfg(target_os = "macos")]
pub(crate) fn stage_macos_application_from_dmg(
    dmg_path: &Path,
    work_dir: &Path,
    staged_app: &Path,
) -> Result<(), String> {
    stage_macos_application_from_dmg_with_commands(
        dmg_path,
        work_dir,
        staged_app,
        run_macos_update_command,
        thread::sleep,
    )
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn stage_macos_application_from_dmg_with_commands(
    dmg_path: &Path,
    work_dir: &Path,
    staged_app: &Path,
    mut run: impl FnMut(&mut Command, &str) -> Result<(), String>,
    mut wait: impl FnMut(Duration),
) -> Result<(), String> {
    let mount_dir = work_dir.join("mount");
    fs::create_dir_all(&mount_dir).map_err(|error| format!("Failed to create DMG mount directory: {error}"))?;
    let mut attach = Command::new("hdiutil");
    attach
        .arg("attach")
        .arg(dmg_path)
        .args(["-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mount_dir);
    run(&mut attach, "Mount application update DMG")?;

    let source_app = mount_dir.join("EasyCLIProxyAPI.app");
    let stage_result = (|| -> Result<(), String> {
        if !source_app.is_dir() {
            return Err("Application update DMG is missing EasyCLIProxyAPI.app".to_string());
        }
        let staging_parent = staged_app
            .parent()
            .ok_or_else(|| "Invalid application update staging path".to_string())?;
        fs::create_dir_all(staging_parent)
            .map_err(|error| format!("Failed to create application update staging directory: {error}"))?;
        let mut ditto = Command::new("ditto");
        ditto.arg(&source_app).arg(staged_app);
        run(&mut ditto, "Stage new macOS application")?;
        let mut codesign = Command::new("codesign");
        codesign
            .args(["--verify", "--deep", "--strict"])
            .arg(staged_app);
        run(&mut codesign, "Verify new macOS application signature")?;
        let mut gatekeeper = Command::new("spctl");
        gatekeeper
            .args(["--assess", "--type", "execute", "--verbose=2"])
            .arg(staged_app);
        run(&mut gatekeeper, "Verify new macOS application system trust status")
    })();

    match eject_macos_update_dmg_with_commands(&mount_dir, &mut run, &mut wait) {
        Ok(()) => {
            let _ = fs::remove_dir(&mount_dir);
        }
        Err(error) => {
            // A successfully staged app no longer depends on the read-only DMG.
            // Preserve staging errors, but never fail an update just for cleanup.
            eprintln!("Application update DMG cleanup deferred: {error}");
        }
    }
    stage_result
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn eject_macos_update_dmg_with_commands(
    mount_dir: &Path,
    mut run: impl FnMut(&mut Command, &str) -> Result<(), String>,
    mut wait: impl FnMut(Duration),
) -> Result<(), String> {
    let mut last_error = String::new();
    // Spotlight or security scanning can briefly hold the newly mounted image busy.
    // However, if diskutil times out (e.g. wedged storagekitd XPC daemon), skip
    // remaining diskutil attempts and immediately fall back to hdiutil detach.
    for attempt in 0..3 {
        if attempt > 0 {
            wait(Duration::from_millis(500));
        }
        let mut eject = Command::new("diskutil");
        eject.arg("eject").arg(mount_dir);
        match run(&mut eject, "Eject application update DMG") {
            Ok(()) => return Ok(()),
            Err(error) => {
                if error.contains("Unable to find disk")
                    || error.contains("Failed to find disk")
                {
                    return Ok(());
                }
                let stop_retrying = error.contains("timed out");
                last_error = error;
                if stop_retrying {
                    break;
                }
            }
        }
    }

    // Compatibility fallback, limited to this updater's private read-only mount.
    let mut detach = Command::new("hdiutil");
    detach.args(["detach", "-force"]).arg(mount_dir);
    run(&mut detach, "Force unmount application update DMG")
        .map_err(|error| format!("{last_error}; {error}"))
}

#[cfg(target_os = "macos")]
fn cleanup_macos_update_dmg(work_dir: &Path) {
    cleanup_macos_update_dmg_with_commands(work_dir, run_macos_update_command, thread::sleep);
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn cleanup_macos_update_dmg_with_commands(
    work_dir: &Path,
    run: impl FnMut(&mut Command, &str) -> Result<(), String>,
    wait: impl FnMut(Duration),
) {
    let mount_dir = work_dir.join("mount");
    if mount_dir.exists() {
        if let Err(error) = eject_macos_update_dmg_with_commands(&mount_dir, run, wait) {
            if fs::remove_dir(&mount_dir).is_err() {
                eprintln!("Application update DMG cleanup deferred: {error}");
                return;
            }
        } else {
            let _ = fs::remove_dir(&mount_dir);
        }
    }
    let _ = fs::remove_file(work_dir.join("update.dmg"));
}

#[cfg(target_os = "macos")]
pub(crate) fn validate_macos_staged_application(
    staged_app: &Path,
    pending: &PendingAppUpdate,
) -> Result<(), String> {
    let manifest_path = staged_app
        .join("Contents")
        .join("Resources")
        .join(PORTABLE_APP_MANIFEST_FILE);
    let contents = fs::read_to_string(&manifest_path)
        .map_err(|error| format!("Failed to read new macOS automatic update marker: {error}"))?;
    let manifest = serde_json::from_str::<PortableAppManifest>(&contents)
        .map_err(|error| format!("Failed to parse new macOS automatic update marker: {error}"))?;
    if manifest.schema_version != 1
        || manifest.application != "EasyCLIProxyAPI"
        || manifest.platform != "darwin"
        || manifest.arch != pending.arch
        || !manifest.auto_update
        || normalize_version(&manifest.version) != normalize_version(&pending.version)
    {
        return Err("New macOS application marker does not match the update target".to_string());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_application_bundle_from_executable(
    executable: &Path,
) -> Result<PathBuf, String> {
    let macos_dir = executable
        .parent()
        .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("MacOS"))
        .ok_or_else(|| "Current executable is not inside a standard macOS application bundle".to_string())?;
    let contents_dir = macos_dir
        .parent()
        .filter(|path| path.file_name().and_then(|name| name.to_str()) == Some("Contents"))
        .ok_or_else(|| "Current executable is not inside a standard macOS application bundle".to_string())?;
    let app = contents_dir
        .parent()
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("app"))
        .ok_or_else(|| "Current executable is not inside a standard macOS application bundle".to_string())?;
    Ok(app.to_path_buf())
}

#[cfg(target_os = "macos")]
pub(crate) fn preflight_macos_update_directory(current_app: &Path) -> Result<(), String> {
    if !current_app.is_dir() {
        return Err("Current macOS application bundle does not exist".to_string());
    }
    let app_parent = current_app
        .parent()
        .ok_or_else(|| "macOS application bundle has no parent directory".to_string())?;
    let probe = app_parent.join(format!(
        ".easycliproxy-update-write-test-{}",
        std::process::id()
    ));
    fs::write(&probe, b"update-write-test")
        .map_err(|error| format!("macOS application directory is not writable; automatic upgrade is unavailable: {error}"))?;
    fs::remove_file(&probe).map_err(|error| format!("Failed to clean up application update write test: {error}"))
}

#[cfg(target_os = "macos")]
pub(crate) fn validate_macos_update_descriptor(
    descriptor_path: &Path,
    descriptor: &MacosUpdateDescriptor,
) -> Result<(), String> {
    let work = validated_update_work_dir(&descriptor.work_dir)?;
    validate_descriptor_location(descriptor_path, &work)?;
    validate_macos_update_payload(descriptor, &work)
}

#[cfg(target_os = "macos")]
fn validate_macos_update_payload(descriptor: &MacosUpdateDescriptor, work: &Path) -> Result<(), String> {
    if descriptor.parent_pid == 0
        || semver::Version::parse(descriptor.target_version.trim().trim_start_matches('v')).is_err()
        || !descriptor.current_app.is_absolute()
        || descriptor
            .current_app
            .extension()
            .and_then(|value| value.to_str())
            != Some("app")
    {
        return Err("Invalid macOS application update descriptor".to_string());
    }
    let app_parent = descriptor
        .current_app
        .parent()
        .ok_or_else(|| "Invalid macOS application update target path".to_string())?;
    if descriptor.backup_app != app_parent.join(".EasyCLIProxyAPI.app.update-backup")
        || descriptor.executable_relative_path.is_absolute()
        || descriptor
            .executable_relative_path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
        || !descriptor
            .executable_relative_path
            .starts_with(Path::new("Contents").join("MacOS"))
    {
        return Err("Invalid macOS application update target path".to_string());
    }
    let canonical_staged_app = fs::canonicalize(&descriptor.staged_app)
        .map_err(|error| format!("Failed to read new macOS application path: {error}"))?;
    if descriptor.staged_app
            != descriptor
                .work_dir
                .join("staging")
                .join("EasyCLIProxyAPI.app")
        || !canonical_staged_app.starts_with(work)
        || descriptor.ack_path != descriptor.work_dir.join("update-started.ack")
    {
        return Err("macOS application update staging path is out of bounds".to_string());
    }
    if !descriptor
        .current_app
        .join(&descriptor.executable_relative_path)
        .is_file()
        || !descriptor
            .staged_app
            .join(&descriptor.executable_relative_path)
            .is_file()
    {
        return Err("macOS application update executable is missing".to_string());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn restore_macos_update_backup(
    descriptor: &MacosUpdateDescriptor,
) -> Result<(), String> {
    if !descriptor.backup_app.is_dir() {
        return Err("macOS application update backup is incomplete; cannot roll back".to_string());
    }
    if descriptor.current_app.exists() {
        fs::remove_dir_all(&descriptor.current_app)
            .map_err(|error| format!("Failed to remove new macOS application: {error}"))?;
    }
    fs::rename(&descriptor.backup_app, &descriptor.current_app)
        .map_err(|error| format!("Failed to restore old macOS application: {error}"))
}

#[cfg(target_os = "macos")]
pub(crate) fn replace_macos_application(descriptor: &MacosUpdateDescriptor) -> Result<(), String> {
    let app_parent = descriptor
        .current_app
        .parent()
        .ok_or_else(|| "Invalid macOS application update target path".to_string())?;
    let replacement_app = app_parent.join(".EasyCLIProxyAPI-update-new.app");
    let legacy_replacement_app = app_parent.join(".EasyCLIProxyAPI.app.update-new");
    if legacy_replacement_app.exists() {
        fs::remove_dir_all(&legacy_replacement_app)
            .map_err(|error| format!("Failed to clean up legacy macOS update staging data: {error}"))?;
    }
    if replacement_app.exists() {
        fs::remove_dir_all(&replacement_app)
            .map_err(|error| format!("Failed to clean up old macOS update staging data: {error}"))?;
    }
    let mut ditto = Command::new("ditto");
    ditto.arg(&descriptor.staged_app).arg(&replacement_app);
    run_macos_update_command(&mut ditto, "Prepare new macOS application")?;
    let mut codesign = Command::new("codesign");
    codesign
        .args(["--verify", "--deep", "--strict"])
        .arg(&replacement_app);
    if let Err(error) = run_macos_update_command(&mut codesign, "Verify replacement macOS application signature")
    {
        let _ = fs::remove_dir_all(&replacement_app);
        return Err(error);
    }
    let mut gatekeeper = Command::new("spctl");
    gatekeeper
        .args(["--assess", "--type", "execute", "--verbose=2"])
        .arg(&replacement_app);
    if let Err(error) =
        run_macos_update_command(&mut gatekeeper, "Verify replacement macOS application system trust status")
    {
        let _ = fs::remove_dir_all(&replacement_app);
        return Err(error);
    }
    if descriptor.backup_app.exists() {
        fs::remove_dir_all(&descriptor.backup_app)
            .map_err(|error| format!("Failed to clean up old macOS application backup: {error}"))?;
    }
    fs::rename(&descriptor.current_app, &descriptor.backup_app)
        .map_err(|error| format!("Failed to back up old macOS application: {error}"))?;
    if let Err(error) = fs::rename(&replacement_app, &descriptor.current_app) {
        let _ = fs::rename(&descriptor.backup_app, &descriptor.current_app);
        let _ = fs::remove_dir_all(&replacement_app);
        return Err(format!("Failed to replace macOS application: {error}"));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn cleanup_macos_update_payload(descriptor_path: &Path, descriptor: &MacosUpdateDescriptor) {
    cleanup_macos_update_dmg(&descriptor.work_dir);
    let _ = fs::remove_dir_all(descriptor.work_dir.join("staging"));
    let _ = fs::remove_file(&descriptor.ack_path);
    let _ = fs::remove_file(portable_update_helper_ack_path(&descriptor.work_dir));
    let _ = fs::remove_file(descriptor_path);
    let _ = fs::remove_dir(&descriptor.work_dir);
}

#[cfg(target_os = "macos")]
pub fn run_portable_update_helper(descriptor_path: &Path) -> Result<(), String> {
    let bytes = fs::read(descriptor_path)
        .map_err(|error| format!("Failed to read application update descriptor: {error}"))?;
    let descriptor = serde_json::from_slice::<UpdateDescriptor>(&bytes)
        .map_err(|error| format!("Failed to parse application update descriptor: {error}"))?;
    let descriptor = match descriptor {
        UpdateDescriptor::Portable(portable) => {
            return run_portable_file_update_helper(descriptor_path, portable);
        }
        UpdateDescriptor::Macos(macos) => macos,
    };
    validate_macos_update_descriptor(descriptor_path, &descriptor)?;
    acknowledge_portable_update_helper_start(&descriptor.work_dir)?;
    if let Err(error) =
        wait_for_portable_parent_exit(descriptor.parent_pid, Duration::from_secs(120))
    {
        cleanup_macos_update_payload(descriptor_path, &descriptor);
        return Err(error);
    }
    if let Err(error) = replace_macos_application(&descriptor) {
        let rollback_exe = descriptor
            .current_app
            .join(&descriptor.executable_relative_path);
        let mut rollback = Command::new(rollback_exe);
        if descriptor.preserve_core { rollback.arg("--preserve-core"); }
        let _ = rollback.spawn();
        cleanup_macos_update_payload(descriptor_path, &descriptor);
        return Err(error);
    }

    let current_exe = descriptor
        .current_app
        .join(&descriptor.executable_relative_path);
    let _ = fs::remove_file(&descriptor.ack_path);
    let mut command = Command::new(&current_exe);
    if descriptor.preserve_core {
        command.arg("--preserve-core");
    }
    command
        .arg("--portable-update-ack")
        .arg(&descriptor.ack_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            restore_macos_update_backup(&descriptor)?;
            let rollback_exe = descriptor
                .current_app
                .join(&descriptor.executable_relative_path);
            let mut rollback = Command::new(rollback_exe);
            if descriptor.preserve_core { rollback.arg("--preserve-core"); }
            let _ = rollback.spawn();
            cleanup_macos_update_payload(descriptor_path, &descriptor);
            return Err(format!("Failed to start new macOS application: {error}"));
        }
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if descriptor.ack_path.is_file() {
            let _ = fs::remove_dir_all(&descriptor.backup_app);
            cleanup_macos_update_payload(descriptor_path, &descriptor);
            return Ok(());
        }
        if child
            .try_wait()
            .map_err(|error| format!("Failed to check new macOS application status: {error}"))?
            .is_some()
        {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    let _ = child.kill();
    let _ = child.wait();
    restore_macos_update_backup(&descriptor)?;
    let rollback_exe = descriptor
        .current_app
        .join(&descriptor.executable_relative_path);
    let mut rollback = Command::new(rollback_exe);
    if descriptor.preserve_core { rollback.arg("--preserve-core"); }
    let _ = rollback.spawn();
    cleanup_macos_update_payload(descriptor_path, &descriptor);
    Err(format!(
        "New application version {} did not confirm startup within 60 seconds; rolled back",
        descriptor.target_version
    ))
}

pub use ecpa_core::portable_update_ack_argument;

const GUI_RELEASES_API_URL: &str =
    "https://api.github.com/repos/router-for-me/EasyCLIProxyAPI/releases?per_page=100";
const GUI_RELEASES_ATOM_URL: &str =
    "https://github.com/router-for-me/EasyCLIProxyAPI/releases.atom";

/// Lists selectable update channels: the two built-ins plus one entry per
/// `preview-*` release tag. Network failures fall back to the built-ins so the
/// picker always renders.
#[ecpa_macros::ecpa_command]
pub(crate) async fn list_update_channels(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<Vec<String>, String> {
    let config = gui_config_state.snapshot()?;
    let source = config.selected_download_candidate();
    validate_version_download_source(&source, configured_gitcode_gui_repository().is_some())?;
    let mut channels = vec!["stable".to_string(), "preview".to_string()];
    let selected_channel = normalize_update_channel(&config.update_channel);
    if !channels.contains(&selected_channel) {
        channels.push(selected_channel);
    }
    // GitCode has no preview channel catalog. Keep local choices without
    // querying another source for the missing metadata.
    if source.source == VersionDownloadSource::Gitcode {
        return Ok(channels);
    }
    let proxy_url = config.proxy_url.clone();
    let client = build_http_client_with_proxy(
        reqwest::Client::builder()
            .redirect(release_https_redirect_policy_with_mirrors(
                &config.custom_download_mirrors,
            ))
            .connect_timeout(Duration::from_secs(6))
            .read_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(15)),
        &proxy_url,
        "Failed to create channel list client",
    )?;
    if let Ok(response) = client
        .get(version_source_url(&source, GUI_RELEASES_API_URL))
        .header(reqwest::header::USER_AGENT, "EasyCLIProxyAPI")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
    {
        if response.status().is_success() {
            if let Ok(releases) = response.json::<Vec<serde_json::Value>>().await {
                for release in releases {
                    let Some(tag) = release.get("tag_name").and_then(|value| value.as_str()) else {
                        continue;
                    };
                    if tag.starts_with("preview-") && update_channel_tag(tag).is_some() {
                        channels.push(tag.to_string());
                    }
                }
            }
        }
    }
    channels.sort();
    channels.dedup();
    // Keep built-ins first, then extras alphabetically.
    channels.sort_by(|a, b| {
        let rank = |value: &str| match value {
            "stable" => 0,
            "preview" => 1,
            _ => 2,
        };
        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });
    Ok(channels)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_update_channel(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<String, String> {
    let config = gui_config_state.snapshot()?;
    Ok(normalize_update_channel(&config.update_channel))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_update_channel(
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
    channel: String,
) -> Result<String, String> {
    let channel = normalize_update_channel(&channel);
    gui_config_state.set_update_channel(&channel)?;
    Ok(channel)
}

