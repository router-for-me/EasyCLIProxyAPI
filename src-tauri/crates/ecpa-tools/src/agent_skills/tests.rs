use super::*;
use crate::test_support::{TempDir, TempHomeGuard};
use serde_json::json;

fn write_skill(dir: &Path, content: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join("SKILL.md");
    fs::write(&path, content).unwrap();
    path
}

#[test]
fn test_frontmatter_and_fallback_description() {
    for (body, expected_name, expected_desc) in [
        ("---\nname: \"My Quoted Skill\"\ndescription: \"A double quoted description\"\n---\n# Body", Some("My Quoted Skill"), Some("A double quoted description")),
        ("---\nname: 'Single Quoted Skill'\ndescription: 'A single quoted description'\n---\n# Body", Some("Single Quoted Skill"), Some("A single quoted description")),
        ("---\nname: Plain Skill\ndescription: Plain description\nother: ignored\n---\n# Body", Some("Plain Skill"), Some("Plain description")),
        ("# My Awesome Skill\nThis skill does great things.\n", None, None),
    ] {
        let (name, desc) = parse_frontmatter(body);
        assert_eq!(name.as_deref(), expected_name);
        assert_eq!(desc.as_deref(), expected_desc);
    }

    assert_eq!(fallback_description("# My Awesome Skill\nBody"), "My Awesome Skill");
    assert_eq!(fallback_description("\n\n   \n- First bullet description\nSecond"), "First bullet description");
    assert_eq!(fallback_description(&"A".repeat(300)).len(), 240);
}

#[test]
fn test_slugify_edge_cases() {
    for (input, expected) in [
        ("Hello World", "hello-world"),
        ("UPPERCASE", "uppercase"),
        ("foo / bar ! baz", "foo-bar-baz"),
        ("", ""),
        ("---", ""),
        ("   ", ""),
        ("  mixed Case & Punctuation... ", "mixed-case-punctuation"),
    ] {
        assert_eq!(slugify(input), expected);
    }
}

#[test]
fn test_scan_finds_skill_counts_nested_files_and_ignores_without() {
    let dir = TempDir::new("scan");
    let root = dir.path().join("root");

    let skill_a = root.join("skill-a");
    write_skill(&skill_a, "---\nname: Skill A\ndescription: Desc A\n---\n");
    fs::write(skill_a.join("extra.txt"), "extra file").unwrap();
    let nested = skill_a.join("sub/deep");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("helper.txt"), "nested").unwrap();
    let too_deep = skill_a.join("d1/d2/d3/d4/d5");
    fs::create_dir_all(&too_deep).unwrap();
    fs::write(too_deep.join("ignored.txt"), "beyond depth 4").unwrap();

    let empty_b = root.join("dir-b");
    fs::create_dir_all(&empty_b).unwrap();
    fs::write(empty_b.join("not_a_skill.txt"), "hello").unwrap();

    let mut out = Vec::new();
    scan_root(&root, "workshop", &mut out, 500);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, "skill-a");
    assert_eq!(out[0].name, "Skill A");
    assert_eq!(out[0].description, "Desc A");
    assert_eq!(out[0].source, "workshop");
    assert_eq!(out[0].file_count, 2);
    assert!(out[0].enabled);
}

#[test]
fn test_containment_check_rejects_path_outside_root() {
    let dir = TempDir::new("containment");
    let root = dir.path().join("root");
    let outside = write_skill(&dir.path().join("outside"), "---\nname: Outside\n---\n");
    let inside = write_skill(&root.join("valid-skill"), "---\nname: Inside\n---\n");

    let custom_roots = [(root.clone(), "custom")];
    assert!(find_matching_root(&fs::canonicalize(&outside).unwrap(), &custom_roots).is_none());
    let (matched_root, matched_source) =
        find_matching_root(&fs::canonicalize(&inside).unwrap(), &custom_roots).unwrap();
    assert_eq!(matched_root, fs::canonicalize(&root).unwrap());
    assert_eq!(matched_source, "custom");
}

#[test]
fn set_skill_enabled_openclaw_sync_preserves_keys_and_handles_missing_config() {
    let guard = TempHomeGuard::new("skill_openclaw_sync");
    let skill_file = write_skill(
        &guard.home().join(".openclaw/skills/weather-reporter"),
        "---\nname: Weather Reporter\ndescription: Reports weather\n---\n# Docs\n",
    );
    let config_file = guard.home().join(".openclaw/openclaw.json");
    assert!(!config_file.exists());

    // Missing config is created automatically
    set_skill_enabled(skill_file.to_string_lossy().to_string(), true).unwrap();
    let created: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(created["skills"]["entries"]["weather-reporter"]["enabled"], true);

    // Preserves unrelated keys when updating
    fs::write(
        &config_file,
        json!({
            "preserveRoot": "yes",
            "skills": {
                "preserveSkillSetting": 99,
                "entries": { "existing-skill": { "enabled": true } }
            }
        })
        .to_string(),
    )
    .unwrap();

    let entry = set_skill_enabled(skill_file.to_string_lossy().to_string(), false).unwrap();
    assert!(!entry.enabled && entry.id == "weather-reporter" && entry.source == "openclaw");
    let parsed: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(parsed["preserveRoot"], "yes");
    assert_eq!(parsed["skills"]["preserveSkillSetting"], 99);
    assert_eq!(parsed["skills"]["entries"]["existing-skill"]["enabled"], true);
    assert_eq!(parsed["skills"]["entries"]["weather-reporter"]["enabled"], false);

    let states = load_skill_states().unwrap_or_default();
    let canon_path = fs::canonicalize(&skill_file).unwrap();
    assert_eq!(states.get(canon_path.to_string_lossy().as_ref()), Some(&false));

    let detail = get_skill_detail(skill_file.to_string_lossy().to_string()).unwrap();
    assert_eq!(detail.entry.name, "Weather Reporter");
    assert!(!detail.entry.enabled);
    assert!(detail.body.contains("# Docs"));

    let entry2 = set_skill_enabled(skill_file.to_string_lossy().to_string(), true).unwrap();
    assert!(entry2.enabled);
    let parsed2: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(parsed2["skills"]["entries"]["weather-reporter"]["enabled"], true);
    assert_eq!(parsed2["preserveRoot"], "yes");
}

#[test]
fn set_skill_enabled_corrupt_config_and_invalid_names_rejected() {
    let guard = TempHomeGuard::new("skill_corrupt_and_invalid");
    let config_file = guard.home().join(".openclaw/openclaw.json");
    assert!(sync_skill_enabled_to_openclaw_at_path("__proto__", true, &config_file)
        .unwrap_err()
        .contains("__proto__"));
    assert!(sync_skill_enabled_to_openclaw_at_path("   ", true, &config_file)
        .unwrap_err()
        .contains("empty"));
    assert!(!config_file.exists());

    let skill_file = write_skill(
        &guard.home().join(".openclaw/skills/test-corrupt-skill"),
        "---\nname: Test Corrupt\n---\n",
    );
    let corrupt = "{ corrupt : json [[{";
    fs::write(&config_file, corrupt).unwrap();
    let err = set_skill_enabled(skill_file.to_string_lossy().to_string(), false).unwrap_err();
    assert!(err.contains("Corrupt OpenClaw configuration"));
    assert_eq!(fs::read_to_string(&config_file).unwrap(), corrupt);
}
