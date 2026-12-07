use super::app_version_series::{
    is_preview_package, preview_display_coordinate, preview_stamp, preview_version_stamp,
    AppVersionBaselines, AppVersionSeries,
};
use super::*;
use ecpa_core::fetch_agent_models_basic as fetch_agent_models;

pub(crate) const PORTABLE_UPDATE_HELPER_ACK_FILE: &str = "update-helper-started.ack";
const PORTABLE_UPDATE_HELPER_START_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const PREVIEW_CHANNEL_MARKER: &str = "preview";
const METADATA_CACHE_TTL: Duration = Duration::from_secs(45);
const MAX_CACHE_ENTRIES: usize = 32;
const MAX_RELEASE_REDIRECTS: usize = 10;
const IO_BUF_SIZE: usize = 256 * 1024;
const GUI_RELEASES_API_URL: &str =
    "https://api.github.com/repos/router-for-me/EasyCLIProxyAPI/releases?per_page=100";
const GUI_RELEASES_ATOM_URL: &str =
    "https://github.com/router-for-me/EasyCLIProxyAPI/releases.atom";
const HEADLESS_SELF_UPDATE_DISABLED: &str =
    "In-app self-update is disabled in headless WebUI mode; update the ecpa-web binary or container image instead";
const GITCODE_UNAVAILABLE_ERR: &str =
    "This build does not include complete GitCode application and kernel mirror sources";

pub use ecpa_core::portable_update_ack_argument;

#[derive(Clone, Hash, PartialEq, Eq)]
struct ManifestCacheKey {
    channel: String,
    source_key: String,
    proxy_url: String,
}

#[derive(Clone)]
struct CachedManifest {
    fetched_at: Instant,
    manifest: PortableUpdateManifest,
    resolved_source: VersionDownloadCandidate,
}

static MANIFEST_CACHE: LazyLock<Mutex<HashMap<ManifestCacheKey, CachedManifest>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static PREVIEW_TAGS_CACHE: LazyLock<Mutex<HashMap<(String, String), (Instant, Vec<String>)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn invalidate_metadata_caches() {
    if let Ok(mut c) = MANIFEST_CACHE.lock() { c.clear(); }
    if let Ok(mut c) = PREVIEW_TAGS_CACHE.lock() { c.clear(); }
}

fn release_tag_from_url(url: &str) -> &str {
    url.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

pub(crate) fn is_trusted_release_redirect(url: &reqwest::Url, custom_mirrors: &[String]) -> bool {
    let host = url.host_str();
    let trusted_host = matches!(
        host,
        Some(
            "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
                | "api.gitcode.com" | "gitcode.com" | "file-cdn.gitcode.com"
                | "gh-proxy.com" | "ghfast.top"
        )
    ) || host.is_some_and(|h| {
        custom_mirrors.iter().filter_map(|m| reqwest::Url::parse(m).ok()).any(|u| u.host_str() == Some(h))
    });
    url.scheme() == "https" && url.port().is_none() && url.username().is_empty() && url.password().is_none() && trusted_host
}

fn release_http_client(proxy_url: &str, prefix: &str) -> Result<reqwest::Client, String> {
    shared_http_client(proxy_url, false, false)
        .map_err(|e| format!("{prefix}: {}", e.strip_prefix("Failed to create HTTP client: ").unwrap_or(&e)))
}

async fn send_release_get(
    client: &reqwest::Client,
    initial_url: &str,
    custom_mirrors: &[String],
    timeout: Option<Duration>,
    mut configure: impl FnMut(reqwest::RequestBuilder, bool) -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, reqwest::Error> {
    let mut current_url = initial_url.to_string();
    for hop in 0..=MAX_RELEASE_REDIRECTS {
        let mut req = client.get(&current_url);
        if let Some(limit) = timeout { req = req.timeout(limit); }
        let response = configure(req, hop == 0).send().await?;
        if !response.status().is_redirection() || hop == MAX_RELEASE_REDIRECTS { return Ok(response); }
        let Some(next) = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|loc| reqwest::Url::parse(&current_url).ok()?.join(loc).ok())
            .filter(|u| is_trusted_release_redirect(u, custom_mirrors))
        else {
            return Ok(response);
        };
        current_url = next.into();
    }
    unreachable!()
}

#[derive(Serialize, Deserialize)]
struct UpdateRuntimeAck {
    schema_version: u32,
    version: String,
    gui_pid: u32,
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
        ensure!(child.try_wait().map_err(|e| e.to_string())?.is_none(), "New application exited before runtime acceptance");
        if let Ok(bytes) = fs::read(ack_path) {
            if let Ok(ack) = serde_json::from_slice::<UpdateRuntimeAck>(&bytes) {
                if ack.schema_version == 1
                    && normalize_version(&ack.version) == normalize_version(version)
                    && ack.gui_pid == child.id()
                    && ack.core.as_ref().is_none_or(|c| c.pid > 0)
                {
                    return Ok(());
                }
            }
        }
        ensure!(Instant::now() < deadline, "Timed out waiting for the updated application to accept its runtime");
        thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn probe_updated_core_runtime(
    process_state: &CoreProcessState,
    config: &GuiConfigFile,
) -> Result<(u32, usize), String> {
    retry_core_operation(6, Duration::from_millis(500), || {
        let status = current_core_status(Some(process_state), Some(config.port))?;
        ensure!(status.ready, "Updated kernel is not ready");
        let core_pid = status.process_id.ok_or("Updated kernel PID is missing")?;
        let binary = status.binary_path.ok_or("Updated kernel executable is missing")?;
        ensure!(
            process_executable_path(core_pid).is_some_and(|p| executable_paths_match(Path::new(&binary), &p)),
            "Updated kernel process identity changed"
        );
        let models = crate::runtime::async_runtime::block_on(fetch_agent_models(
            config.port, effective_agent_api_key(config),
        ))?;
        ensure!(is_process_alive(core_pid), "Updated kernel exited during acceptance");
        Ok((core_pid, models.len()))
    })
}

pub(crate) fn acknowledge_update_runtime(
    ack_path: &Path,
    process_state: &CoreProcessState,
    config: &GuiConfigFile,
    core_expected: bool,
) -> Result<(), String> {
    acknowledge_update_runtime_with_probe(ack_path, core_expected, || probe_updated_core_runtime(process_state, config))
}

pub fn acknowledge_update_runtime_with_probe(
    ack_path: &Path,
    core_expected: bool,
    probe: impl FnOnce() -> Result<(u32, usize), String>,
) -> Result<(), String> {
    let core = if core_expected {
        let (pid, model_count) = probe()?;
        ensure!(pid > 0, "Updated kernel readiness probe returned no process");
        Some(UpdateRuntimeCore { pid, model_count })
    } else {
        None
    };
    let ack = UpdateRuntimeAck {
        schema_version: 1, version: crate::app_version().to_string(), gui_pid: std::process::id(), core,
    };
    let bytes = serde_json::to_vec(&ack).map_err(|e| e.to_string())?;
    let temporary = ack_path.with_extension("pending");
    fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    fs::rename(&temporary, ack_path).map_err(|e| e.to_string())
}

pub(crate) fn deserialize_release_notes<'de, D>(deserializer: D) -> Result<HashMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let mut notes = HashMap::new();
    if let Some(translations) = value.as_object() {
        for locale in ["zh-CN", "zh-TW", "en", "ja", "ru", "pt-BR"] {
            if let Some(text) = translations.get(locale).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                notes.insert(locale.to_string(), text.to_string());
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
    if !target.pre.is_empty() { return Vec::new(); }
    let mut entries: Vec<_> = history
        .iter()
        .filter_map(|(ver, notes)| {
            let v = semver::Version::parse(ver).ok()?;
            if !v.pre.is_empty() || !v.build.is_empty() || !v.cmp_precedence(&current).is_gt() || !v.cmp_precedence(&target).is_lt() {
                return None;
            }
            let notes = deserialize_release_notes(notes).ok()?;
            (!notes.is_empty()).then_some((v, notes))
        })
        .collect();
    entries.sort_unstable_by(|(l, _), (r, _)| r.cmp(l));
    entries.into_iter().map(|(v, release_notes)| SkippedReleaseNotes { version: v.to_string(), release_notes }).collect()
}

pub(crate) fn gitcode_version_source_available() -> bool {
    configured_gitcode_gui_repository().is_some() && configured_gitcode_core_repository().is_some()
}

fn version_source_settings(config: &GuiConfigFile) -> VersionSourceSettings {
    VersionSourceSettings {
        source: config.selected_download_candidate().key(),
        gitcode_available: gitcode_version_source_available(),
        custom_mirrors: config.custom_download_mirrors.clone(),
    }
}

fn update_version_source(
    state: &GuiConfigState,
    mutate: impl FnOnce(&mut GuiConfigFile) -> Result<(), String>,
) -> Result<VersionSourceSettings, String> {
    let config = state.update(mutate)?;
    invalidate_metadata_caches();
    Ok(version_source_settings(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_version_source_settings(gui_config_state: crate::runtime::State<'_, GuiConfigState>) -> Result<VersionSourceSettings, String> {
    Ok(version_source_settings(&gui_config_state.snapshot()?))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_download_source(gui_config_state: crate::runtime::State<'_, GuiConfigState>, source: String) -> Result<VersionSourceSettings, String> {
    let candidate = if let Some(url) = source.strip_prefix("custom:") {
        VersionDownloadCandidate::custom(&normalize_custom_download_mirror_url(url)?)
    } else {
        VersionDownloadCandidate::builtin(
            VersionDownloadSource::from_str(&source)
                .filter(|s| *s != VersionDownloadSource::Custom)
                .ok_or_else(|| "Unsupported download source".to_string())?,
        )
    };
    ensure!(candidate.source != VersionDownloadSource::Gitcode || gitcode_version_source_available(), GITCODE_UNAVAILABLE_ERR);
    let config = gui_config_state.set_download_candidate(candidate)?;
    invalidate_metadata_caches();
    Ok(version_source_settings(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn add_custom_download_mirror(gui_config_state: crate::runtime::State<'_, GuiConfigState>, url: String) -> Result<VersionSourceSettings, String> {
    let url = normalize_custom_download_mirror_url(&url)?;
    update_version_source(&gui_config_state, |config| {
        if !config.custom_download_mirrors.contains(&url) {
            ensure!(config.custom_download_mirrors.len() < 12, "You can add up to 12 custom mirrors");
            config.custom_download_mirrors.push(url.clone());
        }
        config.download_source = VersionDownloadSource::Custom;
        config.active_custom_download_mirror = url;
        config.prefer_gitcode_downloads = false;
        Ok(())
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn remove_custom_download_mirror(gui_config_state: crate::runtime::State<'_, GuiConfigState>, url: String) -> Result<VersionSourceSettings, String> {
    let url = normalize_custom_download_mirror_url(&url)?;
    update_version_source(&gui_config_state, |config| {
        config.custom_download_mirrors.retain(|item| item != &url);
        if config.download_source == VersionDownloadSource::Custom && config.active_custom_download_mirror == url {
            config.download_source = VersionDownloadSource::Github;
            config.active_custom_download_mirror.clear();
        }
        Ok(())
    })
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_prefer_gitcode_downloads(gui_config_state: crate::runtime::State<'_, GuiConfigState>, enabled: bool) -> Result<VersionSourceSettings, String> {
    ensure!(!enabled || gitcode_version_source_available(), GITCODE_UNAVAILABLE_ERR);
    let source = if enabled { VersionDownloadSource::Gitcode } else { VersionDownloadSource::Github };
    let config = gui_config_state.set_download_source(source)?;
    invalidate_metadata_caches();
    Ok(version_source_settings(&config))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn open_external_url(app: crate::runtime::AppHandle, url: String) -> Result<(), String> {
    open_external_url_inner(&app, &url)
}

pub(crate) fn local_app_version_baselines() -> AppVersionBaselines {
    let info = crate::build_info();
    let marker = info.release_family.is_none().then(|| {
        read_local_portable_app_manifest().filter(|m| {
            m.schema_version == 1
                && matches!(m.application.as_str(), "EasyCLIProxyAPI" | "EasyCLIProxyAPI-web")
                && portable_update_target().is_some_and(|(_, arch)| m.arch == arch)
                && Some(m.platform.as_str()) == portable_update_platform_key()
        })
    }).flatten();
    AppVersionBaselines::from_local(
        info.release_family, info.stable_series_version, info.preview_series_version,
        info.app_version, marker.as_ref().map(|m| m.version.as_str()),
    )
}

fn apply_webui_version_baseline(variant: AppUpdateVariant, baselines: &mut AppVersionBaselines) {
    let ver = crate::app_version();
    if variant == AppUpdateVariant::WebUi
        && baselines.stable.is_none()
        && baselines.installed_series != Some(AppVersionSeries::Preview)
        && AppVersionSeries::Stable.accepts(ver)
    {
        baselines.stable = Some(normalize_version(ver));
        baselines.installed_series.get_or_insert(AppVersionSeries::Stable);
    }
}

fn apply_host_update_capabilities(app: &crate::runtime::AppHandle, info: &mut AppUpdateInfo) {
    if !app.capabilities().can_self_update {
        info.auto_update_supported = false;
        info.install_available = false;
        info.preserve_core_supported = false;
        info.download_url = None;
        info.download_file_name = None;
        info.unsupported_reason = Some(HEADLESS_SELF_UPDATE_DISABLED.to_string());
    }
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_app_version_baselines(app: crate::runtime::AppHandle) -> AppVersionBaselines {
    let mut baselines = local_app_version_baselines();
    apply_webui_version_baseline(AppUpdateVariant::from_app(&app), &mut baselines);
    baselines
}

pub(crate) fn validate_app_release_series(
    series: AppVersionSeries,
    requested_preview_tag: Option<&str>,
    latest_version: &str,
    release_tag: &str,
) -> Result<(), String> {
    let ok = match requested_preview_tag {
        Some(tag) if series == AppVersionSeries::Preview && tag == release_tag => {
            tag.strip_prefix("preview-").and_then(preview_stamp)
                .map_or_else(|| is_preview_package(latest_version), |s| Some(s) == preview_version_stamp(latest_version))
        }
        None if series == AppVersionSeries::Stable => {
            series.accepts(latest_version) && normalize_version(release_tag) == normalize_version(latest_version)
        }
        _ => false,
    };
    ensure!(ok, "The release manifest does not match the selected application version series or tag");
    Ok(())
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
    let comparison_newer = baselines.get(series).is_some_and(|c| series.newer(c, candidate));
    let same_family = baselines.installed_series == Some(series);
    let already_running = same_family && normalize_version(package_version) == normalize_version(candidate);
    let update_available = same_family && comparison_newer && !already_running && !is_pinned;
    let switching_family = baselines.installed_series.is_some() && !same_family;
    let install_available = !already_running && (update_available || switching_family || is_pinned);
    AppUpdateAvailability { comparison_newer, update_available, install_available }
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn check_app_update(
    app: crate::runtime::AppHandle,
    state: crate::runtime::State<'_, AppUpdateState>,
    gui_config_state: crate::runtime::State<'_, GuiConfigState>,
) -> Result<AppUpdateInfo, String> {
    let (mut info, _) =
        resolve_app_update_for_variant(&gui_config_state.snapshot()?, AppUpdateVariant::from_app(&app)).await?;
    apply_host_update_capabilities(&app, &mut info);
    state.set_available(AppUpdateTask {
        phase: if info.update_available { "available" } else { "idle" }.into(),
        target_version: info.update_available.then(|| info.latest_version.clone()),
        total_bytes: info.download_size_bytes,
        ..AppUpdateTask::default()
    });
    Ok(info)
}

pub(crate) fn app_display_config(mut config: GuiConfigFile, series: &str) -> Result<GuiConfigFile, String> {
    ensure!(matches!(series, "stable" | "preview"), "Unsupported application version display series");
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
    let (mut info, _) = resolve_app_update_for_variant(&config, AppUpdateVariant::from_app(&app)).await?;
    apply_host_update_capabilities(&app, &mut info);
    Ok(info)
}

pub(crate) async fn resolve_app_update_for_variant(
    config: &GuiConfigFile,
    variant: AppUpdateVariant,
) -> Result<(AppUpdateInfo, Option<PendingAppUpdate>), String> {
    let requested_source = config.selected_download_candidate();
    let package_version = crate::app_version();
    let update_channel = normalize_update_channel(&config.update_channel);
    let mut channel_tag = update_channel_tag(&update_channel);
    validate_version_download_source(
        &requested_source,
        configured_gitcode_gui_repository().is_some() && channel_tag.is_none(),
    )?;
    let series = AppVersionSeries::for_channel(&update_channel);
    let cache_key = ManifestCacheKey {
        channel: update_channel.clone(),
        source_key: requested_source.key(),
        proxy_url: config.proxy_url.clone(),
    };
    let cached = MANIFEST_CACHE.lock().ok().and_then(|c| {
        c.get(&cache_key).filter(|e| e.fetched_at.elapsed() < METADATA_CACHE_TTL).cloned()
    });
    let (manifest, resolved_source) = if let Some(hit) = cached {
        (hit.manifest, hit.resolved_source)
    } else {
        let client = release_http_client(&config.proxy_url, "Failed to create version check client")?;
        if channel_tag.as_deref() == Some(PREVIEW_CHANNEL_MARKER) {
            let token = if requested_source.source == VersionDownloadSource::Github {
                gui_github_token(config).await
            } else {
                None
            };
            channel_tag = Some(
                fetch_latest_preview_tag(&client, token.as_deref(), &requested_source, &config.custom_download_mirrors, &config.proxy_url)
                    .await
                    .ok_or_else(|| format!(
                        "No preview release could be resolved from {}. Check the selected source and try again.",
                        requested_source.display_name()
                    ))?,
            );
        }
        let (manifest, resolved_source) = fetch_portable_update_manifest_with_options(
            &client, requested_source, channel_tag.as_deref(), &config.custom_download_mirrors, Some(Duration::from_secs(20)),
        ).await?;
        let latest = normalize_version(&manifest.version);
        validate_app_release_series(series, channel_tag.as_deref(), &latest, release_tag_from_url(&manifest.release_url))?;
        if let Ok(mut cache) = MANIFEST_CACHE.lock() {
            if cache.len() >= MAX_CACHE_ENTRIES {
                cache.retain(|_, v| v.fetched_at.elapsed() < METADATA_CACHE_TTL);
                if cache.len() >= MAX_CACHE_ENTRIES { cache.clear(); }
            }
            cache.insert(cache_key, CachedManifest {
                fetched_at: Instant::now(), manifest: manifest.clone(),
                resolved_source: resolved_source.clone(),
            });
        }
        (manifest, resolved_source)
    };

    let latest_version = normalize_version(&manifest.version);
    let mut baselines = local_app_version_baselines();
    apply_webui_version_baseline(variant, &mut baselines);
    let current_version = baselines.get(series).map(str::to_string);
    let AppUpdateAvailability { comparison_newer, update_available, install_available } =
        app_update_availability(&update_channel, &baselines, package_version, &latest_version);
    let is_test_env = is_test_or_prerelease_version(package_version)
        || read_local_portable_app_manifest().is_some_and(|m| normalize_version(&m.version) != normalize_version(package_version));
    let is_preview = series == AppVersionSeries::Preview;
    let (current_build_at, latest_build_at) = if is_preview {
        (
            current_version.as_deref().and_then(preview_stamp).map(|d| d.to_rfc3339()),
            preview_version_stamp(&latest_version).map(|d| d.to_rfc3339()),
        )
    } else {
        (None, None)
    };
    let target = portable_update_target();
    let asset = match variant {
        AppUpdateVariant::Desktop => target.and_then(|(k, _)| manifest.full_assets.as_ref().unwrap_or(&manifest.assets).get(k)).cloned(),
        AppUpdateVariant::WebUi => manifest.web_assets.as_ref().and_then(|c| target.and_then(|(k, _)| c.get(k)).cloned()),
    };
    let download_url = asset.as_ref().map(|v| portable_update_download_url(v, &resolved_source)).transpose()?;
    let download_file_name = download_url.as_deref().and_then(portable_update_asset_file_name);
    let download_size_bytes = asset.as_ref().map(|v| v.size_bytes);
    let allow_unmarked_desktop = variant == AppUpdateVariant::Desktop && (is_preview || is_test_env);
    let mut manifest_error = None;
    let portable_support = target.map(|(_, arch)| match validate_local_portable_app_manifest_for_variant(arch, variant) {
        Ok(ok) => ok || allow_unmarked_desktop,
        Err(_) if allow_unmarked_desktop => true,
        Err(e) => { manifest_error = Some(e); false }
    });
    let auto_update_supported = portable_support == Some(true) && asset.is_some();
    let unsupported_reason = if auto_update_supported {
        None
    } else if let Some(err) = manifest_error {
        Some(err)
    } else if portable_support != Some(true) {
        Some(match variant {
            AppUpdateVariant::Desktop => "This application is not a portable version that supports automatic upgrades. Manually download the first supported version",
            AppUpdateVariant::WebUi => "In-app self-update requires a writable EasyCLIProxyAPI-web portable installation; update the binary or container image instead",
        }.to_string())
    } else {
        Some("The update manifest does not include the current platform or architecture".to_string())
    };
    let pending = (install_available && auto_update_supported).then(|| PendingAppUpdate {
        version: latest_version.clone(),
        asset: asset.expect("portable asset checked above"),
        arch: target.expect("portable target checked above").1.to_string(),
        variant,
    });
    let skipped_release_notes = current_version
        .as_deref()
        .filter(|_| update_available && !is_preview)
        .map(|cur| skipped_release_notes(&manifest.release_notes_history, cur, &latest_version))
        .unwrap_or_default();
    let latest_series_version = match series {
        AppVersionSeries::Stable => Some(latest_version.clone()),
        AppVersionSeries::Preview => preview_display_coordinate(&latest_version),
    };
    Ok((
        AppUpdateInfo {
            current_version, latest_series_version, latest_version,
            installed_series: baselines.installed_series,
            comparison_newer, update_available, install_available,
            release_url: manifest.release_url, release_notes: manifest.release_notes,
            skipped_release_notes, published_at: manifest.published_at,
            current_build_at, latest_build_at, auto_update_supported,
            preserve_core_supported: cfg!(any(windows, target_os = "macos")),
            download_url, download_file_name, download_size_bytes,
            unsupported_reason, update_channel,
        },
        pending,
    ))
}

#[cfg(test)]
pub(crate) async fn fetch_portable_update_manifest(
    client: &reqwest::Client,
    source: VersionDownloadCandidate,
    channel_tag: Option<&str>,
) -> Result<(PortableUpdateManifest, VersionDownloadCandidate), String> {
    let mirrors: Vec<String> = source.custom_url.clone().into_iter().collect();
    fetch_portable_update_manifest_with_options(client, source, channel_tag, &mirrors, None).await
}

async fn fetch_portable_update_manifest_with_options(
    client: &reqwest::Client,
    source: VersionDownloadCandidate,
    channel_tag: Option<&str>,
    custom_mirrors: &[String],
    timeout: Option<Duration>,
) -> Result<(PortableUpdateManifest, VersionDownloadCandidate), String> {
    let gitcode_repo = configured_gitcode_gui_repository();
    validate_version_download_source(&source, gitcode_repo.is_some() && channel_tag.is_none())?;
    let result = match source.source {
        VersionDownloadSource::Gitcode => {
            let repo = gitcode_repo.expect("GitCode candidate requires a configured repository");
            let release_url = format!("https://api.gitcode.com/api/v5/repos/{repo}/releases/latest");
            let release = send_release_get(client, &release_url, custom_mirrors, timeout, add_metadata_headers)
                .await.map_err(|e| format!("query GitCode latest release: {}", update_request_error(e)))?
                .error_for_status().map_err(|e| format!("read GitCode latest release: {}", update_request_error(e)))?
                .json::<GitcodeRelease>().await.map_err(|e| format!("parse GitCode latest release: {}", update_request_error(e)))?;
            validate_release_tag(&release.tag_name)?;
            let manifest_url = gitcode_release_attachment_url(repo, &release.tag_name, APP_UPDATE_MANIFEST_FILE);
            fetch_portable_update_manifest_url_with_options(client, &manifest_url, custom_mirrors, timeout).await
        }
        _ => {
            let base = channel_tag.map_or_else(
                || APP_UPDATE_MANIFEST_URL.to_string(),
                |tag| format!("{APP_RELEASE_DOWNLOAD_PREFIX}{tag}/{APP_UPDATE_MANIFEST_FILE}"),
            );
            let url = version_source_url(&source, &base);
            fetch_portable_update_manifest_url_with_options(client, &url, custom_mirrors, timeout).await
        }
    };
    result
        .map(|manifest| (manifest, source.clone()))
        .map_err(|e| format!("{} application version check failed: {e}", source.display_name()))
}

#[cfg(test)]
pub(crate) async fn fetch_portable_update_manifest_url(
    client: &reqwest::Client,
    url: &str,
) -> Result<PortableUpdateManifest, String> {
    fetch_portable_update_manifest_url_with_options(client, url, &[], None).await
}

async fn fetch_portable_update_manifest_url_with_options(
    client: &reqwest::Client,
    url: &str,
    custom_mirrors: &[String],
    timeout: Option<Duration>,
) -> Result<PortableUpdateManifest, String> {
    let manifest = send_release_get(client, url, custom_mirrors, timeout, add_metadata_headers)
        .await.map_err(|e| format!("request update manifest: {}", update_request_error(e)))?
        .error_for_status().map_err(|e| format!("read update manifest: {}", update_request_error(e)))?
        .json::<PortableUpdateManifest>().await.map_err(|e| format!("parse update manifest: {}", update_request_error(e)))?;
    validate_portable_update_manifest(&manifest)?;
    Ok(manifest)
}

fn add_metadata_headers(req: reqwest::RequestBuilder, first_hop: bool) -> reqwest::RequestBuilder {
    let req = req
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, app_user_agent())
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .header(reqwest::header::PRAGMA, "no-cache");
    if first_hop {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos().to_string();
        req.query(&[("_", nonce)])
    } else {
        req
    }
}

async fn gui_github_token(config: &GuiConfigFile) -> Option<String> {
    let response = management_http_client().ok()?
        .get(management_endpoint(config, "config/server").ok()?)
        .header("Authorization", management_authorization(config).ok()?)
        .send().await.ok()?;
    let settings = read_plugin_github_settings(response).await.ok()?;
    plugin_github_token(&settings, std::env::var("GITHUB_TOKEN").ok())
}

fn parse_trusted_github_https_url(raw: &str, invalid_msg: &str, untrusted_msg: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(raw).map_err(|_| invalid_msg.to_string())?;
    ensure!(
        url.scheme() == "https" && url.host_str() == Some("github.com") && url.port().is_none()
            && url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none(),
        untrusted_msg
    );
    Ok(url)
}

pub(crate) fn validate_portable_update_manifest(manifest: &PortableUpdateManifest) -> Result<(), String> {
    validate_portable_update_manifest_for_repository(manifest, configured_gitcode_gui_repository())
}

pub(crate) fn validate_portable_update_manifest_for_repository(
    manifest: &PortableUpdateManifest,
    repository: Option<&str>,
) -> Result<(), String> {
    ensure!(manifest.schema_version == 1, format!("Unsupported application update manifest version: {}", manifest.schema_version));
    semver::Version::parse(manifest.version.trim().trim_start_matches('v')).ctx("Invalid application update version")?;
    chrono::DateTime::parse_from_rfc3339(manifest.published_at.trim()).ctx("Invalid application update release date")?;
    let release_url = parse_trusted_github_https_url(
        &manifest.release_url, "Invalid application update release URL", "Untrusted application update release URL",
    )?;
    let tag = release_tag_from_url(release_url.path());
    ensure!(tag.starts_with('v') || tag.starts_with("preview-"), "Untrusted application update release URL");
    let (platform, display, suffix) = portable_update_asset_platform()?;
    let desktop = AppUpdateVariant::Desktop.package_prefix();
    validate_portable_update_asset_catalog(&manifest.assets, manifest, platform, display, suffix, desktop, platform == "windows", repository)?;
    if let Some(full) = &manifest.full_assets {
        validate_portable_update_asset_catalog(full, manifest, platform, display, suffix, desktop, false, repository)?;
    }
    if let Some(web) = &manifest.web_assets {
        let web_suffix = if platform == "windows" { "zip" } else { "tar.gz" };
        validate_portable_update_asset_catalog(web, manifest, platform, display, web_suffix, AppUpdateVariant::WebUi.package_prefix(), false, repository)?;
    }
    Ok(())
}

pub(crate) fn portable_update_asset_platform() -> Result<(&'static str, &'static str, &'static str), String> {
    match portable_update_platform_key() {
        Some("windows") => Ok(("windows", "Windows", "zip")),
        Some("linux") => Ok(("linux", "Linux", "tar.gz")),
        Some("darwin") => Ok(("darwin", "Darwin", "dmg")),
        _ => Err("The current platform does not support in-app automatic upgrades".into()),
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_portable_update_asset_catalog(
    assets: &HashMap<String, PortableUpdateAsset>,
    manifest: &PortableUpdateManifest,
    platform: &str,
    display_platform: &str,
    suffix: &str,
    package_prefix: &str,
    allow_windows_legacy: bool,
    repository: Option<&str>,
) -> Result<(), String> {
    ensure!(!assets.is_empty(), format!("The application update manifest has no {display_platform} assets"));
    let version = manifest.version.trim().trim_start_matches('v');
    let url_tag = release_tag_from_url(&manifest.release_url);
    let tag = if url_tag.is_empty() { format!("v{version}") } else { url_tag.to_string() };
    for (key, asset) in assets {
        let arch = key.strip_prefix(platform).and_then(|s| s.strip_prefix('-'))
            .filter(|a| matches!(*a, "amd64" | "aarch64"))
            .ok_or_else(|| format!("Unexpected application update asset key: {key}"))?;
        validate_portable_update_asset(asset)?;
        let full_name = format!("{package_prefix}-v{version}-{display_platform}-{arch}.{suffix}");
        let legacy_name = format!("EasyCLIProxyAPI-update-v{version}-Windows-{arch}.zip");
        ensure!(
            asset.url == format!("{APP_RELEASE_DOWNLOAD_PREFIX}{tag}/{full_name}")
                || (allow_windows_legacy && asset.url == format!("{APP_RELEASE_DOWNLOAD_PREFIX}{tag}/{legacy_name}")),
            format!("Application update asset name does not match {key}")
        );
        let mut expected = vec![full_name.as_str()];
        if allow_windows_legacy { expected.push(legacy_name.as_str()); }
        validate_portable_update_asset_fallbacks_for_repository(asset, &tag, &expected, repository)?;
    }
    Ok(())
}

pub(crate) fn portable_update_asset_file_name(url: &str) -> Option<String> {
    reqwest::Url::parse(url).ok()
        .and_then(|p| p.path_segments()?.rev().find(|s| !s.is_empty()).map(str::to_string))
        .or_else(|| {
            let name = release_tag_from_url(url);
            (!name.is_empty()).then(|| name.to_string())
        })
}

pub(crate) fn validate_portable_update_asset(asset: &PortableUpdateAsset) -> Result<(), String> {
    parse_trusted_github_https_url(
        &asset.url, "Invalid application update download URL", "Untrusted application update download URL",
    )?;
    ensure!(asset.url.starts_with(APP_RELEASE_DOWNLOAD_PREFIX), "Untrusted application update download URL");
    ensure!(asset.size_bytes > 0 && asset.size_bytes <= 512 * 1024 * 1024, "Invalid application update package size");
    let digest = asset.sha256.trim().to_ascii_lowercase();
    ensure!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()), "Invalid application update SHA-256");
    Ok(())
}

pub(crate) fn validate_portable_update_asset_fallbacks_for_repository(
    asset: &PortableUpdateAsset,
    tag: &str,
    expected_filenames: &[&str],
    repository: Option<&str>,
) -> Result<(), String> {
    let Some(repo) = repository.filter(|_| !asset.fallback_urls.is_empty()) else { return Ok(()); };
    ensure!(asset.fallback_urls.len() == 1, "Software update assets may define only one fallback URL");
    ensure!(
        expected_filenames.iter().any(|f| asset.fallback_urls[0] == gitcode_release_attachment_url(repo, tag, f)),
        "Software update fallback URL is not trusted"
    );
    Ok(())
}

pub(crate) fn portable_update_target() -> Option<(&'static str, &'static str)> {
    let arch = match env::consts::ARCH { "x86_64" => "amd64", "aarch64" => "aarch64", _ => return None };
    match (portable_update_platform_key()?, arch) {
        ("windows", "amd64") => Some(("windows-amd64", "amd64")),
        ("windows", "aarch64") => Some(("windows-aarch64", "aarch64")),
        ("linux", "amd64") => Some(("linux-amd64", "amd64")),
        ("linux", "aarch64") => Some(("linux-aarch64", "aarch64")),
        ("darwin", "amd64") => Some(("darwin-amd64", "amd64")),
        ("darwin", "aarch64") => Some(("darwin-aarch64", "aarch64")),
        _ => None,
    }
}

async fn fetch_github_release_tags(
    client: &reqwest::Client,
    token: Option<&str>,
    source: &VersionDownloadCandidate,
    custom_mirrors: &[String],
    proxy_url: &str,
    timeout: Duration,
) -> Option<Vec<String>> {
    let cache_key = (source.key(), proxy_url.to_string());
    if let Ok(cache) = PREVIEW_TAGS_CACHE.lock() {
        if let Some((at, tags)) = cache.get(&cache_key) {
            if at.elapsed() < METADATA_CACHE_TTL { return Some(tags.clone()); }
        }
    }
    let url = version_source_url(source, GUI_RELEASES_API_URL);
    let bearer = token.filter(|_| source.source == VersionDownloadSource::Github);
    let response = send_release_get(client, &url, custom_mirrors, Some(timeout), |mut req, first| {
        req = req
            .header(reqwest::header::USER_AGENT, "EasyCLIProxyAPI")
            .header(reqwest::header::ACCEPT, "application/vnd.github+json");
        if first { if let Some(t) = bearer { req = req.bearer_auth(t); } }
        req
    }).await.ok()?;
    if !response.status().is_success() { return None; }
    let tags: Vec<String> = response.json::<Vec<serde_json::Value>>().await.ok()?
        .iter().filter_map(|r| r.get("tag_name")?.as_str().map(str::to_string)).collect();
    if let Ok(mut cache) = PREVIEW_TAGS_CACHE.lock() {
        if cache.len() >= MAX_CACHE_ENTRIES { cache.clear(); }
        cache.insert(cache_key, (Instant::now(), tags.clone()));
    }
    Some(tags)
}

async fn fetch_latest_preview_tag(
    client: &reqwest::Client,
    token: Option<&str>,
    source: &VersionDownloadCandidate,
    custom_mirrors: &[String],
    proxy_url: &str,
) -> Option<String> {
    if let Some(tags) = fetch_github_release_tags(client, token, source, custom_mirrors, proxy_url, Duration::from_secs(20)).await {
        if let Some(tag) = select_latest_preview_tag(&tags) { return Some(tag); }
    }
    let url = version_source_url(source, GUI_RELEASES_ATOM_URL);
    let response = send_release_get(client, &url, custom_mirrors, Some(Duration::from_secs(20)), |req, _| {
        req.header(reqwest::header::USER_AGENT, "EasyCLIProxyAPI")
            .header(reqwest::header::ACCEPT, "application/atom+xml,application/xml,text/xml")
    }).await.ok()?;
    if !response.status().is_success() { return None; }
    let body = response.text().await.ok()?;
    let tags: Vec<String> = body.split("<entry>").skip(1).filter_map(|entry| {
        let path = entry.split_once("</entry>")?.0.split_once("/releases/tag/")?.1;
        let tag = path.split(['"', '<', '?', '#']).next().unwrap_or_default().trim_matches('/');
        (!tag.is_empty()).then(|| tag.to_string())
    }).collect();
    select_latest_preview_tag(&tags)
}

pub(crate) fn select_latest_preview_tag(tags: &[String]) -> Option<String> {
    tags.iter()
        .filter_map(|t| t.strip_prefix("preview-").and_then(preview_stamp).map(|k| (k, t)))
        .max_by_key(|(k, _)| *k)
        .map(|(_, t)| t.clone())
}

pub(crate) fn update_channel_tag(channel: &str) -> Option<String> {
    let channel = channel.trim();
    if channel.eq_ignore_ascii_case("preview") { return Some(PREVIEW_CHANNEL_MARKER.to_string()); }
    let lower = channel.to_ascii_lowercase();
    let rest = lower.strip_prefix("preview-")?.trim();
    if rest.is_empty() || rest.len() > 64 || !rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) {
        return None;
    }
    Some(format!("preview-{rest}"))
}

pub(crate) fn normalize_update_channel(channel: &str) -> String {
    let channel = channel.trim();
    if channel.is_empty() || channel.eq_ignore_ascii_case("stable") { return "stable".to_string(); }
    match update_channel_tag(channel) {
        Some(tag) if tag == PREVIEW_CHANNEL_MARKER => "preview".to_string(),
        Some(tag) => tag,
        None => "stable".to_string(),
    }
}

pub(crate) fn portable_update_platform_key() -> Option<&'static str> {
    match env::consts::OS { "windows" => Some("windows"), "linux" => Some("linux"), "macos" => Some("darwin"), _ => None }
}

pub(crate) fn local_portable_app_manifest_path() -> Result<PathBuf, String> {
    let dir = executable_dir()?;
    #[cfg(target_os = "macos")]
    if let Some(resources) = macos_app_resources_dir(&dir) {
        return Ok(resources.join(PORTABLE_APP_MANIFEST_FILE));
    }
    Ok(dir.join(PORTABLE_APP_MANIFEST_FILE))
}

pub(crate) fn read_local_portable_app_manifest() -> Option<PortableAppManifest> {
    serde_json::from_str(&fs::read_to_string(local_portable_app_manifest_path().ok()?).ok()?).ok()
}

pub(crate) fn is_test_or_prerelease_version(version: &str) -> bool {
    let trimmed = version.trim().trim_start_matches('v');
    let lower = trimmed.to_ascii_lowercase();
    ["preview", "pr.", "-pr", "dev", "test", "alpha", "beta", "rc", "dirty"].iter().any(|s| lower.contains(s))
        || semver::Version::parse(trimmed).is_ok_and(|v| !v.pre.is_empty())
}

pub(crate) fn validate_local_portable_app_manifest_for_variant(expected_arch: &str, variant: AppUpdateVariant) -> Result<bool, String> {
    let path = local_portable_app_manifest_path()?;
    if !path.is_file() { return Ok(false); }
    let manifest: PortableAppManifest = serde_json::from_str(
        &fs::read_to_string(&path).ctx("Failed to read portable version marker")?,
    ).ctx("Failed to parse portable version marker")?;
    let binary_version = crate::app_version();
    let version_matches = normalize_version(&manifest.version) == normalize_version(binary_version);
    let is_test_env = is_test_or_prerelease_version(&manifest.version)
        || is_test_or_prerelease_version(binary_version)
        || !version_matches;
    let executable_matches = variant != AppUpdateVariant::WebUi
        || env::current_exe().ok().and_then(|e| e.file_name().map(|n| n == variant.binary_name())).unwrap_or(false);
    let supported = manifest.schema_version == 1
        && manifest.application == variant.application_name()
        && Some(manifest.platform.as_str()) == portable_update_platform_key()
        && manifest.arch == expected_arch
        && manifest.auto_update
        && executable_matches
        && (version_matches || is_test_env);
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    if supported && variant == AppUpdateVariant::WebUi {
        if let Some(app_dir) = path.parent() { preflight_portable_update_directory(app_dir)?; }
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
    ensure!(task.running && task.cancellable, "The current application update stage cannot be canceled");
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
    ensure!(app.capabilities().can_self_update, HEADLESS_SELF_UPDATE_DISABLED);
    let preserve_core = preserve_core.unwrap_or(false);
    let update_operation = app.state::<auto_update::AutoUpdateState>().try_operation()?;
    ensure!(!preserve_core || cfg!(any(windows, target_os = "macos")), "Updating without restarting the kernel is not supported on this platform");
    ensure!(portable_update_platform_key().is_some(), "The current platform does not support in-app automatic upgrades");
    let token = CancellationToken::new();
    state.start(token.clone())?;
    state.update_task(|t| t.preserve_core = preserve_core);
    let _ = app.emit(APP_UPDATE_PROGRESS_EVENT, state.snapshot());
    let update_app = app.clone();
    crate::runtime::async_runtime::spawn(async move {
        let _update_operation = update_operation;
        let outcome = async {
            let state = update_app.state::<AppUpdateState>();
            let config = update_app.state::<GuiConfigState>().snapshot()?;
            let config = if matches!(expected_channel.as_str(), "stable" | "preview") {
                app_display_config(config, &expected_channel)?
            } else if normalize_update_channel(&config.update_channel) == expected_channel {
                config
            } else {
                return Err("The selected application update channel changed. Check for updates again".into());
            };
            let variant = AppUpdateVariant::from_app(&update_app);
            let pending = refresh_app_update_for_install(state.inner(), &token, async {
                let (info, pending) = resolve_app_update_for_variant(&config, variant).await?;
                ensure!(info.latest_version == expected_version, "The application update target changed. Check for updates again");
                pending.ok_or_else(|| {
                    if info.install_available {
                        info.unsupported_reason.unwrap_or_else(|| "The current version does not support automatic updates".into())
                    } else {
                        "No application update is currently available to install. Check for updates again".into()
                    }
                })
            }).await?;
            let _ = update_app.emit(APP_UPDATE_PROGRESS_EVENT, state.snapshot());
            download_and_stage_portable_app_update(
                &update_app, &pending, &token, &config.proxy_url,
                config.selected_download_candidate(), preserve_core, None,
            ).await
        }.await;
        if let Err(error) = outcome {
            let cancelled = token.is_cancelled();
            let task = update_app.state::<AppUpdateState>().finish(
                if cancelled { "cancelled" } else { "failed" },
                Some(if cancelled { "Application update download canceled".into() } else { error }),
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
        _ = token.cancelled() => return Err("Application update download canceled".into()),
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
        let _ = (app, pending, token, proxy_url, download_source, preserve_core, automatic_config);
        Err("The current platform does not support in-app automatic upgrades".into())
    }
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    {
        validate_portable_update_asset(&pending.asset)?;
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let work = env::temp_dir().join(format!("EasyCLIProxyAPI-update-{}-{}-{nanos}", pending.version, std::process::id()));
        tokio::fs::create_dir_all(&work).await.ctx("Failed to create temporary application update directory")?;
        let archive = work.join(match (env::consts::OS, pending.variant) {
            ("windows", _) => "update.zip",
            ("macos", AppUpdateVariant::Desktop) => "update.dmg",
            _ => "update.tar.gz",
        });
        let result = async {
            let actual_sha256 = download_portable_update_archive(app, pending, token, &archive, proxy_url, &download_source).await?;
            update_app_task(app, |t| {
                t.cancellable = false;
                t.phase = "verifying".into();
                t.message = Some("Verifying application update package".into());
            });
            ensure!(!token.is_cancelled(), "Application update download canceled");
            ensure!(actual_sha256 == pending.asset.sha256.trim().to_ascii_lowercase(), "Application update package SHA-256 verification failed");
            update_app_task(app, |t| {
                t.phase = "staging".into();
                t.message = Some("Preparing application update".into());
            });
            let current_exe = env::current_exe().ctx("Failed to read current executable path")?;
            let (work_c, archive_c, pending_c) = (work.clone(), archive.clone(), pending.clone());
            let descriptor = tokio::task::spawn_blocking(move || {
                stage_portable_update(&work_c, &archive_c, &pending_c, current_exe, preserve_core)
            }).await.ctx("Application update staging task failed")??;
            if let Some(config) = automatic_config {
                let (app_c, desc_c, cfg_c, tok_c) = (app.clone(), descriptor.clone(), config.clone(), token.clone());
                return tokio::task::spawn_blocking(move || auto_update::cache_application(&app_c, &desc_c, &cfg_c, &tok_c))
                    .await.ctx("Automatic update caching task failed")?;
            }
            launch_prepared_portable_update(app, &descriptor).await
        }.await;
        if result.is_err() {
            let _ = tokio::task::spawn_blocking(move || {
                #[cfg(target_os = "macos")]
                cleanup_macos_update_dmg_with_commands(&work, run_macos_update_command, thread::sleep);
                if !cfg!(target_os = "macos") || !work.join("mount").exists() { let _ = fs::remove_dir_all(&work); }
            }).await;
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
        let v = arg.as_ref();
        if v == "--preserve-core" || v.starts_with("--portable-update-ack=") || v.starts_with("--portable-update-helper=") {
            continue;
        }
        if v == "--portable-update-ack" || v == "--portable-update-helper" { let _ = iter.next(); continue; }
        result.push(v.to_string());
    }
    result
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn relaunch_args_are_safe(args: &[String]) -> bool {
    args.iter().all(|a| {
        !matches!(a.as_str(), "--portable-update-helper" | "--portable-update-ack")
            && !a.starts_with("--portable-update-helper=")
            && !a.starts_with("--portable-update-ack=")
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
    let expected_platform = portable_update_platform_key().ok_or("The current platform does not support in-app automatic upgrades")?;
    ensure!(
        normalize_version(&package.manifest.version) == normalize_version(&pending.version)
            && package.manifest.platform == expected_platform
            && package.manifest.arch == pending.arch,
        "Application update package version or architecture mismatch"
    );
    let app_dir = current_exe.parent().ok_or("Current executable path has no parent directory")?;
    preflight_portable_update_directory(app_dir)?;
    let core_archive = match package.core_archive_name {
        Some(name) => name,
        #[cfg(windows)]
        None => stage_current_portable_core_payload(app_dir, &staging, &pending.arch)?,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        None => return Err("Application update package is missing the bundled kernel".into()),
    };
    let target_core_archive = app_dir.join("cpa-core").join(&core_archive);
    let descriptor = PortableUpdateDescriptor {
        parent_pid: std::process::id(),
        staged_exe: staging.join(variant.binary_name()),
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
        application: (variant == AppUpdateVariant::WebUi).then(|| variant.application_name().to_string()),
        relaunch_args: if variant == AppUpdateVariant::WebUi { collect_relaunch_args_from(env::args()) } else { Vec::new() },
    };
    fs::copy(&descriptor.current_exe, descriptor.portable_helper_path()).ctx("Failed to prepare application update helper")?;
    Ok(descriptor)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(super) fn stage_portable_update(
    work: &Path,
    archive: &Path,
    pending: &PendingAppUpdate,
    current_exe: PathBuf,
    preserve_core: bool,
) -> Result<UpdateDescriptor, String> {
    #[cfg(not(target_os = "macos"))]
    {
        stage_portable_file_update(work, archive, pending, current_exe, preserve_core)
    }
    #[cfg(target_os = "macos")]
    {
        if pending.variant == AppUpdateVariant::WebUi {
            return stage_portable_file_update(work, archive, pending, current_exe, preserve_core).map(UpdateDescriptor::Portable);
        }
        let staged_app = work.join("staging/EasyCLIProxyAPI.app");
        stage_macos_application_from_dmg_with_commands(archive, work, &staged_app, run_macos_update_command, thread::sleep)?;
        validate_macos_staged_application(&staged_app, pending)?;
        let current_app = macos_application_bundle_from_executable(&current_exe)?;
        preflight_macos_update_directory(&current_app)?;
        let executable_relative_path = current_exe.strip_prefix(&current_app).map_err(|_| "Invalid macOS application path")?.to_path_buf();
        let backup_app = current_app.parent().ok_or("macOS application path has no parent directory")?.join(".EasyCLIProxyAPI.app.update-backup");
        Ok(UpdateDescriptor::Macos(MacosUpdateDescriptor {
            parent_pid: std::process::id(), current_app, staged_app, backup_app, executable_relative_path,
            ack_path: work.join("update-started.ack"), work_dir: work.into(), target_version: pending.version.clone(), preserve_core,
        }))
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_update_helper_path(current_exe: &Path) -> PathBuf { current_exe.to_path_buf() }

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn set_restarting_task(app: &crate::runtime::AppHandle) {
    update_app_task(app, |t| {
        t.cancellable = false;
        t.phase = "restarting".into();
        t.message = Some("Update is ready. The application will restart shortly".into());
    });
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) async fn launch_prepared_portable_update(
    app: &crate::runtime::AppHandle,
    descriptor: &UpdateDescriptor,
) -> Result<(), String> {
    #[cfg(unix)]
    if app.capabilities().mode == "webui" && app.supports_reexec() {
        if let Some(portable) = descriptor.as_portable().filter(|p| p.variant() == AppUpdateVariant::WebUi) {
            return launch_in_place_webui_update(app, portable).await;
        }
    }
    let work_dir = descriptor.work_dir();
    let descriptor_path = work_dir.join("update-descriptor.json");
    write_bytes_atomically(&descriptor_path, &serde_json::to_vec(descriptor).ctx("Failed to serialize application update descriptor")?)?;
    let helper_ack = portable_update_helper_ack_path(work_dir);
    let _ = fs::remove_file(&helper_ack);
    let mut child = portable_update_helper_command(&descriptor.helper_path(), &descriptor_path)
        .spawn().ctx("Failed to start application update helper")?;
    wait_for_portable_update_helper_start(&mut child, &helper_ack, PORTABLE_UPDATE_HELPER_START_TIMEOUT).await?;
    set_restarting_task(app);
    if descriptor.preserve_core() {
        if let Err(error) = prepare_core_for_app_update(app.state::<CoreProcessState>().inner()) {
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
fn format_command_output_details(stdout: &[u8], stderr: &[u8]) -> String {
    let (err, out) = (String::from_utf8_lossy(stderr), String::from_utf8_lossy(stdout));
    [err.trim(), out.trim()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("; ")
}

#[cfg(unix)]
fn run_unix_command_with_timeout(
    command: &mut Command,
    action: &str,
    timeout: Duration,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    use std::os::unix::process::CommandExt;

    command.process_group(0).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| format!("Failed to {action}: {e}"))?;
    let (mut stdout, mut stderr) = (child.stdout.take().expect("stdout piped"), child.stderr.take().expect("stderr piped"));
    let (mut out_bytes, mut err_bytes) = (Vec::new(), Vec::new());
    let deadline = Instant::now() + timeout;
    let result = (|| -> Result<_, String> {
        set_pipe_nonblocking(&stdout).and_then(|_| set_pipe_nonblocking(&stderr))
            .map_err(|e| format!("Failed to read {action} output: {e}"))?;
        let (mut status, mut out_eof, mut err_eof) = (None, false, false);
        loop {
            if !out_eof { out_eof = drain_macos_update_output(&mut stdout, &mut out_bytes).map_err(|e| format!("Failed to read {action} output: {e}"))?; }
            if !err_eof { err_eof = drain_macos_update_output(&mut stderr, &mut err_bytes).map_err(|e| format!("Failed to read {action} output: {e}"))?; }
            if status.is_none() { status = child.try_wait().map_err(|e| format!("Failed to {action}: {e}"))?; }
            if out_eof && err_eof { if let Some(s) = status { return Ok(s); } }
            ensure!(Instant::now() < deadline, format!("Failed to {action}: timed out after {}s", timeout.as_secs_f64()));
            thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL); }
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok((result?, out_bytes, err_bytes))
}

#[cfg(unix)]
pub(crate) fn probe_webui_replacement_binary(binary: &Path, expected_version: &str) -> Result<(), String> {
    probe_webui_replacement_binary_with_timeout(binary, expected_version, WEBUI_REPLACEMENT_PROBE_TIMEOUT)
}

#[cfg(unix)]
pub(crate) fn probe_webui_replacement_binary_with_timeout(binary: &Path, expected_version: &str, timeout: Duration) -> Result<(), String> {
    let mut command = Command::new(binary);
    command.arg("--version").env_remove(ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV);
    let (status, stdout, stderr) = run_unix_command_with_timeout(&mut command, "execute replacement WebUI binary for verification", timeout)?;
    if !status.success() {
        let details = format_command_output_details(&stdout, &stderr);
        return Err(if details.is_empty() {
            format!("Replacement WebUI binary failed verification ({status})")
        } else {
            format!("Replacement WebUI binary failed verification ({status}): {details}")
        });
    }
    let stdout_text = String::from_utf8_lossy(&stdout);
    let expected = normalize_version(expected_version);
    ensure!(
        stdout_text.trim().strip_prefix("ecpa-web ").map(normalize_version).as_deref() == Some(expected.as_str()),
        format!("Replacement WebUI binary version mismatch: expected ecpa-web {}, got '{}'", expected.trim_start_matches('v'), stdout_text.trim())
    );
    Ok(())
}

#[cfg(unix)]
async fn launch_in_place_webui_update(app: &crate::runtime::AppHandle, descriptor: &PortableUpdateDescriptor) -> Result<(), String> {
    let mut descriptor = descriptor.clone();
    descriptor.refresh();
    let descriptor_path = descriptor.work_dir.join("update-descriptor.json");
    let (desc_bg, path_bg, app_bg) = (descriptor.clone(), descriptor_path.clone(), app.clone());
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        write_bytes_atomically(&path_bg, &serde_json::to_vec(&desc_bg).ctx("Failed to serialize application update descriptor")?)?;
        validate_portable_update_descriptor(&path_bg, &desc_bg)?;
        replace_portable_update_files_with_probe(&desc_bg, |exe| probe_webui_replacement_binary(exe, &desc_bg.target_version))?;
        if desc_bg.preserve_core {
            if let Err(error) = prepare_core_for_app_update(app_bg.state::<CoreProcessState>().inner()) {
                let _ = restore_portable_update_backup(&desc_bg);
                return Err(error);
            }
        }
        Ok(())
    }).await.ctx("In-place update staging task failed")??;

    let mut args = descriptor.relaunch_args.clone();
    if descriptor.preserve_core { args.push("--preserve-core".into()); }
    let request = ecpa_core::ReexecRequest {
        executable: descriptor.current_exe.clone(), args,
        env_set: vec![(ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.into(), path_to_string(&descriptor_path))],
        env_remove: Vec::new(), rollback_descriptor: Some(descriptor_path),
    };
    set_restarting_task(app);
    if !app.schedule_reexec(request) {
        let _ = restore_portable_update_backup(&descriptor);
        return Err("Host runtime does not support in-place WebUI restart".into());
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn validate_portable_target_paths(descriptor: &PortableUpdateDescriptor) -> Result<(&Path, &std::ffi::OsStr), String> {
    ensure!(
        descriptor.parent_pid > 0
            && semver::Version::parse(descriptor.target_version.trim().trim_start_matches('v')).is_ok()
            && relaunch_args_are_safe(&descriptor.relaunch_args),
        "Invalid application update descriptor"
    );
    let variant = descriptor.variant();
    let app_dir = descriptor.current_exe.parent().ok_or("Invalid application update target path")?;
    ensure!(
        descriptor.current_exe.is_absolute()
            && descriptor.current_exe == app_dir.join(variant.binary_name())
            && descriptor.current_manifest == app_dir.join(PORTABLE_APP_MANIFEST_FILE)
            && descriptor.backup_exe == app_dir.join(variant.backup_binary_name())
            && descriptor.backup_manifest == app_dir.join(".portable-app.json.update-backup")
            && descriptor.current_core_version == app_dir.join(CORE_VERSION_FILE)
            && descriptor.backup_core_version == app_dir.join(".core-version.txt.update-backup"),
        "Invalid application update target path"
    );
    let core_name = descriptor.staged_core_archive.file_name().ok_or("Invalid application update bundled kernel filename")?;
    let name_str = core_name.to_string_lossy();
    ensure!(
        descriptor.target_core_archive == app_dir.join("cpa-core").join(core_name)
            && name_str.starts_with("CLIProxyAPI_")
            && name_str.ends_with(portable_update_core_archive_suffix()),
        "Invalid application update bundled kernel target path"
    );
    Ok((app_dir, core_name))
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
    ensure!(descriptor.parent_pid == current_pid && descriptor.variant() == AppUpdateVariant::WebUi, "Invalid in-place application update descriptor");
    validate_portable_target_paths(descriptor)?;
    ensure!(descriptor.target_core_archive.is_file(), "Invalid application update bundled kernel target path");
    ensure!(
        descriptor.backup_exe.is_file() && descriptor.backup_manifest.is_file() && descriptor.backup_core_version.is_file(),
        "Application update backup is incomplete"
    );
    let running = fs::canonicalize(current_exe).ctx("Failed to resolve running executable path")?;
    let target = fs::canonicalize(&descriptor.current_exe).ctx("Failed to resolve updated executable path")?;
    let backup = fs::canonicalize(&descriptor.backup_exe).ctx("Failed to resolve backup executable path")?;
    let ver_ok = normalize_version(current_version) == normalize_version(&descriptor.target_version);
    if require_target_version {
        ensure!(running == target && ver_ok, "Running process does not match in-place update target");
    } else if running == target {
        ensure!(ver_ok, "Running updated process version mismatch");
    } else {
        ensure!(running == backup, "Running process does not match in-place update target or backup");
    }
    Ok(())
}

#[cfg(unix)]
fn read_in_place_update_descriptor(path: &Path) -> Result<PortableUpdateDescriptor, String> {
    serde_json::from_slice(&fs::read(path).ctx("Failed to read application update descriptor")?)
        .ctx("Failed to parse application update descriptor")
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
    if !descriptor_path.is_file() { return Ok(()); }
    let descriptor = read_in_place_update_descriptor(descriptor_path)?;
    if let Err(error) = validate_in_place_update_descriptor_for_process(descriptor_path, &descriptor, current_pid, current_exe, current_version, true) {
        eprintln!("Ignoring unmatched in-place update descriptor: {error}");
        return Ok(());
    }
    if core_expected { ensure!(probe()?.0 > 0, "Updated kernel readiness probe returned no process"); }
    let _guard = IN_PLACE_UPDATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !descriptor_path.is_file() { return Ok(()); }
    descriptor.cleanup_backups();
    cleanup_portable_update_payload(descriptor_path, &descriptor);
    let _ = fs::remove_dir_all(&descriptor.work_dir);
    eprintln!("In-place WebUI update to {} finalized successfully.", normalize_version(&descriptor.target_version));
    Ok(())
}

pub fn finalize_in_place_update_with_probe(
    descriptor_path: &Path,
    core_expected: bool,
    probe: impl FnOnce() -> Result<(u32, usize), String>,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        let exe = env::current_exe().ctx("Failed to read current executable path")?;
        finalize_in_place_update_for_process_with_probe(descriptor_path, std::process::id(), &exe, crate::app_version(), core_expected, probe)
    }
    #[cfg(not(unix))]
    { let _ = (descriptor_path, core_expected, probe); Ok(()) }
}

pub(crate) fn finalize_in_place_update(
    descriptor_path: &Path,
    process_state: &CoreProcessState,
    config: &GuiConfigFile,
    core_expected: bool,
) -> Result<(), String> {
    finalize_in_place_update_with_probe(descriptor_path, core_expected, || probe_updated_core_runtime(process_state, config))
}

#[cfg(unix)]
pub(crate) fn rollback_in_place_update_for_process(
    descriptor_path: &Path,
    current_pid: u32,
    current_exe: &Path,
    current_version: &str,
    reason: &str,
) -> Option<ecpa_core::ReexecRequest> {
    let _guard = IN_PLACE_UPDATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !descriptor_path.is_file() { return None; }
    let descriptor = read_in_place_update_descriptor(descriptor_path)
        .map_err(|e| eprintln!("Cannot roll back in-place update: {e}")).ok()?;
    if let Err(error) = validate_in_place_update_descriptor_for_process(descriptor_path, &descriptor, current_pid, current_exe, current_version, false) {
        eprintln!("Ignoring unmatched in-place rollback descriptor: {error}");
        return None;
    }
    eprintln!("Rolling back in-place WebUI update to {}: {reason}", normalize_version(&descriptor.target_version));
    let restored = restore_portable_update_backup(&descriptor);
    cleanup_portable_update_payload(descriptor_path, &descriptor);
    let _ = fs::remove_dir_all(&descriptor.work_dir);
    if let Err(error) = restored {
        eprintln!("Failed to restore previous WebUI backup during rollback: {error}");
        return None;
    }
    let mut args = descriptor.relaunch_args;
    if descriptor.preserve_core { args.push("--preserve-core".into()); }
    Some(ecpa_core::ReexecRequest {
        executable: descriptor.current_exe, args, env_set: Vec::new(),
        env_remove: vec![ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.into()], rollback_descriptor: None,
    })
}

pub fn rollback_in_place_update_for_reexec(descriptor_path: &Path, reason: &str) -> Option<ecpa_core::ReexecRequest> {
    #[cfg(unix)]
    {
        let exe = env::current_exe().ok()?;
        rollback_in_place_update_for_process(descriptor_path, std::process::id(), &exe, crate::app_version(), reason)
    }
    #[cfg(not(unix))]
    { let _ = (descriptor_path, reason); None }
}

pub fn rollback_in_place_update(app: &crate::runtime::AppHandle, descriptor_path: &Path, reason: &str) {
    if let Some(request) = rollback_in_place_update_for_reexec(descriptor_path, reason) {
        let _ = app.schedule_reexec(request);
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn portable_update_helper_command(helper_path: &Path, descriptor_path: &Path) -> Command {
    let mut cmd = Command::new(helper_path);
    cmd.arg("--portable-update-helper").arg(descriptor_path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(target_os = "macos")]
    { use std::os::unix::process::CommandExt; cmd.process_group(0); }
    configure_background_command(&mut cmd);
    cmd
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
impl PortableUpdateDescriptor {
    #[cfg(target_os = "linux")]
    pub(crate) fn as_portable(&self) -> Option<&PortableUpdateDescriptor> { Some(self) }
    pub(crate) fn portable_helper_path(&self) -> PathBuf { self.work_dir.join(self.variant().updater_helper_name()) }
    pub(crate) fn work_dir(&self) -> &Path { &self.work_dir }
    pub(crate) fn target_version(&self) -> &str { &self.target_version }
    pub(crate) fn preserve_core(&self) -> bool { self.preserve_core }
    pub(crate) fn helper_path(&self) -> PathBuf { self.portable_helper_path() }
    pub(crate) fn protected_files(&self) -> Vec<PathBuf> {
        vec![self.portable_helper_path(), self.staged_exe.clone(), self.staged_manifest.clone(), self.staged_core_version.clone(), self.staged_core_archive.clone()]
    }
    pub(crate) fn refresh(&mut self) {
        self.parent_pid = std::process::id();
        self.install_core_archive = !self.target_core_archive.is_file();
    }
    pub(crate) fn validate_cached(&self, executable: &Path) -> Result<(), String> {
        let work = validated_update_work_dir(&self.work_dir)?;
        ensure!(
            fs::canonicalize(&self.current_exe).map_err(|e| e.to_string())? == fs::canonicalize(executable).map_err(|e| e.to_string())?,
            "Prepared application target changed"
        );
        let mut descriptor = self.clone();
        descriptor.refresh();
        let helper = self.portable_helper_path();
        ensure!(fs::canonicalize(&helper).map_err(|e| e.to_string())? == work.join(helper.file_name().unwrap()), "Prepared application helper is out of bounds");
        validate_portable_update_payload(&descriptor, &work)
    }
    fn cleanup_backups(&self) {
        for p in [&self.backup_exe, &self.backup_manifest, &self.backup_core_version] { let _ = fs::remove_file(p); }
        cleanup_superseded_bundled_core_archives(self);
    }
}

#[cfg(target_os = "macos")]
impl UpdateDescriptor {
    pub(crate) fn as_portable(&self) -> Option<&PortableUpdateDescriptor> { match self { Self::Portable(d) => Some(d), Self::Macos(_) => None } }
    pub(crate) fn work_dir(&self) -> &Path { match self { Self::Portable(d) => d.work_dir(), Self::Macos(d) => &d.work_dir } }
    pub(crate) fn target_version(&self) -> &str { match self { Self::Portable(d) => d.target_version(), Self::Macos(d) => &d.target_version } }
    pub(crate) fn preserve_core(&self) -> bool { match self { Self::Portable(d) => d.preserve_core(), Self::Macos(d) => d.preserve_core } }
    fn helper_path(&self) -> PathBuf {
        match self {
            Self::Portable(d) => d.portable_helper_path(),
            Self::Macos(d) => macos_update_helper_path(&d.current_app.join(&d.executable_relative_path)),
        }
    }
    pub(crate) fn protected_files(&self) -> Vec<PathBuf> {
        match self {
            Self::Portable(d) => d.protected_files(),
            Self::Macos(d) => vec![
                macos_update_helper_path(&d.current_app.join(&d.executable_relative_path)),
                d.staged_app.join(&d.executable_relative_path),
                d.staged_app.join("Contents/Info.plist"),
            ],
        }
    }
    pub(crate) fn refresh(&mut self) {
        match self { Self::Portable(d) => d.refresh(), Self::Macos(d) => d.parent_pid = std::process::id() }
    }
    pub(crate) fn validate_cached(&self, executable: &Path) -> Result<(), String> {
        match self {
            Self::Portable(d) => d.validate_cached(executable),
            Self::Macos(d) => {
                let work = validated_update_work_dir(&d.work_dir)?;
                let target = macos_update_helper_path(&d.current_app.join(&d.executable_relative_path));
                ensure!(
                    fs::canonicalize(&target).map_err(|e| e.to_string())? == fs::canonicalize(executable).map_err(|e| e.to_string())?,
                    "Prepared application target changed"
                );
                let mut refreshed = d.clone();
                refreshed.parent_pid = std::process::id();
                validate_macos_update_payload(&refreshed, &work)
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn validated_update_work_dir(work_dir: &Path) -> Result<PathBuf, String> {
    let work = fs::canonicalize(work_dir).ctx("Failed to read application update temporary directory")?;
    let temp = fs::canonicalize(env::temp_dir()).map_err(|e| e.to_string())?;
    ensure!(
        work.starts_with(temp) && work.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("EasyCLIProxyAPI-update-")),
        "Invalid application update working directory"
    );
    Ok(work)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn validate_descriptor_location(path: &Path, work: &Path) -> Result<(), String> {
    ensure!(fs::canonicalize(path).map_err(|e| e.to_string())? == work.join("update-descriptor.json"), "Application update descriptor path is out of bounds");
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn portable_update_helper_ack_path(work_dir: &Path) -> PathBuf { work_dir.join(PORTABLE_UPDATE_HELPER_ACK_FILE) }

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn acknowledge_portable_update_helper_start(work_dir: &Path) -> Result<(), String> {
    fs::write(portable_update_helper_ack_path(work_dir), std::process::id().to_string())
        .ctx("Failed to write application update helper startup confirmation")
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
async fn wait_for_portable_update_helper_start(child: &mut Child, ack_path: &Path, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if ack_path.is_file() { return Ok(()); }
        if let Some(status) = child.try_wait().ctx("Failed to check application update helper status")? {
            return Err(format!("Application update helper failed to start; exit status: {status}"));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("Application update helper did not confirm startup within {} seconds", timeout.as_secs()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub(crate) fn portable_update_download_url(asset: &PortableUpdateAsset, source: &VersionDownloadCandidate) -> Result<String, String> {
    portable_update_download_url_for_repository(asset, source, configured_gitcode_gui_repository())
}

pub(crate) fn portable_update_download_url_for_repository(
    asset: &PortableUpdateAsset,
    source: &VersionDownloadCandidate,
    repository: Option<&str>,
) -> Result<String, String> {
    validate_version_download_source(source, repository.is_some())?;
    if source.source == VersionDownloadSource::Gitcode {
        return std::iter::once(&asset.url)
            .chain(asset.fallback_urls.iter())
            .find(|u| core_download_source_name(u) == "GitCode")
            .cloned()
            .ok_or_else(|| "The selected GitCode source has no application update package".into());
    }
    ensure!(core_download_source_name(&asset.url) == "GitHub", "The selected source has no GitHub application update package");
    Ok(version_source_url(source, &asset.url))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
async fn download_portable_update_archive(
    app: &crate::runtime::AppHandle,
    pending: &PendingAppUpdate,
    token: &CancellationToken,
    destination: &Path,
    proxy_url: &str,
    download_source: &VersionDownloadCandidate,
) -> Result<String, String> {
    use tokio::io::AsyncWriteExt;

    let client = release_http_client(proxy_url, "Failed to create application update download client")?;
    let url = portable_update_download_url(&pending.asset, download_source)?;
    let mirrors: Vec<String> = download_source.custom_url.clone().into_iter().collect();
    update_app_task(app, |t| { t.downloaded_bytes = 0; t.percent = Some(0.0); });

    let response = send_release_get(&client, &url, &mirrors, Some(Duration::from_secs(15 * 60)), |req, _| {
        req.header(reqwest::header::ACCEPT, "application/octet-stream")
            .header(reqwest::header::USER_AGENT, app_user_agent())
    })
    .await.map_err(|e| format!("Failed to download application update: {}", update_request_error(e)))?
    .error_for_status().map_err(|e| format!("Failed to download application update: {}", update_request_error(e)))?;

    let mut stream = response.bytes_stream();
    let file = tokio::fs::File::create(destination).await.ctx("Failed to create temporary application update file")?;
    let mut writer = tokio::io::BufWriter::with_capacity(IO_BUF_SIZE, file);
    let mut hasher = Sha256::new();
    let (mut downloaded, expected_size) = (0_u64, pending.asset.size_bytes);
    let mut progress = crate::progress::ProgressThrottle::default();

    loop {
        let next = tokio::select! {
            biased;
            _ = token.cancelled() => return Err("Application update download canceled".into()),
            chunk = tokio::time::timeout(Duration::from_secs(30), stream.next()) => match chunk {
                Ok(Some(item)) => item,
                Ok(None) => break,
                Err(_) => return Err("Failed to read application update download data: Request timed out".into()),
            },
        };
        let chunk = next.map_err(|e| format!("Failed to read application update download data: {}", update_request_error(e)))?;
        hasher.update(&chunk);
        writer.write_all(&chunk).await.ctx("Failed to write temporary application update file")?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        ensure!(downloaded <= expected_size, "Application update package exceeds the size declared in the manifest");
        if progress.ready(Instant::now(), downloaded == expected_size) {
            update_app_task(app, |t| {
                t.downloaded_bytes = downloaded;
                t.total_bytes = Some(expected_size);
                t.percent = Some((downloaded as f64 / expected_size as f64) * 100.0);
                t.message = Some(format!("{} / {}", format_byte_count(downloaded), format_byte_count(expected_size)));
            });
        }
    }
    writer.flush().await.ctx("Failed to save temporary application update file")?;
    ensure!(downloaded == expected_size, format!("Application update package size mismatch: expected {expected_size}, got {downloaded}"));
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn update_app_task(app: &crate::runtime::AppHandle, update: impl FnOnce(&mut AppUpdateTask)) {
    let task = app.state::<AppUpdateState>().update_task(update);
    if !task.automatic { let _ = app.emit(APP_UPDATE_PROGRESS_EVENT, task); }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn format_byte_count(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut value, mut unit) = (bytes as f64, 0_usize);
    while value >= 1024.0 && unit < UNITS.len() - 1 { value /= 1024.0; unit += 1; }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn parse_valid_core_version(path: &Path, read_err: &str, invalid_err: &str) -> Result<String, String> {
    let raw = fs::read_to_string(path).ctx(read_err)?;
    let v = raw.trim().trim_start_matches('v');
    ensure!(!v.is_empty() && v.split('.').all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())), invalid_err);
    Ok(v.to_string())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
struct PortableArchiveExtractor<'a> {
    staging_dir: &'a Path,
    variant: AppUpdateVariant,
    expected_platform: &'static str,
    display_platform: &'static str,
    core_ext: &'static str,
    legacy_layout: bool,
    package_root: Option<String>,
    seen: [bool; 3], // binary, manifest, core_version
    core_archive_name: Option<String>,
    regular_file_count: u32,
    buf: Vec<u8>,
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
impl<'a> PortableArchiveExtractor<'a> {
    fn new(
        staging_dir: &'a Path,
        variant: AppUpdateVariant,
        expected_platform: &'static str,
        display_platform: &'static str,
        core_ext: &'static str,
        legacy_layout: bool,
    ) -> Result<Self, String> {
        fs::create_dir_all(staging_dir).ctx("Failed to create application update staging directory")?;
        Ok(Self {
            staging_dir, variant, expected_platform, display_platform, core_ext, legacy_layout,
            package_root: None, seen: [false; 3], core_archive_name: None, regular_file_count: 0,
            buf: vec![0u8; IO_BUF_SIZE],
        })
    }

    fn extract_entry(&mut self, root: Option<&str>, relative: &[&str], raw_name: &str, size: u64, reader: &mut dyn Read) -> Result<(), String> {
        self.regular_file_count = self.regular_file_count.saturating_add(1);
        let rel_name = if self.legacy_layout {
            raw_name.to_string()
        } else {
            let root = root.filter(|v| !v.is_empty()).ok_or("Application update package is missing a top-level directory")?;
            ensure!(!relative.is_empty() && !relative.iter().any(|v| v.is_empty()), "Invalid application update package directory structure");
            ensure!(self.package_root.as_deref().is_none_or(|v| v == root), "Application update package must contain exactly one top-level directory");
            self.package_root.get_or_insert_with(|| root.to_string());
            relative.join("/")
        };
        let bin = self.variant.binary_name();
        let (dest, max_size) = match rel_name.as_str() {
            n if n == bin && !self.seen[0] => {
                ensure!(size > 0 && size <= 256 * 1024 * 1024, "Invalid application updater size");
                self.seen[0] = true;
                (self.staging_dir.join(bin), 256 * 1024 * 1024_u64)
            }
            PORTABLE_APP_MANIFEST_FILE if !self.seen[1] => {
                ensure!(size > 0 && size <= 64 * 1024, "Invalid application update marker size");
                self.seen[1] = true;
                (self.staging_dir.join(PORTABLE_APP_MANIFEST_FILE), 64 * 1024_u64)
            }
            CORE_VERSION_FILE if !self.seen[2] => {
                ensure!(size > 0 && size <= 1024, "Invalid bundled kernel version file size in application update package");
                self.seen[2] = true;
                (self.staging_dir.join(CORE_VERSION_FILE), 1024_u64)
            }
            _ if relative.len() == 2 && relative[0] == "cpa-core" && self.core_archive_name.is_none() => {
                let f = relative[1];
                ensure!(
                    f.starts_with("CLIProxyAPI_") && f.ends_with(self.core_ext) && !f.contains("_no-plugin")
                        && size > 0 && size <= 512 * 1024 * 1024,
                    "Invalid bundled kernel archive in application update package"
                );
                self.core_archive_name = Some(f.to_string());
                let core_dir = self.staging_dir.join("cpa-core");
                fs::create_dir_all(&core_dir).ctx("Failed to create bundled kernel staging directory")?;
                (core_dir.join(f), 512 * 1024 * 1024_u64)
            }
            _ => return Err(format!("Application update package contains an unknown file: {raw_name}")),
        };
        let mut output = BufWriter::with_capacity(IO_BUF_SIZE, File::create(&dest).ctx("Failed to create application update staging file")?);
        let mut copied = 0_u64;
        loop {
            let n = reader.read(&mut self.buf).ctx("Failed to extract application update file")?;
            if n == 0 { break; }
            copied = copied.saturating_add(n as u64);
            ensure!(copied <= max_size, "Application update entry exceeds maximum allowed size");
            output.write_all(&self.buf[..n]).ctx("Failed to extract application update file")?;
        }
        output.flush().ctx("Failed to save application update staging file")
    }

    fn finish(self) -> Result<PortablePackagePayload, String> {
        let ok = if self.legacy_layout {
            self.regular_file_count == 2 && self.seen[0] && self.seen[1]
        } else {
            self.regular_file_count == 4 && self.seen == [true; 3] && self.core_archive_name.is_some()
        };
        ensure!(ok, "Application update package is missing required files");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(self.staging_dir.join(self.variant.binary_name()), fs::Permissions::from_mode(0o755))
                .ctx("Failed to set application updater permissions")?;
        }
        let manifest: PortableAppManifest = serde_json::from_str(
            &fs::read_to_string(self.staging_dir.join(PORTABLE_APP_MANIFEST_FILE)).ctx("Failed to read application update marker")?,
        ).ctx("Failed to parse application update marker")?;
        ensure!(
            manifest.schema_version == 1
                && manifest.application == self.variant.application_name()
                && (self.legacy_layout || manifest.platform == self.expected_platform)
                && manifest.auto_update,
            "Invalid application update marker"
        );
        if !self.legacy_layout {
            let expected_root = format!(
                "{}-v{}-{}-{}",
                self.variant.package_prefix(), manifest.version.trim().trim_start_matches('v'), self.display_platform, manifest.arch
            );
            ensure!(self.package_root.as_deref() == Some(expected_root.as_str()), "Application update package top-level directory does not match the version or architecture");
            let core_ver = parse_valid_core_version(
                &self.staging_dir.join(CORE_VERSION_FILE),
                "Failed to read bundled kernel version",
                "Invalid bundled kernel version in application update package",
            )?;
            let expected_core = format!("CLIProxyAPI_{core_ver}_{}_{}{}", self.expected_platform, manifest.arch, self.core_ext);
            ensure!(self.core_archive_name.as_deref() == Some(expected_core.as_str()), "Bundled kernel version or architecture mismatch in application update package");
        }
        Ok(PortablePackagePayload { manifest, core_archive_name: self.core_archive_name })
    }
}

#[cfg(windows)]
#[allow(dead_code)]
pub(crate) fn extract_portable_update_archive(archive_path: &Path, staging_dir: &Path) -> Result<PortablePackagePayload, String> {
    extract_portable_update_archive_for_variant(archive_path, staging_dir, AppUpdateVariant::Desktop)
}

#[cfg(windows)]
pub(crate) fn extract_portable_update_archive_for_variant(
    archive_path: &Path,
    staging_dir: &Path,
    variant: AppUpdateVariant,
) -> Result<PortablePackagePayload, String> {
    let file = File::open(archive_path).ctx("Failed to open application update package")?;
    let mut archive = ZipArchive::new(BufReader::with_capacity(IO_BUF_SIZE, file)).ctx("Failed to read application update ZIP")?;
    let names: Vec<_> = archive.file_names().map(|n| n.replace('\\', "/")).collect();
    let legacy = variant == AppUpdateVariant::Desktop
        && names.len() == 2
        && names.iter().any(|n| n == variant.binary_name())
        && names.iter().any(|n| n == PORTABLE_APP_MANIFEST_FILE);
    let mut ex = PortableArchiveExtractor::new(staging_dir, variant, "windows", "Windows", ".zip", legacy)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).ctx("Failed to read application update ZIP entry")?;
        let name = entry.name().replace('\\', "/");
        ensure!(entry.enclosed_name().is_some(), "Application update package contains an unsafe path");
        ensure!(!entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000), "Application update package cannot contain symbolic links");
        if entry.is_dir() { continue; }
        let size = entry.size();
        if legacy {
            ex.extract_entry(None, &[], &name, size, &mut entry)?;
        } else {
            let mut parts = name.split('/');
            let root = parts.next();
            let rel: Vec<_> = parts.collect();
            ex.extract_entry(root, &rel, &name, size, &mut entry)?;
        }
    }
    ex.finish()
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub(crate) fn extract_portable_update_tar_gz(archive_path: &Path, staging_dir: &Path) -> Result<PortablePackagePayload, String> {
    extract_portable_update_tar_gz_for_variant(archive_path, staging_dir, AppUpdateVariant::Desktop)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn extract_portable_update_tar_gz_for_variant(
    archive_path: &Path,
    staging_dir: &Path,
    variant: AppUpdateVariant,
) -> Result<PortablePackagePayload, String> {
    let file = File::open(archive_path).ctx("Failed to open application update package")?;
    let mut archive = Archive::new(GzDecoder::new(BufReader::with_capacity(IO_BUF_SIZE, file)));
    let (platform, display) = if cfg!(target_os = "macos") { ("darwin", "Darwin") } else { ("linux", "Linux") };
    let mut ex = PortableArchiveExtractor::new(staging_dir, variant, platform, display, ".tar.gz", false)?;
    for entry in archive.entries().ctx("Failed to read application update TAR.GZ")? {
        let mut entry = entry.ctx("Failed to read application update entry")?;
        let kind = entry.header().entry_type();
        if kind.is_dir() { continue; }
        ensure!(kind.is_file(), "Application update package cannot contain links or special files");
        let mut components = Vec::new();
        for part in entry.path().ctx("Failed to read application update entry path")?.components() {
            match part {
                Component::Normal(v) => components.push(v.to_string_lossy().into_owned()),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err("Application update package contains an unsafe path".into());
                }
            }
        }
        ensure!(components.len() >= 2 && !components.iter().any(String::is_empty), "Invalid application update package directory structure");
        let rel: Vec<&str> = components[1..].iter().map(String::as_str).collect();
        let raw = rel.join("/");
        let size = entry.size();
        ex.extract_entry(Some(&components[0]), &rel, &raw, size, &mut entry)?;
    }
    ex.finish()
}

#[cfg(windows)]
pub(crate) fn stage_current_portable_core_payload(app_dir: &Path, staging_dir: &Path, arch: &str) -> Result<String, String> {
    let cur_ver = app_dir.join(CORE_VERSION_FILE);
    let core_ver = parse_valid_core_version(
        &cur_ver,
        "Failed to read current bundled kernel version",
        "Current bundled kernel version is invalid and cannot support legacy update packages",
    )?;
    let name = format!("CLIProxyAPI_{core_ver}_windows_{arch}.zip");
    let cur_archive = app_dir.join("cpa-core").join(&name);
    ensure!(cur_archive.is_file(), format!("Current portable version is missing bundled kernel archive {name} and cannot support legacy update packages"));
    let staged_core = staging_dir.join("cpa-core");
    fs::create_dir_all(&staged_core).ctx("Failed to create legacy update compatibility staging directory")?;
    fs::copy(&cur_ver, staging_dir.join(CORE_VERSION_FILE)).ctx("Failed to stage current kernel version file")?;
    fs::copy(cur_archive, staged_core.join(&name)).ctx("Failed to stage current bundled kernel archive")?;
    Ok(name)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn probe_directory_writable(dir: &Path, dir_label: &str, cleanup_label: &str) -> Result<(), String> {
    let probe = dir.join(format!(".easycliproxy-update-write-test-{}", std::process::id()));
    fs::write(&probe, b"update-write-test").map_err(|e| format!("{dir_label} is not writable; automatic upgrade is unavailable: {e}"))?;
    fs::remove_file(&probe).map_err(|e| format!("Failed to clean up {cleanup_label}: {e}"))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn preflight_portable_update_directory(app_dir: &Path) -> Result<(), String> {
    ensure!(
        app_dir.join(CORE_VERSION_FILE).is_file() && app_dir.join("cpa-core").is_dir(),
        "The current portable directory is incomplete. Download the latest full package to upgrade"
    );
    probe_directory_writable(app_dir, "Application directory", "application update write test")?;
    probe_directory_writable(&app_dir.join("cpa-core"), "Bundled kernel directory", "bundled kernel update write test")
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn wait_for_portable_parent_exit(pid: u32, timeout: Duration) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::{Foundation::{CloseHandle, WAIT_FAILED, WAIT_TIMEOUT}, System::Threading::{OpenProcess, WaitForSingleObject}};
        let handle = unsafe { OpenProcess(0x0010_0000, 0, pid) };
        if handle.is_null() {
            let err = io::Error::last_os_error();
            return if err.raw_os_error() == Some(87) { Ok(()) } else { Err(format!("Failed to open legacy application process: {err}")) };
        }
        let res = unsafe { WaitForSingleObject(handle, timeout.as_millis().min(u32::MAX as u128) as u32) };
        unsafe { CloseHandle(handle) };
        match res {
            WAIT_TIMEOUT => Err("Timed out waiting for legacy application to exit".into()),
            WAIT_FAILED => Err(format!("Failed while waiting for legacy application to exit: {}", io::Error::last_os_error())),
            _ => Ok(()),
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        ensure!(pid > 0 && pid <= i32::MAX as u32, "Invalid application update parent process ID");
        let deadline = Instant::now() + timeout;
        loop {
            if unsafe { libc::kill(pid as i32, 0) } != 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::ESRCH) { return Ok(()); }
                ensure!(err.raw_os_error() == Some(libc::EPERM), format!("Failed to check legacy application process: {err}"));
            }
            ensure!(Instant::now() < deadline, "Timed out waiting for legacy application to exit");
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn validate_portable_update_descriptor(descriptor_path: &Path, descriptor: &PortableUpdateDescriptor) -> Result<(), String> {
    let work = validated_update_work_dir(&descriptor.work_dir)?;
    validate_descriptor_location(descriptor_path, &work)?;
    validate_portable_update_payload(descriptor, &work)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn validate_portable_update_payload(descriptor: &PortableUpdateDescriptor, work: &Path) -> Result<(), String> {
    let (_, core_name) = validate_portable_target_paths(descriptor)?;
    ensure!(descriptor.install_core_archive != descriptor.target_core_archive.is_file(), "Invalid application update bundled kernel target path");
    ensure!(descriptor.ack_path == descriptor.work_dir.join("update-started.ack"), "Application update acknowledgement path is out of bounds");
    let staging = descriptor.work_dir.join("staging");
    for (actual, want) in [
        (&descriptor.staged_exe, staging.join(descriptor.variant().binary_name())),
        (&descriptor.staged_manifest, staging.join(PORTABLE_APP_MANIFEST_FILE)),
        (&descriptor.staged_core_version, staging.join(CORE_VERSION_FILE)),
        (&descriptor.staged_core_archive, staging.join("cpa-core").join(core_name)),
    ] {
        ensure!(fs::canonicalize(actual).ctx("Failed to read application update staging file")?.starts_with(work), "Application update staging path is out of bounds");
        ensure!(actual == &want, "Invalid application update staging path");
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn portable_update_core_archive_suffix() -> &'static str {
    if cfg!(windows) { ".zip" } else { ".tar.gz" }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn restore_portable_update_backup(descriptor: &PortableUpdateDescriptor) -> Result<(), String> {
    let entries: [(&Path, &Path, &str); 3] = [
        (&descriptor.backup_exe, &descriptor.current_exe, "application version"),
        (&descriptor.backup_manifest, &descriptor.current_manifest, "portable version marker"),
        (&descriptor.backup_core_version, &descriptor.current_core_version, "kernel version file"),
    ];
    ensure!(entries.iter().all(|(b, _, _)| b.is_file()), "Application update backup is incomplete; cannot roll back");
    for (backup, current, label) in entries {
        if current.exists() { fs::remove_file(current).map_err(|e| format!("Failed to remove new {label}: {e}"))?; }
        fs::rename(backup, current).map_err(|e| format!("Failed to restore old {label}: {e}"))?;
    }
    if descriptor.install_core_archive && descriptor.target_core_archive.exists() {
        fs::remove_file(&descriptor.target_core_archive).ctx("Failed to remove new bundled kernel archive")?;
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn replace_portable_update_files(descriptor: &PortableUpdateDescriptor) -> Result<(), String> {
    replace_portable_update_files_with_probe(descriptor, |_| Ok(()))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn replace_portable_update_files_with_probe(
    descriptor: &PortableUpdateDescriptor,
    pre_swap_probe: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let app_dir = descriptor.current_exe.parent().ok_or("Invalid application update target path")?;
    // (label, staged, replacement, current, backup)
    let swaps: [(&str, &Path, PathBuf, &Path, &Path); 3] = [
        ("application executable", &descriptor.staged_exe, app_dir.join(descriptor.variant().replacement_binary_name()), &descriptor.current_exe, &descriptor.backup_exe),
        ("portable version marker", &descriptor.staged_manifest, app_dir.join(".portable-app.json.update-new"), &descriptor.current_manifest, &descriptor.backup_manifest),
        ("kernel version file", &descriptor.staged_core_version, app_dir.join(".core-version.txt.update-new"), &descriptor.current_core_version, &descriptor.backup_core_version),
    ];
    let replacement_core = app_dir.join(".cpa-core-archive.update-new");
    let cleanup = || {
        for (_, _, repl, _, _) in &swaps { let _ = fs::remove_file(repl); }
        let _ = fs::remove_file(&replacement_core);
    };
    cleanup();
    let mut probe = Some(pre_swap_probe);
    let staged = (|| -> Result<(), String> {
        for (i, (label, src, repl, _, _)) in swaps.iter().enumerate() {
            fs::copy(src, repl).map_err(|e| format!("Failed to prepare new {label}: {e}"))?;
            if i == 0 {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(repl, fs::Permissions::from_mode(0o755))
                        .ctx("Failed to set new application executable permissions")?;
                }
                if let Some(f) = probe.take() { f(repl)?; }
            }
        }
        if descriptor.install_core_archive {
            fs::copy(&descriptor.staged_core_archive, &replacement_core).ctx("Failed to prepare new bundled kernel archive")?;
        }
        Ok(())
    })();
    if let Err(err) = staged { cleanup(); return Err(err); }

    for (_, _, _, _, backup) in &swaps { let _ = fs::remove_file(backup); }
    for (i, (label, _, _, cur, backup)) in swaps.iter().enumerate() {
        if let Err(err) = fs::rename(cur, backup) {
            for (_, _, _, prev_cur, prev_bk) in swaps[..i].iter().rev() { let _ = fs::rename(prev_bk, prev_cur); }
            cleanup();
            return Err(format!("Failed to back up old {label}: {err}"));
        }
    }
    let replaced = (|| -> Result<(), String> {
        for (label, _, repl, cur, _) in &swaps {
            fs::rename(repl, cur).map_err(|e| format!("Failed to replace {label}: {e}"))?;
        }
        if descriptor.install_core_archive {
            fs::rename(&replacement_core, &descriptor.target_core_archive).ctx("Failed to install new bundled kernel archive")?;
        }
        Ok(())
    })();
    if let Err(err) = replaced {
        cleanup();
        restore_portable_update_backup(descriptor).map_err(|rb| format!("{err}；{rb}"))?;
        return Err(err);
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn cleanup_superseded_bundled_core_archives(descriptor: &PortableUpdateDescriptor) {
    let (Some(core_dir), Some(current)) = (
        descriptor.target_core_archive.parent(),
        descriptor.target_core_archive.file_name().and_then(|v| v.to_str()),
    ) else {
        return;
    };
    let Ok(entries) = fs::read_dir(core_dir) else { return; };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_file() && name != current && name.starts_with("CLIProxyAPI_")
            && name.ends_with(portable_update_core_archive_suffix()) && !name.contains("_no-plugin")
        {
            if let Err(e) = fs::remove_file(&path) {
                eprintln!("Failed to clean up old bundled kernel archive {}: {e}", path_to_string(&path));
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(crate) fn cleanup_portable_update_payload(descriptor_path: &Path, descriptor: &PortableUpdateDescriptor) {
    let _ = fs::remove_file(descriptor.work_dir.join(if cfg!(windows) { "update.zip" } else { "update.tar.gz" }));
    let _ = fs::remove_dir_all(descriptor.work_dir.join("staging"));
    let _ = fs::remove_file(&descriptor.ack_path);
    let _ = fs::remove_file(portable_update_helper_ack_path(&descriptor.work_dir));
    let _ = fs::remove_file(descriptor_path);
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn build_relaunch_command(exe: &Path, args: &[String], preserve_core: bool, ack: Option<&Path>) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    if preserve_core { cmd.arg("--preserve-core"); }
    if let Some(ack_path) = ack { cmd.arg("--portable-update-ack").arg(ack_path); }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    configure_background_command(&mut cmd);
    cmd
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn run_helper_steps(
    descriptor_path: &Path,
    parent_pid: u32,
    work_dir: &Path,
    ack_path: &Path,
    target_version: &str,
    preserve_core: bool,
    relaunch_exe: &Path,
    relaunch_args: &[String],
    apply: impl FnOnce() -> Result<(), String>,
    restore: impl Fn() -> Result<(), String>,
    cleanup_backups: impl FnOnce(),
    cleanup_payload: impl Fn(&Path),
) -> Result<(), String> {
    let spawn_rollback = || { let _ = build_relaunch_command(relaunch_exe, relaunch_args, preserve_core, None).spawn(); };
    acknowledge_portable_update_helper_start(work_dir)?;
    if let Err(err) = wait_for_portable_parent_exit(parent_pid, Duration::from_secs(120)) {
        cleanup_payload(descriptor_path);
        return Err(err);
    }
    if let Err(err) = apply() {
        spawn_rollback();
        cleanup_payload(descriptor_path);
        return Err(err);
    }
    let _ = fs::remove_file(ack_path);
    let mut child = match build_relaunch_command(relaunch_exe, relaunch_args, preserve_core, Some(ack_path)).spawn() {
        Ok(c) => c,
        Err(err) => {
            restore()?;
            spawn_rollback();
            cleanup_payload(descriptor_path);
            return Err(format!("Failed to start new application version: {err}"));
        }
    };
    if wait_for_update_runtime_ack(&mut child, ack_path, target_version, Duration::from_secs(60)).is_ok() {
        cleanup_backups();
        cleanup_payload(descriptor_path);
        return Ok(());
    }
    let _ = child.kill();
    let _ = child.wait();
    restore()?;
    spawn_rollback();
    cleanup_payload(descriptor_path);
    Err(format!("New application version {target_version} did not confirm startup within 60 seconds; rolled back"))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn run_portable_file_helper(descriptor_path: &Path, d: &PortableUpdateDescriptor) -> Result<(), String> {
    validate_portable_update_descriptor(descriptor_path, d)?;
    run_helper_steps(
        descriptor_path, d.parent_pid, &d.work_dir, &d.ack_path, &d.target_version,
        d.preserve_core, &d.current_exe, &d.relaunch_args,
        || replace_portable_update_files(d),
        || restore_portable_update_backup(d),
        || d.cleanup_backups(),
        |p| cleanup_portable_update_payload(p, d),
    )
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub fn run_portable_update_helper(descriptor_path: &Path) -> Result<(), String> {
    let bytes = fs::read(descriptor_path).ctx("Failed to read application update descriptor")?;
    #[cfg(not(target_os = "macos"))]
    {
        let d: PortableUpdateDescriptor = serde_json::from_slice(&bytes).ctx("Failed to parse application update descriptor")?;
        run_portable_file_helper(descriptor_path, &d)
    }
    #[cfg(target_os = "macos")]
    {
        match serde_json::from_slice::<UpdateDescriptor>(&bytes).ctx("Failed to parse application update descriptor")? {
            UpdateDescriptor::Portable(d) => run_portable_file_helper(descriptor_path, &d),
            UpdateDescriptor::Macos(d) => {
                validate_macos_update_descriptor(descriptor_path, &d)?;
                let exe = d.current_app.join(&d.executable_relative_path);
                run_helper_steps(
                    descriptor_path, d.parent_pid, &d.work_dir, &d.ack_path, &d.target_version,
                    d.preserve_core, &exe, &[],
                    || replace_macos_application(&d),
                    || restore_macos_update_backup(&d),
                    || { let _ = fs::remove_dir_all(&d.backup_app); },
                    |p| cleanup_macos_update_payload(p, &d),
                )
            }
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn macos_update_command_timeout(command: &Command) -> Duration {
    let program = command.get_program();
    if program == "diskutil" { return Duration::from_secs(10); }
    if program == "hdiutil" && command.get_args().next().is_some_and(|a| a == "detach") { return Duration::from_secs(15); }
    Duration::from_secs(120)
}

#[cfg(unix)]
fn set_pipe_nonblocking(pipe: &impl std::os::fd::AsRawFd) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(any(unix, test))]
pub(crate) fn drain_macos_update_output(pipe: &mut impl Read, output: &mut Vec<u8>) -> io::Result<bool> {
    let mut buf = [0; 4096];
    for _ in 0..16 {
        match pipe.read(&mut buf) {
            Ok(0) => return Ok(true),
            Ok(n) => output.extend_from_slice(&buf[..n.min((64 * 1024usize).saturating_sub(output.len()))]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

#[cfg(any(target_os = "macos", all(unix, test)))]
pub(crate) fn run_macos_update_command_with_timeout(command: &mut Command, action: &str, timeout: Duration) -> Result<(), String> {
    let (status, stdout, stderr) = run_unix_command_with_timeout(command, action, timeout)?;
    if status.success() { return Ok(()); }
    Err(format!("Failed to {action} ({status}): {}", format_command_output_details(&stdout, &stderr)))
}

#[cfg(target_os = "macos")]
fn run_macos_update_command(command: &mut Command, action: &str) -> Result<(), String> {
    run_macos_update_command_with_timeout(command, action, macos_update_command_timeout(command))
}

#[cfg(any(target_os = "macos", test))]
fn verify_macos_app_bundle(app_bundle: &Path, adj: &str, mut run: impl FnMut(&mut Command, &str) -> Result<(), String>) -> Result<(), String> {
    run(Command::new("codesign").args(["--verify", "--deep", "--strict"]).arg(app_bundle), &format!("Verify {adj} macOS application signature"))?;
    run(Command::new("spctl").args(["--assess", "--type", "execute", "--verbose=2"]).arg(app_bundle), &format!("Verify {adj} macOS application system trust status"))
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
    fs::create_dir_all(&mount_dir).ctx("Failed to create DMG mount directory")?;
    run(Command::new("hdiutil").arg("attach").arg(dmg_path).args(["-nobrowse", "-readonly", "-mountpoint"]).arg(&mount_dir), "Mount application update DMG")?;
    let source_app = mount_dir.join("EasyCLIProxyAPI.app");
    let stage_result = (|| -> Result<(), String> {
        ensure!(source_app.is_dir(), "Application update DMG is missing EasyCLIProxyAPI.app");
        fs::create_dir_all(staged_app.parent().ok_or("Invalid application update staging path")?)
            .ctx("Failed to create application update staging directory")?;
        run(Command::new("ditto").arg(&source_app).arg(staged_app), "Stage new macOS application")?;
        verify_macos_app_bundle(staged_app, "new", &mut run)
    })();
    match eject_macos_update_dmg_with_commands(&mount_dir, &mut run, &mut wait) {
        Ok(()) => { let _ = fs::remove_dir(&mount_dir); }
        Err(error) => eprintln!("Application update DMG cleanup deferred: {error}"),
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
    for attempt in 0..3 {
        if attempt > 0 { wait(Duration::from_millis(500)); }
        match run(Command::new("diskutil").arg("eject").arg(mount_dir), "Eject application update DMG") {
            Ok(()) => return Ok(()),
            Err(error) => {
                if error.contains("Unable to find disk") || error.contains("Failed to find disk") { return Ok(()); }
                let timed_out = error.contains("timed out");
                last_error = error;
                if timed_out { break; }
            }
        }
    }
    run(Command::new("hdiutil").args(["detach", "-force"]).arg(mount_dir), "Force unmount application update DMG")
        .map_err(|error| format!("{last_error}; {error}"))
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
pub(crate) fn validate_macos_staged_application(staged_app: &Path, pending: &PendingAppUpdate) -> Result<(), String> {
    let manifest: PortableAppManifest = serde_json::from_str(
        &fs::read_to_string(staged_app.join("Contents/Resources").join(PORTABLE_APP_MANIFEST_FILE))
            .ctx("Failed to read new macOS automatic update marker")?,
    ).ctx("Failed to parse new macOS automatic update marker")?;
    ensure!(
        manifest.schema_version == 1 && manifest.application == "EasyCLIProxyAPI" && manifest.platform == "darwin"
            && manifest.arch == pending.arch && manifest.auto_update
            && normalize_version(&manifest.version) == normalize_version(&pending.version),
        "New macOS application marker does not match the update target"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn macos_application_bundle_from_executable(executable: &Path) -> Result<PathBuf, String> {
    let err = || "Current executable is not inside a standard macOS application bundle".to_string();
    executable.parent().filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("MacOS")).ok_or_else(err)?
        .parent().filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("Contents")).ok_or_else(err)?
        .parent().filter(|p| p.extension().and_then(|v| v.to_str()) == Some("app")).map(Path::to_path_buf).ok_or_else(err)
}

#[cfg(target_os = "macos")]
pub(crate) fn preflight_macos_update_directory(current_app: &Path) -> Result<(), String> {
    ensure!(current_app.is_dir(), "Current macOS application bundle does not exist");
    let parent = current_app.parent().ok_or("macOS application bundle has no parent directory")?;
    probe_directory_writable(parent, "macOS application directory", "application update write test")
}

#[cfg(target_os = "macos")]
pub(crate) fn validate_macos_update_descriptor(descriptor_path: &Path, descriptor: &MacosUpdateDescriptor) -> Result<(), String> {
    let work = validated_update_work_dir(&descriptor.work_dir)?;
    validate_descriptor_location(descriptor_path, &work)?;
    validate_macos_update_payload(descriptor, &work)
}

#[cfg(target_os = "macos")]
fn validate_macos_update_payload(d: &MacosUpdateDescriptor, work: &Path) -> Result<(), String> {
    ensure!(
        d.parent_pid > 0 && semver::Version::parse(d.target_version.trim().trim_start_matches('v')).is_ok()
            && d.current_app.is_absolute() && d.current_app.extension().and_then(|v| v.to_str()) == Some("app"),
        "Invalid macOS application update descriptor"
    );
    let parent = d.current_app.parent().ok_or("Invalid macOS application update target path")?;
    ensure!(
        d.backup_app == parent.join(".EasyCLIProxyAPI.app.update-backup")
            && !d.executable_relative_path.is_absolute()
            && d.executable_relative_path.components().all(|c| matches!(c, Component::Normal(_)))
            && d.executable_relative_path.starts_with(Path::new("Contents/MacOS")),
        "Invalid macOS application update target path"
    );
    let staged = fs::canonicalize(&d.staged_app).ctx("Failed to read new macOS application path")?;
    ensure!(
        d.staged_app == d.work_dir.join("staging/EasyCLIProxyAPI.app") && staged.starts_with(work)
            && d.ack_path == d.work_dir.join("update-started.ack"),
        "macOS application update staging path is out of bounds"
    );
    ensure!(
        d.current_app.join(&d.executable_relative_path).is_file() && d.staged_app.join(&d.executable_relative_path).is_file(),
        "macOS application update executable is missing"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn restore_macos_update_backup(d: &MacosUpdateDescriptor) -> Result<(), String> {
    ensure!(d.backup_app.is_dir(), "macOS application update backup is incomplete; cannot roll back");
    if d.current_app.exists() { fs::remove_dir_all(&d.current_app).ctx("Failed to remove new macOS application")?; }
    fs::rename(&d.backup_app, &d.current_app).ctx("Failed to restore old macOS application")
}

#[cfg(target_os = "macos")]
pub(crate) fn replace_macos_application(d: &MacosUpdateDescriptor) -> Result<(), String> {
    let parent = d.current_app.parent().ok_or("Invalid macOS application update target path")?;
    let replacement = parent.join(".EasyCLIProxyAPI-update-new.app");
    for stale in [parent.join(".EasyCLIProxyAPI.app.update-new"), replacement.clone()] {
        if stale.exists() { fs::remove_dir_all(&stale).ctx("Failed to clean up old macOS update staging data")?; }
    }
    run_macos_update_command(Command::new("ditto").arg(&d.staged_app).arg(&replacement), "Prepare new macOS application")?;
    if let Err(err) = verify_macos_app_bundle(&replacement, "replacement", run_macos_update_command) {
        let _ = fs::remove_dir_all(&replacement);
        return Err(err);
    }
    if d.backup_app.exists() { fs::remove_dir_all(&d.backup_app).ctx("Failed to clean up old macOS application backup")?; }
    fs::rename(&d.current_app, &d.backup_app).ctx("Failed to back up old macOS application")?;
    if let Err(err) = fs::rename(&replacement, &d.current_app) {
        let _ = fs::rename(&d.backup_app, &d.current_app);
        let _ = fs::remove_dir_all(&replacement);
        return Err(format!("Failed to replace macOS application: {err}"));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn cleanup_macos_update_payload(descriptor_path: &Path, d: &MacosUpdateDescriptor) {
    cleanup_macos_update_dmg_with_commands(&d.work_dir, run_macos_update_command, thread::sleep);
    let _ = fs::remove_dir_all(d.work_dir.join("staging"));
    let _ = fs::remove_file(&d.ack_path);
    let _ = fs::remove_file(portable_update_helper_ack_path(&d.work_dir));
    let _ = fs::remove_file(descriptor_path);
    let _ = fs::remove_dir(&d.work_dir);
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn list_update_channels(gui_config_state: crate::runtime::State<'_, GuiConfigState>) -> Result<Vec<String>, String> {
    let config = gui_config_state.snapshot()?;
    let source = config.selected_download_candidate();
    validate_version_download_source(&source, configured_gitcode_gui_repository().is_some())?;
    let mut channels = vec!["stable".to_string(), "preview".to_string()];
    let selected = normalize_update_channel(&config.update_channel);
    if !channels.contains(&selected) { channels.push(selected); }
    if source.source == VersionDownloadSource::Gitcode { return Ok(channels); }
    let client = release_http_client(&config.proxy_url, "Failed to create channel list client")?;
    let token = if source.source == VersionDownloadSource::Github { gui_github_token(&config).await } else { None };
    if let Some(tags) = fetch_github_release_tags(&client, token.as_deref(), &source, &config.custom_download_mirrors, &config.proxy_url, Duration::from_secs(15)).await {
        channels.extend(tags.into_iter().filter(|t| t.starts_with("preview-") && update_channel_tag(t).is_some()));
    }
    let rank = |v: &str| match v { "stable" => 0, "preview" => 1, _ => 2 };
    channels.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    channels.dedup();
    Ok(channels)
}

#[ecpa_macros::ecpa_command]
pub(crate) fn get_update_channel(gui_config_state: crate::runtime::State<'_, GuiConfigState>) -> Result<String, String> {
    Ok(normalize_update_channel(&gui_config_state.snapshot()?.update_channel))
}

#[ecpa_macros::ecpa_command]
pub(crate) fn set_update_channel(gui_config_state: crate::runtime::State<'_, GuiConfigState>, channel: String) -> Result<String, String> {
    let channel = normalize_update_channel(&channel);
    gui_config_state.set_update_channel(&channel)?;
    invalidate_metadata_caches();
    Ok(channel)
}
