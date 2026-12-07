use super::*;
use ecpa_core::plugins::plugin_github_token;

fn agent_test_home(name: &str) -> PathBuf {
    let path = ecpa_core::unique_test_temp_path(&format!("cpa-gui-agent-{name}"));
    fs::create_dir_all(&path).unwrap();
    path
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
        version: version.into(),
        published_at: "2026-07-24T00:00:00.000Z".into(),
        release_notes: HashMap::new(),
        release_notes_history: serde_json::Value::Null,
        release_url: format!("https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/v{version}"),
        assets: [
            (format!("{platform}-amd64"), portable_update_test_asset(version, "amd64")),
            (format!("{platform}-aarch64"), portable_update_test_asset(version, "aarch64")),
        ].into_iter().collect(),
        full_assets: None,
        web_assets: None,
    }
}

fn manifest_to_json(manifest: &PortableUpdateManifest) -> serde_json::Value {
    let assets: serde_json::Map<String, serde_json::Value> = manifest.assets.iter().map(|(k, a)| {
        (k.clone(), serde_json::json!({ "url": a.url, "sha256": a.sha256, "sizeBytes": a.size_bytes }))
    }).collect();
    serde_json::json!({
        "schemaVersion": manifest.schema_version, "version": manifest.version,
        "publishedAt": manifest.published_at, "releaseUrl": manifest.release_url, "assets": assets,
    })
}

fn core_platform(os: &str, arch: &str, asset_arch: &str, archive_kind: &str) -> CorePlatform {
    CorePlatform {
        os: os.into(), arch: arch.into(), asset_os: os.into(),
        asset_arch: asset_arch.into(), archive_kind: archive_kind.into(),
    }
}

fn all_test_sources() -> [VersionDownloadCandidate; 5] {
    [
        VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
        VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhProxy),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast),
        VersionDownloadCandidate::custom("https://mirror.example.com/"),
    ]
}

#[cfg(target_os = "linux")]
fn write_test_tar_gz(path: &Path, entries: &[(&str, &[u8], u32)]) {
    use flate2::{write::GzEncoder, Compression};
    use tar::{Builder, Header};
    let mut archive = Builder::new(GzEncoder::new(File::create(path).unwrap(), Compression::default()));
    for (entry_path, contents, mode) in entries {
        let mut header = Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(*mode);
        header.set_cksum();
        archive.append_data(&mut header, entry_path, *contents).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap();
}

#[test]
fn release_atom_parser_reads_first_release_tag() {
    let xml = r#"<feed><entry><link href="https://github.com/router-for-me/CLIProxyAPI/releases/tag/v7.2.80"/><title>v7.2.80</title></entry><entry><title>v7.2.79</title></entry></feed>"#;
    assert_eq!(release_tag_from_atom(xml).as_deref(), Some("v7.2.80"));
}

#[test]
fn app_update_modes_compare_independent_coordinates_but_only_update_the_installed_family() {
    use crate::app_version_series::AppVersionBaselines;
    let (preview, stable) = ("8.1.0-preview.20261103-1929", "1.2.10");
    for (family, package) in [("stable", stable), ("preview", preview)] {
        let baselines = AppVersionBaselines::from_local(Some(family), Some(stable), Some("20261103-1929"), package, None);
        assert_eq!(baselines.stable.as_deref(), Some("v1.2.10"));
        assert_eq!(baselines.preview.as_deref(), Some("20261103-1929"));
        for (channel, candidate, newer) in [
            ("stable", "1.2.11", true), ("preview", "0.3.6-preview.20261104-1120", true),
            ("stable", "1.2.9", false), ("preview", "9.9.9-preview.20261102-1830", false),
            ("stable", "1.2.10+repacked", false), ("preview", "9.9.9-preview.20261103-1929", false),
            ("stable", "1.2.11", true),
        ] {
            let r = app_update_availability(channel, &baselines, package, candidate);
            assert_eq!(r.comparison_newer, newer, "{family}/{channel}/{candidate}");
            assert_eq!(r.update_available, newer && family == channel);
            assert_eq!(r.install_available, newer || family != channel);
        }
        assert_eq!(app_update_availability("stable", &baselines, package, preview), AppUpdateAvailability::default());
        assert_eq!(app_update_availability("preview", &baselines, package, stable), AppUpdateAvailability::default());
    }
}

#[test]
fn app_update_legacy_unknown_coordinates_and_pinned_installs_remain_manual() {
    use crate::app_version_series::{AppVersionBaselines, AppVersionSeries};
    let (preview, stable) = ("8.1.0-preview.20261103-1929", "1.2.10");
    let legacy_preview = AppVersionBaselines::from_local(None, None, None, preview, Some(preview));
    assert_eq!(legacy_preview.preview.as_deref(), Some("20261103-1929"));
    assert_eq!(legacy_preview.installed_series, Some(AppVersionSeries::Preview));
    assert!(legacy_preview.stable.is_none());
    for (channel, candidate, comparison_newer, install_available) in [
        ("stable", stable, false, true),
        ("preview-20261102-1830", "2.0.0-preview.20261102-1830", false, true),
        ("preview-20261104-1830", "2.0.0-preview.20261104-1830", true, true),
        ("preview-20261103-1929", preview, false, false),
        ("preview-fix-login", "2.0.0-preview.dev", false, true),
        ("preview", "2.0.0-preview.dev", false, false),
    ] {
        assert_eq!(
            app_update_availability(channel, &legacy_preview, preview, candidate),
            AppUpdateAvailability { comparison_newer, update_available: false, install_available }
        );
    }
    let legacy_stable = AppVersionBaselines::from_local(None, None, None, stable, Some(stable));
    assert_eq!(legacy_stable.stable.as_deref(), Some("v1.2.10"));
    assert_eq!(legacy_stable.installed_series, Some(AppVersionSeries::Stable));
    assert!(legacy_stable.preview.is_none());
    assert!(app_update_availability("preview", &legacy_stable, stable, preview).install_available);
    for (family, reference, package, marker) in [
        (None, None, stable, None), (None, None, stable, Some("1.2.11")),
        (None, None, "1.2.10-pr.4", Some(stable)), (Some("unknown"), None, stable, Some(stable)),
        (Some("stable"), Some("1.2.9"), stable, Some(stable)),
    ] {
        let b = AppVersionBaselines::from_local(family, reference, None, package, marker);
        assert!(b.installed_series.is_none());
        let r = app_update_availability("stable", &b, package, "1.2.11");
        assert!(!r.update_available && !r.install_available);
    }
}

#[test]
fn app_update_validates_release_series_and_exact_preview_pin() {
    use crate::app_version_series::AppVersionSeries::{Preview, Stable};
    let preview = "8.1.0-preview.20261103-1929";
    for (series, req, latest, tag, ok) in [
        (Preview, Some("preview-20261103-1929"), preview, "preview-20261103-1929", true),
        (Preview, Some("preview-fix-login"), preview, "preview-fix-login", true),
        (Preview, Some("preview-fix-login"), "8.1.0-preview.dev", "preview-fix-login", true),
        (Preview, Some("preview-20261103-1929"), "8.1.0-preview.dev", "preview-20261103-1929", false),
        (Preview, Some("preview-20261103-1930"), preview, "preview-20261103-1930", false),
        (Preview, Some("preview-fix-login"), preview, "preview-20261103-1929", false),
        (Stable, None, preview, "v8.1.0-preview.20261103-1929", false),
        (Stable, None, "8.1.0", "v8.1.0", true),
        (Stable, None, "8.1.0", "v8.2.0", false),
        (Preview, Some("preview-fix-login"), "8.1.0", "preview-fix-login", false),
    ] {
        assert_eq!(validate_app_release_series(series, req, latest, tag).is_ok(), ok);
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn portable_update_helper_writes_a_distinct_startup_ack() {
    let work_dir = agent_test_home("portable-update-helper-ack");
    acknowledge_portable_update_helper_start(&work_dir).unwrap();
    let ack_path = portable_update_helper_ack_path(&work_dir);
    assert_eq!(ack_path.file_name().and_then(|v| v.to_str()), Some(PORTABLE_UPDATE_HELPER_ACK_FILE));
    assert_eq!(fs::read_to_string(&ack_path).unwrap(), std::process::id().to_string());
    assert_ne!(ack_path.file_name().unwrap(), "update-started.ack");
    fs::remove_dir_all(work_dir).unwrap();
}

#[test]
fn macos_update_helper_stays_inside_the_signed_app_bundle() {
    let exe = PathBuf::from("/Applications/EasyCLIProxyAPI.app/Contents/MacOS/EasyCLIProxyAPI");
    assert_eq!(macos_update_helper_path(&exe), exe);
}

#[test]
fn macos_dmg_eject_retries_busy_mounts_and_stops_after_success() {
    let mount = Path::new("/private/tmp/update with spaces/mount");
    for busy in 0..3 {
        let (mut attempts, mut waits) = (0, Vec::new());
        eject_macos_update_dmg_with_commands(
            mount,
            |cmd, _| {
                assert_eq!(cmd.get_program(), "diskutil");
                assert_eq!(cmd.get_args().collect::<Vec<_>>(), [std::ffi::OsStr::new("eject"), mount.as_os_str()]);
                attempts += 1;
                if attempts <= busy { Err("Resource busy".into()) } else { Ok(()) }
            },
            |d| waits.push(d),
        ).unwrap();
        assert_eq!(attempts, busy + 1);
        assert_eq!(waits, vec![Duration::from_millis(500); busy]);
    }
}

#[test]
fn macos_dmg_eject_falls_back_only_for_the_update_mount() {
    let mount = Path::new("/private/tmp/update with spaces/mount");
    for force_ok in [true, false] {
        let (mut eject_n, mut force_n) = (0, 0);
        let res = eject_macos_update_dmg_with_commands(
            mount,
            |cmd, _| {
                if cmd.get_program() == "diskutil" { eject_n += 1; return Err("diskutil: Resource busy".into()); }
                assert_eq!(cmd.get_program(), "hdiutil");
                assert_eq!(cmd.get_args().collect::<Vec<_>>(), [std::ffi::OsStr::new("detach"), std::ffi::OsStr::new("-force"), mount.as_os_str()]);
                force_n += 1;
                if force_ok { Ok(()) } else { Err("hdiutil: Resource busy".into()) }
            },
            |_| {},
        );
        assert_eq!((eject_n, force_n), (3, 1));
        if force_ok { res.unwrap(); } else {
            let err = res.unwrap_err();
            assert!(err.contains("diskutil: Resource busy") && err.contains("hdiutil: Resource busy"));
        }
    }
}

#[test]
fn macos_dmg_staging_survives_cleanup_failure_without_bypassing_verification() {
    for failure in [None, Some("ditto"), Some("codesign"), Some("spctl")] {
        let root = agent_test_home("macos-dmg-stage-busy");
        let (source_app, staged_app) = (root.join("mount/EasyCLIProxyAPI.app"), root.join("staging/EasyCLIProxyAPI.app"));
        fs::create_dir_all(&source_app).unwrap();
        fs::write(source_app.join("payload"), b"application").unwrap();
        let (mut prep, mut cleanups) = (Vec::new(), 0);
        let res = stage_macos_application_from_dmg_with_commands(
            &root.join("update.dmg"), &root, &staged_app,
            |cmd, _| {
                let prog = cmd.get_program().to_str().unwrap();
                let args: Vec<_> = cmd.get_args().collect();
                if prog == "diskutil" || args.first().is_some_and(|a| *a == "detach") { cleanups += 1; return Err("Resource busy".into()); }
                prep.push(prog.to_string());
                if failure == Some(prog) { return Err(format!("{prog} failed")); }
                if prog == "ditto" {
                    assert_eq!(args, [source_app.as_os_str(), staged_app.as_os_str()]);
                    fs::create_dir_all(&staged_app).unwrap();
                    fs::copy(source_app.join("payload"), staged_app.join("payload")).unwrap();
                } else if matches!(prog, "codesign" | "spctl") {
                    assert_eq!(args.last().copied(), Some(staged_app.as_os_str()));
                }
                Ok(())
            },
            |_| {},
        );
        assert_eq!(cleanups, 4);
        if let Some(f) = failure {
            assert_eq!(res.unwrap_err(), format!("{f} failed"));
            assert_eq!(prep.last().map(String::as_str), Some(f));
        } else {
            res.unwrap();
            assert_eq!(prep, ["hdiutil", "ditto", "codesign", "spctl"]);
            assert_eq!(fs::read(staged_app.join("payload")).unwrap(), b"application");
        }
        assert!(source_app.join("payload").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn macos_dmg_missing_app_is_rejected_and_still_ejected() {
    let root = agent_test_home("macos-dmg-missing-app");
    let mut cmds = Vec::new();
    let err = stage_macos_application_from_dmg_with_commands(
        &root.join("update.dmg"), &root, &root.join("staging/EasyCLIProxyAPI.app"),
        |cmd, _| { cmds.push(cmd.get_program().to_string_lossy().into_owned()); Ok(()) },
        |_| panic!("Successful ejection should not wait"),
    ).unwrap_err();
    assert!(err.contains("missing EasyCLIProxyAPI.app"));
    assert_eq!(cmds, ["hdiutil", "diskutil"]);
    assert!(!root.join("mount").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn macos_dmg_cleanup_preserves_busy_images_and_retries_later() {
    let root = agent_test_home("macos-dmg-cleanup");
    let (mount, archive) = (root.join("mount"), root.join("update.dmg"));
    let mounted = mount.join("mounted-file");
    fs::create_dir_all(&mount).unwrap();
    fs::write(&archive, b"disk image").unwrap();
    fs::write(&mounted, b"mounted contents").unwrap();

    cleanup_macos_update_dmg_with_commands(&root, |_, _| Err("Resource busy".into()), |_| {});
    assert_eq!(fs::read(&archive).unwrap(), b"disk image");
    assert_eq!(fs::read(&mounted).unwrap(), b"mounted contents");

    cleanup_macos_update_dmg_with_commands(
        &root,
        |cmd, _| { assert_eq!(cmd.get_program(), "diskutil"); fs::remove_file(&mounted).unwrap(); Ok(()) },
        |_| panic!("Successful ejection should not wait"),
    );
    assert!(!archive.exists() && !mount.exists());
    cleanup_macos_update_dmg_with_commands(
        &root,
        |_, _| panic!("An already cleaned image should not be ejected again"),
        |_| panic!("An already cleaned image should not wait"),
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn macos_dmg_eject_skips_remaining_diskutil_retries_on_timeout() {
    let mount = Path::new("/private/tmp/update with spaces/mount");
    let (mut eject_n, mut force_n, mut waits) = (0, 0, Vec::new());
    eject_macos_update_dmg_with_commands(
        mount,
        |cmd, _| {
            if cmd.get_program() == "diskutil" {
                eject_n += 1;
                return Err("Failed to Eject application update DMG: timed out after 10s".into());
            }
            assert_eq!(cmd.get_program(), "hdiutil");
            force_n += 1;
            Ok(())
        },
        |d| waits.push(d),
    ).unwrap();
    assert_eq!((eject_n, force_n), (1, 1));
    assert!(waits.is_empty());
}

#[test]
fn macos_dmg_cleanup_removes_archive_when_mount_dir_was_already_unmounted() {
    let root = agent_test_home("macos-dmg-cleanup-already-unmounted");
    let (mount, archive) = (root.join("mount"), root.join("update.dmg"));
    fs::create_dir_all(&mount).unwrap();
    fs::write(&archive, b"disk image").unwrap();
    cleanup_macos_update_dmg_with_commands(
        &root, |_, _| Err("Unable to find disk for mount".into()),
        |_| panic!("Already unmounted directory should not wait between diskutil retries"),
    );
    assert!(!mount.exists() && !archive.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn eject_macos_update_dmg_does_not_retry_when_volume_already_unmounted() {
    let mount = Path::new("/private/tmp/update with spaces/mount");
    for msg in ["Unable to find disk", "Failed to find disk"] {
        let (mut eject_n, mut force_n, mut waits) = (0, 0, Vec::new());
        eject_macos_update_dmg_with_commands(
            mount,
            |cmd, _| {
                if cmd.get_program() == "diskutil" {
                    eject_n += 1;
                    return Err(format!("Failed to Eject application update DMG: {msg} for {}", mount.display()));
                }
                force_n += 1;
                panic!("hdiutil detach -force must not be called when volume is already unmounted");
            },
            |d| waits.push(d),
        ).unwrap();
        assert_eq!((eject_n, force_n), (1, 0));
        assert!(waits.is_empty());
    }
}

#[cfg(unix)]
#[test]
fn macos_update_command_runner_terminates_hung_processes_on_timeout() {
    let started = Instant::now();
    let err = run_macos_update_command_with_timeout(
        Command::new("sh").args(["-c", "sleep 30; true"]), "Eject application update DMG", Duration::from_millis(100),
    ).unwrap_err();
    assert!(err.contains("timed out") && started.elapsed() < Duration::from_secs(5));
}

#[test]
fn macos_update_command_deadlines_distinguish_detach_from_other_commands() {
    assert_eq!(macos_update_command_timeout(&Command::new("diskutil")), Duration::from_secs(10));
    assert_eq!(macos_update_command_timeout(Command::new("hdiutil").args(["detach", "-force", "/tmp/mount"])), Duration::from_secs(15));
    assert_eq!(macos_update_command_timeout(Command::new("hdiutil").arg("attach")), Duration::from_secs(120));
    for prog in ["ditto", "codesign", "spctl"] {
        assert_eq!(macos_update_command_timeout(&Command::new(prog)), Duration::from_secs(120));
    }
}

#[test]
fn macos_update_output_drain_bounds_memory_and_work_per_poll() {
    let mut pipe = io::Cursor::new(vec![b'x'; 256 * 1024]);
    let mut out = Vec::new();
    assert!(!drain_macos_update_output(&mut pipe, &mut out).unwrap());
    assert_eq!((pipe.position(), out.len()), (64 * 1024, 64 * 1024));
    for _ in 0..3 {
        assert!(!drain_macos_update_output(&mut pipe, &mut out).unwrap());
        assert_eq!(out.len(), 64 * 1024);
    }
    assert!(drain_macos_update_output(&mut pipe, &mut out).unwrap());
}

#[cfg(unix)]
#[test]
fn macos_update_command_timeout_also_covers_inherited_pipes_after_parent_exit() {
    let started = Instant::now();
    let err = run_macos_update_command_with_timeout(
        Command::new("sh").args(["-c", "sleep 30 & exit 0"]), "inherited pipe test", Duration::from_millis(200),
    ).unwrap_err();
    assert!(err.contains("timed out") && started.elapsed() < Duration::from_secs(5), "{err}");
}

#[cfg(unix)]
#[test]
fn macos_update_command_captures_failure_details_from_both_pipes() {
    let err = run_macos_update_command_with_timeout(
        Command::new("sh").args(["-c", "printf stdout-detail; printf stderr-detail >&2; exit 7"]),
        "diagnostic test", Duration::from_secs(5),
    ).unwrap_err();
    assert!(err.contains("stdout-detail") && err.contains("stderr-detail") && err.contains('7') && !err.contains("timed out"), "{err}");
}

#[cfg(unix)]
#[test]
fn macos_update_command_drains_large_output_without_deadlocking() {
    run_macos_update_command_with_timeout(
        Command::new("sh").args(["-c", "dd if=/dev/zero bs=4096 count=64 2>/dev/null; (dd if=/dev/zero bs=4096 count=64 2>/dev/null) >&2"]),
        "large output test", Duration::from_secs(5),
    ).unwrap();
}

#[test]
fn skipped_release_notes_exclude_endpoints_and_sort_stable_versions() {
    let history = serde_json::json!({
        "1.1.0": { "en": "Already installed" }, "1.2.0": { "en": "Earlier release" },
        "1.2.1-preview.1": { "en": "Preview" }, "1.2.9": { "en": "Before 1.2.10" },
        "1.2.10": { "ja": "更新内容", "en": " " }, "1.2.11": "Unlocalized",
        "1.3.0": { "en": "Target" }, "1.4.0": { "en": "Later release" }, "invalid": { "en": "Invalid version" },
    });
    let manifest: PortableUpdateManifest = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "version": "1.3.0", "publishedAt": "2026-07-24T00:00:00.000Z",
        "releaseUrl": "https://example.com/release", "assets": {}, "releaseNotesHistory": history,
    })).unwrap();
    let entries = skipped_release_notes(&manifest.release_notes_history, "v1.1.0", "v1.3.0");
    assert_eq!(entries.iter().map(|e| e.version.as_str()).collect::<Vec<_>>(), ["1.2.10", "1.2.9", "1.2.0"]);
    assert_eq!(entries[0].release_notes.len(), 1);
    assert_eq!(entries[0].release_notes["ja"], "更新内容");
    for (cur, tgt) in [("1.3.0", "1.3.0"), ("1.2.11", "1.3.0"), ("1.1.0", "1.3.0-preview")] {
        assert!(skipped_release_notes(&history, cur, tgt).is_empty());
    }
    assert!(skipped_release_notes(&serde_json::Value::Null, "1.1.0", "1.3.0").is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn proxy_ca_native_roots_connect_regression() {
    if let Ok(proxy) = env::var("CPA_TLS_FIXTURE_PROXY") {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let check = build_http_client_with_proxy(reqwest::Client::builder().timeout(Duration::from_secs(5)), &proxy, "fixture client").unwrap();
            let download = http_client(&proxy, &[]).unwrap();
            let webpki_only = build_http_client_with_proxy(
                reqwest::Client::builder().tls_built_in_native_certs(false).timeout(Duration::from_secs(5)),
                &proxy, "public roots fixture client",
            ).unwrap();
            assert!(fetch_portable_update_manifest_url(&webpki_only, "https://update.test/manifest.json").await.unwrap_err().contains("issuer is not trusted"));
            for client in [&check, &download] {
                assert_eq!(fetch_portable_update_manifest_url(client, "https://update.test/manifest.json").await.unwrap().version, "1.2.3");
                let archive = client.get("https://update.test/archive").send().await.unwrap().error_for_status().unwrap().bytes().await.unwrap();
                assert_eq!(archive.as_ref(), b"fixture archive");
                for (host, expected) in [("untrusted.test", "issuer is not trusted"), ("mismatch.test", "hostname mismatch")] {
                    let err = fetch_portable_update_manifest_url(
                        client, &format!("https://private-user:private-password@{host}/secret-path?token=private-token"),
                    ).await.unwrap_err();
                    assert!(err.contains(expected), "{err}");
                    for secret in ["private-user", "private-password", "secret-path", "private-token", host, "proxy-password"] {
                        assert!(!err.contains(secret), "{err}");
                    }
                }
                let port = env::var("CPA_TLS_FIXTURE_PLAIN").unwrap();
                for host in ["localhost", "127.0.0.1"] {
                    assert_eq!(client.get(format!("http://{host}:{port}/archive")).send().await.unwrap().bytes().await.unwrap().as_ref(), b"fixture archive");
                }
                let v6 = env::var("CPA_TLS_FIXTURE_IPV6").unwrap();
                assert_eq!(client.get(format!("http://[::1]:{v6}/archive")).send().await.unwrap().bytes().await.unwrap().as_ref(), b"fixture archive");
            }
            let tls_addr: std::net::SocketAddr = env::var("CPA_TLS_FIXTURE_TLS").unwrap().parse().unwrap();
            let direct = build_http_client_with_proxy(
                reqwest::Client::builder().resolve("update.test", tls_addr).timeout(Duration::from_secs(5)), "", "direct fixture client",
            ).unwrap();
            direct.get(format!("https://update.test:{}/archive", tls_addr.port())).send().await.unwrap().error_for_status().unwrap();
            let failed_proxy = build_http_client_with_proxy(
                reqwest::Client::builder().timeout(Duration::from_secs(5)), &env::var("CPA_TLS_FIXTURE_FAILED_PROXY").unwrap(), "fixture client",
            ).unwrap();
            let err = fetch_portable_update_manifest_url(&failed_proxy, "https://update.test/manifest.json").await.unwrap_err();
            assert!(err.contains("Proxy connection failed") && !err.contains("proxy-password"), "{err}");
        });
        return;
    }
    let payload = manifest_to_json(&portable_update_test_manifest("1.2.3"));
    let status = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tests/fixtures/proxy_ca.py"))
        .arg(env::current_exe().unwrap())
        .env("CPA_TLS_MANIFEST", payload.to_string())
        .status()
        .expect("Python 3 and OpenSSL are required for the isolated TLS fixture");
    assert!(status.success(), "isolated TLS/CONNECT fixture failed: {status}");
}

#[test]
fn portable_update_manifest_uses_only_explicit_locale_release_notes() {
    let mut val = serde_json::json!({
        "schemaVersion": 1, "version": "1.2.3", "publishedAt": "2026-09-19T00:00:00Z",
        "releaseUrl": "https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/v1.2.3", "assets": {}
    });
    assert!(serde_json::from_value::<PortableUpdateManifest>(val.clone()).unwrap().release_notes.is_empty());
    val["releaseNotes"] = serde_json::json!({
        "zh-CN": "## 新增\n\n- 更新说明。\n", "en": "## Added\n\n- Release notes.\n",
        "pt-BR": "## Novidades\n\n- Notas da versão.\n", "ja": null, "zh-TW": "  ", "fr": "Unsupported locale"
    });
    let m: PortableUpdateManifest = serde_json::from_value(val.clone()).unwrap();
    assert_eq!(m.release_notes.len(), 3);
    assert_eq!(m.release_notes.get("zh-CN").map(String::as_str), Some("## 新增\n\n- 更新说明。\n"));
    assert!(m.release_notes.contains_key("en") && !m.release_notes.contains_key("ja") && !m.release_notes.contains_key("zh-TW"));
    assert_eq!(m.release_notes.get("pt-BR").map(String::as_str), Some("## Novidades\n\n- Notas da versão.\n"));
    for unlocalized in [serde_json::Value::Null, serde_json::json!("Legacy notes")] {
        val["releaseNotes"] = unlocalized;
        assert!(serde_json::from_value::<PortableUpdateManifest>(val.clone()).unwrap().release_notes.is_empty());
    }
}

#[test]
fn portable_update_manifest_validates_every_present_github_asset() {
    assert!(validate_portable_update_manifest(&portable_update_test_manifest("1.2.3")).is_ok());
    #[cfg(windows)]
    {
        let mut legacy = portable_update_test_manifest("1.2.3");
        for arch in ["amd64", "aarch64"] {
            legacy.assets.insert(format!("windows-{arch}"), portable_update_test_legacy_asset("1.2.3", arch));
        }
        assert!(validate_portable_update_manifest(&legacy).is_ok());
        legacy.full_assets = Some(["amd64", "aarch64"].into_iter().map(|a| (format!("windows-{a}"), portable_update_test_asset("1.2.3", a))).collect());
        assert!(validate_portable_update_manifest(&legacy).is_ok());
    }
    let (platform, display, suffix) = portable_update_asset_platform().unwrap();
    let mut empty = portable_update_test_manifest("1.2.3");
    empty.assets.clear();
    assert!(validate_portable_update_manifest(&empty).is_err());

    let mut unknown_arch = portable_update_test_manifest("1.2.3");
    let asset = unknown_arch.assets.remove(&format!("{platform}-aarch64")).unwrap();
    unknown_arch.assets.insert(format!("{platform}-riscv64"), asset);
    assert!(validate_portable_update_manifest(&unknown_arch).is_err());

    let mut bad_ts = portable_update_test_manifest("1.2.3");
    bad_ts.published_at = "not-a-timestamp".into();
    assert!(validate_portable_update_manifest(&bad_ts).is_err());

    for bad_url in [
        "https://github.com.example.invalid/router-for-me/EasyCLIProxyAPI/releases/download/v1.2.3/update.zip".into(),
        format!("{APP_RELEASE_DOWNLOAD_PREFIX}v9.9.9/EasyCLIProxyAPI-v1.2.3-{display}-amd64.{suffix}"),
    ] {
        let mut m = portable_update_test_manifest("1.2.3");
        m.assets.get_mut(&format!("{platform}-amd64")).unwrap().url = bad_url;
        assert!(validate_portable_update_manifest(&m).is_err());
    }

    let mut preview = portable_update_test_manifest("0.3.6-preview");
    preview.release_url = "https://github.com/router-for-me/EasyCLIProxyAPI/releases/tag/preview-20261104-1623".into();
    for arch in ["amd64", "aarch64"] {
        preview.assets.get_mut(&format!("{platform}-{arch}")).unwrap().url =
            format!("{APP_RELEASE_DOWNLOAD_PREFIX}preview-20261104-1623/EasyCLIProxyAPI-v0.3.6-preview-{display}-{arch}.{suffix}");
    }
    for arch in ["amd64", "aarch64"] {
        let mut single = preview.clone();
        let key = format!("{platform}-{arch}");
        single.assets.retain(|name, _| name == &key);
        assert!(validate_portable_update_manifest(&single).is_ok());
        single.full_assets = Some(single.assets.clone());
        assert!(validate_portable_update_manifest(&single).is_ok());

        let mut bad_sha = single.clone();
        bad_sha.assets.get_mut(&key).unwrap().sha256 = "invalid".into();
        assert!(validate_portable_update_manifest(&bad_sha).is_err());

        let mut wrong_arch = single.clone();
        let other = if arch == "amd64" { "aarch64" } else { "amd64" };
        wrong_arch.full_assets.as_mut().unwrap().get_mut(&key).unwrap().url = preview.assets[&format!("{platform}-{other}")].url.clone();
        assert!(validate_portable_update_manifest(&wrong_arch).is_err());

        single.full_assets.as_mut().unwrap().get_mut(&key).unwrap().fallback_urls = vec!["https://untrusted.example.com/package.zip".into()];
        assert!(validate_portable_update_manifest_for_repository(&single, Some("mirror-owner/EasyCLIProxyAPI")).is_err());
    }
}

#[test]
fn preview_channel_marker_is_not_a_release_tag() {
    assert_eq!(update_channel_tag("preview"), Some(PREVIEW_CHANNEL_MARKER.into()));
    assert_eq!(normalize_update_channel("preview"), "preview");
    assert_ne!(update_channel_tag("preview").as_deref(), Some("only-preview"));
}

#[test]
fn portable_update_asset_file_name_extracts_package_name() {
    for (url, expected) in [
        ("https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/v0.3.0/EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip", "EasyCLIProxyAPI-v0.3.0-Windows-amd64.zip"),
        ("https://github.com/router-for-me/EasyCLIProxyAPI/releases/download/preview-20261104-1623/EasyCLIProxyAPI-v0.3.6-preview-Linux-amd64.tar.gz", "EasyCLIProxyAPI-v0.3.6-preview-Linux-amd64.tar.gz"),
    ] {
        assert_eq!(portable_update_asset_file_name(url).as_deref(), Some(expected));
    }
}

#[test]
fn preview_url_whitelist_rejects_the_retired_rolling_tag() {
    assert!(select_latest_preview_tag(&["preview-20261104-1623".into()]).is_some());
    assert!(select_latest_preview_tag(&["only-preview".into()]).is_none());
}

#[test]
fn github_token_prefers_configured_setting_over_environment() {
    let settings = serde_json::json!({ "github-token": "  configured-token  " });
    assert_eq!(plugin_github_token(&settings, Some("env-token".into())).as_deref(), Some("configured-token"));
}

#[test]
fn github_token_falls_back_to_environment_and_ignores_blanks() {
    let empty = serde_json::json!({ "github-token": "   " });
    assert_eq!(plugin_github_token(&empty, Some("env-token".into())).as_deref(), Some("env-token"));
    assert_eq!(plugin_github_token(&empty, None), None);
}

#[test]
fn portable_update_asset_accepts_only_the_configured_gitcode_fallback() {
    let mut asset = portable_update_test_asset("1.2.3", "amd64");
    let (_, display, suffix) = portable_update_asset_platform().unwrap();
    let filename = format!("EasyCLIProxyAPI-v1.2.3-{display}-amd64.{suffix}");
    let good = gitcode_release_attachment_url("mirror-owner/EasyCLIProxyAPI", "v1.2.3", &filename);
    asset.fallback_urls = vec![good.clone()];
    assert!(validate_portable_update_asset_fallbacks_for_repository(&asset, "v1.2.3", &[&filename], Some("mirror-owner/EasyCLIProxyAPI")).is_ok());
    assert!(validate_portable_update_asset_fallbacks_for_repository(&asset, "v1.2.3", &[&filename], Some("another-owner/EasyCLIProxyAPI")).is_err());
    for urls in [
        vec![gitcode_release_attachment_url("mirror-owner/EasyCLIProxyAPI", "v9.9.9", &filename)],
        vec![gitcode_release_attachment_url("mirror-owner/EasyCLIProxyAPI", "v1.2.3", "wrong.zip")],
        vec!["https://untrusted.example.com/package.zip".into()],
        vec![good.clone(), good],
    ] {
        asset.fallback_urls = urls;
        assert!(validate_portable_update_asset_fallbacks_for_repository(&asset, "v1.2.3", &[&filename], Some("mirror-owner/EasyCLIProxyAPI")).is_err());
    }
}

#[test]
fn portable_update_unconfigured_fallbacks_are_accepted_but_never_downloaded() {
    let mut asset = portable_update_test_asset("1.2.3", "amd64");
    let (_, display, suffix) = portable_update_asset_platform().unwrap();
    let filename = format!("EasyCLIProxyAPI-v1.2.3-{display}-amd64.{suffix}");
    let fb = gitcode_release_attachment_url("mirror-owner/EasyCLIProxyAPI", "v1.2.3", &filename);
    for fallbacks in [
        vec![], vec![fb.clone()], vec![fb.clone(), fb],
        vec!["https://untrusted.example.com/package.zip".into()], vec!["not a URL".into()],
    ] {
        asset.fallback_urls = fallbacks;
        validate_portable_update_asset_fallbacks_for_repository(&asset, "v1.2.3", &[&filename], None).unwrap();
        let mut manifest = portable_update_test_manifest("1.2.3");
        for a in manifest.assets.values_mut() { a.fallback_urls = asset.fallback_urls.clone(); }
        manifest.full_assets = Some(manifest.assets.clone());
        validate_portable_update_manifest_for_repository(&manifest, None).unwrap();
        for source in all_test_sources() {
            let res = portable_update_download_url_for_repository(&asset, &source, None);
            if source.source == VersionDownloadSource::Gitcode {
                assert!(res.is_err());
            } else {
                assert_eq!(res.unwrap(), version_source_url(&source, &asset.url), "{source:?}");
            }
        }
        for invalid in ["https://untrusted.example.com/package.zip".into(), asset.url.replace("v1.2.3/", "v9.9.9/")] {
            let mut m = manifest.clone();
            m.assets.values_mut().next().unwrap().url = invalid;
            assert!(validate_portable_update_manifest_for_repository(&m, None).is_err());
        }
    }
}

#[test]
fn portable_update_download_uses_only_the_selected_source() {
    let mut asset = portable_update_test_asset("1.2.3", "amd64");
    let (_, display, suffix) = portable_update_asset_platform().unwrap();
    let filename = format!("EasyCLIProxyAPI-v1.2.3-{display}-amd64.{suffix}");
    asset.fallback_urls = vec![gitcode_release_attachment_url("mirror-owner/EasyCLIProxyAPI", "v1.2.3", &filename)];
    let repo = Some("mirror-owner/EasyCLIProxyAPI");
    for source in all_test_sources() {
        let got = portable_update_download_url_for_repository(&asset, &source, repo).unwrap();
        let expected = if source.source == VersionDownloadSource::Gitcode {
            asset.fallback_urls[0].clone()
        } else {
            version_source_url(&source, &asset.url)
        };
        assert_eq!(got, expected);
    }
    asset.fallback_urls.clear();
    assert!(portable_update_download_url_for_repository(&asset, &VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode), repo).is_err());
}

#[test]
fn unavailable_selected_sources_fail_instead_of_using_github() {
    assert!(validate_version_download_source(&VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode), false).is_err());
    assert!(validate_version_download_source(&VersionDownloadCandidate::builtin(VersionDownloadSource::Custom), true).is_err());
    assert!(validate_version_download_source(&VersionDownloadCandidate::custom("http://invalid.example.com/"), true).is_err());
}

#[test]
fn custom_mirror_urls_are_normalized() {
    assert_eq!(normalize_custom_download_mirror_url(" https://mirror.example.com/base ").unwrap(), "https://mirror.example.com/base/");
    assert!(normalize_custom_download_mirror_url("http://mirror.example.com/").is_err());
    assert!(normalize_custom_download_mirror_url("https://mirror.example.com/?token=x").is_err());
}

#[test]
fn custom_mirror_is_used_for_portable_update_downloads() {
    let asset = portable_update_test_asset("1.2.3", "amd64");
    let source = VersionDownloadCandidate::custom("https://mirror.example.com/");
    assert_eq!(portable_update_download_url(&asset, &source).unwrap(), format!("https://mirror.example.com/{}", asset.url));
}

async fn fixed_source_failure_regression(stall: bool) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut sources = vec![
        VersionDownloadCandidate::builtin(VersionDownloadSource::Github),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhProxy),
        VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast),
        VersionDownloadCandidate::custom("https://first.example.com/"),
        VersionDownloadCandidate::custom("https://second.example.com/"),
    ];
    if configured_gitcode_gui_repository().is_some() && configured_gitcode_core_repository().is_some() {
        sources.push(VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode));
    }
    for source in sources {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let rec = requests.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let rec = rec.clone();
                tokio::spawn(async move {
                    let mut req = Vec::new();
                    loop {
                        let mut buf = [0; 1024];
                        let n = stream.read(&mut buf).await.unwrap();
                        if n == 0 { return; }
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|b| b == b"\r\n\r\n") { break; }
                    }
                    rec.lock().unwrap().push(String::from_utf8(req).unwrap().lines().next().unwrap().to_string());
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
            .proxy(reqwest::Proxy::all(format!("http://{addr}")).unwrap())
            .timeout(Duration::from_millis(100))
            .build().unwrap();
        let expected_host = if source.source == VersionDownloadSource::Gitcode {
            "api.gitcode.com".to_string()
        } else {
            reqwest::Url::parse(&version_source_url(&source, APP_UPDATE_MANIFEST_URL)).unwrap().host_str().unwrap().to_string()
        };
        let started = Instant::now();
        for _ in 0..2 {
            let before = requests.lock().unwrap().len();
            let err = fetch_portable_update_manifest(&client, source.clone(), None).await.expect_err("manifest check should fail");
            assert!(err.contains(&source.display_name()), "{err}");
            if stall { assert!(err.contains("timed out"), "{err}"); }
            assert_eq!(requests.lock().unwrap().len() - before, 1);
            assert!(fetch_release(&client, None, source.clone()).await.is_err());
            assert!(fetch_core_versions_from_source(&client, &source, configured_gitcode_core_repository()).await.is_err());
        }
        let reqs = requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), if source.source == VersionDownloadSource::Gitcode { 6 } else { 10 }, "{reqs:?}");
        assert!(reqs.iter().all(|line| {
            line == &format!("CONNECT {expected_host}:443 HTTP/1.1")
                || (source.source == VersionDownloadSource::Github && line == "CONNECT api.github.com:443 HTTP/1.1")
        }), "{reqs:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        server.abort();
    }
}

#[tokio::test]
async fn fixed_source_http_504_never_contacts_another_source() { fixed_source_failure_regression(false).await; }

#[tokio::test]
async fn fixed_source_timeout_never_contacts_another_source() { fixed_source_failure_regression(true).await; }

#[tokio::test]
async fn unavailable_gitcode_preview_does_not_contact_github() {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let err = fetch_portable_update_manifest(
        &client, VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode), Some("preview-20261104-1623"),
    ).await.expect_err("GitCode does not provide preview releases");
    assert!(err.contains("selected GitCode source is not available"), "{err}");
}

#[test]
fn portable_update_state_supports_cancellation_and_snapshot_recovery() {
    let state = AppUpdateState::default();
    let pending = PendingAppUpdate {
        version: "1.2.3".into(), asset: portable_update_test_asset("1.2.3", "amd64"),
        arch: "amd64".into(), variant: AppUpdateVariant::Desktop,
    };
    state.set_available(AppUpdateTask { phase: "available".into(), target_version: Some("1.2.3".into()), ..Default::default() });
    let token = CancellationToken::new();
    state.start(token.clone()).unwrap();
    assert_eq!(state.snapshot().phase, "checking");
    assert!(state.start(CancellationToken::new()).is_err());
    state.start_download(&pending).unwrap();
    let rec = state.snapshot();
    assert!(rec.running && rec.cancellable && rec.phase == "downloading");
    state.cancel();
    assert!(token.is_cancelled());
    let fin = state.finish("cancelled", Some("cancelled".into()));
    assert!(!fin.running && !fin.cancellable && state.snapshot().phase == "cancelled");
}

#[tokio::test]
async fn installing_refreshes_an_old_offer_and_bypasses_cached_manifest_responses() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/releases/latest/manifest.json", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
        let mut req = Vec::new();
        loop {
            let mut buf = [0; 1024];
            let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await.unwrap().unwrap();
            assert!(n > 0);
            req.extend_from_slice(&buf[..n]);
            if req.windows(4).any(|b| b == b"\r\n\r\n") { break; }
        }
        let req = String::from_utf8(req).unwrap().to_ascii_lowercase();
        let fresh = req.contains("manifest.json?_=") && req.contains("cache-control: no-cache") && req.contains("pragma: no-cache");
        let body = manifest_to_json(&portable_update_test_manifest(if fresh { "0.3.3" } else { "0.3.2" })).to_string();
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        stream.write_all(resp.as_bytes()).await.unwrap();
    });
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
    let state = AppUpdateState::default();
    state.set_available(AppUpdateTask { phase: "available".into(), target_version: Some("v0.3.2".into()), total_bytes: Some(1), ..Default::default() });
    let token = CancellationToken::new();
    state.start(token.clone()).unwrap();
    let pending = refresh_app_update_for_install(&state, &token, async {
        let m = fetch_portable_update_manifest_url(&client, &url).await?;
        let (key, arch) = portable_update_target().unwrap();
        Ok(PendingAppUpdate { version: normalize_version(&m.version), asset: m.assets[key].clone(), arch: arch.into(), variant: AppUpdateVariant::Desktop })
    }).await.unwrap();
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
    state.set_available(AppUpdateTask { phase: "available".into(), target_version: Some("v0.3.2".into()), ..Default::default() });
    let token = CancellationToken::new();
    state.start(token.clone()).unwrap();
    let res = refresh_app_update_for_install(&state, &token, async { Err("version check failed".into()) }).await;
    assert_eq!(res.err().as_deref(), Some("version check failed"));
    assert_eq!(state.snapshot().phase, "checking");
    assert!(state.snapshot().target_version.is_none());
    state.finish("failed", None);

    let token = CancellationToken::new();
    state.start(token.clone()).unwrap();
    let (res, _) = tokio::join!(
        refresh_app_update_for_install(&state, &token, std::future::pending::<Result<PendingAppUpdate, String>>()),
        async { state.cancel(); }
    );
    assert_eq!(res.err().as_deref(), Some("Application update download canceled"));
    assert!(state.snapshot().target_version.is_none());
    let pending = PendingAppUpdate {
        version: "v0.3.3".into(), asset: portable_update_test_asset("0.3.3", "amd64"),
        arch: "amd64".into(), variant: AppUpdateVariant::Desktop,
    };
    assert!(state.start_download(&pending).is_err());
}

#[test]
fn sha256_file_hashes_exact_portable_asset_bytes() {
    let root = agent_test_home("portable-sha256");
    let asset = root.join("update.zip");
    fs::write(&asset, b"EasyCLIProxyAPI portable update").unwrap();
    assert_eq!(sha256_file(&asset).unwrap(), "ade7a05bacf7c9144319c0f0cf431700a8883d3f6effd3613c60749dfba1eb52");
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
fn write_portable_update_zip(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
    use zip::write::SimpleFileOptions;
    let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, contents, unix_mode) in entries {
        let mut opts = SimpleFileOptions::default();
        if let Some(m) = unix_mode { opts = opts.unix_permissions(*m); }
        archive.start_file(*name, opts).unwrap();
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
    write_portable_update_zip(&valid_zip, &[
        ("EasyCLIProxyAPI-v1.2.3-Windows-amd64/EasyCLIProxyAPI.exe", b"new executable", None),
        ("EasyCLIProxyAPI-v1.2.3-Windows-amd64/portable-app.json", manifest, None),
        ("EasyCLIProxyAPI-v1.2.3-Windows-amd64/core-version.txt", b"7.2.109\n", None),
        ("EasyCLIProxyAPI-v1.2.3-Windows-amd64/cpa-core/CLIProxyAPI_7.2.109_windows_amd64.zip", b"core archive", None),
    ]);
    let extracted = extract_portable_update_archive(&valid_zip, &root.join("valid")).unwrap();
    assert_eq!(extracted.manifest.version, "1.2.3");
    assert!(extracted.manifest.auto_update);
    assert_eq!(extracted.core_archive_name.as_deref(), Some("CLIProxyAPI_7.2.109_windows_amd64.zip"));
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("cpa-core")).unwrap();
    fs::write(app_dir.join(CORE_VERSION_FILE), b"7.2.100\n").unwrap();
    let exe = app_dir.join(PORTABLE_APP_BINARY);
    fs::write(&exe, b"old executable").unwrap();
    let pending = PendingAppUpdate {
        version: "1.2.3".into(), asset: portable_update_test_asset("1.2.3", "amd64"),
        arch: "amd64".into(), variant: AppUpdateVariant::Desktop,
    };
    let staged = stage_portable_update(&root.join("EasyCLIProxyAPI-update-test"), &valid_zip, &pending, exe.clone(), true).unwrap();
    staged.validate_cached(&exe).unwrap();
    assert_eq!(fs::read(staged.staged_exe).unwrap(), b"new executable");
    assert!(staged.preserve_core);

    let legacy_zip = root.join("legacy.zip");
    write_portable_update_zip(&legacy_zip, &[(PORTABLE_APP_BINARY, b"legacy executable", None), (PORTABLE_APP_MANIFEST_FILE, manifest, None)]);
    let legacy = extract_portable_update_archive(&legacy_zip, &root.join("legacy")).unwrap();
    assert_eq!(legacy.manifest.version, "1.2.3");
    assert!(legacy.core_archive_name.is_none());

    let traversal_zip = root.join("traversal.zip");
    write_portable_update_zip(&traversal_zip, &[("../EasyCLIProxyAPI.exe", b"malicious", None), ("EasyCLIProxyAPI-v1.2.3-Windows-amd64/portable-app.json", manifest, None)]);
    assert!(extract_portable_update_archive(&traversal_zip, &root.join("traversal")).is_err());

    let symlink_zip = root.join("symlink.zip");
    {
        use zip::write::SimpleFileOptions;
        let mut a = zip::ZipWriter::new(File::create(&symlink_zip).unwrap());
        a.add_symlink("EasyCLIProxyAPI-v1.2.3-Windows-amd64/EasyCLIProxyAPI.exe", "target.exe", SimpleFileOptions::default()).unwrap();
        a.start_file("EasyCLIProxyAPI-v1.2.3-Windows-amd64/portable-app.json", SimpleFileOptions::default()).unwrap();
        a.write_all(manifest).unwrap();
        a.finish().unwrap();
    }
    assert!(extract_portable_update_archive(&symlink_zip, &root.join("symlink")).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn portable_update_replacement_preserves_user_data_and_can_roll_back() {
    let root = agent_test_home("portable-replace");
    let platform = current_core_platform().unwrap();
    let (old_arch, new_arch) = (core_release_asset_name("v7.2.100", &platform), core_release_asset_name("v7.2.109", &platform));
    let (app_dir, work_dir) = (root.join("app"), root.join("work"));
    let staging = work_dir.join("staging");
    for d in [app_dir.join("cpa-core"), staging.join("cpa-core"), app_dir.join(OAUTH_DIR_NAME)] {
        fs::create_dir_all(d).unwrap();
    }
    for (p, data) in [
        (app_dir.join(PORTABLE_APP_BINARY), b"old exe".as_slice()),
        (app_dir.join(PORTABLE_APP_MANIFEST_FILE), b"old manifest".as_slice()),
        (app_dir.join(CORE_VERSION_FILE), b"7.2.100".as_slice()),
        (app_dir.join("cpa-core").join(&old_arch), b"old core archive".as_slice()),
        (app_dir.join(GUI_CONFIG_FILE), b"user config".as_slice()),
        (app_dir.join(OAUTH_DIR_NAME).join("account.json"), b"oauth".as_slice()),
        (staging.join(PORTABLE_APP_BINARY), b"new exe".as_slice()),
        (staging.join(PORTABLE_APP_MANIFEST_FILE), b"new manifest".as_slice()),
        (staging.join(CORE_VERSION_FILE), b"7.2.109".as_slice()),
        (staging.join("cpa-core").join(&new_arch), b"new core archive".as_slice()),
    ] {
        fs::write(p, data).unwrap();
    }
    let preserved = [
        "usage-view-preferences.json", "cpa-core/config.yaml", "cpa-core/oauth/account.json",
        "cpa-core/custom-auth/account.json", "cpa-core/logs/main.log",
        "cpa-core/logs/archive/requests.log", "oauth/logs/oauth.log",
    ];
    for rel in preserved {
        let p = app_dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"existing user data").unwrap();
    }
    let desc = PortableUpdateDescriptor {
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
        staged_core_archive: staging.join("cpa-core").join(&new_arch),
        target_core_archive: app_dir.join("cpa-core").join(&new_arch),
        install_core_archive: true,
        ack_path: work_dir.join("update-started.ack"),
        work_dir, target_version: "1.2.3".into(), preserve_core: false, application: None, relaunch_args: Vec::new(),
    };
    replace_portable_update_files(&desc).unwrap();
    for rel in preserved { assert_eq!(fs::read(app_dir.join(rel)).unwrap(), b"existing user data"); }
    assert_eq!(fs::read(&desc.current_exe).unwrap(), b"new exe");
    assert_eq!(fs::read(&desc.current_manifest).unwrap(), b"new manifest");
    assert_eq!(fs::read(&desc.current_core_version).unwrap(), b"7.2.109");
    assert_eq!(fs::read(&desc.target_core_archive).unwrap(), b"new core archive");
    assert_eq!(fs::read(app_dir.join(GUI_CONFIG_FILE)).unwrap(), b"user config");
    assert_eq!(fs::read(app_dir.join(OAUTH_DIR_NAME).join("account.json")).unwrap(), b"oauth");

    restore_portable_update_backup(&desc).unwrap();
    for rel in preserved { assert_eq!(fs::read(app_dir.join(rel)).unwrap(), b"existing user data"); }
    assert_eq!(fs::read(&desc.current_exe).unwrap(), b"old exe");
    assert_eq!(fs::read(&desc.current_manifest).unwrap(), b"old manifest");
    assert_eq!(fs::read(&desc.current_core_version).unwrap(), b"7.2.100");
    assert!(!desc.target_core_archive.exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn portable_update_tar_gz_accepts_the_complete_linux_release() {
    let root = agent_test_home("portable-linux-tar");
    let archive_path = root.join("update.tar.gz");
    let pkg = "EasyCLIProxyAPI-v1.2.3-Linux-amd64";
    let manifest = br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI","version":"1.2.3","platform":"linux","arch":"amd64","autoUpdate":true}"#;
    write_test_tar_gz(&archive_path, &[
        (&format!("{pkg}/EasyCLIProxyAPI"), b"binary", 0o755),
        (&format!("{pkg}/portable-app.json"), manifest, 0o644),
        (&format!("{pkg}/core-version.txt"), b"7.2.109\n", 0o644),
        (&format!("{pkg}/cpa-core/CLIProxyAPI_7.2.109_linux_amd64.tar.gz"), b"core archive", 0o644),
    ]);
    let staging = root.join("staging");
    let package = extract_portable_update_tar_gz(&archive_path, &staging).unwrap();
    assert_eq!((package.manifest.platform.as_str(), package.manifest.arch.as_str()), ("linux", "amd64"));
    assert_eq!(package.core_archive_name.as_deref(), Some("CLIProxyAPI_7.2.109_linux_amd64.tar.gz"));
    assert_eq!(fs::read(staging.join(PORTABLE_APP_BINARY)).unwrap(), b"binary");
    fs::remove_dir_all(root).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn macos_update_descriptor_is_confined_to_the_app_and_temp_directories() {
    let root = agent_test_home("portable-macos-descriptor");
    let work_dir = root.join("EasyCLIProxyAPI-update-1.2.3-1-1");
    let current_app = root.join("Applications/EasyCLIProxyAPI.app");
    let rel = PathBuf::from("Contents/MacOS/cpa-gui");
    let (cur_exe, staged_app) = (current_app.join(&rel), work_dir.join("staging/EasyCLIProxyAPI.app"));
    let staged_exe = staged_app.join(&rel);
    fs::create_dir_all(cur_exe.parent().unwrap()).unwrap();
    fs::create_dir_all(staged_exe.parent().unwrap()).unwrap();
    fs::write(&cur_exe, b"old").unwrap();
    fs::write(&staged_exe, b"new").unwrap();
    let desc = MacosUpdateDescriptor {
        parent_pid: 1, current_app: current_app.clone(), staged_app,
        backup_app: current_app.parent().unwrap().join(".EasyCLIProxyAPI.app.update-backup"),
        executable_relative_path: rel, ack_path: work_dir.join("update-started.ack"),
        work_dir: work_dir.clone(), target_version: "1.2.3".into(), preserve_core: false,
    };
    let desc_path = work_dir.join("update-descriptor.json");
    fs::write(&desc_path, serde_json::to_vec_pretty(&desc).unwrap()).unwrap();
    assert!(validate_macos_update_descriptor(&desc_path, &desc).is_ok());
    assert_eq!(macos_application_bundle_from_executable(&cur_exe).unwrap(), current_app);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn synthetic_release_uses_official_asset_names_and_urls() {
    let release = release_from_tag("7.2.80");
    let asset = select_release_asset(&release, &core_platform("linux", "x86_64", "amd64", "tar.gz")).unwrap();
    assert_eq!(release.tag_name, "v7.2.80");
    assert_eq!(asset.name, "CLIProxyAPI_7.2.80_linux_amd64.tar.gz");
    assert_eq!(asset.browser_download_url, "https://github.com/router-for-me/CLIProxyAPI/releases/download/v7.2.80/CLIProxyAPI_7.2.80_linux_amd64.tar.gz");
}

#[test]
fn synthetic_core_release_ignores_gitcode_when_github_is_selected() {
    let release = release_from_tag_for_repositories("7.2.80", Some("lzt404/CLIProxyAPI"), &VersionDownloadCandidate::builtin(VersionDownloadSource::Github));
    let asset = select_release_asset(&release, &core_platform("windows", "x86_64", "amd64", "zip")).unwrap();
    assert_eq!(asset.browser_download_url, "https://github.com/router-for-me/CLIProxyAPI/releases/download/v7.2.80/CLIProxyAPI_7.2.80_windows_amd64.zip");
}

#[test]
fn gitcode_discovered_core_release_downloads_only_from_gitcode() {
    let release = release_from_gitcode_tag("v7.2.80", "lzt404/CLIProxyAPI");
    let asset = select_release_asset(&release, &core_platform("linux", "aarch64", "aarch64", "tar.gz")).unwrap();
    assert_eq!(asset.browser_download_url, "https://api.gitcode.com/api/v5/repos/lzt404/CLIProxyAPI/releases/v7.2.80/attach_files/CLIProxyAPI_7.2.80_linux_aarch64.tar.gz/download");
}

#[test]
fn github_proxy_core_release_uses_only_the_selected_proxy() {
    let release = release_from_tag_for_repositories("v7.2.80", Some("lzt404/CLIProxyAPI"), &VersionDownloadCandidate::builtin(VersionDownloadSource::GhFast));
    let asset = select_release_asset(&release, &core_platform("windows", "x86_64", "amd64", "zip")).unwrap();
    assert_eq!(core_download_source_name(&asset.browser_download_url), "ghfast.top");
}

#[test]
fn core_download_url_uses_only_the_selected_source() {
    let release = release_from_tag_for_repositories("v7.2.80", Some("lzt404/CLIProxyAPI"), &VersionDownloadCandidate::builtin(VersionDownloadSource::Github));
    let asset = select_release_asset(&release, &core_platform("windows", "x86_64", "amd64", "zip")).unwrap();
    for source in all_test_sources() {
        let url = core_download_url(&release.tag_name, asset, &source, Some("lzt404/CLIProxyAPI")).unwrap();
        let expected = if source.source == VersionDownloadSource::Gitcode {
            gitcode_release_attachment_url("lzt404/CLIProxyAPI", &release.tag_name, &asset.name)
        } else {
            version_source_url(&source, &asset.browser_download_url)
        };
        assert_eq!(url, expected);
    }
    assert!(core_download_url(&release.tag_name, asset, &VersionDownloadCandidate::builtin(VersionDownloadSource::Gitcode), None).is_err());
}

#[test]
#[ignore = "manual URL resolution performance check"]
fn fixed_source_url_resolution_performance() {
    let (asset, release) = (portable_update_test_asset("1.2.3", "amd64"), release_from_tag("7.2.80"));
    for source in all_test_sources().into_iter().filter(|s| s.source != VersionDownloadSource::Gitcode) {
        let started = Instant::now();
        for _ in 0..25_000 {
            std::hint::black_box(portable_update_download_url(&asset, &source).unwrap());
            std::hint::black_box(core_download_url(&release.tag_name, &release.assets[0], &source, None).unwrap());
        }
        println!("{}: 50000 URL resolutions in {:?}", source.key(), started.elapsed());
    }
}

#[test]
fn release_asset_names_cover_the_six_supported_gui_targets() {
    for (os, arch, kind) in [
        ("linux", "amd64", "tar.gz"), ("linux", "aarch64", "tar.gz"),
        ("darwin", "amd64", "tar.gz"), ("darwin", "aarch64", "tar.gz"),
        ("windows", "amd64", "zip"), ("windows", "aarch64", "zip"),
    ] {
        assert_eq!(core_release_asset_name("v7.2.83", &core_platform(os, arch, arch, kind)), format!("CLIProxyAPI_7.2.83_{os}_{arch}.{kind}"));
    }
}

#[cfg(unix)]
#[test]
fn update_runtime_ack_rejects_gui_only_ack_and_times_out_without_deleting_backups() {
    let root = agent_test_home("update-runtime-no-ack");
    let (backup, ack) = (root.join("old-app"), root.join("update-started.ack"));
    fs::write(&backup, b"recoverable old app").unwrap();
    fs::write(&ack, crate::app_version()).unwrap();
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let res = wait_for_update_runtime_ack(&mut child, &ack, crate::app_version(), Duration::from_millis(75));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(res.unwrap_err().contains("Timed out"));
    assert_eq!(fs::read(&backup).unwrap(), b"recoverable old app");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn update_core_startup_failure_never_publishes_runtime_ack() {
    let root = agent_test_home("update-runtime-core-failure");
    let ack = root.join("update-started.ack");
    assert_eq!(acknowledge_update_runtime_with_probe(&ack, true, || Err("forced core bind failure".into())).unwrap_err(), "forced core bind failure");
    assert!(!ack.exists() && !ack.with_extension("pending").exists());
    assert!(acknowledge_update_runtime_with_probe(&ack, true, || Ok((0, 3))).is_err());
    assert!(!ack.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn update_runtime_ack_records_kernel_only_when_one_was_expected() {
    let root = agent_test_home("update-runtime-core-optional");
    let ack = root.join("update-started.ack");
    acknowledge_update_runtime_with_probe(&ack, true, || Ok((42, 0))).unwrap();
    let r: serde_json::Value = serde_json::from_slice(&fs::read(&ack).unwrap()).unwrap();
    assert_eq!(r["core"], serde_json::json!({"pid": 42, "model_count": 0}));
    assert_eq!(r["gui_pid"], std::process::id());
    acknowledge_update_runtime_with_probe(&ack, false, || panic!("kernel must not be probed")).unwrap();
    assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(&ack).unwrap()).unwrap()["core"].is_null());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn update_runtime_ack_is_bound_to_live_gui_pid_and_target_version() {
    let root = agent_test_home("update-runtime-ack-binding");
    let ack_path = root.join("update-started.ack");
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    for (pid, ver, core, ok) in [
        (child.id() + 1, "1.2.3", serde_json::json!({"pid": 42, "model_count": 1}), false),
        (child.id(), "1.2.2", serde_json::json!({"pid": 42, "model_count": 1}), false),
        (child.id(), "1.2.3", serde_json::json!({"pid": 0, "model_count": 1}), false),
        (child.id(), "1.2.3", serde_json::json!({"pid": 42, "model_count": 0}), true),
        (child.id(), "1.2.3", serde_json::Value::Null, true),
    ] {
        fs::write(&ack_path, serde_json::to_vec(&serde_json::json!({"schema_version": 1, "version": ver, "gui_pid": pid, "core": core})).unwrap()).unwrap();
        assert_eq!(wait_for_update_runtime_ack(&mut child, &ack_path, "1.2.3", Duration::ZERO).is_ok(), ok);
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(wait_for_update_runtime_ack(&mut child, &ack_path, "1.2.3", Duration::ZERO).unwrap_err().contains("exited"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn timestamped_preview_versions_are_recognized() {
    use crate::app_version_series::preview_version_stamp;
    assert!(preview_version_stamp("v0.3.6-preview.20261106-1137").is_some());
    assert!(preview_version_stamp("0.3.6-preview.20261106-1137").is_some());
    for invalid in ["v0.3.6", "v0.3.6-preview-Linux-amd64", "v0.3.6-dev", "v0.3.6-preview.20261131-1137", "v0.3.6-preview.20261106-2400", "v0.3.6-preview.foo"] {
        assert!(preview_version_stamp(invalid).is_none(), "{invalid}");
    }
}

#[test]
fn app_update_preservation_is_per_attempt_and_survives_download_refresh() {
    let state = AppUpdateState::default();
    state.start(CancellationToken::new()).unwrap();
    assert!(!state.snapshot().preserve_core);
    state.update_task(|t| t.preserve_core = true);
    let pending = PendingAppUpdate {
        version: "v1.2.3".into(),
        asset: PortableUpdateAsset { url: "https://example.test/app.zip".into(), fallback_urls: Vec::new(), sha256: "0".repeat(64), size_bytes: 100 },
        arch: "amd64".into(), variant: AppUpdateVariant::Desktop,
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
    let desc = root.join("update-descriptor.json");
    let mut cmd = portable_update_helper_command(&helper, &desc);
    let mut child = cmd.spawn().unwrap();
    let (pid, group, parent_group) = (child.id() as libc::pid_t, unsafe { libc::getpgid(child.id() as libc::pid_t) }, unsafe { libc::getpgrp() });
    let running = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    child.wait().unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(running && group == pid && group != parent_group);
    assert_eq!(cmd.get_args().collect::<Vec<_>>(), [std::ffi::OsStr::new("--portable-update-helper"), desc.as_os_str()]);
}

#[test]
fn app_update_display_overrides_only_a_config_snapshot() {
    let mut saved = GuiConfigFile::default();
    saved.update_channel = "preview-20261109-1316".into();
    saved.auto_update.enabled = true;
    saved.auto_update.update_app = true;
    for series in ["stable", "preview", "stable"] {
        let view = app_display_config(saved.clone(), series).unwrap();
        assert_eq!((view.update_channel.as_str(), &view.auto_update, saved.update_channel.as_str()), (series, &saved.auto_update, "preview-20261109-1316"));
    }
    assert!(app_display_config(saved.clone(), "preview-20261109-1316").is_err());
    assert!(app_display_config(saved, "unknown").is_err());
}

#[test]
fn webui_portable_update_manifest_validates_web_assets() {
    let (platform, display, _) = portable_update_asset_platform().unwrap();
    let ext = if platform == "windows" { "zip" } else { "tar.gz" };
    let make = |arch: &str| {
        let name = format!("EasyCLIProxyAPI-web-v1.2.3-{display}-{arch}.{ext}");
        PortableUpdateAsset {
            url: format!("{APP_RELEASE_DOWNLOAD_PREFIX}v1.2.3/{name}"),
            fallback_urls: vec![gitcode_release_attachment_url("lzt404/EasyCLIProxyAPI", "v1.2.3", &name)],
            sha256: "cd".repeat(32), size_bytes: 2048,
        }
    };
    let mut manifest = portable_update_test_manifest("1.2.3");
    manifest.web_assets = Some([(format!("{platform}-amd64"), make("amd64")), (format!("{platform}-aarch64"), make("aarch64"))].into_iter().collect());
    validate_portable_update_manifest_for_repository(&manifest, Some("lzt404/EasyCLIProxyAPI")).unwrap();
    manifest.web_assets.as_mut().unwrap().get_mut(&format!("{platform}-amd64")).unwrap().url = manifest.assets[&format!("{platform}-amd64")].url.clone();
    assert!(validate_portable_update_manifest_for_repository(&manifest, Some("lzt404/EasyCLIProxyAPI")).is_err());
}

#[test]
fn webui_relaunch_args_preserve_runtime_flags_and_strip_internal_update_flags() {
    let preserved = collect_relaunch_args_from([
        "/opt/ecpa/EasyCLIProxyAPI-web", "--host", "192.168.100.184", "--port=9317",
        "--portable-update-ack", "/tmp/update-started.ack", "--preserve-core", "--data-dir", "/data",
        "--portable-update-ack=/tmp/other.ack", "--portable-update-helper", "/tmp/desc.json", "--trust-proxy",
    ]);
    assert_eq!(preserved, ["--host", "192.168.100.184", "--port=9317", "--data-dir", "/data", "--trust-proxy"]);
}

#[cfg(target_os = "linux")]
struct TestReexecWebHost {
    capabilities: ecpa_core::RuntimeCapabilities,
    scheduled: Mutex<Vec<ecpa_core::ReexecRequest>>,
}

#[cfg(target_os = "linux")]
impl TestReexecWebHost {
    fn new(data_dir: &Path) -> Self {
        Self { capabilities: ecpa_core::RuntimeCapabilities::webui(path_to_string(data_dir)), scheduled: Mutex::new(Vec::new()) }
    }
    fn take_scheduled(&self) -> Vec<ecpa_core::ReexecRequest> {
        std::mem::take(&mut *self.scheduled.lock().unwrap())
    }
}

#[cfg(target_os = "linux")]
impl ecpa_core::HostPlatform for TestReexecWebHost {
    fn capabilities(&self) -> ecpa_core::RuntimeCapabilities { self.capabilities.clone() }
    fn supports_reexec(&self) -> bool { true }
    fn schedule_reexec(&self, request: ecpa_core::ReexecRequest) -> bool {
        self.scheduled.lock().unwrap().push(request);
        true
    }
}

#[cfg(target_os = "linux")]
fn build_linux_webui_update_fixture(name: &str, new_bin: &[u8]) -> (PathBuf, PathBuf, PathBuf, PortableUpdateDescriptor) {
    use std::os::unix::fs::PermissionsExt;
    let root = agent_test_home(name);
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("cpa-core")).unwrap();
    let current_exe = app_dir.join(PORTABLE_WEB_BINARY);
    fs::write(&current_exe, b"#!/bin/sh\necho 'ecpa-web 1.2.2'\n").unwrap();
    fs::set_permissions(&current_exe, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(app_dir.join(PORTABLE_APP_MANIFEST_FILE), br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI-web","version":"1.2.2","platform":"linux","arch":"amd64","autoUpdate":true}"#).unwrap();
    fs::write(app_dir.join(CORE_VERSION_FILE), b"7.2.100\n").unwrap();
    fs::write(app_dir.join("cpa-core/CLIProxyAPI_7.2.100_linux_amd64.tar.gz"), b"old core archive").unwrap();
    let archive = root.join("update.tar.gz");
    let pkg = "EasyCLIProxyAPI-web-v1.2.3-Linux-amd64";
    let new_manifest = br#"{"schemaVersion":1,"application":"EasyCLIProxyAPI-web","variant":"webui","version":"1.2.3","platform":"linux","arch":"amd64","autoUpdate":true}"#;
    write_test_tar_gz(&archive, &[
        (&format!("{pkg}/EasyCLIProxyAPI-web"), new_bin, 0o755),
        (&format!("{pkg}/portable-app.json"), new_manifest, 0o644),
        (&format!("{pkg}/core-version.txt"), b"7.2.109\n", 0o644),
        (&format!("{pkg}/cpa-core/CLIProxyAPI_7.2.109_linux_amd64.tar.gz"), b"new core archive", 0o644),
    ]);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let work_dir = env::temp_dir().join(format!("EasyCLIProxyAPI-update-{name}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir).unwrap();
    let pending = PendingAppUpdate {
        version: "1.2.3".into(),
        asset: PortableUpdateAsset {
            url: format!("{APP_RELEASE_DOWNLOAD_PREFIX}v1.2.3/EasyCLIProxyAPI-web-v1.2.3-Linux-amd64.tar.gz"),
            fallback_urls: Vec::new(), sha256: "ef".repeat(32), size_bytes: 1024,
        },
        arch: "amd64".into(), variant: AppUpdateVariant::WebUi,
    };
    let mut desc = stage_portable_file_update(&work_dir, &archive, &pending, current_exe, false).unwrap();
    desc.relaunch_args = vec!["--host".into(), "127.0.0.1".into(), "--port".into(), "9317".into()];
    (root, app_dir, work_dir, desc)
}

#[cfg(target_os = "linux")]
async fn launch_webui_fixture(name: &str, new_bin: &[u8]) -> (PathBuf, PathBuf, PathBuf, PortableUpdateDescriptor, Arc<TestReexecWebHost>, Result<(), String>) {
    let (root, app_dir, work_dir, desc) = build_linux_webui_update_fixture(name, new_bin);
    let host = Arc::new(TestReexecWebHost::new(&app_dir));
    let app = AppHandle::new(host.clone());
    app.manage(AppUpdateState::default());
    let res = launch_prepared_portable_update(&app, &desc).await;
    (root, app_dir, work_dir, desc, host, res)
}

#[cfg(target_os = "linux")]
#[test]
fn webui_portable_update_tar_gz_stages_replaces_and_rolls_back() {
    let (root, app_dir, work_dir, mut desc) = build_linux_webui_update_fixture("portable-webui-linux-e2e", b"new web binary");
    fs::write(&desc.current_exe, b"old web binary").unwrap();
    fs::write(app_dir.join("config.toml"), b"[webui]\nhost = \"192.168.100.184\"\n").unwrap();
    desc.relaunch_args = vec!["--host".into(), "192.168.100.184".into()];
    assert_eq!(desc.variant(), AppUpdateVariant::WebUi);
    let desc_path = work_dir.join("update-descriptor.json");
    fs::write(&desc_path, serde_json::to_vec(&desc).unwrap()).unwrap();
    validate_portable_update_descriptor(&desc_path, &desc).unwrap();
    desc.validate_cached(&desc.current_exe).unwrap();

    let mut bad = desc.clone();
    bad.relaunch_args.push("--portable-update-ack=/tmp/evil".into());
    assert!(validate_portable_update_descriptor(&desc_path, &bad).is_err());

    replace_portable_update_files(&desc).unwrap();
    assert_eq!(fs::read(&desc.current_exe).unwrap(), b"new web binary");
    assert_eq!(fs::read(app_dir.join("config.toml")).unwrap(), b"[webui]\nhost = \"192.168.100.184\"\n");
    restore_portable_update_backup(&desc).unwrap();
    assert_eq!(fs::read(&desc.current_exe).unwrap(), b"old web binary");
    let _ = fs::remove_dir_all(&work_dir);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn webui_replacement_binary_probe_verifies_version_and_rejects_bad_binaries() {
    use std::os::unix::fs::PermissionsExt;
    let root = agent_test_home("webui-replacement-probe");
    let make = |name: &str, body: &str| {
        let p = root.join(name);
        fs::write(&p, body).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    };
    probe_webui_replacement_binary(&make("good", "#!/bin/sh\necho 'ecpa-web 1.2.3'\n"), "v1.2.3").unwrap();
    assert!(probe_webui_replacement_binary(&make("wrong", "#!/bin/sh\necho 'ecpa-web 1.2.2'\n"), "1.2.3").unwrap_err().contains("version mismatch"));
    let err = probe_webui_replacement_binary(&make("fail", "#!/bin/sh\necho 'missing libc' >&2\nexit 127\n"), "1.2.3").unwrap_err();
    assert!(err.contains("failed verification") && err.contains("missing libc"), "{err}");
    let err = probe_webui_replacement_binary_with_timeout(&make("hang", "#!/bin/sh\nexec /bin/sleep 30\n"), "1.2.3", Duration::from_millis(200)).unwrap_err();
    assert!(err.contains("timed out"), "{err}");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn webui_in_place_update_schedules_reexec_and_finalizes_cleanly() {
    let new_bin = b"#!/bin/sh\necho 'ecpa-web 1.2.3'\n";
    let (root, app_dir, work_dir, desc, host, res) = launch_webui_fixture("webui-inplace-finalize", new_bin).await;
    res.unwrap();
    assert_eq!(fs::read(&desc.current_exe).unwrap(), new_bin);
    assert!(desc.backup_exe.is_file() && desc.backup_manifest.is_file() && desc.backup_core_version.is_file() && desc.target_core_archive.is_file());
    let scheduled = host.take_scheduled();
    assert_eq!(scheduled.len(), 1);
    let desc_path = work_dir.join("update-descriptor.json");
    assert_eq!((&scheduled[0].executable, &scheduled[0].args), (&desc.current_exe, &desc.relaunch_args));
    assert_eq!(scheduled[0].env_set, vec![(ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.into(), path_to_string(&desc_path))]);
    assert_eq!(scheduled[0].rollback_descriptor, Some(desc_path.clone()));

    finalize_in_place_update_for_process_with_probe(&desc_path, std::process::id().wrapping_add(999), &desc.current_exe, "1.2.3", true, || Err("probe must not run for wrong PID".into())).unwrap();
    assert!(desc_path.is_file() && desc.backup_exe.is_file());
    let probe_err = finalize_in_place_update_for_process_with_probe(&desc_path, std::process::id(), &desc.current_exe, "1.2.3", true, || Err("core not ready".into())).unwrap_err();
    assert!(probe_err.contains("core not ready") && desc_path.is_file() && desc.backup_exe.is_file());

    finalize_in_place_update_for_process_with_probe(&desc_path, std::process::id(), &desc.current_exe, "1.2.3", true, || Ok((4242, 3))).unwrap();
    assert!(!desc.backup_exe.exists() && !desc.backup_manifest.exists() && !desc.backup_core_version.exists());
    assert!(!app_dir.join("cpa-core/CLIProxyAPI_7.2.100_linux_amd64.tar.gz").exists() && desc.target_core_archive.is_file() && !work_dir.exists());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn webui_in_place_update_rolls_back_from_new_and_pre_exec_states() {
    let (new_bin, old_bin) = (b"#!/bin/sh\necho 'ecpa-web 1.2.3'\n", b"#!/bin/sh\necho 'ecpa-web 1.2.2'\n");
    for (name, use_backup, version, reason) in [
        ("webui-inplace-rollback-new", false, "1.2.3", "startup failed"),
        ("webui-inplace-rollback-preexec", true, "1.2.2", "execve failed"),
    ] {
        let (root, _, work_dir, desc, _, res) = launch_webui_fixture(name, new_bin).await;
        res.unwrap();
        let desc_path = work_dir.join("update-descriptor.json");
        let exe = if use_backup { &desc.backup_exe } else { &desc.current_exe };
        let rb = rollback_in_place_update_for_process(&desc_path, std::process::id(), exe, version, reason).expect("rollback expected");
        assert_eq!((rb.executable, rb.args), (desc.current_exe.clone(), desc.relaunch_args));
        assert!(rb.env_set.is_empty() && rb.rollback_descriptor.is_none());
        assert_eq!(rb.env_remove, vec![ecpa_core::IN_PLACE_UPDATE_FINALIZE_ENV.to_string()]);
        assert_eq!(fs::read(&desc.current_exe).unwrap(), old_bin);
        assert!(!desc.target_core_archive.exists() && !work_dir.exists());
        assert!(rollback_in_place_update_for_process(&desc_path, std::process::id(), exe, version, "dup").is_none());
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn webui_in_place_update_probe_failure_leaves_live_files_untouched() {
    let (root, _, work_dir, desc, host, res) = launch_webui_fixture("webui-inplace-probe-fail", b"#!/bin/sh\necho 'ecpa-web 9.9.9'\n").await;
    assert!(res.unwrap_err().contains("version mismatch"));
    assert_eq!(fs::read(&desc.current_exe).unwrap(), b"#!/bin/sh\necho 'ecpa-web 1.2.2'\n");
    assert!(!desc.backup_exe.exists() && host.take_scheduled().is_empty());
    let _ = fs::remove_dir_all(&work_dir);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn trusted_release_redirects_allow_known_and_custom_mirrors_over_https_only() {
    let mirrors = vec!["https://mirror.example.com/prefix/".to_string()];
    for (url, ok) in [
        ("https://release-assets.githubusercontent.com/pkg.tar.gz", true),
        ("https://mirror.example.com/github.com/pkg.tar.gz", true),
        ("http://github.com/pkg.tar.gz", false),
        ("https://github.com:8443/pkg.tar.gz", false),
        ("https://user:pass@github.com/pkg.tar.gz", false),
        ("https://evil.example.net/pkg.tar.gz", false),
    ] {
        assert_eq!(is_trusted_release_redirect(&reqwest::Url::parse(url).unwrap(), &mirrors), ok, "{url}");
    }
}
