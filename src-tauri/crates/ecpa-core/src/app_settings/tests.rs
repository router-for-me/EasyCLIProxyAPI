use super::*;

fn locator(base_url: &str, api_keys: &[&str]) -> ApiAccessRemarkLocator {
    loc_full("", base_url, api_keys, "")
}

fn loc_full(name: &str, base_url: &str, api_keys: &[&str], identity: &str) -> ApiAccessRemarkLocator {
    ApiAccessRemarkLocator {
        provider_name: name.to_string(),
        base_url: base_url.to_string(),
        api_keys: api_keys.iter().map(|k| (*k).to_string()).collect(),
        config_identity: identity.to_string(),
    }
}

fn resolve_in(config: &GuiConfigFile, section: &str, locator: ApiAccessRemarkLocator) -> String {
    resolve_api_access_remark(config, &ApiAccessRemarkQuery { provider_section: section.into(), locator }).unwrap().unwrap_or_default()
}

fn resolve_codex(config: &GuiConfigFile, locator: ApiAccessRemarkLocator) -> String {
    resolve_in(config, "codex-api-key", locator)
}

fn apply_in(
    config: &mut GuiConfigFile,
    section: &str,
    previous_records: Vec<ApiAccessRemarkLocator>,
    records: Vec<ApiAccessRemarkLocator>,
    all_records: Vec<ApiAccessRemarkLocator>,
    remark: &str,
) {
    apply_api_access_remark_update(
        config,
        RemarkChange::Edit(ApiAccessRemarkUpdate { provider_section: section.into(), previous_records, records, all_records, remark: remark.into() }),
    )
    .unwrap();
}

fn store_record_remark(config: &mut GuiConfigFile, section: &str, locator: &ApiAccessRemarkLocator, remark: &str) {
    let (record_hash, api_key_hashes) = api_access_locator_identity(section, locator).unwrap();
    for api_key_hash in api_key_hashes {
        config.api_access_remarks.push(GuiApiAccessRemark {
            provider_section: section.into(),
            api_key_hash,
            record_hash: record_hash.clone(),
            remark: remark.into(),
        });
    }
}

fn push_legacy_remark(config: &mut GuiConfigFile, key: &str, remark: &str) {
    config.api_access_remarks.push(GuiApiAccessRemark {
        provider_section: "codex-api-key".into(),
        api_key_hash: api_access_key_hash(key).unwrap(),
        record_hash: String::new(),
        remark: remark.into(),
    });
}

#[test]
fn v8_group_names_preserve_and_migrate_unnamed_record_remarks() {
    for section in ["gemini-api-key", "codex-api-key", "claude-api-key"] {
        for config_identity in ["", r#"{"models":[{"name":"a"}]}"#] {
            let mut config = GuiConfigFile::default();
            let legacy = loc_full("", "https://api.example/v1", &["shared-key"], config_identity);
            store_record_remark(&mut config, section, &legacy, "original");
            let legacy_hash = config.api_access_remarks[0].record_hash.clone();

            let current = loc_full("production", "https://api.example/v1", &["shared-key"], r#"{"models":[{"name":"a"}]}"#);
            assert_eq!(resolve_in(&config, section, current.clone()), "original", "{section}, legacy: {config_identity}");

            let other = loc_full("staging", "https://api.example/v1", &["shared-key"], r#"{"models":[{"name":"b"}]}"#);
            apply_in(&mut config, section, vec![], vec![other.clone()], vec![current.clone(), other.clone()], "other");

            assert_eq!(config.api_access_remarks.len(), 2);
            let current_hash = api_access_locator_identity(section, &current).unwrap().0;
            assert!(config.api_access_remarks.iter().any(|e| e.record_hash == current_hash && e.remark == "original"));
            assert!(config.api_access_remarks.iter().all(|e| e.record_hash != legacy_hash));
            assert_eq!(resolve_in(&config, section, current), "original");
            assert_eq!(resolve_in(&config, section, other), "other");
        }
    }
}

#[test]
fn named_record_remarks_override_unnamed_fallbacks_including_empty_notes() {
    for named_id in ["", r#"{"models":[{"name":"a"}]}"#] {
        for remark in ["updated", ""] {
            let mut config = GuiConfigFile::default();
            let legacy = loc_full("", "https://api.example/v1", &["shared-key"], r#"{"models":[{"name":"a"}]}"#);
            store_record_remark(&mut config, "codex-api-key", &legacy, "legacy");
            let current = loc_full("production", "https://api.example/v1", &["shared-key"], r#"{"models":[{"name":"a"}]}"#);
            let saved = loc_full("production", "https://api.example/v1", &["shared-key"], named_id);
            store_record_remark(&mut config, "codex-api-key", &saved, remark);
            assert_eq!(resolve_codex(&config, current), remark);
        }
    }
}

#[test]
fn unnamed_fallback_preserves_config_scope_and_explicitly_empty_notes() {
    let mut config = GuiConfigFile::default();
    let legacy = locator("https://api.example/v1", &["shared-key"]);
    store_record_remark(&mut config, "codex-api-key", &legacy, "unscoped");
    for (model, remark) in [("a", "first"), ("b", "")] {
        let scoped = loc_full("", "https://api.example/v1", &["shared-key"], &format!(r#"{{"models":[{{"name":"{model}"}}]}}"#));
        store_record_remark(&mut config, "codex-api-key", &scoped, remark);
    }
    for (model, expected) in [("a", "first"), ("b", ""), ("c", "unscoped")] {
        let current = loc_full("production", "https://api.example/v1", &["shared-key"], &format!(r#"{{"models":[{{"name":"{model}"}}]}}"#));
        assert_eq!(resolve_codex(&config, current), expected);
    }
}

#[test]
fn group_name_fallback_does_not_cross_openai_names_or_record_boundaries() {
    let mut config = GuiConfigFile::default();
    let legacy = locator("https://api.example/v1", &["shared-key"]);
    for section in ["codex-api-key", "openai-compatibility"] {
        store_record_remark(&mut config, section, &legacy, "legacy");
    }
    let named = loc_full("production", "https://api.example/v1", &["shared-key"], "");
    for (section, loc) in [
        ("openai-compatibility", named.clone()),
        ("claude-api-key", named),
        ("codex-api-key", loc_full("production", "https://other.example/v1", &["shared-key"], "")),
        ("codex-api-key", loc_full("production", "https://api.example/v1", &["other-key"], "")),
    ] {
        assert_eq!(resolve_in(&config, section, loc), "");
    }
}

#[test]
fn remarks_are_scoped_to_provider_records_that_share_an_api_key() {
    let mut config = GuiConfigFile::default();
    let (first, second) = (locator("https://first.example/v1", &["shared-key"]), locator("https://second.example/v1", &["shared-key"]));
    apply_in(&mut config, "codex-api-key", vec![], vec![first.clone()], vec![first.clone()], "first");
    apply_in(&mut config, "codex-api-key", vec![], vec![second.clone()], vec![first.clone(), second.clone()], "second");
    assert_eq!((resolve_codex(&config, first.clone()), resolve_codex(&config, second.clone())), ("first".into(), "second".into()));
    apply_in(&mut config, "codex-api-key", vec![first], vec![], vec![second.clone()], "");
    assert_eq!(resolve_codex(&config, second), "second");
}

#[test]
fn record_scoped_remarks_override_legacy_key_scoped_remarks() {
    let mut config = GuiConfigFile::default();
    let (first, second) = (locator("https://first.example/v1", &["shared-key"]), locator("https://second.example/v1", &["shared-key"]));
    push_legacy_remark(&mut config, "shared-key", "legacy");
    apply_in(&mut config, "codex-api-key", vec![first.clone()], vec![first.clone()], vec![first.clone(), second.clone()], "updated");
    assert_eq!((resolve_codex(&config, first.clone()), resolve_codex(&config, second.clone())), ("updated".into(), "legacy".into()));
    apply_in(&mut config, "codex-api-key", vec![first.clone()], vec![first.clone()], vec![first.clone(), second.clone()], "");
    assert_eq!((resolve_codex(&config, first), resolve_codex(&config, second)), ("".into(), "legacy".into()));
    assert!(config.api_access_remarks.iter().all(|e| !e.record_hash.is_empty()));
}

#[test]
fn updating_a_single_legacy_record_removes_the_stale_key_mapping() {
    let mut config = GuiConfigFile::default();
    let record = locator("https://api.example/v1", &["shared-key"]);
    push_legacy_remark(&mut config, "shared-key", "legacy");
    apply_in(&mut config, "codex-api-key", vec![record.clone()], vec![record.clone()], vec![record.clone()], "updated");
    assert_eq!(resolve_codex(&config, record), "updated");
    assert_eq!(config.api_access_remark_for_source("codex", "shared-key"), Some("updated"));
    assert!(config.api_access_remarks.iter().all(|e| !e.record_hash.is_empty()));
}

#[test]
fn shared_credentials_keep_separate_config_remarks_and_migrate_old_records() {
    let mut config = GuiConfigFile::default();
    let legacy = locator("https://api.example/v1", &["shared-key"]);
    apply_in(&mut config, "codex-api-key", vec![], vec![legacy.clone()], vec![legacy], "original");

    let first = loc_full("", "https://api.example/v1", &["shared-key"], r#"{"models":[{"name":"a"}],"priority":10}"#);
    let second = loc_full("", "https://api.example/v1", &["shared-key"], r#"{"models":[{"name":"b"}],"priority":1}"#);
    assert_eq!(resolve_codex(&config, first.clone()), "original");

    apply_in(&mut config, "codex-api-key", vec![], vec![second.clone()], vec![first.clone(), second.clone()], "second");
    assert_eq!((resolve_codex(&config, first.clone()), resolve_codex(&config, second.clone()), config.api_access_remarks.len()), ("original".into(), "second".into(), 2));

    let edited = loc_full("", "https://api.example/v1", &["shared-key"], r#"{"models":[{"name":"edited"}],"priority":2}"#);
    apply_in(&mut config, "codex-api-key", vec![second], vec![edited.clone()], vec![first.clone(), edited.clone()], "");
    assert_eq!((resolve_codex(&config, edited.clone()), resolve_codex(&config, first.clone())), ("".into(), "original".into()));

    apply_in(&mut config, "codex-api-key", vec![edited], vec![], vec![first.clone()], "");
    assert_eq!((config.api_access_remarks.len(), resolve_codex(&config, first)), (1, "original".into()));
    assert!(!toml::to_string(&config.api_access_remarks[0]).unwrap().contains("shared-key"));
}

#[test]
fn legacy_remark_entries_deserialize_without_a_record_hash() {
    let entry: GuiApiAccessRemark = toml::from_str(
        "provider-section = \"codex-api-key\"\napi-key-hash = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\nremark = \"legacy\"\n",
    )
    .unwrap();
    assert!(entry.record_hash.is_empty() && entry.remark == "legacy");
}

#[test]
fn remark_command_payloads_accept_record_locators() {
    let rec = |name: &str| serde_json::json!({"providerName": name, "baseUrl": "https://api.example/v1", "apiKeys": ["shared-key"]});
    let query: ApiAccessRemarkQuery = serde_json::from_value(serde_json::json!({
        "providerSection": "openai-compatibility", "providerName": "first",
        "baseUrl": "https://api.example/v1", "apiKeys": ["shared-key"],
    })).unwrap();
    let RemarkChange::Edit(update) = serde_json::from_value(serde_json::json!({
        "providerSection": "openai-compatibility",
        "previousRecords": [rec("first")], "records": [rec("second")], "allRecords": [rec("second")], "remark": "second",
    })).unwrap() else { panic!("expected edit") };
    let change: RemarkChange = serde_json::from_value(serde_json::json!({
        "providerSection": "codex-api-key", "moves": [[rec("first"), rec("second")]],
    })).unwrap();
    assert!(matches!(change, RemarkChange::Move { moves, .. } if moves.len() == 1));
    assert_eq!((&query.locator.provider_name, &update.previous_records[0].provider_name, &update.records[0].provider_name, &update.all_records[0].provider_name),
        (&"first".into(), &"first".into(), &"second".into(), &"second".into()));
}

#[test]
fn shared_key_does_not_supply_a_note_for_another_record() {
    let mut config = GuiConfigFile::default();
    let section = "codex-api-key";
    let query = |url| ApiAccessRemarkQuery {
        provider_section: section.into(), locator: loc_full("", url, &["shared"], "{}"),
    };
    let a = query("https://a.example/v1");
    let b = query("https://b.example/v1");
    store_record_remark(&mut config, section, &a.locator, "A");
    assert_eq!(resolve_api_access_remark(&config, &b).unwrap(), None);
    store_record_remark(&mut config, section, &b.locator, "");
    assert_eq!(resolve_api_access_remark(&config, &b).unwrap(), Some(String::new()));
    assert_eq!(resolve_api_access_remark(&config, &a).unwrap().as_deref(), Some("A"));
    push_legacy_remark(&mut config, "shared", "legacy");
    assert_eq!(resolve_in(&config, "claude-api-key", a.locator), "");
    assert_eq!(resolve_api_access_remark(&config, &b).unwrap(), Some(String::new()));
}

#[test]
fn routing_changes_move_record_notes_including_explicit_blanks_in_one_pass() {
    let mut config = GuiConfigFile::default();
    let section = "codex-api-key";
    let a = loc_full("", "https://api.example/v1", &["shared"], r#"{"priority":1}"#);
    let b = loc_full("", "https://api.example/v1", &["shared"], r#"{"priority":2}"#);
    store_record_remark(&mut config, section, &a, "A");
    store_record_remark(&mut config, section, &b, "");
    apply_api_access_remark_update(&mut config, RemarkChange::Move {
        section: section.into(), moves: vec![(a.clone(), b.clone()), (b.clone(), a.clone())],
    }).unwrap();
    assert_eq!(resolve_codex(&config, b), "A");
    assert_eq!(resolve_codex(&config, a), "");
    assert_eq!(config.api_access_remarks.len(), 2);
}
