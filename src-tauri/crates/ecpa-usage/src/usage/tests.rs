use super::*;

fn load_usage_events(
    connection: &Connection,
    query: &UsageQuery,
    config: &GuiConfigFile,
) -> Result<UsageEventPage, String> {
    load_usage_events_with_notes(connection, query, config, &HashMap::new())
}

#[tokio::test]
async fn redis_usage_queue_falls_back_to_legacy_key_and_reuses_selection() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let legacy_message = r#"{"request_id":"legacy"}"#;
    let expectations = vec![
        (
            USAGE_QUEUE_KEY.to_string(),
            "-ERR unsupported channel 'usage'\r\n".to_string(),
        ),
        (LEGACY_USAGE_QUEUE_KEY.to_string(), "*0\r\n".to_string()),
        (
            LEGACY_USAGE_QUEUE_KEY.to_string(),
            format!("*1\r\n${}\r\n{legacy_message}\r\n", legacy_message.len()),
        ),
    ];
    let server = tokio::spawn(async move {
        for (queue_key, response) in expectations {
            let (mut stream, _) = listener.accept().await.unwrap();
            let expected_auth = b"*2\r\n$4\r\nAUTH\r\n$6\r\nsecret\r\n";
            let mut auth = vec![0_u8; expected_auth.len()];
            stream.read_exact(&mut auth).await.unwrap();
            assert_eq!(auth, expected_auth);
            stream.write_all(b"+OK\r\n").await.unwrap();

            let batch_size = USAGE_QUEUE_BATCH_SIZE.to_string();
            let expected_pop = format!(
                "*3\r\n$4\r\nLPOP\r\n${}\r\n{queue_key}\r\n${}\r\n{batch_size}\r\n",
                queue_key.len(),
                batch_size.len()
            );
            let mut pop = vec![0_u8; expected_pop.len()];
            stream.read_exact(&mut pop).await.unwrap();
            assert_eq!(pop, expected_pop.as_bytes());
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let mut config = GuiConfigFile::default();
    config.port = port;
    config.management_secret_key = "secret".to_string();
    let mut source = RedisUsageQueueSource::default();

    let first = source.pull(&config).await.unwrap();
    assert_eq!(first.source, "redis_pull:queue");
    assert!(first.messages.is_empty());

    let second = source.pull(&config).await.unwrap();
    assert_eq!(second.source, "redis_pull:queue");
    assert_eq!(second.messages, vec![legacy_message]);
    server.await.unwrap();
}

#[test]
fn redis_usage_queue_only_falls_back_for_unsupported_key_errors() {
    assert!(redis_pull_can_try_legacy_queue(
        "ERR unsupported channel 'usage'"
    ));
    assert!(redis_pull_can_try_legacy_queue(
        "ERR unsupported queue 'usage'"
    ));
    assert!(!redis_pull_can_try_legacy_queue("CPA usage subscription authentication failed"));
    assert!(!redis_pull_can_try_legacy_queue("connection refused"));
}

#[tokio::test]
async fn background_usage_jobs_limit_database_concurrency() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut jobs = Vec::new();
    for index in 0..6 {
        let active = active.clone();
        let peak = peak.clone();
        jobs.push(tokio::spawn(run_usage_task(move || {
            let count = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(count, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(10));
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(index)
        })));
    }
    for (index, job) in jobs.into_iter().enumerate() {
        assert_eq!(job.await.unwrap().unwrap(), index);
    }
    assert!(peak.load(Ordering::SeqCst) <= 2);
    assert_eq!(active.load(Ordering::SeqCst), 0);
}

#[test]
fn single_scan_analysis_matches_independent_categories_for_mixed_data_and_filters() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    let records: Vec<_> = (0..600)
        .map(|index| {
            let mut record = sample_record(
                &format!("analysis-{index}"),
                if index % 2 == 0 {
                    "2026-08-27T00:00:00Z"
                } else {
                    "2026-08-28T00:00:00Z"
                },
                [" Model-A ", "model-a", "", "unknown", "Model-B"][index % 5],
            );
            record.alias = ["", " model-alias ", ""][index % 3].to_string();
            record.provider = ["openai", "claude", " "][index % 3].to_string();
            record.source =
                ["source-a", " ", "source-b", "sk-secret-source"][index % 4].to_string();
            record.api_key_hash = ["hash-a", "hash-b", " "][index % 3].to_string();
            record.api_key_remark = ["", " alpha ", "zeta", "Test note"][index % 4].to_string();
            record.api_key_display = ["", "ab••••", "xy••••"][index % 3].to_string();
            record.failed = index % 3 == 0;
            record.canceled = index % 6 == 0;
            record.tokens.total_tokens = (index % 17) as u64;
            record
        })
        .collect();
    insert_usage_records(&mut connection, &records).unwrap();
    let config = GuiConfigFile::default();
    let queries = [
        UsageQuery::default(),
        UsageQuery {
            model: Some("MODEL-A".into()),
            ..UsageQuery::default()
        },
        UsageQuery {
            provider: Some("claude".into()),
            ..UsageQuery::default()
        },
        UsageQuery {
            source: Some("source-a".into()),
            ..UsageQuery::default()
        },
        UsageQuery {
            api_key_hash: Some("hash-a".into()),
            ..UsageQuery::default()
        },
        UsageQuery {
            failed: Some(true),
            canceled: Some(false),
            ..UsageQuery::default()
        },
        UsageQuery {
            canceled: Some(true),
            ..UsageQuery::default()
        },
        UsageQuery {
            start: Some("2026-08-28T00:00:00Z".into()),
            ..UsageQuery::default()
        },
        UsageQuery {
            model: Some("not-present".into()),
            ..UsageQuery::default()
        },
    ];
    let canonical = |mut categories: Vec<UsageCategory>| {
        categories.sort_by(|left, right| left.key.cmp(&right.key));
        serde_json::to_value(categories).unwrap()
    };
    for query in queries {
        let actual = load_usage_analysis(&connection, &query, &config).unwrap();
        assert_eq!(
            canonical(actual.models),
            canonical(
                load_simple_categories(&connection, &query, USAGE_DISPLAY_MODEL_SQL, "unknown")
                    .unwrap()
            )
        );
        assert_eq!(
            canonical(actual.providers),
            canonical(
                load_simple_categories(&connection, &query, "provider", "Unknown Provider")
                    .unwrap()
            )
        );
        assert_eq!(
            canonical(actual.sources),
            canonical(load_source_categories(&connection, &query, &config).unwrap())
        );
        assert_eq!(
            canonical(actual.api_keys),
            canonical(load_api_key_categories(&connection, &query).unwrap())
        );
    }
}

#[test]
fn model_categories_and_filter_keep_aliases_separate() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    let mut records = Vec::new();
    for (index, alias) in ["", "model-fast", "model-high", "model-fast"]
        .into_iter()
        .enumerate()
    {
        let mut record = sample_record(
            &format!("model-alias-{index}"),
            "2026-09-25T00:00:00Z",
            "base-model",
        );
        record.alias = alias.to_string();
        records.push(record);
    }
    insert_usage_records(&mut connection, &records).unwrap();
    let config = GuiConfigFile::default();
    let analysis = load_usage_analysis(&connection, &UsageQuery::default(), &config).unwrap();
    let counts = analysis
        .models
        .iter()
        .map(|category| (category.key.as_str(), category.requests))
        .collect::<HashMap<_, _>>();
    assert_eq!(counts.len(), 3);
    assert_eq!(counts["base-model"], 1);
    assert_eq!(counts["model-fast"], 2);
    assert_eq!(counts["model-high"], 1);
    let overview = load_usage_overview(&connection, &UsageQuery::default()).unwrap();
    let trend_models = overview
        .timeline
        .iter()
        .flat_map(|point| point.models.iter().map(|model| model.key.as_str()))
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(trend_models, ["base-model", "model-fast", "model-high"].into());

    for (model, expected) in [("base-model", 1), ("model-fast", 2), ("model-high", 1)] {
        let query = UsageQuery {
            model: Some(model.to_string()),
            ..UsageQuery::default()
        };
        let filtered = load_usage_analysis(&connection, &query, &config).unwrap();
        assert_eq!(filtered.models.len(), 1);
        assert_eq!(filtered.models[0].key, model);
        assert_eq!(filtered.models[0].requests, expected);
        assert_eq!(load_usage_events(&connection, &query, &config).unwrap().total, expected as usize);
    }
}

#[test]
fn collector_total_records_apply_insertions_and_retention_deletions() {
    let state = UsageCollectorState::default();
    state.set_total_records(40);
    state.apply_record_changes(4, 2);

    assert_eq!(state.status().unwrap().total_records, 42);

    state.apply_record_changes(0, 100);
    assert_eq!(state.status().unwrap().total_records, 0);
}

#[tokio::test]
async fn selected_instance_pulls_into_its_own_persistent_database() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let directory = test_root("instance-isolation");
    let base = directory.join("usage-records");
    let gui = GuiConfigFile::default();
    let event = |id: &str| serde_json::json!({"request_id":id,"model":"shared-model","generate":true,"tokens":{"total_tokens":3}});
    let local = database_root(base.clone(), None);
    initialize_usage_storage_at(&local).unwrap();
    persist_queue_items_from_source(&local, "local", vec![event("built-in")], &gui).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}",listener.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        for (id, request_id) in [("first", "first-1"), ("second", "second-1"), ("first", "first-2")] {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096]; let size = socket.read(&mut buffer).await.unwrap();
            let headers = std::str::from_utf8(&buffer[..size]).unwrap();
            assert!(headers.starts_with(&format!("GET /{id}/v8/management/observability/usage/queue?count=")));
            assert!(headers.contains(&format!("authorization: Bearer key-{id}")));
            let body = serde_json::json!([event(request_id)]).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
    });
    let first = crate::remote_cpa::Target::new(&format!("{origin}/first"),"key-first").unwrap();
    let second = crate::remote_cpa::Target::new(&format!("{origin}/second"),"key-second").unwrap();
    for instance in [&first,&second,&first] {
        let root = database_root(base.clone(),Some(instance));
        initialize_usage_storage_at(&root).unwrap();
        collect_external_batch(&root,instance,&gui).await.unwrap();
    }
    fixture.await.unwrap();
    let other = database_root(base.clone(),Some(&second));
    { let mut connection = open_usage_database_at(&other).unwrap(); save_usage_database_limit(&connection, 9).unwrap(); shrink_usage_database_to_mb(&mut connection, 1).unwrap(); }
    for (target,id) in [(None,"built-in"),(Some(&first),"first"),(Some(&second),"second")] {
        let connection = open_usage_database_at(&database_root(base.clone(),target)).unwrap();
        let keys = connection.prepare("SELECT event_key FROM usage_events ORDER BY id").unwrap().query_map([], |row| row.get::<_,String>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
        let expected = match id { "first" => vec!["first-1", "first-2"], "second" => vec!["second-1"], _ => vec!["built-in"] };
        assert_eq!(keys, expected);
        assert_eq!(load_usage_overview(&connection,&UsageQuery::default()).unwrap().total_requests as usize, expected.len());
        assert_eq!(load_usage_database_limit(&connection).unwrap(), if id == "second" {9} else {0});
    }
    fs::remove_dir_all(directory).unwrap();
}

fn test_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "cpa-gui-usage-{name}-{}-{}",
        std::process::id(),
        unique_file_stamp()
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn models_dev_capabilities_capture_context_output_and_modalities() {
    let catalog = serde_json::json!({
        "scnet-token-plan": {
            "api": "https://api.scnet.cn/api/llm/v1",
            "models": {
                "GLM-5.3-Flash": {
                    "limit": {"context": 1000000, "output": 131072},
                    "modalities": {"input": ["text", "image", "video", "pdf"], "output": ["text"]},
                    "reasoning": true
                },
                "no-limits": {"cost": {"input": 0}}
            }
        },
        "empty-provider": {"models": {}}
    });
    let capabilities = parse_models_dev_capabilities(&catalog.to_string(), 42).unwrap();
    assert_eq!(capabilities.len(), 1);
    let entry = &capabilities[0];
    assert_eq!(entry.model, "GLM-5.3-Flash");
    assert_eq!(entry.context_window, Some(1_000_000));
    assert_eq!(entry.max_output_tokens, Some(131_072));
    assert_eq!(entry.input_modalities, vec!["text", "image", "video", "pdf"]);
    assert_eq!(entry.source, "models.dev");
    assert_eq!(entry.source_model_id, "scnet-token-plan/GLM-5.3-Flash");
    assert_eq!(entry.updated_at_ms, 42);
}

#[test]
fn litellm_capabilities_capture_context_and_vision() {
    let catalog = serde_json::json!({
        "gpt-6-sol": {"max_input_tokens": 272000, "max_output_tokens": 64000, "supports_vision": true},
        "text-only": {"max_input_tokens": 128000},
        "unusable": {"mode": "embedding"}
    });
    let capabilities = parse_litellm_capabilities(&catalog.to_string(), 7).unwrap();
    assert_eq!(capabilities.len(), 2);
    let vision = capabilities.iter().find(|entry| entry.model == "gpt-6-sol").unwrap();
    assert_eq!(vision.context_window, Some(272_000));
    assert_eq!(vision.max_output_tokens, Some(64_000));
    assert_eq!(vision.input_modalities, vec!["text", "image"]);
    assert_eq!(vision.source, "litellm-sync");
    let text_only = capabilities.iter().find(|entry| entry.model == "text-only").unwrap();
    assert_eq!(text_only.context_window, Some(128_000));
    assert_eq!(text_only.max_output_tokens, None);
    assert_eq!(text_only.input_modalities, vec!["text"]);
}

#[test]
fn model_capabilities_match_case_insensitively_and_dated_variants() {
    let capabilities = vec![
        ModelCapabilities {
            model: "GLM-5.3-Flash".to_string(),
            context_window: Some(1_000_000),
            ..ModelCapabilities::default()
        },
        ModelCapabilities {
            model: "DeepSeek-V4.1-Flash".to_string(),
            context_window: Some(1_000_000),
            ..ModelCapabilities::default()
        },
    ];
    // Exact match.
    assert_eq!(
        find_model_capabilities(&capabilities, "GLM-5.3-Flash").unwrap().context_window,
        Some(1_000_000)
    );
    // Case-insensitive match, as used by the 超算 provider alias.
    assert!(find_model_capabilities(&capabilities, "glm-5.3-flash").is_some());
    // Dated variants inherit the base catalog entry.
    assert!(find_model_capabilities(&capabilities, "deepseek-v4.1-flash-1017").is_some());
    // Unknown models stay unknown so the caller keeps its own fallback.
    assert!(find_model_capabilities(&capabilities, "SCNet-Max").is_none());
    assert!(find_model_capabilities(&capabilities, "  ").is_none());
}

#[test]
fn model_capabilities_round_trip_through_sqlite() {
    let root = test_root("model-capabilities");
    let connection = open_test_database(&root);
    upsert_model_capabilities(
        &connection,
        &[
            ModelCapabilities {
                model: "GLM-5.3-Flash".to_string(),
                context_window: Some(1_000_000),
                max_output_tokens: Some(131_072),
                input_modalities: vec!["text".to_string(), "image".to_string()],
                source: "models.dev".to_string(),
                source_model_id: "scnet-token-plan/GLM-5.3-Flash".to_string(),
                updated_at_ms: 11,
            },
            ModelCapabilities {
                model: " ".to_string(),
                context_window: Some(1),
                ..ModelCapabilities::default()
            },
        ],
    )
    .unwrap();
    let loaded = load_model_capabilities(&connection).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].model, "GLM-5.3-Flash");
    assert_eq!(loaded[0].context_window, Some(1_000_000));
    assert_eq!(loaded[0].max_output_tokens, Some(131_072));
    assert_eq!(loaded[0].input_modalities, vec!["text", "image"]);

    // A refresh overwrites the previous entry instead of duplicating it.
    upsert_model_capabilities(
        &connection,
        &[ModelCapabilities {
            model: "GLM-5.3-Flash".to_string(),
            context_window: Some(2_000_000),
            source: "litellm-sync".to_string(),
            updated_at_ms: 22,
            ..ModelCapabilities::default()
        }],
    )
    .unwrap();
    let reloaded = load_model_capabilities(&connection).unwrap();
    assert_eq!(reloaded.len(), 1);
    assert_eq!(reloaded[0].context_window, Some(2_000_000));
    assert_eq!(reloaded[0].source, "litellm-sync");
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_usage_storage_is_moved_with_nested_files() {
    let root = test_root("storage-location-migration");
    let source = root.join("legacy").join(USAGE_DIR_NAME);
    let target = root.join("application-support").join(USAGE_DIR_NAME);
    fs::create_dir_all(source.join(USAGE_BACKUP_DIR_NAME)).unwrap();
    fs::write(source.join(USAGE_DATABASE_FILE), b"database").unwrap();
    fs::write(
        source.join(USAGE_BACKUP_DIR_NAME).join("usage.db.backup"),
        b"backup",
    )
    .unwrap();

    migrate_usage_storage_directory(&source, &target).unwrap();

    assert!(!source.exists());
    assert_eq!(
        fs::read(target.join(USAGE_DATABASE_FILE)).unwrap(),
        b"database"
    );
    assert_eq!(
        fs::read(target.join(USAGE_BACKUP_DIR_NAME).join("usage.db.backup")).unwrap(),
        b"backup"
    );
    fs::remove_dir_all(root).unwrap();
}

fn open_test_database(root: &Path) -> Connection {
    initialize_usage_storage_at(root).unwrap();
    open_usage_database_at(root).unwrap()
}

#[test]
fn usage_database_limit_defaults_to_unlimited_and_persists() {
    let root = test_root("database-limit-persistence");
    let mut connection = open_test_database(&root);

    assert_eq!(load_usage_database_limit(&connection).unwrap(), 0);
    assert!(shrink_usage_database_to_mb(&mut connection, 0).is_err());
    save_usage_database_limit(&connection, 128).unwrap();
    drop(connection);

    let connection = open_usage_database_at(&root).unwrap();
    assert_eq!(load_usage_database_limit(&connection).unwrap(), 128);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn one_time_database_shrink_keeps_the_automatic_limit() {
    let root = test_root("one-time-database-shrink");
    let mut connection = open_test_database(&root);
    save_usage_database_limit(&connection, 128).unwrap();

    let payload = "x".repeat(8 * 1024);
    let transaction = connection.transaction().unwrap();
    for timestamp_ms in 0_i64..320 {
        transaction
            .execute(
                r#"INSERT INTO usage_events (
                           event_key, timestamp, timestamp_ms, local_hour,
                           failure_body, created_at
                       ) VALUES (?1, ?2, ?3, '2026-01-01T00', ?4, ?2)"#,
                params![
                    format!("one-time-shrink-{timestamp_ms}"),
                    format!("2026-01-01T00:00:{timestamp_ms:03}Z"),
                    timestamp_ms,
                    payload,
                ],
            )
            .unwrap();
    }
    transaction.commit().unwrap();

    let deleted = shrink_usage_database_to_mb(&mut connection, 1).unwrap();

    assert!(deleted > 0);
    assert_eq!(load_usage_database_limit(&connection).unwrap(), 128);
    assert!(usage_database_disk_bytes(&root).unwrap() <= BYTES_PER_MB);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn usage_database_limit_removes_oldest_records_after_collection() {
    let root = test_root("database-limit-retention");
    let mut connection = open_test_database(&root);
    save_usage_database_limit(&connection, 1).unwrap();

    let payload = "x".repeat(8 * 1024);
    let transaction = connection.transaction().unwrap();
    for timestamp_ms in 0_i64..512 {
        transaction
            .execute(
                r#"INSERT INTO usage_events (
                           event_key, timestamp, timestamp_ms, local_hour, model,
                           failure_body, created_at
                       ) VALUES (?1, ?2, ?3, '2026-01-01T00', 'retention-test', ?4, ?2)"#,
                params![
                    format!("retention-{timestamp_ms}"),
                    format!("2026-01-01T00:00:{timestamp_ms:03}Z"),
                    timestamp_ms,
                    payload,
                ],
            )
            .unwrap();
    }
    transaction.commit().unwrap();

    enqueue_usage_queue_items(
        &mut connection,
        "retention-test",
        vec![serde_json::json!({
            "timestamp": "2026-09-18T12:00:00+08:00",
            "request_id": "newest-retained-record",
            "model": "retention-test",
            "tokens": { "input_tokens": 1, "output_tokens": 1 }
        })],
    )
    .unwrap();
    let outcome = process_usage_inbox(&mut connection, &GuiConfigFile::default()).unwrap();

    assert_eq!(outcome.inserted, 1);
    assert!(outcome.deleted > 0);
    let (remaining, oldest_timestamp, newest_record): (u64, i64, u64) = connection
        .query_row(
            r#"SELECT COUNT(*), MIN(timestamp_ms),
                          SUM(CASE WHEN request_id = 'newest-retained-record' THEN 1 ELSE 0 END)
                   FROM usage_events"#,
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert!(remaining > 0);
    assert!(remaining < 513);
    assert!(oldest_timestamp > 0);
    assert_eq!(newest_record, 1);
    assert!(usage_database_active_bytes(&connection).unwrap() <= BYTES_PER_MB);
    assert!(usage_database_disk_bytes(&root).unwrap() <= BYTES_PER_MB);

    let settings = load_usage_storage_settings(&connection, &root, outcome.deleted).unwrap();
    assert_eq!(settings.max_database_size_mb, 1);
    assert_eq!(settings.total_records, remaining);
    assert_eq!(settings.deleted_records, outcome.deleted);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

fn test_full_vacuum_count(root: &Path) -> u64 {
    let key = root.join(USAGE_DATABASE_FILE);
    USAGE_FULL_VACUUM_COUNTS
        .lock()
        .unwrap()
        .get(&key)
        .copied()
        .unwrap_or(0)
}

fn test_incremental_vacuum_count(root: &Path) -> u64 {
    let key = root.join(USAGE_DATABASE_FILE);
    USAGE_INCREMENTAL_VACUUM_COUNTS
        .lock()
        .unwrap()
        .get(&key)
        .copied()
        .unwrap_or(0)
}

fn seed_sized_usage_events(
    connection: &mut Connection,
    prefix: &str,
    start_ts: i64,
    count: i64,
    payload_bytes: usize,
) {
    let payload = "x".repeat(payload_bytes);
    let transaction = connection.transaction().unwrap();
    for offset in 0..count {
        let ts = start_ts + offset;
        transaction
            .execute(
                r#"INSERT INTO usage_events (
                           event_key, timestamp, timestamp_ms, local_hour, model,
                           failure_body, created_at
                       ) VALUES (?1, ?2, ?3, '2026-01-01T00', 'retention-test', ?4, ?2)"#,
                params![
                    format!("{prefix}-{ts}"),
                    format!("2026-01-01T00:00:{:03}Z", ts % 60),
                    ts,
                    payload,
                ],
            )
            .unwrap();
    }
    transaction.commit().unwrap();
}

#[test]
fn usage_database_limit_steady_state_avoids_repeated_full_vacuums() {
    let root = test_root("database-limit-steady-state");
    let mut connection = open_test_database(&root);
    assert_eq!(
        usage_database_auto_vacuum(&connection).unwrap(),
        SQLITE_AUTO_VACUUM_INCREMENTAL
    );
    save_usage_database_limit(&connection, 1).unwrap();
    seed_sized_usage_events(&mut connection, "initial", 1_000, 140, 8 * 1024);
    let initial_deleted = enforce_usage_database_limit(&mut connection).unwrap();
    assert!(initial_deleted > 0);
    assert!(usage_database_disk_bytes(&root).unwrap() <= BYTES_PER_MB);

    let full_vacuums_before = test_full_vacuum_count(&root);
    let inc_vacuums_before = test_incremental_vacuum_count(&root);
    let post_stats = usage_database_page_stats(&connection).unwrap();
    assert_eq!(
        full_vacuums_before, 0,
        "brand-new incremental database should reclaim without full VACUUM (inc={inc_vacuums_before}, stats={post_stats:?}, auto_vacuum={})",
        usage_database_auto_vacuum(&connection).unwrap()
    );
    assert!(test_incremental_vacuum_count(&root) >= 1);

    let config = GuiConfigFile::default();
    let failure_payload = "y".repeat(1_800);
    for batch_index in 0_i64..30 {
        let items = (0_i64..15)
            .map(|item_index| {
                let seq = batch_index * 15 + item_index;
                let seconds = seq % 60;
                let minutes = (seq / 60) % 60;
                serde_json::json!({
                    "timestamp": format!("2026-09-18T12:{minutes:02}:{seconds:02}+08:00"),
                    "request_id": format!("steady-{seq}"),
                    "model": "retention-test",
                    "failed": true,
                    "failure_status": 429,
                    "failure_body": failure_payload,
                    "tokens": { "input_tokens": 100, "output_tokens": 0 }
                })
            })
            .collect::<Vec<_>>();
        enqueue_usage_queue_items(&mut connection, "steady-test", items).unwrap();
        let outcome = process_usage_inbox(&mut connection, &config).unwrap();
        assert_eq!(outcome.inserted, 15);
        assert!(
            usage_database_disk_bytes(&root).unwrap() <= BYTES_PER_MB,
            "disk size exceeded limit on steady-state batch {batch_index}"
        );
    }

    assert_eq!(
        test_full_vacuum_count(&root),
        full_vacuums_before,
        "steady-state rolling retention must not trigger full-DB VACUUM"
    );
    let newest_present: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_events WHERE request_id = 'steady-449'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(newest_present, 1);

    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_auto_vacuum_none_database_at_limit_upgrades_smoothly_and_stops_thrashing() {
    let root = test_root("legacy-auto-vacuum-upgrade");
    fs::create_dir_all(&root).unwrap();
    {
        // Simulate a pre-fix database created with SQLite default auto_vacuum=NONE
        // sitting right past its 1 MB limit.
        let mut legacy = open_usage_database_at(&root).unwrap();
        legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
        initialize_usage_schema(&legacy).unwrap();
        assert_eq!(usage_database_auto_vacuum(&legacy).unwrap(), 0);
        save_usage_database_limit(&legacy, 1).unwrap();
        seed_sized_usage_events(&mut legacy, "legacy-row", 10_000, 160, 8 * 1024);
        truncate_usage_database_wal(&legacy);
        assert!(usage_database_disk_bytes(&root).unwrap() > BYTES_PER_MB);
    }

    // Upgrade startup path runs initialize_usage_storage_at on the existing file.
    initialize_usage_storage_at(&root).unwrap();

    let mut connection = open_usage_database_at(&root).unwrap();
    let user_version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(user_version, USAGE_DATABASE_SCHEMA_VERSION);
    assert_eq!(load_usage_database_limit(&connection).unwrap(), 1);
    assert_eq!(
        usage_database_auto_vacuum(&connection).unwrap(),
        SQLITE_AUTO_VACUUM_INCREMENTAL
    );
    assert!(usage_database_disk_bytes(&root).unwrap() <= BYTES_PER_MB);
    assert_eq!(
        test_full_vacuum_count(&root),
        1,
        "legacy oversized DB should run at most one one-time VACUUM to migrate to INCREMENTAL"
    );
    let newest_legacy_kept: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_events WHERE event_key = 'legacy-row-10159'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(newest_legacy_kept, 1);

    // Subsequent rolling ingestion must stay under limit with zero additional full VACUUMs.
    let config = GuiConfigFile::default();
    let failure_payload = "z".repeat(1_800);
    for batch_index in 0_i64..25 {
        let items = (0_i64..15)
            .map(|item_index| {
                let seq = batch_index * 15 + item_index;
                let seconds = seq % 60;
                let minutes = (seq / 60) % 60;
                serde_json::json!({
                    "timestamp": format!("2026-09-19T12:{minutes:02}:{seconds:02}+08:00"),
                    "request_id": format!("post-upgrade-{seq}"),
                    "model": "retention-test",
                    "failed": true,
                    "failure_status": 429,
                    "failure_body": failure_payload,
                    "tokens": { "input_tokens": 100, "output_tokens": 0 }
                })
            })
            .collect::<Vec<_>>();
        enqueue_usage_queue_items(&mut connection, "post-upgrade", items).unwrap();
        process_usage_inbox(&mut connection, &config).unwrap();
        assert!(usage_database_disk_bytes(&root).unwrap() <= BYTES_PER_MB);
    }
    assert_eq!(
        test_full_vacuum_count(&root),
        1,
        "no additional full VACUUM should happen after one-time upgrade"
    );

    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_database_without_limit_or_below_limit_upgrades_with_zero_vacuum() {
    for (suffix, limit_mb) in [("unlimited", 0_u64), ("below-limit", 64_u64)] {
        let root = test_root(&format!("legacy-no-op-upgrade-{suffix}"));
        fs::create_dir_all(&root).unwrap();
        {
            let mut legacy = open_usage_database_at(&root).unwrap();
            legacy.pragma_update(None, "journal_mode", "WAL").unwrap();
            initialize_usage_schema(&legacy).unwrap();
            if limit_mb > 0 {
                save_usage_database_limit(&legacy, limit_mb).unwrap();
            }
            seed_sized_usage_events(&mut legacy, "keep", 1_000, 20, 1024);
        }

        initialize_usage_storage_at(&root).unwrap();

        let connection = open_usage_database_at(&root).unwrap();
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM usage_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 20);
        assert_eq!(usage_database_auto_vacuum(&connection).unwrap(), 0);
        assert_eq!(test_full_vacuum_count(&root), 0);
        drop(connection);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn auto_limit_with_non_evictable_oversize_data_does_not_thrash_vacuum() {
    let root = test_root("non-evictable-oversize");
    let mut connection = open_test_database(&root);
    save_usage_database_limit(&connection, 1).unwrap();

    // Populate non-evictable pending inbox rows so the file exceeds 1 MB even
    // when usage_events is completely empty.
    let large_pending = "p".repeat(16 * 1024);
    let transaction = connection.transaction().unwrap();
    for index in 0..90 {
        transaction
            .execute(
                r#"INSERT INTO usage_inbox (
                           source, message_hash, raw_message, status, attempt_count,
                           received_at, created_at, updated_at
                       ) VALUES ('test', ?1, ?2, 'pending', 0, '2026-09-18T00:00:00Z',
                                 '2026-09-18T00:00:00Z', '2026-09-18T00:00:00Z')"#,
                params![format!("hash-{index}"), large_pending],
            )
            .unwrap();
    }
    transaction.commit().unwrap();
    truncate_usage_database_wal(&connection);
    assert!(usage_database_disk_bytes(&root).unwrap() > BYTES_PER_MB);

    for _ in 0..10 {
        let deleted = enforce_usage_database_limit(&mut connection).unwrap();
        assert_eq!(deleted, 0);
    }
    assert_eq!(
        test_full_vacuum_count(&root),
        0,
        "incremental DB with nothing reclaimable must not spin full VACUUM"
    );

    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn receive_subscription_batch_coalesces_burst_and_preserves_messages_on_disconnect() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut auth = vec![0_u8; b"*2\r\n$4\r\nAUTH\r\n$6\r\nsecret\r\n".len()];
        stream.read_exact(&mut auth).await.unwrap();
        stream.write_all(b"+OK\r\n").await.unwrap();

        let mut sub = vec![0_u8; b"*2\r\n$9\r\nSUBSCRIBE\r\n$5\r\nusage\r\n".len()];
        stream.read_exact(&mut sub).await.unwrap();
        stream
            .write_all(b"*3\r\n$9\r\nsubscribe\r\n$5\r\nusage\r\n:1\r\n")
            .await
            .unwrap();

        // Send a burst of 5 messages immediately, then close the socket after a brief pause.
        for index in 0..5 {
            let payload = format!("{{\"request_id\":\"burst-{index}\"}}");
            let frame = format!(
                "*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n{payload}\r\n",
                payload.len()
            );
            stream.write_all(frame.as_bytes()).await.unwrap();
        }
        drop(stream);
    });

    let mut subscription = UsageSubscription::connect(port, "secret").await.unwrap();
    let token = CancellationToken::new();
    let batch = receive_subscription_batch(
        &mut subscription,
        &token,
        Duration::from_secs(2),
        Duration::from_millis(200),
        100,
    )
    .await;

    assert!(batch.received_any);
    assert!(!batch.cancelled);
    assert_eq!(batch.messages.len(), 5);
    assert_eq!(batch.messages[0], "{\"request_id\":\"burst-0\"}");
    assert_eq!(batch.messages[4], "{\"request_id\":\"burst-4\"}");
    assert!(
        batch.disconnect_error.is_some(),
        "disconnect after burst should be reported without dropping already-received messages"
    );
    server.await.unwrap();
}

#[test]
fn plugin_executor_record_uses_token_breakdown_end_to_end() {
    // Shape taken from issue #652: plugin executor, Claude protocol, write-only cache.
    let record: Value = serde_json::from_str(
        r#"{
                "request_id": "issue-652-probe",
                "timestamp": "2026-11-15T23:50:49Z",
                "executor_type": "executorAdapter",
                "provider": "example-plugin",
                "auth_type": "oauth",
                "model": "claude-sonnet-4-5",
                "tokens": {
                    "input_tokens": 15,
                    "output_tokens": 4,
                    "cached_tokens": 1000,
                    "cache_read_tokens": 0,
                    "cache_creation_tokens": 1000,
                    "total_tokens": 1019
                },
                "accounting_version": 2,
                "token_breakdown": {
                    "schema_version": 2,
                    "quality": "complete",
                    "total_tokens": 1019,
                    "input": {
                        "total_tokens": 1015,
                        "uncached_tokens": 15,
                        "cache_read_tokens": 0,
                        "cache_write_tokens": 1000
                    },
                    "output": {
                        "total_tokens": 4,
                        "non_reasoning_tokens": 4,
                        "reasoning_tokens": 0
                    },
                    "unclassified_tokens": 0
                }
            }"#,
    )
    .unwrap();

    let object = record.as_object().unwrap();
    let tokens_object = object.get("tokens").and_then(Value::as_object);
    let parsed = parse_token_breakdown(object, tokens_object, true)
        .expect("a complete, self-consistent partition must be read");
    assert_eq!(parsed.input_total, 1015);
    assert_eq!(parsed.uncached, 15);
    assert_eq!(parsed.cache_read, 0);
    assert_eq!(parsed.cache_write, 1000);
    assert_eq!(parsed.output_total, 4);
    assert_eq!(parsed.reasoning, 0);
    assert_eq!(parsed.total, 1019);
    assert_eq!(parsed.quality, TokenQuality::Complete);
}

#[test]
fn breakdown_that_contradicts_raw_counts_is_rejected() {
    // The partition sums correctly but claims a different total than the record.
    let record: Value = serde_json::from_str(
        r#"{
                "tokens": {
                    "input_tokens": 15,
                    "output_tokens": 4,
                    "cache_read_tokens": 0,
                    "cache_creation_tokens": 1000,
                    "total_tokens": 1019
                },
                "token_breakdown": {
                    "schema_version": 2,
                    "quality": "complete",
                    "total_tokens": 5000,
                    "input": {
                        "total_tokens": 1015,
                        "uncached_tokens": 15,
                        "cache_read_tokens": 0,
                        "cache_write_tokens": 1000
                    },
                    "output": {"total_tokens": 4, "non_reasoning_tokens": 4, "reasoning_tokens": 0},
                    "unclassified_tokens": 0
                }
            }"#,
    )
    .unwrap();
    let object = record.as_object().unwrap();
    let tokens_object = object.get("tokens").and_then(Value::as_object);
    assert!(parse_token_breakdown(object, tokens_object, true).is_none());
}

#[test]
fn missing_breakdown_bucket_is_rejected() {
    // An omitted bucket is not a measured zero.
    let record: Value = serde_json::from_str(
        r#"{
                "tokens": {"input_tokens": 15, "output_tokens": 4, "total_tokens": 1019},
                "token_breakdown": {
                    "schema_version": 2,
                    "quality": "complete",
                    "total_tokens": 1019,
                    "input": {
                        "total_tokens": 1015,
                        "uncached_tokens": 15,
                        "cache_read_tokens": 0
                    },
                    "output": {"total_tokens": 4, "non_reasoning_tokens": 4, "reasoning_tokens": 0},
                    "unclassified_tokens": 0
                }
            }"#,
    )
    .unwrap();
    let object = record.as_object().unwrap();
    let tokens_object = object.get("tokens").and_then(Value::as_object);
    assert!(parse_token_breakdown(object, tokens_object, true).is_none());
}

#[test]
fn inconsistent_quality_breakdown_is_rejected() {
    let record: Value = serde_json::from_str(
        r#"{
                "tokens": {"input_tokens": 0, "output_tokens": 0, "total_tokens": 10},
                "token_breakdown": {
                    "schema_version": 2,
                    "quality": "inconsistent",
                    "total_tokens": 10,
                    "input": {"total_tokens": 0, "uncached_tokens": 0, "cache_read_tokens": 0, "cache_write_tokens": 0},
                    "output": {"total_tokens": 0, "non_reasoning_tokens": 0, "reasoning_tokens": 0},
                    "unclassified_tokens": 10
                }
            }"#,
    )
    .unwrap();
    let object = record.as_object().unwrap();
    assert!(parse_token_breakdown(object, None, false).is_none());
}

#[test]
fn unknown_schema_version_breakdown_is_rejected() {
    let record: Value = serde_json::from_str(
        r#"{
                "tokens": {"input_tokens": 10, "output_tokens": 0, "total_tokens": 10},
                "token_breakdown": {
                    "schema_version": 3,
                    "quality": "complete",
                    "total_tokens": 10,
                    "input": {"total_tokens": 10, "uncached_tokens": 10, "cache_read_tokens": 0, "cache_write_tokens": 0},
                    "output": {"total_tokens": 0, "non_reasoning_tokens": 0, "reasoning_tokens": 0},
                    "unclassified_tokens": 0
                }
            }"#,
    )
    .unwrap();
    let object = record.as_object().unwrap();
    assert!(parse_token_breakdown(object, None, false).is_none());
}

#[test]
fn repairs_legacy_claude_input_tokens_on_demand() {
    let root = test_root("claude-input-migration");
    let connection = open_test_database(&root);
    connection
        .execute(
            r#"INSERT INTO usage_events (
                    event_key, timestamp, timestamp_ms, local_hour, provider,
                    executor_type, input_tokens, output_tokens, cache_read_tokens,
                    cache_creation_tokens, total_tokens, created_at
                ) VALUES ('legacy-claude', '2026-08-27T00:00:00Z', 1,
                          '2026-08-27T00', 'claude', 'ClaudeExecutor',
                          100, 20, 600, 20, 740, '2026-08-27T00:00:00Z')"#,
            [],
        )
        .unwrap();
    drop(connection);

    let result = repair_usage_cache_records_at(&root).unwrap();
    assert_eq!(result.scanned, 1);
    assert_eq!(result.repaired, 1);
    assert!(result.backup_path.is_some());
    let connection = open_usage_database_at(&root).unwrap();
    let row: (i64, i64, i64) = connection
        .query_row(
            "SELECT input_tokens, total_tokens, cached_tokens FROM usage_events WHERE event_key = 'legacy-claude'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, (720, 740, 620));
    drop(connection);

    let second = repair_usage_cache_records_at(&root).unwrap();
    assert_eq!(second.scanned, 0);
    assert_eq!(second.repaired, 0);
    let rerun_connection = open_usage_database_at(&root).unwrap();
    let rerun_input: i64 = rerun_connection
        .query_row(
            "SELECT input_tokens FROM usage_events WHERE event_key = 'legacy-claude'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    drop(rerun_connection);
    assert_eq!(rerun_input, 720);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn removes_historical_unknown_records_on_demand() {
    let root = test_root("unknown-repair");
    let connection = open_test_database(&root);
    for (key, index) in ["refresh-control", "support-refresh-control"]
        .iter()
        .zip([1_i64, 2_i64])
    {
        connection
            .execute(
                "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, provider, model, request_id, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, latency_ms, failed, canceled, generate, created_at) VALUES (?1, '2026-08-27T00:00:00Z', ?2, '2026-08-27T00', '', 'unknown', '', 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, '2026-08-27T00:00:00Z')",
                params![key, index],
            )
            .unwrap();
    }
    connection
        .execute(
            "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, provider, model, request_id, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, latency_ms, failed, canceled, generate, created_at) VALUES ('legitimate-unknown', '2026-08-27T00:00:00Z', 3, '2026-08-27T00', '', 'unknown', '', 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, '2026-08-27T00:00:00Z')",
            [],
        )
        .unwrap();
    drop(connection);

    let result = repair_usage_cache_records_at(&root).unwrap();
    assert_eq!(result.scanned, 3);
    assert_eq!(result.repaired, 0);
    assert_eq!(result.deleted, 3);
    let connection = open_usage_database_at(&root).unwrap();
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_events WHERE model = 'unknown'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

fn create_legacy_v2_database(root: &Path) -> Connection {
    fs::create_dir_all(root).unwrap();
    let connection = Connection::open(root.join(USAGE_DATABASE_FILE)).unwrap();
    connection
        .execute_batch(
            r#"
                CREATE TABLE usage_metadata (
                    key TEXT PRIMARY KEY NOT NULL,
                    value TEXT NOT NULL
                );
                CREATE TABLE usage_events (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    event_key TEXT NOT NULL UNIQUE,
                    timestamp TEXT NOT NULL,
                    timestamp_ms INTEGER NOT NULL,
                    local_hour TEXT NOT NULL,
                    latency_ms INTEGER NOT NULL DEFAULT 0,
                    ttft_ms INTEGER,
                    source TEXT NOT NULL DEFAULT '',
                    auth_index TEXT NOT NULL DEFAULT '',
                    failed INTEGER NOT NULL DEFAULT 0,
                    provider TEXT NOT NULL DEFAULT '',
                    model TEXT NOT NULL DEFAULT '',
                    alias TEXT NOT NULL DEFAULT '',
                    reasoning_effort TEXT NOT NULL DEFAULT '',
                    service_tier TEXT NOT NULL DEFAULT '',
                    response_service_tier TEXT NOT NULL DEFAULT '',
                    executor_type TEXT NOT NULL DEFAULT '',
                    endpoint TEXT NOT NULL DEFAULT '',
                    auth_type TEXT NOT NULL DEFAULT '',
                    api_key_hash TEXT NOT NULL DEFAULT '',
                    api_key_display TEXT NOT NULL DEFAULT '',
                    api_key_remark TEXT NOT NULL DEFAULT '',
                    request_id TEXT NOT NULL DEFAULT '',
                    input_tokens INTEGER NOT NULL DEFAULT 0,
                    output_tokens INTEGER NOT NULL DEFAULT 0,
                    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
                    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                    cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                    total_tokens INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL
                );
                PRAGMA user_version = 2;
                "#,
        )
        .unwrap();
    connection
}

pub(super) fn sample_record(id: &str, timestamp: &str, model: &str) -> UsageRecord {
    UsageRecord {
        id: id.to_string(),
        row_id: None,
        timestamp: timestamp.to_string(),
        latency_ms: 100,
        ttft_ms: Some(20),
        source: "source".to_string(),
        source_display: String::new(),
        auth_index: "auth".to_string(),
        failed: false,
        canceled: false,
        failure_status: 0,
        failure_body: String::new(),
        provider: "openai".to_string(),
        api_group_key: "hash".to_string(),
        model: model.to_string(),
        response_model: String::new(),
        cost: None,
        alias: String::new(),
        client_ip: None,
        x_forwarded_for: None,
        user_agent: None,
        reasoning_effort: "high".to_string(),
        service_tier: String::new(),
        response_service_tier: String::new(),
        executor_type: String::new(),
        endpoint: "POST /v1/responses".to_string(),
        auth_type: "oauth".to_string(),
        api_key_hash: "hash".to_string(),
        api_key_display: "12••••".to_string(),
        api_key_remark: "Built-in key".to_string(),
        request_id: id.to_string(),
        generate: true,
        cached_tokens: 2,
        collector_source: "test".to_string(),
        tokens: UsageTokenStats {
            input_tokens: 10,
            output_tokens: 20,
            reasoning_tokens: 5,
            cache_read_tokens: 2,
            cache_creation_tokens: 0,
            total_tokens: 30,
        },
    }
}

#[test]
fn masks_api_keys_without_exposing_the_full_value() {
    assert_eq!(mask_api_key("123456"), "12••••");
    assert_eq!(mask_api_key("sk-1234567890"), "sk-1••••7890");
}

#[test]
fn upstream_filter_uses_exact_identity_and_keeps_legacy_routes_separate() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    let config = GuiConfigFile::default();
    let mut records = Vec::new();
    for (index, (auth, provider)) in [("AccountA", "codex"), ("accounta", "codex"), ("", "claude"), ("", "gemini")].into_iter().enumerate() {
        let mut record = sample_record(&format!("upstream-{index}"), "2026-10-11T00:00:00Z", "model");
        record.auth_index = auth.to_string();
        record.provider = provider.to_string();
        record.source = "sk-shared-upstream-secret-for-test".to_string();
        records.push(record);
    }
    insert_usage_records(&mut connection, &records).unwrap();
    let all = load_usage_analysis(&connection, &UsageQuery::default(), &config).unwrap();
    assert_eq!(all.upstreams.len(), 4);
    for upstream in all.upstreams {
        let query = UsageQuery { upstream: Some(upstream.category.key.clone()), ..Default::default() };
        let page = load_usage_events(&connection, &query, &config).unwrap();
        let overview = load_usage_overview(&connection, &query).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(overview.total_requests, 1);
        if !page.items[0].auth_index.is_empty() {
            assert_eq!(page.items[0].source_display, upstream.category.label);
        }
        assert!(!page.items[0].source_display.contains("secret"));
        assert!(!upstream.category.key.contains("secret"));
        assert!(!upstream.category.label.contains("secret"));
    }
    let missing = UsageQuery { upstream: Some("auth:unknown".to_string()), ..Default::default() };
    assert_eq!(load_usage_events(&connection, &missing, &config).unwrap().total, 0);
}

#[test]
fn usage_key_labels_follow_current_remarks_without_changing_identity_or_totals() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    let key = "test-client-key-for-usage-labels";
    let mut config = GuiConfigFile::default();
    config.api_keys = vec![crate::GuiApiKeyEntry {
        key: key.to_string(),
        remark: "Codex".to_string(),
    }];
    let mut old = sample_record("old-label", "2026-10-10T00:00:00Z", "model");
    old.api_key_hash = hash_text(key);
    old.api_key_remark = "ZCODE".to_string();
    let mut recent = old.clone();
    recent.id = "new-label".to_string();
    recent.request_id = "new-label".to_string();
    recent.timestamp = "2026-10-11T00:00:00Z".to_string();
    recent.api_key_remark = "Zcode".to_string();
    insert_usage_records(&mut connection, &[old, recent]).unwrap();
    let query = UsageQuery {
        api_key_hash: Some(hash_text(key)),
        ..Default::default()
    };
    for remark in ["Codex", "Renamed", ""] {
        config.api_keys[0].remark = remark.to_string();
        let analysis = load_usage_analysis(&connection, &query, &config).unwrap();
        let events = load_usage_events(&connection, &query, &config).unwrap();
        assert_eq!(analysis.api_keys.len(), 1);
        let category = &analysis.api_keys[0];
        assert_eq!(category.key, hash_text(key));
        assert_eq!(category.requests, 2);
        assert_eq!(
            category.label,
            if remark.is_empty() { mask_api_key(key) } else { remark.to_string() }
        );
        assert_eq!(events.total, 2);
        assert!(events.items.iter().all(|item|
            item.api_key_remark == remark && item.api_key_display == mask_api_key(key)
        ));
    }
    // Deleted keys keep historical labels; reading does not rewrite stored records.
    config.api_keys.clear();
    let analysis = load_usage_analysis(&connection, &query, &config).unwrap();
    assert_eq!(analysis.api_keys[0].label, "Zcode");
    let events = load_usage_events(&connection, &query, &config).unwrap();
    assert_eq!(events.items[0].api_key_remark, "Zcode");
    assert_eq!(events.items[1].api_key_remark, "ZCODE");
}

#[test]
fn api_key_category_uses_either_remark_or_masked_key() {
    assert_eq!(
        api_key_category_label("Production".to_string(), "12••••".to_string()),
        "Production"
    );
    assert_eq!(
        api_key_category_label(String::new(), "123456".to_string()),
        "12••••"
    );
}

#[test]
fn usage_source_notes_and_request_key_notes_stay_independent() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    let mut config = GuiConfigFile::default();
    config.api_keys = vec![crate::GuiApiKeyEntry {
        key: "client-key".into(), remark: "Client note".into(),
    }];
    for (section, remark) in [("xai-api-key", "Grok API note"), ("codex-api-key", "Other API note")] {
        config.api_access_remarks.push(crate::GuiApiAccessRemark {
            provider_section: section.into(), api_key_hash: hash_text("sk-upstream-test"),
            record_hash: String::new(), remark: remark.into(),
        });
    }
    let notes = HashMap::from([("grok-file".into(), "Grok credential note".into())]);
    let mut oauth = sample_record("notes-oauth", "2026-08-27T00:00:00Z", "grok");
    oauth.provider = "grok".into();
    oauth.source = "account@example.com".into();
    oauth.auth_index = "grok-file".into();
    oauth.api_key_hash = hash_text("client-key");
    let mut api = oauth.clone();
    api.id = "notes-api".into();
    api.source = "sk-upstream-test".into();
    api.auth_index = "grok-api".into();
    let mut historical = oauth.clone();
    historical.id = "notes-historical".into();
    historical.auth_index = "retired-grok-file".into();
    insert_usage_records(&mut connection, &[oauth, api, historical]).unwrap();
    let query = UsageQuery::default();
    let analysis = load_usage_analysis_with_notes(&connection, &query, &config, &notes).unwrap();
    assert_eq!(analysis.sources.iter().find(|c| c.key == "account@example.com").unwrap().label, "Grok credential note");
    assert_eq!(analysis.sources.iter().find(|c| c.key == "sk-upstream-test").unwrap().label, "Grok API note");
    assert_eq!(analysis.api_keys[0].label, "Client note");
    assert_eq!(analysis.upstreams.iter().find(|c| c.category.key == "auth:grok-file").unwrap().category.label, "account@example.com");
    let events = load_usage_events_with_notes(&connection, &query, &config, &notes).unwrap();
    assert!(events.items.iter().all(|item| item.api_key_remark == "Client note"));
    assert_eq!(events.items.iter().find(|item| item.auth_index == "grok-file").unwrap().source_display, "account@example.com");
    let updated = HashMap::from([("grok-file".into(), "Updated note".into())]);
    let analysis = load_usage_analysis_with_notes(&connection, &query, &config, &updated).unwrap();
    assert_eq!(analysis.sources.iter().find(|c| c.key == "account@example.com").unwrap().label, "Updated note");
    assert_eq!(analysis.upstreams.iter().find(|c| c.category.key == "auth:grok-file").unwrap().category.label, "account@example.com");
    let conflicting = HashMap::from([
        ("grok-file".into(), "First note".into()),
        ("retired-grok-file".into(), "Different note".into()),
    ]);
    let analysis = load_usage_analysis_with_notes(&connection, &query, &config, &conflicting).unwrap();
    assert_eq!(analysis.sources.iter().find(|c| c.key == "account@example.com").unwrap().label, "account@example.com");
}

#[test]
fn usage_accounts_survive_shared_notes_and_missing_auth_indexes() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    let config = GuiConfigFile::default();
    let mut records = Vec::new();
    for (id, account, auth) in [
        ("first", "first@example.com", "auth-first"),
        ("second", "second@example.com", "auth-second"),
        ("legacy", "legacy@example.com", ""),
    ] {
        let mut record = sample_record(id, "2026-10-11T00:00:00Z", "model");
        record.source = account.into();
        record.auth_index = auth.into();
        record.provider = "codex".into();
        records.push(record);
    }
    insert_usage_records(&mut connection, &records).unwrap();
    let notes = HashMap::from([
        ("auth-first".into(), "Work".into()),
        ("auth-second".into(), "Work".into()),
    ]);
    let query = UsageQuery::default();
    let events = load_usage_events_with_notes(&connection, &query, &config, &notes).unwrap();
    for event in &events.items {
        assert!(event.source_display.contains(&event.source));
        if !event.auth_index.is_empty() {
            assert!(!event.source_display.contains("Work"));
        }
    }
    let analysis = load_usage_analysis_with_notes(&connection, &query, &config, &notes).unwrap();
    for event in events.items.iter().filter(|event| !event.auth_index.is_empty()) {
        let key = format!("auth:{}", event.auth_index);
        assert_eq!(analysis.upstreams.iter().find(|item| item.category.key == key).unwrap().category.label, event.source_display);
    }
    let mut fallback = sample_record("client-fallback", "2026-10-11T00:00:00Z", "model");
    fallback.source = "retired-client-key".into();
    fallback.api_key_hash = hash_text(&fallback.source);
    fallback.auth_index.clear();
    fallback.provider = "codex".into();
    insert_usage_records(&mut connection, &[fallback]).unwrap();
    let events = load_usage_events_with_notes(&connection, &query, &config, &notes).unwrap();
    assert_eq!(events.items.iter().find(|event| event.source == "retired-client-key").unwrap().source_display, "codex");
}

#[test]
fn usage_source_prefers_api_access_remark_and_masks_secret_fallbacks() {
    let key = "sk-1234567890abcdefghijklmnopqrstuvwxyz";
    let mut config = GuiConfigFile::default();
    config.api_access_remarks.push(crate::GuiApiAccessRemark {
        provider_section: "codex-api-key".to_string(),
        api_key_hash: hash_text(key),
        record_hash: String::new(),
        remark: "Production".to_string(),
    });

    assert_eq!(usage_source_display(&config, "codex", key), "Production");
    assert_eq!(
        usage_source_display(&GuiConfigFile::default(), "codex", key),
        "sk-1••••wxyz"
    );
    assert_eq!(
        usage_source_display(&config, "codex", "account@example.com"),
        "account@example.com"
    );
}

#[test]
fn usage_source_masks_shared_keys_with_different_record_remarks() {
    let key = "sk-1234567890abcdefghijklmnopqrstuvwxyz";
    let mut config = GuiConfigFile::default();
    for (record_hash, remark) in [
        ("a".repeat(64), "Production"),
        ("b".repeat(64), "Test"),
    ] {
        config.api_access_remarks.push(crate::GuiApiAccessRemark {
            provider_section: "codex-api-key".to_string(),
            api_key_hash: hash_text(key),
            record_hash,
            remark: remark.to_string(),
        });
    }

    assert_eq!(
        usage_source_display(&config, "codex", key),
        "sk-1••••wxyz"
    );
}

#[test]
fn local_hour_key_uses_year_month_day_and_hour() {
    let record = sample_record("id", "2026-07-17T20:30:00+08:00", "model");
    assert_eq!(record_local_hour(&record).len(), "2026-07-17-20".len());
}

#[test]
fn normalizes_queue_records_without_persisting_secrets_or_headers() {
    let config = GuiConfigFile {
        locale: "zh-CN".to_string(),
        port: 8317,
        allow_lan: false,
        host: "127.0.0.1".to_string(),
        run_on_startup: false,
        start_core_on_launch: true,
        silent_start: false,
        close_behavior: crate::WindowsCloseBehavior::Ask,
        default_terminal: crate::DEFAULT_AGENT_TERMINAL.to_string(),
        window_width: None,
        window_height: None,
        window_x: None,
        window_y: None,
        auth_dir: String::new(),
        auth_dir_user_selected: false,
        image_generation_user_selected: false,
        api_keys: Vec::new(),
        api_access_remarks: Vec::new(),
        management_secret_key: "123456".to_string(),
        management_secret_key_unmanaged: false,
        debug: false,
        update_channel: "stable".to_string(),
        commercial_mode: false,
        logging_to_file: false,
        logs_max_total_size_mb: crate::DEFAULT_LOGS_MAX_TOTAL_SIZE_MB,
        error_logs_max_files: crate::DEFAULT_ERROR_LOGS_MAX_FILES,
        usage_statistics_enabled: true,
        usage_statistics_disabled: None,
        redis_usage_queue_retention_seconds: crate::DEFAULT_REDIS_USAGE_QUEUE_RETENTION_SECONDS,
        request_log: false,
        plugins_enabled: false,
        routing_strategy: "round-robin".to_string(),
        proxy_url: String::new(),
        proxy_override: false,
        download_source: VersionDownloadSource::Github,
        custom_download_mirrors: Vec::new(),
        active_custom_download_mirror: String::new(),
        prefer_gitcode_downloads: false,
        routing_session_affinity: false,
        routing_session_affinity_ttl: String::new(),
        disable_cooling: crate::DEFAULT_DISABLE_COOLING,
        request_retry: crate::DEFAULT_REQUEST_RETRY,
        max_retry_credentials: crate::DEFAULT_MAX_RETRY_CREDENTIALS,
        max_retry_interval: crate::DEFAULT_MAX_RETRY_INTERVAL,
        transient_error_cooldown_seconds: crate::DEFAULT_TRANSIENT_ERROR_COOLDOWN_SECONDS,
        streaming_bootstrap_retries: crate::DEFAULT_STREAMING_BOOTSTRAP_RETRIES,
        reverse_proxy: None,
        auto_update: crate::AutoUpdateSettings::default(),
    };
    let record = normalize_usage_record(
        serde_json::json!({
            "timestamp": "2026-07-17T20:30:00+08:00",
            "request_id": "request-1",
            "api_key": "secret-client-key",
            "response_headers": { "authorization": ["secret-upstream-token"] },
            "model": "gpt-test",
            "tokens": {
                "input_tokens": 10,
                "output_tokens": 20,
                "cached_tokens": 7,
                "cache_read_tokens": 5,
                "cache_creation_tokens": 2
            }
        }),
        &config,
    )
    .unwrap();
    let rendered = serde_json::to_string(&record).unwrap();

    assert!(!rendered.contains("secret-client-key"));
    assert!(!rendered.contains("secret-upstream-token"));
    assert_eq!(record.tokens.total_tokens, 30);
    assert_eq!(record.tokens.cache_read_tokens, 5);
    assert!(!record.api_key_hash.is_empty());
}

#[test]
fn client_agent_queue_sqlite_ui_and_export_roundtrip_keep_only_safe_identity() {
    let root = test_root("client-agent-roundtrip");
    let mut connection = open_test_database(&root);
    let config = GuiConfigFile::default();
    let raw = "OpenClaw/2026.11.19 (/home/private; person@example.test; token=private-value)";
    let record = normalize_usage_record(
        serde_json::json!({
            "request_id": "client-agent-roundtrip", "timestamp": "2026-11-19T08:00:00Z",
            "user_agent": raw, "client_ip": "192.0.2.1", "x_forwarded_for": "192.0.2.2",
            "model": "claude-test", "provider": "codex"
        }),
        &config,
    )
    .unwrap();
    insert_usage_records(&mut connection, &[record]).unwrap();
    let stored: String = connection
        .query_row("SELECT user_agent FROM usage_events LIMIT 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stored, raw);
    let page = load_usage_events(&connection, &UsageQuery::default(), &config).unwrap();
    drop(connection);
    let value = serde_json::to_value(&page.items[0]).unwrap();
    assert_eq!(value["client_agent"], "openclaw");
    for key in ["user_agent", "client_ip", "x_forwarded_for"] {
        assert!(value.get(key).is_none());
    }
    let text = value.to_string();
    for private in [
        "/home/private",
        "person@example.test",
        "private-value",
        "192.0.2.",
    ] {
        assert!(!text.contains(private));
    }
    let sdk = normalize_usage_record(serde_json::json!({"request_id": "sdk", "user_agent": "python-httpx/0.28 token=secret"}), &config).unwrap();
    assert_eq!(serde_json::to_value(sdk).unwrap()["client_agent"], "other");
    let missing = normalize_usage_record(serde_json::json!({"request_id": "legacy", "provider": "codex", "model": "claude-code"}), &config).unwrap();
    assert!(serde_json::to_value(missing)
        .unwrap()
        .get("client_agent")
        .is_none());
    let injected = normalize_usage_record(
        serde_json::json!({"request_id": "not-header", "client_agent": "openclaw"}),
        &config,
    )
    .unwrap();
    assert!(serde_json::to_value(injected)
        .unwrap()
        .get("client_agent")
        .is_none());
    let imported: UsageRecord = serde_json::from_value(value).unwrap();
    assert_eq!(
        serde_json::to_value(imported).unwrap()["client_agent"],
        "openclaw"
    );
    let mut legacy = serde_json::to_value(&page.items[0]).unwrap();
    legacy.as_object_mut().unwrap().remove("client_agent");
    let legacy: UsageRecord = serde_json::from_value(legacy).unwrap();
    assert!(serde_json::to_value(legacy)
        .unwrap()
        .get("client_agent")
        .is_none());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn normalizes_response_model_when_present_and_defaults_when_missing() {
    let config = GuiConfigFile::default();
    for (response_model, expected) in [
        (None, ""),
        (Some(serde_json::json!(null)), ""),
        (Some(serde_json::json!("  ")), ""),
        (
            Some(serde_json::json!(" gemini-3.8-flash ")),
            "gemini-3.8-flash",
        ),
    ] {
        let mut value = serde_json::json!({
            "request_id": "response-model-normalization",
            "model": "gemini-3.8-flash-high",
            "alias": "client-alias"
        });
        if let Some(response_model) = response_model {
            value["response_model"] = response_model;
        }
        let record = normalize_usage_record(value, &config).unwrap();

        assert_eq!(record.response_model, expected);
        assert_eq!(record.model, "gemini-3.8-flash-high");
        assert_eq!(record.alias, "client-alias");
        assert_eq!(
            serde_json::to_value(&record).unwrap()["response_model"],
            expected
        );
    }
}

#[test]
fn response_model_json_roundtrip_accepts_legacy_records_without_the_field() {
    let mut record = sample_record("response-json", "2026-07-17T20:30:00+08:00", "gpt-a");
    record.response_model = "gpt-upstream".to_string();
    let mut encoded = serde_json::to_value(&record).unwrap();
    let decoded: UsageRecord = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(decoded.response_model, "gpt-upstream");

    encoded.as_object_mut().unwrap().remove("response_model");
    let legacy: UsageRecord = serde_json::from_value(encoded).unwrap();
    assert!(legacy.response_model.is_empty());
    assert_eq!(legacy.model, "gpt-a");
}

#[test]
fn response_model_survives_sqlite_roundtrip() {
    let root = test_root("response-model-roundtrip");
    let mut connection = open_test_database(&root);
    let mut record = sample_record(
        "response-model-roundtrip",
        "2026-07-17T20:30:00+08:00",
        "gemini-alias",
    );
    record.response_model = "gemini-3.8-flash-high".to_string();
    insert_usage_records(&mut connection, &[record]).unwrap();
    let page = load_usage_events(
        &connection,
        &UsageQuery::default(),
        &GuiConfigFile::default(),
    )
    .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].response_model, "gemini-3.8-flash-high");
    assert_eq!(page.items[0].model, "gemini-alias");
    assert_eq!(page.items[0].tokens.total_tokens, 30);
    assert_eq!(
        serde_json::to_value(&page.items[0]).unwrap()["response_model"],
        "gemini-3.8-flash-high"
    );
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn response_model_migration_preserves_v5_records_and_is_idempotent() {
    let root = test_root("response-model-v6-migration");
    let mut connection = open_test_database(&root);
    let record = sample_record("legacy-v5", "2026-07-17T20:30:00+08:00", "gpt-a");
    insert_usage_records(&mut connection, &[record]).unwrap();
    connection
        .execute_batch(
            "ALTER TABLE usage_events DROP COLUMN response_model; PRAGMA user_version = 5;",
        )
        .unwrap();
    assert!(!usage_table_columns(&connection, "usage_events")
        .unwrap()
        .contains("response_model"));
    drop(connection);

    initialize_usage_storage_at(&root).unwrap();
    let mut connection = open_usage_database_at(&root).unwrap();
    let config = GuiConfigFile::default();
    let legacy_page = load_usage_events(&connection, &UsageQuery::default(), &config).unwrap();
    assert_eq!(legacy_page.total, 1);
    assert!(legacy_page.items[0].response_model.is_empty());
    assert_eq!(legacy_page.items[0].tokens.total_tokens, 30);

    let mut record = sample_record("new-v6", "2026-07-17T20:31:00+08:00", "gpt-b");
    record.response_model = "gpt-upstream".to_string();
    insert_usage_records(&mut connection, &[record]).unwrap();
    drop(connection);

    initialize_usage_storage_at(&root).unwrap();
    let connection = open_usage_database_at(&root).unwrap();
    let page = load_usage_events(&connection, &UsageQuery::default(), &config).unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.items[0].response_model, "gpt-upstream");
    assert!(page.items[1].response_model.is_empty());
    assert_eq!(
        connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        USAGE_DATABASE_SCHEMA_VERSION
    );
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn preserves_explicit_cache_read_and_only_backfills_missing_alias() {
    let config = GuiConfigFile::default();
    let explicit = normalize_usage_record(
        serde_json::json!({
            "request_id": "explicit-cache-read",
            "tokens": {
                "input_tokens": 100,
                "cached_tokens": 10,
                "cache_read_tokens": 5,
                "cache_creation_tokens": 2,
                "total_tokens": 100
            }
        }),
        &config,
    )
    .unwrap();
    assert_eq!(explicit.tokens.cache_read_tokens, 5);

    let legacy = normalize_usage_record(
        serde_json::json!({
            "request_id": "legacy-cache-alias",
            "tokens": {
                "input_tokens": 100,
                "cached_tokens": 10,
                "cache_creation_tokens": 2,
                "total_tokens": 100
            }
        }),
        &config,
    )
    .unwrap();
    assert_eq!(legacy.tokens.cache_read_tokens, 10);
}

#[test]
fn normalizes_claude_input_to_include_cache_tokens() {
    let record = normalize_usage_record(
        serde_json::json!({
            "executor_type": "ClaudeExecutor",
            "provider": "anthropic",
            "request_id": "claude-cache-rate",
            "tokens": {
                "input_tokens": 100,
                "output_tokens": 20,
                "cache_read_tokens": 600,
                "cache_creation_tokens": 20,
                "total_tokens": 120
            }
        }),
        &GuiConfigFile::default(),
    )
    .unwrap();

    assert_eq!(record.tokens.input_tokens, 720);
    assert_eq!(record.tokens.total_tokens, 740);
    assert_eq!(record.tokens.cache_read_tokens, 600);
}

#[test]
fn legacy_claude_identity_uses_keeper_missing_cache_contract() {
    let record = normalize_usage_record(
        serde_json::json!({
            "provider": "anthropic",
            "auth_type": "oauth",
            "request_id": "claude-inclusive",
            "tokens": {
                "input_tokens": 720,
                "output_tokens": 20,
                "cache_read_tokens": 600,
                "cache_creation_tokens": 20,
                "total_tokens": 740
            }
        }),
        &GuiConfigFile::default(),
    )
    .unwrap();
    assert_eq!(record.tokens.input_tokens, 1_340);
    assert_eq!(record.tokens.total_tokens, 1_360);
}

#[test]
fn unresolved_executors_only_use_provider_for_oauth() {
    for executor in ["", "unknown", "FutureExecutor"] {
        for auth_type in ["", "apikey", "api_key", "unknown", " OAUTH "] {
            let record = normalize_usage_record(
                serde_json::json!({
                    "request_id": "unresolved-executor",
                    "executor_type": executor,
                    "provider": "anthropic",
                    "auth_type": auth_type,
                    "auth_index": "missing-identity",
                    "tokens": {
                        "input_tokens": 100,
                        "output_tokens": 20,
                        "cache_read_tokens": 30,
                        "total_tokens": 120
                    }
                }),
                &GuiConfigFile::default(),
            )
            .unwrap();
            let expected_input = if auth_type.trim().eq_ignore_ascii_case("oauth") {
                130
            } else {
                100
            };
            assert_eq!(
                record.tokens.input_tokens, expected_input,
                "{executor}/{auth_type}"
            );
            assert_eq!(
                record.tokens.total_tokens,
                expected_input + 20,
                "{executor}/{auth_type}"
            );
        }
    }
}

#[test]
fn codex_cached_only_records_preserve_total_with_missing_or_zero_read() {
    for explicit_read in [false, true] {
        let mut tokens = serde_json::json!({
            "input_tokens": 0,
            "output_tokens": 0,
            "reasoning_tokens": 0,
            "cached_tokens": 30,
            "cache_creation_tokens": 0,
            "total_tokens": 30
        });
        if explicit_read {
            tokens["cache_read_tokens"] = serde_json::json!(0);
        }
        let record = normalize_usage_record(
            serde_json::json!({
                "request_id": "codex-cached-only",
                "executor_type": "CodexExecutor",
                "tokens": tokens
            }),
            &GuiConfigFile::default(),
        )
        .unwrap();
        assert_eq!(
            record.tokens.total_tokens, 30,
            "explicit_read={explicit_read}"
        );
        assert_eq!(record.tokens.input_tokens, 0);
        assert_eq!(record.tokens.output_tokens, 0);
        assert_eq!(
            record.tokens.cache_read_tokens,
            if explicit_read { 0 } else { 30 }
        );
    }
}

#[test]
fn clamped_contract_fields_do_not_rewrite_nonzero_total() {
    for executor in ["ClaudeExecutor", "GeminiExecutor", "CodexExecutor"] {
        for field in [
            "input_tokens",
            "output_tokens",
            "reasoning_tokens",
            "cache_read_tokens",
            "cache_creation_tokens",
        ] {
            let mut tokens = serde_json::json!({
                "input_tokens": 10,
                "output_tokens": 5,
                "total_tokens": 99
            });
            tokens[field] = serde_json::json!(-1);
            let record = normalize_usage_record(
                serde_json::json!({
                    "request_id": "clamped-contract",
                    "executor_type": executor,
                    "tokens": tokens
                }),
                &GuiConfigFile::default(),
            )
            .unwrap();
            assert_eq!(record.tokens.total_tokens, 99, "{executor}/{field}");
        }
    }
}

#[test]
fn zero_total_reconciliation_respects_keeper_clamped_field_dependencies() {
    for executor in [
        "ClaudeExecutor",
        "GeminiExecutor",
        "CodexExecutor",
        "OpenAICompatExecutor",
        "KimiExecutor",
        "unknown",
    ] {
        for field in [
            "input_tokens",
            "output_tokens",
            "total_tokens",
            "reasoning_tokens",
            "cache_read_tokens",
            "cache_creation_tokens",
            "cached_tokens",
        ] {
            let mut tokens = serde_json::json!({
                "input_tokens": 10,
                "output_tokens": 5,
                "total_tokens": 0
            });
            tokens[field] = serde_json::json!(-1);
            let record = normalize_usage_record(
                serde_json::json!({
                    "request_id": "clamped-zero-fallback",
                    "executor_type": executor,
                    "tokens": tokens
                }),
                &GuiConfigFile::default(),
            )
            .unwrap();
            let expected = if matches!(field, "input_tokens" | "output_tokens" | "total_tokens")
                || (executor == "ClaudeExecutor" && field == "reasoning_tokens")
            {
                0
            } else {
                15
            };
            assert_eq!(record.tokens.total_tokens, expected, "{executor}/{field}");
        }
    }
}

#[test]
fn clamped_fields_cannot_trigger_dependent_token_folds() {
    let cases = [
        (
            "ClaudeExecutor",
            "anthropic",
            serde_json::json!({
                "input_tokens": 10, "output_tokens": 5, "cache_read_tokens": -1,
                "cache_creation_tokens": 30, "total_tokens": 99
            }),
            10,
            5,
        ),
        (
            "GeminiExecutor",
            "gemini",
            serde_json::json!({
                "input_tokens": 10, "output_tokens": -1, "reasoning_tokens": 5,
                "total_tokens": 99
            }),
            10,
            0,
        ),
        (
            "",
            "gemini",
            serde_json::json!({
                "input_tokens": -1, "output_tokens": 5, "reasoning_tokens": 10,
                "total_tokens": 15
            }),
            0,
            5,
        ),
        (
            "OpenAICompatExecutor",
            "openai",
            serde_json::json!({
                "input_tokens": -1, "output_tokens": 5, "reasoning_tokens": 10,
                "total_tokens": 15
            }),
            0,
            5,
        ),
    ];
    for (executor, provider, tokens, input, output) in cases {
        let record = normalize_usage_record(
            serde_json::json!({
                "request_id": "clamped-fold",
                "executor_type": executor,
                "provider": provider,
                "auth_type": "oauth",
                "tokens": tokens
            }),
            &GuiConfigFile::default(),
        )
        .unwrap();
        assert_eq!(record.tokens.input_tokens, input, "{executor}/{provider}");
        assert_eq!(record.tokens.output_tokens, output, "{executor}/{provider}");
    }
}

#[test]
fn clamped_cache_read_is_not_backfilled_from_cached_alias() {
    for executor in ["CodexExecutor", "KimiExecutor", "unknown"] {
        let record = normalize_usage_record(
            serde_json::json!({
                "request_id": "clamped-cache-alias",
                "executor_type": executor,
                "tokens": {
                    "input_tokens": 100,
                    "output_tokens": 20,
                    "cache_read_tokens": -1,
                    "cached_tokens": 30,
                    "total_tokens": 120
                }
            }),
            &GuiConfigFile::default(),
        )
        .unwrap();
        assert_eq!(record.tokens.cache_read_tokens, 0, "{executor}");
    }
}

#[test]
fn unknown_producers_preserve_nonzero_parent_token_fields() {
    let record = normalize_usage_record(
        serde_json::json!({
            "provider": "custom",
            "request_id": "unknown-cache-shape",
            "tokens": {
                "input_tokens": 100,
                "output_tokens": 20,
                "cache_read_tokens": 600,
                "total_tokens": 120
            }
        }),
        &GuiConfigFile::default(),
    )
    .unwrap();
    assert_eq!(record.tokens.input_tokens, 100);
    assert_eq!(record.tokens.total_tokens, 120);
    assert_eq!(record.tokens.cache_read_tokens, 600);
}

#[test]
fn filters_usage_control_messages_before_inbox() {
    assert!(is_ignorable_usage_message(""));
    assert!(is_ignorable_usage_message("  null\n"));
    assert!(is_ignorable_usage_message(r#"{"refresh":true}"#));
    assert!(is_ignorable_usage_message(
        r#"{ "support_refresh" : true }"#
    ));
    assert!(!is_ignorable_usage_message(r#"{"refresh":false}"#));
    assert!(!is_ignorable_usage_message(
        r#"{"refresh":true,"request_id":"usage"}"#
    ));
    assert!(!is_ignorable_usage_message(r#"{"request_id":"usage"}"#));
    assert!(!is_ignorable_usage_message("not-json"));

    let root = test_root("usage-control-messages");
    initialize_usage_storage_at(&root).unwrap();
    let config = GuiConfigFile::default();
    let inserted = persist_queue_items_from_source(
        &root,
        HTTP_USAGE_QUEUE_SOURCE,
        vec![
            serde_json::json!({"refresh": true}),
            serde_json::json!({"support_refresh": true}),
            serde_json::json!({
                "request_id": "real-usage",
                "provider": "codex",
                "model": "gpt-test"
            }),
        ],
        &config,
    )
    .unwrap();
    assert_eq!(inserted.inserted, 1);
    let connection = open_usage_database_at(&root).unwrap();
    let inbox_count = connection
        .query_row("SELECT COUNT(*) FROM usage_inbox", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    let event_count = connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(inbox_count, 1);
    assert_eq!(event_count, 1);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rejects_usage_messages_without_request_id() {
    let root = test_root("usage-missing-request-id");
    initialize_usage_storage_at(&root).unwrap();
    let mut connection = open_usage_database_at(&root).unwrap();
    enqueue_usage_queue_items(
        &mut connection,
        "redis_subscribe:usage",
        vec![serde_json::json!({
            "provider": "codex",
            "model": "gpt-test"
        })],
    )
    .unwrap();
    let inserted = process_usage_inbox(&mut connection, &GuiConfigFile::default()).unwrap();
    let event_count = connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    let status = connection
        .query_row("SELECT status FROM usage_inbox", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(inserted.inserted, 0);
    assert_eq!(event_count, 0);
    assert_eq!(status, "decode_failed");
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persists_successful_health_checks_and_zero_token_websocket_events() {
    let root = test_root("queue-events-without-generation");
    initialize_usage_storage_at(&root).unwrap();
    let config = GuiConfigFile::default();
    let inserted = persist_queue_items_from_source(
        &root,
        HTTP_USAGE_QUEUE_SOURCE,
        vec![
            serde_json::json!({
                "timestamp": "2026-07-29T10:00:00+08:00",
                "request_id": "cherry-health-check",
                "generate": false,
                "failed": false,
                "provider": "openai",
                "model": "gpt-test",
                "endpoint": "POST /v1/chat/completions",
                "tokens": {
                    "input_tokens": 1,
                    "output_tokens": 1,
                    "total_tokens": 2
                }
            }),
            serde_json::json!({
                "timestamp": "2026-07-29T10:00:01+08:00",
                "request_id": "websocket-zero-token",
                "failed": false,
                "provider": "codex",
                "model": "gpt-test",
                "executor_type": "CodexWebsocketsExecutor",
                "tokens": {
                    "input_tokens": 0,
                    "output_tokens": 0,
                    "total_tokens": 0
                }
            }),
        ],
        &config,
    )
    .unwrap();
    let connection = open_usage_database_at(&root).unwrap();
    let events = load_usage_events(
        &connection,
        &UsageQuery {
            failed: Some(false),
            ..UsageQuery::default()
        },
        &config,
    )
    .unwrap();

    assert_eq!(inserted.inserted, 2);
    assert_eq!(events.total, 2);
    assert!(events.items.iter().all(|event| !event.failed));
    assert!(events
        .items
        .iter()
        .any(|event| event.request_id == "cherry-health-check"));
    assert!(events
        .items
        .iter()
        .any(|event| event.request_id == "websocket-zero-token"));
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn persists_failure_details_and_excludes_client_cancellations_from_failures() {
    let root = test_root("usage-failure-details");
    initialize_usage_storage_at(&root).unwrap();
    let config = GuiConfigFile::default();
    persist_queue_items_from_source(
        &root,
        HTTP_USAGE_QUEUE_SOURCE,
        vec![
            serde_json::json!({
                "timestamp": "2026-07-29T10:00:00+08:00",
                "request_id": "success",
                "failed": false,
                "provider": "antigravity",
                "model": "gemini-test"
            }),
            serde_json::json!({
                "timestamp": "2026-07-29T10:00:01+08:00",
                "request_id": "upstream-failure",
                "failed": true,
                "provider": "antigravity",
                "model": "gemini-test",
                "fail": {
                    "status_code": 429,
                    "body": { "error": { "message": "quota exhausted" } }
                }
            }),
            serde_json::json!({
                "timestamp": "2026-07-29T10:00:02+08:00",
                "request_id": "client-canceled",
                "failed": true,
                "provider": "antigravity",
                "model": "gemini-test",
                "fail": {
                    "status_code": 499,
                    "body": "context canceled"
                }
            }),
        ],
        &config,
    )
    .unwrap();

    let connection = open_usage_database_at(&root).unwrap();
    let overview = load_usage_overview(&connection, &UsageQuery::default()).unwrap();
    let failures = load_usage_events(
        &connection,
        &UsageQuery {
            failed: Some(true),
            ..UsageQuery::default()
        },
        &config,
    )
    .unwrap();
    let cancellations = load_usage_events(
        &connection,
        &UsageQuery {
            canceled: Some(true),
            ..UsageQuery::default()
        },
        &config,
    )
    .unwrap();

    assert_eq!(overview.total_requests, 3);
    assert_eq!(overview.success_count, 1);
    assert_eq!(overview.failure_count, 1);
    assert_eq!(overview.canceled_count, 1);
    assert_eq!(overview.success_rate, 50.0);
    assert_eq!(failures.total, 1);
    assert_eq!(failures.items[0].request_id, "upstream-failure");
    assert_eq!(failures.items[0].failure_status, 429);
    assert!(failures.items[0].failure_body.contains("quota exhausted"));
    assert_eq!(cancellations.total, 1);
    assert_eq!(cancellations.items[0].request_id, "client-canceled");
    assert!(cancellations.items[0].canceled);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sqlite_storage_uses_wal_and_reference_busy_timeout() {
    let root = test_root("sqlite-pragmas");
    let connection = open_test_database(&root);
    let journal_mode = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
        .unwrap();
    let busy_timeout = connection
        .query_row("PRAGMA busy_timeout", [], |row| row.get::<_, i64>(0))
        .unwrap();
    let foreign_keys = connection
        .query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
        .unwrap();

    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    assert_eq!(busy_timeout, 5_000);
    assert_eq!(foreign_keys, 1);
    assert!(root.join(USAGE_DATABASE_FILE).is_file());
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_v2_database_is_backed_up_and_migrated_once() {
    let root = test_root("keeper-v3-migration");
    let connection = create_legacy_v2_database(&root);
    connection
        .execute(
            r#"
                INSERT INTO usage_events (
                    event_key, timestamp, timestamp_ms, local_hour, latency_ms, ttft_ms,
                    source, auth_index, failed, provider, model, alias, reasoning_effort,
                    service_tier, response_service_tier, executor_type, endpoint, auth_type,
                    api_key_hash, api_key_display, api_key_remark, request_id,
                    input_tokens, output_tokens, reasoning_tokens, cache_read_tokens,
                    cache_creation_tokens, total_tokens, created_at
                ) VALUES (
                    'request-1', '2026-07-17T20:30:00+08:00', 1784291400000,
                    '2026-07-17-20', 100, 20, 'source', 'auth', 0, 'openai',
                    'gpt-test', 'alias-test', 'high', '', '', '',
                    'POST /v1/responses', 'oauth', 'legacy-hash', '12••••',
                    'Legacy key', 'request-1', 10, 20, 5, 2, 3, 30,
                    '2026-07-17T20:30:01+08:00'
                )
                "#,
            [],
        )
        .unwrap();
    drop(connection);

    initialize_usage_storage_at(&root).unwrap();
    initialize_usage_storage_at(&root).unwrap();
    let connection = open_usage_database_at(&root).unwrap();
    let user_version = connection
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .unwrap();
    let response_model_column = usage_table_columns(&connection, "usage_events")
        .unwrap()
        .contains("response_model");
    let migrated = connection
        .query_row(
            r#"
                SELECT COUNT(*), SUM(total_tokens), api_group_key, model_alias,
                       cached_tokens, collector_source
                FROM usage_events
                "#,
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                ))
            },
        )
        .unwrap();
    let marker = connection
        .query_row(
            "SELECT value FROM usage_metadata WHERE key = ?1",
            params![USAGE_DATABASE_MIGRATION_KEY],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    let backups = fs::read_dir(root.join(USAGE_BACKUP_DIR_NAME))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    assert_eq!(user_version, USAGE_DATABASE_SCHEMA_VERSION);
    assert!(response_model_column);
    assert_eq!(migrated.0, 1);
    assert_eq!(migrated.1, 30);
    assert_eq!(migrated.2, "legacy-hash");
    assert_eq!(migrated.3.as_deref(), Some("alias-test"));
    assert_eq!(migrated.4, 5);
    assert_eq!(migrated.5, "legacy_migration");
    assert!(!marker.is_empty());
    assert_eq!(backups.len(), 1);

    let duplicate_inserted = connection
        .execute(
            r#"
                INSERT INTO usage_events (
                    event_key, timestamp, timestamp_ms, local_hour, created_at
                ) VALUES (
                    'request-1', '2026-07-17T20:31:00+08:00', 1784291460000,
                    '2026-07-17-20', '2026-07-17T20:31:01+08:00'
                )
                "#,
            [],
        )
        .unwrap();
    assert_eq!(duplicate_inserted, 1);
    let duplicate_count = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_events WHERE event_key = 'request-1'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(duplicate_count, 2);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn failure_detail_migration_backfills_processed_inbox_rows_once() {
    let root = test_root("failure-detail-v4-migration");
    let mut connection = open_test_database(&root);
    let mut record = sample_record(
        "legacy-canceled",
        "2026-07-17T20:30:00+08:00",
        "gemini-test",
    );
    record.failed = true;
    insert_usage_records(&mut connection, &[record]).unwrap();
    connection
        .execute(
            r#"
                INSERT INTO usage_inbox (
                    source, message_hash, raw_message, status, attempt_count,
                    usage_event_key, received_at, processed_at, created_at, updated_at
                ) VALUES (
                    'test', 'legacy-canceled-hash', ?1, 'processed', 1,
                    'legacy-canceled', ?2, ?2, ?2, ?2
                )
                "#,
            params![
                serde_json::json!({
                    "request_id": "legacy-canceled",
                    "failed": true,
                    "fail": {
                        "status_code": 499,
                        "body": "client closed request"
                    }
                })
                .to_string(),
                Local::now().to_rfc3339(),
            ],
        )
        .unwrap();
    connection
        .execute(
            "DELETE FROM usage_metadata WHERE key = ?1",
            params![USAGE_FAILURE_MIGRATION_KEY],
        )
        .unwrap();
    drop(connection);

    initialize_usage_storage_at(&root).unwrap();
    initialize_usage_storage_at(&root).unwrap();
    let connection = open_usage_database_at(&root).unwrap();
    let migrated = connection
        .query_row(
            r#"
                SELECT canceled, failure_status, failure_body
                FROM usage_events
                WHERE event_key = 'legacy-canceled'
                "#,
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .unwrap();
    let markers = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_metadata WHERE key = ?1",
            params![USAGE_FAILURE_MIGRATION_KEY],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();

    assert_eq!(migrated.0, 1);
    assert_eq!(migrated.1, 499);
    assert_eq!(migrated.2, "client closed request");
    assert_eq!(markers, 1);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn durable_inbox_recovers_valid_rows_and_isolates_malformed_rows() {
    let root = test_root("durable-inbox");
    initialize_usage_storage_at(&root).unwrap();
    let mut connection = open_usage_database_at(&root).unwrap();
    enqueue_usage_queue_items(
        &mut connection,
        "http_pull",
        vec![
            serde_json::json!({
                "timestamp": "2026-07-17T20:30:00+08:00",
                "request_id": "request-1",
                "model": "gpt-test",
                "tokens": { "input_tokens": 10, "output_tokens": 20 }
            }),
            serde_json::json!("not-an-object"),
        ],
    )
    .unwrap();
    drop(connection);

    let mut connection = open_usage_database_at(&root).unwrap();
    let inserted = process_usage_inbox(&mut connection, &GuiConfigFile::default()).unwrap();
    let event_count = connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    let processed_count = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_inbox WHERE status = 'processed'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    let failed_count = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_inbox WHERE status = 'decode_failed'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();

    assert_eq!(inserted.inserted, 1);
    assert_eq!(event_count, 1);
    assert_eq!(processed_count, 1);
    assert_eq!(failed_count, 1);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn durable_inbox_preserves_multiple_events_with_same_request_id() {
    let root = test_root("durable-inbox-duplicate-request-id");
    initialize_usage_storage_at(&root).unwrap();
    let mut connection = open_usage_database_at(&root).unwrap();
    enqueue_usage_queue_items(
        &mut connection,
        "redis_subscribe:usage",
        vec![
            serde_json::json!({
                "timestamp": "2026-07-17T20:30:00+08:00",
                "request_id": "persistent-connection",
                "model": "gpt-first",
                "tokens": { "input_tokens": 10, "output_tokens": 20, "total_tokens": 30 }
            }),
            serde_json::json!({
                "timestamp": "2026-07-17T20:31:00+08:00",
                "request_id": "persistent-connection",
                "model": "gpt-second",
                "tokens": { "input_tokens": 30, "output_tokens": 40, "total_tokens": 70 }
            }),
        ],
    )
    .unwrap();

    let inserted = process_usage_inbox(&mut connection, &GuiConfigFile::default()).unwrap();
    assert_eq!(inserted.inserted, 2);
    let event_count = connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(event_count, 2);

    let rows = {
        let mut statement = connection
            .prepare("SELECT event_key, model, total_tokens FROM usage_events ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        rows,
        vec![
            (
                "persistent-connection".to_string(),
                "gpt-first".to_string(),
                30
            ),
            (
                "persistent-connection".to_string(),
                "gpt-second".to_string(),
                70
            ),
        ]
    );

    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn inbox_cleanup_preserves_pending_and_recent_failure_rows() {
    let root = test_root("inbox-cleanup");
    let connection = open_test_database(&root);
    let now = Local::now();
    let old_processed = (now - chrono::Duration::days(1)).to_rfc3339();
    let recent_failure = (now - chrono::Duration::days(1)).to_rfc3339();
    let old_failure = (now - chrono::Duration::days(8)).to_rfc3339();
    for (status, processed_at, updated_at) in [
        (
            "processed",
            Some(old_processed.as_str()),
            old_processed.as_str(),
        ),
        ("pending", None, old_failure.as_str()),
        (
            "decode_failed",
            Some(recent_failure.as_str()),
            recent_failure.as_str(),
        ),
        (
            "discarded",
            Some(old_failure.as_str()),
            old_failure.as_str(),
        ),
    ] {
        connection
            .execute(
                r#"
                    INSERT INTO usage_inbox (
                        source, message_hash, raw_message, status, attempt_count,
                        received_at, processed_at, created_at, updated_at
                    ) VALUES ('test', 'hash', '{}', ?1, 0, ?3, ?2, ?3, ?3)
                    "#,
                params![status, processed_at, updated_at],
            )
            .unwrap();
    }

    cleanup_usage_inbox(&connection, now).unwrap();
    let statuses = {
        let mut statement = connection
            .prepare("SELECT status FROM usage_inbox ORDER BY id")
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };

    assert_eq!(statuses, vec!["pending", "decode_failed"]);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sqlite_storage_preserves_duplicate_event_keys_transactionally() {
    let root = test_root("sqlite-duplicate-event-keys");
    let mut connection = open_test_database(&root);
    let first = sample_record("request-1", "2026-07-17T20:30:00+08:00", "gpt-test");
    let second = sample_record("request-1", "2026-07-17T20:31:00+08:00", "gpt-test-updated");

    assert_eq!(
        insert_usage_records(&mut connection, std::slice::from_ref(&first)).unwrap(),
        1
    );
    assert_eq!(insert_usage_records(&mut connection, &[second]).unwrap(), 1);
    let count = connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();

    assert_eq!(count, 2);
    let events = load_usage_events(
        &connection,
        &UsageQuery::default(),
        &GuiConfigFile::default(),
    )
    .unwrap();
    assert_eq!(events.items.len(), 2);
    assert_eq!(events.items[0].id, events.items[1].id);
    assert_ne!(events.items[0].row_id, events.items[1].row_id);
    let serialized = serde_json::to_value(&events).unwrap();
    assert!(serialized["items"][0]["row_id"].as_str().is_some());
    assert_ne!(
        serialized["items"][0]["row_id"],
        serialized["items"][1]["row_id"]
    );
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn current_v3_database_migrates_unique_event_key_without_losing_rows() {
    let root = test_root("event-key-v5-migration");
    let mut connection = open_test_database(&root);
    let table_sql = connection
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'usage_events'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    let indexes = {
        let mut statement = connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'usage_events'")
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    for index in indexes {
        connection
            .execute(
                &format!("DROP INDEX {}", quote_sqlite_identifier(&index)),
                [],
            )
            .unwrap();
    }
    connection
        .execute(
            "ALTER TABLE usage_events RENAME TO usage_events_previous",
            [],
        )
        .unwrap();
    let unique_table_sql = replace_sql_fragment_case_insensitive(
        &table_sql,
        "event_key TEXT NOT NULL,",
        "event_key TEXT NOT NULL UNIQUE,",
    )
    .unwrap();
    connection.execute_batch(&unique_table_sql).unwrap();
    connection
        .execute("DROP TABLE usage_events_previous", [])
        .unwrap();

    migrate_usage_database(&mut connection, &root).unwrap();
    connection
        .execute(
            "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, created_at) VALUES ('persistent', '2026-07-17T20:30:00+08:00', 1, '2026-07-17-20', '2026-07-17T20:30:00+08:00'), ('persistent', '2026-07-17T20:31:00+08:00', 2, '2026-07-17-20', '2026-07-17T20:31:00+08:00')",
            [],
        )
        .unwrap();
    let count = connection
        .query_row(
            "SELECT COUNT(*) FROM usage_events WHERE event_key = 'persistent'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(
        connection
            .query_row(
                "SELECT COUNT(*) FROM usage_metadata WHERE key = ?1",
                params![USAGE_EVENT_KEY_MIGRATION_KEY],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        1
    );
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_hour_and_inbox_json_are_migrated_once() {
    let root = test_root("legacy-migration");
    let events_dir = root.join(LEGACY_USAGE_EVENTS_DIR);
    let inbox_dir = root.join(LEGACY_USAGE_INBOX_DIR);
    fs::create_dir_all(&events_dir).unwrap();
    fs::create_dir_all(&inbox_dir).unwrap();
    let mut first = serde_json::to_value(sample_record(
        "request-1",
        "2026-07-17T20:30:00+08:00",
        "gpt-a",
    ))
    .unwrap();
    first.as_object_mut().unwrap().remove("response_model");
    let mut second = sample_record("request-2", "2026-07-17T20:31:00+08:00", "gpt-b");
    second.response_model = "gpt-b-upstream".to_string();
    fs::write(
        events_dir.join("2026-07-17-20.json"),
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": USAGE_SCHEMA_VERSION,
            "hour": "2026-07-17-20",
            "timezone": "+08:00",
            "records": [first]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        inbox_dir.join("pending.json"),
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": USAGE_SCHEMA_VERSION,
            "records": [second]
        }))
        .unwrap(),
    )
    .unwrap();

    initialize_usage_storage_at(&root).unwrap();
    initialize_usage_storage_at(&root).unwrap();
    let connection = open_usage_database_at(&root).unwrap();
    let count = connection
        .query_row("SELECT COUNT(*) FROM usage_events", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    let marker = connection
        .query_row(
            "SELECT value FROM usage_metadata WHERE key = ?1",
            params![LEGACY_JSON_MIGRATION_KEY],
            |row| row.get::<_, String>(0),
        )
        .unwrap();

    assert_eq!(count, 2);
    assert_eq!(marker, "2");
    let page = load_usage_events(
        &connection,
        &UsageQuery::default(),
        &GuiConfigFile::default(),
    )
    .unwrap();
    assert_eq!(page.items[0].response_model, "gpt-b-upstream");
    assert!(page.items[1].response_model.is_empty());
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sqlite_queries_filter_aggregate_and_paginate() {
    let root = test_root("sqlite-query");
    let mut connection = open_test_database(&root);
    let success = sample_record("request-1", "2026-07-17T20:30:00+08:00", "gpt-a");
    let mut failed = sample_record("request-2", "2026-07-17T21:30:00+08:00", "gpt-5.6-terra");
    failed.failed = true;
    insert_usage_records(&mut connection, &[success, failed]).unwrap();
    let query = UsageQuery {
        model: Some("GPT-5.6-TERRA".to_string()),
        failed: Some(true),
        page_size: Some(20),
        ..UsageQuery::default()
    };

    let overview = load_usage_overview(&connection, &query).unwrap();
    let config = GuiConfigFile::default();
    let analysis = load_usage_analysis(&connection, &query, &config).unwrap();
    let events = load_usage_events(&connection, &query, &config).unwrap();

    assert_eq!(overview.total_requests, 1);
    assert_eq!(overview.failure_count, 1);
    assert_eq!(overview.tps, 0.0);
    assert_eq!(overview.tps_sample_count, 0);
    assert_eq!(overview.cache_hit_rate, 0.2);
    assert!((overview.estimated_cost - 0.0002564).abs() < 0.0000001);
    assert_eq!(overview.priced_requests, 1);
    assert_eq!(overview.timeline.len(), 1);
    assert_eq!(overview.timeline[0].models.len(), 1);
    assert_eq!(overview.timeline[0].models[0].key, "gpt-5.6-terra");
    assert!(overview.timeline[0].tokens > 0);
    assert_eq!(analysis.models[0].key, "gpt-5.6-terra");
    assert_eq!(events.total, 1);
    assert_eq!(events.items[0].id, "request-2");
    let exported = load_usage_events(
        &connection,
        &UsageQuery { page_size: Some(5_000), ..query },
        &config,
    ).unwrap();
    assert_eq!(exported.page_size, 5_000);
    assert_eq!(exported.items.len(), 1);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn timeline_groups_requests_into_half_hour_buckets() {
    let root = test_root("sqlite-half-hour");
    let mut connection = open_test_database(&root);
    let first = sample_record("half-1", "2026-07-17T20:10:00+08:00", "gpt-a");
    let second = sample_record("half-2", "2026-07-17T20:40:00+08:00", "gpt-a");
    insert_usage_records(&mut connection, &[first, second]).unwrap();

    let overview = load_usage_overview(&connection, &UsageQuery::default()).unwrap();
    assert_eq!(overview.timeline.len(), 2);
    assert_ne!(overview.timeline[0].hour, overview.timeline[1].hour);
    assert!(overview
        .timeline
        .iter()
        .all(|point| point.hour.ends_with("-00") || point.hour.ends_with("-30")));
    assert_eq!(overview.timeline.iter().map(|point| point.requests).sum::<u64>(), 2);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn overview_tps_uses_weighted_generation_window() {
    let root = test_root("tps-overview");
    let mut connection = open_test_database(&root);

    let mut first = sample_record("tps-1", "2026-07-17T20:30:00+08:00", "gpt-a");
    first.latency_ms = 3_000;
    first.ttft_ms = Some(1_000);
    first.tokens.output_tokens = 500;

    let mut second = sample_record("tps-2", "2026-07-17T20:31:00+08:00", "gpt-a");
    second.latency_ms = 5_000;
    second.ttft_ms = Some(4_000);
    second.tokens.output_tokens = 50;

    let mut exact_window = sample_record("tps-3", "2026-07-17T20:32:00+08:00", "gpt-a");
    exact_window.latency_ms = 2_000;
    exact_window.ttft_ms = Some(1_900);
    exact_window.tokens.output_tokens = 500;

    let mut short_output = sample_record("tps-4", "2026-07-17T20:33:00+08:00", "gpt-a");
    short_output.latency_ms = 2_000;
    short_output.ttft_ms = Some(1_000);
    short_output.tokens.output_tokens = 99;

    let mut missing_ttft = sample_record("tps-5", "2026-07-17T20:34:00+08:00", "gpt-a");
    missing_ttft.latency_ms = 3_000;
    missing_ttft.ttft_ms = None;
    missing_ttft.tokens.output_tokens = 500;

    let mut short_window = sample_record("tps-6", "2026-07-17T20:35:00+08:00", "gpt-a");
    short_window.latency_ms = 1_050;
    short_window.ttft_ms = Some(1_000);
    short_window.tokens.output_tokens = 200;

    let mut failed = sample_record("tps-7", "2026-07-17T20:36:00+08:00", "gpt-a");
    failed.failed = true;
    failed.latency_ms = 3_000;
    failed.ttft_ms = Some(1_000);
    failed.tokens.output_tokens = 500;

    let mut canceled = sample_record("tps-8", "2026-07-17T20:37:00+08:00", "gpt-a");
    canceled.canceled = true;
    canceled.latency_ms = 3_000;
    canceled.ttft_ms = Some(1_000);
    canceled.tokens.output_tokens = 500;

    let mut non_generation = sample_record("tps-9", "2026-07-17T20:38:00+08:00", "gpt-a");
    non_generation.generate = false;
    non_generation.latency_ms = 3_000;
    non_generation.ttft_ms = Some(1_000);
    non_generation.tokens.output_tokens = 500;

    let mut zero_ttft = sample_record("tps-10", "2026-07-17T20:39:00+08:00", "gpt-a");
    zero_ttft.latency_ms = 1_000;
    zero_ttft.ttft_ms = Some(0);
    zero_ttft.tokens.output_tokens = 10;

    insert_usage_records(
        &mut connection,
        &[
            first,
            second,
            exact_window,
            short_output,
            missing_ttft,
            short_window,
            failed,
            canceled,
            non_generation,
            zero_ttft,
        ],
    )
    .unwrap();

    let overview = load_usage_overview(&connection, &UsageQuery {
        speed_mode: Some("ttft".to_string()),
        ..UsageQuery::default()
    }).unwrap();

    // Sum output tokens over the sum of eligible TTFT-subtracted windows.
    // Small outputs count; missing/zero TTFT and windows below 100 ms do not.
    let expected = (500.0 + 50.0 + 500.0 + 99.0) * 1000.0 / (2_000.0 + 1_000.0 + 100.0 + 1_000.0);
    assert!((overview.tps - expected).abs() < 1e-9);
    assert_eq!(overview.tps_sample_count, 4);

    let total = load_usage_overview(&connection, &UsageQuery {
        speed_mode: Some("total".to_string()),
        ..UsageQuery::default()
    }).unwrap();
    let expected_total = (500.0 + 50.0 + 500.0 + 99.0 + 500.0 + 200.0 + 10.0) * 1000.0
        / (3_000.0 + 5_000.0 + 2_000.0 + 2_000.0 + 3_000.0 + 1_050.0 + 1_000.0);
    assert!((total.tps - expected_total).abs() < 1e-9);
    assert_eq!(total.tps_sample_count, 7);

    let default = load_usage_overview(&connection, &UsageQuery::default()).unwrap();
    assert!((default.tps - expected_total).abs() < 1e-9);
    assert_eq!(default.tps_sample_count, 7);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn overview_tps_total_uses_whole_latency() {
    let root = test_root("tps-total-latency");
    let mut connection = open_test_database(&root);
    let mut record = sample_record("total", "2026-07-17T20:30:00+08:00", "gpt-a");
    record.latency_ms = 2_000;
    record.ttft_ms = Some(1_500);
    record.tokens.output_tokens = 10;
    insert_usage_records(&mut connection, &[record]).unwrap();
    let overview = load_usage_overview(&connection, &UsageQuery {
        speed_mode: Some("total".to_string()),
        ..UsageQuery::default()
    }).unwrap();
    assert_eq!(overview.tps, 5.0);
    assert_eq!(overview.tps_sample_count, 1);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn overview_tps_excludes_failed_records_with_output() {
    let root = test_root("tps-failed-excluded");
    let mut connection = open_test_database(&root);

    let mut failed = sample_record("tps-failed", "2026-07-17T20:30:00+08:00", "gpt-a");
    failed.failed = true;
    failed.latency_ms = 500;
    failed.tokens.output_tokens = 100;

    insert_usage_records(&mut connection, &[failed]).unwrap();

    let overview = load_usage_overview(&connection, &UsageQuery::default()).unwrap();

    assert_eq!(overview.tps, 0.0);
    assert_eq!(overview.tps_sample_count, 0);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn overview_tps_excludes_zero_output_or_zero_latency() {
    let root = test_root("tps-excluded");
    let mut connection = open_test_database(&root);

    let mut no_output = sample_record("tps-no-output", "2026-07-17T20:30:00+08:00", "gpt-a");
    no_output.latency_ms = 500;
    no_output.failed = false;
    no_output.tokens.output_tokens = 0;

    let mut zero_latency =
        sample_record("tps-zero-latency", "2026-07-17T20:31:00+08:00", "gpt-a");
    zero_latency.latency_ms = 0;
    zero_latency.failed = false;
    zero_latency.tokens.output_tokens = 100;

    insert_usage_records(&mut connection, &[no_output, zero_latency]).unwrap();

    let overview = load_usage_overview(&connection, &UsageQuery::default()).unwrap();

    assert_eq!(overview.tps, 0.0);
    assert_eq!(overview.tps_sample_count, 0);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn response_model_accepts_manager_plus_field_names() {
    let record = normalize_usage_record(serde_json::json!({
        "request_id": "compatible-models", "requestedModel": "client-alias",
        "resolvedModel": "gpt-6-sol", "model": "display-model",
        "responseModel": " reported-model "
    }), &GuiConfigFile::default()).unwrap();
    assert_eq!(record.alias, "client-alias");
    assert_eq!(record.model, "gpt-6-sol");
    assert_eq!(record.response_model, "reported-model");
}

#[test]
fn request_cost_matches_aggregate_and_recalculates_current_prices() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    let mut records = Vec::new();
    for (index, model) in ["gpt-6-sol", "gpt-5.6-terra", "xai/grok-4.7"].iter().enumerate() {
        for input in [200_000, 250_000, 300_000] {
            let mut record = sample_record(&format!("{index}-{input}"), "2026-10-04T00:00:00Z", model);
            record.provider = if index < 2 { "codex" } else { "openai" }.into();
            record.service_tier = "fast".into();
            record.response_service_tier = "flex".into();
            record.tokens.input_tokens = input;
            record.tokens.output_tokens = 500;
            record.tokens.reasoning_tokens = 100;
            record.tokens.cache_read_tokens = 100_000;
            record.tokens.cache_creation_tokens = 1_000;
            record.tokens.total_tokens = input + 500;
            record.response_model = "unpriced-response-must-not-change-billing".into();
            records.push(record);
        }
    }
    records.push(sample_record("unknown-price", "2026-10-04T00:00:00Z", "unpriced-model"));
    insert_usage_records(&mut connection, &records).unwrap();
    let query = UsageQuery::default();
    let page = load_usage_events(&connection, &query, &GuiConfigFile::default()).unwrap();
    let (aggregate, priced) = load_estimated_cost(&connection, &build_usage_filter(&query)).unwrap();
    let total: f64 = page.items.iter().filter_map(|r| r.cost.as_ref().map(|c| c.total)).sum();
    assert!((aggregate - total).abs() < 1e-9);
    assert_eq!(priced, 9);
    assert!(page.items.iter().find(|r| r.id == "unknown-price").unwrap().cost.is_none());

    let free_price = ModelPrice { model: "unpriced-model".into(), prompt_configured: true,
        completion_configured: true, cache_read_configured: true, cache_creation_configured: true,
        source: "manual".into(), ..ModelPrice::default() };
    upsert_model_price(&connection, &free_price).unwrap();
    let updated = load_usage_events(&connection, &query, &GuiConfigFile::default()).unwrap();
    let free = updated.items.iter().find(|r| r.id == "unknown-price").unwrap();
    assert_eq!(free.cost.as_ref().unwrap().total, 0.0);
    let imported: UsageRecord = serde_json::from_value(serde_json::to_value(free).unwrap()).unwrap();
    assert!(imported.cost.is_none(), "Imported estimates must be recomputed");
}

#[test]
fn estimates_gpt56_cost_with_cache_and_service_tier_rules() {
    let terra = official_model_price("openai/gpt-5.6-terra").unwrap();
    let standard_tokens = CostTokens {
        input: 1_000_000,
        output: 1_000_000,
        cache_read: 200_000,
        cache_creation: 100_000,
        ..CostTokens::default()
    };
    let standard = cost_for_price("openai/gpt-5.6-terra", "default", &standard_tokens, &terra);
    assert!((standard - 13.69).abs() < 0.000001);

    let long_tokens = CostTokens {
        input: 300_000,
        output: 200_000,
        cache_read: 100_000,
        long_input: 300_000,
        long_output: 200_000,
        long_cache_read: 100_000,
        ..CostTokens::default()
    };
    let long_priority = cost_for_price("gpt-5.6-terra", "priority", &long_tokens, &terra);
    assert!((long_priority - 4.44).abs() < 0.000001);
    assert!(official_model_price("unpriced-model").is_none());
}

#[test]
fn estimates_gpt6_fast_mode_for_short_and_long_context() {
    let sol = official_model_price("gpt-6-sol").unwrap();
    let short_tokens = CostTokens {
        input: 1_000_000,
        output: 1_000_000,
        ..CostTokens::default()
    };
    assert!(
        (cost_for_price("gpt-6-sol", "fast", &short_tokens, &sol) - 24.0).abs() < 0.000001
    );

    let long_tokens = CostTokens {
        input: 300_000,
        output: 200_000,
        cache_read: 100_000,
        long_input: 300_000,
        long_output: 200_000,
        long_cache_read: 100_000,
        ..CostTokens::default()
    };
    assert!(
        (cost_for_price("gpt-6-sol", "fast", &long_tokens, &sol) - 7.68).abs() < 0.000001
    );
}

#[test]
fn grok_47_uses_200k_threshold_and_doubles_long_context_output_price() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    let mut short = sample_record("grok-short", "2026-09-25T00:00:00Z", "grok-4.7");
    short.tokens.input_tokens = 200_000;
    short.tokens.output_tokens = 100_000;
    short.tokens.cache_read_tokens = 0;
    short.tokens.total_tokens = 300_000;
    let mut long = sample_record("grok-long", "2026-09-25T00:00:00Z", "xai/grok-4.7");
    long.tokens.input_tokens = 250_000;
    long.tokens.output_tokens = 100_000;
    long.tokens.cache_read_tokens = 0;
    long.tokens.total_tokens = 350_000;
    insert_usage_records(&mut connection, &[short, long]).unwrap();

    let query = UsageQuery::default();
    let groups = load_usage_cost_groups(&connection, &build_usage_filter(&query)).unwrap();
    assert_eq!(groups.iter().find(|group| group.model == "grok-4.7").unwrap().tokens.long_input, 0);
    assert_eq!(groups.iter().find(|group| group.model == "xai/grok-4.7").unwrap().tokens.long_input, 250_000);
    let pricing = load_usage_pricing(&connection, &query).unwrap();
    assert!((pricing.total_cost - 3.2).abs() < 0.000001);
}

#[test]
fn bundled_model_prices_are_available_offline_and_override_legacy_cloud_cache() {
    let root = test_root("bundled-pricing");
    let connection = open_test_database(&root);
    let bundled = bundled_model_prices().unwrap();
    assert!(bundled.len() >= 50);
    assert!(bundled.values().all(|price| price.source == "builtin"));
    assert_eq!(
        find_model_price(&bundled, "openai/gpt-5.6-terra-high")
            .unwrap()
            .prompt,
        2.0
    );

    upsert_model_price(
        &connection,
        &ModelPrice {
            model: "gpt-5.6-terra".to_string(),
            prompt: 999.0,
            completion: 999.0,
            prompt_configured: true,
            completion_configured: true,
            source: "litellm".to_string(),
            ..ModelPrice::default()
        },
    )
    .unwrap();
    let prices = load_model_prices(&connection).unwrap();
    assert_eq!(prices["gpt-5.6-terra"].prompt, 2.0);
    assert_eq!(prices["gpt-5.6-terra"].source, "builtin");
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn models_dev_sync_uses_first_party_prices_and_preserves_explicit_zero_cache() {
    let catalog = serde_json::json!({
        "openai": { "models": {
            "gpt-6-sol": { "cost": { "input": 2.25, "output": 10.0, "cache_read": 0.0 } },
            "missing-output": { "cost": { "input": 1.0 } }
        } },
        "anthropic": { "models": {} },
        "google": { "models": {} },
        "deepseek": { "models": {} },
        "xai": { "models": {} },
        "openrouter": { "models": {
            "gpt-6-sol": { "cost": { "input": 99.0, "output": 99.0 } }
        } }
    });
    let prices = parse_models_dev_prices(&catalog.to_string(), 123).unwrap();
    assert_eq!(prices.len(), 2);
    let price = prices.iter().find(|price| price.source_model_id == "openai/gpt-6-sol").unwrap();
    assert_eq!(price.model, "gpt-6-sol");
    assert_eq!(price.prompt, 2.25);
    assert_eq!(price.cache_read, 0.0);
    assert!(price.cache_read_configured);
    assert_eq!(price.source, "models.dev");
    assert_eq!(price.source_model_id, "openai/gpt-6-sol");

    let effective = enriched_model_price("gpt-6-sol", price);
    assert_eq!(effective.cache_read, 0.0);
    assert_eq!(effective.cache_creation, 0.0);
}

#[test]
fn price_preview_matches_official_models_without_guessing_dynamic_aliases() {
    let catalog = serde_json::json!({
        "openai": { "models": { "gpt-6-sol": { "cost": { "input": 2.0, "output": 10.0 } } } },
        "google": { "models": { "gpt-6-sol": { "cost": { "input": 90.0, "output": 90.0 } } } }
    });
    let remote = parse_models_dev_prices(&catalog.to_string(), 1).unwrap();
    let models = vec![
        ("gpt-6-sol".to_string(), String::new()),
        ("gpt-daybreak-blue-latest".to_string(), String::new()),
        ("my-alias".to_string(), "gpt-6-sol".to_string()),
    ];
    let preview = build_model_price_preview(&models, &remote, "Models.dev", MODEL_PRICE_SYNC_URL);
    assert_eq!(preview.matches.len(), 2);
    assert_eq!(preview.matches[0].prompt, 2.0);
    assert_eq!(preview.matches[0].source_model_id, "openai/gpt-6-sol");
    assert_eq!(preview.matches[1].model, "my-alias");
    assert_eq!(preview.unmatched, ["gpt-daybreak-blue-latest"]);
}

#[test]
fn price_preview_uses_usage_alias_for_models_with_existing_prices() {
    let root = test_root("price-preview-existing-alias");
    let connection = open_test_database(&root);
    upsert_model_price(
        &connection,
        &ModelPrice {
            model: "my-alias".to_string(),
            prompt: 1.0,
            completion: 2.0,
            source: "manual".to_string(),
            ..ModelPrice::default()
        },
    )
    .unwrap();
    connection
        .execute(
            "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, model, alias, created_at) VALUES ('preview-alias', '2026-09-24T00:00:00Z', 1, '2026-09-24T00', 'my-alias', 'gpt-6-sol', '2026-09-24T00:00:00Z')",
            [],
        )
        .unwrap();

    let models = collect_price_preview_models(&connection, &UsageQuery::default()).unwrap();
    let remote = parse_models_dev_prices(
        &serde_json::json!({
            "openai": { "models": { "gpt-6-sol": { "cost": { "input": 2.0, "output": 10.0 } } } }
        })
        .to_string(),
        1,
    )
    .unwrap();
    let preview =
        build_model_price_preview(&models, &remote, "Models.dev", MODEL_PRICE_SYNC_URL);
    let matched = preview
        .matches
        .iter()
        .find(|price| price.model == "my-alias")
        .unwrap();
    assert_eq!(matched.source_model_id, "openai/gpt-6-sol");
    assert!(!preview.unmatched.contains(&"my-alias".to_string()));

    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn litellm_preview_reads_only_base_text_token_prices() {
    let catalog = serde_json::json!({
        "openai/test": {
            "mode": "chat", "input_cost_per_token": 0.000002,
            "output_cost_per_token": 0.000010,
            "cache_read_input_token_cost": 0.0,
            "input_cost_per_token_above_200k_tokens": 0.000004
        },
        "audio/test": {
            "mode": "chat", "supported_output_modalities": ["audio"],
            "input_cost_per_token": 0.000002, "output_cost_per_token": 0.000010
        }
    });
    let prices = parse_litellm_prices(&catalog.to_string(), 1).unwrap();
    assert_eq!(prices.len(), 1);
    assert_eq!(prices[0].prompt, 2.0);
    assert_eq!(prices[0].completion, 10.0);
    assert!(prices[0].cache_read_configured);
    assert_eq!(prices[0].cache_read, 0.0);
}

#[tokio::test]
async fn price_catalog_retries_after_truncated_body_and_decodes_gzip() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api.json", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, b"{}").unwrap();
        let compressed = encoder.finish().unwrap();
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 2048];
            let size = stream.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..size]).to_ascii_lowercase();
            assert!(request.contains("accept-encoding: gzip"));
            if attempt == 0 {
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{}").await.unwrap();
            } else {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Encoding: gzip\r\nConnection: close\r\n\r\n",
                    compressed.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(&compressed).await.unwrap();
            }
        }
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let content = tokio::time::timeout(
        Duration::from_secs(5),
        fetch_model_price_catalog(&client, "test", &url),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(content, "{}");
    server.await.unwrap();
}

#[test]
fn pricing_uses_original_model_then_manual_fallback_without_prefix_guessing() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&connection).unwrap();
    for model in ["gpt-6-sol", "my-alias", "claude-sonnet-5-5"] {
        upsert_model_price(&connection, &ModelPrice {
            model: model.into(),
            prompt: 99.0,
            completion: 99.0,
            prompt_configured: true,
            completion_configured: true,
            source: "manual".into(),
            ..ModelPrice::default()
        }).unwrap();
    }
    let prices = load_model_prices(&connection).unwrap();
    let (_, original) = resolve_model_price("openai/GPT-6-SOL", "my-alias", &prices).unwrap();
    assert_eq!(original.source, "builtin");
    assert_eq!(original.prompt, 2.0);
    let (_, manual) = resolve_model_price("unknown-model", "my-alias", &prices).unwrap();
    assert_eq!(manual.source, "manual");
    assert_eq!(manual.model, "my-alias");
    let (_, manual_original) = resolve_model_price("claude-sonnet-5-5", "my-alias", &prices).unwrap();
    assert_eq!(manual_original.model, "claude-sonnet-5-5");
    assert_eq!(manual_original.prompt, 99.0);
    assert!(resolve_model_price("unknown-model", "gpt-6-astra", &prices).is_none());
    assert!(resolve_model_price("claude-sonnet-5-unknown", "", &prices).is_none());
    assert!(resolve_model_price("unknown-model", "my-alias-extra", &prices).is_none());

    let mut records = Vec::new();
    for (id, model, alias) in [
        ("original", "gpt-6-sol", "my-alias"),
        ("manual", "unknown-model", "my-alias"),
        ("unpriced", "unknown-model", "gpt-6-astra"),
    ] {
        let mut record = sample_record(id, "2026-10-04T00:00:00Z", model);
        record.alias = alias.into();
        records.push(record);
    }
    insert_usage_records(&mut connection, &records).unwrap();
    let query = UsageQuery::default();
    let page = load_usage_events(&connection, &query, &GuiConfigFile::default()).unwrap();
    assert_eq!(page.items.iter().find(|r| r.id == "original").unwrap().cost.as_ref().unwrap().pricing_model, "gpt-6-sol");
    assert_eq!(page.items.iter().find(|r| r.id == "manual").unwrap().cost.as_ref().unwrap().pricing_model, "my-alias");
    assert!(page.items.iter().find(|r| r.id == "unpriced").unwrap().cost.is_none());
    let total: f64 = page.items.iter().filter_map(|r| r.cost.as_ref().map(|c| c.total)).sum();
    let overview = load_usage_overview(&connection, &query).unwrap();
    let pricing = load_usage_pricing(&connection, &query).unwrap();
    assert_eq!(overview.priced_requests, 2);
    assert_eq!(pricing.priced_requests, 2);
    assert!((overview.estimated_cost - total).abs() < 1e-9);
    assert!((pricing.total_cost - total).abs() < 1e-9);
}

#[test]
fn manual_model_prices_drive_pricing_and_overview_cost() {
    let root = test_root("manual-pricing");
    let mut connection = open_test_database(&root);
    let record = sample_record("request-1", "2026-07-17T20:30:00+08:00", "custom-model");
    insert_usage_records(&mut connection, &[record]).unwrap();
    upsert_model_price(
        &connection,
        &ModelPrice {
            model: "custom-model".to_string(),
            prompt: 1.0,
            completion: 2.0,
            cache_read: 0.1,
            cache_read_configured: true,
            prompt_configured: true,
            completion_configured: true,
            source: "manual".to_string(),
            ..ModelPrice::default()
        },
    )
    .unwrap();

    let query = UsageQuery::default();
    let overview = load_usage_overview(&connection, &query).unwrap();
    let pricing = load_usage_pricing(&connection, &query).unwrap();

    assert!((overview.estimated_cost - 0.0000482).abs() < 0.0000001);
    assert_eq!(overview.priced_requests, 1);
    assert!((pricing.total_cost - overview.estimated_cost).abs() < f64::EPSILON);
    assert_eq!(pricing.rows[0].model, "custom-model");
    assert_eq!(
        pricing.saved_prices,
        bundled_model_prices().unwrap().len() + 1
    );
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_cache_prices_stay_zero_even_with_builtin_and_legacy_prices() {
    let root = test_root("zero-cache-pricing");
    let connection = open_test_database(&root);
    upsert_model_price(
        &connection,
        &ModelPrice {
            model: "gpt-6-sol".to_string(),
            prompt: 2.0,
            completion: 10.0,
            prompt_configured: true,
            completion_configured: true,
            source: "manual".to_string(),
            ..ModelPrice::default()
        },
    )
    .unwrap();
    connection
        .execute("UPDATE model_prices SET cache_per_1m = 99 WHERE model = 'gpt-6-sol'", [])
        .unwrap();
    let price = load_model_prices(&connection).unwrap().remove("gpt-6-sol").unwrap();
    assert_eq!(price.cache_read, 0.0);
    assert_eq!(price.cache_creation, 0.0);
    let tokens = CostTokens {
        input: 200_000,
        cache_read: 100_000,
        cache_creation: 100_000,
        ..CostTokens::default()
    };
    assert_eq!(cost_for_price("gpt-6-sol", "", &tokens, &price), 0.0);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}
