use super::*;
use serde_json::json;

pub(super) struct TempDir(PathBuf);
impl TempDir {
    pub(super) fn new(name: &str) -> Self {
        let p = ecpa_core::unique_test_temp_path(&format!("cpa-gui-usage-{name}"));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    pub(super) fn path(&self) -> &Path { &self.0 }
}
impl Drop for TempDir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

struct TestUsageDb {
    _dir: Option<TempDir>,
    root: Option<PathBuf>,
    conn: Option<Connection>,
}

impl TestUsageDb {
    fn mem() -> Self {
        let conn = Connection::open_in_memory().unwrap();
        initialize_usage_schema(&conn).unwrap();
        Self { _dir: None, root: None, conn: Some(conn) }
    }
    fn temp(name: &str) -> Self {
        let dir = TempDir::new(name);
        let root = dir.path().to_path_buf();
        initialize_usage_storage_at(&root).unwrap();
        let conn = open_usage_database_at(&root).unwrap();
        Self { _dir: Some(dir), root: Some(root), conn: Some(conn) }
    }
    fn temp_raw(name: &str) -> Self {
        let dir = TempDir::new(name);
        let root = dir.path().to_path_buf();
        Self { _dir: Some(dir), root: Some(root), conn: None }
    }
    fn root(&self) -> &Path { self.root.as_deref().unwrap() }
    fn conn(&self) -> &Connection { self.conn.as_ref().unwrap() }
    fn conn_mut(&mut self) -> &mut Connection { self.conn.as_mut().unwrap() }
    fn close(&mut self) { self.conn = None; }
    fn reopen(&mut self) { self.conn = Some(open_usage_database_at(self.root()).unwrap()); }
    fn reinit(&mut self) { self.close(); initialize_usage_storage_at(self.root()).unwrap(); self.reopen(); }
    fn insert(&mut self, records: &[UsageRecord]) -> usize { insert_usage_records(self.conn_mut(), records).unwrap() }
    fn scalar<T: rusqlite::types::FromSql>(&self, sql: &str) -> T { self.conn().query_row(sql, [], |r| r.get(0)).unwrap() }
    fn full_vacuums(&self) -> u64 { USAGE_FULL_VACUUM_COUNTS.lock().unwrap().get(&self.root().join(USAGE_DATABASE_FILE)).copied().unwrap_or(0) }
    fn inc_vacuums(&self) -> u64 { USAGE_INCREMENTAL_VACUUM_COUNTS.lock().unwrap().get(&self.root().join(USAGE_DATABASE_FILE)).copied().unwrap_or(0) }
    fn disk_bytes(&self) -> u64 { usage_database_disk_bytes(self.root()).unwrap() }
    fn seed_sized(&mut self, prefix: &str, start_ts: i64, count: i64, bytes: usize) {
        let payload = "x".repeat(bytes);
        let tx = self.conn_mut().transaction().unwrap();
        for offset in 0..count {
            let ts = start_ts + offset;
            tx.execute(
                "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, model, failure_body, created_at) VALUES (?1, ?2, ?3, '2026-01-01T00', 'retention-test', ?4, ?2)",
                params![format!("{prefix}-{ts}"), format!("2026-01-01T00:00:{:03}Z", ts % 60), ts, payload],
            ).unwrap();
        }
        tx.commit().unwrap();
    }
    fn ingest_failure_batches(&mut self, source: &str, day: &str, prefix: &str, batches: i64, per_batch: i64, ch: &str) {
        let (cfg, payload) = (GuiConfigFile::default(), ch.repeat(1_800));
        for b in 0..batches {
            let items = (0..per_batch).map(|i| {
                let seq = b * per_batch + i;
                json!({"timestamp": format!("{day}T12:{:02}:{:02}+08:00", (seq / 60) % 60, seq % 60), "request_id": format!("{prefix}-{seq}"), "model": "retention-test", "failed": true, "failure_status": 429, "failure_body": payload, "tokens": {"input_tokens": 100, "output_tokens": 0}})
            }).collect();
            enqueue_usage_queue_items(self.conn_mut(), source, items).unwrap();
            let out = process_usage_inbox(self.conn_mut(), &cfg).unwrap();
            assert_eq!(out.inserted, per_batch as usize);
            assert!(self.disk_bytes() <= BYTES_PER_MB, "disk size exceeded limit on batch {b}");
        }
    }
}
impl Drop for TestUsageDb { fn drop(&mut self) { self.conn = None; } }

fn load_usage_events(conn: &Connection, query: &UsageQuery, cfg: &GuiConfigFile) -> Result<UsageEventPage, String> {
    load_usage_events_with_notes(conn, query, cfg, &HashMap::new())
}

fn norm(val: Value) -> UsageRecord { normalize_usage_record(val, &GuiConfigFile::default()).unwrap() }

#[test]
fn usage_export_keeps_an_open_readers_previous_snapshot() {
    use std::io::Read;
    let dir = TempDir::new("export-reader");
    let file = dir.path().join("usage.csv");
    fs::write(&file, "previous export").unwrap();
    let mut reader = fs::File::open(&file).unwrap();

    write_usage_events_export(&file.to_string_lossy(), "complete replacement").unwrap();

    let mut snapshot = String::new();
    reader.read_to_string(&mut snapshot).unwrap();
    assert_eq!(snapshot, "previous export");
    assert_eq!(fs::read_to_string(&file).unwrap(), "complete replacement");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(unix)]
fn assert_failed_usage_export_is_not_published(test_name: &str, existing: bool) {
    const CHILD_PATH: &str = "ECPA_TEST_USAGE_EXPORT_FILE_LIMIT_PATH";
    if let Some(path) = std::env::var_os(CHILD_PATH) {
        let path = PathBuf::from(path);
        let result = write_usage_events_export(&path.to_string_lossy(), &"x".repeat(16 * 1024));
        assert!(result.is_err(), "the child file-size limit must reject the write");
        if existing {
            assert_eq!(fs::read(&path).unwrap(), b"previous export");
        } else {
            assert!(!path.exists(), "a failed export must not publish a partial file");
        }
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), usize::from(existing));
        return;
    }

    let dir = TempDir::new("export-write-failure");
    let file = dir.path().join("usage.csv");
    if existing { fs::write(&file, "previous export").unwrap(); }
    // Restrict only the child process. The shell's file-size unit is 512 or
    // 1024 bytes on supported Unix platforms, both below the 16 KiB payload.
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$@\"", "usage-export-test"])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env(CHILD_PATH, &file)
        .output().unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"), "child did not run the requested test");
    assert!(output.status.success(), "child failed: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[test]
#[cfg(unix)]
fn usage_export_preserves_previous_file_on_a_disk_write_failure() {
    assert_failed_usage_export_is_not_published("usage::tests::usage_export_preserves_previous_file_on_a_disk_write_failure", true);
}

#[test]
#[cfg(unix)]
fn usage_export_does_not_publish_a_new_partial_file_on_write_failure() {
    assert_failed_usage_export_is_not_published("usage::tests::usage_export_does_not_publish_a_new_partial_file_on_write_failure", false);
}

#[test]
#[cfg(unix)]
fn usage_export_preserves_existing_file_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("export-permissions");
    let file = dir.path().join("usage.csv");
    fs::write(&file, "previous").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();

    write_usage_events_export(&file.to_string_lossy(), "replacement").unwrap();

    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
#[cfg(unix)]
fn usage_export_follows_existing_and_dangling_file_symlinks() {
    use std::os::unix::fs::symlink;
    for existing in [true, false] {
        let dir = TempDir::new("export-symlink");
        let file = dir.path().join("actual.csv");
        let link = dir.path().join("selected.csv");
        if existing { fs::write(&file, "previous").unwrap(); }
        symlink("actual.csv", &link).unwrap();

        write_usage_events_export(&link.to_string_lossy(), "replacement").unwrap();

        assert_eq!(fs::read_to_string(&file).unwrap(), "replacement");
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    }
}

#[test]
#[cfg(unix)]
fn usage_export_supports_a_long_destination_filename() {
    let dir = TempDir::new("export-long-name");
    let file = dir.path().join(format!("{}.csv", "x".repeat(240)));

    write_usage_events_export(&file.to_string_lossy(), "complete").unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "complete");
}

fn manual_price(model: &str, prompt: f64, completion: f64, cache_read: Option<f64>) -> ModelPrice {
    ModelPrice {
        model: model.into(), prompt, completion, cache_read: cache_read.unwrap_or(0.0),
        prompt_configured: true, completion_configured: true, cache_read_configured: cache_read.is_some(),
        source: "manual".into(), ..ModelPrice::default()
    }
}

pub(super) fn sample_record(id: &str, timestamp: &str, model: &str) -> UsageRecord {
    UsageRecord {
        id: id.into(), row_id: None, timestamp: timestamp.into(), latency_ms: 100, ttft_ms: Some(20),
        source: "source".into(), source_display: String::new(), auth_index: "auth".into(),
        failed: false, canceled: false, failure_status: 0, failure_body: String::new(),
        provider: "openai".into(), api_group_key: "hash".into(), model: model.into(), response_model: String::new(),
        cost: None, alias: String::new(), client_ip: None, x_forwarded_for: None, user_agent: None,
        reasoning_effort: "high".into(), service_tier: String::new(), response_service_tier: String::new(),
        executor_type: String::new(), endpoint: "POST /v1/responses".into(), auth_type: "oauth".into(),
        api_key_hash: "hash".into(), api_key_display: "12••••".into(), api_key_remark: "Built-in key".into(),
        request_id: id.into(), session_id: String::new(), parent_session_id: String::new(), generate: true, cached_tokens: 2, collector_source: "test".into(),
        tokens: UsageTokenStats { input_tokens: 10, output_tokens: 20, reasoning_tokens: 5, cache_read_tokens: 2, cache_creation_tokens: 0, total_tokens: 30 },
    }
}

fn create_legacy_v2_database(root: &Path) -> Connection {
    fs::create_dir_all(root).unwrap();
    let conn = Connection::open(root.join(USAGE_DATABASE_FILE)).unwrap();
    conn.execute_batch(
        "CREATE TABLE usage_metadata (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
         CREATE TABLE usage_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT, event_key TEXT NOT NULL UNIQUE, timestamp TEXT NOT NULL,
            timestamp_ms INTEGER NOT NULL, local_hour TEXT NOT NULL, latency_ms INTEGER NOT NULL DEFAULT 0, ttft_ms INTEGER,
            source TEXT NOT NULL DEFAULT '', auth_index TEXT NOT NULL DEFAULT '', failed INTEGER NOT NULL DEFAULT 0,
            provider TEXT NOT NULL DEFAULT '', model TEXT NOT NULL DEFAULT '', alias TEXT NOT NULL DEFAULT '',
            reasoning_effort TEXT NOT NULL DEFAULT '', service_tier TEXT NOT NULL DEFAULT '', response_service_tier TEXT NOT NULL DEFAULT '',
            executor_type TEXT NOT NULL DEFAULT '', endpoint TEXT NOT NULL DEFAULT '', auth_type TEXT NOT NULL DEFAULT '',
            api_key_hash TEXT NOT NULL DEFAULT '', api_key_display TEXT NOT NULL DEFAULT '', api_key_remark TEXT NOT NULL DEFAULT '',
            request_id TEXT NOT NULL DEFAULT '', input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
            reasoning_tokens INTEGER NOT NULL DEFAULT 0, cache_read_tokens INTEGER NOT NULL DEFAULT 0,
            cache_creation_tokens INTEGER NOT NULL DEFAULT 0, total_tokens INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL
         ); PRAGMA user_version = 2;",
    ).unwrap();
    conn
}

#[tokio::test]
async fn redis_usage_queue_and_subscription_behavior() {
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let legacy_msg = r#"{"request_id":"legacy"}"#;
    let expectations = vec![
        (USAGE_QUEUE_KEY, "-ERR unsupported channel 'usage'\r\n".to_string()),
        (LEGACY_USAGE_QUEUE_KEY, "*0\r\n".to_string()),
        (LEGACY_USAGE_QUEUE_KEY, format!("*1\r\n${}\r\n{legacy_msg}\r\n", legacy_msg.len())),
    ];
    let server = tokio::spawn(async move {
        for (key, reply) in expectations {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut auth = [0_u8; 26]; s.read_exact(&mut auth).await.unwrap();
            assert_eq!(&auth, b"*2\r\n$4\r\nAUTH\r\n$6\r\nsecret\r\n");
            s.write_all(b"+OK\r\n").await.unwrap();
            let bs = USAGE_QUEUE_BATCH_SIZE.to_string();
            let pop_exp = format!("*3\r\n$4\r\nLPOP\r\n${}\r\n{key}\r\n${}\r\n{bs}\r\n", key.len(), bs.len());
            let mut pop = vec![0_u8; pop_exp.len()]; s.read_exact(&mut pop).await.unwrap();
            assert_eq!(pop, pop_exp.as_bytes());
            s.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let cfg = GuiConfigFile { port, management_secret_key: "secret".into(), ..Default::default() };
    let mut source = RedisUsageQueueSource::default();
    let first = source.pull(&cfg, &CancellationToken::new()).await.unwrap();
    assert_eq!((first.source.as_str(), first.messages.is_empty()), ("redis_pull:queue", true));
    let second = source.pull(&cfg, &CancellationToken::new()).await.unwrap();
    assert_eq!((second.source.as_str(), second.messages), ("redis_pull:queue", vec![legacy_msg.to_string()]));
    server.await.unwrap();

    for (msg, ok) in [
        ("ERR unsupported channel 'usage'", true), ("ERR unsupported queue 'usage'", true),
        ("CPA usage subscription authentication failed", false), ("connection refused", false),
    ] { assert_eq!(redis_pull_can_try_legacy_queue(msg), ok, "{msg}"); }

    // Burst coalescing + disconnect preservation
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let sub_server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut auth = [0_u8; 26]; s.read_exact(&mut auth).await.unwrap();
        s.write_all(b"+OK\r\n").await.unwrap();
        let mut sub = [0_u8; 30]; s.read_exact(&mut sub).await.unwrap();
        s.write_all(b"*3\r\n$9\r\nsubscribe\r\n$5\r\nusage\r\n:1\r\n").await.unwrap();
        for i in 0..5 {
            let p = format!("{{\"request_id\":\"burst-{i}\"}}");
            s.write_all(format!("*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n{p}\r\n", p.len()).as_bytes()).await.unwrap();
        }
    });
    let mut sub = UsageSubscription::connect(port, "secret").await.unwrap();
    let batch = receive_subscription_batch(&mut sub, &CancellationToken::new(), Duration::from_secs(2), Duration::from_millis(200), 100).await;
    assert!(batch.received_any && !batch.cancelled && batch.disconnect_error.is_some());
    assert_eq!((batch.messages.len(), batch.messages[0].as_str(), batch.messages[4].as_str()), (5, "{\"request_id\":\"burst-0\"}", "{\"request_id\":\"burst-4\"}"));
    sub_server.await.unwrap();
}

#[tokio::test]
async fn background_usage_jobs_limit_database_concurrency() {
    use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};
    let (active, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let jobs: Vec<_> = (0..6).map(|i| {
        let (a, p) = (active.clone(), peak.clone());
        tokio::spawn(run_usage_task(move || {
            p.fetch_max(a.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(10));
            a.fetch_sub(1, Ordering::SeqCst);
            Ok(i)
        }))
    }).collect();
    for (i, j) in jobs.into_iter().enumerate() { assert_eq!(j.await.unwrap().unwrap(), i); }
    assert!(peak.load(Ordering::SeqCst) <= 2 && active.load(Ordering::SeqCst) == 0);
}

#[test]
fn single_scan_analysis_matches_independent_categories_for_mixed_data_and_filters() {
    let mut db = TestUsageDb::mem();
    let records: Vec<_> = (0..600).map(|i| {
        let mut r = sample_record(&format!("analysis-{i}"), if i % 2 == 0 { "2026-08-27T00:00:00Z" } else { "2026-08-28T00:00:00Z" }, [" Model-A ", "model-a", "", "unknown", "Model-B"][i % 5]);
        r.alias = ["", " model-alias ", ""][i % 3].into();
        r.provider = ["openai", "claude", " "][i % 3].into();
        r.source = ["source-a", " ", "source-b", "sk-secret-source"][i % 4].into();
        r.api_key_hash = ["hash-a", "hash-b", " "][i % 3].into();
        r.api_key_remark = ["", " alpha ", "zeta", "Test note"][i % 4].into();
        r.api_key_display = ["", "ab••••", "xy••••"][i % 3].into();
        r.failed = i % 3 == 0; r.canceled = i % 6 == 0; r.tokens.total_tokens = (i % 17) as u64;
        r
    }).collect();
    db.insert(&records);
    let cfg = GuiConfigFile::default();
    let canon = |mut cats: Vec<UsageCategory>| { cats.sort_by(|l, r| l.key.cmp(&r.key)); serde_json::to_value(cats).unwrap() };
    for q in [
        UsageQuery::default(),
        UsageQuery { model: Some("MODEL-A".into()), ..Default::default() },
        UsageQuery { provider: Some("claude".into()), ..Default::default() },
        UsageQuery { source: Some("source-a".into()), ..Default::default() },
        UsageQuery { api_key_hash: Some("hash-a".into()), ..Default::default() },
        UsageQuery { failed: Some(true), canceled: Some(false), ..Default::default() },
        UsageQuery { canceled: Some(true), ..Default::default() },
        UsageQuery { start: Some("2026-08-28T00:00:00Z".into()), ..Default::default() },
        UsageQuery { model: Some("not-present".into()), ..Default::default() },
    ] {
        let act = load_usage_analysis(db.conn(), &q, &cfg).unwrap();
        assert_eq!(canon(act.models), canon(load_simple_categories(db.conn(), &q, USAGE_DISPLAY_MODEL_SQL, "unknown").unwrap()));
        assert_eq!(canon(act.providers), canon(load_simple_categories(db.conn(), &q, "provider", "Unknown Provider").unwrap()));
        assert_eq!(canon(act.sources), canon(load_source_categories(db.conn(), &q, &cfg).unwrap()));
        assert_eq!(canon(act.api_keys), canon(load_api_key_categories(db.conn(), &q).unwrap()));
    }
}

#[test]
fn model_categories_and_filter_keep_aliases_separate() {
    let mut db = TestUsageDb::mem();
    let recs: Vec<_> = ["", "model-fast", "model-high", "model-fast"].into_iter().enumerate().map(|(i, a)| {
        let mut r = sample_record(&format!("model-alias-{i}"), "2026-09-25T00:00:00Z", "base-model"); r.alias = a.into(); r
    }).collect();
    db.insert(&recs);
    let cfg = GuiConfigFile::default();
    let counts: HashMap<_, _> = load_usage_analysis(db.conn(), &UsageQuery::default(), &cfg).unwrap().models.into_iter().map(|c| (c.key, c.requests)).collect();
    assert_eq!((counts.len(), counts["base-model"], counts["model-fast"], counts["model-high"]), (3, 1, 2, 1));
    let trend: HashSet<_> = load_usage_overview(db.conn(), &UsageQuery::default()).unwrap().timeline.into_iter().flat_map(|p| p.models.into_iter().map(|m| m.key)).collect();
    assert_eq!(trend, ["base-model", "model-fast", "model-high"].into_iter().map(str::to_string).collect());
    for (m, exp) in [("base-model", 1), ("model-fast", 2), ("model-high", 1)] {
        let q = UsageQuery { model: Some(m.into()), ..Default::default() };
        let f = load_usage_analysis(db.conn(), &q, &cfg).unwrap();
        assert_eq!((f.models.len(), f.models[0].key.as_str(), f.models[0].requests, load_usage_events(db.conn(), &q, &cfg).unwrap().total), (1, m, exp, exp as usize));
    }
}

#[test]
fn collector_state_idle_poll_and_export_validation() {
    let state = UsageCollectorState::default();
    state.set_total_records(40);
    state.apply_record_changes(4, 2);
    assert_eq!(state.status().unwrap().total_records, 42);
    state.apply_record_changes(0, 100);
    assert_eq!(state.status().unwrap().total_records, 0);

    for (n, exp) in [(1, 1), (2, 2), (3, 3), (u32::MAX, 3)] { assert_eq!(idle_poll_seconds(n), exp); }

    let dir = TempDir::new("export");
    let file = dir.path().join("usage.csv");
    fs::write(&file, "old").unwrap();
    write_usage_events_export(&file.to_string_lossy(), "\u{feff}id\r\n1").unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "\u{feff}id\r\n1");
    assert!(validated_usage_export_path("usage.csv").is_err());
    assert!(validated_usage_export_path(&dir.path().to_string_lossy()).is_err());
    assert!(write_usage_events_export(&dir.path().join("missing/usage.csv").to_string_lossy(), "id").is_err());
}

#[tokio::test]
async fn selected_instance_pulls_into_its_own_persistent_database() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = TempDir::new("instance-isolation");
    let (base, gui) = (dir.path().join("usage-records"), GuiConfigFile::default());
    let ev = |id: &str| json!({"request_id":id,"model":"shared-model","generate":true,"tokens":{"total_tokens":3}});
    let local = database_root(base.clone(), None);
    initialize_usage_storage_at(&local).unwrap();
    persist_queue_items_from_source(&local, "local", vec![ev("built-in")], &gui).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let fixture = tokio::spawn(async move {
        for (id, req_id) in [("first", "first-1"), ("second", "second-1"), ("first", "first-2")] {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0; 4096]; let n = s.read(&mut buf).await.unwrap();
            let hdr = std::str::from_utf8(&buf[..n]).unwrap();
            assert!(hdr.starts_with(&format!("GET /{id}/v8/management/observability/usage/queue?count=")) && hdr.contains(&format!("authorization: Bearer key-{id}")));
            let body = json!([ev(req_id)]).to_string();
            s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    let (first, second) = (crate::remote_cpa::Target::new(&format!("{origin}/first"), "key-first").unwrap(), crate::remote_cpa::Target::new(&format!("{origin}/second"), "key-second").unwrap());
    for inst in [&first, &second, &first] {
        let root = database_root(base.clone(), Some(inst));
        initialize_usage_storage_at(&root).unwrap();
        let app = collector_test_app();
        Collector::new(&app, &CancellationToken::new(), &root).collect_external_batch(inst, &gui).await.unwrap();
    }
    fixture.await.unwrap();
    {
        let mut conn = open_usage_database_at(&database_root(base.clone(), Some(&second))).unwrap();
        save_usage_database_limit(&conn, 9).unwrap(); shrink_usage_database_to_mb(&mut conn, 1).unwrap();
    }
    for (target, id, exp, lim) in [(None, "built-in", vec!["built-in"], 0), (Some(&first), "first", vec!["first-1", "first-2"], 0), (Some(&second), "second", vec!["second-1"], 9)] {
        let conn = open_usage_database_at(&database_root(base.clone(), target)).unwrap();
        let keys: Vec<String> = query_vec(&conn, "SELECT event_key FROM usage_events ORDER BY id", [], "k", |r| r.get(0)).unwrap();
        assert_eq!(keys, exp, "{id}");
        assert_eq!(load_usage_overview(&conn, &UsageQuery::default()).unwrap().total_requests as usize, exp.len());
        assert_eq!(load_usage_database_limit(&conn).unwrap(), lim);
    }
}

#[test]
fn model_capabilities_parse_match_and_sqlite_roundtrip() {
    let md = parse_models_dev_capabilities(&json!({
        "scnet-token-plan": {"api": "https://api.scnet.cn/api/llm/v1", "models": {
            "GLM-5.3-Flash": {"limit": {"context": 1000000, "output": 131072}, "modalities": {"input": ["text", "image", "video", "pdf"], "output": ["text"]}, "reasoning": true},
            "no-limits": {"cost": {"input": 0}}
        }}, "empty-provider": {"models": {}}
    }).to_string(), 42).unwrap();
    assert_eq!((md.len(), md[0].model.as_str(), md[0].context_window, md[0].max_output_tokens, md[0].source.as_str(), md[0].source_model_id.as_str(), md[0].updated_at_ms),
        (1, "GLM-5.3-Flash", Some(1_000_000), Some(131_072), "models.dev", "scnet-token-plan/GLM-5.3-Flash", 42));
    assert_eq!(md[0].input_modalities, vec!["text", "image", "video", "pdf"]);

    let ll = parse_litellm_capabilities(&json!({
        "gpt-6-sol": {"max_input_tokens": 272000, "max_output_tokens": 64000, "supports_vision": true},
        "text-only": {"max_input_tokens": 128000}, "unusable": {"mode": "embedding"}
    }).to_string(), 7).unwrap();
    assert_eq!(ll.len(), 2);
    let vis = ll.iter().find(|e| e.model == "gpt-6-sol").unwrap();
    assert_eq!((vis.context_window, vis.max_output_tokens, vis.source.as_str()), (Some(272_000), Some(64_000), "litellm-sync"));
    assert_eq!(vis.input_modalities, vec!["text", "image"]);
    let txt = ll.iter().find(|e| e.model == "text-only").unwrap();
    assert_eq!((txt.context_window, txt.max_output_tokens, txt.input_modalities.as_slice()), (Some(128_000), None, &["text".to_string()][..]));

    let caps = vec![
        ModelCapabilities { model: "GLM-5.3-Flash".into(), context_window: Some(1_000_000), ..Default::default() },
        ModelCapabilities { model: "DeepSeek-V4.1-Flash".into(), context_window: Some(1_000_000), ..Default::default() },
    ];
    assert_eq!(find_model_capabilities(&caps, "GLM-5.3-Flash").unwrap().context_window, Some(1_000_000));
    assert!(find_model_capabilities(&caps, "glm-5.3-flash").is_some());
    assert!(find_model_capabilities(&caps, "deepseek-v4.1-flash-1017").is_some());
    assert!(find_model_capabilities(&caps, "SCNet-Max").is_none() && find_model_capabilities(&caps, "  ").is_none());

    let db = TestUsageDb::temp("model-capabilities");
    upsert_model_capabilities(db.conn(), &[
        ModelCapabilities { model: "GLM-5.3-Flash".into(), context_window: Some(1_000_000), max_output_tokens: Some(131_072), input_modalities: vec!["text".into(), "image".into()], source: "models.dev".into(), source_model_id: "scnet-token-plan/GLM-5.3-Flash".into(), updated_at_ms: 11 },
        ModelCapabilities { model: " ".into(), context_window: Some(1), ..Default::default() },
    ]).unwrap();
    let loaded = load_model_capabilities(db.conn()).unwrap();
    assert_eq!((loaded.len(), loaded[0].model.as_str(), loaded[0].context_window, loaded[0].max_output_tokens), (1, "GLM-5.3-Flash", Some(1_000_000), Some(131_072)));
    assert_eq!(loaded[0].input_modalities, vec!["text", "image"]);
    upsert_model_capabilities(db.conn(), &[ModelCapabilities { model: "GLM-5.3-Flash".into(), context_window: Some(2_000_000), source: "litellm-sync".into(), updated_at_ms: 22, ..Default::default() }]).unwrap();
    let reloaded = load_model_capabilities(db.conn()).unwrap();
    assert_eq!((reloaded.len(), reloaded[0].context_window, reloaded[0].source.as_str()), (1, Some(2_000_000), "litellm-sync"));
}

#[test]
fn legacy_usage_storage_is_moved_with_nested_files() {
    let dir = TempDir::new("storage-location-migration");
    let (src, dst) = (dir.path().join("legacy").join(USAGE_DIR_NAME), dir.path().join("application-support").join(USAGE_DIR_NAME));
    fs::create_dir_all(src.join(USAGE_BACKUP_DIR_NAME)).unwrap();
    fs::write(src.join(USAGE_DATABASE_FILE), b"database").unwrap();
    fs::write(src.join(USAGE_BACKUP_DIR_NAME).join("usage.db.backup"), b"backup").unwrap();
    migrate_usage_storage_directory(&src, &dst).unwrap();
    assert!(!src.exists());
    assert_eq!(fs::read(dst.join(USAGE_DATABASE_FILE)).unwrap(), b"database");
    assert_eq!(fs::read(dst.join(USAGE_BACKUP_DIR_NAME).join("usage.db.backup")).unwrap(), b"backup");
}

#[test]
fn database_limit_persistence_shrink_and_retention() {
    let mut db = TestUsageDb::temp("db-limit-persist");
    assert_eq!(load_usage_database_limit(db.conn()).unwrap(), 0);
    assert!(shrink_usage_database_to_mb(db.conn_mut(), 0).is_err());
    save_usage_database_limit(db.conn(), 128).unwrap();
    db.reopen();
    assert_eq!(load_usage_database_limit(db.conn()).unwrap(), 128);

    // One-time shrink preserves automatic limit
    db.seed_sized("one-time-shrink", 0, 320, 8 * 1024);
    assert!(shrink_usage_database_to_mb(db.conn_mut(), 1).unwrap() > 0);
    assert_eq!(load_usage_database_limit(db.conn()).unwrap(), 128);
    assert!(db.disk_bytes() <= BYTES_PER_MB);

    // Auto-limit deletes oldest rows while retaining newest record
    let mut ret = TestUsageDb::temp("db-limit-retention");
    save_usage_database_limit(ret.conn(), 1).unwrap();
    ret.seed_sized("retention", 0, 512, 8 * 1024);
    enqueue_usage_queue_items(ret.conn_mut(), "retention-test", vec![json!({
        "timestamp": "2026-09-18T12:00:00+08:00", "request_id": "newest-retained-record",
        "model": "retention-test", "tokens": {"input_tokens": 1, "output_tokens": 1}
    })]).unwrap();
    let out = process_usage_inbox(ret.conn_mut(), &GuiConfigFile::default()).unwrap();
    assert!(out.inserted == 1 && out.deleted > 0);
    let (rem, oldest, newest): (u64, i64, u64) = ret.conn().query_row(
        "SELECT COUNT(*), MIN(timestamp_ms), SUM(CASE WHEN request_id = 'newest-retained-record' THEN 1 ELSE 0 END) FROM usage_events",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    assert!(rem > 0 && rem < 513 && oldest > 0 && newest == 1);
    assert!(usage_database_active_bytes(ret.conn()).unwrap() <= BYTES_PER_MB && ret.disk_bytes() <= BYTES_PER_MB);
    let settings = load_usage_storage_settings(ret.conn(), ret.root(), out.deleted).unwrap();
    assert_eq!((settings.max_database_size_mb, settings.total_records, settings.deleted_records), (1, rem, out.deleted));
}

#[test]
fn usage_database_limit_vacuum_and_legacy_auto_vacuum_upgrades() {
    // Steady-state incremental DB avoids repeated full VACUUM
    let mut db = TestUsageDb::temp("steady-state");
    assert_eq!(usage_database_auto_vacuum(db.conn()).unwrap(), SQLITE_AUTO_VACUUM_INCREMENTAL);
    save_usage_database_limit(db.conn(), 1).unwrap();
    db.seed_sized("initial", 1_000, 140, 8 * 1024);
    assert!(enforce_usage_database_limit(db.conn_mut()).unwrap() > 0 && db.disk_bytes() <= BYTES_PER_MB);
    assert_eq!(db.full_vacuums(), 0);
    assert!(db.inc_vacuums() >= 1);
    db.ingest_failure_batches("steady-test", "2026-09-18", "steady", 30, 15, "y");
    assert_eq!(db.full_vacuums(), 0);
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events WHERE request_id = 'steady-449'"), 1);

    // Legacy auto_vacuum=NONE oversized DB upgrades with at most 1 VACUUM, then 0 in steady state
    let mut leg = TestUsageDb::temp_raw("legacy-av-upgrade");
    {
        let c = open_usage_database_at(leg.root()).unwrap();
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
        initialize_usage_schema(&c).unwrap();
        assert_eq!(usage_database_auto_vacuum(&c).unwrap(), 0);
        save_usage_database_limit(&c, 1).unwrap();
        leg.conn = Some(c);
        leg.seed_sized("legacy-row", 10_000, 160, 8 * 1024);
        truncate_usage_database_wal(leg.conn());
        assert!(leg.disk_bytes() > BYTES_PER_MB);
    }
    leg.reinit();
    assert_eq!(leg.scalar::<i64>("PRAGMA user_version"), USAGE_DATABASE_SCHEMA_VERSION);
    assert_eq!((load_usage_database_limit(leg.conn()).unwrap(), usage_database_auto_vacuum(leg.conn()).unwrap(), leg.full_vacuums()), (1, SQLITE_AUTO_VACUUM_INCREMENTAL, 1));
    assert!(leg.disk_bytes() <= BYTES_PER_MB);
    assert_eq!(leg.scalar::<i64>("SELECT COUNT(*) FROM usage_events WHERE event_key = 'legacy-row-10159'"), 1);
    leg.ingest_failure_batches("post-upgrade", "2026-09-19", "post-upgrade", 25, 15, "z");
    assert_eq!(leg.full_vacuums(), 1);

    // Unlimited or below-limit legacy DBs upgrade with 0 VACUUM
    for (suffix, limit_mb) in [("unlimited", 0_u64), ("below-limit", 64_u64)] {
        let mut noop = TestUsageDb::temp_raw(&format!("legacy-noop-{suffix}"));
        {
            let c = open_usage_database_at(noop.root()).unwrap();
            c.pragma_update(None, "journal_mode", "WAL").unwrap();
            initialize_usage_schema(&c).unwrap();
            if limit_mb > 0 { save_usage_database_limit(&c, limit_mb).unwrap(); }
            noop.conn = Some(c);
            noop.seed_sized("keep", 1_000, 20, 1024);
        }
        noop.reinit();
        assert_eq!((noop.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), usage_database_auto_vacuum(noop.conn()).unwrap(), noop.full_vacuums()), (20, 0, 0));
    }

    // Non-evictable oversize inbox rows must not spin full VACUUM
    let mut non_evict = TestUsageDb::temp("non-evictable");
    save_usage_database_limit(non_evict.conn(), 1).unwrap();
    let payload = "p".repeat(16 * 1024);
    let tx = non_evict.conn_mut().transaction().unwrap();
    for i in 0..90 {
        tx.execute("INSERT INTO usage_inbox (source, message_hash, raw_message, status, attempt_count, received_at, created_at, updated_at) VALUES ('test', ?1, ?2, 'pending', 0, '2026-09-18T00:00:00Z', '2026-09-18T00:00:00Z', '2026-09-18T00:00:00Z')", params![format!("hash-{i}"), payload]).unwrap();
    }
    tx.commit().unwrap();
    truncate_usage_database_wal(non_evict.conn());
    assert!(non_evict.disk_bytes() > BYTES_PER_MB);
    for _ in 0..10 { assert_eq!(enforce_usage_database_limit(non_evict.conn_mut()).unwrap(), 0); }
    assert_eq!(non_evict.full_vacuums(), 0);
}

#[test]
fn token_breakdown_parsing_valid_and_rejected_shapes() {
    let valid = json!({
        "request_id": "issue-652-probe", "timestamp": "2026-11-15T23:50:49Z",
        "executor_type": "executorAdapter", "provider": "example-plugin", "auth_type": "oauth", "model": "claude-sonnet-4-5",
        "tokens": {"input_tokens": 15, "output_tokens": 4, "cached_tokens": 1000, "cache_read_tokens": 0, "cache_creation_tokens": 1000, "total_tokens": 1019},
        "accounting_version": 2,
        "token_breakdown": {
            "schema_version": 2, "quality": "complete", "total_tokens": 1019,
            "input": {"total_tokens": 1015, "uncached_tokens": 15, "cache_read_tokens": 0, "cache_write_tokens": 1000},
            "output": {"total_tokens": 4, "non_reasoning_tokens": 4, "reasoning_tokens": 0}, "unclassified_tokens": 0
        }
    });
    let o = valid.as_object().unwrap();
    let p = parse_token_breakdown(o, o.get("tokens").and_then(Value::as_object), true).unwrap();
    assert_eq!((p.input_total, p.uncached, p.cache_read, p.cache_write, p.output_total, p.reasoning, p.total, p.quality),
        (1015, 15, 0, 1000, 4, 0, 1019, TokenQuality::Complete));

    for (name, val, pass_tok, cr_present) in [
        ("contradicts_raw", json!({"tokens":{"input_tokens":15,"output_tokens":4,"cache_read_tokens":0,"cache_creation_tokens":1000,"total_tokens":1019},"token_breakdown":{"schema_version":2,"quality":"complete","total_tokens":5000,"input":{"total_tokens":1015,"uncached_tokens":15,"cache_read_tokens":0,"cache_write_tokens":1000},"output":{"total_tokens":4,"non_reasoning_tokens":4,"reasoning_tokens":0},"unclassified_tokens":0}}), true, true),
        ("missing_bucket", json!({"tokens":{"input_tokens":15,"output_tokens":4,"total_tokens":1019},"token_breakdown":{"schema_version":2,"quality":"complete","total_tokens":1019,"input":{"total_tokens":1015,"uncached_tokens":15,"cache_read_tokens":0},"output":{"total_tokens":4,"non_reasoning_tokens":4,"reasoning_tokens":0},"unclassified_tokens":0}}), true, true),
        ("inconsistent_quality", json!({"tokens":{"input_tokens":0,"output_tokens":0,"total_tokens":10},"token_breakdown":{"schema_version":2,"quality":"inconsistent","total_tokens":10,"input":{"total_tokens":0,"uncached_tokens":0,"cache_read_tokens":0,"cache_write_tokens":0},"output":{"total_tokens":0,"non_reasoning_tokens":0,"reasoning_tokens":0},"unclassified_tokens":10}}), false, false),
        ("unknown_schema", json!({"tokens":{"input_tokens":10,"output_tokens":0,"total_tokens":10},"token_breakdown":{"schema_version":3,"quality":"complete","total_tokens":10,"input":{"total_tokens":10,"uncached_tokens":10,"cache_read_tokens":0,"cache_write_tokens":0},"output":{"total_tokens":0,"non_reasoning_tokens":0,"reasoning_tokens":0},"unclassified_tokens":0}}), false, false),
    ] {
        let obj = val.as_object().unwrap();
        let tok = pass_tok.then(|| obj.get("tokens").and_then(Value::as_object)).flatten();
        assert!(parse_token_breakdown(obj, tok, cr_present).is_none(), "{name}");
    }
}

#[test]
fn repairs_legacy_claude_input_and_removes_unknown_records() {
    let mut db = TestUsageDb::temp("claude-input-migration");
    db.conn().execute(
        "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, provider, executor_type, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, created_at) VALUES ('legacy-claude', '2026-08-27T00:00:00Z', 1, '2026-08-27T00', 'claude', 'ClaudeExecutor', 100, 20, 600, 20, 740, '2026-08-27T00:00:00Z')",
        [],
    ).unwrap();
    db.close();
    let r1 = repair_usage_cache_records_at(db.root()).unwrap();
    assert_eq!((r1.scanned, r1.repaired, r1.backup_path.is_some()), (1, 1, true));
    db.reopen();
    let row: (i64, i64, i64) = db.conn().query_row("SELECT input_tokens, total_tokens, cached_tokens FROM usage_events WHERE event_key = 'legacy-claude'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(row, (720, 740, 620));
    db.close();
    let r2 = repair_usage_cache_records_at(db.root()).unwrap();
    assert_eq!((r2.scanned, r2.repaired), (0, 0));
    db.reopen();
    assert_eq!(db.scalar::<i64>("SELECT input_tokens FROM usage_events WHERE event_key = 'legacy-claude'"), 720);

    let mut unk = TestUsageDb::temp("unknown-repair");
    for (key, idx) in [("refresh-control", 1_i64), ("support-refresh-control", 2), ("legitimate-unknown", 3)] {
        unk.conn().execute(
            "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, provider, model, request_id, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, latency_ms, failed, canceled, generate, created_at) VALUES (?1, '2026-08-27T00:00:00Z', ?2, '2026-08-27T00', '', 'unknown', '', 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, '2026-08-27T00:00:00Z')",
            params![key, idx],
        ).unwrap();
    }
    unk.close();
    let res = repair_usage_cache_records_at(unk.root()).unwrap();
    assert_eq!((res.scanned, res.repaired, res.deleted), (3, 0, 3));
    unk.reopen();
    assert_eq!(unk.scalar::<i64>("SELECT COUNT(*) FROM usage_events WHERE model = 'unknown'"), 0);
}

#[test]
fn masking_upstreams_keys_sources_and_notes() {
    assert_eq!((mask_api_key("123456").as_str(), mask_api_key("sk-1234567890").as_str()), ("12••••", "sk-1••••7890"));
    assert_eq!((api_key_category_label("Production".into(), "12••••".into()).as_str(), api_key_category_label(String::new(), "123456".into()).as_str()), ("Production", "12••••"));
    assert_eq!(record_time_fields(&sample_record("id", "2026-07-17T20:30:00+08:00", "model")).1.len(), "2026-07-17-20".len());

    // Source display prefers remark, masks secret fallbacks, and masks conflicting record remarks
    let secret = "sk-1234567890abcdefghijklmnopqrstuvwxyz";
    let mut cfg = GuiConfigFile::default();
    cfg.api_access_remarks.push(crate::GuiApiAccessRemark { provider_section: "codex-api-key".into(), api_key_hash: hash_text(secret), record_hash: String::new(), remark: "Production".into() });
    assert_eq!(usage_source_display(&cfg, "codex", secret), "Production");
    assert_eq!(usage_source_display(&GuiConfigFile::default(), "codex", secret), "sk-1••••wxyz");
    assert_eq!(usage_source_display(&cfg, "codex", "account@example.com"), "account@example.com");
    let mut conflict = GuiConfigFile::default();
    for (rh, rm) in [("a".repeat(64), "Production"), ("b".repeat(64), "Test")] {
        conflict.api_access_remarks.push(crate::GuiApiAccessRemark { provider_section: "codex-api-key".into(), api_key_hash: hash_text(secret), record_hash: rh, remark: rm.into() });
    }
    assert_eq!(usage_source_display(&conflict, "codex", secret), "sk-1••••wxyz");

    // Upstream exact identity filter & no secret leakage
    let (mut db, empty_cfg) = (TestUsageDb::mem(), GuiConfigFile::default());
    let recs: Vec<_> = [("AccountA", "codex"), ("accounta", "codex"), ("", "claude"), ("", "gemini")].into_iter().enumerate().map(|(i, (a, p))| {
        let mut r = sample_record(&format!("upstream-{i}"), "2026-10-11T00:00:00Z", "model");
        r.auth_index = a.into(); r.provider = p.into(); r.source = "sk-shared-upstream-secret-for-test".into(); r
    }).collect();
    db.insert(&recs);
    let all = load_usage_analysis(db.conn(), &UsageQuery::default(), &empty_cfg).unwrap();
    assert_eq!(all.upstreams.len(), 4);
    for up in all.upstreams {
        let q = UsageQuery { upstream: Some(up.category.key.clone()), ..Default::default() };
        let (page, ov) = (load_usage_events(db.conn(), &q, &empty_cfg).unwrap(), load_usage_overview(db.conn(), &q).unwrap());
        assert_eq!((page.total, ov.total_requests), (1, 1));
        if !page.items[0].auth_index.is_empty() { assert_eq!(page.items[0].source_display, up.category.label); }
        assert!(!page.items[0].source_display.contains("secret") && !up.category.key.contains("secret") && !up.category.label.contains("secret"));
    }
    assert_eq!(load_usage_events(db.conn(), &UsageQuery { upstream: Some("auth:unknown".into()), ..Default::default() }, &empty_cfg).unwrap().total, 0);

    // Key labels track current config remarks & fall back to historical when deleted
    let (mut kdb, key) = (TestUsageDb::mem(), "test-client-key-for-usage-labels");
    let mut kcfg = GuiConfigFile { api_keys: vec![crate::GuiApiKeyEntry { key: key.into(), remark: "Codex".into() }], ..Default::default() };
    let mut old = sample_record("old-label", "2026-10-10T00:00:00Z", "model");
    old.api_key_hash = hash_text(key); old.api_key_remark = "ZCODE".into();
    let mut recent = old.clone();
    recent.id = "new-label".into(); recent.request_id = "new-label".into(); recent.timestamp = "2026-10-11T00:00:00Z".into(); recent.api_key_remark = "Zcode".into();
    kdb.insert(&[old, recent]);
    let kq = UsageQuery { api_key_hash: Some(hash_text(key)), ..Default::default() };
    for remark in ["Codex", "Renamed", ""] {
        kcfg.api_keys[0].remark = remark.into();
        let (an, ev) = (load_usage_analysis(kdb.conn(), &kq, &kcfg).unwrap(), load_usage_events(kdb.conn(), &kq, &kcfg).unwrap());
        let exp = if remark.is_empty() { mask_api_key(key) } else { remark.into() };
        assert_eq!((an.api_keys.len(), an.api_keys[0].key.as_str(), an.api_keys[0].requests, an.api_keys[0].label.as_str(), ev.total), (1, hash_text(key).as_str(), 2, exp.as_str(), 2));
        assert!(ev.items.iter().all(|i| i.api_key_remark == remark && i.api_key_display == mask_api_key(key)));
    }
    kcfg.api_keys.clear();
    assert_eq!(load_usage_analysis(kdb.conn(), &kq, &kcfg).unwrap().api_keys[0].label, "Zcode");
    let ev = load_usage_events(kdb.conn(), &kq, &kcfg).unwrap();
    assert_eq!((ev.items[0].api_key_remark.as_str(), ev.items[1].api_key_remark.as_str()), ("Zcode", "ZCODE"));

    // Source notes vs request key notes independence
    let mut ndb = TestUsageDb::mem();
    let mut ncfg = GuiConfigFile { api_keys: vec![crate::GuiApiKeyEntry { key: "client-key".into(), remark: "Client note".into() }], ..Default::default() };
    for (sec, rm) in [("xai-api-key", "Grok API note"), ("codex-api-key", "Other API note")] {
        ncfg.api_access_remarks.push(crate::GuiApiAccessRemark { provider_section: sec.into(), api_key_hash: hash_text("sk-upstream-test"), record_hash: String::new(), remark: rm.into() });
    }
    let mut oauth = sample_record("notes-oauth", "2026-08-27T00:00:00Z", "grok");
    oauth.provider = "grok".into(); oauth.source = "account@example.com".into(); oauth.auth_index = "grok-file".into(); oauth.api_key_hash = hash_text("client-key");
    let (mut api, mut hist) = (oauth.clone(), oauth.clone());
    api.id = "notes-api".into(); api.source = "sk-upstream-test".into(); api.auth_index = "grok-api".into();
    hist.id = "notes-historical".into(); hist.auth_index = "retired-grok-file".into();
    ndb.insert(&[oauth, api, hist]);
    let q = UsageQuery::default();
    let notes = HashMap::from([("grok-file".into(), "Grok credential note".into())]);
    let an = load_usage_analysis_with_notes(ndb.conn(), &q, &ncfg, &notes).unwrap();
    assert_eq!(an.sources.iter().find(|c| c.key == "account@example.com").unwrap().label, "Grok credential note");
    assert_eq!(an.sources.iter().find(|c| c.key == "sk-upstream-test").unwrap().label, "Grok API note");
    assert_eq!(an.api_keys[0].label, "Client note");
    assert_eq!(an.upstreams.iter().find(|c| c.category.key == "auth:grok-file").unwrap().category.label, "account@example.com");
    let ev = load_usage_events_with_notes(ndb.conn(), &q, &ncfg, &notes).unwrap();
    assert!(ev.items.iter().all(|i| i.api_key_remark == "Client note"));
    assert_eq!(ev.items.iter().find(|i| i.auth_index == "grok-file").unwrap().source_display, "account@example.com");
    let upd = HashMap::from([("grok-file".into(), "Updated note".into())]);
    let an = load_usage_analysis_with_notes(ndb.conn(), &q, &ncfg, &upd).unwrap();
    assert_eq!(an.sources.iter().find(|c| c.key == "account@example.com").unwrap().label, "Updated note");
    assert_eq!(an.upstreams.iter().find(|c| c.category.key == "auth:grok-file").unwrap().category.label, "account@example.com");
    let conf = HashMap::from([("grok-file".into(), "First note".into()), ("retired-grok-file".into(), "Different note".into())]);
    assert_eq!(load_usage_analysis_with_notes(ndb.conn(), &q, &ncfg, &conf).unwrap().sources.iter().find(|c| c.key == "account@example.com").unwrap().label, "account@example.com");

    // Shared notes & missing auth_index fallback
    let mut adb = TestUsageDb::mem();
    let recs: Vec<_> = [("first", "first@example.com", "auth-first"), ("second", "second@example.com", "auth-second"), ("legacy", "legacy@example.com", "")].into_iter().map(|(id, acc, auth)| {
        let mut r = sample_record(id, "2026-10-11T00:00:00Z", "model"); r.source = acc.into(); r.auth_index = auth.into(); r.provider = "codex".into(); r
    }).collect();
    adb.insert(&recs);
    let shared = HashMap::from([("auth-first".into(), "Work".into()), ("auth-second".into(), "Work".into())]);
    let ev = load_usage_events_with_notes(adb.conn(), &q, &empty_cfg, &shared).unwrap();
    for e in &ev.items { assert!(e.source_display.contains(&e.source) && (e.auth_index.is_empty() || !e.source_display.contains("Work"))); }
    let an = load_usage_analysis_with_notes(adb.conn(), &q, &empty_cfg, &shared).unwrap();
    for e in ev.items.iter().filter(|e| !e.auth_index.is_empty()) {
        assert_eq!(an.upstreams.iter().find(|u| u.category.key == format!("auth:{}", e.auth_index)).unwrap().category.label, e.source_display);
    }
    let mut fb = sample_record("client-fallback", "2026-10-11T00:00:00Z", "model");
    fb.source = "retired-client-key".into(); fb.api_key_hash = hash_text(&fb.source); fb.auth_index.clear(); fb.provider = "codex".into();
    adb.insert(&[fb]);
    assert_eq!(load_usage_events_with_notes(adb.conn(), &q, &empty_cfg, &shared).unwrap().items.iter().find(|e| e.source == "retired-client-key").unwrap().source_display, "codex");
}

#[test]
fn normalization_secrets_client_agent_and_response_model() {
    let cfg = GuiConfigFile { management_secret_key: "123456".into(), ..Default::default() };
    let rec = normalize_usage_record(json!({
        "timestamp": "2026-07-17T20:30:00+08:00", "request_id": "request-1", "api_key": "secret-client-key",
        "response_headers": {"authorization": ["secret-upstream-token"]}, "model": "gpt-test",
        "tokens": {"input_tokens": 10, "output_tokens": 20, "cached_tokens": 7, "cache_read_tokens": 5, "cache_creation_tokens": 2}
    }), &cfg).unwrap();
    let rendered = serde_json::to_string(&rec).unwrap();
    assert!(!rendered.contains("secret-client-key") && !rendered.contains("secret-upstream-token") && !rec.api_key_hash.is_empty());
    assert_eq!((rec.tokens.total_tokens, rec.tokens.cache_read_tokens), (30, 5));

    // Client agent roundtrip strips raw UA/IPs
    let mut db = TestUsageDb::temp("client-agent-roundtrip");
    let raw = "OpenClaw/2026.11.19 (/home/private; person@example.test; token=private-value)";
    db.insert(&[norm(json!({"request_id": "client-agent-roundtrip", "timestamp": "2026-11-19T08:00:00Z", "user_agent": raw, "client_ip": "192.0.2.1", "x_forwarded_for": "192.0.2.2", "model": "claude-test", "provider": "codex"}))]);
    assert_eq!(db.scalar::<String>("SELECT user_agent FROM usage_events LIMIT 1"), raw);
    let page = load_usage_events(db.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    let val = serde_json::to_value(&page.items[0]).unwrap();
    assert_eq!(val["client_agent"], "openclaw");
    for k in ["user_agent", "client_ip", "x_forwarded_for"] { assert!(val.get(k).is_none()); }
    let text = val.to_string();
    for p in ["/home/private", "person@example.test", "private-value", "192.0.2."] { assert!(!text.contains(p)); }
    assert_eq!(serde_json::to_value(norm(json!({"request_id": "sdk", "user_agent": "python-httpx/0.28 token=secret"}))).unwrap()["client_agent"], "other");
    assert!(serde_json::to_value(norm(json!({"request_id": "legacy", "provider": "codex", "model": "claude-code"}))).unwrap().get("client_agent").is_none());
    assert!(serde_json::to_value(norm(json!({"request_id": "not-header", "client_agent": "openclaw"}))).unwrap().get("client_agent").is_none());
    let imported: UsageRecord = serde_json::from_value(val.clone()).unwrap();
    assert_eq!(serde_json::to_value(imported).unwrap()["client_agent"], "openclaw");
    let mut legacy = val; legacy.as_object_mut().unwrap().remove("client_agent");
    assert!(serde_json::to_value(serde_json::from_value::<UsageRecord>(legacy).unwrap()).unwrap().get("client_agent").is_none());

    // response_model normalization, camelCase alias, JSON roundtrip, SQLite roundtrip & v5 migration
    for (rm, exp) in [(None, ""), (Some(json!(null)), ""), (Some(json!("  ")), ""), (Some(json!(" gemini-3.8-flash ")), "gemini-3.8-flash")] {
        let mut v = json!({"request_id": "rm-norm", "model": "gemini-3.8-flash-high", "alias": "client-alias"});
        if let Some(rm) = rm { v["response_model"] = rm; }
        let r = norm(v);
        assert_eq!((r.response_model.as_str(), r.model.as_str(), r.alias.as_str()), (exp, "gemini-3.8-flash-high", "client-alias"));
        assert_eq!(serde_json::to_value(&r).unwrap()["response_model"], exp);
    }
    let camel = norm(json!({"request_id": "compat", "requestedModel": "client-alias", "resolvedModel": "gpt-6-sol", "model": "display-model", "responseModel": " reported-model "}));
    assert_eq!((camel.alias.as_str(), camel.model.as_str(), camel.response_model.as_str()), ("client-alias", "gpt-6-sol", "reported-model"));

    let mut r = sample_record("response-json", "2026-07-17T20:30:00+08:00", "gpt-a");
    r.response_model = "gpt-upstream".into();
    let mut enc = serde_json::to_value(&r).unwrap();
    assert_eq!(serde_json::from_value::<UsageRecord>(enc.clone()).unwrap().response_model, "gpt-upstream");
    enc.as_object_mut().unwrap().remove("response_model");
    let dec: UsageRecord = serde_json::from_value(enc).unwrap();
    assert!(dec.response_model.is_empty() && dec.model == "gpt-a");

    let mut rdb = TestUsageDb::temp("response-model-v6");
    let mut sr = sample_record("rm-rt", "2026-07-17T20:30:00+08:00", "gemini-alias");
    sr.response_model = "gemini-3.8-flash-high".into();
    rdb.insert(&[sr]);
    let p = load_usage_events(rdb.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    assert_eq!((p.total, p.items[0].response_model.as_str(), p.items[0].model.as_str(), p.items[0].tokens.total_tokens), (1, "gemini-3.8-flash-high", "gemini-alias", 30));
    assert_eq!(serde_json::to_value(&p.items[0]).unwrap()["response_model"], "gemini-3.8-flash-high");

    let mut v5 = TestUsageDb::temp("v5-mig");
    v5.insert(&[sample_record("legacy-v5", "2026-07-17T20:30:00+08:00", "gpt-a")]);
    v5.conn().execute_batch("ALTER TABLE usage_events DROP COLUMN response_model; PRAGMA user_version = 5;").unwrap();
    assert!(!usage_table_columns(v5.conn(), "usage_events").unwrap().contains("response_model"));
    v5.reinit();
    let lp = load_usage_events(v5.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    assert_eq!((lp.total, lp.items[0].response_model.is_empty(), lp.items[0].tokens.total_tokens), (1, true, 30));
    let mut v6r = sample_record("new-v6", "2026-07-17T20:31:00+08:00", "gpt-b");
    v6r.response_model = "gpt-upstream".into();
    v5.insert(&[v6r]);
    v5.reinit();
    let p2 = load_usage_events(v5.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    assert_eq!((p2.total, p2.items[0].response_model.as_str(), p2.items[1].response_model.is_empty(), v5.scalar::<i64>("PRAGMA user_version")), (2, "gpt-upstream", true, USAGE_DATABASE_SCHEMA_VERSION));
}

#[test]
fn token_normalization_and_clamped_field_contracts() {
    assert_eq!(norm(json!({"request_id":"a","tokens":{"input_tokens":100,"cached_tokens":10,"cache_read_tokens":5,"cache_creation_tokens":2,"total_tokens":100}})).tokens.cache_read_tokens, 5);
    assert_eq!(norm(json!({"request_id":"b","tokens":{"input_tokens":100,"cached_tokens":10,"cache_creation_tokens":2,"total_tokens":100}})).tokens.cache_read_tokens, 10);

    let cl = norm(json!({"executor_type":"ClaudeExecutor","provider":"anthropic","request_id":"c","tokens":{"input_tokens":100,"output_tokens":20,"cache_read_tokens":600,"cache_creation_tokens":20,"total_tokens":120}}));
    assert_eq!((cl.tokens.input_tokens, cl.tokens.total_tokens, cl.tokens.cache_read_tokens), (720, 740, 600));
    let leg = norm(json!({"provider":"anthropic","auth_type":"oauth","request_id":"d","tokens":{"input_tokens":720,"output_tokens":20,"cache_read_tokens":600,"cache_creation_tokens":20,"total_tokens":740}}));
    assert_eq!((leg.tokens.input_tokens, leg.tokens.total_tokens), (1_340, 1_360));
    let unk = norm(json!({"provider":"custom","request_id":"u","tokens":{"input_tokens":100,"output_tokens":20,"cache_read_tokens":600,"total_tokens":120}}));
    assert_eq!((unk.tokens.input_tokens, unk.tokens.total_tokens, unk.tokens.cache_read_tokens), (100, 120, 600));

    for exec in ["", "unknown", "FutureExecutor"] {
        for auth in ["", "apikey", "api_key", "unknown", " OAUTH "] {
            let r = norm(json!({"request_id":"unres","executor_type":exec,"provider":"anthropic","auth_type":auth,"auth_index":"missing","tokens":{"input_tokens":100,"output_tokens":20,"cache_read_tokens":30,"total_tokens":120}}));
            let exp = if auth.trim().eq_ignore_ascii_case("oauth") { 130 } else { 100 };
            assert_eq!((r.tokens.input_tokens, r.tokens.total_tokens), (exp, exp + 20), "{exec}/{auth}");
        }
    }
    for explicit_read in [false, true] {
        let mut t = json!({"input_tokens":0,"output_tokens":0,"reasoning_tokens":0,"cached_tokens":30,"cache_creation_tokens":0,"total_tokens":30});
        if explicit_read { t["cache_read_tokens"] = json!(0); }
        let r = norm(json!({"request_id":"codex-cached","executor_type":"CodexExecutor","tokens":t}));
        assert_eq!((r.tokens.total_tokens, r.tokens.input_tokens, r.tokens.output_tokens, r.tokens.cache_read_tokens), (30, 0, 0, if explicit_read { 0 } else { 30 }));
    }
    for exec in ["ClaudeExecutor", "GeminiExecutor", "CodexExecutor"] {
        for field in ["input_tokens", "output_tokens", "reasoning_tokens", "cache_read_tokens", "cache_creation_tokens"] {
            let mut t = json!({"input_tokens":10,"output_tokens":5,"total_tokens":99});
            t[field] = json!(-1);
            assert_eq!(norm(json!({"request_id":"cc","executor_type":exec,"tokens":t})).tokens.total_tokens, 99, "{exec}/{field}");
        }
    }
    for exec in ["ClaudeExecutor", "GeminiExecutor", "CodexExecutor", "OpenAICompatExecutor", "KimiExecutor", "unknown"] {
        for field in ["input_tokens", "output_tokens", "total_tokens", "reasoning_tokens", "cache_read_tokens", "cache_creation_tokens", "cached_tokens"] {
            let mut t = json!({"input_tokens":10,"output_tokens":5,"total_tokens":0});
            t[field] = json!(-1);
            let exp = if matches!(field, "input_tokens" | "output_tokens" | "total_tokens") || (exec == "ClaudeExecutor" && field == "reasoning_tokens") { 0 } else { 15 };
            assert_eq!(norm(json!({"request_id":"cz","executor_type":exec,"tokens":t})).tokens.total_tokens, exp, "{exec}/{field}");
        }
    }
    for (exec, prov, t, ei, eo) in [
        ("ClaudeExecutor", "anthropic", json!({"input_tokens":10,"output_tokens":5,"cache_read_tokens":-1,"cache_creation_tokens":30,"total_tokens":99}), 10, 5),
        ("GeminiExecutor", "gemini", json!({"input_tokens":10,"output_tokens":-1,"reasoning_tokens":5,"total_tokens":99}), 10, 0),
        ("", "gemini", json!({"input_tokens":-1,"output_tokens":5,"reasoning_tokens":10,"total_tokens":15}), 0, 5),
        ("OpenAICompatExecutor", "openai", json!({"input_tokens":-1,"output_tokens":5,"reasoning_tokens":10,"total_tokens":15}), 0, 5),
    ] {
        let r = norm(json!({"request_id":"cf","executor_type":exec,"provider":prov,"auth_type":"oauth","tokens":t}));
        assert_eq!((r.tokens.input_tokens, r.tokens.output_tokens), (ei, eo), "{exec}/{prov}");
    }
    for exec in ["CodexExecutor", "KimiExecutor", "unknown"] {
        let r = norm(json!({"request_id":"cca","executor_type":exec,"tokens":{"input_tokens":100,"output_tokens":20,"cache_read_tokens":-1,"cached_tokens":30,"total_tokens":120}}));
        assert_eq!(r.tokens.cache_read_tokens, 0, "{exec}");
    }
}

#[test]
fn inbox_filtering_recovery_cleanup_health_checks_and_failures() {
    for (raw, ign) in [
        ("", true), ("  null\n", true), (r#"{"refresh":true}"#, true), (r#"{ "support_refresh" : true }"#, true),
        (r#"{"refresh":false}"#, false), (r#"{"refresh":true,"request_id":"usage"}"#, false), (r#"{"request_id":"usage"}"#, false), ("not-json", false),
    ] { assert_eq!(is_ignorable_usage_message(raw), ign, "{raw}"); }

    let cfg = GuiConfigFile::default();
    let db = TestUsageDb::temp("control-msgs");
    let ins = persist_queue_items_from_source(db.root(), HTTP_USAGE_QUEUE_SOURCE, vec![json!({"refresh":true}), json!({"support_refresh":true}), json!({"request_id":"real-usage","provider":"codex","model":"gpt-test"})], &cfg).unwrap();
    assert_eq!((ins.inserted, db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox"), db.scalar::<i64>("SELECT COUNT(*) FROM usage_events")), (1, 1, 1));

    let mut no_id = TestUsageDb::temp("missing-req-id");
    enqueue_usage_queue_items(no_id.conn_mut(), "redis_subscribe:usage", vec![json!({"provider":"codex","model":"gpt-test"})]).unwrap();
    let out = process_usage_inbox(no_id.conn_mut(), &cfg).unwrap();
    assert_eq!((out.inserted, no_id.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), no_id.scalar::<String>("SELECT status FROM usage_inbox").as_str()), (0, 0, "decode_failed"));

    let hc = TestUsageDb::temp("health-checks");
    let ins = persist_queue_items_from_source(hc.root(), HTTP_USAGE_QUEUE_SOURCE, vec![
        json!({"timestamp":"2026-07-29T10:00:00+08:00","request_id":"cherry-health-check","generate":false,"failed":false,"provider":"openai","model":"gpt-test","endpoint":"POST /v1/chat/completions","tokens":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}),
        json!({"timestamp":"2026-07-29T10:00:01+08:00","request_id":"websocket-zero-token","failed":false,"provider":"codex","model":"gpt-test","executor_type":"CodexWebsocketsExecutor","tokens":{"input_tokens":0,"output_tokens":0,"total_tokens":0}}),
    ], &cfg).unwrap();
    let ev = load_usage_events(hc.conn(), &UsageQuery { failed: Some(false), ..Default::default() }, &cfg).unwrap();
    assert_eq!((ins.inserted, ev.total), (2, 2));
    assert!(ev.items.iter().all(|e| !e.failed) && ev.items.iter().any(|e| e.request_id == "cherry-health-check") && ev.items.iter().any(|e| e.request_id == "websocket-zero-token"));

    let fail = TestUsageDb::temp("failure-details");
    persist_queue_items_from_source(fail.root(), HTTP_USAGE_QUEUE_SOURCE, vec![
        json!({"timestamp":"2026-07-29T10:00:00+08:00","request_id":"success","failed":false,"provider":"antigravity","model":"gemini-test"}),
        json!({"timestamp":"2026-07-29T10:00:01+08:00","request_id":"upstream-failure","failed":true,"provider":"antigravity","model":"gemini-test","fail":{"status_code":429,"body":{"error":{"message":"quota exhausted"}}}}),
        json!({"timestamp":"2026-07-29T10:00:02+08:00","request_id":"client-canceled","failed":true,"provider":"antigravity","model":"gemini-test","fail":{"status_code":499,"body":"context canceled"}}),
    ], &cfg).unwrap();
    let ov = load_usage_overview(fail.conn(), &UsageQuery::default()).unwrap();
    assert_eq!((ov.total_requests, ov.success_count, ov.failure_count, ov.canceled_count, ov.success_rate), (3, 1, 1, 1, 50.0));
    let fl = load_usage_events(fail.conn(), &UsageQuery { failed: Some(true), ..Default::default() }, &cfg).unwrap();
    assert_eq!((fl.total, fl.items[0].request_id.as_str(), fl.items[0].failure_status), (1, "upstream-failure", 429));
    assert!(fl.items[0].failure_body.contains("quota exhausted"));
    let cn = load_usage_events(fail.conn(), &UsageQuery { canceled: Some(true), ..Default::default() }, &cfg).unwrap();
    assert_eq!((cn.total, cn.items[0].request_id.as_str(), cn.items[0].canceled), (1, "client-canceled", true));

    let mut dur = TestUsageDb::temp("durable-inbox");
    enqueue_usage_queue_items(dur.conn_mut(), "http_pull", vec![json!({"timestamp":"2026-07-17T20:30:00+08:00","request_id":"request-1","model":"gpt-test","tokens":{"input_tokens":10,"output_tokens":20}}), json!("not-an-object")]).unwrap();
    dur.reopen();
    let ins = process_usage_inbox(dur.conn_mut(), &cfg).unwrap();
    assert_eq!((ins.inserted, dur.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), dur.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox WHERE status = 'processed'"), dur.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox WHERE status = 'decode_failed'")), (1, 1, 1, 1));

    let mut dup = TestUsageDb::temp("durable-dup-id");
    enqueue_usage_queue_items(dup.conn_mut(), "redis_subscribe:usage", vec![
        json!({"timestamp":"2026-07-17T20:30:00+08:00","request_id":"persistent-connection","model":"gpt-first","tokens":{"input_tokens":10,"output_tokens":20,"total_tokens":30}}),
        json!({"timestamp":"2026-07-17T20:31:00+08:00","request_id":"persistent-connection","model":"gpt-second","tokens":{"input_tokens":30,"output_tokens":40,"total_tokens":70}}),
    ]).unwrap();
    assert_eq!((process_usage_inbox(dup.conn_mut(), &cfg).unwrap().inserted, dup.scalar::<i64>("SELECT COUNT(*) FROM usage_events")), (2, 2));
    let rows = query_vec(dup.conn(), "SELECT event_key, model, total_tokens FROM usage_events ORDER BY id", [], "r", |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))).unwrap();
    assert_eq!(rows, vec![("persistent-connection".into(), "gpt-first".into(), 30), ("persistent-connection".into(), "gpt-second".into(), 70)]);

    let cln = TestUsageDb::temp("inbox-cleanup");
    let now = Local::now();
    let (d1, d8) = ((now - chrono::Duration::days(1)).to_rfc3339(), (now - chrono::Duration::days(8)).to_rfc3339());
    for (st, pa, ua) in [("processed", Some(d1.as_str()), d1.as_str()), ("pending", None, d8.as_str()), ("decode_failed", Some(d1.as_str()), d1.as_str()), ("discarded", Some(d8.as_str()), d8.as_str())] {
        cln.conn().execute("INSERT INTO usage_inbox (source, message_hash, raw_message, status, attempt_count, received_at, processed_at, created_at, updated_at) VALUES ('test', 'hash', '{}', ?1, 0, ?3, ?2, ?3, ?3)", params![st, pa, ua]).unwrap();
    }
    cleanup_usage_inbox(cln.conn(), now).unwrap();
    assert_eq!(query_vec(cln.conn(), "SELECT status FROM usage_inbox ORDER BY id", [], "s", |r| r.get::<_, String>(0)).unwrap(), vec!["pending", "decode_failed"]);
}

#[test]
fn sqlite_pragmas_migrations_and_duplicate_keys() {
    let db = TestUsageDb::temp("sqlite-pragmas");
    assert_eq!((db.scalar::<String>("PRAGMA journal_mode").to_ascii_lowercase().as_str(), db.scalar::<i64>("PRAGMA busy_timeout"), db.scalar::<i64>("PRAGMA foreign_keys"), db.root().join(USAGE_DATABASE_FILE).is_file()), ("wal", 5_000, 1, true));

    // Legacy v2 backup + migration + duplicate event_key allowed
    let mut v2 = TestUsageDb::temp_raw("keeper-v3-mig");
    {
        let c = create_legacy_v2_database(v2.root());
        c.execute(
            "INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, latency_ms, ttft_ms, source, auth_index, failed, provider, model, alias, reasoning_effort, service_tier, response_service_tier, executor_type, endpoint, auth_type, api_key_hash, api_key_display, api_key_remark, request_id, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, created_at) \
             VALUES ('request-1', '2026-07-17T20:30:00+08:00', 1784291400000, '2026-07-17-20', 100, 20, 'source', 'auth', 0, 'openai', 'gpt-test', 'alias-test', 'high', '', '', '', 'POST /v1/responses', 'oauth', 'legacy-hash', '12••••', 'Legacy key', 'request-1', 10, 20, 5, 2, 3, 30, '2026-07-17T20:30:01+08:00')", [],
        ).unwrap();
    }
    initialize_usage_storage_at(v2.root()).unwrap();
    v2.reinit();
    assert_eq!(v2.scalar::<i64>("PRAGMA user_version"), USAGE_DATABASE_SCHEMA_VERSION);
    let cols = usage_table_columns(v2.conn(), "usage_events").unwrap();
    assert!(cols.contains("response_model") && cols.contains("session_id") && cols.contains("parent_session_id"));
    let mig: (i64, i64, String, Option<String>, i64, String) = v2.conn().query_row("SELECT COUNT(*), SUM(total_tokens), api_group_key, model_alias, cached_tokens, collector_source FROM usage_events", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap();
    assert_eq!(mig, (1, 30, "legacy-hash".into(), Some("alias-test".into()), 5, "legacy_migration".into()));
    assert!(!get_metadata(v2.conn(), USAGE_DATABASE_MIGRATION_KEY, "m").unwrap().unwrap().is_empty());
    assert_eq!(fs::read_dir(v2.root().join(USAGE_BACKUP_DIR_NAME)).unwrap().count(), 1);
    assert_eq!(v2.conn().execute("INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, created_at) VALUES ('request-1', '2026-07-17T20:31:00+08:00', 1784291460000, '2026-07-17-20', '2026-07-17T20:31:01+08:00')", []).unwrap(), 1);
    assert_eq!(v2.scalar::<i64>("SELECT COUNT(*) FROM usage_events WHERE event_key = 'request-1'"), 2);

    // v4 failure detail backfill migration
    let mut v4 = TestUsageDb::temp("failure-v4");
    let mut fr = sample_record("legacy-canceled", "2026-07-17T20:30:00+08:00", "gemini-test"); fr.failed = true;
    v4.insert(&[fr]);
    v4.conn().execute(
        "INSERT INTO usage_inbox (source, message_hash, raw_message, status, attempt_count, usage_event_key, received_at, processed_at, created_at, updated_at) VALUES ('test', 'h', ?1, 'processed', 1, 'legacy-canceled', ?2, ?2, ?2, ?2)",
        params![json!({"request_id":"legacy-canceled","failed":true,"fail":{"status_code":499,"body":"client closed request"}}).to_string(), Local::now().to_rfc3339()],
    ).unwrap();
    v4.conn().execute("DELETE FROM usage_metadata WHERE key = ?1", params![USAGE_FAILURE_MIGRATION_KEY]).unwrap();
    v4.close();
    initialize_usage_storage_at(v4.root()).unwrap();
    v4.reinit();
    let mf: (i64, i64, String) = v4.conn().query_row("SELECT canceled, failure_status, failure_body FROM usage_events WHERE event_key = 'legacy-canceled'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(mf, (1, 499, "client closed request".into()));
    assert_eq!(v4.conn().query_row("SELECT COUNT(*) FROM usage_metadata WHERE key = ?1", params![USAGE_FAILURE_MIGRATION_KEY], |r| r.get::<_, i64>(0)).unwrap(), 1);

    // Duplicate event keys get distinct row_ids
    let mut dup = TestUsageDb::temp("dup-event-keys");
    assert_eq!(dup.insert(&[sample_record("request-1", "2026-07-17T20:30:00+08:00", "gpt-test")]), 1);
    assert_eq!(dup.insert(&[sample_record("request-1", "2026-07-17T20:31:00+08:00", "gpt-test-updated")]), 1);
    assert_eq!(dup.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 2);
    let ev = load_usage_events(dup.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    assert!(ev.items.len() == 2 && ev.items[0].id == ev.items[1].id && ev.items[0].row_id != ev.items[1].row_id);
    let ser = serde_json::to_value(&ev).unwrap();
    assert!(ser["items"][0]["row_id"].as_str().is_some() && ser["items"][0]["row_id"] != ser["items"][1]["row_id"]);

    // v3 unique event_key table rebuild migration
    let mut v5 = TestUsageDb::temp("event-key-v5");
    let tbl_sql: String = v5.scalar("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'usage_events'");
    for idx in query_vec(v5.conn(), "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'usage_events'", [], "i", |r| r.get::<_, String>(0)).unwrap() {
        v5.conn().execute(&format!("DROP INDEX {}", quote_sqlite_identifier(&idx)), []).unwrap();
    }
    v5.conn().execute("ALTER TABLE usage_events RENAME TO usage_events_previous", []).unwrap();
    v5.conn().execute_batch(&replace_sql_fragment_case_insensitive(&tbl_sql, "event_key TEXT NOT NULL,", "event_key TEXT NOT NULL UNIQUE,").unwrap()).unwrap();
    v5.conn().execute("DROP TABLE usage_events_previous", []).unwrap();
    let v5_root = v5.root().to_path_buf();
    migrate_usage_database(v5.conn_mut(), &v5_root).unwrap();
    v5.conn().execute("INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, created_at) VALUES ('persistent', '2026-07-17T20:30:00+08:00', 1, '2026-07-17-20', '2026-07-17T20:30:00+08:00'), ('persistent', '2026-07-17T20:31:00+08:00', 2, '2026-07-17-20', '2026-07-17T20:31:00+08:00')", []).unwrap();
    assert_eq!(v5.scalar::<i64>("SELECT COUNT(*) FROM usage_events WHERE event_key = 'persistent'"), 2);
    assert_eq!(v5.conn().query_row("SELECT COUNT(*) FROM usage_metadata WHERE key = ?1", params![USAGE_EVENT_KEY_MIGRATION_KEY], |r| r.get::<_, i64>(0)).unwrap(), 1);

    // Legacy hour & inbox JSON files migrate once
    let mut jm = TestUsageDb::temp_raw("legacy-json-mig");
    let (ev_dir, in_dir) = (jm.root().join(LEGACY_USAGE_EVENTS_DIR), jm.root().join(LEGACY_USAGE_INBOX_DIR));
    fs::create_dir_all(&ev_dir).unwrap(); fs::create_dir_all(&in_dir).unwrap();
    let mut r1 = serde_json::to_value(sample_record("request-1", "2026-07-17T20:30:00+08:00", "gpt-a")).unwrap();
    r1.as_object_mut().unwrap().remove("response_model");
    let mut r2 = sample_record("request-2", "2026-07-17T20:31:00+08:00", "gpt-b"); r2.response_model = "gpt-b-upstream".into();
    fs::write(ev_dir.join("2026-07-17-20.json"), serde_json::to_vec(&json!({"schemaVersion":USAGE_SCHEMA_VERSION,"hour":"2026-07-17-20","timezone":"+08:00","records":[r1]})).unwrap()).unwrap();
    fs::write(in_dir.join("pending.json"), serde_json::to_vec(&json!({"schemaVersion":USAGE_SCHEMA_VERSION,"records":[r2]})).unwrap()).unwrap();
    initialize_usage_storage_at(jm.root()).unwrap();
    jm.reinit();
    assert_eq!((jm.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), get_metadata(jm.conn(), LEGACY_JSON_MIGRATION_KEY, "m").unwrap().as_deref()), (2, Some("2")));
    let p = load_usage_events(jm.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    assert_eq!((p.items[0].response_model.as_str(), p.items[1].response_model.is_empty()), ("gpt-b-upstream", true));
}

#[test]
fn overview_reports_exact_request_bounds_for_rollups_and_credentials() {
    let mut db = TestUsageDb::temp("overview-bounds");
    let query = UsageQuery { upstream: Some("auth:auth".into()), ..Default::default() };
    let empty = load_usage_overview(db.conn(), &query).unwrap();
    assert_eq!((empty.first_seen_ms, empty.last_seen_ms), (None, None));

    let first = "2026-07-17T20:13:25.123+08:00";
    let last = "2026-07-17T20:42:03.456+08:00";
    let ms = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis();
    db.insert(&[sample_record("last", last, "gpt-a")]);
    let single = load_usage_overview(db.conn(), &query).unwrap();
    assert_eq!((single.first_seen_ms, single.last_seen_ms), (Some(ms(last)), Some(ms(last))));

    let mut other = sample_record("other", "2026-07-17T21:02:00+08:00", "gpt-a");
    other.auth_index = "other".into();
    let other_ms = ms(&other.timestamp);
    db.insert(&[other, sample_record("first", first, "gpt-a")]);
    let filtered = serde_json::to_value(load_usage_overview(db.conn(), &query).unwrap()).unwrap();
    assert_eq!(filtered["firstSeenMs"], ms(first));
    assert_eq!(filtered["lastSeenMs"], ms(last));
    let all = load_usage_overview(db.conn(), &UsageQuery::default()).unwrap();
    assert_eq!((all.first_seen_ms, all.last_seen_ms), (Some(ms(first)), Some(other_ms)));
}

#[test]
fn queries_timeline_and_overview_tps_calculations() {
    let (mut db, cfg) = (TestUsageDb::temp("sqlite-query"), GuiConfigFile::default());
    let mut failed = sample_record("request-2", "2026-07-17T21:30:00+08:00", "gpt-5.6-terra"); failed.failed = true;
    db.insert(&[sample_record("request-1", "2026-07-17T20:30:00+08:00", "gpt-a"), failed]);
    let q = UsageQuery { model: Some("GPT-5.6-TERRA".into()), failed: Some(true), page_size: Some(20), ..Default::default() };
    let (ov, an, ev) = (load_usage_overview(db.conn(), &q).unwrap(), load_usage_analysis(db.conn(), &q, &cfg).unwrap(), load_usage_events(db.conn(), &q, &cfg).unwrap());
    assert_eq!((ov.total_requests, ov.failure_count, ov.tps, ov.tps_sample_count, ov.cache_hit_rate, ov.priced_requests), (1, 1, 0.0, 0, 0.2, 1));
    assert!((ov.estimated_cost - 0.0002564).abs() < 1e-7);
    assert_eq!((ov.timeline.len(), ov.timeline[0].models.len(), ov.timeline[0].models[0].key.as_str(), an.models[0].key.as_str(), ev.total, ev.items[0].id.as_str()), (1, 1, "gpt-5.6-terra", "gpt-5.6-terra", 1, "request-2"));
    assert!(ov.timeline[0].tokens > 0);
    let exp = load_usage_events(db.conn(), &UsageQuery { page_size: Some(5_000), ..q }, &cfg).unwrap();
    assert_eq!((exp.page_size, exp.items.len()), (5_000, 1));

    // Half-hour timeline buckets
    let mut hb = TestUsageDb::temp("half-hour");
    hb.insert(&[sample_record("h1", "2026-07-17T20:10:00+08:00", "gpt-a"), sample_record("h2", "2026-07-17T20:40:00+08:00", "gpt-a")]);
    let hov = load_usage_overview(hb.conn(), &UsageQuery::default()).unwrap();
    assert_eq!(hov.timeline.len(), 2);
    assert!(hov.timeline[0].hour != hov.timeline[1].hour && hov.timeline.iter().all(|p| p.hour.ends_with("-00") || p.hour.ends_with("-30")));
    assert_eq!(hov.timeline.iter().map(|p| p.requests).sum::<u64>(), 2);

    // Weighted TPS (ttft vs total vs default) + edge exclusions
    let tps_rec = |id: &str, min: u32, lat: u64, ttft: Option<u64>, out: u64, failed: bool, canceled: bool, gen: bool| {
        let mut r = sample_record(id, &format!("2026-07-17T20:{min:02}:00+08:00"), "gpt-a");
        r.latency_ms = lat; r.ttft_ms = ttft; r.tokens.output_tokens = out; r.failed = failed; r.canceled = canceled; r.generate = gen; r
    };
    let mut tdb = TestUsageDb::temp("tps-overview");
    tdb.insert(&[
        tps_rec("t1", 30, 3_000, Some(1_000), 500, false, false, true),
        tps_rec("t2", 31, 5_000, Some(4_000), 50, false, false, true),
        tps_rec("t3", 32, 2_000, Some(1_900), 500, false, false, true),
        tps_rec("t4", 33, 2_000, Some(1_000), 99, false, false, true),
        tps_rec("t5", 34, 3_000, None, 500, false, false, true),
        tps_rec("t6", 35, 1_050, Some(1_000), 200, false, false, true),
        tps_rec("t7", 36, 3_000, Some(1_000), 500, true, false, true),
        tps_rec("t8", 37, 3_000, Some(1_000), 500, false, true, true),
        tps_rec("t9", 38, 3_000, Some(1_000), 500, false, false, false),
        tps_rec("t10", 39, 1_000, Some(0), 10, false, false, true),
    ]);
    let ttft_ov = load_usage_overview(tdb.conn(), &UsageQuery { speed_mode: Some("ttft".into()), ..Default::default() }).unwrap();
    let exp_ttft = (500.0 + 50.0 + 500.0 + 99.0) * 1000.0 / (2_000.0 + 1_000.0 + 100.0 + 1_000.0);
    assert!((ttft_ov.tps - exp_ttft).abs() < 1e-9 && ttft_ov.tps_sample_count == 4);
    let exp_tot = (500.0 + 50.0 + 500.0 + 99.0 + 500.0 + 200.0 + 10.0) * 1000.0 / (3_000.0 + 5_000.0 + 2_000.0 + 2_000.0 + 3_000.0 + 1_050.0 + 1_000.0);
    for mode in [Some("total".into()), None] {
        let ov = load_usage_overview(tdb.conn(), &UsageQuery { speed_mode: mode, ..Default::default() }).unwrap();
        assert!((ov.tps - exp_tot).abs() < 1e-9 && ov.tps_sample_count == 7);
    }

    for (name, recs, mode, exp_tps, exp_cnt) in [
        ("total-whole", vec![tps_rec("tot", 30, 2_000, Some(1_500), 10, false, false, true)], Some("total"), 5.0, 1),
        ("failed-excl", vec![tps_rec("fl", 30, 500, Some(20), 100, true, false, true)], None, 0.0, 0),
        ("zero-out-lat", vec![tps_rec("no", 30, 500, Some(20), 0, false, false, true), tps_rec("zl", 31, 0, Some(20), 100, false, false, true)], None, 0.0, 0),
    ] {
        let mut sdb = TestUsageDb::temp(name);
        sdb.insert(&recs);
        let ov = load_usage_overview(sdb.conn(), &UsageQuery { speed_mode: mode.map(str::to_string), ..Default::default() }).unwrap();
        assert_eq!((ov.tps, ov.tps_sample_count), (exp_tps, exp_cnt), "{name}");
    }
}

#[test]
fn bundled_prices_resolve_provider_ids_and_versioned_fast_tiers() {
    let index = bundled_price_index().unwrap();
    for (model, input, output, read, write) in [
        ("openai/gpt-6.3-astra", 8.0, 40.0, 0.4, Some(10.0)),
        ("anthropic/claude-opus-5.6", 4.0, 20.0, 0.2, Some(5.0)),
        ("anthropic/claude-sonnet-5.6", 2.0, 10.0, 0.1, Some(2.5)),
        ("google/gemini-4-carbon", 4.0, 20.0, 0.2, None),
        ("google/gemini-helium", 1.5, 7.5, 0.075, None),
        ("deepseek/deepseek-v4.1-flash-1214", 0.3, 1.2, 0.006, Some(0.0)),
    ] {
        let (_, price) = index.resolve(model, "").unwrap();
        assert_eq!((price.prompt, price.completion, price.cache_read), (input, output, read), "{model}");
        assert_eq!(price.cache_creation_configured.then_some(price.cache_creation), write, "{model}");
    }
    for model in ["gpt-6.1-terra", "gpt-6.2-sol", "openai/GPT-6.3-Astra"] {
        let (_, price) = index.resolve(model, "").unwrap();
        let tokens = CostTokens { input: 400_000, long_input: 300_000, ..Default::default() };
        for tier in ["fast", "priority"] {
            assert!((cost_for_price(model, tier, &tokens, price) - 1.4 * price.prompt).abs() < 1e-9);
        }
    }
}

#[test]
fn cost_estimation_pricing_catalogs_and_manual_prices() {
    // Request cost matches aggregate & recalculates on price updates
    let mut db = TestUsageDb::mem();
    let mut recs = Vec::new();
    for (idx, m) in ["gpt-6-sol", "gpt-5.6-terra", "xai/grok-4.7"].iter().enumerate() {
        for input in [200_000, 250_000, 300_000] {
            let mut r = sample_record(&format!("{idx}-{input}"), "2026-10-04T00:00:00Z", m);
            r.provider = if idx < 2 { "codex" } else { "openai" }.into();
            r.service_tier = "fast".into(); r.response_service_tier = "flex".into();
            r.tokens = UsageTokenStats { input_tokens: input, output_tokens: 500, reasoning_tokens: 100, cache_read_tokens: 100_000, cache_creation_tokens: 1_000, total_tokens: input + 500 };
            r.response_model = "unpriced-response-must-not-change-billing".into();
            recs.push(r);
        }
    }
    recs.push(sample_record("unknown-price", "2026-10-04T00:00:00Z", "unpriced-model"));
    db.insert(&recs);
    let (q, cfg) = (UsageQuery::default(), GuiConfigFile::default());
    let page = load_usage_events(db.conn(), &q, &cfg).unwrap();
    let (agg, priced) = load_estimated_cost(db.conn(), &build_usage_filter(&q)).unwrap();
    let total: f64 = page.items.iter().filter_map(|r| r.cost.as_ref().map(|c| c.total)).sum();
    assert!((agg - total).abs() < 1e-9 && priced == 9);
    assert!(page.items.iter().find(|r| r.id == "unknown-price").unwrap().cost.is_none());
    upsert_model_price(db.conn(), &ModelPrice { cache_creation_configured: true, ..manual_price("unpriced-model", 0.0, 0.0, Some(0.0)) }).unwrap();
    let upd = load_usage_events(db.conn(), &q, &cfg).unwrap();
    let free = upd.items.iter().find(|r| r.id == "unknown-price").unwrap();
    assert_eq!(free.cost.as_ref().unwrap().total, 0.0);
    assert!(serde_json::from_value::<UsageRecord>(serde_json::to_value(free).unwrap()).unwrap().cost.is_none());

    // GPT-5.6 & GPT-6 service tier + long context rules
    let terra = official_model_price("openai/gpt-5.6-terra").unwrap();
    let sol = official_model_price("gpt-6-sol").unwrap();
    let long = CostTokens { input: 300_000, output: 200_000, cache_read: 100_000, long_input: 300_000, long_output: 200_000, long_cache_read: 100_000, ..Default::default() };
    assert!((cost_for_price("openai/gpt-5.6-terra", "default", &CostTokens { input: 1_000_000, output: 1_000_000, cache_read: 200_000, cache_creation: 100_000, ..Default::default() }, &terra) - 13.69).abs() < 1e-6);
    assert!((cost_for_price("gpt-5.6-terra", "priority", &long, &terra) - 4.44).abs() < 1e-6);
    assert!(official_model_price("unpriced-model").is_none());
    assert!((cost_for_price("gpt-6-sol", "fast", &CostTokens { input: 1_000_000, output: 1_000_000, ..Default::default() }, &sol) - 24.0).abs() < 1e-6);
    assert!((cost_for_price("gpt-6-sol", "fast", &long, &sol) - 7.68).abs() < 1e-6);

    // Grok 4.7 200k threshold & 2x long-context output
    let mut gdb = TestUsageDb::mem();
    let mk_grok = |id: &str, m: &str, inp: u64| {
        let mut r = sample_record(id, "2026-09-25T00:00:00Z", m);
        r.tokens.input_tokens = inp; r.tokens.output_tokens = 100_000; r.tokens.cache_read_tokens = 0; r.tokens.total_tokens = inp + 100_000; r
    };
    gdb.insert(&[mk_grok("grok-short", "grok-4.7", 200_000), mk_grok("grok-long", "xai/grok-4.7", 250_000)]);
    let groups = load_usage_cost_groups(gdb.conn(), &build_usage_filter(&q)).unwrap();
    assert_eq!(groups.iter().find(|g| g.model == "grok-4.7").unwrap().tokens.long_input, 0);
    assert_eq!(groups.iter().find(|g| g.model == "xai/grok-4.7").unwrap().tokens.long_input, 250_000);
    assert!((load_usage_pricing(gdb.conn(), &q).unwrap().total_cost - 3.2).abs() < 1e-6);

    // Bundled offline prices & legacy litellm override
    let bdb = TestUsageDb::temp("bundled-pricing");
    let bundled = bundled_model_prices().unwrap();
    assert!(bundled.len() >= 50 && bundled.values().all(|p| p.source == "builtin"));
    assert_eq!(find_model_price(&bundled, "openai/gpt-5.6-terra-high").unwrap().prompt, 2.0);
    upsert_model_price(bdb.conn(), &ModelPrice { model: "gpt-5.6-terra".into(), prompt: 999.0, completion: 999.0, prompt_configured: true, completion_configured: true, source: "litellm".into(), ..Default::default() }).unwrap();
    let loaded = load_model_prices(bdb.conn()).unwrap();
    assert_eq!((loaded["gpt-5.6-terra"].prompt, loaded["gpt-5.6-terra"].source.as_str()), (2.0, "builtin"));

    // Models.dev & LiteLLM parsing + preview matching
    let md_prices = parse_models_dev_prices(&json!({
        "openai": {"models": {"gpt-6-sol": {"cost": {"input": 2.25, "output": 10.0, "cache_read": 0.0}}, "missing-output": {"cost": {"input": 1.0}}}},
        "anthropic": {"models": {}}, "google": {"models": {}}, "deepseek": {"models": {}}, "xai": {"models": {}},
        "openrouter": {"models": {"gpt-6-sol": {"cost": {"input": 99.0, "output": 99.0}}}}
    }).to_string(), 123).unwrap();
    assert_eq!(md_prices.len(), 2);
    let p = md_prices.iter().find(|p| p.source_model_id == "openai/gpt-6-sol").unwrap();
    assert_eq!((p.model.as_str(), p.prompt, p.cache_read, p.cache_read_configured, p.source.as_str()), ("gpt-6-sol", 2.25, 0.0, true, "models.dev"));
    let eff = enriched_model_price("gpt-6-sol", p);
    assert_eq!((eff.cache_read, eff.cache_creation), (0.0, 0.0));

    let rem = parse_models_dev_prices(&json!({"openai":{"models":{"gpt-6-sol":{"cost":{"input":2.0,"output":10.0}}}},"google":{"models":{"gpt-6-sol":{"cost":{"input":90.0,"output":90.0}}}}}).to_string(), 1).unwrap();
    let prev = build_model_price_preview(&[("gpt-6-sol".into(), String::new()), ("gpt-daybreak-blue-latest".into(), String::new()), ("my-alias".into(), "gpt-6-sol".into())], &rem, "Models.dev", MODEL_PRICE_SYNC_URL);
    assert_eq!((prev.matches.len(), prev.matches[0].prompt, prev.matches[0].source_model_id.as_str(), prev.matches[1].model.as_str()), (2, 2.0, "openai/gpt-6-sol", "my-alias"));
    assert_eq!(prev.unmatched, ["gpt-daybreak-blue-latest"]);

    let pdb = TestUsageDb::temp("preview-alias");
    upsert_model_price(pdb.conn(), &ModelPrice { model: "my-alias".into(), prompt: 1.0, completion: 2.0, source: "manual".into(), ..Default::default() }).unwrap();
    pdb.conn().execute("INSERT INTO usage_events (event_key, timestamp, timestamp_ms, local_hour, model, alias, created_at) VALUES ('preview-alias', '2026-09-24T00:00:00Z', 1, '2026-09-24T00', 'my-alias', 'gpt-6-sol', '2026-09-24T00:00:00Z')", []).unwrap();
    let pmodels = collect_price_preview_models(pdb.conn(), &q).unwrap();
    let pprev = build_model_price_preview(&pmodels, &parse_models_dev_prices(&json!({"openai":{"models":{"gpt-6-sol":{"cost":{"input":2.0,"output":10.0}}}}}).to_string(), 1).unwrap(), "Models.dev", MODEL_PRICE_SYNC_URL);
    assert_eq!(pprev.matches.iter().find(|p| p.model == "my-alias").unwrap().source_model_id, "openai/gpt-6-sol");
    assert!(!pprev.unmatched.contains(&"my-alias".to_string()));

    let llp = parse_litellm_prices(&json!({
        "openai/test": {"mode":"chat","input_cost_per_token":0.000002,"output_cost_per_token":0.000010,"cache_read_input_token_cost":0.0,"input_cost_per_token_above_200k_tokens":0.000004},
        "audio/test": {"mode":"chat","supported_output_modalities":["audio"],"input_cost_per_token":0.000002,"output_cost_per_token":0.000010}
    }).to_string(), 1).unwrap();
    assert_eq!((llp.len(), llp[0].prompt, llp[0].completion, llp[0].cache_read_configured, llp[0].cache_read), (1, 2.0, 10.0, true, 0.0));

    // Manual pricing & zero-cache legacy protection
    let mut mdb = TestUsageDb::temp("manual-pricing");
    mdb.insert(&[sample_record("request-1", "2026-07-17T20:30:00+08:00", "custom-model")]);
    upsert_model_price(mdb.conn(), &manual_price("custom-model", 1.0, 2.0, Some(0.1))).unwrap();
    let (ov, pr) = (load_usage_overview(mdb.conn(), &q).unwrap(), load_usage_pricing(mdb.conn(), &q).unwrap());
    assert!((ov.estimated_cost - 0.0000482).abs() < 1e-7 && ov.priced_requests == 1 && (pr.total_cost - ov.estimated_cost).abs() < f64::EPSILON);
    assert_eq!((pr.rows[0].model.as_str(), pr.saved_prices), ("custom-model", bundled.len() + 1));

    let zdb = TestUsageDb::temp("zero-cache");
    upsert_model_price(zdb.conn(), &manual_price("gpt-6-sol", 2.0, 10.0, None)).unwrap();
    zdb.conn().execute("UPDATE model_prices SET cache_per_1m = 99 WHERE model = 'gpt-6-sol'", []).unwrap();
    let zp = load_model_prices(zdb.conn()).unwrap().remove("gpt-6-sol").unwrap();
    assert_eq!((zp.cache_read, zp.cache_creation), (0.0, 0.0));
    assert_eq!(cost_for_price("gpt-6-sol", "", &CostTokens { input: 200_000, cache_read: 100_000, cache_creation: 100_000, ..Default::default() }, &zp), 0.0);
}

#[tokio::test]
async fn price_catalog_retries_after_truncated_body_and_decodes_gzip() {
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api.json", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut enc, b"{}").unwrap();
        let gz = enc.finish().unwrap();
        for attempt in 0..2 {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut req = [0_u8; 2048]; let n = s.read(&mut req).await.unwrap();
            assert!(String::from_utf8_lossy(&req[..n]).to_ascii_lowercase().contains("accept-encoding: gzip"));
            if attempt == 0 {
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{}").await.unwrap();
            } else {
                s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Encoding: gzip\r\nConnection: close\r\n\r\n", gz.len()).as_bytes()).await.unwrap();
                s.write_all(&gz).await.unwrap();
            }
        }
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), fetch_model_price_catalog(&client, "test", &url)).await.unwrap().unwrap(), "{}");
    server.await.unwrap();
}

#[test]
fn deleting_manual_prices_is_atomic_and_preserves_usage_and_catalog_prices() {
    let mut db = TestUsageDb::mem();
    db.insert(&[sample_record("priced", "2026-10-04T00:00:00Z", "gpt-6-sol")]);
    for model in ["gpt-6-sol", "custom"] {
        upsert_model_price(db.conn(), &manual_price(model, 1.0, 2.0, None)).unwrap();
    }
    upsert_model_price(db.conn(), &ModelPrice {
        source: "models.dev".into(), ..manual_price("synced", 3.0, 4.0, None)
    }).unwrap();
    let pricing = load_usage_pricing(db.conn(), &UsageQuery::default()).unwrap();
    let row = pricing.rows.iter().find(|r| r.model == "gpt-6-sol").unwrap();
    assert_eq!(row.price.as_ref().unwrap().source, "builtin");
    assert_eq!(row.manual_price.as_ref().unwrap().prompt, 1.0);
    for protected in ["synced", "missing"] {
        assert!(delete_manual_prices(db.conn_mut(), &["custom".into(), protected.into()]).is_err());
        assert!(load_model_prices(db.conn()).unwrap().contains_key("custom"));
    }
    delete_manual_prices(db.conn_mut(), &["custom".into(), "gpt-6-sol".into()]).unwrap();
    let prices = load_model_prices(db.conn()).unwrap();
    assert!(!prices.contains_key("custom"));
    assert_eq!(prices["synced"].source, "models.dev");
    assert_eq!(prices["gpt-6-sol"].source, "builtin");
    let after = load_usage_pricing(db.conn(), &UsageQuery::default()).unwrap();
    assert_eq!(after.total_requests, 1);
    assert_eq!(after.total_cost, pricing.total_cost);
}

#[test]
fn pricing_uses_original_model_then_manual_fallback_without_prefix_guessing() {
    let mut db = TestUsageDb::mem();
    for m in ["gpt-6-sol", "my-alias", "test-manual-only-model"] {
        upsert_model_price(db.conn(), &manual_price(m, 99.0, 99.0, None)).unwrap();
    }
    let prices = load_model_prices(db.conn()).unwrap();
    let (_, orig) = resolve_model_price("openai/GPT-6-SOL", "my-alias", &prices).unwrap();
    assert_eq!((orig.source.as_str(), orig.prompt), ("builtin", 2.0));
    let (_, man) = resolve_model_price("unknown-model", "my-alias", &prices).unwrap();
    assert_eq!((man.source.as_str(), man.model.as_str()), ("manual", "my-alias"));
    let (_, man_orig) = resolve_model_price("test-manual-only-model", "my-alias", &prices).unwrap();
    assert_eq!(man_orig.model, "test-manual-only-model");
    assert_eq!(man_orig.prompt, 99.0);
    assert!(resolve_model_price("unknown-model", "gpt-6-astra", &prices).is_none());
    assert!(resolve_model_price("claude-sonnet-5-unknown", "", &prices).is_none());
    assert!(resolve_model_price("unknown-model", "my-alias-extra", &prices).is_none());

    let recs: Vec<_> = [("original", "gpt-6-sol", "my-alias"), ("manual", "unknown-model", "my-alias"), ("unpriced", "unknown-model", "gpt-6-astra")].into_iter().map(|(id, m, a)| {
        let mut r = sample_record(id, "2026-10-04T00:00:00Z", m); r.alias = a.into(); r
    }).collect();
    db.insert(&recs);
    let q = UsageQuery::default();
    let page = load_usage_events(db.conn(), &q, &GuiConfigFile::default()).unwrap();
    assert_eq!(page.items.iter().find(|r| r.id == "original").unwrap().cost.as_ref().unwrap().pricing_model, "gpt-6-sol");
    assert_eq!(page.items.iter().find(|r| r.id == "manual").unwrap().cost.as_ref().unwrap().pricing_model, "my-alias");
    assert!(page.items.iter().find(|r| r.id == "unpriced").unwrap().cost.is_none());
    let total: f64 = page.items.iter().filter_map(|r| r.cost.as_ref().map(|c| c.total)).sum();
    let (ov, pr) = (load_usage_overview(db.conn(), &q).unwrap(), load_usage_pricing(db.conn(), &q).unwrap());
    assert_eq!((ov.priced_requests, pr.priced_requests), (2, 2));
    let mixed = pr.rows.iter().find(|r| r.model == "unknown-model").unwrap();
    assert_eq!((mixed.requests, mixed.priced_requests), (2, 1));
    assert!((ov.estimated_cost - total).abs() < 1e-9 && (pr.total_cost - total).abs() < 1e-9);
}

#[tokio::test]
async fn session_id_and_parent_session_id_persistence_and_migration() {
    for (sid, psid, exp_sid, exp_psid) in [
        (None, None, "", ""),
        (Some(json!(null)), Some(json!("  ")), "", ""),
        (Some(json!(" 550e8400-e29b-41d4-a716-446655440000 ")), None, "550e8400-e29b-41d4-a716-446655440000", ""),
        (Some(json!("child-session-1")), Some(json!(" parent-session-0 ")), "child-session-1", "parent-session-0"),
    ] {
        let mut v = json!({"request_id": "sess-norm", "model": "claude-sonnet-4-5"});
        if let Some(sid) = sid { v["session_id"] = sid; }
        if let Some(psid) = psid { v["parent_session_id"] = psid; }
        let r = norm(v);
        assert_eq!((r.session_id.as_str(), r.parent_session_id.as_str()), (exp_sid, exp_psid));
    }
    let camel = norm(json!({"request_id": "sess-camel", "sessionId": " s-1 ", "parentSessionId": " p-0 "}));
    assert_eq!((camel.session_id.as_str(), camel.parent_session_id.as_str()), ("s-1", "p-0"));

    let mut rec = sample_record("sess-json", "2026-07-17T20:30:00+08:00", "claude-sonnet-4-5");
    rec.session_id = "sess-a".into();
    rec.parent_session_id = "sess-root".into();
    let mut enc = serde_json::to_value(&rec).unwrap();
    let dec_full: UsageRecord = serde_json::from_value(enc.clone()).unwrap();
    assert_eq!((dec_full.session_id.as_str(), dec_full.parent_session_id.as_str()), ("sess-a", "sess-root"));
    enc.as_object_mut().unwrap().remove("session_id");
    enc.as_object_mut().unwrap().remove("parent_session_id");
    let dec_legacy: UsageRecord = serde_json::from_value(enc).unwrap();
    assert!(dec_legacy.session_id.is_empty() && dec_legacy.parent_session_id.is_empty());

    // End-to-end inbox -> usage_events persistence and indexed lookup
    let db = TestUsageDb::temp("session-feed");
    let root_msg = json!({
        "request_id": "req-root",
        "timestamp": "2026-07-17T20:30:00+08:00",
        "model": "claude-sonnet-4-5",
        "provider": "claude",
        "source": "acct-a",
        "session_id": "550e8400-e29b-41d4-a716-446655440000",
        "tokens": {"input_tokens": 100, "output_tokens": 20, "total_tokens": 120}
    }).to_string();
    let sub_msg = json!({
        "request_id": "req-sub",
        "timestamp": "2026-07-17T20:31:00+08:00",
        "model": "claude-sonnet-4-5",
        "provider": "claude",
        "source": "acct-a",
        "session_id": "660e8400-e29b-41d4-a716-446655440001",
        "parent_session_id": "550e8400-e29b-41d4-a716-446655440000",
        "tokens": {"input_tokens": 50, "output_tokens": 10, "total_tokens": 60}
    }).to_string();
    let app = collector_test_app();
    let outcome = Collector::new(&app, &CancellationToken::new(), db.root())
        .save("redis_subscribe:usage", vec![root_msg, sub_msg], &GuiConfigFile::default()).await.unwrap();
    assert_eq!(outcome.inserted, 2);

    let page = load_usage_events(db.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    assert_eq!(page.total, 2);
    assert_eq!((page.items[0].request_id.as_str(), page.items[0].session_id.as_str(), page.items[0].parent_session_id.as_str()), ("req-sub", "660e8400-e29b-41d4-a716-446655440001", "550e8400-e29b-41d4-a716-446655440000"));
    assert_eq!((page.items[1].request_id.as_str(), page.items[1].session_id.as_str(), page.items[1].parent_session_id.as_str()), ("req-root", "550e8400-e29b-41d4-a716-446655440000", ""));

    let plan: String = db.conn().query_row(
        "EXPLAIN QUERY PLAN SELECT source FROM usage_events WHERE session_id = ?1 ORDER BY timestamp_ms DESC LIMIT 1",
        params!["550e8400-e29b-41d4-a716-446655440000"],
        |r| r.get(3),
    ).unwrap();
    assert!(plan.contains("idx_usage_events_session_timestamp"), "unexpected query plan: {plan}");

    // Existing v8 database migration preserves old rows with empty session fields
    let mut v8 = TestUsageDb::temp("v8-session-mig");
    v8.insert(&[sample_record("legacy-v8", "2026-07-17T20:30:00+08:00", "claude-sonnet-4-5")]);
    v8.conn().execute_batch("DROP INDEX IF EXISTS idx_usage_events_session_timestamp; ALTER TABLE usage_events DROP COLUMN session_id; ALTER TABLE usage_events DROP COLUMN parent_session_id; PRAGMA user_version = 8;").unwrap();
    let cols_before = usage_table_columns(v8.conn(), "usage_events").unwrap();
    assert!(!cols_before.contains("session_id") && !cols_before.contains("parent_session_id"));
    v8.reinit();
    let cols_after = usage_table_columns(v8.conn(), "usage_events").unwrap();
    assert!(cols_after.contains("session_id") && cols_after.contains("parent_session_id"));
    assert_eq!(v8.scalar::<i64>("PRAGMA user_version"), USAGE_DATABASE_SCHEMA_VERSION);
    let lp = load_usage_events(v8.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    assert_eq!((lp.total, lp.items[0].session_id.is_empty(), lp.items[0].parent_session_id.is_empty(), lp.items[0].tokens.total_tokens), (1, true, true, 30));

    let mut v9r = sample_record("new-v9", "2026-07-17T20:31:00+08:00", "claude-sonnet-4-5");
    v9r.session_id = "sess-after-mig".into();
    v9r.parent_session_id = "sess-parent".into();
    v8.insert(&[v9r]);
    let p2 = load_usage_events(v8.conn(), &UsageQuery::default(), &GuiConfigFile::default()).unwrap();
    assert_eq!((p2.total, p2.items[0].session_id.as_str(), p2.items[0].parent_session_id.as_str(), p2.items[1].session_id.is_empty()), (2, "sess-after-mig", "sess-parent", true));
}

#[test]
fn quota_completion_window_counts_the_opening_request_once() {
    let mut conn = Connection::open_in_memory().unwrap();
    initialize_usage_schema(&conn).unwrap();
    upsert_model_price(&conn, &manual_price("quota-test-model", 8.0, 40.0, None)).unwrap();
    let mut first = sample_record("first", "2026-12-19T18:30:23+08:00", "quota-test-model");
    first.latency_ms = 13_600;
    first.tokens.input_tokens = 152_630;
    first.tokens.output_tokens = 470;
    first.tokens.cache_read_tokens = 0;
    first.tokens.total_tokens = 153_100;
    let mut second = sample_record("second", "2026-12-19T18:30:42+08:00", "quota-test-model");
    second.latency_ms = 11_900;
    second.tokens.input_tokens = 153_844;
    second.tokens.output_tokens = 456;
    second.tokens.cache_read_tokens = 152_600;
    second.tokens.total_tokens = 154_300;
    let prior = sample_record("prior", "2026-12-19T18:30:22+08:00", "quota-test-model");
    let mut other = first.clone();
    other.id = "other".into();
    other.request_id = "other".into();
    other.auth_index = "other-credential".into();
    insert_usage_records(&mut conn, &[prior, first, second, other]).unwrap();

    let mut q = UsageQuery {
        upstream: Some("auth:auth".into()),
        start: Some("2026-12-19T18:30:30+08:00".into()),
        end: Some("2026-12-19T18:31:00+08:00".into()),
        ..Default::default()
    };
    let original = load_usage_overview(&conn, &q).unwrap();
    assert_eq!(original.total_tokens, 154_300);
    q.quota_completion_window = true;
    let current = load_usage_overview(&conn, &q).unwrap();
    assert_eq!((current.total_requests, current.total_tokens), (2, 307_400));
    assert!((current.estimated_cost - original.estimated_cost - 1.23984).abs() < 1e-6);
    let pricing = load_usage_pricing(&conn, &q).unwrap();
    assert_eq!(pricing.total_requests, 2);
    let page = load_usage_events(&conn, &q, &GuiConfigFile::default()).unwrap();
    let detail_cost: f64 = page.items.iter().map(|r| r.cost.as_ref().unwrap().total).sum();
    assert!((current.estimated_cost - detail_cost).abs() < 1e-9);
    assert!((pricing.total_cost - detail_cost).abs() < 1e-9);
    q.end = Some("2026-12-19T18:30:36.600+08:00".into());
    q.start = None;
    assert_eq!(load_usage_overview(&conn, &q).unwrap().total_requests, 1);
}

#[test]
fn pricing_query_filter_unused_bundled_consistency_and_case_insensitive_upsert() {
    let mut db = TestUsageDb::mem();

    // 1. Unused bundled model with saved manual price stays consistent with requests > 0 (no flip-flop)
    upsert_model_price(db.conn(), &manual_price("gpt-6-sol", 1.5, 9.5, None)).unwrap();
    let unused_pricing = load_usage_pricing(db.conn(), &UsageQuery::default()).unwrap();
    let unused_row = unused_pricing.rows.iter().find(|r| r.model == "gpt-6-sol").unwrap();
    assert_eq!(unused_row.requests, 0);
    assert_eq!(unused_row.price.as_ref().unwrap().source, "builtin");
    assert_eq!(unused_row.manual_price.as_ref().unwrap().prompt, 1.5);

    db.insert(&[sample_record("used-sol", "2026-10-04T00:00:00Z", "gpt-6-sol")]);
    let used_pricing = load_usage_pricing(db.conn(), &UsageQuery::default()).unwrap();
    let used_row = used_pricing.rows.iter().find(|r| r.model == "gpt-6-sol").unwrap();
    assert_eq!(used_row.requests, 1);
    assert_eq!(used_row.price.as_ref().unwrap().source, "builtin");
    assert_eq!(used_row.manual_price.as_ref().unwrap().prompt, 1.5);

    // 2. query.model filters catalog rows case-insensitively instead of flooding with unrelated models
    let only_sol = load_usage_pricing(db.conn(), &UsageQuery { model: Some("GPT-6-SOL".into()), ..Default::default() }).unwrap();
    assert_eq!(only_sol.rows.len(), 1);
    assert_eq!(only_sol.rows[0].model, "gpt-6-sol");
    assert_eq!(only_sol.rows[0].requests, 1);
    assert_eq!(only_sol.rows[0].manual_price.as_ref().unwrap().prompt, 1.5);

    let unused_filtered = load_usage_pricing(db.conn(), &UsageQuery { model: Some("GPT-5.6-TERRA".into()), ..Default::default() }).unwrap();
    assert_eq!(unused_filtered.rows.len(), 1);
    assert_eq!(unused_filtered.rows[0].model, "gpt-5.6-terra");
    assert_eq!(unused_filtered.rows[0].requests, 0);
    assert_eq!(unused_filtered.rows[0].price.as_ref().unwrap().source, "builtin");

    let missing_filtered = load_usage_pricing(db.conn(), &UsageQuery { model: Some("no-such-model".into()), ..Default::default() }).unwrap();
    assert!(missing_filtered.rows.is_empty());

    // Alias-filtered query still attaches manual_price for the underlying model without flooding catalog rows
    let mut aliased = sample_record("aliased-sol", "2026-10-04T01:00:00Z", "gpt-6-sol");
    aliased.alias = "team-sol-alias".into();
    db.insert(&[aliased]);
    let alias_filtered = load_usage_pricing(db.conn(), &UsageQuery { model: Some("team-sol-alias".into()), ..Default::default() }).unwrap();
    assert_eq!(alias_filtered.rows.len(), 1);
    assert_eq!(alias_filtered.rows[0].model, "gpt-6-sol");
    assert_eq!(alias_filtered.rows[0].manual_price.as_ref().unwrap().prompt, 1.5);

    // 3. Case-insensitive upsert replaces colliding PK rows cleanly both standalone and inside a transaction
    upsert_model_price(db.conn(), &manual_price("custom-case-model", 1.0, 2.0, None)).unwrap();
    upsert_model_price(db.conn(), &manual_price("CUSTOM-CASE-MODEL", 3.5, 7.0, Some(0.25))).unwrap();
    let count: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM model_prices WHERE LOWER(model) = 'custom-case-model'",
        [],
        |r| r.get(0),
    ).unwrap();
    assert_eq!(count, 1);
    let prices = load_model_prices(db.conn()).unwrap();
    assert_eq!(prices["CUSTOM-CASE-MODEL"].prompt, 3.5);
    assert!(!prices.contains_key("custom-case-model"));

    // Verify SAVEPOINT nests cleanly inside an outer SQLite transaction
    {
        let tx = db.conn_mut().transaction().unwrap();
        upsert_model_price(&tx, &manual_price("Custom-Case-Model", 4.0, 8.0, None)).unwrap();
        tx.commit().unwrap();
    }
    let nested_count: i64 = db.conn().query_row(
        "SELECT COUNT(*) FROM model_prices WHERE LOWER(model) = 'custom-case-model'",
        [],
        |r| r.get(0),
    ).unwrap();
    assert_eq!(nested_count, 1);
    let reloaded = load_model_prices(db.conn()).unwrap();
    assert_eq!(reloaded["Custom-Case-Model"].prompt, 4.0);
}

#[tokio::test]
async fn backfill_retries_while_the_same_subscription_keeps_saving_live_events() {
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}};
    async fn authenticated(listener: &TcpListener, cmd: &[u8]) -> TcpStream {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut auth = [0; 26];
        stream.read_exact(&mut auth).await.unwrap();
        stream.write_all(b"+OK\r\n").await.unwrap();
        let mut bytes = vec![0; cmd.len()];
        stream.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, cmd);
        stream
    }
    let db = TestUsageDb::temp("retry-with-live-subscription");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = crate::runtime::AppHandle::mock();
    app.manage(GuiConfigState::new(GuiConfigFile { port, management_secret_key: "secret".into(), ..Default::default() }));
    app.manage(UsageCollectorState::default());
    let token = CancellationToken::new();
    let server = async {
        let mut live = authenticated(&listener, b"*2\r\n$9\r\nSUBSCRIBE\r\n$5\r\nusage\r\n").await;
        live.write_all(b"*3\r\n$9\r\nsubscribe\r\n$5\r\nusage\r\n:1\r\n").await.unwrap();
        let pop = b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$1\r\n4\r\n";
        authenticated(&listener, pop).await.write_all(b"-ERR temporarily unavailable\r\n").await.unwrap();
        let (mut http, _) = listener.accept().await.unwrap();
        let mut request = [0; 2048];
        let n = http.read(&mut request).await.unwrap();
        assert!(request[..n].starts_with(b"GET "));
        http.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        let event = |id: &str| json!({
            "request_id":id, "timestamp":Local::now().to_rfc3339(), "model":"test",
            "provider":"test", "tokens":{"input_tokens":1, "total_tokens":1}
        }).to_string();
        let first = event("live");
        live.write_all(format!("*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n{first}\r\n", first.len()).as_bytes()).await.unwrap();
        let mut retry = authenticated(&listener, pop).await;
        assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 1);
        // The second pop is deliberately held until a new live message is durable.
        let concurrent = event("concurrent");
        live.write_all(format!("*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n{concurrent}\r\n", concurrent.len()).as_bytes()).await.unwrap();
        while db.scalar::<i64>("SELECT COUNT(*) FROM usage_events") < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let queued = event("queued");
        retry.write_all(format!("*1\r\n${}\r\n{queued}\r\n", queued.len()).as_bytes()).await.unwrap();
        while db.scalar::<i64>("SELECT COUNT(*) FROM usage_events") < 3 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        token.cancel();
    };
    let probes = std::cell::Cell::new(0);
    let collect = collect_local(&app, &token, db.root(), |_, _| {
        probes.set(probes.get() + 1);
        if probes.get() == 1 { CoreAvailability::Ready } else { CoreAvailability::Recovering }
    });
    tokio::time::timeout(Duration::from_secs(10), crate::remote_cpa::AGENT_ORIGIN.scope(
        format!("http://127.0.0.1:{port}"), async { tokio::join!(collect, server); },
    )).await.unwrap_or_else(|_| panic!("timeout: {:?}, {:?}", app.state::<UsageCollectorState>().status().map(|s| s.message), fs::read_to_string(db.root().join("collector.log"))));
    assert_eq!(probes.get(), 1);
    let log = fs::read_to_string(db.root().join("collector.log")).unwrap();
    assert!(log.contains("Queue import failed") && log.contains("fetched 1 queued records"));
    assert!(!log.contains("secret"));
}

#[tokio::test]
async fn inbox_write_failure_retries_the_received_batch_once_storage_recovers() {
    let db = TestUsageDb::temp("collector-inbox-retry");
    db.conn().execute_batch("CREATE TRIGGER fail_inbox BEFORE INSERT ON usage_inbox
        BEGIN SELECT RAISE(ABORT, 'temporary write failure'); END;").unwrap();
    let cfg = GuiConfigFile::default();
    let token = CancellationToken::new();
    let app = collector_test_app();
    let mut collector = Collector::new(&app, &token, db.root());
    let message = json!({
        "request_id":"retry", "timestamp":Local::now().to_rfc3339(), "model":"test",
        "provider":"test", "tokens":{"input_tokens":1, "total_tokens":1}
    }).to_string();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connect = UsageSubscription::connect(listener.local_addr().unwrap().port(), "secret");
    let accept = async {
        let (mut peer, _) = listener.accept().await.unwrap();
        peer.read_exact(&mut [0; 26]).await.unwrap();
        peer.write_all(b"+OK\r\n").await.unwrap();
        peer.read_exact(&mut [0; 30]).await.unwrap();
        peer.write_all(b"*3\r\n$9\r\nsubscribe\r\n$5\r\nusage\r\n:1\r\n").await.unwrap();
        peer
    };
    let (live, mut peer) = tokio::join!(connect, accept);
    collector.sub = Some(live.unwrap());
    let save = collector.save("redis_pull:usage", vec![message], &cfg);
    let restore = async {
        acknowledge_unsubscribe(&mut peer).await;
        assert_eq!(peer.read(&mut [0; 1]).await.unwrap(), 0);
        assert_eq!(app.state::<UsageCollectorState>().status().unwrap().state, "error");
        assert!(fs::read_to_string(db.root().join("collector.log")).unwrap().contains("Inbox write failed"));
        assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox"), 0);
        // Switching targets must not discard the batch while storage recovers.
        token.cancel();
        tokio::time::sleep(Duration::from_millis(500)).await;
        db.conn().execute_batch("DROP TRIGGER fail_inbox").unwrap();
    };
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(save, restore)
    }).await.unwrap();
    assert_eq!(outcome.unwrap().inserted, 1);
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 1);
}

fn collector_test_app() -> crate::runtime::AppHandle {
    let app = crate::runtime::AppHandle::mock();
    app.manage(UsageCollectorState::default());
    app
}

#[test]
fn activity_follows_startup_preference_and_survives_temporary_probe_failures() {
    let mut cfg = GuiConfigFile { usage_statistics_enabled: false, ..Default::default() };
    for availability in [CoreAvailability::Ready, CoreAvailability::Recovering] {
        cfg.usage_statistics_disabled = None;
        assert!(protect_collection(&cfg, availability, None));
        assert!(!protect_collection(&cfg, availability, Some(false)));
        cfg.usage_statistics_disabled = Some(true);
        assert!(protect_collection(&cfg, availability, Some(true)));
        assert!(!protect_collection(&cfg, availability, None));
    }
    assert!(!protect_collection(&GuiConfigFile::default(), CoreAvailability::Stopped, Some(true)));
}

#[tokio::test]
async fn remote_inbox_failure_reuses_the_popped_batch_without_a_second_request() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let db = TestUsageDb::temp("remote-write-retry");
    db.conn().execute_batch("CREATE TRIGGER fail_remote BEFORE INSERT ON usage_inbox
        BEGIN SELECT RAISE(ABORT, 'temporary write failure'); END;").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = crate::remote_cpa::Target::new(&format!("http://{}", listener.local_addr().unwrap()), "fixture-key").unwrap();
    let app = collector_test_app();
    let token = CancellationToken::new();
    let config = GuiConfigFile::default();
    let mut collector = Collector::new(&app, &token, db.root());
    let serve_once = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        drop(listener);
        let mut request = [0; 2048];
        let n = socket.read(&mut request).await.unwrap();
        assert!(request[..n].starts_with(b"GET /v8/management/observability/usage/queue?count=500 "));
        let body = r#"[{"request_id":"remote-retry","model":"test","tokens":{"total_tokens":5}}]"#;
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        while app.state::<UsageCollectorState>().status().unwrap().state != "error" {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        db.conn().execute_batch("DROP TRIGGER fail_remote").unwrap();
    };
    let (saved, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(collector.collect_external_batch(&target, &config), serve_once)
    }).await.unwrap();
    assert_eq!(saved.unwrap().0.inserted, 1);
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events WHERE request_id='remote-retry'"), 1);
}

#[tokio::test]
async fn full_pops_reuse_the_queue_socket_until_the_backlog_is_drained() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let server = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut auth = [0; 26];
        socket.read_exact(&mut auth).await.unwrap();
        socket.write_all(b"+OK\r\n").await.unwrap();
        for count in [4, 4, 1] {
            let pop = b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$1\r\n4\r\n";
            let mut command = [0; 32];
            socket.read_exact(&mut command[..pop.len()]).await.unwrap();
            assert_eq!(&command[..pop.len()], pop);
            let reply = format!("*{count}\r\n{}", "$2\r\n{}\r\n".repeat(count));
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    };
    let drain = async {
        let mut source = RedisUsageQueueSource::default();
        let mut count = 0;
        loop {
            let batch = source.pull(&config, &CancellationToken::new()).await.unwrap();
            count += batch.messages.len();
            if !batch.full() { break; }
        }
        assert_eq!(count, 9);
        assert!(source.connection.is_none());
    };
    tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(server, drain); }).await.unwrap();
}

#[tokio::test]
async fn cancellation_after_pop_still_persists_the_response() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let db = TestUsageDb::temp("cancel-during-pop");
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut collector = Collector::new(&app, &token, db.root());
    let mut source = RedisUsageQueueSource::default();
    let server = async {
        let live = accept_usage_subscription(&listener).await;
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.read_exact(&mut [0; 26]).await.unwrap();
        socket.write_all(b"+OK\r\n").await.unwrap();
        let pop = b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$1\r\n4\r\n";
        let mut buf = [0; 32];
        socket.read_exact(&mut buf[..pop.len()]).await.unwrap();
        assert_eq!(&buf[..pop.len()], pop);
        token.cancel();
        tokio::task::yield_now().await;
        let msg = r#"{"request_id":"in-flight","model":"test","tokens":{"total_tokens":1}}"#;
        socket.write_all(format!("*1\r\n${}\r\n{msg}\r\n", msg.len()).as_bytes()).await.unwrap();
        live
    };
    let client = async {
        collector.sub = Some(UsageSubscription::connect(config.port, "secret").await.unwrap());
        collector.backfill(&config, &mut source).await
    };
    let (result, _live) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(client, server)
    }).await.unwrap();
    assert!(!result.unwrap());
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events WHERE request_id='in-flight'"), 1);
}

#[test]
fn inbox_recovers_after_repeated_storage_failures_and_concurrent_drains() {
    let mut db = TestUsageDb::temp("retry-concurrent-drain");
    let event = json!({"request_id":"valid","model":"test","tokens":{"total_tokens":5}});
    enqueue_usage_queue_items(db.conn_mut(), "test", vec![event; 100]).unwrap();
    db.conn().execute_batch("CREATE TRIGGER fail_event BEFORE INSERT ON usage_events BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
    for _ in 0..6 {
        assert!(process_usage_inbox(db.conn_mut(), &GuiConfigFile::default()).is_err());
    }
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox WHERE status='pending'"), 100);
    db.conn().execute_batch("DROP TRIGGER fail_event").unwrap();
    let barrier = std::sync::Barrier::new(2);
    let root = db.root();
    let drain = || {
        let mut conn = open_usage_database_at(root).unwrap();
        barrier.wait();
        process_usage_inbox(&mut conn, &GuiConfigFile::default()).unwrap().inserted
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(drain);
        assert_eq!(drain() + other.join().unwrap(), 100);
    });
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 100);
}

#[tokio::test]
async fn idle_subscription_survives_slow_queue_import() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let db = TestUsageDb::temp("slow-import");
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut collector = Collector::new(&app, &token, db.root());
    let server = async {
        let live = accept_usage_subscription(&listener).await;
        let (mut queue, _) = listener.accept().await.unwrap();
        queue.read_exact(&mut [0; 26]).await.unwrap();
        tokio::time::sleep(Duration::from_secs(6)).await;
        queue.write_all(b"+OK\r\n").await.unwrap();
        queue.read_exact(&mut [0; b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$1\r\n4\r\n".len()]).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        queue.write_all(b"*0\r\n").await.unwrap();
        live
    };
    let client = async {
        collector.sub = Some(UsageSubscription::connect(cfg.port, "secret").await.unwrap());
        collector.backfill(&cfg, &mut RedisUsageQueueSource::default()).await.unwrap();
        assert!(collector.sub.is_some());
    };
    tokio::time::timeout(Duration::from_secs(16), async { tokio::join!(server, client); }).await.unwrap();
}

#[test]
fn collector_switch_serializes_only_the_same_instance_and_shutdown_drains_workers() {
    let state = UsageCollectorState::default();
    let (token, done) = state.start().unwrap();
    let local = state.slot(None);
    let _guard = local.try_lock().unwrap();
    state.stop();
    assert!(token.is_cancelled());
    assert!(state.slot(None).try_lock().is_err());
    assert!(state.slot(Some("remote".into())).try_lock().is_ok());
    let (next, finished) = state.start().unwrap();
    std::thread::scope(|scope| {
        let shutdown = scope.spawn(|| state.shutdown());
        while !next.is_cancelled() { std::thread::yield_now(); }
        drop(finished);
        assert!(!shutdown.is_finished());
        drop(done);
        shutdown.join().unwrap();
    });
}

#[tokio::test]
async fn import_counts_full_pops_before_an_empty_reply() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let db = TestUsageDb::temp("import-totals");
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut collector = Collector::new(&app, &token, db.root());
    let server = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.read_exact(&mut [0; 26]).await.unwrap();
        socket.write_all(b"+OK\r\n").await.unwrap();
        let msg = r#"{"request_id":"queued","model":"test","tokens":{"total_tokens":1}}"#;
        for count in [4, 4, 0] {
            socket.read_exact(&mut [0; b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$1\r\n4\r\n".len()]).await.unwrap();
            let rows = format!("${}\r\n{msg}\r\n", msg.len()).repeat(count);
            socket.write_all(format!("*{count}\r\n{rows}").as_bytes()).await.unwrap();
        }
    };
    let drain = async {
        let mut source = RedisUsageQueueSource::default();
        while collector.backfill(&config, &mut source).await.unwrap() {}
    };
    tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(server, drain); }).await.unwrap();
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 8);
    assert!(fs::read_to_string(db.root().join("collector.log")).unwrap().contains("fetched 8 queued records, saved 8"));
}


async fn accept_usage_subscription(listener: &tokio::net::TcpListener) -> tokio::net::TcpStream {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut live, _) = listener.accept().await.unwrap();
    live.read_exact(&mut [0; 26]).await.unwrap();
    live.write_all(b"+OK\r\n").await.unwrap();
    live.read_exact(&mut [0; 30]).await.unwrap();
    live.write_all(b"*3\r\n$9\r\nsubscribe\r\n$5\r\nusage\r\n:1\r\n").await.unwrap();
    live
}

#[tokio::test]
async fn empty_import_does_not_hide_a_live_storage_failure() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let db = TestUsageDb::temp("live-error");
    db.conn().execute_batch("CREATE TRIGGER fail_event BEFORE INSERT ON usage_events BEGIN SELECT RAISE(ABORT,'storage failure'); END;").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut collector = Collector::new(&app, &token, db.root());
    let server = async {
        let mut live = accept_usage_subscription(&listener).await;
        let (mut queue, _) = listener.accept().await.unwrap();
        queue.read_exact(&mut [0; 26]).await.unwrap();
        queue.write_all(b"+OK\r\n").await.unwrap();
        queue.read_exact(&mut [0; b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$1\r\n4\r\n".len()]).await.unwrap();
        let msg = r#"{"request_id":"live","model":"test","tokens":{"total_tokens":1}}"#;
        let large = json!({"model":"test","request_id":"second","padding":"a".repeat(64000),"tokens":{"total_tokens":1}}).to_string();
        live.write_all(format!("*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n{msg}\r\n*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n", msg.len(), large.len()).as_bytes()).await.unwrap();
        while app.state::<UsageCollectorState>().status().unwrap().state != "error" {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        live.write_all(format!("{large}\r\n").as_bytes()).await.unwrap();
        acknowledge_unsubscribe(&mut live).await;
        queue.write_all(b"*0\r\n").await.unwrap();
    };
    let client = async {
        collector.sub = Some(UsageSubscription::connect(cfg.port, "secret").await.unwrap());
        collector.backfill(&cfg, &mut RedisUsageQueueSource::default()).await
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(client, server) }).await.unwrap();
    assert!(result.is_err());
    assert_eq!(app.state::<UsageCollectorState>().status().unwrap().state, "error");
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox WHERE status='pending'"), 2);
}

#[tokio::test]
async fn initialization_retries_until_storage_is_available() {
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut attempts = 0;
    assert!(wait_for_storage(&app, &token, || {
        attempts += 1;
        if attempts == 1 { Err("database locked".into()) } else { Ok(()) }
    }).await);
    assert_eq!(attempts, 2);
    token.cancel();
    assert!(!wait_for_storage(&app, &token, || panic!("cancelled initialization")).await);
}

async fn accept_usage_pop(listener: &tokio::net::TcpListener) -> tokio::net::TcpStream {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut socket, _) = listener.accept().await.unwrap();
    socket.read_exact(&mut [0; 26]).await.unwrap();
    socket.write_all(b"+OK\r\n").await.unwrap();
    read_pop_command(&mut socket).await;
    socket
}

async fn read_pop_command(socket: &mut tokio::net::TcpStream) {
    use tokio::io::AsyncReadExt;
    let pop = b"*3\r\n$4\r\nLPOP\r\n$5\r\nusage\r\n$1\r\n4\r\n";
    let mut bytes = [0; 32];
    socket.read_exact(&mut bytes[..pop.len()]).await.unwrap();
    assert_eq!(&bytes[..pop.len()], pop);
}

fn queue_reply(count: usize) -> String {
    let msg = r#"{"request_id":"queued","model":"test","tokens":{"total_tokens":1}}"#;
    format!("*{count}\r\n{}", format!("${}\r\n{msg}\r\n", msg.len()).repeat(count))
}

#[tokio::test]
async fn slow_queue_frame_with_regular_progress_has_no_total_read_deadline() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let server = async {
        let mut socket = accept_usage_pop(&listener).await;
        socket.write_all(b"*4\r\n").await.unwrap();
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_secs(3)).await;
            socket.write_all(b"$2\r\n{}\r\n").await.unwrap();
        }
    };
    let client = async {
        let mut source = RedisUsageQueueSource::default();
        assert_eq!(source.pull(&config, &CancellationToken::new()).await.unwrap().messages.len(), 4);
    };
    tokio::time::timeout(Duration::from_secs(18), async { tokio::join!(server, client); }).await.unwrap();
}

#[tokio::test]
async fn completed_pop_is_durable_before_a_stalled_or_failed_second_command() {
    use tokio::io::AsyncWriteExt;
    for disconnect in [true, false] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
        let db = TestUsageDb::temp("stalled-pop");
        let app = collector_test_app();
        let token = CancellationToken::new();
        let mut collector = Collector::new(&app, &token, db.root());
        let server = async {
            let mut socket = accept_usage_pop(&listener).await;
            socket.write_all(queue_reply(4).as_bytes()).await.unwrap();
            read_pop_command(&mut socket).await;
            assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox"), 4);
            if !disconnect {
                token.cancel();
                tokio::time::sleep(Duration::from_millis(100)).await;
                socket.write_all(b"*0\r\n").await.unwrap();
            }
        };
        let drain = async {
            let mut source = RedisUsageQueueSource::default();
            loop {
                let result = collector.backfill(&config, &mut source).await;
                if !matches!(result, Ok(true)) { break result; }
            }
        };
        let ((), result) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(server, drain) }).await.unwrap();
        assert_eq!(result.is_err(), disconnect);
        assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 4);
    }
}

#[tokio::test]
async fn import_counts_queued_rows_when_live_flush_consumes_the_shared_inbox() {
    use tokio::io::AsyncWriteExt;
    let db = TestUsageDb::temp("live-error");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut collector = Collector::new(&app, &token, db.root());
    let server = async {
        let mut live = accept_usage_subscription(&listener).await;
        let mut queue = accept_usage_pop(&listener).await;
        let msg = r#"{"request_id":"live","model":"test","tokens":{"total_tokens":1}}"#;
        queue.write_all(queue_reply(4).as_bytes()).await.unwrap();
        read_pop_command(&mut queue).await;
        live.write_all(format!("*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n{msg}\r\n",msg.len()).as_bytes()).await.unwrap();
        while db.scalar::<i64>("SELECT COUNT(*) FROM usage_events") < 5 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        queue.write_all(b"*0\r\n").await.unwrap();
    };
    let client = async {
        collector.sub = Some(UsageSubscription::connect(cfg.port, "secret").await.unwrap());
        collector.backfill(&cfg, &mut RedisUsageQueueSource::default()).await
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(client, server) }).await.unwrap();
    result.unwrap();
    let log = fs::read_to_string(db.root().join("collector.log")).unwrap();
    assert!(log.contains("fetched 4 queued records, saved 4"), "{log}");
}

async fn acknowledge_unsubscribe(peer: &mut tokio::net::TcpStream) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let cmd = b"*2\r\n$11\r\nUNSUBSCRIBE\r\n$5\r\nusage\r\n";
    let mut bytes = vec![0; cmd.len()];
    peer.read_exact(&mut bytes).await.unwrap();
    assert_eq!(bytes, cmd);
    peer.write_all(b"*3\r\n$11\r\nunsubscribe\r\n$5\r\nusage\r\n:0\r\n").await.unwrap();
}

#[tokio::test]
async fn import_log_counts_admissions_before_event_processing_fails() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = GuiConfigFile {
        port: listener.local_addr().unwrap().port(),
        management_secret_key: "secret".into(),
        ..Default::default()
    };
    let db = TestUsageDb::temp("log");
    db.conn().execute_batch("CREATE TRIGGER fail_event BEFORE INSERT ON usage_events BEGIN SELECT RAISE(ABORT,'storage failure'); END;").unwrap();
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut c = Collector::new(&app, &token, db.root());
    let server = async {
        let mut socket = accept_usage_pop(&listener).await;
        socket.write_all(queue_reply(2).as_bytes()).await.unwrap();
    };
    let mut source = RedisUsageQueueSource::default();
    let ((), result) = tokio::join!(server, c.backfill(&cfg, &mut source));
    assert!(result.is_err());
    c.finish_import();
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox"), 2);
    let log = fs::read_to_string(db.root().join("collector.log")).unwrap_or_default();
    assert!(log.contains("saved 2 to inbox"), "log={log:?}");
}
#[tokio::test]
async fn cancellation_between_subscribe_and_ack_still_drains_delivered_messages() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let db = TestUsageDb::temp("cancel-before-ack");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let app = collector_test_app();
    app.manage(GuiConfigState::new(cfg));
    let token = CancellationToken::new();
    let server = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.read_exact(&mut [0; 26]).await.unwrap();
        socket.write_all(b"+OK\r\n").await.unwrap();
        socket.read_exact(&mut [0; 30]).await.unwrap();
        token.cancel();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let msg = r#"{"request_id":"subscribe-race","model":"test","tokens":{"total_tokens":1}}"#;
        socket.write_all(format!("*3\r\n$9\r\nsubscribe\r\n$5\r\nusage\r\n:1\r\n*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n{msg}\r\n", msg.len()).as_bytes()).await.unwrap();
        acknowledge_unsubscribe(&mut socket).await;
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(server, collect_local(&app, &token, db.root(), |_, _| CoreAvailability::Ready));
    }).await.unwrap();
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox WHERE raw_message LIKE '%subscribe-race%'"), 1);
}

#[tokio::test]
async fn failed_flush_keeps_the_unconfirmed_pop_error() {
    use tokio::io::AsyncWriteExt;
    let db = TestUsageDb::temp("combined-errors");
    db.conn().execute_batch("CREATE TRIGGER fail_event BEFORE INSERT ON usage_events BEGIN SELECT RAISE(ABORT,'storage failure'); END;").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut collector = Collector::new(&app, &token, db.root());
    let server = async {
        let mut socket = accept_usage_pop(&listener).await;
        socket.write_all(queue_reply(4).as_bytes()).await.unwrap();
        read_pop_command(&mut socket).await;
    };
    let mut source = RedisUsageQueueSource::default();
    let ((), result) = tokio::join!(server, collector.backfill(&cfg, &mut source));
    let err = result.unwrap_err();
    assert!(err.contains("could not be confirmed") && err.contains("storage failure"), "{err}");
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox"), 4);
}

#[tokio::test]
async fn queue_socket_is_read_while_live_inbox_write_retries() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let db = TestUsageDb::temp("parallel-read");
    db.conn().execute_batch("CREATE TRIGGER fail_inbox BEFORE INSERT ON usage_inbox BEGIN SELECT RAISE(ABORT,'storage failure'); END;").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
    let app = collector_test_app();
    let token = CancellationToken::new();
    let mut collector = Collector::new(&app, &token, db.root());
    let server = async {
        let mut live = accept_usage_subscription(&listener).await;
        let mut queue = accept_usage_pop(&listener).await;
        let msg = r#"{"request_id":"live","model":"test","tokens":{"total_tokens":1}}"#;
        live.write_all(format!("*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n${}\r\n{msg}\r\n", msg.len()).as_bytes()).await.unwrap();
        acknowledge_unsubscribe(&mut live).await;
        queue.write_all(queue_reply(1).as_bytes()).await.unwrap();
        // A short batch closes the socket. Only then let the live write proceed.
        assert_eq!(queue.read(&mut [0; 1]).await.unwrap(), 0);
        db.conn().execute_batch("DROP TRIGGER fail_inbox").unwrap();
    };
    let client = async {
        collector.sub = Some(UsageSubscription::connect(cfg.port, "secret").await.unwrap());
        collector.backfill(&cfg, &mut RedisUsageQueueSource::default()).await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(server, client); }).await.unwrap();
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 2);
}

#[tokio::test]
async fn flush_keeps_both_event_and_unsubscribe_write_errors() {
    use tokio::io::AsyncWriteExt;
    let mut db = TestUsageDb::temp("flush-errors");
    enqueue_usage_raw_messages(db.conn_mut(), "test", &[r#"{"request_id":"first","model":"test","tokens":{"total_tokens":1}}"#.into()]).unwrap();
    db.conn().execute_batch("
        CREATE TRIGGER fail_event BEFORE INSERT ON usage_events BEGIN SELECT RAISE(ABORT,'event failure'); END;
        CREATE TRIGGER fail_inbox BEFORE INSERT ON usage_inbox BEGIN SELECT RAISE(ABORT,'inbox failure'); END;
    ").unwrap();
    let app = collector_test_app();
    app.state::<UsageCollectorState>().shutdown.cancel();
    let token = CancellationToken::new();
    let mut collector = Collector::new(&app, &token, db.root());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = async {
        let mut socket = accept_usage_subscription(&listener).await;
        socket.write_all(b"*3\r\n$7\r\nmessage\r\n$5\r\nusage\r\n$2\r\n{}\r\n").await.unwrap();
        acknowledge_unsubscribe(&mut socket).await;
    };
    let client = async {
        collector.sub = Some(UsageSubscription::connect(listener.local_addr().unwrap().port(), "secret").await.unwrap());
        collector.flush(&GuiConfigFile::default()).await.err().unwrap()
    };
    let ((), err) = tokio::time::timeout(Duration::from_secs(6), async { tokio::join!(server, client) }).await.unwrap();
    assert!(err.contains("event failure") && err.contains("inbox failure"), "{err}");
}

#[tokio::test]
async fn saved_batch_survives_skipped_event_insert_without_replaying_the_inbox() {
    let db = TestUsageDb::temp("saved-batch-rollback");
    let app = collector_test_app();
    let token = CancellationToken::new();
    let cfg = GuiConfigFile::default();
    let mut collector = Collector::new(&app, &token, db.root());
    db.conn().execute_batch("CREATE TRIGGER skip_event BEFORE INSERT ON usage_events
        WHEN NEW.model = 'second' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let raw = ["first", "second"].map(|model| json!({"request_id":"same", "model":model}).to_string());
    assert!(collector.save("test", raw.to_vec(), &cfg).await.is_err());
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 0);
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox WHERE status='pending' AND attempt_count=0"), 2);
    db.conn().execute_batch("DROP TRIGGER skip_event").unwrap();
    assert_eq!(collector.flush(&cfg).await.unwrap().inserted, 2);
    assert_eq!(collector.flush(&cfg).await.unwrap().inserted, 0);
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox"), 2);
    assert_eq!(db.scalar::<i64>("SELECT COUNT(DISTINCT model) FROM usage_events"), 2);
}

#[test]
fn skipped_inbox_insert_rolls_back_the_whole_pop() {
    let mut db = TestUsageDb::temp("skipped-inbox");
    db.conn().execute_batch("CREATE TRIGGER skip_inbox BEFORE INSERT ON usage_inbox
        WHEN NEW.raw_message LIKE '%second%' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let raw = ["first", "second"].map(|id| json!({"request_id":id}).to_string());
    assert!(enqueue_usage_raw_messages(db.conn_mut(), "test", &raw).is_err());
    assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_inbox"), 0);
    db.conn().execute_batch("DROP TRIGGER skip_inbox").unwrap();
    assert_eq!(enqueue_usage_raw_messages(db.conn_mut(), "test", &raw).unwrap(), 2);
}

#[test]
fn inbox_merges_retry_and_pending_rows_in_order_across_batches() {
    let mut db = TestUsageDb::temp("mixed-inbox");
    let cfg = GuiConfigFile::default();
    let raw: Vec<_> = (0..=USAGE_INBOX_PROCESS_LIMIT)
        .map(|i| json!({"request_id":i.to_string(), "model":"test"}).to_string()).collect();
    enqueue_usage_raw_messages(db.conn_mut(), "test", &raw).unwrap();
    db.conn().execute_batch("UPDATE usage_inbox SET status='process_failed' WHERE id % 2 = 1").unwrap();
    assert_eq!(process_usage_inbox(db.conn_mut(), &cfg).unwrap().inserted, USAGE_INBOX_PROCESS_LIMIT);
    assert_eq!(process_usage_inbox(db.conn_mut(), &cfg).unwrap().inserted, 1);
    let ids = query_vec(db.conn(), "SELECT request_id FROM usage_events ORDER BY id", [], "read events", |r| r.get::<_, String>(0)).unwrap();
    assert!(ids.iter().enumerate().all(|(i, id)| *id == i.to_string()));
}

#[tokio::test]
#[ignore = "Run explicitly with cargo test -p ecpa-usage measure_local_queue_drain -- --ignored --nocapture"]
async fn measure_local_queue_drain() {
    use tokio::io::AsyncWriteExt;
    for _ in 0..5 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = GuiConfigFile { port: listener.local_addr().unwrap().port(), management_secret_key: "secret".into(), ..Default::default() };
        let db = TestUsageDb::temp("queue-benchmark");
        let app = collector_test_app();
        let token = CancellationToken::new();
        let mut collector = Collector::new(&app, &token, db.root());
        let reply = queue_reply(4);
        let server = async {
            let _live = accept_usage_subscription(&listener).await;
            let mut socket = accept_usage_pop(&listener).await;
            for _ in 0..2500 {
                socket.write_all(reply.as_bytes()).await.unwrap();
                read_pop_command(&mut socket).await;
            }
            socket.write_all(b"*0\r\n").await.unwrap();
        };
        let client = async {
            collector.sub = Some(UsageSubscription::connect(cfg.port, "secret").await.unwrap());
            let mut source = RedisUsageQueueSource::default();
            while collector.backfill(&cfg, &mut source).await.unwrap() {}
        };
        let start = Instant::now();
        tokio::join!(server, client);
        eprintln!("drain {:?}", start.elapsed());
        assert_eq!(db.scalar::<i64>("SELECT COUNT(*) FROM usage_events"), 10000);
    }
}
