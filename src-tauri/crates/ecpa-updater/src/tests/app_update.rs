use ecpa_core::plugins::plugin_github_token;
use super::*;

fn agent_test_home(name: &str) -> PathBuf {
    let path = ecpa_core::unique_test_temp_path(&format!("cpa-gui-agent-{name}"));
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn release_atom_parser_reads_first_release_tag() {
    let xml = r#"
          <feed>
            <entry>
              <link href="https://github.com/router-for-me/CLIProxyAPI/releases/tag/v7.2.80"/>
              <title>v7.2.80</title>
            </entry>
            <entry><title>v7.2.79</title></entry>
          </feed>
        "#;

    assert_eq!(release_tag_from_atom(xml).as_deref(), Some("v7.2.80"));
}

#[test]
fn app_update_modes_compare_independent_coordinates_but_only_update_the_installed_family() {
    use crate::app_version_series::AppVersionBaselines;
    let preview = "8.1.0-preview.20261103-1929";
    let stable = "1.2.10";
    for (family, package) in [("stable", stable), ("preview", preview)] {
        let baselines = AppVersionBaselines::from_local(
            Some(family),
            Some(stable),
            Some("20261103-1929"),
            package,
            None,
        );
        assert_eq!(baselines.stable.as_deref(), Some("v1.2.10"));
        assert_eq!(baselines.preview.as_deref(), Some("20261103-1929"));
        for (channel, candidate, newer) in [
            ("stable", "1.2.11", true),
            ("preview", "0.3.6-preview.20261104-1120", true),
            ("stable", "1.2.9", false),
            ("preview", "9.9.9-preview.20261102-1830", false),
            ("stable", "1.2.10+repacked", false),
            ("preview", "9.9.9-preview.20261103-1929", false),
            ("stable", "1.2.11", true),
        ] {
            let result = app_update_availability(channel, &baselines, package, candidate);
            assert_eq!(
                result.comparison_newer, newer,
                "{family}/{channel}/{candidate}"
            );
            assert_eq!(result.update_available, newer && family == channel);
            assert_eq!(result.install_available, newer || family != channel);
        }
        assert_eq!(
            app_update_availability("stable", &baselines, package, preview),
            AppUpdateAvailability::default()
        );
        assert_eq!(
            app_update_availability("preview", &baselines, package, stable),
            AppUpdateAvailability::default()
        );
    }
}

#[test]
fn app_update_legacy_unknown_coordinates_and_pinned_installs_remain_manual() {
    use crate::app_version_series::{AppVersionBaselines, AppVersionSeries};
    let preview = "8.1.0-preview.20261103-1929";
    let stable = "1.2.10";
    let legacy_preview = AppVersionBaselines::from_local(None, None, None, preview, Some(preview));
    assert_eq!(legacy_preview.preview.as_deref(), Some("20261103-1929"));
    assert_eq!(
        legacy_preview.installed_series,
        Some(AppVersionSeries::Preview)
    );
    assert!(legacy_preview.stable.is_none());
    for (channel, candidate, newer, installable) in [
        ("stable", stable, false, true),
        (
            "preview-20261102-1830",
            "2.0.0-preview.20261102-1830",
            false,
            true,
        ),
        (
            "preview-20261104-1830",
            "2.0.0-preview.20261104-1830",
            true,
            true,
        ),
        ("preview-20261103-1929", preview, false, false),
        ("preview-fix-login", "2.0.0-preview.dev", false, true),
        ("preview", "2.0.0-preview.dev", false, false),
    ] {
        assert_eq!(
            app_update_availability(channel, &legacy_preview, preview, candidate),
            AppUpdateAvailability {
                comparison_newer: newer,
                update_available: false,
                install_available: installable,
            }
        );
    }

    let legacy_stable = AppVersionBaselines::from_local(None, None, None, stable, Some(stable));
    assert_eq!(legacy_stable.stable.as_deref(), Some("v1.2.10"));
    assert_eq!(
        legacy_stable.installed_series,
        Some(AppVersionSeries::Stable)
    );
    assert!(legacy_stable.preview.is_none());
    assert!(app_update_availability("preview", &legacy_stable, stable, preview).install_available);
    for (family, reference, package, marker) in [
        (None, None, stable, None),
        (None, None, stable, Some("1.2.11")),
        (None, None, "1.2.10-pr.4", Some(stable)),
        (Some("unknown"), None, stable, Some(stable)),
        (Some("stable"), Some("1.2.9"), stable, Some(stable)),
    ] {
        let baselines = AppVersionBaselines::from_local(family, reference, None, package, marker);
        assert!(baselines.installed_series.is_none());
        let result = app_update_availability("stable", &baselines, package, "1.2.11");
        assert!(!result.update_available && !result.install_available);
    }
}

#[test]
fn app_update_validates_release_series_and_exact_preview_pin() {
    use crate::app_version_series::AppVersionSeries::{Preview, Stable};
    let preview = "8.1.0-preview.20261103-1929";
    assert!(validate_app_release_series(
        Preview,
        Some("preview-20261103-1929"),
        preview,
        "preview-20261103-1929"
    )
    .is_ok());
    assert!(validate_app_release_series(
        Preview,
        Some("preview-fix-login"),
        preview,
        "preview-fix-login"
    )
    .is_ok());
    assert!(validate_app_release_series(
        Preview,
        Some("preview-fix-login"),
        "8.1.0-preview.dev",
        "preview-fix-login"
    )
    .is_ok());
    assert!(validate_app_release_series(
        Preview,
        Some("preview-20261103-1929"),
        "8.1.0-preview.dev",
        "preview-20261103-1929"
    )
    .is_err());
    assert!(validate_app_release_series(
        Preview,
        Some("preview-20261103-1930"),
        preview,
        "preview-20261103-1930"
    )
    .is_err());
    assert!(validate_app_release_series(
        Preview,
        Some("preview-fix-login"),
        preview,
        "preview-20261103-1929"
    )
    .is_err());
    assert!(
        validate_app_release_series(Stable, None, preview, "v8.1.0-preview.20261103-1929").is_err()
    );
    assert!(validate_app_release_series(Stable, None, "8.1.0", "v8.1.0").is_ok());
    assert!(validate_app_release_series(Stable, None, "8.1.0", "v8.2.0").is_err());
    assert!(validate_app_release_series(
        Preview,
        Some("preview-fix-login"),
        "8.1.0",
        "preview-fix-login"
    )
    .is_err());
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn portable_update_helper_writes_a_distinct_startup_ack() {
    let work_dir = agent_test_home("portable-update-helper-ack");
    acknowledge_portable_update_helper_start(&work_dir).unwrap();

    let ack_path = portable_update_helper_ack_path(&work_dir);
    assert_eq!(
        ack_path.file_name().and_then(|value| value.to_str()),
        Some(PORTABLE_UPDATE_HELPER_ACK_FILE)
    );
    assert_eq!(
        fs::read_to_string(&ack_path).unwrap(),
        std::process::id().to_string()
    );
    assert_ne!(ack_path.file_name().unwrap(), "update-started.ack");
    fs::remove_dir_all(work_dir).unwrap();
}

#[test]
fn macos_update_helper_stays_inside_the_signed_app_bundle() {
    let current_exe =
        PathBuf::from("/Applications/EasyCLIProxyAPI.app/Contents/MacOS/EasyCLIProxyAPI");

    assert_eq!(macos_update_helper_path(&current_exe), current_exe);
}

#[test]
fn macos_dmg_eject_retries_busy_mounts_and_stops_after_success() {
    let mount_dir = Path::new("/private/tmp/update with spaces/mount");
    for busy_attempts in 0..3 {
        let mut attempts = 0;
        let mut waits = Vec::new();
        eject_macos_update_dmg_with_commands(
            mount_dir,
            |command, _| {
                assert_eq!(command.get_program(), "diskutil");
                assert_eq!(
                    command.get_args().collect::<Vec<_>>(),
                    [std::ffi::OsStr::new("eject"), mount_dir.as_os_str()]
                );
                attempts += 1;
                if attempts <= busy_attempts {
                    Err("Resource busy".to_string())
                } else {
                    Ok(())
                }
            },
            |duration| waits.push(duration),
        )
        .unwrap();
        assert_eq!(attempts, busy_attempts + 1);
        assert_eq!(waits, vec![Duration::from_millis(500); busy_attempts]);
    }
}

#[test]
fn macos_dmg_eject_falls_back_only_for_the_update_mount() {
    let mount_dir = Path::new("/private/tmp/update with spaces/mount");
    for force_succeeds in [true, false] {
        let mut eject_attempts = 0;
        let mut force_attempts = 0;
        let result = eject_macos_update_dmg_with_commands(
            mount_dir,
            |command, _| {
                if command.get_program() == "diskutil" {
                    eject_attempts += 1;
                    return Err("diskutil: Resource busy".to_string());
                }
                assert_eq!(command.get_program(), "hdiutil");
                assert_eq!(
                    command.get_args().collect::<Vec<_>>(),
                    [
                        std::ffi::OsStr::new("detach"),
                        std::ffi::OsStr::new("-force"),
                        mount_dir.as_os_str(),
                    ]
                );
                force_attempts += 1;
                if force_succeeds {
                    Ok(())
                } else {
                    Err("hdiutil: Resource busy".to_string())
                }
            },
            |_| {},
        );
        assert_eq!(eject_attempts, 3);
        assert_eq!(force_attempts, 1);
        if force_succeeds {
            result.unwrap();
        } else {
            let error = result.unwrap_err();
            assert!(error.contains("diskutil: Resource busy"));
            assert!(error.contains("hdiutil: Resource busy"));
        }
    }
}

#[test]
fn macos_dmg_staging_survives_cleanup_failure_without_bypassing_verification() {
    // Exercise successful staging and each fatal preparation step, even when
    // every eject attempt fails with the error reported in issue #301.
    for failure in [None, Some("ditto"), Some("codesign"), Some("spctl")] {
        let root = agent_test_home("macos-dmg-stage-busy");
        let source_app = root.join("mount").join("EasyCLIProxyAPI.app");
        let staged_app = root.join("staging/EasyCLIProxyAPI.app");
        fs::create_dir_all(&source_app).unwrap();
        fs::write(source_app.join("payload"), b"application").unwrap();
        let mut preparation = Vec::new();
        let mut cleanup_attempts = 0;
        let result = stage_macos_application_from_dmg_with_commands(
            &root.join("update.dmg"),
            &root,
            &staged_app,
            |command, _| {
                let program = command.get_program().to_str().unwrap();
                let args = command.get_args().collect::<Vec<_>>();
                if program == "diskutil" || args.first().is_some_and(|arg| *arg == "detach") {
                    cleanup_attempts += 1;
                    return Err("Resource busy".to_string());
                }
                preparation.push(program.to_string());
                if failure == Some(program) {
                    return Err(format!("{program} failed"));
                }
                if program == "ditto" {
                    assert_eq!(args, [source_app.as_os_str(), staged_app.as_os_str()]);
                    fs::create_dir_all(&staged_app).unwrap();
                    fs::copy(source_app.join("payload"), staged_app.join("payload")).unwrap();
                } else if program == "codesign" || program == "spctl" {
                    assert_eq!(args.last().copied(), Some(staged_app.as_os_str()));
                }
                Ok(())
            },
            |_| {},
        );
        assert_eq!(cleanup_attempts, 4);
        if let Some(failure) = failure {
            assert_eq!(result.unwrap_err(), format!("{failure} failed"));
            assert_eq!(preparation.last().map(String::as_str), Some(failure));
        } else {
            result.unwrap();
            assert_eq!(preparation, ["hdiutil", "ditto", "codesign", "spctl"]);
            assert_eq!(fs::read(staged_app.join("payload")).unwrap(), b"application");
        }
        assert!(source_app.join("payload").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn macos_dmg_missing_app_is_rejected_and_still_ejected() {
    let root = agent_test_home("macos-dmg-missing-app");
    let mut commands = Vec::new();
    let error = stage_macos_application_from_dmg_with_commands(
        &root.join("update.dmg"),
        &root,
        &root.join("staging/EasyCLIProxyAPI.app"),
        |command, _| {
            commands.push(command.get_program().to_string_lossy().into_owned());
            Ok(())
        },
        |_| panic!("Successful ejection should not wait"),
    )
    .unwrap_err();
    assert!(error.contains("missing EasyCLIProxyAPI.app"));
    assert_eq!(commands, ["hdiutil", "diskutil"]);
    assert!(!root.join("mount").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn macos_dmg_cleanup_preserves_busy_images_and_retries_later() {
    let root = agent_test_home("macos-dmg-cleanup");
    let mount_dir = root.join("mount");
    let archive = root.join("update.dmg");
    let mounted_file = mount_dir.join("mounted-file");
    fs::create_dir_all(&mount_dir).unwrap();
    fs::write(&archive, b"disk image").unwrap();
    fs::write(&mounted_file, b"mounted contents").unwrap();

    cleanup_macos_update_dmg_with_commands(
        &root,
        |_, _| Err("Resource busy".to_string()),
        |_| {},
    );
    assert_eq!(fs::read(&archive).unwrap(), b"disk image");
    assert_eq!(fs::read(&mounted_file).unwrap(), b"mounted contents");

    cleanup_macos_update_dmg_with_commands(
        &root,
        |command, _| {
            assert_eq!(command.get_program(), "diskutil");
            // Simulate the mounted contents disappearing after a successful eject.
            fs::remove_file(&mounted_file).unwrap();
            Ok(())
        },
        |_| panic!("Successful ejection should not wait"),
    );
    assert!(!archive.exists());
    assert!(!mount_dir.exists());

    cleanup_macos_update_dmg_with_commands(
        &root,
        |_, _| panic!("An already cleaned image should not be ejected again"),
        |_| panic!("An already cleaned image should not wait"),
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn macos_dmg_eject_skips_remaining_diskutil_retries_on_timeout() {
    let mount_dir = Path::new("/private/tmp/update with spaces/mount");
    let mut eject_attempts = 0;
    let mut force_attempts = 0;
    let mut waits = Vec::new();
    eject_macos_update_dmg_with_commands(
        mount_dir,
        |command, _| {
            if command.get_program() == "diskutil" {
                eject_attempts += 1;
                return Err("Failed to Eject application update DMG: timed out after 10s".to_string());
            }
            assert_eq!(command.get_program(), "hdiutil");
            force_attempts += 1;
            Ok(())
        },
        |duration| waits.push(duration),
    )
    .unwrap();
    assert_eq!(eject_attempts, 1);
    assert_eq!(force_attempts, 1);
    assert!(waits.is_empty());
}

#[test]
fn macos_dmg_cleanup_removes_archive_when_mount_dir_was_already_unmounted() {
    let root = agent_test_home("macos-dmg-cleanup-already-unmounted");
    let mount_dir = root.join("mount");
    let archive = root.join("update.dmg");
    fs::create_dir_all(&mount_dir).unwrap();
    fs::write(&archive, b"disk image").unwrap();

    cleanup_macos_update_dmg_with_commands(
        &root,
        |_, _| Err("Unable to find disk for mount".to_string()),
        |_| panic!("Already unmounted directory should not wait between diskutil retries"),
    );
    assert!(!mount_dir.exists());
    assert!(!archive.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn eject_macos_update_dmg_does_not_retry_when_volume_already_unmounted() {
    let mount_dir = Path::new("/private/tmp/update with spaces/mount");
    for message in ["Unable to find disk", "Failed to find disk"] {
        let mut eject_attempts = 0;
        let mut force_attempts = 0;
        let mut waits = Vec::new();
        eject_macos_update_dmg_with_commands(
            mount_dir,
            |command, _| {
                if command.get_program() == "diskutil" {
                    eject_attempts += 1;
                    return Err(format!(
                        "Failed to Eject application update DMG: {message} for {}",
                        mount_dir.display()
                    ));
                }
                force_attempts += 1;
                panic!("hdiutil detach -force must not be called when volume is already unmounted");
            },
            |duration| waits.push(duration),
        )
        .unwrap();
        assert_eq!(eject_attempts, 1);
        assert_eq!(force_attempts, 0);
        assert!(waits.is_empty());
    }
}

#[cfg(unix)]
#[test]
fn macos_update_command_runner_terminates_hung_processes_on_timeout() {
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 30; true"]);
    let started = Instant::now();
    let error = run_macos_update_command_with_timeout(
        &mut command,
        "Eject application update DMG",
        Duration::from_millis(100),
    )
    .unwrap_err();
    assert!(error.contains("timed out"));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn macos_update_command_deadlines_distinguish_detach_from_other_commands() {
    assert_eq!(
        macos_update_command_timeout(&Command::new("diskutil")),
        Duration::from_secs(10)
    );
    let mut detach = Command::new("hdiutil");
    detach.args(["detach", "-force", "/tmp/mount"]);
    assert_eq!(
        macos_update_command_timeout(&detach),
        Duration::from_secs(15)
    );
    let mut attach = Command::new("hdiutil");
    attach.arg("attach");
    assert_eq!(
        macos_update_command_timeout(&attach),
        Duration::from_secs(120)
    );
    for program in ["ditto", "codesign", "spctl"] {
        assert_eq!(
            macos_update_command_timeout(&Command::new(program)),
            Duration::from_secs(120)
        );
    }
}

#[test]
fn macos_update_output_drain_bounds_memory_and_work_per_poll() {
    let mut pipe = std::io::Cursor::new(vec![b'x'; 256 * 1024]);
    let mut output = Vec::new();
    assert!(!drain_macos_update_output(&mut pipe, &mut output).unwrap());
    assert_eq!(pipe.position(), 64 * 1024);
    assert_eq!(output.len(), 64 * 1024);
    for _ in 0..3 {
        assert!(!drain_macos_update_output(&mut pipe, &mut output).unwrap());
        assert_eq!(output.len(), 64 * 1024);
    }
    assert!(drain_macos_update_output(&mut pipe, &mut output).unwrap());
}

#[cfg(unix)]
#[test]
fn macos_update_command_timeout_also_covers_inherited_pipes_after_parent_exit() {
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 30 & exit 0"]);
    let started = Instant::now();
    let error = run_macos_update_command_with_timeout(
        &mut command,
        "inherited pipe test",
        Duration::from_millis(200),
    )
    .unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[cfg(unix)]
#[test]
fn macos_update_command_captures_failure_details_from_both_pipes() {
    let mut command = Command::new("sh");
    command.args([
        "-c",
        "printf stdout-detail; printf stderr-detail >&2; exit 7",
    ]);
    let error = run_macos_update_command_with_timeout(
        &mut command,
        "diagnostic test",
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert!(error.contains("stdout-detail"), "{error}");
    assert!(error.contains("stderr-detail"), "{error}");
    assert!(error.contains("7"), "{error}");
    assert!(!error.contains("timed out"), "{error}");
}

#[cfg(unix)]
#[test]
fn macos_update_command_drains_large_output_without_deadlocking() {
    let mut command = Command::new("sh");
    command.args(["-c", "dd if=/dev/zero bs=4096 count=64 2>/dev/null; (dd if=/dev/zero bs=4096 count=64 2>/dev/null) >&2"]);
    run_macos_update_command_with_timeout(
        &mut command,
        "large output test",
        Duration::from_secs(5),
    )
    .unwrap();
}

fn portable_update_test_asset(version: &str, arch: &str) -> PortableUpdateAsset {
    let (_, display, suffix) = portable_update_asset_platform().unwrap();
    let name = format!("EasyCLIProxyAPI-v{version}-{display}-{arch}.{suffix}");
    PortableUpdateAsset {
        url: format!("{APP_RELEASE_DOWNLOAD_PREFIX}v{version}/{name}"),
        fallback_urls: Vec::new(),
        sha256: "ab".repeat(32),
        size_bytes: 1024,
    }
}

#[cfg(windows)]
fn portable_update_test_legacy_asset(version: &str, arch: &str) -> PortableUpdateAsset {
    let name = format!("EasyCLIProxyAPI-update-v{version}-Windows-{arch}.zip");
    PortableUpdateAsset {
        url: format!("{APP_RELEASE_DOWNLOAD_PREFIX}v{version}/{name}"),
        fallback_urls: Vec::new(),
        sha256: "ab".repeat(32),
        size_bytes: 1024,
    }
}

fn portable_update_test_manifest(version: &str) -> PortableUpdateManifest {
    let (platform, _, _) = portable_update_asset_platform().unwrap();
    PortableUpdateManifest {
        schema_version: 1,
        version: version.to_string(),
        published_at: "2026-07-24T00:00:00.000Z".to_string(),
        release_notes: HashMap::new(),
        release_notes_history: serde_json::Value::Null,
        release_url: format!(
            "https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/v{version}"
        ),
        assets: [
            (
                format!("{platform}-amd64"),
                portable_update_test_asset(version, "amd64"),
            ),
            (
                format!("{platform}-aarch64"),
                portable_update_test_asset(version, "aarch64"),
            ),
        ]
        .into_iter()
        .collect(),
        full_assets: None,
        web_assets: None,
    }
}

#[test]
fn skipped_release_notes_exclude_endpoints_and_sort_stable_versions() {
    let history = serde_json::json!({
        "1.1.0": { "en": "Already installed" },
        "1.2.0": { "en": "Earlier release" },
        "1.2.1-preview.1": { "en": "Preview" },
        "1.2.9": { "en": "Before 1.2.10" },
        "1.2.10": { "ja": "更新内容", "en": " " },
        "1.2.11": "Unlocalized",
        "1.3.0": { "en": "Target" },
        "1.4.0": { "en": "Later release" },
        "invalid": { "en": "Invalid version" },
    });
    let manifest: PortableUpdateManifest = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1,
        "version": "1.3.0",
        "publishedAt": "2026-07-24T00:00:00.000Z",
        "releaseUrl": "https://example.com/release",
        "assets": {},
        "releaseNotesHistory": history,
    }))
    .unwrap();
    let entries = skipped_release_notes(&manifest.release_notes_history, "v1.1.0", "v1.3.0");
    let versions: Vec<_> = entries.iter().map(|entry| entry.version.as_str()).collect();
    assert_eq!(versions, ["1.2.10", "1.2.9", "1.2.0"]);
    assert_eq!(entries[0].release_notes.len(), 1);
    assert_eq!(entries[0].release_notes["ja"], "更新内容");
    for (current, target) in [
        ("1.3.0", "1.3.0"),
        ("1.2.11", "1.3.0"),
        ("1.1.0", "1.3.0-preview"),
    ] {
        assert!(skipped_release_notes(&history, current, target).is_empty());
    }
    assert!(skipped_release_notes(&serde_json::Value::Null, "1.1.0", "1.3.0").is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn proxy_ca_native_roots_connect_regression() {
    if let Ok(proxy) = std::env::var("CPA_TLS_FIXTURE_PROXY") {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let check_client = build_http_client_with_proxy(
                reqwest::Client::builder().timeout(Duration::from_secs(5)),
                &proxy,
                "fixture client",
            ).unwrap();
            let download_client = http_client(&proxy, &[]).unwrap();
            let webpki_only = build_http_client_with_proxy(
                reqwest::Client::builder().tls_built_in_native_certs(false)
                    .timeout(Duration::from_secs(5)),
                &proxy, "public roots fixture client",
            ).unwrap();
            let error = fetch_portable_update_manifest_url(&webpki_only, "https://update.test/manifest.json")
                .await.unwrap_err();
            assert!(error.contains("issuer is not trusted"), "{error}");
            for client in [&check_client, &download_client] {
                let manifest = fetch_portable_update_manifest_url(
                    client, "https://update.test/manifest.json",
                ).await.unwrap();
                assert_eq!(manifest.version, "1.2.3");
                let archive = client.get("https://update.test/archive").send().await
                    .unwrap().error_for_status().unwrap().bytes().await.unwrap();
                assert_eq!(archive.as_ref(), b"fixture archive");
                for (host, expected) in [
                    ("untrusted.test", "issuer is not trusted"),
                    ("mismatch.test", "hostname mismatch"),
                ] {
                    let error = fetch_portable_update_manifest_url(
                        client, &format!("https://private-user:private-password@{host}/secret-path?token=private-token"),
                    ).await.unwrap_err();
                    assert!(error.contains(expected), "{error}");
                    for secret in ["private-user", "private-password", "secret-path", "private-token", host, "proxy-password"] {
                        assert!(!error.contains(secret), "{error}");
                    }
                }
                let port = std::env::var("CPA_TLS_FIXTURE_PLAIN").unwrap();
                for host in ["localhost", "127.0.0.1"] {
                    assert_eq!(client.get(format!("http://{host}:{port}/archive"))
                        .send().await.unwrap().bytes().await.unwrap().as_ref(), b"fixture archive");
                }
                let ipv6_port = std::env::var("CPA_TLS_FIXTURE_IPV6").unwrap();
                assert_eq!(client.get(format!("http://[::1]:{ipv6_port}/archive"))
                    .send().await.unwrap().bytes().await.unwrap().as_ref(), b"fixture archive");
            }
            let tls_address = std::env::var("CPA_TLS_FIXTURE_TLS").unwrap().parse().unwrap();
            let direct = build_http_client_with_proxy(
                reqwest::Client::builder().resolve("update.test", tls_address)
                    .timeout(Duration::from_secs(5)),
                "", "direct fixture client",
            ).unwrap();
            direct.get(format!("https://update.test:{}/archive", tls_address.port()))
                .send().await.unwrap().error_for_status().unwrap();
            let failed_proxy = build_http_client_with_proxy(
                reqwest::Client::builder().timeout(Duration::from_secs(5)),
                &std::env::var("CPA_TLS_FIXTURE_FAILED_PROXY").unwrap(), "fixture client",
            ).unwrap();
            let error = fetch_portable_update_manifest_url(&failed_proxy, "https://update.test/manifest.json")
                .await.unwrap_err();
            assert!(error.contains("Proxy connection failed"), "{error}");
            assert!(!error.contains("proxy-password"), "{error}");
        });
        return;
    }
    let manifest = portable_update_test_manifest("1.2.3");
    let assets = manifest
        .assets
        .iter()
        .map(|(name, asset)| {
            (
                name.clone(),
                serde_json::json!({
                    "url": asset.url, "sha256": asset.sha256, "sizeBytes": asset.size_bytes,
                }),
            )
        })
        .collect::<serde_json::Map<String, serde_json::Value>>();
    let payload = serde_json::json!({
        "schemaVersion": manifest.schema_version, "version": manifest.version,
        "publishedAt": manifest.published_at, "releaseUrl": manifest.release_url,
        "assets": assets,
    });
    let status = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tests/fixtures/proxy_ca.py"))
        .arg(std::env::current_exe().unwrap())
        .env("CPA_TLS_MANIFEST", payload.to_string())
        .status()
        .expect("Python 3 and OpenSSL are required for the isolated TLS fixture");
    assert!(
        status.success(),
        "isolated TLS/CONNECT fixture failed: {status}"
    );
}

#[test]
fn portable_update_manifest_uses_only_explicit_locale_release_notes() {
    let mut value = serde_json::json!({
        "schemaVersion": 1,
        "version": "1.2.3",
        "publishedAt": "2026-09-19T00:00:00Z",
        "releaseUrl": "https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/v1.2.3",
        "assets": {}
    });
    let legacy: PortableUpdateManifest = serde_json::from_value(value.clone()).unwrap();
    assert!(legacy.release_notes.is_empty());
    value["releaseNotes"] = serde_json::json!({
        "zh-CN": "## 新增\n\n- 更新说明。\n",
        "en": "## Added\n\n- Release notes.\n",
        "pt-BR": "## Novidades\n\n- Notas da versão.\n",
        "ja": null,
        "zh-TW": "  ",
        "fr": "Unsupported locale"
    });
    let with_notes: PortableUpdateManifest = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        with_notes.release_notes.get("zh-CN").map(String::as_str),
        Some("## 新增\n\n- 更新说明。\n")
    );
    assert_eq!(with_notes.release_notes.len(), 3);
    assert!(with_notes.release_notes.contains_key("en"));
    assert_eq!(
        with_notes.release_notes.get("pt-BR").map(String::as_str),
        Some("## Novidades\n\n- Notas da versão.\n")
    );
    assert!(!with_notes.release_notes.contains_key("ja"));
    assert!(!with_notes.release_notes.contains_key("zh-TW"));
    for unlocalized in [serde_json::Value::Null, serde_json::json!("Legacy notes")] {
        value["releaseNotes"] = unlocalized;
        let unavailable: PortableUpdateManifest = serde_json::from_value(value.clone()).unwrap();
        assert!(unavailable.release_notes.is_empty());
    }
}

#[test]
fn portable_update_manifest_validates_every_present_github_asset() {
    let manifest = portable_update_test_manifest("1.2.3");
    assert!(validate_portable_update_manifest(&manifest).is_ok());

    #[cfg(windows)]
    {
        let mut legacy_manifest = portable_update_test_manifest("1.2.3");
        legacy_manifest.assets.insert(
            "windows-amd64".to_string(),
            portable_update_test_legacy_asset("1.2.3", "amd64"),
        );
        legacy_manifest.assets.insert(
            "windows-aarch64".to_string(),
            portable_update_test_legacy_asset("1.2.3", "aarch64"),
        );
        assert!(validate_portable_update_manifest(&legacy_manifest).is_ok());

        let mut dual_manifest = portable_update_test_manifest("1.2.3");
        dual_manifest.assets = [
            (
                "windows-amd64".to_string(),
                portable_update_test_legacy_asset("1.2.3", "amd64"),
            ),
            (
                "windows-aarch64".to_string(),
                portable_update_test_legacy_asset("1.2.3", "aarch64"),
            ),
        ]
        .into_iter()
        .collect();
        dual_manifest.full_assets = Some(
            [
                (
                    "windows-amd64".to_string(),
                    portable_update_test_asset("1.2.3", "amd64"),
                ),
                (
                    "windows-aarch64".to_string(),
                    portable_update_test_asset("1.2.3", "aarch64"),
                ),
            ]
            .into_iter()
            .collect(),
        );
        assert!(validate_portable_update_manifest(&dual_manifest).is_ok());
    }

    let (platform, _, _) = portable_update_asset_platform().unwrap();
    let mut empty = portable_update_test_manifest("1.2.3");
    empty.assets.clear();
    assert!(validate_portable_update_manifest(&empty).is_err());

    let mut unknown_arch = portable_update_test_manifest("1.2.3");
    let asset = unknown_arch
        .assets
        .remove(&format!("{platform}-aarch64"))
        .unwrap();
    unknown_arch
        .assets
        .insert(format!("{platform}-riscv64"), asset);
    assert!(validate_portable_update_manifest(&unknown_arch).is_err());

    let mut invalid_timestamp = portable_update_test_manifest("1.2.3");
    invalid_timestamp.published_at = "not-a-timestamp".to_string();
    assert!(validate_portable_update_manifest(&invalid_timestamp).is_err());

    let mut foreign_host = portable_update_test_manifest("1.2.3");
    foreign_host
            .assets
            .get_mut(&format!("{platform}-amd64"))
            .unwrap()
            .url = "https://github.com.example.invalid/router-for-me/EasyCLIProxyAPI/releases/download/v1.2.3/update.zip".to_string();
    assert!(validate_portable_update_manifest(&foreign_host).is_err());

    let mut mismatched_tag = portable_update_test_manifest("1.2.3");
    let (_, display, suffix) = portable_update_asset_platform().unwrap();
    mismatched_tag
        .assets
        .get_mut(&format!("{platform}-amd64"))
        .unwrap()
        .url = format!(
        "{APP_RELEASE_DOWNLOAD_PREFIX}v9.9.9/EasyCLIProxyAPI-v1.2.3-{display}-amd64.{suffix}"
    );
    assert!(validate_portable_update_manifest(&mismatched_tag).is_err());

    let mut preview_manifest = portable_update_test_manifest("0.3.6-preview");
    preview_manifest.release_url =
        "https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/preview-20261104-1623".to_string();
    for arch in ["amd64", "aarch64"] {
        preview_manifest
            .assets
            .get_mut(&format!("{platform}-{arch}"))
            .unwrap()
            .url = format!(
            "{APP_RELEASE_DOWNLOAD_PREFIX}preview-20261104-1623/EasyCLIProxyAPI-v0.3.6-preview-{display}-{arch}.{suffix}"
        );
    }
    for arch in ["amd64", "aarch64"] {
        let mut single_arch = preview_manifest.clone();
        let key = format!("{platform}-{arch}");
        single_arch.assets.retain(|name, _| name == &key);
        assert!(validate_portable_update_manifest(&single_arch).is_ok());
        single_arch.full_assets = Some(single_arch.assets.clone());
        assert!(validate_portable_update_manifest(&single_arch).is_ok());

        let mut bad_checksum = single_arch.clone();
        bad_checksum.assets.get_mut(&key).unwrap().sha256 = "invalid".to_string();
        assert!(validate_portable_update_manifest(&bad_checksum).is_err());
        let mut wrong_arch = single_arch.clone();
        let other_arch = if arch == "amd64" { "aarch64" } else { "amd64" };
        wrong_arch.full_assets.as_mut().unwrap().get_mut(&key).unwrap().url =
            preview_manifest.assets[&format!("{platform}-{other_arch}")].url.clone();
        assert!(validate_portable_update_manifest(&wrong_arch).is_err());

        let mut bad_fallback = single_arch;
        bad_fallback
            .full_assets
            .as_mut()
            .unwrap()
            .get_mut(&key)
            .unwrap()
            .fallback_urls = vec!["https://untrusted.example.com/package.zip".into()];
        assert!(validate_portable_update_manifest_for_repository(
            &bad_fallback,
            Some("mirror-owner/EasyCLIProxyAPI"),
        ).is_err());
    }
}

#[test]
fn preview_channel_marker_is_not_a_release_tag() {
    assert_eq!(
        update_channel_tag("preview"),
        Some(PREVIEW_CHANNEL_MARKER.to_string())
    );
    assert_eq!(normalize_update_channel("preview"), "preview");
    // A deleted rolling tag must never be produced as a channel tag.
    assert_ne!(update_channel_tag("preview").as_deref(), Some("only-preview"));
}

#[test]
fn portable_update_asset_file_name_extracts_package_name() {
    assert_eq!(
        portable_update_asset_file_name(
            "https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v0.3.0/EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip"
        ),
        Some("EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip".to_string())
    );
    assert_eq!(
        portable_update_asset_file_name(
            "https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/preview-20261104-1623/EasyCLIProxyAPI-v0.3.6-preview-Linux-amd64.tar.gz"
        ),
        Some("EasyCLIProxyAPI-v0.3.6-preview-Linux-amd64.tar.gz".to_string())
    );
}

#[test]
fn preview_url_whitelist_rejects_the_retired_rolling_tag() {
    assert!(select_latest_preview_tag(&["preview-20261104-1623".to_string()]).is_some());
    // Anything that is not a `v*` tag, a `preview-*` tag or a timestamp is not a
    // preview release the client should trust.
    assert!(select_latest_preview_tag(&["only-preview".to_string()]).is_none());
}

#[test]
fn github_token_prefers_configured_setting_over_environment() {
    let settings = serde_json::json!({ "github-token": "  configured-token  " });
    assert_eq!(
        plugin_github_token(&settings, Some("env-token".to_string())).as_deref(),
        Some("configured-token")
    );
}

#[test]
fn github_token_falls_back_to_environment_and_ignores_blanks() {
    let empty = serde_json::json!({ "github-token": "   " });
    assert_eq!(
        plugin_github_token(&empty, Some("env-token".to_string())).as_deref(),
        Some("env-token")
    );
    assert_eq!(plugin_github_token(&empty, None), None);
}

#[test]
fn portable_update_asset_accepts_only_the_configured_gitcode_fallback() {
    let mut asset = portable_update_test_asset("1.2.3", "amd64");
    let (_, display, suffix) = portable_update_asset_platform().unwrap();
    let filename = format!("EasyCLIProxyAPI-v1.2.3-{display}-amd64.{suffix}");
    asset.fallback_urls = vec![gitcode_release_attachment_url(
        "mirror-owner/EasyCLIProxyAPI",
        "v1.2.3",
        &filename,
    )];
    assert!(validate_portable_update_asset_fallbacks_for_repository(
        &asset,
        "v1.2.3",
        &[&filename],
        Some("mirror-owner/EasyCLIProxyAPI"),
    )
    .is_ok());
    assert!(validate_portable_update_asset_fallbacks_for_repository(
        &asset,
        "v1.2.3",
        &[&filename],
        Some("another-owner/EasyCLIProxyAPI"),
    )
    .is_err());

    for fallback in [
        gitcode_release_attachment_url("mirror-owner/EasyCLIProxyAPI", "v9.9.9", &filename),
        gitcode_release_attachment_url("mirror-owner/EasyCLIProxyAPI", "v1.2.3", "wrong.zip"),
        "https://untrusted.example.com/package.zip".to_string(),
    ] {
        asset.fallback_urls = vec![fallback];
        assert!(validate_portable_update_asset_fallbacks_for_repository(
            &asset,
            "v1.2.3",
            &[&filename],
            Some("mirror-owner/EasyCLIProxyAPI"),
        )
        .is_err());
    }

    let fallback = gitcode_release_attachment_url(
        "mirror-owner/EasyCLIProxyAPI",
        "v1.2.3",
        &filename,
    );
    asset.fallback_urls = vec![fallback.clone(), fallback];
    assert!(validate_portable_update_asset_fallbacks_for_repository(
        &asset,
        "v1.2.3",
        &[&filename],
        Some("mirror-owner/EasyCLIProxyAPI"),
    )
    .is_err());
}

#[test]
fn portable_update_unconfigured_fallbacks_are_accepted_but_never_downloaded() {
    let mut asset = portable_update_test_asset("1.2.3", "amd64");
    let (_, display, suffix) = portable_update_asset_platform().unwrap();
    let filename = format!("EasyCLIProxyAPI-v1.2.3-{display}-amd64.{suffix}");
    let fallback =
        gitcode_release_attachment_url("mirror-owner/EasyCLIProxyAPI", "v1.2.3", &filename);
    for fallbacks in [
        vec![],
        vec![fallback.clone()],
        vec![fallback.clone(), fallback],
        vec!["https://untrusted.example.com/package.zip".to_string()],
        vec!["not a URL".to_string()],
    ] {
        asset.fallback_urls = fallbacks;
        validate_portable_update_asset_fallbacks_for_repository(
            &asset,
            "v1.2.3",
            &[&filename],
            None,
        )
        .unwrap();

        let mut manifest = portable_update_test_manifest("1.2.3");
        for manifest_asset in manifest.assets.values_mut() {
            manifest_asset.fallback_urls = asset.fallback_urls.clone();
        }
        manifest.full_assets = Some(manifest.assets.clone());
        validate_portable_update_manifest_for_repository(&manifest, None).unwrap();

        for source in [
            VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
            VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode),
            VersionDownloadCandidate::builtin(VersionDownloadSource::GhProxy),
            VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast),
            VersionDownloadCandidate::custom("https://mirror.example.com/"),
        ] {
            let result = portable_update_download_url_for_repository(&asset, &source, None);
            if source.source == VersionDownloadSource::Gitcode {
                assert!(result.is_err());
            } else {
                assert_eq!(
                    result.unwrap(),
                    version_source_url(&source, &asset.url),
                    "{source:?}"
                );
            }
        }

        for invalid_primary in [
            "https://untrusted.example.com/package.zip".to_string(),
            asset.url.replace("v1.2.3/", "v9.9.9/"),
        ] {
            let mut invalid_manifest = manifest.clone();
            invalid_manifest.assets.values_mut().next().unwrap().url = invalid_primary;
            assert!(
                validate_portable_update_manifest_for_repository(&invalid_manifest, None).is_err()
            );
        }
    }
}

#[test]
fn portable_update_download_uses_only_the_selected_source() {
    let mut asset = portable_update_test_asset("1.2.3", "amd64");
    let (_, display, suffix) = portable_update_asset_platform().unwrap();
    let filename = format!("EasyCLIProxyAPI-v1.2.3-{display}-amd64.{suffix}");
    asset.fallback_urls = vec![gitcode_release_attachment_url(
        "mirror-owner/EasyCLIProxyAPI",
        "v1.2.3",
        &filename,
    )];

    let github_url = portable_update_download_url_for_repository(
        &asset,
        &VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
        Some("mirror-owner/EasyCLIProxyAPI"),
    )
    .unwrap();
    assert_eq!(github_url, asset.url);

    let gitcode_url = portable_update_download_url_for_repository(
        &asset,
        &VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode),
        Some("mirror-owner/EasyCLIProxyAPI"),
    )
    .unwrap();
    assert_eq!(gitcode_url, asset.fallback_urls[0]);

    for source in [
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhProxy),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast),
        VersionDownloadCandidate::custom("https://mirror.example.com/"),
    ] {
        assert_eq!(
            portable_update_download_url_for_repository(
                &asset,
                &source,
                Some("mirror-owner/EasyCLIProxyAPI"),
            )
            .unwrap(),
            version_source_url(&source, &asset.url),
        );
    }
    asset.fallback_urls.clear();
    assert!(portable_update_download_url_for_repository(
        &asset,
        &VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode),
        Some("mirror-owner/EasyCLIProxyAPI"),
    )
    .is_err());
}

#[test]
fn unavailable_selected_sources_fail_instead_of_using_github() {
    assert!(validate_version_download_source(
        &VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode),
        false,
    )
    .is_err());
    assert!(validate_version_download_source(
        &VersionDownloadCandidate::builtin(VersionDownloadSource::Custom),
        true,
    )
    .is_err());
    assert!(validate_version_download_source(
        &VersionDownloadCandidate::custom("http://invalid.example.com/"),
        true,
    )
    .is_err());
}

#[test]
fn custom_mirror_urls_are_normalized() {
    assert_eq!(
        normalize_custom_download_mirror_url(" https://mirror.example.com/base ").unwrap(),
        "https://mirror.example.com/base/"
    );
    assert!(normalize_custom_download_mirror_url("http://mirror.example.com/").is_err());
    assert!(normalize_custom_download_mirror_url("https://mirror.example.com/?token=x").is_err());
}

#[test]
fn custom_mirror_is_used_for_portable_update_downloads() {
    let asset = portable_update_test_asset("1.2.3", "amd64");
    let source = VersionDownloadCandidate::custom("https://mirror.example.com/");
    let url = portable_update_download_url(&asset, &source).unwrap();
    assert_eq!(url, format!("https://mirror.example.com/{}", asset.url));
}

// A local CONNECT proxy records every attempted origin. All remote traffic is
// intercepted before TLS; no public source or real kernel is needed.
async fn fixed_source_failure_regression(stall: bool) {
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut sources = vec![
        VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhProxy),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast),
        VersionDownloadCandidate::custom("https://first.example.com/"),
        VersionDownloadCandidate::custom("https://second.example.com/"),
    ];
    if configured_gitcode_gui_repository().is_some()
        && configured_gitcode_core_repository().is_some()
    {
        sources.push(VersionDownloadCandidate::builtin(
            VersionDownloadSource::Gitcode,
        ));
    }
    for source in sources {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    loop {
                        let mut buffer = [0; 1024];
                        let count = stream.read(&mut buffer).await.unwrap();
                        if count == 0 {
                            return;
                        }
                        request.extend_from_slice(&buffer[..count]);
                        if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                            break;
                        }
                    }
                    recorded.lock().unwrap().push(
                        String::from_utf8(request)
                            .unwrap()
                            .lines()
                            .next()
                            .unwrap()
                            .to_string(),
                    );
                    if stall {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    } else {
                        let _ = stream.write_all(b"HTTP/1.1 504 Gateway Timeout\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    }
                });
            }
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all(format!("http://{address}")).unwrap())
            .timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        let expected_host = if source.source == VersionDownloadSource::Gitcode {
            "api.gitcode.com".to_string()
        } else {
            reqwest::Url::parse(&version_source_url(&source, APP_UPDATE_MANIFEST_URL))
                .unwrap()
                .host_str()
                .unwrap()
                .to_string()
        };
        let started = Instant::now();
        // A second attempt must use exactly the same selection after failure.
        for _ in 0..2 {
            let before = requests.lock().unwrap().len();
            let error = fetch_portable_update_manifest(&client, source.clone(), None)
                .await
                .expect_err("manifest check should fail");
            assert!(error.contains(&source.display_name()), "{error}");
            if stall {
                assert!(error.contains("timed out"), "{error}");
            }
            assert_eq!(requests.lock().unwrap().len() - before, 1);
            assert!(fetch_release(&client, None, source.clone()).await.is_err());
            assert!(fetch_core_versions_from_source(
                &client,
                &source,
                configured_gitcode_core_repository()
            )
            .await
            .is_err());
        }
        // Atom/page and API/Atom alternatives stay within the selected source.
        let requests = requests.lock().unwrap().clone();
        let expected_count = if source.source == VersionDownloadSource::Gitcode {
            6
        } else {
            10
        };
        assert_eq!(requests.len(), expected_count, "{requests:?}");
        assert!(
            requests.iter().all(|line| {
                line == &format!("CONNECT {expected_host}:443 HTTP/1.1")
                    || (source.source == VersionDownloadSource::Github
                        && line == "CONNECT api.github.com:443 HTTP/1.1")
            }),
            "{requests:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        println!(
            "fixed source {}: {} requests, {:?}, stall={stall}",
            source.key(),
            requests.len(),
            started.elapsed()
        );
        server.abort();
    }
}

#[tokio::test]
async fn fixed_source_http_504_never_contacts_another_source() {
    fixed_source_failure_regression(false).await;
}

#[tokio::test]
async fn fixed_source_timeout_never_contacts_another_source() {
    fixed_source_failure_regression(true).await;
}

#[tokio::test]
async fn unavailable_gitcode_preview_does_not_contact_github() {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let error = fetch_portable_update_manifest(
        &client,
        VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode),
        Some("preview-20261104-1623"),
    )
    .await
    .expect_err("GitCode does not provide preview releases");
    assert!(
        error.contains("selected GitCode source is not available"),
        "{error}"
    );
}

#[test]
fn portable_update_state_supports_cancellation_and_snapshot_recovery() {
    let state = AppUpdateState::default();
    let pending = PendingAppUpdate {
        version: "1.2.3".to_string(),
        asset: portable_update_test_asset("1.2.3", "amd64"),
        arch: "amd64".to_string(),
        variant: AppUpdateVariant::Desktop,
    };
    state.set_available(AppUpdateTask {
        phase: "available".to_string(),
        target_version: Some("1.2.3".to_string()),
        ..AppUpdateTask::default()
    });

    let token = CancellationToken::new();
    state.start(token.clone()).unwrap();
    assert_eq!(state.snapshot().phase, "checking");
    assert!(state.start(CancellationToken::new()).is_err());
    state.start_download(&pending).unwrap();
    let recovered = state.snapshot();
    assert!(recovered.running);
    assert!(recovered.cancellable);
    assert_eq!(recovered.phase, "downloading");

    state.cancel();
    assert!(token.is_cancelled());
    let finished = state.finish("cancelled", Some("cancelled".to_string()));
    assert!(!finished.running);
    assert!(!finished.cancellable);
    assert_eq!(state.snapshot().phase, "cancelled");
}

#[tokio::test]
async fn installing_refreshes_an_old_offer_and_bypasses_cached_manifest_responses() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/releases/latest/manifest.json",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move {
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut request = Vec::new();
        loop {
            let mut buffer = [0; 1024];
            let count = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
                .await
                .unwrap()
                .unwrap();
            assert!(count > 0);
            request.extend_from_slice(&buffer[..count]);
            if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                break;
            }
        }
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        let fresh = request.contains("manifest.json?_=")
            && request.contains("cache-control: no-cache")
            && request.contains("pragma: no-cache");
        let manifest = portable_update_test_manifest(if fresh { "0.3.3" } else { "0.3.2" });
        let assets: serde_json::Map<String, serde_json::Value> = manifest
            .assets
            .iter()
            .map(|(key, asset)| {
                (
                    key.clone(),
                    serde_json::json!({
                        "url": asset.url, "sha256": asset.sha256, "sizeBytes": asset.size_bytes,
                    }),
                )
            })
            .collect();
        let body = serde_json::json!({
            "schemaVersion": 1, "version": manifest.version,
            "publishedAt": manifest.published_at, "releaseUrl": manifest.release_url,
            "assets": assets,
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len(),
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let state = AppUpdateState::default();
    state.set_available(AppUpdateTask {
        phase: "available".to_string(),
        target_version: Some("v0.3.2".to_string()),
        total_bytes: Some(1),
        ..AppUpdateTask::default()
    });
    let token = CancellationToken::new();
    state.start(token.clone()).unwrap();
    let pending = refresh_app_update_for_install(&state, &token, async {
        let manifest = fetch_portable_update_manifest_url(&client, &url).await?;
        let (key, arch) = portable_update_target().unwrap();
        Ok(PendingAppUpdate {
            version: normalize_version(&manifest.version),
            asset: manifest.assets.get(key).unwrap().clone(),
            arch: arch.to_string(),
            variant: AppUpdateVariant::Desktop,
        })
    })
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(pending.version, "v0.3.3");
    assert!(pending.asset.url.contains("/v0.3.3/"));
    assert_eq!(state.snapshot().target_version.as_deref(), Some("v0.3.3"));
    assert_eq!(state.snapshot().total_bytes, Some(pending.asset.size_bytes));
    assert_eq!(state.snapshot().phase, "downloading");
    state.set_available(AppUpdateTask::default());
    assert_eq!(state.snapshot().target_version.as_deref(), Some("v0.3.3"));
}

#[tokio::test]
async fn failed_or_cancelled_refresh_never_downloads_the_previous_offer() {
    let state = AppUpdateState::default();
    state.set_available(AppUpdateTask {
        phase: "available".to_string(),
        target_version: Some("v0.3.2".to_string()),
        ..AppUpdateTask::default()
    });
    let token = CancellationToken::new();
    state.start(token.clone()).unwrap();
    let result = refresh_app_update_for_install(&state, &token, async {
        Err("version check failed".to_string())
    })
    .await;
    assert_eq!(result.err().as_deref(), Some("version check failed"));
    assert_eq!(state.snapshot().phase, "checking");
    assert!(state.snapshot().target_version.is_none());
    state.finish("failed", None);

    let token = CancellationToken::new();
    state.start(token.clone()).unwrap();
    let refresh = refresh_app_update_for_install(
        &state,
        &token,
        std::future::pending::<Result<PendingAppUpdate, String>>(),
    );
    let (result, _) = tokio::join!(refresh, async {
        state.cancel();
    });
    assert_eq!(result.err().as_deref(), Some("Application update download canceled"));
    assert!(state.snapshot().target_version.is_none());
    let pending = PendingAppUpdate {
        version: "v0.3.3".to_string(),
        asset: portable_update_test_asset("0.3.3", "amd64"),
        arch: "amd64".to_string(),
        variant: AppUpdateVariant::Desktop,
    };
    assert!(state.start_download(&pending).is_err());
}

#[test]
fn sha256_file_hashes_exact_portable_asset_bytes() {
    let root = agent_test_home("portable-sha256");
    let asset = root.join("update.zip");
    fs::write(&asset, b"EasyCLIProxyAPI portable update").unwrap();

    assert_eq!(
        sha256_file(&asset).unwrap(),
        "ade7a05bacf7c9144319c0f0cf431700a8883d3f6effd3613c60749dfba1eb52"
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
fn write_portable_update_zip(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
    use zip::write::SimpleFileOptions;

    let file = File::create(path).unwrap();
    let mut archive = zip::ZipWriter::new(file);
    for (name, contents, unix_mode) in entries {
        let mut options = SimpleFileOptions::default();
        if let Some(mode) = unix_mode {
            options = options.unix_permissions(*mode);
        }
        archive.start_file(*name, options).unwrap();
        archive.write_all(contents).unwrap();
    }
    archive.finish().unwrap();
}

#[cfg(windows)]
#[test]
fn portable_update_zip_accepts_the_complete_release_package() {
    let root = agent_test_home("portable-zip");
    let valid_zip = root.join("valid.zip");
    let manifest = br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI","version":"1.2.3","platform":"windows","arch":"amd64","autoUpdate":true}"#;
    write_portable_update_zip(
            &valid_zip,
            &[
                (
                    "EasyCLIProxyAPI-v1.2.3-Windows-amd64/EasyCLIProxyAPI.exe",
                    b"new executable",
                    None,
                ),
                (
                    "EasyCLIProxyAPI-v1.2.3-Windows-amd64/portable-app.json",
                    manifest,
                    None,
                ),
                (
                    "EasyCLIProxyAPI-v1.2.3-Windows-amd64/core-version.txt",
                    b"7.2.109\n",
                    None,
                ),
                (
                    "EasyCLIProxyAPI-v1.2.3-Windows-amd64/cpa-core/CLIProxyAPI_7.2.109_windows_amd64.zip",
                    b"core archive",
                    None,
                ),
            ],
        );
    let extracted = extract_portable_update_archive(&valid_zip, &root.join("valid")).unwrap();
    assert_eq!(extracted.manifest.version, "1.2.3");
    assert!(extracted.manifest.auto_update);
    assert_eq!(
        extracted.core_archive_name,
        Some("CLIProxyAPI_7.2.109_windows_amd64.zip".to_string())
    );
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("cpa-core")).unwrap();
    fs::write(app_dir.join(CORE_VERSION_FILE), b"7.2.100\n").unwrap();
    let executable = app_dir.join(PORTABLE_APP_BINARY);
    fs::write(&executable, b"old executable").unwrap();
    let work = root.join("EasyCLIProxyAPI-update-test");
    let pending = PendingAppUpdate {
        version: "1.2.3".into(),
        asset: portable_update_test_asset("1.2.3", "amd64"),
        arch: "amd64".into(),
        variant: AppUpdateVariant::Desktop,
    };
    let staged = crate::app_update::stage_portable_update(
        &work, &valid_zip, &pending, executable.clone(), true,
    ).unwrap();
    staged.validate_cached(&executable).unwrap();
    assert_eq!(fs::read(staged.staged_exe).unwrap(), b"new executable");
    assert!(staged.preserve_core);

    let legacy_zip = root.join("legacy.zip");
    write_portable_update_zip(
        &legacy_zip,
        &[
            (PORTABLE_APP_BINARY, b"legacy executable", None),
            (PORTABLE_APP_MANIFEST_FILE, manifest, None),
        ],
    );
    let legacy = extract_portable_update_archive(&legacy_zip, &root.join("legacy")).unwrap();
    assert_eq!(legacy.manifest.version, "1.2.3");
    assert!(legacy.core_archive_name.is_none());

    let traversal_zip = root.join("traversal.zip");
    write_portable_update_zip(
        &traversal_zip,
        &[
            ("../EasyCLIProxyAPI.exe", b"malicious", None),
            (
                "EasyCLIProxyAPI-v1.2.3-Windows-amd64/portable-app.json",
                manifest,
                None,
            ),
        ],
    );
    assert!(extract_portable_update_archive(&traversal_zip, &root.join("traversal")).is_err());

    let symlink_zip = root.join("symlink.zip");
    {
        use zip::write::SimpleFileOptions;

        let file = File::create(&symlink_zip).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        archive
            .add_symlink(
                "EasyCLIProxyAPI-v1.2.3-Windows-amd64/EasyCLIProxyAPI.exe",
                "target.exe",
                SimpleFileOptions::default(),
            )
            .unwrap();
        archive
            .start_file(
                "EasyCLIProxyAPI-v1.2.3-Windows-amd64/portable-app.json",
                SimpleFileOptions::default(),
            )
            .unwrap();
        archive.write_all(manifest).unwrap();
        archive.finish().unwrap();
    }
    assert!(extract_portable_update_archive(&symlink_zip, &root.join("symlink")).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn portable_update_replacement_preserves_user_data_and_can_roll_back() {
    let root = agent_test_home("portable-replace");
    let platform = current_core_platform().unwrap();
    let old_archive = core_release_asset_name("v7.2.100", &platform);
    let new_archive = core_release_asset_name("v7.2.109", &platform);
    let app_dir = root.join("app");
    let work_dir = root.join("work");
    let staging = work_dir.join("staging");
    fs::create_dir_all(&app_dir).unwrap();
    fs::create_dir_all(&staging).unwrap();
    fs::create_dir_all(app_dir.join("cpa-core")).unwrap();
    fs::create_dir_all(staging.join("cpa-core")).unwrap();
    fs::write(app_dir.join(PORTABLE_APP_BINARY), b"old exe").unwrap();
    fs::write(app_dir.join(PORTABLE_APP_MANIFEST_FILE), b"old manifest").unwrap();
    fs::write(app_dir.join(CORE_VERSION_FILE), b"7.2.100").unwrap();
    fs::write(
        app_dir
            .join("cpa-core")
            .join(&old_archive),
        b"old core archive",
    )
    .unwrap();
    fs::write(app_dir.join(GUI_CONFIG_FILE), b"user config").unwrap();
    fs::create_dir_all(app_dir.join(OAUTH_DIR_NAME)).unwrap();
    fs::write(app_dir.join(OAUTH_DIR_NAME).join("account.json"), b"oauth").unwrap();
    let preserved_paths = [
        "usage-view-preferences.json",
        "cpa-core/config.yaml",
        "cpa-core/oauth/account.json",
        "cpa-core/custom-auth/account.json",
        "cpa-core/logs/main.log",
        "cpa-core/logs/archive/requests.log",
        "oauth/logs/oauth.log",
    ];
    for path in preserved_paths {
        let path = app_dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"existing user data").unwrap();
    }
    fs::write(staging.join(PORTABLE_APP_BINARY), b"new exe").unwrap();
    fs::write(staging.join(PORTABLE_APP_MANIFEST_FILE), b"new manifest").unwrap();
    fs::write(staging.join(CORE_VERSION_FILE), b"7.2.109").unwrap();
    fs::write(
        staging
            .join("cpa-core")
            .join(&new_archive),
        b"new core archive",
    )
    .unwrap();
    let descriptor = PortableUpdateDescriptor {
        parent_pid: 1,
        current_exe: app_dir.join(PORTABLE_APP_BINARY),
        staged_exe: staging.join(PORTABLE_APP_BINARY),
        current_manifest: app_dir.join(PORTABLE_APP_MANIFEST_FILE),
        staged_manifest: staging.join(PORTABLE_APP_MANIFEST_FILE),
        backup_exe: app_dir.join(format!(".{PORTABLE_APP_BINARY}.update-backup")),
        backup_manifest: app_dir.join(".portable-app.json.update-backup"),
        current_core_version: app_dir.join(CORE_VERSION_FILE),
        staged_core_version: staging.join(CORE_VERSION_FILE),
        backup_core_version: app_dir.join(".core-version.txt.update-backup"),
        staged_core_archive: staging
            .join("cpa-core")
            .join(&new_archive),
        target_core_archive: app_dir
            .join("cpa-core")
            .join(&new_archive),
        install_core_archive: true,
        ack_path: work_dir.join("update-started.ack"),
        work_dir,
        target_version: "1.2.3".to_string(),
        preserve_core: false,
        application: None,
        relaunch_args: Vec::new(),
    };

    replace_portable_update_files(&descriptor).unwrap();
    for path in preserved_paths {
        assert_eq!(fs::read(app_dir.join(path)).unwrap(), b"existing user data");
    }
    assert_eq!(fs::read(&descriptor.current_exe).unwrap(), b"new exe");
    assert_eq!(
        fs::read(&descriptor.current_manifest).unwrap(),
        b"new manifest"
    );
    assert_eq!(
        fs::read(&descriptor.current_core_version).unwrap(),
        b"7.2.109"
    );
    assert_eq!(
        fs::read(&descriptor.target_core_archive).unwrap(),
        b"new core archive"
    );
    assert_eq!(
        fs::read(app_dir.join(GUI_CONFIG_FILE)).unwrap(),
        b"user config"
    );
    assert_eq!(
        fs::read(app_dir.join(OAUTH_DIR_NAME).join("account.json")).unwrap(),
        b"oauth"
    );

    restore_portable_update_backup(&descriptor).unwrap();
    for path in preserved_paths {
        assert_eq!(fs::read(app_dir.join(path)).unwrap(), b"existing user data");
    }
    assert_eq!(fs::read(&descriptor.current_exe).unwrap(), b"old exe");
    assert_eq!(
        fs::read(&descriptor.current_manifest).unwrap(),
        b"old manifest"
    );
    assert_eq!(
        fs::read(&descriptor.current_core_version).unwrap(),
        b"7.2.100"
    );
    assert!(!descriptor.target_core_archive.exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn portable_update_tar_gz_accepts_the_complete_linux_release() {
    use flate2::{write::GzEncoder, Compression};
    use tar::{Builder, Header};

    let root = agent_test_home("portable-linux-tar");
    let archive_path = root.join("update.tar.gz");
    let file = File::create(&archive_path).unwrap();
    let encoder = GzEncoder::new(file, Compression::default());
    let mut archive = Builder::new(encoder);
    let package_root = "EasyCLIProxyAPI-v1.2.3-Linux-amd64";
    let manifest = br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI","version":"1.2.3","platform":"linux","arch":"amd64","autoUpdate":true}"#;
    for (path, contents, mode) in [
        (
            format!("{package_root}/EasyCLIProxyAPI"),
            b"binary".as_slice(),
            0o755,
        ),
        (
            format!("{package_root}/portable-app.json"),
            manifest.as_slice(),
            0o644,
        ),
        (
            format!("{package_root}/core-version.txt"),
            b"7.2.109\n".as_slice(),
            0o644,
        ),
        (
            format!("{package_root}/cpa-core/CLIProxyAPI_7.2.109_linux_amd64.tar.gz"),
            b"core archive".as_slice(),
            0o644,
        ),
    ] {
        let mut header = Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        archive.append_data(&mut header, path, contents).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap();

    let staging = root.join("staging");
    let package = extract_portable_update_tar_gz(&archive_path, &staging).unwrap();
    assert_eq!(package.manifest.platform, "linux");
    assert_eq!(package.manifest.arch, "amd64");
    assert_eq!(
        package.core_archive_name.as_deref(),
        Some("CLIProxyAPI_7.2.109_linux_amd64.tar.gz")
    );
    assert_eq!(
        fs::read(staging.join(PORTABLE_APP_BINARY)).unwrap(),
        b"binary"
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn macos_update_descriptor_is_confined_to_the_app_and_temp_directories() {
    let root = agent_test_home("portable-macos-descriptor");
    let work_dir = root.join("EasyCLIProxyAPI-update-1.2.3-1-1");
    let current_app = root.join("Applications").join("EasyCLIProxyAPI.app");
    let executable_relative_path = PathBuf::from("Contents/MacOS/cpa-gui");
    let current_exe = current_app.join(&executable_relative_path);
    let staged_app = work_dir.join("staging").join("EasyCLIProxyAPI.app");
    let staged_exe = staged_app.join(&executable_relative_path);
    fs::create_dir_all(current_exe.parent().unwrap()).unwrap();
    fs::create_dir_all(staged_exe.parent().unwrap()).unwrap();
    fs::write(&current_exe, b"old").unwrap();
    fs::write(&staged_exe, b"new").unwrap();
    let descriptor = MacosUpdateDescriptor {
        parent_pid: 1,
        current_app: current_app.clone(),
        staged_app,
        backup_app: current_app
            .parent()
            .unwrap()
            .join(".EasyCLIProxyAPI.app.update-backup"),
        executable_relative_path,
        ack_path: work_dir.join("update-started.ack"),
        work_dir: work_dir.clone(),
        target_version: "1.2.3".to_string(),
        preserve_core: false,
    };
    fs::create_dir_all(&work_dir).unwrap();
    let descriptor_path = work_dir.join("update-descriptor.json");
    fs::write(
        &descriptor_path,
        serde_json::to_vec_pretty(&descriptor).unwrap(),
    )
    .unwrap();
    assert!(validate_macos_update_descriptor(&descriptor_path, &descriptor).is_ok());
    assert_eq!(
        macos_application_bundle_from_executable(&current_exe).unwrap(),
        current_app
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn synthetic_release_uses_official_asset_names_and_urls() {
    let release = release_from_tag("7.2.80");
    let platform = CorePlatform {
        os: "linux".to_string(),
        arch: "x86_64".to_string(),
        asset_os: "linux".to_string(),
        asset_arch: "amd64".to_string(),
        archive_kind: "tar.gz".to_string(),
    };
    let asset = select_release_asset(&release, &platform).unwrap();

    assert_eq!(release.tag_name, "v7.2.80");
    assert_eq!(asset.name, "CLIProxyAPI_7.2.80_linux_amd64.tar.gz");
    assert_eq!(
            asset.browser_download_url,
            "https://github.com/router-for-me/CLIProxyAPI/releases/download/v7.2.80/CLIProxyAPI_7.2.80_linux_amd64.tar.gz"
        );
}

#[test]
fn synthetic_core_release_ignores_gitcode_when_github_is_selected() {
    let repository = "lzt404/CLIProxyAPI";
    let release = release_from_tag_for_repositories(
        "7.2.80",
        Some(repository),
        &VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
    );
    let platform = CorePlatform {
        os: "windows".to_string(),
        arch: "x86_64".to_string(),
        asset_os: "windows".to_string(),
        asset_arch: "amd64".to_string(),
        archive_kind: "zip".to_string(),
    };
    let asset = select_release_asset(&release, &platform).unwrap();

    assert_eq!(
            asset.browser_download_url,
            "https://github.com/router-for-me/CLIProxyAPI/releases/download/v7.2.80/CLIProxyAPI_7.2.80_windows_amd64.zip"
        );
}

#[test]
fn gitcode_discovered_core_release_downloads_only_from_gitcode() {
    let release = release_from_gitcode_tag("v7.2.80", "lzt404/CLIProxyAPI");
    let platform = CorePlatform {
        os: "linux".to_string(),
        arch: "aarch64".to_string(),
        asset_os: "linux".to_string(),
        asset_arch: "aarch64".to_string(),
        archive_kind: "tar.gz".to_string(),
    };
    let asset = select_release_asset(&release, &platform).unwrap();

    assert_eq!(
            asset.browser_download_url,
            "https://api.gitcode.com/api/v5/repos/lzt404/CLIProxyAPI/releases/v7.2.80/attach_files/CLIProxyAPI_7.2.80_linux_aarch64.tar.gz/download"
        );
}

#[test]
fn github_proxy_core_release_uses_only_the_selected_proxy() {
    let release = release_from_tag_for_repositories(
        "v7.2.80",
        Some("lzt404/CLIProxyAPI"),
        &VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast),
    );
    let platform = CorePlatform {
        os: "windows".to_string(),
        arch: "x86_64".to_string(),
        asset_os: "windows".to_string(),
        asset_arch: "amd64".to_string(),
        archive_kind: "zip".to_string(),
    };
    let asset = select_release_asset(&release, &platform).unwrap();

    assert_eq!(
        core_download_source_name(&asset.browser_download_url),
        "ghfast.top"
    );
}

#[test]
fn core_download_url_uses_only_the_selected_source() {
    let release = release_from_tag_for_repositories(
        "v7.2.80",
        Some("lzt404/CLIProxyAPI"),
        &VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
    );
    let platform = CorePlatform {
        os: "windows".to_string(),
        arch: "x86_64".to_string(),
        asset_os: "windows".to_string(),
        asset_arch: "amd64".to_string(),
        archive_kind: "zip".to_string(),
    };
    let asset = select_release_asset(&release, &platform).unwrap();
    for source in [
        VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
        VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhProxy),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast),
        VersionDownloadCandidate::custom("https://mirror.example.com/"),
    ] {
        let url = core_download_url(
            &release.tag_name,
            asset,
            &source,
            Some("lzt404/CLIProxyAPI"),
        )
        .unwrap();
        let expected = if source.source == VersionDownloadSource::Gitcode {
            gitcode_release_attachment_url("lzt404/CLIProxyAPI", &release.tag_name, &asset.name)
        } else {
            version_source_url(&source, &asset.browser_download_url)
        };
        assert_eq!(url, expected);
    }
    assert!(core_download_url(
        &release.tag_name,
        asset,
        &VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode),
        None,
    )
    .is_err());
}

#[test]
#[ignore = "manual URL resolution performance check"]
fn fixed_source_url_resolution_performance() {
    let asset = portable_update_test_asset("1.2.3", "amd64");
    let release = release_from_tag("7.2.80");
    let core_asset = &release.assets[0];
    for source in [
        VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhProxy),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast),
        VersionDownloadCandidate::custom("https://mirror.example.com/"),
    ] {
        let started = Instant::now();
        for _ in 0..25_000 {
            std::hint::black_box(portable_update_download_url(&asset, &source).unwrap());
            std::hint::black_box(
                core_download_url(&release.tag_name, core_asset, &source, None).unwrap(),
            );
        }
        println!(
            "{}: 50000 URL resolutions in {:?}",
            source.key(),
            started.elapsed(),
        );
    }
}

#[test]
fn release_asset_names_cover_the_six_supported_gui_targets() {
    let targets = [
        ("linux", "amd64", "tar.gz"),
        ("linux", "aarch64", "tar.gz"),
        ("darwin", "amd64", "tar.gz"),
        ("darwin", "aarch64", "tar.gz"),
        ("windows", "amd64", "zip"),
        ("windows", "aarch64", "zip"),
    ];
    for (os, arch, archive_kind) in targets {
        let platform = CorePlatform {
            os: os.to_string(),
            arch: arch.to_string(),
            asset_os: os.to_string(),
            asset_arch: arch.to_string(),
            archive_kind: archive_kind.to_string(),
        };
        assert_eq!(
            core_release_asset_name("v7.2.83", &platform),
            format!("CLIProxyAPI_7.2.83_{os}_{arch}.{archive_kind}")
        );
    }
}

#[cfg(unix)]
#[test]
fn update_runtime_ack_rejects_gui_only_ack_and_times_out_without_deleting_backups() {
    let root = agent_test_home("update-runtime-no-ack");
    let backup = root.join("old-app");
    fs::write(&backup, b"recoverable old app").unwrap();
    let ack = root.join("update-started.ack");
    // The old GUI setup acknowledgement is not runtime readiness.
    fs::write(&ack, crate::app_version()).unwrap();
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let result = wait_for_update_runtime_ack(
        &mut child,
        &ack,
        crate::app_version(),
        Duration::from_millis(75),
    );
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(result.unwrap_err().contains("Timed out"));
    assert_eq!(fs::read(&backup).unwrap(), b"recoverable old app");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn update_core_startup_failure_never_publishes_runtime_ack() {
    let root = agent_test_home("update-runtime-core-failure");
    let ack = root.join("update-started.ack");
    let result = acknowledge_update_runtime_with_probe(&ack, true, || {
        Err("forced core bind failure".to_string())
    });
    assert_eq!(result.unwrap_err(), "forced core bind failure");
    assert!(!ack.exists());
    assert!(!ack.with_extension("pending").exists());
    // A probe without a kernel process cannot release a backup either.
    assert!(acknowledge_update_runtime_with_probe(&ack, true, || Ok((0, 3))).is_err());
    assert!(!ack.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn update_runtime_ack_records_kernel_only_when_one_was_expected() {
    let root = agent_test_home("update-runtime-core-optional");
    let ack = root.join("update-started.ack");
    // A fresh setup without credentials serves an empty model list.
    acknowledge_update_runtime_with_probe(&ack, true, || Ok((42, 0))).unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&fs::read(&ack).unwrap()).unwrap();
    assert_eq!(receipt["core"], serde_json::json!({"pid": 42, "model_count": 0}));
    assert_eq!(receipt["gui_pid"], std::process::id());

    acknowledge_update_runtime_with_probe(&ack, false, || -> Result<(u32, usize), String> {
        panic!("the kernel must not be probed when it was not expected to start")
    })
    .unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&fs::read(&ack).unwrap()).unwrap();
    assert!(receipt["core"].is_null());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn update_runtime_ack_is_bound_to_live_gui_pid_and_target_version() {
    let root = agent_test_home("update-runtime-ack-binding");
    let ack_path = root.join("update-started.ack");
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    for (pid, version, core, accepted) in [
        (child.id() + 1, "1.2.3", serde_json::json!({"pid": 42, "model_count": 1}), false),
        (child.id(), "1.2.2", serde_json::json!({"pid": 42, "model_count": 1}), false),
        (child.id(), "1.2.3", serde_json::json!({"pid": 0, "model_count": 1}), false),
        (child.id(), "1.2.3", serde_json::json!({"pid": 42, "model_count": 0}), true),
        (child.id(), "1.2.3", serde_json::Value::Null, true),
    ] {
        fs::write(
            &ack_path,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1, "version": version, "gui_pid": pid, "core": core,
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            wait_for_update_runtime_ack(&mut child, &ack_path, "1.2.3", Duration::ZERO).is_ok(),
            accepted
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        wait_for_update_runtime_ack(&mut child, &ack_path, "1.2.3", Duration::ZERO)
            .unwrap_err()
            .contains("exited")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn timestamped_preview_versions_are_recognized() {
    use crate::app_version_series::preview_version_stamp;
    assert!(preview_version_stamp("v0.3.6-preview.20261106-1137").is_some());
    assert!(preview_version_stamp("0.3.6-preview.20261106-1137").is_some());
    for invalid in [
        "v0.3.6",
        "v0.3.6-preview-Linux-amd64",
        "v0.3.6-dev",
        "v0.3.6-preview.20261131-1137",
        "v0.3.6-preview.20261106-2400",
        "v0.3.6-preview.foo",
    ] {
        assert!(preview_version_stamp(invalid).is_none(), "{invalid}");
    }
}

#[test]
fn app_update_preservation_is_per_attempt_and_survives_download_refresh() {
    let state = AppUpdateState::default();
    state.start(CancellationToken::new()).unwrap();
    assert!(!state.snapshot().preserve_core);
    state.update_task(|task| task.preserve_core = true);
    let pending = PendingAppUpdate {
        version: "v1.2.3".to_string(),
        asset: PortableUpdateAsset {
            url: "https://example.test/app.zip".to_string(),
            fallback_urls: Vec::new(),
            sha256: "0".repeat(64),
            size_bytes: 100,
        },
        arch: "amd64".to_string(),
        variant: AppUpdateVariant::Desktop,
    };
    state.start_download(&pending).unwrap();
    assert!(state.snapshot().preserve_core);
    state.finish("cancelled", None);
    state.start(CancellationToken::new()).unwrap();
    assert!(!state.snapshot().preserve_core);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_update_helper_has_private_process_group() {
    use std::os::unix::fs::PermissionsExt;

    let root = agent_test_home("update-helper-process-group");
    let helper = root.join("helper");
    fs::write(&helper, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let descriptor = root.join("update-descriptor.json");
    let mut command = portable_update_helper_command(&helper, &descriptor);
    let mut child = command.spawn().unwrap();
    let pid = child.id() as libc::pid_t;
    let group = unsafe { libc::getpgid(pid) };
    let parent_group = unsafe { libc::getpgrp() };
    let running = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    child.wait().unwrap();
    fs::remove_dir_all(root).unwrap();

    assert!(running);
    assert_eq!(group, pid);
    assert_ne!(group, parent_group);
    assert_eq!(command.get_args().collect::<Vec<_>>(), vec![
        std::ffi::OsStr::new("--portable-update-helper"), descriptor.as_os_str(),
    ]);
}

#[test]
fn app_update_display_overrides_only_a_config_snapshot() {
    let mut saved = GuiConfigFile::default();
    saved.update_channel = "preview-20261109-1316".to_string();
    saved.auto_update.enabled = true;
    saved.auto_update.update_app = true;
    for series in ["stable", "preview", "stable"] {
        let view = app_display_config(saved.clone(), series).unwrap();
        assert_eq!(view.update_channel, series);
        assert_eq!(view.auto_update, saved.auto_update);
        assert_eq!(saved.update_channel, "preview-20261109-1316");
    }
    assert!(app_display_config(saved.clone(), "preview-20261109-1316").is_err());
    assert!(app_display_config(saved, "unknown").is_err());
}

#[test]
fn webui_portable_update_manifest_validates_web_assets() {
    let (platform, display_platform, _) = portable_update_asset_platform().unwrap();
    let web_suffix = if platform == "windows" { "zip" } else { "tar.gz" };
    let make_web_asset = |arch: &str| PortableUpdateAsset {
        url: format!(
            "https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v1.2.3/EasyCLIProxyAPI-web-v1.2.3-{display_platform}-{arch}.{web_suffix}"
        ),
        fallback_urls: vec![gitcode_release_attachment_url(
            "lzt404/EasyCLIProxyAPI",
            "v1.2.3",
            &format!("EasyCLIProxyAPI-web-v1.2.3-{display_platform}-{arch}.{web_suffix}"),
        )],
        sha256: "cd".repeat(32),
        size_bytes: 2048,
    };
    let mut manifest = portable_update_test_manifest("1.2.3");
    manifest.web_assets = Some(
        [
            (format!("{platform}-amd64"), make_web_asset("amd64")),
            (format!("{platform}-aarch64"), make_web_asset("aarch64")),
        ]
        .into_iter()
        .collect(),
    );
    validate_portable_update_manifest_for_repository(&manifest, Some("lzt404/EasyCLIProxyAPI"))
        .unwrap();

    // Desktop package URL inside web_assets must be rejected.
    manifest
        .web_assets
        .as_mut()
        .unwrap()
        .get_mut(&format!("{platform}-amd64"))
        .unwrap()
        .url = manifest.assets[&format!("{platform}-amd64")].url.clone();
    assert!(
        validate_portable_update_manifest_for_repository(&manifest, Some("lzt404/EasyCLIProxyAPI"))
            .is_err()
    );
}

#[test]
fn webui_relaunch_args_preserve_runtime_flags_and_strip_internal_update_flags() {
    let args = [
        "/opt/ecpa/EasyCLIProxyAPI-web",
        "--host",
        "192.168.100.184",
        "--port=9317",
        "--portable-update-ack",
        "/tmp/update-started.ack",
        "--preserve-core",
        "--data-dir",
        "/data",
        "--portable-update-ack=/tmp/other.ack",
        "--portable-update-helper",
        "/tmp/desc.json",
        "--trust-proxy",
    ];
    let preserved = collect_relaunch_args_from(args);
    assert_eq!(
        preserved,
        vec![
            "--host",
            "192.168.100.184",
            "--port=9317",
            "--data-dir",
            "/data",
            "--trust-proxy",
        ]
    );
}

#[cfg(target_os = "linux")]
#[test]
fn webui_portable_update_tar_gz_stages_replaces_and_rolls_back() {
    use flate2::{write::GzEncoder, Compression};
    use tar::{Builder, Header};

    let root = agent_test_home("portable-webui-linux-e2e");
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("cpa-core")).unwrap();
    let current_exe = app_dir.join(PORTABLE_WEB_BINARY);
    fs::write(&current_exe, b"old web binary").unwrap();
    fs::write(
        app_dir.join(PORTABLE_APP_MANIFEST_FILE),
        br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI-web","version":"1.2.2","platform":"linux","arch":"amd64","autoUpdate":true}"#,
    )
    .unwrap();
    fs::write(app_dir.join(CORE_VERSION_FILE), b"7.2.100\n").unwrap();
    fs::write(app_dir.join("config.toml"), b"[webui]\nhost = \"192.168.100.184\"\n").unwrap();

    let archive_path = root.join("update.tar.gz");
    let file = File::create(&archive_path).unwrap();
    let encoder = GzEncoder::new(file, Compression::default());
    let mut archive = Builder::new(encoder);
    let package_root = "EasyCLIProxyAPI-web-v1.2.3-Linux-amd64";
    let new_manifest = br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI-web","variant":"webui","version":"1.2.3","platform":"linux","arch":"amd64","autoUpdate":true}"#;
    for (path, contents, mode) in [
        (format!("{package_root}/EasyCLIProxyAPI-web"), b"new web binary".as_slice(), 0o755),
        (format!("{package_root}/portable-app.json"), new_manifest.as_slice(), 0o644),
        (format!("{package_root}/core-version.txt"), b"7.2.109\n".as_slice(), 0o644),
        (
            format!("{package_root}/cpa-core/CLIProxyAPI_7.2.109_linux_amd64.tar.gz"),
            b"new core archive".as_slice(),
            0o644,
        ),
    ] {
        let mut header = Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        archive.append_data(&mut header, path, contents).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap();

    let work_dir = env::temp_dir().join(format!(
        "EasyCLIProxyAPI-update-webui-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir).unwrap();
    let pending = PendingAppUpdate {
        version: "1.2.3".to_string(),
        asset: PortableUpdateAsset {
            url: "https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v1.2.3/EasyCLIProxyAPI-web-v1.2.3-Linux-amd64.tar.gz".to_string(),
            fallback_urls: Vec::new(),
            sha256: "ef".repeat(32),
            size_bytes: 1024,
        },
        arch: "amd64".to_string(),
        variant: AppUpdateVariant::WebUi,
    };
    let mut descriptor = crate::app_update::stage_portable_file_update(
        &work_dir,
        &archive_path,
        &pending,
        current_exe.clone(),
        false,
    )
    .unwrap();
    descriptor.relaunch_args = vec!["--host".into(), "192.168.100.184".into()];
    assert_eq!(descriptor.variant(), AppUpdateVariant::WebUi);
    let descriptor_path = work_dir.join("update-descriptor.json");
    fs::write(&descriptor_path, serde_json::to_vec(&descriptor).unwrap()).unwrap();
    validate_portable_update_descriptor(&descriptor_path, &descriptor).unwrap();
    descriptor.validate_cached(&current_exe).unwrap();

    // Unsafe relaunch args must be rejected by descriptor validation.
    let mut bad_descriptor = descriptor.clone();
    bad_descriptor.relaunch_args.push("--portable-update-ack=/tmp/evil".into());
    assert!(validate_portable_update_descriptor(&descriptor_path, &bad_descriptor).is_err());

    replace_portable_update_files(&descriptor).unwrap();
    assert_eq!(fs::read(&current_exe).unwrap(), b"new web binary");
    assert_eq!(
        fs::read(app_dir.join("config.toml")).unwrap(),
        b"[webui]\nhost = \"192.168.100.184\"\n"
    );

    restore_portable_update_backup(&descriptor).unwrap();
    assert_eq!(fs::read(&current_exe).unwrap(), b"old web binary");

    let _ = fs::remove_dir_all(&work_dir);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
struct TestReexecWebHost {
    capabilities: ecpa_core::RuntimeCapabilities,
    scheduled: Mutex<Vec<ecpa_core::ReexecRequest>>,
}

#[cfg(target_os = "linux")]
impl TestReexecWebHost {
    fn new(data_dir: &Path) -> Self {
        Self {
            capabilities: ecpa_core::RuntimeCapabilities::webui(path_to_string(data_dir)),
            scheduled: Mutex::new(Vec::new()),
        }
    }

    fn take_scheduled(&self) -> Vec<ecpa_core::ReexecRequest> {
        std::mem::take(&mut *self.scheduled.lock().unwrap())
    }
}

#[cfg(target_os = "linux")]
impl ecpa_core::HostPlatform for TestReexecWebHost {
    fn capabilities(&self) -> ecpa_core::RuntimeCapabilities {
        self.capabilities.clone()
    }

    fn supports_reexec(&self) -> bool {
        true
    }

    fn schedule_reexec(&self, request: ecpa_core::ReexecRequest) -> bool {
        self.scheduled.lock().unwrap().push(request);
        true
    }
}

#[cfg(target_os = "linux")]
fn build_linux_webui_update_fixture(
    name: &str,
    new_binary_contents: &[u8],
) -> (PathBuf, PathBuf, PathBuf, PortableUpdateDescriptor) {
    use flate2::{write::GzEncoder, Compression};
    use std::os::unix::fs::PermissionsExt;
    use tar::{Builder, Header};

    let root = agent_test_home(name);
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("cpa-core")).unwrap();
    let current_exe = app_dir.join(PORTABLE_WEB_BINARY);
    fs::write(&current_exe, b"#!/bin/sh\necho 'ecpa-web 1.2.2'\n").unwrap();
    fs::set_permissions(&current_exe, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        app_dir.join(PORTABLE_APP_MANIFEST_FILE),
        br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI-web","version":"1.2.2","platform":"linux","arch":"amd64","autoUpdate":true}"#,
    )
    .unwrap();
    fs::write(app_dir.join(CORE_VERSION_FILE), b"7.2.100\n").unwrap();
    fs::write(
        app_dir.join("cpa-core/CLIProxyAPI_7.2.100_linux_amd64.tar.gz"),
        b"old core archive",
    )
    .unwrap();

    let archive_path = root.join("update.tar.gz");
    let file = File::create(&archive_path).unwrap();
    let encoder = GzEncoder::new(file, Compression::default());
    let mut archive = Builder::new(encoder);
    let package_root = "EasyCLIProxyAPI-web-v1.2.3-Linux-amd64";
    let new_manifest = br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI-web","variant":"webui","version":"1.2.3","platform":"linux","arch":"amd64","autoUpdate":true}"#;
    for (path, contents, mode) in [
        (format!("{package_root}/EasyCLIProxyAPI-web"), new_binary_contents, 0o755),
        (format!("{package_root}/portable-app.json"), new_manifest.as_slice(), 0o644),
        (format!("{package_root}/core-version.txt"), b"7.2.109\n".as_slice(), 0o644),
        (
            format!("{package_root}/cpa-core/CLIProxyAPI_7.2.109_linux_amd64.tar.gz"),
            b"new core archive".as_slice(),
            0o644,
        ),
    ] {
        let mut header = Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        archive.append_data(&mut header, path, contents).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap();

    let work_dir = env::temp_dir().join(format!(
        "EasyCLIProxyAPI-update-{}-{}-{}",
        name,
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir).unwrap();
    let pending = PendingAppUpdate {
        version: "1.2.3".to_string(),
        asset: PortableUpdateAsset {
            url: "https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v1.2.3/EasyCLIProxyAPI-web-v1.2.3-Linux-amd64.tar.gz".to_string(),
            fallback_urls: Vec::new(),
            sha256: "ef".repeat(32),
            size_bytes: 1024,
        },
        arch: "amd64".to_string(),
        variant: AppUpdateVariant::WebUi,
    };
    let mut descriptor = crate::app_update::stage_portable_file_update(
        &work_dir,
        &archive_path,
        &pending,
        current_exe,
        false,
    )
    .unwrap();
    descriptor.relaunch_args = vec![
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        "9317".into(),
    ];
    (root, app_dir, work_dir, descriptor)
}

#[cfg(unix)]
#[test]
fn webui_replacement_binary_probe_verifies_version_and_rejects_bad_binaries() {
    use std::os::unix::fs::PermissionsExt;

    let root = agent_test_home("webui-replacement-probe");
    let make_script = |name: &str, body: &str| {
        let path = root.join(name);
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };

    let good = make_script("good", "#!/bin/sh\necho 'ecpa-web 1.2.3'\n");
    crate::app_update::probe_webui_replacement_binary(&good, "v1.2.3").unwrap();

    let wrong_version = make_script("wrong-ver", "#!/bin/sh\necho 'ecpa-web 1.2.2'\n");
    let err = crate::app_update::probe_webui_replacement_binary(&wrong_version, "1.2.3").unwrap_err();
    assert!(err.contains("version mismatch"), "{err}");

    let failing = make_script("failing", "#!/bin/sh\necho 'missing libc' >&2\nexit 127\n");
    let err = crate::app_update::probe_webui_replacement_binary(&failing, "1.2.3").unwrap_err();
    assert!(err.contains("failed verification"), "{err}");
    assert!(err.contains("missing libc"), "{err}");

    let hanging = make_script("hanging", "#!/bin/sh\nexec /bin/sleep 30\n");
    let err = crate::app_update::probe_webui_replacement_binary_with_timeout(
        &hanging,
        "1.2.3",
        Duration::from_millis(200),
    )
    .unwrap_err();
    assert!(err.contains("timed out"), "{err}");

    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn webui_in_place_update_schedules_reexec_and_finalizes_cleanly() {
    let new_bin = b"#!/bin/sh\necho 'ecpa-web 1.2.3'\n";
    let (root, app_dir, work_dir, descriptor) =
        build_linux_webui_update_fixture("webui-inplace-finalize", new_bin);
    let host = Arc::new(TestReexecWebHost::new(&app_dir));
    let app = AppHandle::new(host.clone());
    app.manage(AppUpdateState::default());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(crate::app_update::launch_prepared_portable_update(
        &app,
        &descriptor,
    ))
    .unwrap();

    // Live files are swapped atomically and backups are retained pending acceptance.
    assert_eq!(fs::read(&descriptor.current_exe).unwrap(), new_bin);
    assert!(descriptor.backup_exe.is_file());
    assert!(descriptor.backup_manifest.is_file());
    assert!(descriptor.backup_core_version.is_file());
    assert!(descriptor.target_core_archive.is_file());

    let scheduled = host.take_scheduled();
    assert_eq!(scheduled.len(), 1);
    let request = &scheduled[0];
    assert_eq!(request.executable, descriptor.current_exe);
    assert_eq!(request.args, descriptor.relaunch_args);
    let descriptor_path = work_dir.join("update-descriptor.json");
    assert_eq!(
        request.env_set,
        vec![(
            ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string(),
            path_to_string(&descriptor_path),
        )]
    );
    assert_eq!(request.rollback_descriptor, Some(descriptor_path.clone()));

    // Unmatched PID must be ignored without deleting backups or failing.
    crate::app_update::finalize_in_place_update_for_process_with_probe(
        &descriptor_path,
        std::process::id().wrapping_add(999),
        &descriptor.current_exe,
        "1.2.3",
        true,
        || Err("probe must not run for wrong PID".into()),
    )
    .unwrap();
    assert!(descriptor_path.is_file());
    assert!(descriptor.backup_exe.is_file());

    // Failed readiness probe returns Err and keeps backups intact for rollback.
    let probe_err = crate::app_update::finalize_in_place_update_for_process_with_probe(
        &descriptor_path,
        std::process::id(),
        &descriptor.current_exe,
        "1.2.3",
        true,
        || Err("core not ready".into()),
    )
    .unwrap_err();
    assert!(probe_err.contains("core not ready"), "{probe_err}");
    assert!(descriptor_path.is_file());
    assert!(descriptor.backup_exe.is_file());

    // Successful acceptance cleans backups, old bundled core archive, and work_dir.
    crate::app_update::finalize_in_place_update_for_process_with_probe(
        &descriptor_path,
        std::process::id(),
        &descriptor.current_exe,
        "1.2.3",
        true,
        || Ok((4242, 3)),
    )
    .unwrap();
    assert!(!descriptor.backup_exe.exists());
    assert!(!descriptor.backup_manifest.exists());
    assert!(!descriptor.backup_core_version.exists());
    assert!(!app_dir.join("cpa-core/CLIProxyAPI_7.2.100_linux_amd64.tar.gz").exists());
    assert!(descriptor.target_core_archive.is_file());
    assert!(!work_dir.exists());

    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn webui_in_place_update_rolls_back_from_new_and_pre_exec_states() {
    let new_bin = b"#!/bin/sh\necho 'ecpa-web 1.2.3'\n";
    let old_bin = b"#!/bin/sh\necho 'ecpa-web 1.2.2'\n";

    // Case 1: Rollback inside the newly exec'd process (startup/probe failed).
    let (root1, app_dir1, work_dir1, descriptor1) =
        build_linux_webui_update_fixture("webui-inplace-rollback-new", new_bin);
    let host1 = Arc::new(TestReexecWebHost::new(&app_dir1));
    let app1 = AppHandle::new(host1.clone());
    app1.manage(AppUpdateState::default());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(crate::app_update::launch_prepared_portable_update(
        &app1,
        &descriptor1,
    ))
    .unwrap();
    let descriptor_path1 = work_dir1.join("update-descriptor.json");

    let rollback = crate::app_update::rollback_in_place_update_for_process(
        &descriptor_path1,
        std::process::id(),
        &descriptor1.current_exe,
        "1.2.3",
        "startup failed",
    )
    .expect("rollback request expected");
    assert_eq!(rollback.executable, descriptor1.current_exe);
    assert_eq!(rollback.args, descriptor1.relaunch_args);
    assert!(rollback.env_set.is_empty());
    assert_eq!(
        rollback.env_remove,
        vec![ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string()]
    );
    assert!(rollback.rollback_descriptor.is_none());
    assert_eq!(fs::read(&descriptor1.current_exe).unwrap(), old_bin);
    assert!(!descriptor1.target_core_archive.exists());
    assert!(!work_dir1.exists());

    // Second rollback call is idempotent.
    assert!(crate::app_update::rollback_in_place_update_for_process(
        &descriptor_path1,
        std::process::id(),
        &descriptor1.current_exe,
        "1.2.3",
        "duplicate rollback",
    )
    .is_none());
    let _ = fs::remove_dir_all(&root1);

    // Case 2: Rollback inside the old process when execve itself failed
    // (/proc/self/exe resolves to backup_exe and app_version is still old).
    let (root2, app_dir2, work_dir2, descriptor2) =
        build_linux_webui_update_fixture("webui-inplace-rollback-preexec", new_bin);
    let host2 = Arc::new(TestReexecWebHost::new(&app_dir2));
    let app2 = AppHandle::new(host2.clone());
    app2.manage(AppUpdateState::default());
    rt.block_on(crate::app_update::launch_prepared_portable_update(
        &app2,
        &descriptor2,
    ))
    .unwrap();
    let descriptor_path2 = work_dir2.join("update-descriptor.json");

    let rollback2 = crate::app_update::rollback_in_place_update_for_process(
        &descriptor_path2,
        std::process::id(),
        &descriptor2.backup_exe,
        "1.2.2",
        "execve failed",
    )
    .expect("pre-exec rollback request expected");
    assert_eq!(rollback2.executable, descriptor2.current_exe);
    assert_eq!(fs::read(&descriptor2.current_exe).unwrap(), old_bin);
    assert!(!work_dir2.exists());
    let _ = fs::remove_dir_all(&root2);
}

#[cfg(target_os = "linux")]
#[test]
fn webui_in_place_update_probe_failure_leaves_live_files_untouched() {
    let broken_bin = b"#!/bin/sh\necho 'ecpa-web 9.9.9'\n";
    let old_bin = b"#!/bin/sh\necho 'ecpa-web 1.2.2'\n";
    let (root, app_dir, work_dir, descriptor) =
        build_linux_webui_update_fixture("webui-inplace-probe-fail", broken_bin);
    let host = Arc::new(TestReexecWebHost::new(&app_dir));
    let app = AppHandle::new(host.clone());
    app.manage(AppUpdateState::default());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let err = rt
        .block_on(crate::app_update::launch_prepared_portable_update(
            &app,
            &descriptor,
        ))
        .unwrap_err();
    assert!(err.contains("version mismatch"), "{err}");
    assert_eq!(fs::read(&descriptor.current_exe).unwrap(), old_bin);
    assert!(!descriptor.backup_exe.exists());
    assert!(host.take_scheduled().is_empty());

    let _ = fs::remove_dir_all(&work_dir);
    let _ = fs::remove_dir_all(&root);
}
