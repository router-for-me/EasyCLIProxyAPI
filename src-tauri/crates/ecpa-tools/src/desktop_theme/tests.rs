use super::*;

#[test]
fn theme_selection_preserves_ids_and_rejects_invalid_records() {
    let directory = std::env::temp_dir().join(format!(
        "ezcpa-theme-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("theme-selection.json");
    assert_eq!(read_selection(&path).unwrap(), None);
    for id in ["light", "dark", "system", "theme1-dark", "removed-theme"] {
        let selection = ThemeSelection {
            version: 1,
            selected_id: id.to_string(),
            last_light_id: None,
            last_dark_id: None,
        };
        write_selection(&path, &selection).unwrap();
        assert_eq!(read_selection(&path).unwrap(), Some(selection));
    }
    for data in [
        r#""dark""#,
        r#"{"version":2,"selectedId":"light"}"#,
        r#"{"version":1,"selectedId":"../bad"}"#,
        r#"{"version":1,"selectedId":"system","lastLightId":"../bad"}"#,
        r#"{"version":1,"selectedId":"system","lastDarkId":"system"}"#,
        "{",
    ] {
        std::fs::write(&path, data).unwrap();
        assert!(read_selection(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), data);
    }
    let invalid = ThemeSelection {
        version: 1,
        selected_id: String::new(),
        last_light_id: None,
        last_dark_id: None,
    };
    assert!(write_selection(&path, &invalid).is_err());
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn theme_selection_round_trips_history_and_accepts_missing_history() {
    for data in [
        r#"{"version":1,"selectedId":"rose-paper-light"}"#,
        r#"{"version":1,"selectedId":"system","lastLightId":"rose-paper-light"}"#,
        r#"{"version":1,"selectedId":"system","lastLightId":"rose-paper-light","lastDarkId":"pine-dark"}"#,
        r#"{"version":1,"selectedId":"system","lastDarkId":"removed-theme"}"#,
    ] {
        let selection: ThemeSelection = serde_json::from_str(data).unwrap();
        selection.validate().unwrap();
        let restored: ThemeSelection =
            serde_json::from_slice(&serde_json::to_vec(&selection).unwrap()).unwrap();
        assert_eq!(restored, selection);
    }
    for (light, dark) in [("system", "dark"), ("light", "../bad"), ("", "dark")] {
        let invalid = ThemeSelection {
            version: 1,
            selected_id: "system".to_string(),
            last_light_id: Some(light.to_string()),
            last_dark_id: Some(dark.to_string()),
        };
        assert!(invalid.validate().is_err());
    }
}

#[test]
fn migrates_the_previous_theme_preference_until_a_selection_is_saved() {
    let directory = std::env::temp_dir().join(format!(
        "ezcpa-theme-legacy-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let legacy = directory.join("theme-preference.json");
    assert_eq!(load_selection(&directory).unwrap(), None);
    for preference in ["light", "dark", "system"] {
        std::fs::write(&legacy, format!("\"{preference}\"")).unwrap();
        assert_eq!(
            load_selection(&directory).unwrap(),
            Some(ThemeSelection {
                version: 1,
                selected_id: preference.to_string(),
                last_light_id: None,
                last_dark_id: None,
            })
        );
    }
    for data in ["\"sepia\"", "{"] {
        std::fs::write(&legacy, data).unwrap();
        assert_eq!(load_selection(&directory).unwrap(), None);
    }
    std::fs::write(&legacy, b"\"dark\"").unwrap();
    let selection = ThemeSelection {
        version: 1,
        selected_id: "sakura-light".to_string(),
        last_light_id: None,
        last_dark_id: Some("graphite-dark".to_string()),
    };
    write_selection(&directory.join("theme-selection.json"), &selection).unwrap();
    assert_eq!(load_selection(&directory).unwrap(), Some(selection));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn lists_theme_folders_sorted_with_limits() {
    let directory = std::env::temp_dir().join(format!(
        "ezcpa-custom-themes-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    assert_eq!(
        list_theme_files(&directory).unwrap(),
        CustomThemeList::default()
    );
    std::fs::create_dir_all(directory.join("b")).unwrap();
    std::fs::write(directory.join("b/theme.json"), "{\"id\":\"b\"}").unwrap();
    std::fs::create_dir_all(directory.join("A")).unwrap();
    std::fs::write(directory.join("A/theme.json"), "{}").unwrap();
    std::fs::create_dir_all(directory.join("empty")).unwrap();
    std::fs::create_dir_all(directory.join("nested/themes")).unwrap();
    std::fs::write(directory.join("nested/themes/theme.json"), "{}").unwrap();
    std::fs::write(directory.join("stray.json"), "{}").unwrap();
    std::fs::write(directory.join("b/notes.txt"), "ignored").unwrap();
    std::fs::create_dir_all(directory.join("c-large")).unwrap();
    std::fs::write(
        directory.join("c-large/theme.json"),
        vec![b' '; CUSTOM_THEME_MAX_BYTES as usize + 1],
    )
    .unwrap();
    std::fs::create_dir_all(directory.join("d-binary")).unwrap();
    std::fs::write(directory.join("d-binary/theme.json"), [0xff, 0xfe]).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(directory.join("b"), directory.join("link-folder")).unwrap();
        std::fs::create_dir_all(directory.join("link-file")).unwrap();
        std::os::unix::fs::symlink(
            directory.join("b/theme.json"),
            directory.join("link-file/theme.json"),
        )
        .unwrap();
    }
    let list = list_theme_files(&directory).unwrap();
    assert_eq!(list.omitted, 0);
    assert_eq!(
        list.files,
        vec![
            CustomThemeFile {
                folder: "A".to_string(),
                content: Some("{}".to_string()),
                backdrop_image: None,
            },
            CustomThemeFile {
                folder: "b".to_string(),
                content: Some("{\"id\":\"b\"}".to_string()),
                backdrop_image: None,
            },
            CustomThemeFile {
                folder: "c-large".to_string(),
                content: None,
                backdrop_image: None,
            },
            CustomThemeFile {
                folder: "d-binary".to_string(),
                content: None,
                backdrop_image: None,
            },
        ]
    );
    std::fs::remove_dir_all(&directory).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    for index in (0..CUSTOM_THEME_LIMIT + 2).rev() {
        let folder = directory.join(format!("theme-{index:03}"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("theme.json"), "{}").unwrap();
    }
    let first = directory.join("0-first");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::write(first.join("theme.json"), "{}").unwrap();
    std::fs::write(directory.join("notes.txt"), "ignored").unwrap();
    let list = list_theme_files(&directory).unwrap();
    let mut expected = vec!["0-first".to_string()];
    expected.extend((0..CUSTOM_THEME_LIMIT - 1).map(|index| format!("theme-{index:03}")));
    assert_eq!(list.omitted, 3);
    assert_eq!(
        list.files
            .iter()
            .map(|file| file.folder.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(list.files.iter().all(|file| file.content.is_some()));
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn custom_theme_backdrops_load_supported_images_and_preserve_invalid_themes() {
    use base64::Engine;

    let directory = std::env::temp_dir().join(format!(
        "ezcpa-theme-images-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let folder = directory.join("mountain");
    std::fs::create_dir_all(folder.join("assets")).unwrap();
    let theme =
        |asset: &str| serde_json::json!({ "assets": { "backdropImage": asset } }).to_string();
    for (name, bytes, mime) in [
        ("snow.png", b"\x89PNG\r\n\x1a\n".as_slice(), "image/png"),
        ("snow.jpg", &[0xff, 0xd8, 0xff], "image/jpeg"),
        ("snow.jpeg", &[0xff, 0xd8, 0xff], "image/jpeg"),
        ("snow.webp", b"RIFF\x04\0\0\0WEBP", "image/webp"),
        ("snow.avif", b"\0\0\0\x10ftypavif\0\0\0\0", "image/avif"),
    ] {
        std::fs::write(folder.join("assets").join(name), bytes).unwrap();
        let content = theme(&format!("assets/{name}"));
        std::fs::write(folder.join("theme.json"), &content).unwrap();
        let list = list_theme_files(&directory).unwrap();
        assert_eq!(list.files.len(), 1);
        assert_eq!(list.files[0].content.as_deref(), Some(content.as_str()));
        assert_eq!(
            list.files[0].backdrop_image,
            Some(format!(
                "data:{mime};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ))
        );
        assert!(serde_json::to_value(&list.files[0]).unwrap()["backdropImage"].is_string());
    }
    std::fs::write(folder.join("assets/invalid.png"), "not an image").unwrap();
    std::fs::write(folder.join("assets/wrong.jpg"), b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(folder.join("assets/snow.svg"), "<svg/>").unwrap();
    std::fs::write(directory.join("outside.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    let oversized = std::fs::File::create(folder.join("assets/large.png")).unwrap();
    oversized.set_len(CUSTOM_THEME_IMAGE_MAX_BYTES + 1).unwrap();
    for asset in [
        "assets/missing.png",
        "assets/invalid.png",
        "assets/wrong.jpg",
        "assets/snow.svg",
        "assets/large.png",
        "../outside.png",
        "assets/../../outside.png",
        "assets\\snow.png",
        "/outside.png",
        "C:/outside.png",
        "",
    ] {
        let content = theme(asset);
        std::fs::write(folder.join("theme.json"), &content).unwrap();
        let list = list_theme_files(&directory).unwrap();
        assert_eq!(list.files.len(), 1);
        assert_eq!(list.files[0].content.as_deref(), Some(content.as_str()));
        assert_eq!(list.files[0].backdrop_image, None, "{asset}");
        assert!(serde_json::to_value(&list.files[0])
            .unwrap()
            .get("backdropImage")
            .is_none());
    }
    for content in ["{", "{}", r#"{"assets":{"backdropImage":1}}"#] {
        assert_eq!(read_backdrop_image(&folder, content), None);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            directory.join("outside.png"),
            folder.join("assets/link.png"),
        )
        .unwrap();
        std::os::unix::fs::symlink(folder.join("assets"), folder.join("linked")).unwrap();
        for asset in ["assets/link.png", "linked/snow.png"] {
            assert_eq!(read_backdrop_image(&folder, &theme(asset)), None);
        }
    }
    std::fs::remove_dir_all(directory).unwrap();
}

fn write_test_zip(path: &std::path::Path, entries: &[(&str, &[u8], Option<u32>)]) {
    use std::io::Write;
    let file = std::fs::File::create(path).unwrap();
    let mut archive = zip::ZipWriter::new(file);
    for (name, bytes, mode) in entries {
        let mut options = zip::write::SimpleFileOptions::default();
        if let Some(unix_mode) = mode {
            options = options.unix_permissions(*unix_mode);
        }
        if name.ends_with('/') {
            archive.add_directory(*name, options).unwrap();
        } else {
            archive.start_file(*name, options).unwrap();
            archive.write_all(bytes).unwrap();
        }
    }
    archive.finish().unwrap();
}

fn sample_theme_json(id: &str, name: &str) -> String {
    serde_json::json!({
        "schemaVersion": 1,
        "id": id,
        "name": name,
        "appearance": "dark",
        "windowBackground": "#0E1A1F",
        "assets": { "backdropImage": "assets/bg.png" },
        "tokens": { "accent": "#6FD3C1" }
    })
    .to_string()
}

#[test]
fn imports_theme_from_folder_and_handles_reimport_and_self_import() {
    let root = std::env::temp_dir().join(format!(
        "ezcpa-theme-import-dir-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let themes_dir = root.join("themes");
    let source = root.join("custom-folder");
    std::fs::create_dir_all(source.join("assets")).unwrap();
    std::fs::write(source.join("theme.json"), sample_theme_json("ocean-dark", "Ocean")).unwrap();
    std::fs::write(source.join("assets/bg.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(source.join(".DS_Store"), b"junk").unwrap();

    let result = import_theme_from_path(&source, &themes_dir, false).unwrap();
    assert_eq!(result.imported_ids, vec!["ocean-dark"]);
    assert!(result.existing_ids.is_empty());
    assert!(!themes_dir.join("ocean-dark/.DS_Store").exists());
    let list = list_theme_files(&themes_dir).unwrap();
    assert_eq!(list.files.len(), 1);
    assert_eq!(list.files[0].folder, "ocean-dark");
    assert!(list.files[0].backdrop_image.is_some());

    std::fs::write(source.join("theme.json"), sample_theme_json("ocean-dark", "Ocean v2")).unwrap();
    let needs_confirm = import_theme_from_path(&source, &themes_dir, false).unwrap();
    assert!(needs_confirm.imported_ids.is_empty());
    assert_eq!(needs_confirm.existing_ids, vec!["ocean-dark"]);
    assert!(!std::fs::read_to_string(themes_dir.join("ocean-dark/theme.json"))
        .unwrap()
        .contains("Ocean v2"));

    let updated = import_theme_from_path(&source, &themes_dir, true).unwrap();
    assert_eq!(updated.imported_ids, vec!["ocean-dark"]);
    assert!(updated.existing_ids.is_empty());
    assert!(std::fs::read_to_string(themes_dir.join("ocean-dark/theme.json"))
        .unwrap()
        .contains("Ocean v2"));

    std::fs::write(
        source.join("theme.json"),
        r##"{"schemaVersion":1,"id":"ocean-dark","name":{"en":42},"appearance":"dark","windowBackground":"#0E1A1F","tokens":{}}"##,
    )
    .unwrap();
    assert_eq!(
        import_theme_from_path(&source, &themes_dir, true).unwrap_err(),
        "invalid-theme"
    );
    assert!(std::fs::read_to_string(themes_dir.join("ocean-dark/theme.json"))
        .unwrap()
        .contains("Ocean v2"));

    let same = import_theme_from_path(&themes_dir.join("ocean-dark"), &themes_dir, false).unwrap();
    assert_eq!(same.imported_ids, vec!["ocean-dark"]);
    assert!(same.existing_ids.is_empty());
    assert!(themes_dir.join("ocean-dark/theme.json").exists());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn imports_theme_from_zip_variants_and_rejects_invalid_or_unsafe_sources() {
    let root = std::env::temp_dir().join(format!(
        "ezcpa-theme-import-zip-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let themes_dir = root.join("themes");
    std::fs::create_dir_all(&root).unwrap();

    let wrapped_zip = root.join("wrapped.zip");
    write_test_zip(
        &wrapped_zip,
        &[
            ("__MACOSX/._my-theme", b"meta", None),
            ("my-theme/theme.json", sample_theme_json("forest-dark", "Forest").as_bytes(), None),
            ("my-theme/assets/bg.png", b"\x89PNG\r\n\x1a\n", None),
            ("my-theme/.DS_Store", b"junk", None),
        ],
    );
    let result = import_theme_from_path(&wrapped_zip, &themes_dir, false).unwrap();
    assert_eq!(result.imported_ids, vec!["forest-dark"]);
    assert!(themes_dir.join("forest-dark/assets/bg.png").exists());
    assert!(!themes_dir.join("forest-dark/.DS_Store").exists());

    let flat_zip = root.join("flat.zip");
    write_test_zip(
        &flat_zip,
        &[("theme.json", sample_theme_json("amber-light", "Amber").as_bytes(), None)],
    );
    let result = import_theme_from_path(&flat_zip, &themes_dir, false).unwrap();
    assert_eq!(result.imported_ids, vec!["amber-light"]);

    let multi_zip = root.join("pack.zip");
    write_test_zip(
        &multi_zip,
        &[
            ("a/theme.json", sample_theme_json("pack-one", "One").as_bytes(), None),
            ("b/theme.json", sample_theme_json("pack-two", "Two").as_bytes(), None),
        ],
    );
    let result = import_theme_from_path(&multi_zip, &themes_dir, false).unwrap();
    assert_eq!(result.imported_ids, vec!["pack-one", "pack-two"]);

    assert_eq!(
        import_theme_from_path(&root.join("missing.zip"), &themes_dir, false).unwrap_err(),
        "not-found"
    );

    let txt = root.join("theme.txt");
    std::fs::write(&txt, "plain").unwrap();
    assert_eq!(
        import_theme_from_path(&txt, &themes_dir, false).unwrap_err(),
        "unsupported-format"
    );

    let empty_zip = root.join("empty.zip");
    write_test_zip(&empty_zip, &[("readme.txt", b"hello", None)]);
    assert_eq!(
        import_theme_from_path(&empty_zip, &themes_dir, false).unwrap_err(),
        "no-theme-found"
    );

    let invalid_zip = root.join("invalid.zip");
    write_test_zip(&invalid_zip, &[("theme.json", br#"{"id":"Bad_ID"}"#, None)]);
    assert_eq!(
        import_theme_from_path(&invalid_zip, &themes_dir, false).unwrap_err(),
        "invalid-theme"
    );

    let builtin_zip = root.join("builtin.zip");
    write_test_zip(
        &builtin_zip,
        &[("theme.json", sample_theme_json("dark", "Dark").as_bytes(), None)],
    );
    assert_eq!(
        import_theme_from_path(&builtin_zip, &themes_dir, false).unwrap_err(),
        "duplicate-id"
    );

    let bad_bg_zip = root.join("bad-bg.zip");
    write_test_zip(
        &bad_bg_zip,
        &[(
            "theme.json",
            br#"{"schemaVersion":1,"id":"bad-bg","name":"Bad","appearance":"dark","windowBackground":"red","tokens":{}}"#,
            None,
        )],
    );
    assert_eq!(
        import_theme_from_path(&bad_bg_zip, &themes_dir, false).unwrap_err(),
        "invalid-theme"
    );

    let traversal_zip = root.join("traversal.zip");
    write_test_zip(&traversal_zip, &[("../escape.txt", b"bad", None)]);
    assert_eq!(
        import_theme_from_path(&traversal_zip, &themes_dir, false).unwrap_err(),
        "unsafe-archive"
    );

    let symlink_zip = root.join("symlink.zip");
    {
        let file = std::fs::File::create(&symlink_zip).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        archive
            .add_symlink(
                "link",
                "/etc/passwd",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive.finish().unwrap();
    }
    assert_eq!(
        import_theme_from_path(&symlink_zip, &themes_dir, false).unwrap_err(),
        "unsafe-archive"
    );

    let staging_leftovers: Vec<_> = std::fs::read_dir(&themes_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".import-"))
        .collect();
    assert!(staging_leftovers.is_empty());

    std::fs::remove_dir_all(root).unwrap();
}
