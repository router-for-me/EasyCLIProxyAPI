use super::*;

fn locator(base_url: &str, api_keys: &[&str]) -> ApiAccessRemarkLocator {
    ApiAccessRemarkLocator {
        provider_name: String::new(),
        base_url: base_url.to_string(),
        api_keys: api_keys.iter().map(|key| (*key).to_string()).collect(),
        config_identity: String::new(),
    }
}

fn query(locator: ApiAccessRemarkLocator) -> ApiAccessRemarkQuery {
    ApiAccessRemarkQuery {
        provider_section: "codex-api-key".to_string(),
        locator,
    }
}

fn update(
    previous_records: Vec<ApiAccessRemarkLocator>,
    records: Vec<ApiAccessRemarkLocator>,
    all_records: Vec<ApiAccessRemarkLocator>,
    remark: &str,
) -> ApiAccessRemarkUpdate {
    ApiAccessRemarkUpdate {
        provider_section: "codex-api-key".to_string(),
        previous_records,
        records,
        all_records,
        remark: remark.to_string(),
    }
}

fn store_record_remark(
    config: &mut GuiConfigFile,
    provider_section: &str,
    locator: &ApiAccessRemarkLocator,
    remark: &str,
) {
    let (record_hash, api_key_hashes) =
        api_access_locator_identity(provider_section, locator).unwrap();
    for api_key_hash in api_key_hashes {
        config.api_access_remarks.push(GuiApiAccessRemark {
            provider_section: provider_section.to_string(),
            api_key_hash,
            record_hash: record_hash.clone(),
            remark: remark.to_string(),
        });
    }
}

#[test]
fn v8_group_names_preserve_and_migrate_unnamed_record_remarks() {
    for provider_section in ["gemini-api-key", "codex-api-key", "claude-api-key"] {
        for config_identity in ["", r#"{"models":[{"name":"a"}]}"#] {
            let mut config = GuiConfigFile::default();
            let mut legacy = locator("https://api.example/v1", &["shared-key"]);
            legacy.config_identity = config_identity.into();
            store_record_remark(&mut config, provider_section, &legacy, "original");
            let legacy_hash = config.api_access_remarks[0].record_hash.clone();

            let mut current = legacy.clone();
            current.provider_name = "production".into();
            current.config_identity = r#"{"models":[{"name":"a"}]}"#.into();
            let current_query = ApiAccessRemarkQuery {
                provider_section: provider_section.into(),
                locator: current.clone(),
            };
            assert_eq!(
                resolve_api_access_remark(&config, &current_query).unwrap(),
                "original",
                "{provider_section}, legacy config identity: {config_identity}"
            );

            let mut other = current.clone();
            other.provider_name = "staging".into();
            other.config_identity = r#"{"models":[{"name":"b"}]}"#.into();
            let mut other_update = update(
                Vec::new(),
                vec![other.clone()],
                vec![current.clone(), other.clone()],
                "other",
            );
            other_update.provider_section = provider_section.into();
            apply_api_access_remark_update(&mut config, other_update).unwrap();

            assert_eq!(config.api_access_remarks.len(), 2);
            let current_hash = api_access_locator_identity(provider_section, &current)
                .unwrap()
                .0;
            assert!(config.api_access_remarks.iter().any(|entry| {
                entry.record_hash == current_hash && entry.remark == "original"
            }));
            assert!(config
                .api_access_remarks
                .iter()
                .all(|entry| entry.record_hash != legacy_hash));
            assert_eq!(
                resolve_api_access_remark(&config, &current_query).unwrap(),
                "original"
            );
            assert_eq!(
                resolve_api_access_remark(
                    &config,
                    &ApiAccessRemarkQuery {
                        provider_section: provider_section.into(),
                        locator: other,
                    }
                )
                .unwrap(),
                "other"
            );
        }
    }
}

#[test]
fn named_record_remarks_override_unnamed_fallbacks_including_empty_notes() {
    for named_config_identity in ["", r#"{"models":[{"name":"a"}]}"#] {
        for remark in ["updated", ""] {
            let mut config = GuiConfigFile::default();
            let mut legacy = locator("https://api.example/v1", &["shared-key"]);
            legacy.config_identity = r#"{"models":[{"name":"a"}]}"#.into();
            store_record_remark(&mut config, "codex-api-key", &legacy, "legacy");
            let mut current = legacy.clone();
            current.provider_name = "production".into();
            let mut saved = current.clone();
            saved.config_identity = named_config_identity.into();
            store_record_remark(&mut config, "codex-api-key", &saved, remark);

            assert_eq!(
                resolve_api_access_remark(&config, &query(current)).unwrap(),
                remark
            );
        }
    }
}

#[test]
fn unnamed_fallback_preserves_config_scope_and_explicitly_empty_notes() {
    let mut config = GuiConfigFile::default();
    let legacy = locator("https://api.example/v1", &["shared-key"]);
    store_record_remark(&mut config, "codex-api-key", &legacy, "unscoped");
    for (model, remark) in [("a", "first"), ("b", "")] {
        let mut scoped = legacy.clone();
        scoped.config_identity = format!(r#"{{"models":[{{"name":"{model}"}}]}}"#);
        store_record_remark(&mut config, "codex-api-key", &scoped, remark);
    }

    for (model, expected) in [("a", "first"), ("b", ""), ("c", "unscoped")] {
        let mut current = legacy.clone();
        current.provider_name = "production".into();
        current.config_identity = format!(r#"{{"models":[{{"name":"{model}"}}]}}"#);
        assert_eq!(
            resolve_api_access_remark(&config, &query(current)).unwrap(),
            expected
        );
    }
}

#[test]
fn group_name_fallback_does_not_cross_openai_names_or_record_boundaries() {
    let mut config = GuiConfigFile::default();
    let legacy = locator("https://api.example/v1", &["shared-key"]);
    for provider_section in ["codex-api-key", "openai-compatibility"] {
        store_record_remark(&mut config, provider_section, &legacy, "legacy");
    }
    let mut named = legacy.clone();
    named.provider_name = "production".into();
    let mut different_url = named.clone();
    different_url.base_url = "https://other.example/v1".into();
    let mut different_key = named.clone();
    different_key.api_keys = vec!["other-key".into()];
    for (provider_section, locator) in [
        ("openai-compatibility", named.clone()),
        ("claude-api-key", named),
        ("codex-api-key", different_url),
        ("codex-api-key", different_key),
    ] {
        assert_eq!(
            resolve_api_access_remark(
                &config,
                &ApiAccessRemarkQuery {
                    provider_section: provider_section.into(),
                    locator,
                }
            )
            .unwrap(),
            ""
        );
    }
}

#[test]
fn remarks_are_scoped_to_provider_records_that_share_an_api_key() {
    let mut config = GuiConfigFile::default();
    let first = locator("https://first.example/v1", &["shared-key"]);
    let second = locator("https://second.example/v1", &["shared-key"]);

    apply_api_access_remark_update(
        &mut config,
        update(
            Vec::new(),
            vec![first.clone()],
            vec![first.clone()],
            "first",
        ),
    )
    .unwrap();
    apply_api_access_remark_update(
        &mut config,
        update(
            Vec::new(),
            vec![second.clone()],
            vec![first.clone(), second.clone()],
            "second",
        ),
    )
    .unwrap();

    assert_eq!(
        resolve_api_access_remark(&config, &query(first.clone())).unwrap(),
        "first"
    );
    assert_eq!(
        resolve_api_access_remark(&config, &query(second.clone())).unwrap(),
        "second"
    );

    apply_api_access_remark_update(
        &mut config,
        update(vec![first.clone()], Vec::new(), vec![second.clone()], ""),
    )
    .unwrap();
    assert_eq!(
        resolve_api_access_remark(&config, &query(second)).unwrap(),
        "second"
    );
}

#[test]
fn record_scoped_remarks_override_legacy_key_scoped_remarks() {
    let mut config = GuiConfigFile::default();
    let first = locator("https://first.example/v1", &["shared-key"]);
    let second = locator("https://second.example/v1", &["shared-key"]);
    config.api_access_remarks.push(GuiApiAccessRemark {
        provider_section: "codex-api-key".to_string(),
        api_key_hash: api_access_key_hash("shared-key").unwrap(),
        record_hash: String::new(),
        remark: "legacy".to_string(),
    });

    apply_api_access_remark_update(
        &mut config,
        update(
            vec![first.clone()],
            vec![first.clone()],
            vec![first.clone(), second.clone()],
            "updated",
        ),
    )
    .unwrap();
    assert_eq!(
        resolve_api_access_remark(&config, &query(first.clone())).unwrap(),
        "updated"
    );
    assert_eq!(
        resolve_api_access_remark(&config, &query(second.clone())).unwrap(),
        "legacy"
    );

    apply_api_access_remark_update(
        &mut config,
        update(
            vec![first.clone()],
            vec![first.clone()],
            vec![first.clone(), second.clone()],
            "",
        ),
    )
    .unwrap();
    assert_eq!(
        resolve_api_access_remark(&config, &query(first)).unwrap(),
        ""
    );
    assert_eq!(
        resolve_api_access_remark(&config, &query(second)).unwrap(),
        "legacy"
    );
    assert!(config
        .api_access_remarks
        .iter()
        .all(|entry| !entry.record_hash.is_empty()));
}

#[test]
fn updating_a_single_legacy_record_removes_the_stale_key_mapping() {
    let mut config = GuiConfigFile::default();
    let record = locator("https://api.example/v1", &["shared-key"]);
    config.api_access_remarks.push(GuiApiAccessRemark {
        provider_section: "codex-api-key".to_string(),
        api_key_hash: api_access_key_hash("shared-key").unwrap(),
        record_hash: String::new(),
        remark: "legacy".to_string(),
    });

    apply_api_access_remark_update(
        &mut config,
        update(
            vec![record.clone()],
            vec![record.clone()],
            vec![record.clone()],
            "updated",
        ),
    )
    .unwrap();

    assert_eq!(
        resolve_api_access_remark(&config, &query(record)).unwrap(),
        "updated"
    );
    assert_eq!(
        config.api_access_remark_for_source("codex", "shared-key"),
        Some("updated")
    );
    assert!(config
        .api_access_remarks
        .iter()
        .all(|entry| !entry.record_hash.is_empty()));
}

#[test]
fn shared_credentials_keep_separate_config_remarks_and_migrate_old_records() {
    let mut config = GuiConfigFile::default();
    let legacy = locator("https://api.example/v1", &["shared-key"]);
    apply_api_access_remark_update(
        &mut config,
        update(
            Vec::new(),
            vec![legacy.clone()],
            vec![legacy.clone()],
            "original",
        ),
    )
    .unwrap();

    let mut first = legacy.clone();
    first.config_identity = r#"{"models":[{"name":"a"}],"priority":10}"#.into();
    let mut second = legacy.clone();
    second.config_identity = r#"{"models":[{"name":"b"}],"priority":1}"#.into();
    assert_eq!(
        resolve_api_access_remark(&config, &query(first.clone())).unwrap(),
        "original"
    );

    apply_api_access_remark_update(
        &mut config,
        update(
            Vec::new(),
            vec![second.clone()],
            vec![first.clone(), second.clone()],
            "second",
        ),
    )
    .unwrap();
    assert_eq!(
        resolve_api_access_remark(&config, &query(first.clone())).unwrap(),
        "original"
    );
    assert_eq!(
        resolve_api_access_remark(&config, &query(second.clone())).unwrap(),
        "second"
    );
    assert_eq!(config.api_access_remarks.len(), 2);

    let mut edited = second.clone();
    edited.config_identity = r#"{"models":[{"name":"edited"}],"priority":2}"#.into();
    apply_api_access_remark_update(
        &mut config,
        update(
            vec![second],
            vec![edited.clone()],
            vec![first.clone(), edited.clone()],
            "",
        ),
    )
    .unwrap();
    assert_eq!(
        resolve_api_access_remark(&config, &query(edited.clone())).unwrap(),
        ""
    );
    assert_eq!(
        resolve_api_access_remark(&config, &query(first.clone())).unwrap(),
        "original"
    );

    apply_api_access_remark_update(
        &mut config,
        update(vec![edited], Vec::new(), vec![first.clone()], ""),
    )
    .unwrap();
    assert_eq!(config.api_access_remarks.len(), 1);
    assert_eq!(
        resolve_api_access_remark(&config, &query(first)).unwrap(),
        "original"
    );
    assert!(!toml::to_string(&config.api_access_remarks[0])
        .unwrap()
        .contains("shared-key"));
}

#[test]
fn legacy_remark_entries_deserialize_without_a_record_hash() {
    let entry = toml::from_str::<GuiApiAccessRemark>(
        r#"provider-section = "codex-api-key"
api-key-hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
remark = "legacy"
"#,
    )
    .unwrap();

    assert!(entry.record_hash.is_empty());
    assert_eq!(entry.remark, "legacy");
}

#[test]
fn remark_command_payloads_accept_record_locators() {
    let query = serde_json::from_value::<ApiAccessRemarkQuery>(serde_json::json!({
        "providerSection": "openai-compatibility",
        "providerName": "first",
        "baseUrl": "https://api.example/v1",
        "apiKeys": ["shared-key"]
    }))
    .unwrap();
    let update = serde_json::from_value::<ApiAccessRemarkUpdate>(serde_json::json!({
        "providerSection": "openai-compatibility",
        "previousRecords": [{
            "providerName": "first",
            "baseUrl": "https://api.example/v1",
            "apiKeys": ["shared-key"]
        }],
        "records": [{
            "providerName": "second",
            "baseUrl": "https://api.example/v1",
            "apiKeys": ["shared-key"]
        }],
        "allRecords": [{
            "providerName": "second",
            "baseUrl": "https://api.example/v1",
            "apiKeys": ["shared-key"]
        }],
        "remark": "second"
    }))
    .unwrap();

    assert_eq!(query.locator.provider_name, "first");
    assert_eq!(update.previous_records[0].provider_name, "first");
    assert_eq!(update.records[0].provider_name, "second");
    assert_eq!(update.all_records[0].provider_name, "second");
}
