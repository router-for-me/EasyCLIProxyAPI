#[cfg(target_os = "windows")]
use super::support::*;
use super::*;

#[test]
fn app_locale_normalization_has_a_stable_english_fallback() {
    for (input, expected) in [
        ("en", "en"), ("en-US", "en"), ("ja-JP", "ja"), ("ru-RU", "ru"),
        ("tr", "tr"), ("tr-TR", "tr"), (" TR_tr ", "tr"), ("true", "en"),
        ("pt", "pt-BR"), (" PT_br ", "pt-BR"), ("pt-PT", "en"),
        ("zh-TW", "zh-TW"), ("zh-Hant-HK", "zh-TW"), ("unsupported", "en"),
    ] {
        assert_eq!(normalize_app_locale(input), expected, "{input}");
    }
    assert_eq!(GuiConfigFile::default().locale, "en");
}

#[cfg(target_os = "windows")]
#[test]
fn codex_owl_version_uses_app_metadata_not_package_or_runtime_version() {
    for content in [
        "\u{feff}[Owl]\r\nUserDataDirectoryName=Codex\r\nAppVersion=26.901.51231\r\n",
        "[owl]\n AppVersion = 26.901.51231 \n",
    ] {
        assert_eq!(parse_codex_owl_app_version(content).as_deref(), Some("26.901.51231"));
    }
    for content in [
        "AppVersion=26.901.51231", "[Other]\nAppVersion=26.901.51231",
        "[Owl]\n[Other]\nAppVersion=26.901.51231", "[Owl]\nAppVersion=unknown",
        "[Owl]\nAppVersion=", "[Owl]\nAppVersion=1.2.3\0invalid",
    ] {
        assert!(parse_codex_owl_app_version(content).is_none(), "{content:?}");
    }
}

#[cfg(target_os = "windows")]
#[test]
fn codex_desktop_version_prefers_owl_then_asar_without_launching_the_app() {
    let home = TestHome::new("codex-desktop-version");
    let executable = home.write("ChatGPT.exe", b"not an executable");
    let package = br#"{"name":"openai-codex-electron","version":"26.901.51231"}"#;
    let mut data = b"other archive data".to_vec();
    let offset = data.len().to_string();
    data.extend_from_slice(package);
    let asar = home.write("resources/app.asar", test_asar_bytes(&data, &offset, package.len() as u64));
    assert_eq!(read_codex_asar_version(&asar).as_deref(), Some("26.901.51231"));
    assert_eq!(read_windows_codex_desktop_version(&executable).as_deref(), Some("26.901.51231"));

    for (ini, expected) in [
        ("[Owl]\nAppVersion=26.902.12345\n", Some("26.902.12345")),
        ("[Owl]\nAppVersion=unknown\n", Some("26.901.51231")),
    ] {
        home.write("resources/owl-app.ini", ini);
        assert_eq!(read_windows_codex_desktop_version(&executable).as_deref(), expected);
    }
    fs::write(&asar, b"broken archive").unwrap();
    assert!(read_windows_codex_desktop_version(&executable).is_none());
    fs::remove_file(&asar).unwrap();
    assert!(read_windows_codex_desktop_version(&executable).is_none());
}

#[cfg(target_os = "windows")]
#[test]
fn codex_asar_version_rejects_invalid_sizes_offsets_and_metadata() {
    let home = TestHome::new("codex-invalid-asar-version");
    let asar = home.join("app.asar");
    let package = br#"{"version":"26.901.51231"}"#;
    let valid = test_asar_bytes(package, "0", package.len() as u64);
    let (mut oversized_header, mut oversized_json) = (valid.clone(), valid.clone());
    oversized_header[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    oversized_json[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    for archive in [
        Vec::new(),
        valid[..15].to_vec(),
        valid[..valid.len() - 1].to_vec(),
        oversized_header,
        oversized_json,
        test_asar_bytes(package, "18446744073709551615", package.len() as u64),
        test_asar_bytes(package, "-1", package.len() as u64),
        test_asar_bytes(package, "0", 1024 * 1024 + 1),
        test_asar_bytes(b"{}", "0", 2),
        test_asar_bytes(b"invalid", "0", 7),
    ] {
        fs::write(&asar, archive).unwrap();
        assert!(read_codex_asar_version(&asar).is_none());
    }
}

#[cfg(target_os = "windows")]
#[test]
fn codex_store_version_resolves_only_the_selected_family_and_application() {
    let home = TestHome::new("codex-store-version-target");
    let executable = home.write("ChatGPT.exe", b"test");
    home.write(
        "AppxManifest.xml",
        r#"<Package><Applications><Application Id="Other" Executable="wrong.exe" /><Application Id="App" Executable="ChatGPT.exe" /></Applications></Package>"#,
    );
    let package = WindowsAppxPackage {
        full_name: "OpenAI.Codex_26.901.6511.0_x64__publisher".into(),
        family_name: "OpenAI.Codex_publisher".into(),
        version: "26.901.6511.0".into(),
        install_location: home.path().to_path_buf(),
    };
    assert_eq!(windows_appx_executable(&package, Some("App")).as_deref(), Some(executable.as_path()));
    assert!(windows_appx_executable(&package, Some("Missing")).is_none());
    assert_eq!(windows_appx_app_id(&package).as_deref(), Some("OpenAI.Codex_publisher!Other"));
    for (input, expected) in [
        ("invalid", None), ("!App", None), ("OpenAI.Codex_publisher!", None),
        ("OpenAI.Codex_o'brien!App", Some(("OpenAI.Codex_o'brien", "App"))),
    ] {
        assert_eq!(windows_codex_store_app_id_parts(input), expected, "{input}");
    }
}
