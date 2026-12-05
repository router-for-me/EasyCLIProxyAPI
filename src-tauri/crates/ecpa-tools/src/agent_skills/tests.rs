use super::*;

fn create_test_dir(name: &str) -> PathBuf {
    let unique = format!(
        "cpa_test_{}_{}_{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let path = std::env::temp_dir().join(unique);
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn test_frontmatter_with_quoted_values() {
    let content_double_quotes = "---\nname: \"My Quoted Skill\"\ndescription: \"A double quoted description\"\n---\n# Body";
    let (name, desc) = parse_frontmatter(content_double_quotes);
    assert_eq!(name.as_deref(), Some("My Quoted Skill"));
    assert_eq!(desc.as_deref(), Some("A double quoted description"));

    let content_single_quotes = "---\nname: 'Single Quoted Skill'\ndescription: 'A single quoted description'\n---\n# Body";
    let (name, desc) = parse_frontmatter(content_single_quotes);
    assert_eq!(name.as_deref(), Some("Single Quoted Skill"));
    assert_eq!(desc.as_deref(), Some("A single quoted description"));

    let content_unquoted = "---\nname: Plain Skill\ndescription: Plain description\nother: ignored\n---\n# Body";
    let (name, desc) = parse_frontmatter(content_unquoted);
    assert_eq!(name.as_deref(), Some("Plain Skill"));
    assert_eq!(desc.as_deref(), Some("Plain description"));
}

#[test]
fn test_frontmatter_absent_fallback_description() {
    let content = "# My Awesome Skill\nThis skill does great things.\n";
    let (name, desc) = parse_frontmatter(content);
    assert_eq!(name, None);
    assert_eq!(desc, None);

    let fallback = fallback_description(content);
    assert_eq!(fallback, "My Awesome Skill");

    let content_bullet = "\n\n   \n- First bullet description\nSecond line";
    let fallback_bullet = fallback_description(content_bullet);
    assert_eq!(fallback_bullet, "First bullet description");

    let long_line = "A".repeat(300);
    let fallback_long = fallback_description(&long_line);
    assert_eq!(fallback_long.len(), 240);
}

#[test]
fn test_slugify_edge_cases() {
    assert_eq!(slugify("Hello World"), "hello-world");
    assert_eq!(slugify("UPPERCASE"), "uppercase");
    assert_eq!(slugify("foo / bar ! baz"), "foo-bar-baz");
    assert_eq!(slugify(""), "");
    assert_eq!(slugify("---"), "");
    assert_eq!(slugify("   "), "");
    assert_eq!(slugify("  mixed Case & Punctuation... "), "mixed-case-punctuation");
}

#[test]
fn test_scan_finds_skill_and_ignores_without() {
    let test_dir = create_test_dir("scan");
    let root = test_dir.join("root");
    fs::create_dir_all(&root).unwrap();

    let skill_a = root.join("skill-a");
    fs::create_dir_all(&skill_a).unwrap();
    fs::write(
        skill_a.join("SKILL.md"),
        "---\nname: Skill A\ndescription: Desc A\n---\n",
    )
    .unwrap();
    fs::write(skill_a.join("extra.txt"), "extra file").unwrap();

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
    assert_eq!(out[0].file_count, 1);
    assert!(out[0].enabled);

    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn test_containment_check_rejects_path_outside_root() {
    let test_dir = create_test_dir("containment");
    let root = test_dir.join("root");
    let outside = test_dir.join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();

    let outside_skill = outside.join("SKILL.md");
    fs::write(&outside_skill, "---\nname: Outside\n---\n").unwrap();
    let canon_outside = fs::canonicalize(&outside_skill).unwrap();

    let inside_skill = root.join("valid-skill").join("SKILL.md");
    fs::create_dir_all(root.join("valid-skill")).unwrap();
    fs::write(&inside_skill, "---\nname: Inside\n---\n").unwrap();
    let canon_inside = fs::canonicalize(&inside_skill).unwrap();

    let custom_roots = [(root.clone(), "custom")];
    assert!(find_matching_root(&canon_outside, &custom_roots).is_none());

    let matched = find_matching_root(&canon_inside, &custom_roots);
    assert!(matched.is_some());
    let (matched_root, matched_source) = matched.unwrap();
    assert_eq!(matched_root, fs::canonicalize(&root).unwrap());
    assert_eq!(matched_source, "custom");

    let _ = fs::remove_dir_all(&test_dir);
}

struct TempHomeGuard {
    home_dir: PathBuf,
    prev_home: Option<std::ffi::OsString>,
    prev_userprofile: Option<std::ffi::OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl TempHomeGuard {
    fn new(name: &str) -> Self {
        let lock = crate::TEST_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = create_test_dir(name);
        let prev_home = std::env::var_os("HOME");
        let prev_userprofile = std::env::var_os("USERPROFILE");
        std::env::set_var("HOME", &dir);
        std::env::set_var("USERPROFILE", &dir);
        Self {
            home_dir: dir,
            prev_home,
            prev_userprofile,
            _lock: lock,
        }
    }
}

impl Drop for TempHomeGuard {
    fn drop(&mut self) {
        match &self.prev_home {
            Some(val) => std::env::set_var("HOME", val),
            None => std::env::remove_var("HOME"),
        }
        match &self.prev_userprofile {
            Some(val) => std::env::set_var("USERPROFILE", val),
            None => std::env::remove_var("USERPROFILE"),
        }
        let _ = fs::remove_dir_all(&self.home_dir);
    }
}

#[test]
fn set_skill_enabled_writes_openclaw_config_while_preserving_keys() {
    let guard = TempHomeGuard::new("skill_openclaw_sync");
    let openclaw_skills = guard.home_dir.join(".openclaw").join("skills");
    let skill_dir = openclaw_skills.join("weather-reporter");
    fs::create_dir_all(&skill_dir).unwrap();
    let skill_file = skill_dir.join("SKILL.md");
    fs::write(
        &skill_file,
        "---\nname: Weather Reporter\ndescription: Reports weather\n---\n# Docs\n",
    )
    .unwrap();

    let config_file = guard.home_dir.join(".openclaw").join("openclaw.json");
    let initial_json = r#"{
            "preserveRoot": "yes",
            "skills": {
                "preserveSkillSetting": 99,
                "entries": {
                    "existing-skill": {
                        "enabled": true
                    }
                }
            }
        }"#;
    fs::write(&config_file, initial_json).unwrap();

    // Disable skill
    let entry = set_skill_enabled(skill_file.to_string_lossy().to_string(), false).unwrap();
    assert!(!entry.enabled);
    assert_eq!(entry.id, "weather-reporter");
    assert_eq!(entry.source, "openclaw");

    let updated_content = fs::read_to_string(&config_file).unwrap();
    let parsed: Value = serde_json::from_str(&updated_content).unwrap();

    // Other keys preserved
    assert_eq!(parsed["preserveRoot"], "yes");
    assert_eq!(parsed["skills"]["preserveSkillSetting"], 99);
    assert_eq!(parsed["skills"]["entries"]["existing-skill"]["enabled"], true);

    // Entry updated
    assert_eq!(parsed["skills"]["entries"]["weather-reporter"]["enabled"], false);

    // Local skill-states.json is also maintained
    let states = load_skill_states().unwrap_or_default();
    let canon_path = fs::canonicalize(&skill_file).unwrap();
    assert_eq!(states.get(&canon_path.to_string_lossy().to_string()), Some(&false));

    // Re-enable skill
    let entry2 = set_skill_enabled(skill_file.to_string_lossy().to_string(), true).unwrap();
    assert!(entry2.enabled);

    let re_updated_content = fs::read_to_string(&config_file).unwrap();
    let parsed2: Value = serde_json::from_str(&re_updated_content).unwrap();
    assert_eq!(parsed2["skills"]["entries"]["weather-reporter"]["enabled"], true);
    assert_eq!(parsed2["preserveRoot"], "yes");
}

#[test]
fn set_skill_enabled_corrupt_openclaw_config_returns_err_and_leaves_file_untouched() {
    let guard = TempHomeGuard::new("skill_corrupt_config");
    let openclaw_skills = guard.home_dir.join(".openclaw").join("skills");
    let skill_dir = openclaw_skills.join("test-corrupt-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    let skill_file = skill_dir.join("SKILL.md");
    fs::write(&skill_file, "---\nname: Test Corrupt\n---\n").unwrap();

    let config_file = guard.home_dir.join(".openclaw").join("openclaw.json");
    let corrupt_content = "{ corrupt : json [[{";
    fs::write(&config_file, corrupt_content).unwrap();

    let result = set_skill_enabled(skill_file.to_string_lossy().to_string(), false);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Corrupt OpenClaw configuration"));

    let file_after = fs::read_to_string(&config_file).unwrap();
    assert_eq!(file_after, corrupt_content);
}

#[test]
fn set_skill_enabled_proto_and_empty_rejected() {
    let guard = TempHomeGuard::new("skill_proto_rejected");
    let config_file = guard.home_dir.join(".openclaw").join("openclaw.json");

    let err1 = sync_skill_enabled_to_openclaw_at_path("__proto__", true, &config_file).unwrap_err();
    assert!(err1.contains("__proto__"));

    let err2 = sync_skill_enabled_to_openclaw_at_path("   ", true, &config_file).unwrap_err();
    assert!(err2.contains("empty"));

    assert!(!config_file.exists());
}

#[test]
fn set_skill_enabled_missing_openclaw_config_created() {
    let guard = TempHomeGuard::new("skill_missing_config");
    let openclaw_skills = guard.home_dir.join(".openclaw").join("skills");
    let skill_dir = openclaw_skills.join("auto-create-config");
    fs::create_dir_all(&skill_dir).unwrap();
    let skill_file = skill_dir.join("SKILL.md");
    fs::write(&skill_file, "---\nname: Auto Create\n---\n").unwrap();

    let config_file = guard.home_dir.join(".openclaw").join("openclaw.json");
    assert!(!config_file.exists());

    set_skill_enabled(skill_file.to_string_lossy().to_string(), true).unwrap();

    assert!(config_file.exists());
    let parsed: Value = serde_json::from_str(&fs::read_to_string(&config_file).unwrap()).unwrap();
    assert_eq!(parsed["skills"]["entries"]["auto-create-config"]["enabled"], true);
}
