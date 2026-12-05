use super::*;

#[test]
fn late_remarks_resolve_shared_keys_by_record() {
    let key = serde_json::json!({"api-key":"shared-test-key", "auth_index":"first"});
    let group = serde_json::json!({"name":"Codex", "base-url":"https://first.example/v1", "keys":[key.clone()]});
    let mut config = GuiConfigFile::default();
    assert_eq!(local_api_remark(&config, "codex", &group, &key), None);
    for (url, remark) in [
        ("https://first.example/v1", "My relay"),
        ("https://second.example/v1", "sss"),
    ] {
        let locator = api_remark_locator(
            &serde_json::json!({"base-url":url,"api-key":"shared-test-key"}),
        );
        let hash = crate::api_access_key_hash("shared-test-key").unwrap();
        let mut bytes = Vec::new();
        for component in ["codex-api-key", "", url] {
            bytes.extend_from_slice(&(component.len() as u64).to_be_bytes());
            bytes.extend_from_slice(component.as_bytes());
        }
        bytes.extend_from_slice(&1u64.to_be_bytes());
        for component in [hash.as_str(), locator.config_identity.as_str()] {
            bytes.extend_from_slice(&(component.len() as u64).to_be_bytes());
            bytes.extend_from_slice(component.as_bytes());
        }
        config.api_access_remarks.push(crate::GuiApiAccessRemark {
            provider_section: "codex-api-key".into(),
            api_key_hash: hash,
            record_hash: crate::sha256_bytes(&bytes),
            remark: remark.into(),
        });
    }
    assert_eq!(
        config.api_access_remark_for_source("codex", "shared-test-key"),
        None
    );
    assert_eq!(
        local_api_remark(&config, "codex", &group, &key).as_deref(),
        Some("My relay")
    );
    let other = serde_json::json!({"name":"Codex", "base-url":"https://second.example/v1", "keys":[key.clone()]});
    assert_eq!(
        local_api_remark(&config, "codex", &other, &key).as_deref(),
        Some("sss")
    );
}

#[test]
fn sources_follow_current_metadata_not_historical_labels() {
    let oauth = credentials(&serde_json::json!({"files":[
        {"auth_index":"current", "email":"account@example.com", "name":"account.json", "note":"not an alias"},
        {"auth_index":"current", "email":"account@example.com"}
    ]})).unwrap();
    let api = providers(&serde_json::json!({"codex":[{"name":"Codex", "prefix":"work", "base-url":"https://api.example.com/v1", "keys":[{"auth_index":"api", "api-key":"test-secret"}]}]})).unwrap();
    assert_eq!(oauth.len(), 1);
    assert_eq!(oauth["current"].label, "account@example.com");
    assert_eq!(api["api"].label, "https://api.example.com/v1");
    let db = Connection::open_in_memory().unwrap();
    let sources = resolve(
        &db,
        Snapshot {
            scope: "test".into(),
            oauth: Some(oauth),
            providers: Some(api),
        },
    )
    .unwrap();
    let cached = resolve(
        &db,
        Snapshot {
            scope: "test".into(),
            oauth: None,
            providers: None,
        },
    )
    .unwrap();
    assert_eq!(cached.len(), 2);
    let cleared = resolve(
        &db,
        Snapshot {
            scope: "test".into(),
            oauth: Some(HashMap::new()),
            providers: None,
        },
    )
    .unwrap();
    assert_eq!(cleared.len(), 1);
    let mut analysis = UsageAnalysis {
        models: vec![],
        providers: vec![],
        sources: vec![],
        api_keys: vec![],
        upstreams: ["current", "old-1", "old-2", "api"]
            .into_iter()
            .map(|id| UsageUpstream {
                category: UsageCategory {
                    key: format!("auth:{id}"),
                    label: "same historical email".into(),
                    requests: 1,
                    failures: 0,
                    tokens: 1,
                },
                provider: "".into(),
                is_default: false,
            })
            .collect(),
    };
    apply_analysis(&mut analysis, &sources);
    assert_eq!(analysis.upstreams.len(), 2);
    assert_eq!(analysis.upstreams[0].category.label, "account@example.com");
    assert_eq!(
        analysis.upstreams[1].category.label,
        "https://api.example.com/v1"
    );
}
#[tokio::test]
async fn fetches_both_v8_metadata_endpoints_and_filters_deleted_identities() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = GuiConfigFile::default();
    config.host = "127.0.0.1".into();
    config.port = listener.local_addr().unwrap().port();
    config.management_secret_key = "test-management-key".into();
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let body = if request.starts_with(b"GET /v8/management/credentials HTTP/1.1") {
                r#"{"files":[{"auth_index":"active","email":"account@example.com","note":"Account note"},{"auth_index":"unused","email":"unused@example.com"}]}"#
            } else {
                assert!(request.starts_with(b"GET /v8/management/config/api-keys HTTP/1.1"));
                r#"{"codex":[{"name":"Codex","prefix":"Team","base-url":"https://api.example.com/v1","keys":[{"auth_index":"api","api-key":"sk-provider-secret"}]}]}"#
            };
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let snapshot = fetch(&config).await;
    server.await.unwrap();
    let mut db = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&db).unwrap();
    let registry = resolve(&db, snapshot).unwrap();
    let mut records = Vec::new();
    for (id, auth, source, kind) in [
        ("one", "active", "outdated@example.com", "oauth"),
        ("two", "deleted", "account@example.com", "oauth"),
        ("three", "api", "sk-provider-secret", "apikey"),
        ("four", "old-api", "sk-old-secret", "apikey"),
    ] {
        let mut record =
            super::super::tests::sample_record(id, "2026-10-13T00:00:00Z", "model");
        record.auth_index = auth.into();
        record.source = source.into();
        record.auth_type = kind.into();
        record.provider = "codex".into();
        records.push(record);
    }
    insert_usage_records(&mut db, &records).unwrap();
    let query = UsageQuery::default();
    let mut analysis =
        load_usage_analysis_with_notes(&db, &query, &config, &HashMap::new()).unwrap();
    apply_analysis(&mut analysis, &registry);
    assert_eq!(analysis.upstreams.len(), 2); // deleted and unused identities are absent
    let mut page = load_usage_events_with_notes(&db, &query, &config, &HashMap::new()).unwrap();
    apply_events(&mut page, &registry, &config);
    assert_eq!(page.total, 4); // historical requests are still retained
    assert_eq!(
        page.items
            .iter()
            .find(|r| r.auth_index == "active")
            .unwrap()
            .source_display,
        "Account note"
    );
    assert_eq!(
        page.items
            .iter()
            .find(|r| r.auth_index == "api")
            .unwrap()
            .source_display,
        "https://api.example.com/v1"
    );
    assert_eq!(
        page.items
            .iter()
            .find(|r| r.auth_index == "old-api")
            .unwrap()
            .source_display,
        "codex"
    );
    for option in analysis.upstreams {
        let query = UsageQuery {
            upstream: Some(option.category.key),
            ..Default::default()
        };
        let mut filtered =
            load_usage_events_with_notes(&db, &query, &config, &HashMap::new()).unwrap();
        apply_events(&mut filtered, &registry, &config);
        assert_eq!(filtered.total, 1);
        assert_eq!(filtered.items[0].source_display, option.category.label);
    }
    let payload: String = db
        .query_row(
            "SELECT group_concat(payload) FROM usage_source_snapshots",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!payload.contains("sk-provider-secret"));
}
#[test]
fn labels_follow_only_credential_and_api_priorities() {
    let sources = credentials(&serde_json::json!({"files":[
        {"auth_index":"a", "note":"Work", "name":"file.json", "email":"a@example.com"},
        {"auth_index":"b", "note":"  ", "name":"account.json", "email":"same@example.com", "provider":"codex"},
        {"auth_index":"c", "email":"same@example.com", "provider":"devin"},
        {"auth_index":"d", "email":"same@example.com", "provider":"codex"}
    ]})).unwrap();
    assert_eq!(sources["a"].label, "Work");
    assert_eq!(sources["b"].label, "account.json");
    assert_eq!(sources["c"].label, "same@example.com");
    assert_eq!(sources["d"].label, "same@example.com");
    let group = serde_json::json!({"name":"ignored", "prefix":"ignored", "note":"API note", "base-url":"https://api.example.com/v1"});
    assert_eq!(provider_label("codex", &group, &Value::Null), "API note");
    assert_eq!(
        provider_label("codex", &group, &serde_json::json!({"note":"Key note"})),
        "Key note"
    );
    assert_eq!(
        provider_label(
            "codex",
            &serde_json::json!({"name":"ignored", "prefix":"ignored", "base-url":"https://api.example.com/v1"}),
            &Value::Null
        ),
        "https://api.example.com/v1"
    );
    assert_eq!(
        provider_label(
            "codex",
            &serde_json::json!({"base-url":"https://user:password@example.com:8317/v1?key=secret"}),
            &Value::Null
        ),
        "https://example.com:8317/v1"
    );
}
#[test]
fn identical_display_sources_merge_and_filter_every_member() {
    let mut db = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&db).unwrap();
    let config = GuiConfigFile::default();
    let mut records = Vec::new();
    let mut registry = HashMap::new();
    for (id, label, provider) in [
        ("a", "http://example.com/v1", "codex"),
        ("b", "http://example.com/v1", "xai"),
        ("c", "Other", "codex"),
    ] {
        let mut record =
            super::super::tests::sample_record(id, "2026-10-13T00:00:00Z", "model");
        record.auth_index = id.into();
        record.provider = provider.into();
        records.push(record);
        registry.insert(
            id.into(),
            Source {
                label: label.into(),
                provider: provider.into(),
            },
        );
    }
    insert_usage_records(&mut db, &records).unwrap();
    let mut analysis =
        load_usage_analysis_with_notes(&db, &UsageQuery::default(), &config, &HashMap::new())
            .unwrap();
    apply_analysis(&mut analysis, &registry);
    assert_eq!(analysis.upstreams.len(), 2);
    let group = analysis
        .upstreams
        .iter()
        .find(|entry| entry.category.label == "http://example.com/v1")
        .unwrap();
    assert_eq!(group.category.requests, 2);
    let query = UsageQuery {
        upstream: Some(group.category.key.clone()),
        ..Default::default()
    };
    let page = load_usage_events_with_notes(&db, &query, &config, &HashMap::new()).unwrap();
    assert_eq!(page.total, 2);
    assert!(page
        .items
        .iter()
        .all(|item| item.auth_index == "a" || item.auth_index == "b"));
    assert_eq!(load_usage_overview(&db, &query).unwrap().total_requests, 2);
    let mut filtered_analysis =
        load_usage_analysis_with_notes(&db, &query, &config, &HashMap::new()).unwrap();
    apply_analysis(&mut filtered_analysis, &registry);
    assert_eq!(filtered_analysis.upstreams.len(), 1);
    assert_eq!(filtered_analysis.upstreams[0].category.requests, 2);
    let invalid = UsageQuery {
        upstream: Some("group:not-json".into()),
        ..Default::default()
    };
    assert_eq!(
        load_usage_events_with_notes(&db, &invalid, &config, &HashMap::new())
            .unwrap()
            .total,
        0
    );
}
