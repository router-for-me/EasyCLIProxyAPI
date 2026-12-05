use super::*;
use chrono::TimeZone;
use serde_json::json;
use std::io::Write;

struct TestRoot(PathBuf);

impl std::ops::Deref for TestRoot {
    type Target = Path;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn test_root(name: &str) -> TestRoot {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-tmp")
        .join(format!("cpa-agent-store-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    TestRoot(path)
}

fn local_timestamp(year: i32, month: u32, day: u32, hour: u32) -> String {
    Local
        .with_ymd_and_hms(year, month, day, hour, 0, 0)
        .unwrap()
        .to_rfc3339()
}

fn write_sample(path: &Path, input: u64, output: u64) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    let timestamp = local_timestamp(2026, 10, 29, 12);
    writeln!(
        file,
        "{}",
        json!({"timestamp": timestamp, "model": "model-a",
            "usage": {"input": input, "output": output}})
    )
    .unwrap();
}

fn session_path(root: &Path) -> PathBuf {
    root.join("home/.pi/agent/sessions/session.jsonl")
}

fn query(range: &str) -> AgentUsageQuery {
    AgentUsageQuery {
        range: range.to_string(),
        sources: Vec::new(),
        ..AgentUsageQuery::default()
    }
}

#[test]
fn syncs_only_changed_files_and_replaces_their_rows() {
    let root = test_root("incremental");
    let home = root.join("home");
    let session = session_path(&root);
    fs::create_dir_all(session.parent().unwrap()).unwrap();
    write_sample(&session, 100, 10);

    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let first = sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(first.changed_files, 1);

    let second = sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(second.changed_files, 0);

    write_sample(&session, 5, 1);
    let third = sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(third.changed_files, 1);

    let report = report(&connection, &query("all")).unwrap();
    let pi = report
        .sources
        .iter()
        .find(|source| source.source == "pi")
        .unwrap();
    assert_eq!(pi.status, "ok");
    assert_eq!(pi.totals.input_tokens, 105);
    assert_eq!(pi.totals.output_tokens, 11);
    assert_eq!(pi.totals.samples, 2);
    let _ = &root;
}

fn probe_seed(connection: &Connection, keys: &[(String, i64)]) {
    for (key, tokens) in keys {
        connection
            .execute(
                "INSERT OR REPLACE INTO agent_usage_files
                        (file_key, source, path, size, mtime_ns, scanned_at, present)
                     VALUES (?1, 'antigravity', ?1, 1, 1, 1, 1)",
                [key],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO agent_usage_daily
                        (file_key, source, day, model, input_tokens, output_tokens,
                         cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                         total_tokens, samples)
                     VALUES (?1, 'antigravity', '2026-11-17', 'm', ?2, 0, 0, 0, 0, ?2, 1)",
                params![key, tokens],
            )
            .unwrap();
    }
}

#[test]
fn keeps_cached_rows_when_a_canonical_chunk_cannot_be_read() {
    let root = test_root("agy-unreadable-chunk");
    let home = root.join("home");
    let session = "66666666-6666-6666-6666-666666666666";
    let logs = home
        .join(".gemini/antigravity/brain")
        .join(session)
        .join(".system_generated/logs");
    let good = logs.join("chunks/transcript/00000000.jsonl");
    let bad = logs.join("chunks/transcript/00000001.jsonl");
    fs::create_dir_all(good.parent().unwrap()).unwrap();
    fs::write(
        &good,
        format!(
            "{}\n",
            json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE",
                "created_at": local_timestamp(2026, 11, 17, 3),
                "input_tokens": 10, "output_tokens": 1})
        ),
    )
    .unwrap();
    // A directory where a file is expected: the read fails deterministically.
    fs::create_dir_all(&bad).unwrap();
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    probe_seed(
        &connection,
        &[
            (format!("antigravity:{}", good.display()), 10),
            (format!("antigravity:{}", bad.display()), 50),
        ],
    );
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let total: i64 = connection
        .query_row(
            "SELECT COALESCE(SUM(total_tokens), 0) FROM agent_usage_daily
                 WHERE source = 'antigravity'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        total >= 60,
        "unreadable chunk lost its cached usage: total={total}"
    );
    let _ = &root;
}

#[test]
fn migrates_legacy_only_antigravity_rows_without_double_counting() {
    let root = test_root("agy-legacy-migration");
    let home = root.join("home");
    let legacy = home.join(".antigravity-ide/logs/session.jsonl");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(
        &legacy,
        format!(
            "{}\n",
            json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE",
                "created_at": local_timestamp(2026, 11, 17, 3),
                "input_tokens": 40, "output_tokens": 4})
        ),
    )
    .unwrap();
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    probe_seed(
        &connection,
        &[(format!("antigravity:{}", legacy.display()), 44)],
    );
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let total: i64 = connection
        .query_row(
            "SELECT COALESCE(SUM(total_tokens), 0) FROM agent_usage_daily
                 WHERE source = 'antigravity'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(total, 44, "legacy row was counted twice after migration");
    let _ = &root;
}

#[test]
fn keeps_archived_chunk_sets_instead_of_guessing_a_survivor() {
    let root = test_root("agy-archived-chunks");
    let home = root.join("home");
    let session = "77777777-7777-7777-7777-777777777777";
    let logs = home
        .join(".gemini/antigravity/brain")
        .join(session)
        .join(".system_generated/logs");
    let chunk_a = logs.join("chunks/transcript/00000000.jsonl");
    let chunk_b = logs.join("chunks/transcript/00000001.jsonl");
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    probe_seed(
        &connection,
        &[
            (format!("antigravity:{}", chunk_a.display()), 10),
            (format!("antigravity:{}", chunk_b.display()), 20),
        ],
    );
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let total: i64 = connection
        .query_row(
            "SELECT COALESCE(SUM(total_tokens), 0) FROM agent_usage_daily
                 WHERE source = 'antigravity'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(total, 30, "archived chunk usage was partially dropped");
    let _ = &root;
}

#[test]
fn archived_legacy_and_v2_pair_keeps_one_complete_copy() {
    let root = test_root("agy-keeper-pair");
    let home = root.join("home");
    let active = home.join(
        ".gemini/antigravity/brain/aaaaaaaa-1111-1111-1111-111111111111/.system_generated/logs/transcript.jsonl",
    );
    fs::create_dir_all(active.parent().unwrap()).unwrap();
    fs::write(
        &active,
        format!(
            "{}\n",
            json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE",
                "created_at": local_timestamp(2026, 11, 17, 3),
                "input_tokens": 5, "output_tokens": 1})
        ),
    )
    .unwrap();
    let archived = "bbbbbbbb-2222-2222-2222-222222222222";
    let archived_path = home
        .join(".gemini/antigravity/brain")
        .join(archived)
        .join(".system_generated/logs/transcript.jsonl");
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    probe_seed(
        &connection,
        &[
            (format!("antigravity:{}", archived_path.display()), 100),
            (format!("antigravity:v2:{}", archived_path.display()), 100),
        ],
    );
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let total: i64 = connection
        .query_row(
            "SELECT COALESCE(SUM(total_tokens), 0) FROM agent_usage_daily
                 WHERE source = 'antigravity' AND file_key LIKE ?1",
            [format!("%{archived}%")],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(total, 100, "archived history must survive as one copy");
    let _ = &root;
}

#[test]
fn batch_cleanup_never_treats_unscanned_sessions_as_archived() {
    let root = test_root("agy-batch-unscanned");
    let home = root.join("home");
    let mut seeded = Vec::new();
    for index in 0..40u32 {
        let session = format!("dddddddd-{index:04}-0000-0000-000000000000");
        let path = home
            .join(".gemini/antigravity/brain")
            .join(&session)
            .join(".system_generated/logs/transcript.jsonl");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            format!(
                "{}\n",
                json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE",
                    "created_at": local_timestamp(2026, 11, 17, 3),
                    "input_tokens": 10, "output_tokens": 1})
            ),
        )
        .unwrap();
        seeded.push((format!("antigravity:{}", path.display()), 11));
    }
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    probe_seed(&connection, &seeded);
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let total: i64 = connection
        .query_row(
            "SELECT COALESCE(SUM(total_tokens), 0) FROM agent_usage_daily
                 WHERE source = 'antigravity'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        total,
        40 * 11,
        "a mid-sync batch must not drop sessions it has not scanned yet"
    );
    let _ = &root;
}

#[test]
fn drops_antigravity_mirror_rows_when_canonical_transcript_exists() {
    let root = test_root("agy-mirror");
    let home = root.join("home");
    let session = "99999999-9999-9999-9999-999999999999";
    let logs = home
        .join(".gemini/antigravity/brain")
        .join(session)
        .join(".system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let timestamp = local_timestamp(2026, 11, 17, 3);
    let line = format!(
        "{}\n",
        json!({
            "step_index": 1,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": timestamp,
            "input_tokens": 100,
            "output_tokens": 10,
            "cache_read_tokens": 0
        })
    );
    let transcript = logs.join("transcript.jsonl");
    let mirror = logs.join("transcript_full.jsonl");
    fs::write(&transcript, &line).unwrap();
    fs::write(&mirror, &line).unwrap();

    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    for (key, path) in [
        (format!("antigravity:{}", transcript.display()), &transcript),
        (format!("antigravity:{}", mirror.display()), &mirror),
    ] {
        connection
            .execute(
                "INSERT INTO agent_usage_files
                        (file_key, source, path, size, mtime_ns, scanned_at, present)
                     VALUES (?1, 'antigravity', ?2, 1, 1, 1, 1)",
                params![key, path.to_string_lossy().to_string()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO agent_usage_daily
                        (file_key, source, day, model, input_tokens, output_tokens,
                         cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                         total_tokens, samples)
                     VALUES (?1, 'antigravity', '2026-11-17', '', 100, 10, 0, 0, 0, 110, 1)",
                [&key],
            )
            .unwrap();
    }
    let stale = home.join(".gemini/antigravity/config.json");
    fs::create_dir_all(stale.parent().unwrap()).unwrap();
    fs::write(&stale, "{}\n").unwrap();
    connection
        .execute(
            "INSERT INTO agent_usage_files
                    (file_key, source, path, size, mtime_ns, scanned_at, present)
                 VALUES (?1, 'antigravity', ?2, 1, 1, 1, 0)",
            params![
                format!("antigravity:{}", stale.display()),
                stale.to_string_lossy().to_string()
            ],
        )
        .unwrap();
    let archived_session = "88888888-8888-8888-8888-888888888888";
    for name in [
        "transcript.jsonl",
        "transcript_full.jsonl",
        "chunks/transcript/00000000.jsonl",
        "chunks/transcript_full/00000000.jsonl",
    ] {
        let path = home
            .join(".gemini/antigravity/brain")
            .join(archived_session)
            .join(".system_generated/logs")
            .join(name);
        connection
            .execute(
                "INSERT INTO agent_usage_files
                        (file_key, source, path, size, mtime_ns, scanned_at, present)
                     VALUES (?1, 'antigravity', ?2, 1, 1, 1, 1)",
                params![
                    format!("antigravity:{}", path.display()),
                    path.to_string_lossy().to_string()
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO agent_usage_daily
                        (file_key, source, day, model, input_tokens, output_tokens,
                         cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                         total_tokens, samples)
                     VALUES (?1, 'antigravity', '2026-11-17', 'archived', 10, 0, 0, 0, 0, 10, 1)",
                [format!("antigravity:{}", path.display())],
            )
            .unwrap();
    }

    sync(&mut connection, &home, None, |_| {}).unwrap();
    let canonical_key = file_key("antigravity", &transcript);
    let canonical: (i64, i64, i64) = connection
        .query_row(
            "SELECT COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0),
                        COALESCE(SUM(samples), 0)
                 FROM agent_usage_daily WHERE file_key = ?1",
            [&canonical_key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(canonical, (100, 10, 1));
    let mirrors: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM agent_usage_daily
                 WHERE source = 'antigravity' AND file_key NOT LIKE 'antigravity:v2:%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(mirrors, 1);
    let stale_rows: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM agent_usage_files
                 WHERE source = 'antigravity' AND file_key =?1",
            [format!("antigravity:{}", stale.display())],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stale_rows, 0);
    let archived: (i64, i64) = connection
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(total_tokens), 0) FROM agent_usage_daily
                 WHERE source = 'antigravity' AND file_key LIKE ?1",
            [format!("%{archived_session}%")],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(archived, (1, 10));
    let _ = &root;
}

#[test]
fn resyncs_antigravity_transcript_when_session_database_updates_later() {
    let root = test_root("agy-db-resync");
    let home = root.join("home");
    let session = "77777777-7777-7777-7777-777777777777";
    let transcript = home
        .join(".gemini/antigravity/brain")
        .join(session)
        .join(".system_generated/logs/transcript.jsonl");
    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    let timestamp = local_timestamp(2026, 11, 18, 1);
    fs::write(
        &transcript,
        format!(
            "{}\n",
            json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": timestamp,
                "input_tokens": 80,
                "output_tokens": 20,
                "cache_read_tokens": 0
            })
        ),
    )
    .unwrap();

    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let first = sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(first.changed_files, 1);
    let empty_before: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM agent_usage_daily WHERE source = 'antigravity' AND model = ''",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(empty_before, 1);

    let conversations = home.join(".gemini/antigravity/conversations");
    fs::create_dir_all(&conversations).unwrap();
    let db = Connection::open(conversations.join(format!("{session}.db"))).unwrap();
    db.execute(
        "CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB NOT NULL)",
        [],
    )
    .unwrap();
    let model = b"gemini-pro-orchestrator";
    let mut inner = vec![0x9a, 0x01, model.len() as u8];
    inner.extend_from_slice(model);
    let mut outer = vec![0x0a, inner.len() as u8];
    outer.extend_from_slice(&inner);
    db.execute(
        "INSERT INTO gen_metadata (idx, data) VALUES (0, ?1)",
        [outer],
    )
    .unwrap();
    drop(db);

    let second = sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(second.changed_files, 1);
    let attributed: (String, i64) = connection
        .query_row(
            "SELECT model, total_tokens FROM agent_usage_daily WHERE source = 'antigravity'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(attributed, ("gemini-4-carbon".to_string(), 100));
    let _ = &root;
}

#[test]
fn keeps_history_and_marks_the_source_archived_after_files_disappear() {
    let root = test_root("archived");
    let home = root.join("home");
    let session = session_path(&root);
    fs::create_dir_all(session.parent().unwrap()).unwrap();
    write_sample(&session, 40, 4);

    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    sync(&mut connection, &home, None, |_| {}).unwrap();
    fs::remove_dir_all(session.parent().unwrap()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    sync(&mut connection, &home, None, |_| {}).unwrap();

    let report = report(&connection, &query("all")).unwrap();
    let pi = report
        .sources
        .iter()
        .find(|source| source.source == "pi")
        .unwrap();
    assert_eq!(pi.status, "archived");
    assert!(!pi.archived_at.is_empty());
    assert_eq!(pi.totals.total_tokens, 44);
    let _ = &root;
}

#[test]
fn prunes_hourly_rows_beyond_the_retention_window() {
    let root = test_root("retention");
    let home = root.join("home");
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let old_day = (Local::now().date_naive() - Duration::days(HOURLY_RETENTION_DAYS + 1))
        .format("%Y-%m-%d")
        .to_string();
    connection
        .execute(
            "INSERT INTO agent_usage_hourly (file_key, source, day, hour, model, input_tokens,
                    output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples) VALUES ('x', 'pi', ?1, 3, 'm', 1, 1, 0, 0, 0, 2, 1)",
            [&old_day],
        )
        .unwrap();
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let remaining: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM agent_usage_hourly WHERE day = ?1",
            [&old_day],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
    let _ = &root;
}

#[test]
fn buckets_long_ranges_and_filters_by_source() {
    let root = test_root("buckets");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let today = Local::now().date_naive();
    for offset in [0, 40] {
        let day = (today - Duration::days(offset))
            .format("%Y-%m-%d")
            .to_string();
        connection
            .execute(
                "INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens,
                        output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                        total_tokens, samples) VALUES ('x', 'pi', ?1, 'm', 10, 5, 0, 0, 0, 15, 1)",
                [&day],
            )
            .unwrap();
    }
    let daily = report(&connection, &query("30d")).unwrap();
    assert_eq!(daily.bucket, "day");
    assert_eq!(daily.totals.total_tokens, 15);

    let all = report(&connection, &query("all")).unwrap();
    assert_eq!(all.bucket, "day");
    assert_eq!(all.totals.total_tokens, 30);
    assert_eq!(all.timeline.len(), 41);

    let mut filtered = query("all");
    filtered.sources = vec!["codex".to_string()];
    assert_eq!(
        report(&connection, &filtered).unwrap().totals.total_tokens,
        0
    );
    let _ = &root;
}

#[test]
fn returns_the_hourly_grid_for_day_ranges_within_retention() {
    let root = test_root("hourly-grid");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let today = Local::now().date_naive();
    let day = today.format("%Y-%m-%d").to_string();
    for hour in [9, 10] {
        connection
            .execute(
                "INSERT INTO agent_usage_hourly (file_key, source, day, hour, model, input_tokens,
                        output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                        total_tokens, samples) VALUES ('x', 'pi', ?1, ?2, 'm', 10, 5, 0, 0, 0, 15, 1)",
                params![day, hour],
            )
            .unwrap();
    }
    let report = report(&connection, &query("7d")).unwrap();
    let weekday = today.weekday().num_days_from_monday() as u8;
    assert!(report
        .hourly
        .iter()
        .any(|row| row.weekday == weekday && row.hour == 9 && row.total_tokens == 15));
    let _ = &root;
}

#[test]
fn activity_views_cover_full_history_regardless_of_range() {
    let root = test_root("activity-history");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let today = Local::now().date_naive();
    let old_day = (today - Duration::days(200)).format("%Y-%m-%d").to_string();
    let recent = today - Duration::days(10);
    insert_daily(&connection, "f1", "pi", &old_day, 40);
    insert_daily(
        &connection,
        "f2",
        "pi",
        &recent.format("%Y-%m-%d").to_string(),
        15,
    );
    connection
        .execute(
            "INSERT INTO agent_usage_hourly (file_key, source, day, hour, model, input_tokens,
                    output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples) VALUES ('f2', 'pi', ?1, 9, 'm', 10, 5, 0, 0, 0, 15, 1)",
            params![recent.format("%Y-%m-%d").to_string()],
        )
        .unwrap();
    let today_report = report(&connection, &query("today")).unwrap();
    assert_eq!(today_report.totals.total_tokens, 0);
    assert_eq!(
        today_report
            .calendar
            .iter()
            .map(|row| (row.date.clone(), row.total_tokens))
            .collect::<Vec<_>>(),
        vec![
            (old_day.clone(), 40),
            (recent.format("%Y-%m-%d").to_string(), 15)
        ]
    );
    let weekday = recent.weekday().num_days_from_monday() as u8;
    assert!(today_report
        .hourly
        .iter()
        .any(|row| row.weekday == weekday && row.hour == 9 && row.total_tokens == 15));
    let mut other = query("today");
    other.sources = vec!["codex".to_string()];
    let filtered = report(&connection, &other).unwrap();
    assert!(filtered.calendar.is_empty());
    assert!(filtered.hourly.is_empty());
    let _ = &root;
}

fn insert_daily(connection: &Connection, key: &str, source: &str, day: &str, tokens: i64) {
    connection
        .execute(
            "INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens,
                    output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples) VALUES (?1, ?2, ?3, 'm', ?4, 5, 0, 0, 0, ?4, 1)",
            params![key, source, day, tokens],
        )
        .unwrap();
}

#[test]
fn serializes_cost_with_the_cost_usd_key() {
    let root = test_root("serde-cost");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    insert_daily(&connection, "f1", "pi", "2026-10-29", 15);
    let json = serde_json::to_value(report(&connection, &query("all")).unwrap()).unwrap();
    assert!(json["totals"].get("costUSD").is_some());
    assert!(json["timeline"][0].get("costUSD").is_some());
    assert!(json["calendar"][0].get("costUSD").is_some());
    let pi = json["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|source| source["source"] == "pi")
        .unwrap();
    assert!(pi["totals"].get("costUSD").is_some());
    assert!(pi["models"][0].get("costUSD").is_some());
    let _ = &root;
}

#[test]
fn charges_net_input_tokens_without_subtracting_cache_again() {
    let counter = UsageCounter {
        input_tokens: 1_000_000,
        output_tokens: 1_000_000,
        cache_read_tokens: 1_000_000,
        cache_creation_tokens: 1_000_000,
        ..UsageCounter::default()
    };
    let cost = cost_for_tokens(&counter, 1.0, 2.0, 0.5, 0.25);
    assert!((cost - 3.75).abs() < 1e-9);
}

#[test]
fn reports_distinct_days_per_source() {
    let root = test_root("source-days");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    for (index, day) in ["2026-10-28", "2026-10-29", "2026-10-29"]
        .iter()
        .enumerate()
    {
        insert_daily(&connection, &format!("f{index}"), "pi", day, 10);
    }
    let report = report(&connection, &query("all")).unwrap();
    let pi = report
        .sources
        .iter()
        .find(|source| source.source == "pi")
        .unwrap();
    assert_eq!(pi.totals.days, 2);
    let _ = &root;
}

#[test]
fn keeps_the_timeline_day_level_when_grouping_by_model() {
    let root = test_root("grouped-timeline");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    for (index, day) in [day_offset(2), day_offset(1)].iter().enumerate() {
        insert_daily(&connection, &format!("f{index}"), "pi", day, 10);
    }
    let mut grouped = query("30d");
    grouped.group_by = "model".to_string();
    let report = report(&connection, &grouped).unwrap();
    assert_eq!(report.timeline.len(), 30);
    assert_eq!(
        report
            .timeline
            .iter()
            .filter(|row| row.total_tokens > 0)
            .count(),
        2
    );
    assert!(report.timeline.iter().all(|row| !row.bucket.contains('|')));
    assert!(report
        .sources
        .iter()
        .flat_map(|source| &source.series)
        .any(|row| row.bucket.contains('|')));
    let _ = &root;
}

#[test]
fn restores_the_present_flag_for_files_that_reappear() {
    let root = test_root("present-flag");
    let home = root.join("home");
    let session = session_path(&root);
    fs::create_dir_all(session.parent().unwrap()).unwrap();
    write_sample(&session, 10, 1);
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    sync(&mut connection, &home, None, |_| {}).unwrap();
    connection
        .execute("UPDATE agent_usage_files SET present = 0", [])
        .unwrap();
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let present: i64 = connection
        .query_row(
            "SELECT present FROM agent_usage_files WHERE source = 'pi'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(present, 1);
    let _ = &root;
}

#[test]
fn clears_every_stored_row() {
    let root = test_root("clear");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    connection
        .execute(
            "INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens,
                    output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples) VALUES ('x', 'pi', '2026-10-29', 'm', 1, 1, 0, 0, 0, 2, 1)",
            [],
        )
        .unwrap();
    clear(&connection).unwrap();
    let storage = storage(&connection, &root.join("agent_usage.db")).unwrap();
    assert_eq!(storage.daily_rows, 0);
    assert_eq!(storage.file_rows, 0);
    let _ = &root;
}

fn insert_model_row(
    connection: &Connection,
    key: &str,
    source: &str,
    day: &str,
    model: &str,
    tokens: i64,
) {
    connection
        .execute(
            "INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens,
                    output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples) VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 0, ?5, 1)",
            params![key, source, day, model, tokens],
        )
        .unwrap();
}

fn day_offset(offset: i64) -> String {
    (Local::now().date_naive() - Duration::days(offset))
        .format("%Y-%m-%d")
        .to_string()
}

#[test]
fn merges_model_name_variants_and_drops_empty_models() {
    let root = test_root("model-names");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let today = day_offset(0);
    insert_model_row(&connection, "f1", "pi", &today, "deepseek-v4.1-flash", 10);
    insert_model_row(&connection, "f2", "pi", &today, "DeepSeek-V4.1-Flash", 20);
    insert_model_row(
        &connection,
        "f3",
        "pi",
        &today,
        "workbuddyglobal-deepseek-v4.1-flash",
        30,
    );
    insert_model_row(&connection, "f4", "pi", &today, "qwen/Qwen3.8-27b", 5);
    insert_model_row(&connection, "f5", "claude", &today, "<synthetic>", 0);
    let report = report(&connection, &query("7d")).unwrap();
    let models: Vec<(String, u64)> = report
        .sources
        .iter()
        .flat_map(|source| {
            source
                .models
                .iter()
                .map(|model| (model.model.clone(), model.total_tokens))
        })
        .collect();
    assert_eq!(
        models,
        vec![
            ("deepseek-v4.1-flash".to_string(), 60),
            ("qwen3.8-27b".to_string(), 5)
        ]
    );
    let _ = &root;
}

#[test]
fn counts_active_days_and_keeps_empty_buckets() {
    let root = test_root("active-days");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    insert_daily(&connection, "f1", "pi", &day_offset(0), 10);
    insert_daily(&connection, "f2", "codex", &day_offset(0), 10);
    insert_daily(&connection, "f3", "pi", &day_offset(3), 10);
    let report = report(&connection, &query("7d")).unwrap();
    assert_eq!(report.totals.days, 2);
    assert_eq!(report.timeline.len(), 7);
    assert_eq!(
        report
            .timeline
            .iter()
            .filter(|row| row.total_tokens == 0)
            .count(),
        5
    );
    let _ = &root;
}

#[test]
fn applies_the_requested_granularity_to_any_range() {
    let root = test_root("granularity");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    insert_daily(&connection, "f1", "pi", &day_offset(0), 10);
    insert_daily(&connection, "f2", "pi", &day_offset(200), 10);
    let mut all_days = query("all");
    all_days.granularity = "day".to_string();
    let report_days = report(&connection, &all_days).unwrap();
    assert_eq!(report_days.bucket, "day");
    assert_eq!(report_days.timeline.len(), 201);
    let mut all_hours = query("all");
    all_hours.granularity = "hour".to_string();
    assert_eq!(report(&connection, &all_hours).unwrap().bucket, "day");
    let mut monthly = query("30d");
    monthly.granularity = "month".to_string();
    let report_months = report(&connection, &monthly).unwrap();
    assert_eq!(report_months.bucket, "month");
    assert!(report_months
        .timeline
        .iter()
        .all(|row| row.bucket.len() == 7));
    let mut hourly = query("7d");
    hourly.granularity = "hour".to_string();
    let report_hours = report(&connection, &hourly).unwrap();
    assert_eq!(report_hours.bucket, "hour");
    assert_eq!(
        report_hours.timeline.len() as u32,
        6 * 24 + Local::now().hour() + 1
    );
    let _ = &root;
}

#[test]
fn reports_a_custom_date_range_against_the_previous_period() {
    let root = test_root("custom-range");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    insert_daily(&connection, "f1", "pi", &day_offset(2), 10);
    insert_daily(&connection, "f2", "pi", &day_offset(5), 7);
    insert_daily(&connection, "f3", "pi", &day_offset(10), 100);
    let mut custom = query("custom");
    custom.start = day_offset(4);
    custom.end = day_offset(2);
    let report_range = report(&connection, &custom).unwrap();
    assert_eq!(report_range.bucket, "day");
    assert_eq!(report_range.timeline.len(), 3);
    assert_eq!(report_range.totals.total_tokens, 10);
    assert_eq!(report_range.previous.as_ref().unwrap().total_tokens, 7);
    let mut one_day = query("custom");
    one_day.start = day_offset(2);
    one_day.end = day_offset(2);
    let report_day = report(&connection, &one_day).unwrap();
    assert_eq!(report_day.bucket, "hour");
    assert_eq!(report_day.timeline.len(), 24);
    let mut old_hours = query("custom");
    old_hours.start = day_offset(40);
    old_hours.end = day_offset(1);
    old_hours.granularity = "hour".to_string();
    assert_eq!(report(&connection, &old_hours).unwrap().bucket, "day");
    let mut future = query("custom");
    future.start = day_offset(3);
    future.end = day_offset(-5);
    assert_eq!(report(&connection, &future).unwrap().timeline.len(), 4);
    let _ = &root;
}

#[test]
fn filters_by_several_sources_and_reports_the_previous_period() {
    let root = test_root("multi-source");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    insert_daily(&connection, "f1", "pi", &day_offset(0), 10);
    insert_daily(&connection, "f2", "codex", &day_offset(1), 20);
    insert_daily(&connection, "f3", "claude", &day_offset(2), 40);
    insert_daily(&connection, "f4", "pi", &day_offset(8), 7);
    let mut selected = query("7d");
    selected.sources = vec!["pi".to_string(), "codex".to_string()];
    let report = report(&connection, &selected).unwrap();
    assert_eq!(report.totals.total_tokens, 30);
    assert_eq!(report.previous.as_ref().unwrap().total_tokens, 7);
    let claude = report
        .sources
        .iter()
        .find(|source| source.source == "claude")
        .unwrap();
    assert_eq!(claude.totals.total_tokens, 40);
    assert!(claude.models.is_empty());
    assert!(report_all_previous_is_none(&connection));
    let _ = &root;
}

fn report_all_previous_is_none(connection: &Connection) -> bool {
    report(connection, &query("all"))
        .unwrap()
        .previous
        .is_none()
}

#[test]
fn does_not_double_count_codex_sessions_moved_to_the_archive() {
    let root = test_root("codex-move");
    let home = root.join("home");
    let active = home.join(".codex/sessions/2026/10/29/rollout-a.jsonl");
    fs::create_dir_all(active.parent().unwrap()).unwrap();
    let timestamp = local_timestamp(2026, 10, 29, 12);
    fs::write(
        &active,
        format!(
            "{}\n",
            json!({"timestamp": timestamp, "type": "event_msg", "payload": {"type": "token_count",
                "info": {"last_token_usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}}}})
        ),
    )
    .unwrap();
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let before = report(&connection, &query("all"))
        .unwrap()
        .totals
        .total_tokens;
    assert!(before > 0);
    let archived = home.join(".codex/archived_sessions/rollout-a.jsonl");
    fs::create_dir_all(archived.parent().unwrap()).unwrap();
    fs::rename(&active, &archived).unwrap();
    sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(
        report(&connection, &query("all"))
            .unwrap()
            .totals
            .total_tokens,
        before
    );
    let _ = &root;
}

#[test]
fn resyncs_sqlite_sources_when_only_the_wal_grows() {
    let root = test_root("sqlite-wal");
    let home = root.join("home");
    let database = home.join(".local/share/opencode/opencode.db");
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    let writer = Connection::open(&database).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
                 CREATE TABLE message (data TEXT NOT NULL);",
        )
        .unwrap();
    let created = Local
        .with_ymd_and_hms(2026, 10, 29, 12, 0, 0)
        .unwrap()
        .timestamp_millis();
    let insert = |input: u64| {
        let value = json!({"role": "assistant", "modelID": "model", "time": {"created": created, "completed": created + 100},
            "tokens": {"input": input, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}}});
        writer
            .execute("INSERT INTO message VALUES (?1)", [value.to_string()])
            .unwrap();
    };
    insert(10);
    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(
        report(&connection, &query("all"))
            .unwrap()
            .totals
            .total_tokens,
        11
    );
    let main_size = fs::metadata(&database).unwrap().len();
    insert(20);
    assert_eq!(fs::metadata(&database).unwrap().len(), main_size);
    let second = sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(second.changed_files, 1);
    assert_eq!(
        report(&connection, &query("all"))
            .unwrap()
            .totals
            .total_tokens,
        32
    );
    drop(writer);
    let _ = &root;
}

#[test]
fn parses_the_newest_files_first() {
    let root = test_root("newest-first");
    let older = root.join("older.jsonl");
    let newer = root.join("newer.jsonl");
    fs::write(&older, "{}\n").unwrap();
    fs::write(&newer, "{}\n").unwrap();
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&older)
        .unwrap()
        .set_modified(past)
        .unwrap();
    let ordered = newest_first(vec![older.clone(), newer.clone()]);
    assert_eq!(
        ordered
            .iter()
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>(),
        vec![newer, older]
    );
    let _ = &root;
}

#[test]
fn copilot_jsonc_config_does_not_cause_sync_error_and_counts_session_usage() {
    let root = test_root("copilot-sync");
    let home = root.join("home");
    let copilot_dir = home.join(".copilot");
    fs::create_dir_all(&copilot_dir).unwrap();

    // 1. Only config.json with // comments exists (no session files present)
    fs::write(
        copilot_dir.join("config.json"),
        "// User settings belong in settings.json.\n{\"firstLaunchAt\": \"2026-01-01T00:00:00.000Z\"}\n",
    )
    .unwrap();

    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let sync_result = sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(sync_result.changed_files, 0);

    let report_result = report(&connection, &query("all")).unwrap();
    let copilot = report_result
        .sources
        .iter()
        .find(|source| source.source == "copilot")
        .unwrap();
    assert_ne!(copilot.status, "error");
    assert_ne!(copilot.error, "Unable to read local usage records");

    // 2. Add valid session-state/events.jsonl and extra.json with comments
    let session_dir = copilot_dir.join("session-state");
    fs::create_dir_all(&session_dir).unwrap();
    fs::write(
        session_dir.join("extra.json"),
        "// Session notes or metadata\n{\"customInfo\": \"value\"}\n",
    )
    .unwrap();
    let timestamp = Local
        .with_ymd_and_hms(2026, 10, 29, 12, 0, 0)
        .unwrap()
        .to_rfc3339();
    fs::write(
        session_dir.join("events.jsonl"),
        format!(
            "{}\n",
            serde_json::json!({
                "timestamp": timestamp,
                "model": "copilot-model",
                "usage": {
                    "input_tokens": 100,
                    "output_tokens": 50,
                    "total_tokens": 150
                }
            })
        ),
    )
    .unwrap();

    sync(&mut connection, &home, None, |_| {}).unwrap();
    let report_after = report(&connection, &query("all")).unwrap();
    let copilot_after = report_after
        .sources
        .iter()
        .find(|source| source.source == "copilot")
        .unwrap();
    assert_eq!(copilot_after.status, "ok");
    assert_eq!(copilot_after.error, "");
    assert_eq!(copilot_after.totals.total_tokens, 150);

    let _ = &root;
}

#[test]
fn preserves_native_reported_cost_and_1h_cache_creation_pricing() {
    let root = test_root("native-cost-1h");
    let connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    let today = day_offset(0);
    // Unpriced custom model with authoritative native reported cost
    connection
        .execute(
            "INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens,
                    output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples, cache_creation_1h_tokens, reported_cost_usd, reported_samples)
                 VALUES ('f1', 'opencode', ?1, 'unlisted-custom-model', 1000, 500, 0, 0, 0, 1500, 1, 0, 0.42, 1)",
            [&today],
        )
        .unwrap();
    // Claude Opus 4.6 with 400k 5m writes ($6.25/1M -> $2.50) + 600k 1h writes ($10.00/1M -> $6.00) = $8.50
    connection
        .execute(
            "INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens,
                    output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens,
                    total_tokens, samples, cache_creation_1h_tokens, reported_cost_usd, reported_samples)
                 VALUES ('f2', 'claude', ?1, 'claude-opus-4-6', 0, 0, 0, 1000000, 0, 1000000, 1, 600000, 0.0, 0)",
            [&today],
        )
        .unwrap();

    let rep = report(&connection, &query("7d")).unwrap();
    let opencode = rep.sources.iter().find(|s| s.source == "opencode").unwrap();
    assert_eq!(opencode.models.len(), 1);
    assert!(opencode.models[0].priced);
    assert!((opencode.models[0].cost_usd - 0.42).abs() < 1e-9);

    let claude = rep.sources.iter().find(|s| s.source == "claude").unwrap();
    assert_eq!(claude.models.len(), 1);
    assert!(claude.models[0].priced);
    assert!((claude.models[0].cost_usd - 8.50).abs() < 1e-6);
    let _ = &root;
}

#[test]
fn migrates_v1_database_and_rescans_present_files_preserving_archived() {
    let root = test_root("v1-to-v2");
    let home = root.join("home");
    let db_path = root.join("agent_usage.db");
    let live_file = home.join(".pi/agent/sessions/live.jsonl");
    fs::create_dir_all(live_file.parent().unwrap()).unwrap();
    write_sample(&live_file, 100, 20);
    let (size, mtime) = file_stamp(&live_file).unwrap();

    // Build a synthetic v1 database with stale inflated live row + archived row
    let raw = Connection::open(&db_path).unwrap();
    raw.execute_batch(
        "CREATE TABLE agent_usage_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
             CREATE TABLE agent_usage_sources (source TEXT PRIMARY KEY NOT NULL, last_present_at INTEGER NOT NULL DEFAULT 0, last_scan_at INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'empty', error TEXT NOT NULL DEFAULT '');
             CREATE TABLE agent_usage_files (file_key TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, scanned_at INTEGER NOT NULL, present INTEGER NOT NULL DEFAULT 1);
             CREATE TABLE agent_usage_daily (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, PRIMARY KEY (file_key, day, model)) WITHOUT ROWID;
             CREATE TABLE agent_usage_hourly (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, PRIMARY KEY (file_key, day, hour, model)) WITHOUT ROWID;
             PRAGMA user_version = 1;",
    )
    .unwrap();
    // Simulate v1 mixed-slash key (e.g. `.pi/agent/sessions\live.jsonl` on Windows)
    let live_key = format!("pi:{}", live_file.to_string_lossy().replace('\\', "/"));
    raw.execute(
        "INSERT INTO agent_usage_files VALUES (?1, 'pi', ?2, ?3, ?4, 1, 1)",
        params![live_key, live_file.to_string_lossy().to_string(), size, mtime],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO agent_usage_daily VALUES (?1, 'pi', '2026-10-29', 'model-a', 9999, 0, 0, 0, 0, 9999, 1)",
        [&live_key],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO agent_usage_files VALUES ('pi:archived', 'pi', 'archived', 1, 1, 1, 0)",
        [],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO agent_usage_daily VALUES ('pi:archived', 'pi', '2026-10-28', 'model-a', 50, 0, 0, 0, 0, 50, 1)",
        [],
    )
    .unwrap();
    // Simulate v1 OpenCode DB + duplicate legacy storage JSON file
    raw.execute(
        "INSERT INTO agent_usage_files VALUES ('opencode:db.db', 'opencode', 'db.db', 1, 1, 1, 1)",
        [],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO agent_usage_files VALUES ('opencode:storage/msg.json', 'opencode', 'storage/msg.json', 1, 1, 1, 1)",
        [],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO agent_usage_daily VALUES ('opencode:storage/msg.json', 'opencode', '2026-10-29', 'gpt-5', 777, 0, 0, 0, 0, 777, 1)",
        [],
    )
    .unwrap();
    drop(raw);

    // Opening upgrades schema to v2, normalizes keys, retires v1 opencode JSON duplicates,
    // and invalidates live file stamps.
    let mut connection = open_store_at(&db_path).unwrap();
    let res = sync(&mut connection, &home, None, |_| {}).unwrap();
    assert_eq!(res.changed_files, 1);

    let rep = report(&connection, &query("all")).unwrap();
    let pi = rep.sources.iter().find(|s| s.source == "pi").unwrap();
    // Live row rebuilt (120) + archived row preserved (50) = 170 (no mixed-slash duplication)
    assert_eq!(pi.totals.total_tokens, 170);
    assert_eq!(pi.status, "ok");
    let opencode = rep.sources.iter().find(|s| s.source == "opencode").unwrap();
    // Duplicate v1 opencode storage JSON row was retired on migration
    assert_eq!(opencode.totals.total_tokens, 0);
    let _ = &root;
}

#[test]
fn deduplicates_shared_message_ids_across_forked_sessions() {
    let root = test_root("cross-file-dedup");
    let home = root.join("home");
    let proj = home.join(".claude/projects/myproj");
    fs::create_dir_all(&proj).unwrap();
    let ts = local_timestamp(2026, 10, 29, 12);

    let parent = proj.join("parent.jsonl");
    let fork = proj.join("fork.jsonl");
    let shared = json!({
        "type": "assistant",
        "timestamp": ts,
        "message": {
            "id": "msg-shared-1",
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 100, "output_tokens": 20}
        }
    });
    let fork_only = json!({
        "type": "assistant",
        "timestamp": ts,
        "message": {
            "id": "msg-fork-2",
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 50, "output_tokens": 10}
        }
    });
    fs::write(&parent, format!("{shared}\n")).unwrap();
    fs::write(&fork, format!("{shared}\n{fork_only}\n")).unwrap();

    let mut connection = open_store_at(&root.join("agent_usage.db")).unwrap();
    sync(&mut connection, &home, None, |_| {}).unwrap();
    let rep = report(&connection, &query("all")).unwrap();
    let claude = rep.sources.iter().find(|s| s.source == "claude").unwrap();
    assert_eq!(claude.totals.samples, 2);
    assert_eq!(claude.totals.total_tokens, 180); // 120 + 60, not 120 + 120 + 60
    assert_eq!(claude.status, "ok");
    let _ = &root;
}

#[test]
fn resolves_agent_usage_prices_for_variants_and_suffixes() {
    let prices = load_agent_usage_prices();
    for model in [
        "gemini-4-carbon",
        "gemini-4-argon-high",
        "gemini-4-neon-xhigh",
        "gemini-4-hydrogen-tiered",
        "gemini-flash-worker-agy",
        "gemini-pro-orchestrator",
        "gemini-3.8-flash-tiered",
        "claude-opus-4-6-thinking",
        "claude-opus-4.6",
        "claude-sonnet-5-5-max",
        "claude-opus-5-5@default",
        "claude-sonnet-4-6[1m]",
        "anthropic.claude-sonnet-4-5-20250929-v1",
        "gpt-5.4-high",
        "gpt-5.1-codex-max",
        "global:deepseek-v4.1-flash",
        "custom-local:deepseek-flash",
        "workbuddyglobal-deepseek-v4.1-flash",
        "grok-4.6-build",
        "kimi-k3.1-pro",
        "minimax-m2.7",
        "glm-5.3",
        "qwen4-max",
    ] {
        assert!(
            resolve_agent_usage_price(&prices, model).is_some(),
            "expected pricing match for model `{model}`"
        );
    }
    // Distinct pricing preserved for real `-max` models
    let qwen_max = resolve_agent_usage_price(&prices, "qwen4-max").unwrap();
    assert!((qwen_max.prompt - 1.5).abs() < 1e-9);
    let codex_max = resolve_agent_usage_price(&prices, "gpt-5.1-codex-max").unwrap();
    assert!((codex_max.prompt - 1.25).abs() < 1e-9);
}
