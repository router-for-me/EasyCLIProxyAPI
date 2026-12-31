use super::*;

#[test]
fn defaults_are_off_and_old_configs_remain_off() {
    let config: GuiConfigFile = toml::from_str("").unwrap();
    assert!(!config.auto_update.enabled && !config.auto_update.update_app && !config.auto_update.update_core);
    config.auto_update.validate().unwrap();
}

#[test]
fn automatic_updates_never_reinstall_or_downgrade() {
    for (cur, cand, expected) in [
        ("v1.2.3", "1.2.3", false), ("1.2.3", "1.2.2", false), ("dev", "1.2.3", false),
        ("1.2.3", "unknown", false), ("1.2.3+one", "1.2.3+two", false),
        ("1.2.3-preview.1", "1.2.3-preview.2", true), ("1.2.3-preview.2", "1.2.3", true),
    ] {
        assert_eq!(newer(cur, cand), expected, "{cur} -> {cand}");
    }
}

#[test]
fn saved_policy_round_trips_and_preserves_unrelated_fields() {
    let root = unique_test_temp_path("automatic-update-config");
    fs::create_dir_all(&root).unwrap();
    let path = root.join("config.toml");
    fs::write(&path, "# user comment\ncustom-setting = 42\n").unwrap();
    let mut config = GuiConfigFile::default();
    config.auto_update.enabled = true;
    config.auto_update.update_core = true;
    crate::write_gui_config_to_path(&config, &path).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("# user comment") && text.contains("custom-setting = 42"));
    assert_eq!(toml::from_str::<GuiConfigFile>(&text).unwrap().auto_update, config.auto_update);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn saving_canonicalizes_accepted_config_aliases_without_duplicate_fields() {
    let mut doc: toml_edit::DocumentMut =
        "[auto-update]\nenabled = true\nupdateApp = true\nwindow-enabled = true\nstartTime = \"02:00\"\nend-time = \"05:00\"\ninstall-on-startup = false\nidleMinutes = 45\ncustom-option = 7\n"
            .parse().unwrap();
    let config: GuiConfigFile = toml::from_str(&doc.to_string()).unwrap();
    write_settings(doc.as_table_mut(), &config.auto_update).unwrap();
    let saved = doc.to_string();
    assert_eq!(toml::from_str::<GuiConfigFile>(&saved).unwrap().auto_update, config.auto_update);
    assert!(saved.contains("custom-option = 7"));
    for key in ["updateApp", "idleMinutes", "window-enabled", "startTime", "end-time", "install-on-startup"] {
        assert!(!saved.contains(key), "{key}");
    }
}

#[test]
fn configuration_edits_made_after_staging_are_preserved_when_refreshed() {
    let root = unique_test_temp_path("automatic-update-refresh");
    let (source, staged) = (root.join("installed"), root.join("staged"));
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&staged).unwrap();
    fs::write(source.join(CORE_CONFIG_FILE), "port: 19531\napi-keys: [first-key]\n").unwrap();
    fs::write(staged.join(CORE_EXAMPLE_CONFIG_FILE), "port: 19532\napi-keys: []\n").unwrap();
    core_runtime::migrate_core_config_for_update(&source, &staged).unwrap();
    fs::write(source.join(CORE_CONFIG_FILE), "port: 19533\napi-keys: [latest-key]\n").unwrap();
    core_runtime::migrate_core_config_for_update(&source, &staged).unwrap();
    let doc: serde_norway::Value =
        serde_norway::from_str(&fs::read_to_string(staged.join(CORE_CONFIG_FILE)).unwrap()).unwrap();
    assert_eq!(doc["port"], 19533);
    assert_eq!(doc["api-keys"][0], "latest-key");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn manual_and_automatic_updates_share_one_operation_slot() {
    let state = AutoUpdateState::default();
    let op = state.try_operation().unwrap();
    assert!(state.try_operation().is_err());
    drop(op);
    assert!(state.try_operation().is_ok());
}

#[tokio::test]
async fn manual_update_cancels_background_work_and_waits_for_cleanup() {
    let shared = AutoUpdateOperationLock::default();
    let state = AutoUpdateState::with_operation_lock(shared.clone());
    for target in TARGETS {
        let token = CancellationToken::new();
        let background = state.operation.try_download(token.clone()).unwrap();
        state.control().unwrap().download = Some(token.clone());
        state.report("downloading", target, "1.2.3", None);

        let manual = shared.manual_operation();
        tokio::pin!(manual);
        assert!(futures_util::poll!(&mut manual).is_pending());
        assert!(token.is_cancelled());
        assert!(state.operation.begin_install(&token).await.is_err());
        assert!(metadata::<()>(&token, std::future::pending()).await.is_err());

        state.finish_download(&token);
        assert!(state.control().unwrap().status.phase.is_empty());
        assert!(futures_util::poll!(&mut manual).is_pending());
        drop(background);
        assert!(state.operation.try_download(CancellationToken::new()).is_err());
        let installed = manual.await.unwrap();
        assert!(shared.manual_operation().await.is_err());
        assert!(state.try_operation().is_err());
        drop(installed);
    }
}

#[tokio::test]
async fn manual_update_cannot_cancel_an_install_or_a_second_manual_update() {
    let shared = AutoUpdateOperationLock::default();
    let token = CancellationToken::new();
    let background = shared.try_download(token.clone()).unwrap();
    shared.begin_install(&token).await.unwrap();
    assert!(shared.manual_operation().await.is_err());
    assert!(!token.is_cancelled());
    drop(background);

    let manual = shared.manual_operation().await.unwrap();
    assert!(shared.manual_operation().await.is_err());
    assert!(shared.try_download(CancellationToken::new()).is_err());
    drop(manual);
    assert!(shared.try_download(CancellationToken::new()).is_ok());
}

#[tokio::test]
async fn dropping_a_manual_request_during_cleanup_releases_its_reservation() {
    let shared = AutoUpdateOperationLock::default();
    let token = CancellationToken::new();
    let background = shared.try_download(token.clone()).unwrap();
    {
        let manual = shared.manual_operation();
        tokio::pin!(manual);
        assert!(futures_util::poll!(&mut manual).is_pending());
    }
    assert!(token.is_cancelled());
    assert!(shared.begin_install(&token).await.is_err());
    drop(background);
    let startup = shared.try_operation().unwrap();
    assert!(shared.manual_operation().await.is_err());
    drop(startup);
    assert!(shared.manual_operation().await.is_ok());
}

fn prepared_core(root: &Path, config: &GuiConfigFile) -> PreparedUpdate {
    let staging = root.join("payloads/core-test");
    fs::create_dir_all(&staging).unwrap();
    let binary = staging.join(core_binary_name());
    fs::write(&binary, b"verified fake core, never executed").unwrap();
    PreparedUpdate {
        version: "8.0.99".into(),
        origin: prepared::origin(config, "core"),
        executable: env::current_exe().unwrap(),
        payload: Payload::Core {
            staging_dir: staging,
            manual_install_id: None,
            binary_relative_path: core_binary_name().into(),
            asset_name: "test.zip".into(),
            binary_sha256: sha256_file(&binary).unwrap(),
        },
    }
}

fn staged_test_core(root: &Path, name: &str) -> PreparedUpdate {
    let mut cached = prepared_core(root, &GuiConfigFile::default());
    let dir = root.join("automatic-update-payloads");
    fs::create_dir_all(&dir).unwrap();
    let Payload::Core { staging_dir, .. } = &mut cached.payload else { unreachable!() };
    fs::rename(&*staging_dir, dir.join(name)).unwrap();
    *staging_dir = dir.join(name);
    cached
}

#[tokio::test]
async fn manual_takeover_preserves_exactly_the_last_published_queue() {
    for cancel_before_save in [true, false] {
        let root = unique_test_temp_path("automatic-update-publication");
        let state = AutoUpdateState::default();
        let token = CancellationToken::new();
        let background = state.operation.try_download(token.clone()).unwrap();
        state.control().unwrap().download = Some(token.clone());
        let mut previous = staged_test_core(&root, "previous");
        previous.version = "8.0.98".into();
        previous.save_at(&root).unwrap();
        state.report("waiting-startup", "core", &previous.version, None);
        let next = staged_test_core(&root, "next");
        state.report("downloading", "core", &next.version, None);
        if !cancel_before_save { state.store_prepared(&root, &next, &token).unwrap(); }

        let manual = state.operation.manual_operation();
        tokio::pin!(manual);
        assert!(futures_util::poll!(&mut manual).is_pending());
        assert!(token.is_cancelled());
        if cancel_before_save { assert!(state.store_prepared(&root, &next, &token).is_err()); }
        state.finish_download(&token);
        drop(background);
        let _guard = manual.await.unwrap();

        let loaded = PreparedUpdate::load_at(&root, "core").unwrap().unwrap();
        let status = state.control().unwrap().status.clone();
        assert_eq!(loaded.version, if cancel_before_save { "8.0.98" } else { "8.0.99" });
        assert_eq!(status.phase, "waiting-startup");
        assert_eq!(status.target, Some("core"));
        assert_eq!(status.version.as_ref(), Some(&loaded.version));
        let payloads = root.join("automatic-update-payloads");
        loaded.validate_files_at(&env::current_exe().unwrap(), &payloads).unwrap();
        assert_eq!(fs::read_dir(&payloads).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn stale_core_queue_is_rejected_even_when_its_record_survives_manual_install() {
    let root = unique_test_temp_path("old-core-queue");
    let install = root.join("cpa-core");
    fs::create_dir_all(&install).unwrap();
    let meta = install.join("cpa-gui-meta.json");
    fs::write(&meta, r#"{"version":"8.0.90","assetName":"core.zip","installedAtUnix":1}"#).unwrap();
    let mut cached = staged_test_core(&root, "legacy");
    cached.save_at(&root).unwrap();
    let legacy = PreparedUpdate::load_at(&root, "core").unwrap().unwrap();
    assert!(legacy.matches_installed_core(&install));
    fs::write(&meta, r#"{"version":"8.0.89","assetName":"core.zip","installedAtUnix":2,"manualInstallId":"first"}"#).unwrap();
    assert!(!legacy.matches_installed_core(&install));
    if let Payload::Core { manual_install_id, .. } = &mut cached.payload {
        *manual_install_id = Some("first".into());
    }
    cached.save_at(&root).unwrap();
    let current = PreparedUpdate::load_at(&root, "core").unwrap().unwrap();
    assert!(current.matches_installed_core(&install));
    fs::write(&meta, r#"{"version":"8.0.89","assetName":"core.zip","installedAtUnix":2,"manualInstallId":"second"}"#).unwrap();
    assert!(!current.matches_installed_core(&install));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_queue_cleanup_is_visible_and_preserves_unrelated_files() {
    let state = AutoUpdateState::default();
    let root = unique_test_temp_path("queue-cleanup-error");
    fs::create_dir_all(root.join("automatic-update-core.json")).unwrap();
    fs::write(root.join("automatic-update-app.json"), "untouched").unwrap();
    let error = state.manual_core_installed(&root).unwrap_err();
    let status = state.control().unwrap().status.clone();
    assert_eq!(status.phase, "failed");
    assert_eq!(status.error, Some(error));
    let record = root.join("automatic-update-core.json");
    fs::remove_dir(&record).unwrap();
    fs::write(&record, b"{truncated").unwrap();
    assert!(state.manual_core_installed(&root).unwrap_err().contains("Invalid prepared update"));
    assert!(!record.exists());
    assert_eq!(fs::read_to_string(root.join("automatic-update-app.json")).unwrap(), "untouched");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn manual_core_install_clears_only_the_queued_core_and_its_status() {
    let state = AutoUpdateState::default();
    let root = unique_test_temp_path("manual-core-supersedes-automatic");
    let cached = staged_test_core(&root, "core-test");
    let dir = root.join("automatic-update-payloads");
    cached.save_at(&root).unwrap();
    let app_record = root.join("automatic-update-app.json");
    fs::write(&app_record, "untouched").unwrap();
    state.report("waiting-startup", "core", &cached.version, None);
    state.report("downloading", "app", "1.2.3", None);
    let token = CancellationToken::new();
    token.cancel();
    state.finish_download(&token);
    assert_eq!(state.control().unwrap().status.target, Some("core"));
    state.manual_core_installed(&root).unwrap();
    assert!(PreparedUpdate::load_at(&root, "core").unwrap().is_none());
    assert!(!dir.join("core-test").exists());
    assert!(state.control().unwrap().status.phase.is_empty());
    state.report("waiting-startup", "app", "1.2.3", None);
    state.manual_core_installed(&root).unwrap();
    assert_eq!(state.control().unwrap().status.target, Some("app"));
    assert_eq!(fs::read_to_string(app_record).unwrap(), "untouched");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn automatic_app_checks_are_hidden_from_the_first_snapshot() {
    let app = AppHandle::mock();
    app.manage(AppUpdateState::default());
    let updates = app.state::<AppUpdateState>();
    let token = CancellationToken::new();
    updates.start(token.clone(), true, true).unwrap();
    assert!(!get_app_update_task(updates.clone()).running);
    assert!(cancel_app_update(updates.clone()).is_err());
    assert!(!token.is_cancelled());
    updates.finish("cancelled", None);
    updates.start(CancellationToken::new(), false, false).unwrap();
    assert!(get_app_update_task(updates).running);
}

#[test]
fn downloaded_payload_round_trips_across_restart_without_credentials() {
    let root = unique_test_temp_path("automatic-update-persistent-payload");
    let mut config = GuiConfigFile::default();
    config.auto_update.enabled = true;
    config.auto_update.update_core = true;
    config.proxy_url = "http://user:private-proxy-password@127.0.0.1:19871".into();
    config.management_secret_key = "private-management-secret".into();
    prepared_core(&root, &config).save_at(&root).unwrap();
    let loaded = PreparedUpdate::load_at(&root, "core").unwrap().unwrap();
    assert!(loaded.matches(&config));
    loaded.validate_files_at(&env::current_exe().unwrap(), &root.join("payloads")).unwrap();
    let record = fs::read_to_string(root.join("automatic-update-core.json")).unwrap();
    assert!(!record.contains("private-proxy-password") && !record.contains("private-management-secret"));
    config.auto_update.enabled = false;
    assert!(!loaded.matches(&config));
    config.auto_update.enabled = true;
    config.proxy_url.clear();
    assert!(!loaded.matches(&config));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cached_payload_rejects_tampering_missing_files_and_path_escape() {
    let root = unique_test_temp_path("automatic-update-payload-validation");
    let mut cached = prepared_core(&root, &GuiConfigFile::default());
    let (exe, payloads) = (env::current_exe().unwrap(), root.join("payloads"));
    cached.validate_files_at(&exe, &payloads).unwrap();
    let binary = payloads.join("core-test").join(core_binary_name());
    fs::write(&binary, b"tampered").unwrap();
    assert!(cached.validate_files_at(&exe, &payloads).unwrap_err().contains("checksum"));
    fs::remove_file(&binary).unwrap();
    assert!(cached.validate_files_at(&exe, &payloads).is_err());
    if let Payload::Core { binary_relative_path, .. } = &mut cached.payload {
        *binary_relative_path = "../outside.exe".into();
    }
    assert!(cached.validate_files_at(&exe, &payloads).unwrap_err().contains("bounds"));
    cached.executable = root.join("missing.exe");
    assert!(cached.validate_files_at(&root.join("also-missing.exe"), &payloads).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn malformed_or_mismatched_cache_records_are_not_accepted() {
    let root = unique_test_temp_path("automatic-update-cache-record");
    prepared_core(&root, &GuiConfigFile::default()).save_at(&root).unwrap();
    fs::copy(root.join("automatic-update-core.json"), root.join("automatic-update-app.json")).unwrap();
    assert!(PreparedUpdate::load_at(&root, "app").is_err());
    fs::write(root.join("automatic-update-core.json"), b"{truncated").unwrap();
    assert!(PreparedUpdate::load_at(&root, "core").is_err());
    assert!(PreparedUpdate::load_at(&root, "../outside").is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn download_identity_tracks_source_and_proxy_only() {
    let config = GuiConfigFile::default();
    let orig = prepared::origin(&config, "app");
    let mut changed = config.clone();
    changed.download_source = VersionDownloadSource::GhFast;
    assert_ne!(orig, prepared::origin(&changed, "app"));
    changed = config.clone();
    changed.proxy_url = "http://127.0.0.1:7890".into();
    assert_ne!(orig, prepared::origin(&changed, "app"));
    changed = config.clone();
    changed.auto_update.enabled = true;
    assert_eq!(orig, prepared::origin(&changed, "app"));
}

#[test]
fn failed_install_blocks_only_the_same_target_and_version_after_restart() {
    let attempts = Attempts::from([("core".into(), "v8.0.99".into())]);
    let reopened: Attempts = serde_json::from_slice(&serde_json::to_vec(&attempts).unwrap()).unwrap();
    assert!(blocked(&reopened, "core", "8.0.99"));
    assert!(!blocked(&reopened, "core", "8.0.100") && !blocked(&reopened, "app", "8.0.99"));
}

#[test]
fn enabling_without_a_target_is_normalized_without_erasing_the_record() {
    let mut config: GuiConfigFile = toml::from_str("[auto-update]\nenabled = true\nupdate-app = false\n").unwrap();
    assert!(config.auto_update.validate().is_err());
    let dir = unique_test_temp_path("automatic-update-normalize");
    let (auth, install) = (dir.join("auth"), dir.join("install"));
    fs::create_dir_all(&auth).unwrap();
    fs::create_dir_all(&install).unwrap();
    assert!(sanitize_gui_config_at(&mut config, &install, &auth).unwrap());
    assert!(!config.auto_update.enabled && !config.auto_update.update_app && !config.auto_update.update_core);
    config.auto_update.enabled = true;
    config.auto_update.update_core = true;
    assert!(!sanitize_gui_config_at(&mut config, &install, &auth).unwrap());
    assert_eq!(config.auto_update, AutoUpdateSettings { enabled: true, update_app: false, update_core: true });
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_selection_without_a_target_downloads_nothing() {
    let inert = AutoUpdateSettings { enabled: true, update_app: false, update_core: false };
    for target in TARGETS {
        assert!(!inert.includes(target), "{target} must not be downloaded");
    }
}

#[test]
fn saving_settings_never_panics_on_a_hand_edited_section() {
    let mut doc: toml_edit::DocumentMut = "auto-update = 5\nport = 8317\n".parse().unwrap();
    let settings = AutoUpdateSettings { enabled: true, update_app: true, update_core: false };
    write_settings(doc.as_table_mut(), &settings).unwrap();
    let restored: GuiConfigFile = toml::from_str(&doc.to_string()).unwrap();
    assert_eq!(restored.auto_update, settings);
    assert_eq!(restored.port, 8317);
}

#[test]
fn automatic_app_update_requires_newer_stable_semver() {
    assert!(target_newer("app", "1.2.9", "1.2.10"));
    assert!(target_newer("app", "1.2.10-preview.4", "1.2.10"));
    assert!(!target_newer("app", "1.2.10-pr.4", "1.2.10"));
    assert!(!target_newer("app", "1.2.10-pr.42.10.1", "1.2.11"));
    assert!(!target_newer("app", "1.2.10", "1.2.10"));
    assert!(!target_newer("app", "1.2.10", "1.2.9"));
    assert!(!target_newer("app", "1.2.9", "1.2.10-rc.1"));
    assert!(target_newer("core", "1.2.9", "1.2.10"));
}

#[test]
fn live_install_requires_webui_app_reexec_and_core_preservation() {
    use AppUpdateVariant::{Desktop, WebUi};
    assert!(apply_while_running("app", WebUi, true, true));
    assert!(!apply_while_running("core", WebUi, true, true));
    assert!(!apply_while_running("app", Desktop, true, true));
    assert!(!apply_while_running("app", WebUi, false, true));
    assert!(!apply_while_running("app", WebUi, true, false));
}
