use super::*;
use crate::test_support::TempDir;

fn selection(selected: &str, light: Option<&str>, dark: Option<&str>) -> ThemeSelection {
    ThemeSelection {
        version: 1,
        selected_id: selected.to_string(),
        last_light_id: light.map(str::to_string),
        last_dark_id: dark.map(str::to_string),
    }
}

fn write_test_zip(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
    use std::io::Write;
    let mut archive = zip::ZipWriter::new(fs::File::create(path).unwrap());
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
fn theme_selection_preserves_ids_history_and_rejects_invalid_records() {
    let dir = TempDir::new("theme-selection");
    let path = dir.path().join("theme-selection.json");
    assert_eq!(read_selection(&path).unwrap(), None);

    for id in ["light", "dark", "system", "theme1-dark", "removed-theme"] {
        let sel = selection(id, None, None);
        write_selection(&path, &sel).unwrap();
        assert_eq!(read_selection(&path).unwrap(), Some(sel));
    }
    for data in [
        r#""dark""#,
        r#"{"version":2,"selectedId":"light"}"#,
        r#"{"version":1,"selectedId":"../bad"}"#,
        r#"{"version":1,"selectedId":"system","lastLightId":"../bad"}"#,
        r#"{"version":1,"selectedId":"system","lastDarkId":"system"}"#,
        "{",
    ] {
        fs::write(&path, data).unwrap();
        assert!(read_selection(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), data);
    }
    assert!(write_selection(&path, &selection("", None, None)).is_err());

    for data in [
        r#"{"version":1,"selectedId":"rose-paper-light"}"#,
        r#"{"version":1,"selectedId":"system","lastLightId":"rose-paper-light"}"#,
        r#"{"version":1,"selectedId":"system","lastLightId":"rose-paper-light","lastDarkId":"pine-dark"}"#,
        r#"{"version":1,"selectedId":"system","lastDarkId":"removed-theme"}"#,
    ] {
        let sel: ThemeSelection = serde_json::from_str(data).unwrap();
        sel.validate().unwrap();
        let restored: ThemeSelection =
            serde_json::from_slice(&serde_json::to_vec(&sel).unwrap()).unwrap();
        assert_eq!(restored, sel);
    }
    for (light, dark) in [("system", "dark"), ("light", "../bad"), ("", "dark")] {
        assert!(selection("system", Some(light), Some(dark)).validate().is_err());
    }
}

#[test]
fn migrates_the_previous_theme_preference_until_a_selection_is_saved() {
    let dir = TempDir::new("theme-legacy");
    let legacy = dir.path().join("theme-preference.json");
    assert_eq!(load_selection(dir.path()).unwrap(), None);
    for preference in ["light", "dark", "system"] {
        fs::write(&legacy, format!("\"{preference}\"")).unwrap();
        assert_eq!(load_selection(dir.path()).unwrap(), Some(selection(preference, None, None)));
    }
    for data in ["\"sepia\"", "{"] {
        fs::write(&legacy, data).unwrap();
        assert_eq!(load_selection(dir.path()).unwrap(), None);
    }
    fs::write(&legacy, b"\"dark\"").unwrap();
    let sel = selection("sakura-light", None, Some("graphite-dark"));
    write_selection(&dir.path().join("theme-selection.json"), &sel).unwrap();
    assert_eq!(load_selection(dir.path()).unwrap(), Some(sel));
}

#[test]
fn lists_theme_folders_sorted_with_limits() {
    let dir = TempDir::new("custom-themes");
    let root = dir.path().join("themes");
    assert_eq!(list_theme_files(&root).unwrap(), CustomThemeList::default());

    for (rel, bytes) in [
        ("b/theme.json", b"{\"id\":\"b\"}".as_slice()),
        ("A/theme.json", b"{}"),
        ("nested/themes/theme.json", b"{}"),
        ("stray.json", b"{}"),
        ("b/notes.txt", b"ignored"),
        ("d-binary/theme.json", &[0xff, 0xfe]),
    ] {
        let target = root.join(rel);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, bytes).unwrap();
    }
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::create_dir_all(root.join("c-large")).unwrap();
    fs::write(root.join("c-large/theme.json"), vec![b' '; CUSTOM_THEME_MAX_BYTES as usize + 1])
        .unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("b"), root.join("link-folder")).unwrap();
        fs::create_dir_all(root.join("link-file")).unwrap();
        std::os::unix::fs::symlink(root.join("b/theme.json"), root.join("link-file/theme.json"))
            .unwrap();
    }

    let list = list_theme_files(&root).unwrap();
    assert_eq!(list.omitted, 0);
    assert_eq!(
        list.files,
        vec![
            CustomThemeFile { folder: "A".into(), content: Some("{}".into()), backdrop_image: None },
            CustomThemeFile { folder: "b".into(), content: Some("{\"id\":\"b\"}".into()), backdrop_image: None },
            CustomThemeFile { folder: "c-large".into(), content: None, backdrop_image: None },
            CustomThemeFile { folder: "d-binary".into(), content: None, backdrop_image: None },
        ]
    );

    let capped = dir.path().join("capped");
    for index in (0..CUSTOM_THEME_LIMIT + 2).rev() {
        let folder = capped.join(format!("theme-{index:03}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("theme.json"), "{}").unwrap();
    }
    fs::create_dir_all(capped.join("0-first")).unwrap();
    fs::write(capped.join("0-first/theme.json"), "{}").unwrap();
    fs::write(capped.join("notes.txt"), "ignored").unwrap();

    let list = list_theme_files(&capped).unwrap();
    let mut expected = vec!["0-first".to_string()];
    expected.extend((0..CUSTOM_THEME_LIMIT - 1).map(|i| format!("theme-{i:03}")));
    assert_eq!(list.omitted, 3);
    assert_eq!(list.files.iter().map(|f| f.folder.clone()).collect::<Vec<_>>(), expected);
    assert!(list.files.iter().all(|f| f.content.is_some()));
}

#[test]
fn custom_theme_backdrops_load_supported_images_and_preserve_invalid_themes() {
    let dir = TempDir::new("theme-images");
    let folder = dir.path().join("mountain");
    fs::create_dir_all(folder.join("assets")).unwrap();
    let theme = |asset: &str| serde_json::json!({ "assets": { "backdropImage": asset } }).to_string();

    for (name, bytes, mime) in [
        ("snow.png", b"\x89PNG\r\n\x1a\n".as_slice(), "image/png"),
        ("snow.jpg", &[0xff, 0xd8, 0xff], "image/jpeg"),
        ("snow.jpeg", &[0xff, 0xd8, 0xff], "image/jpeg"),
        ("snow.webp", b"RIFF\x04\0\0\0WEBP", "image/webp"),
        ("snow.avif", b"\0\0\0\x10ftypavif\0\0\0\0", "image/avif"),
    ] {
        fs::write(folder.join("assets").join(name), bytes).unwrap();
        let content = theme(&format!("assets/{name}"));
        fs::write(folder.join("theme.json"), &content).unwrap();
        let list = list_theme_files(dir.path()).unwrap();
        assert_eq!(list.files.len(), 1);
        assert_eq!(list.files[0].content.as_deref(), Some(content.as_str()));
        assert_eq!(
            list.files[0].backdrop_image,
            Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
        );
        assert!(serde_json::to_value(&list.files[0]).unwrap()["backdropImage"].is_string());
    }

    fs::write(folder.join("assets/invalid.png"), "not an image").unwrap();
    fs::write(folder.join("assets/wrong.jpg"), b"\x89PNG\r\n\x1a\n").unwrap();
    fs::write(folder.join("assets/snow.svg"), "<svg/>").unwrap();
    fs::write(dir.path().join("outside.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    fs::File::create(folder.join("assets/large.png"))
        .unwrap()
        .set_len(CUSTOM_THEME_IMAGE_MAX_BYTES + 1)
        .unwrap();
    for asset in [
        "assets/missing.png", "assets/invalid.png", "assets/wrong.jpg", "assets/snow.svg",
        "assets/large.png", "../outside.png", "assets/../../outside.png", "assets\\snow.png",
        "/outside.png", "C:/outside.png", "",
    ] {
        let content = theme(asset);
        fs::write(folder.join("theme.json"), &content).unwrap();
        let list = list_theme_files(dir.path()).unwrap();
        assert_eq!(list.files[0].backdrop_image, None, "{asset}");
        assert!(serde_json::to_value(&list.files[0]).unwrap().get("backdropImage").is_none());
    }
    for content in ["{", "{}", r#"{"assets":{"backdropImage":1}}"#] {
        assert_eq!(read_backdrop_image(&folder, content), None);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path().join("outside.png"), folder.join("assets/link.png")).unwrap();
        std::os::unix::fs::symlink(folder.join("assets"), folder.join("linked")).unwrap();
        for asset in ["assets/link.png", "linked/snow.png"] {
            assert_eq!(read_backdrop_image(&folder, &theme(asset)), None);
        }
    }
}

#[test]
fn imports_theme_from_folder_and_handles_reimport_and_self_import() {
    let dir = TempDir::new("theme-import-dir");
    let themes_dir = dir.path().join("themes");
    let source = dir.path().join("custom-folder");
    fs::create_dir_all(source.join("assets")).unwrap();
    fs::write(source.join("theme.json"), sample_theme_json("ocean-dark", "Ocean")).unwrap();
    fs::write(source.join("assets/bg.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    fs::write(source.join(".DS_Store"), b"junk").unwrap();

    let result = import_theme_from_path(&source, &themes_dir, false).unwrap();
    assert_eq!(result, ImportCustomThemeResult { imported_ids: vec!["ocean-dark".into()], existing_ids: vec![] });
    assert!(!themes_dir.join("ocean-dark/.DS_Store").exists());
    let list = list_theme_files(&themes_dir).unwrap();
    assert!(list.files.len() == 1 && list.files[0].folder == "ocean-dark" && list.files[0].backdrop_image.is_some());

    fs::write(source.join("theme.json"), sample_theme_json("ocean-dark", "Ocean v2")).unwrap();
    let needs_confirm = import_theme_from_path(&source, &themes_dir, false).unwrap();
    assert_eq!(needs_confirm, ImportCustomThemeResult { imported_ids: vec![], existing_ids: vec!["ocean-dark".into()] });
    assert!(!fs::read_to_string(themes_dir.join("ocean-dark/theme.json")).unwrap().contains("Ocean v2"));

    let updated = import_theme_from_path(&source, &themes_dir, true).unwrap();
    assert_eq!(updated.imported_ids, vec!["ocean-dark"]);
    assert!(fs::read_to_string(themes_dir.join("ocean-dark/theme.json")).unwrap().contains("Ocean v2"));

    fs::write(
        source.join("theme.json"),
        r##"{"schemaVersion":1,"id":"ocean-dark","name":{"en":42},"appearance":"dark","windowBackground":"#0E1A1F","tokens":{}}"##,
    )
    .unwrap();
    assert_eq!(import_theme_from_path(&source, &themes_dir, true).unwrap_err(), "invalid-theme");
    assert!(fs::read_to_string(themes_dir.join("ocean-dark/theme.json")).unwrap().contains("Ocean v2"));

    let same = import_theme_from_path(&themes_dir.join("ocean-dark"), &themes_dir, false).unwrap();
    assert_eq!(same, ImportCustomThemeResult { imported_ids: vec!["ocean-dark".into()], existing_ids: vec![] });
    assert!(themes_dir.join("ocean-dark/theme.json").exists());
}

#[test]
fn imports_theme_from_zip_variants_and_rejects_invalid_or_unsafe_sources() {
    let dir = TempDir::new("theme-import-zip");
    let root = dir.path();
    let themes_dir = root.join("themes");

    let wrapped = root.join("wrapped.zip");
    write_test_zip(
        &wrapped,
        &[
            ("__MACOSX/._my-theme", b"meta", None),
            ("my-theme/theme.json", sample_theme_json("forest-dark", "Forest").as_bytes(), None),
            ("my-theme/assets/bg.png", b"\x89PNG\r\n\x1a\n", None),
            ("my-theme/.DS_Store", b"junk", None),
        ],
    );
    assert_eq!(import_theme_from_path(&wrapped, &themes_dir, false).unwrap().imported_ids, vec!["forest-dark"]);
    assert!(themes_dir.join("forest-dark/assets/bg.png").exists());
    assert!(!themes_dir.join("forest-dark/.DS_Store").exists());

    for (zip_name, entries, expected_ids) in [
        ("flat.zip", vec![("theme.json", sample_theme_json("amber-light", "Amber"))], vec!["amber-light"]),
        ("pack.zip", vec![
            ("a/theme.json", sample_theme_json("pack-one", "One")),
            ("b/theme.json", sample_theme_json("pack-two", "Two")),
        ], vec!["pack-one", "pack-two"]),
    ] {
        let zp = root.join(zip_name);
        let refs: Vec<(&str, &[u8], Option<u32>)> =
            entries.iter().map(|(n, s)| (*n, s.as_bytes(), None)).collect();
        write_test_zip(&zp, &refs);
        assert_eq!(import_theme_from_path(&zp, &themes_dir, false).unwrap().imported_ids, expected_ids);
    }

    assert_eq!(import_theme_from_path(&root.join("missing.zip"), &themes_dir, false).unwrap_err(), "not-found");
    let txt = root.join("theme.txt");
    fs::write(&txt, "plain").unwrap();
    assert_eq!(import_theme_from_path(&txt, &themes_dir, false).unwrap_err(), "unsupported-format");

    let builtin_json = sample_theme_json("dark", "Dark");
    for (zip_name, entry_name, body, expected_err) in [
        ("empty.zip", "readme.txt", b"hello".as_slice(), "no-theme-found"),
        ("invalid.zip", "theme.json", br#"{"id":"Bad_ID"}"#.as_slice(), "invalid-theme"),
        ("builtin.zip", "theme.json", builtin_json.as_bytes(), "duplicate-id"),
        ("bad-bg.zip", "theme.json", br#"{"schemaVersion":1,"id":"bad-bg","name":"Bad","appearance":"dark","windowBackground":"red","tokens":{}}"#.as_slice(), "invalid-theme"),
        ("null-opt.zip", "theme.json", br##"{"schemaVersion":null,"id":"null-opt","name":"Bad","appearance":"dark","windowBackground":"#0E1A1F","tokens":{}}"##.as_slice(), "invalid-theme"),
        ("traversal.zip", "../escape.txt", b"bad".as_slice(), "unsafe-archive"),
    ] {
        let zp = root.join(zip_name);
        write_test_zip(&zp, &[(entry_name, body, None)]);
        assert_eq!(import_theme_from_path(&zp, &themes_dir, false).unwrap_err(), expected_err, "{zip_name}");
    }

    let symlink_zip = root.join("symlink.zip");
    {
        let mut archive = zip::ZipWriter::new(fs::File::create(&symlink_zip).unwrap());
        archive.add_symlink("link", "/etc/passwd", zip::write::SimpleFileOptions::default()).unwrap();
        archive.finish().unwrap();
    }
    assert_eq!(import_theme_from_path(&symlink_zip, &themes_dir, false).unwrap_err(), "unsafe-archive");

    let leftovers = fs::read_dir(&themes_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(".import-"))
        .count();
    assert_eq!(leftovers, 0);
}
