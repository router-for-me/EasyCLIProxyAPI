use super::*;
use zip::write::SimpleFileOptions;

#[test]
fn isolated_windows_copy_builds_end_to_end_with_synthetic_fixtures() {
    let root = ecpa_core::unique_test_temp_path("cpa-agy-builder-e2e");
    let source = root.join("mock-source");
    let cache = root.join("cache");
    let output = root.join("dist/Antigravity CPA");
    let bridge_cfg = root.join("bridge-config.json");
    let diag_dir = root.join("diagnostics");
    let profile_dir = root.join("profile");

    // 1. Build synthetic Antigravity source tree (NEVER touching real local Antigravity!)
    let app_src = root.join("app-src");
    js_patch::tests::write_synthetic_app_tree(&app_src, "2.41.1");
    fs::create_dir_all(source.join("resources/bin")).unwrap();
    fs::create_dir_all(source.join("resources/app.asar.unpacked")).unwrap();
    asar::pack_asar(&app_src, &source.join("resources/app.asar"), None).unwrap();
    fs::write(source.join("resources/bin/language_server.exe"), b"MOCK_LS").unwrap();

    fs::write(source.join("resources/bin/agy-desktop-helper.exe"), b"HELPER").unwrap();

    #[cfg(not(target_os = "macos"))]
    {
        let inspection = inspect_source(&source);
        assert!(inspection.supported_version && inspection.can_build);
        assert!(!inspection.hash_verified);
    }

    // 2. Build synthetic Electron 44.9.1 zip + SHASUMS256.txt
    fs::create_dir_all(&cache).unwrap();
    let archive_path = cache.join("electron-v44.9.1-win32-x64.zip");
    {
        let file = File::create(&archive_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.start_file("version", opts).unwrap();
        zip.write_all(b"v44.9.1\n").unwrap();
        zip.start_file("electron.exe", opts).unwrap();
        zip.write_all(b"MOCK_ELECTRON").unwrap();
        zip.finish().unwrap();
    }
    let archive_hash = sha256_file(&archive_path).unwrap();
    let checksums_path = cache.join(ELECTRON_CHECKSUMS_FILE);
    fs::write(
        &checksums_path,
        format!("{archive_hash} *electron-v44.9.1-win32-x64.zip\n"),
    )
    .unwrap();

    // 3. Build isolated copy
    let meta = build_isolated_windows_copy(&BuildIsolatedCopyArgs {
        source_dir: &source,
        electron_archive: &archive_path,
        electron_checksums: &checksums_path,
        output_dir: &output,
        bridge_config_path: &bridge_cfg,
        diagnostics_dir: &diag_dir,
        profile_dir: &profile_dir,
        skip_strict_source_hashes: false,
        skip_binary_patch: true,
        skip_codesign: false,
    })
    .unwrap();

    assert_eq!(meta.version, "2.41.1");
    assert!(output.join("Antigravity CPA.exe").is_file());
    assert!(output.join("resources/app.asar").is_file());
    assert_eq!(fs::read(output.join("resources/bin/agy-desktop-helper.exe")).unwrap(), b"HELPER");
    assert!(!output.join("resources/bin/agy-desktop-rtc.exe").exists());
    assert!(output.join(BUILD_METADATA_FILE).is_file());

    // Verify embedded bridge runtime and bridge-target.json are packed into output app.asar
    let bridge_target = asar::read_asar_file(
        &output.join("resources/app.asar"),
        "dist/ecpa-bridge/bridge-target.json",
    )
    .unwrap();
    let target_json: serde_json::Value = serde_json::from_slice(&bridge_target).unwrap();
    assert_eq!(
        target_json["bridgeConfigPath"].as_str().unwrap(),
        bridge_cfg.to_string_lossy()
    );
    assert_eq!(
        target_json["profileDir"].as_str().unwrap(),
        profile_dir.to_string_lossy()
    );

    // Verify source was NOT modified
    assert_eq!(
        fs::read(source.join("resources/bin/language_server.exe")).unwrap(),
        b"MOCK_LS"
    );

    // Verify safe removal works with marker, and refuses directories without marker
    let unsafe_dir = root.join("other-dir");
    fs::create_dir_all(&unsafe_dir).unwrap();
    assert!(remove_isolated_copy(&unsafe_dir).is_err());
    remove_isolated_copy(&output).unwrap();
    assert!(!output.exists());

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn zip_extraction_restores_symlinks_and_rejects_escaping_targets() {
    let root = ecpa_core::unique_test_temp_path("cpa-agy-zip-symlinks");
    fs::create_dir_all(&root).unwrap();
    let write_archive = |path: &Path, link_target: &str| {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.start_file("Electron.app/Contents/MacOS/Electron", opts)
            .unwrap();
        zip.write_all(b"MOCK_ELECTRON").unwrap();
        zip.add_symlink(
            "Electron.app/Contents/Frameworks/Dummy.framework/Versions/Current",
            link_target,
            opts,
        )
        .unwrap();
        zip.finish().unwrap();
    };

    let safe = root.join("safe.zip");
    write_archive(&safe, "A");
    extract_zip_safely(&safe, &root.join("safe")).unwrap();
    let link =
        root.join("safe/Electron.app/Contents/Frameworks/Dummy.framework/Versions/Current");
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("A"));

    let escaping = root.join("escaping.zip");
    write_archive(&escaping, "../../../../../../../../escape");
    assert!(extract_zip_safely(&escaping, &root.join("escaping")).is_err());

    // Each link target stays inside lexically, but the second one resolves through the
    // first one to an existing directory outside the extract root.
    let chained = root.join("chained.zip");
    fs::create_dir_all(root.join("sibling/outside")).unwrap();
    {
        let file = File::create(&chained).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.add_symlink("Electron.app/Contents/dir/up", "../..", opts)
            .unwrap();
        zip.add_symlink(
            "Electron.app/Contents/dir/through",
            "up/../../sibling/outside",
            opts,
        )
        .unwrap();
        zip.start_file("Electron.app/Contents/dir/through/escaped.txt", opts)
            .unwrap();
        zip.write_all(b"MOCK").unwrap();
        zip.finish().unwrap();
    }
    assert!(extract_zip_safely(&chained, &root.join("chained")).is_err());
    assert!(!root.join("sibling/outside/escaped.txt").exists());

    // Chained symlinks without any colliding file entry must also be rejected
    // regardless of archive entry order, and must not leave escaping links on disk.
    for (name, reverse_order) in [("chained-only-fwd", false), ("chained-only-rev", true)] {
        let archive = root.join(format!("{name}.zip"));
        {
            let file = File::create(&archive).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            if reverse_order {
                zip.add_symlink(
                    "Electron.app/Contents/dir/through",
                    "up/../../sibling/outside",
                    opts,
                )
                .unwrap();
                zip.add_symlink("Electron.app/Contents/dir/up", "../..", opts)
                    .unwrap();
            } else {
                zip.add_symlink("Electron.app/Contents/dir/up", "../..", opts)
                    .unwrap();
                zip.add_symlink(
                    "Electron.app/Contents/dir/through",
                    "up/../../sibling/outside",
                    opts,
                )
                .unwrap();
            }
            zip.finish().unwrap();
        }
        let dest = root.join(name);
        assert!(extract_zip_safely(&archive, &dest).is_err(), "{name}");
        assert!(
            fs::symlink_metadata(dest.join("Electron.app/Contents/dir/through")).is_err(),
            "{name} should not materialize escaping symlink"
        );
    }

    // Symlink loops must be rejected instead of looping forever.
    let loop_archive = root.join("loop.zip");
    {
        let file = File::create(&loop_archive).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.add_symlink("Electron.app/Contents/dir/a", "b", opts)
            .unwrap();
        zip.add_symlink("Electron.app/Contents/dir/b", "a", opts)
            .unwrap();
        zip.finish().unwrap();
    }
    assert!(extract_zip_safely(&loop_archive, &root.join("loop")).is_err());

    // Legitimate in-root chained framework symlinks (standard macOS Electron layout) remain allowed.
    let valid_chained = root.join("valid-chained.zip");
    {
        let file = File::create(&valid_chained).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.add_symlink(
            "Electron.app/Contents/Frameworks/Dummy.framework/Versions/Current",
            "A",
            opts,
        )
        .unwrap();
        zip.add_symlink(
            "Electron.app/Contents/Frameworks/Dummy.framework/Dummy",
            "Versions/Current/Dummy",
            opts,
        )
        .unwrap();
        zip.finish().unwrap();
    }
    let valid_dest = root.join("valid-chained");
    extract_zip_safely(&valid_chained, &valid_dest).unwrap();
    assert_eq!(
        fs::read_link(valid_dest.join("Electron.app/Contents/Frameworks/Dummy.framework/Dummy"))
            .unwrap(),
        Path::new("Versions/Current/Dummy")
    );

    let _ = fs::remove_dir_all(&root);
}

fn stock_electron_plist(electron_version: &str) -> Vec<u8> {
    let mut stock = plist::Dictionary::new();
    stock.insert(
        "CFBundleVersion".to_string(),
        plist::Value::from(electron_version),
    );
    stock.insert(
        "CFBundleExecutable".to_string(),
        plist::Value::from(STOCK_ELECTRON_EXECUTABLE),
    );
    stock.insert(
        "CFBundleIdentifier".to_string(),
        plist::Value::from("com.github.Electron"),
    );
    stock.insert(
        "CFBundleDisplayName".to_string(),
        plist::Value::from("Electron"),
    );
    stock.insert(
        "CFBundleIconFile".to_string(),
        plist::Value::from("electron.icns"),
    );
    let mut xml = Vec::new();
    plist::Value::Dictionary(stock)
        .to_writer_xml(&mut xml)
        .unwrap();
    xml
}

#[test]
fn macos_info_plist_rewrite_rebrands_bundle_and_tracks_app_asar_integrity() {
    let root = ecpa_core::unique_test_temp_path("cpa-agy-macos-plist");
    fs::create_dir_all(&root).unwrap();
    let plist_path = root.join("Info.plist");
    fs::write(&plist_path, stock_electron_plist(EXPECTED_ELECTRON_VERSION)).unwrap();

    rewrite_macos_info_plist(&plist_path, "abc123").unwrap();

    let info: plist::Value = plist::from_reader_xml(File::open(&plist_path).unwrap()).unwrap();
    let dictionary = info.as_dictionary().unwrap();
    let string = |key: &str| dictionary.get(key).and_then(plist::Value::as_string);
    assert_eq!(string("CFBundleIdentifier"), Some(MACOS_BUNDLE_IDENTIFIER));
    assert_eq!(string("CFBundleExecutable"), Some(DISPLAY_NAME));
    assert_eq!(string("CFBundleName"), Some(DISPLAY_NAME));
    assert_eq!(string("CFBundleDisplayName"), Some(DISPLAY_NAME));
    assert_eq!(string("CFBundleIconFile"), Some("electron.icns"));
    let integrity = dictionary
        .get("ElectronAsarIntegrity")
        .and_then(plist::Value::as_dictionary)
        .and_then(|archives| archives.get("Resources/app.asar"))
        .and_then(plist::Value::as_dictionary)
        .unwrap();
    assert_eq!(
        integrity.get("hash").and_then(plist::Value::as_string),
        Some("abc123")
    );
    let schemes = dictionary
        .get("CFBundleURLTypes")
        .and_then(plist::Value::as_array)
        .and_then(|types| types.first())
        .and_then(plist::Value::as_dictionary)
        .and_then(|url_type| url_type.get("CFBundleURLSchemes"))
        .and_then(plist::Value::as_array)
        .unwrap();
    assert_eq!(schemes[0].as_string(), Some(MACOS_URL_SCHEME));

    fs::write(&plist_path, stock_electron_plist("44.9.0")).unwrap();
    assert!(rewrite_macos_info_plist(&plist_path, "abc123").is_err());

    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "macos")]
#[test]
fn isolated_macos_copy_builds_end_to_end_with_synthetic_fixtures() {
    let root = ecpa_core::unique_test_temp_path("cpa-agy-builder-macos-e2e");
    fs::create_dir_all(&root).unwrap();
    let source = root.join("mock-source/Antigravity.app");
    let cache = root.join("cache");
    let output = root.join("dist/Antigravity CPA.app");
    let bridge_cfg = root.join("bridge-config.json");
    let diag_dir = root.join("diagnostics");
    let profile_dir = root.join("profile");

    let app_src = root.join("app-src");
    js_patch::tests::write_synthetic_app_tree(&app_src, "2.36.0");
    let source_resources = source.join("Contents/Resources");
    fs::create_dir_all(source_resources.join("bin")).unwrap();
    asar::pack_asar(&app_src, &source_resources.join("app.asar"), None).unwrap();
    fs::write(source_resources.join("bin/language_server"), b"MOCK_LS").unwrap();

    fs::create_dir_all(&cache).unwrap();
    let archive_path = cache.join(ELECTRON_ARCHIVE_NAME);
    {
        let file = File::create(&archive_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.start_file("Electron.app/Contents/Info.plist", opts)
            .unwrap();
        zip.write_all(&stock_electron_plist(EXPECTED_ELECTRON_VERSION))
            .unwrap();
        zip.start_file("Electron.app/Contents/MacOS/Electron", opts)
            .unwrap();
        zip.write_all(b"MOCK_ELECTRON").unwrap();
        zip.start_file("Electron.app/Contents/Resources/default_app.asar", opts)
            .unwrap();
        zip.write_all(b"MOCK_DEFAULT_APP").unwrap();
        zip.add_symlink(
            "Electron.app/Contents/Frameworks/Dummy.framework/Versions/Current",
            "A",
            opts,
        )
        .unwrap();
        zip.finish().unwrap();
    }
    let archive_hash = sha256_file(&archive_path).unwrap();
    let checksums_path = cache.join(ELECTRON_CHECKSUMS_FILE);
    fs::write(
        &checksums_path,
        format!("{archive_hash} *{ELECTRON_ARCHIVE_NAME}\n"),
    )
    .unwrap();

    let metadata = build_isolated_macos_copy(&BuildIsolatedCopyArgs {
        source_dir: &source,
        electron_archive: &archive_path,
        electron_checksums: &checksums_path,
        output_dir: &output,
        bridge_config_path: &bridge_cfg,
        diagnostics_dir: &diag_dir,
        profile_dir: &profile_dir,
        skip_strict_source_hashes: false,
        skip_binary_patch: true,
        skip_codesign: true,
    })
    .unwrap();

    assert_eq!(metadata.version, "2.36.0");
    let contents = output.join("Contents");
    assert_eq!(
        fs::read(contents.join("MacOS").join(DISPLAY_NAME)).unwrap(),
        b"MOCK_ELECTRON"
    );
    assert!(!contents
        .join("MacOS")
        .join(STOCK_ELECTRON_EXECUTABLE)
        .exists());
    assert!(!contents.join("Resources/default_app.asar").exists());
    assert_eq!(
        fs::read(contents.join("Resources/bin/language_server")).unwrap(),
        b"MOCK_LS"
    );
    assert!(
        fs::symlink_metadata(contents.join("Frameworks/Dummy.framework/Versions/Current"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let app_asar = contents.join("Resources/app.asar");
    let bridge_target =
        asar::read_asar_file(&app_asar, "dist/ecpa-bridge/bridge-target.json").unwrap();
    let target_json: serde_json::Value = serde_json::from_slice(&bridge_target).unwrap();
    assert_eq!(
        target_json["profileDir"].as_str().unwrap(),
        profile_dir.to_string_lossy()
    );
    let info: plist::Value =
        plist::from_reader_xml(File::open(contents.join("Info.plist")).unwrap()).unwrap();
    assert_eq!(
        info.as_dictionary()
            .unwrap()
            .get("ElectronAsarIntegrity")
            .and_then(plist::Value::as_dictionary)
            .and_then(|archives| archives.get("Resources/app.asar"))
            .and_then(plist::Value::as_dictionary)
            .and_then(|integrity| integrity.get("hash"))
            .and_then(plist::Value::as_string),
        Some(asar::header_sha256(&app_asar).unwrap().as_str())
    );

    let status = inspect_built_copy(&output);
    assert!(status.built);
    assert!(!output.join(BUILD_METADATA_FILE).exists());
    assert_eq!(
        status.executable_path,
        contents.join("MacOS").join(DISPLAY_NAME).to_string_lossy()
    );
    assert_eq!(
        fs::read(source_resources.join("bin/language_server")).unwrap(),
        b"MOCK_LS"
    );

    remove_isolated_copy(&output).unwrap();
    assert!(!output.exists());

    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn real_macos_copy_build_from_environment() {
    let read = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let (
        Some(source_dir),
        Some(electron_archive),
        Some(electron_checksums),
        Some(output_dir),
        Some(bridge_config_path),
        Some(diagnostics_dir),
        Some(profile_dir),
    ) = (
        read("ECPA_AGY_BUILD_SOURCE_DIR"),
        read("ECPA_AGY_BUILD_ELECTRON_ARCHIVE"),
        read("ECPA_AGY_BUILD_ELECTRON_CHECKSUMS"),
        read("ECPA_AGY_BUILD_OUTPUT_DIR"),
        read("ECPA_AGY_BUILD_BRIDGE_CONFIG"),
        read("ECPA_AGY_BUILD_DIAGNOSTICS_DIR"),
        read("ECPA_AGY_BUILD_PROFILE_DIR"),
    )
    else {
        eprintln!("skipped: set the ECPA_AGY_BUILD_* variables to build from a real source");
        return;
    };

    let metadata = build_isolated_macos_copy(&BuildIsolatedCopyArgs {
        source_dir: &source_dir,
        electron_archive: &electron_archive,
        electron_checksums: &electron_checksums,
        output_dir: &output_dir,
        bridge_config_path: &bridge_config_path,
        diagnostics_dir: &diagnostics_dir,
        profile_dir: &profile_dir,
        skip_strict_source_hashes: false,
        skip_binary_patch: false,
        skip_codesign: false,
    })
    .unwrap();
    eprintln!("{metadata:?}");
    assert!(inspect_built_copy(&output_dir).built);
    run_codesign(&[
        "--verify".as_ref(),
        "--deep".as_ref(),
        "--strict".as_ref(),
        output_dir.as_os_str(),
    ])
    .unwrap();
}

#[cfg(unix)]
#[test]
fn copy_tree_preserves_files_and_symlinks() {
    let root = ecpa_core::unique_test_temp_path("cpa-agy-copy-tree");
    let src = root.join("src");
    let dst = root.join("dst");
    fs::create_dir_all(src.join("nested")).unwrap();
    fs::write(src.join("nested/file.bin"), b"DATA").unwrap();
    symlink("nested/file.bin", src.join("link.bin")).unwrap();

    copy_tree(&src, &dst).unwrap();

    assert_eq!(fs::read(dst.join("nested/file.bin")).unwrap(), b"DATA");
    let link = dst.join("link.bin");
    assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), Path::new("nested/file.bin"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn macos_builder_rejects_below_minimum_version_before_extracting_electron() {
    let root = ecpa_core::unique_test_temp_path("cpa-agy-macos-unsupported-ver");
    let source = root.join("Antigravity.app");
    let cache = root.join("cache");
    let output = root.join("dist/Antigravity CPA.app");
    let app_src = root.join("app-src");
    js_patch::tests::write_synthetic_app_tree(&app_src, "2.35.0");
    let source_resources = source.join("Contents/Resources");
    fs::create_dir_all(source_resources.join("bin")).unwrap();
    asar::pack_asar(&app_src, &source_resources.join("app.asar"), None).unwrap();
    fs::write(source_resources.join("bin/language_server"), b"MOCK_LS").unwrap();

    fs::create_dir_all(&cache).unwrap();
    let archive_path = cache.join(ELECTRON_ARCHIVE_NAME);
    fs::write(&archive_path, b"NOT_A_ZIP").unwrap();
    let archive_hash = sha256_file(&archive_path).unwrap();
    let checksums_path = cache.join(ELECTRON_CHECKSUMS_FILE);
    fs::write(
        &checksums_path,
        format!("{archive_hash} *{ELECTRON_ARCHIVE_NAME}\n"),
    )
    .unwrap();

    let err = build_isolated_macos_copy(&BuildIsolatedCopyArgs {
        source_dir: &source,
        electron_archive: &archive_path,
        electron_checksums: &checksums_path,
        output_dir: &output,
        bridge_config_path: &root.join("bridge-config.json"),
        diagnostics_dir: &root.join("diagnostics"),
        profile_dir: &root.join("profile"),
        skip_strict_source_hashes: false,
        skip_binary_patch: false,
        skip_codesign: true,
    })
    .unwrap_err();
    assert!(err.contains("below the minimum version"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn version_floor_allows_unlisted_releases_and_keeps_architecture_minimums() {
    let standard = binary_patch::SUPPORTED_VERSIONS;
    let intel = binary_patch::SUPPORTED_MACOS_X64_VERSIONS;
    for invalid in ["", "2.9.9", "2.35.0", "2.35.1-beta.1", "2.40.invalid"] {
        assert!(candidate_layout(invalid, standard).is_err());
    }
    assert_eq!(candidate_layout("2.35.1", standard).unwrap(), "2.35.1");
    assert!(candidate_layout("2.35.9", intel).is_err());
    assert_eq!(candidate_layout("2.36.0", intel).unwrap(), "2.36.0");
    assert_eq!(candidate_layout("2.36.5", intel).unwrap(), "2.36.0");
    assert_eq!(candidate_layout("2.41.1", standard).unwrap(), "2.41.1");
    assert_eq!(candidate_layout("2.41.1", intel).unwrap(), "2.39.0");
    for version in ["2.40.1", "2.100.0", "3.0.0"] {
        assert!(candidate_layout(version, standard).is_ok());
        assert!(candidate_layout(version, intel).is_ok());
    }
}

#[test]
fn windows_unlisted_release_still_checks_source_files() {
    let root = ecpa_core::unique_test_temp_path("agy-source-check");
    let resources = root.join("resources");
    fs::create_dir_all(resources.join("bin")).unwrap();
    fs::create_dir_all(resources.join("app.asar.unpacked")).unwrap();
    fs::write(resources.join("app.asar"), b"mock").unwrap();
    fs::write(resources.join("bin/language_server.exe"), b"mock").unwrap();
    assert!(!verify_windows_source(&root, "2.40.1").unwrap());
    assert!(verify_windows_source(&root, "2.39.0").is_err());
    fs::write(resources.join("bin/agy-desktop-helper.exe"), b"mock").unwrap();
    fs::write(resources.join("bin/agy-desktop-rtc.exe"), b"mock").unwrap();
    assert!(!verify_windows_source(&root, "2.41.1").unwrap());
    assert!(verify_windows_source(&root, "2.39.1").is_err());
    for name in ["extra.exe", "agy-desktop-helper.ps1", "agy-desktop-other.exe"] {
        let path = resources.join("bin").join(name);
        fs::write(&path, b"mock").unwrap();
        let error = verify_windows_source(&root, "2.41.1").unwrap_err();
        assert!(error.contains(name) && !error.contains("language_server.exe"));
        fs::remove_file(path).unwrap();
    }
    fs::remove_file(resources.join("bin/language_server.exe")).unwrap();
    assert!(verify_windows_source(&root, "2.41.1").is_err());
    fs::remove_dir_all(root).unwrap();
}
