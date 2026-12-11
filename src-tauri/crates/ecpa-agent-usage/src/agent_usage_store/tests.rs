use super::*;
use chrono::TimeZone;
use serde_json::json;
use std::io::Write;

struct TestRoot(PathBuf);
impl Drop for TestRoot { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

struct TestAgentUsageDb {
    root: TestRoot,
    home: PathBuf,
    db_path: PathBuf,
    conn: Connection,
}

impl TestAgentUsageDb {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join("ecpa-agent-usage-store-tests").join(format!("cpa-agent-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        let (home, db_path) = (path.join("home"), path.join("agent_usage.db"));
        let conn = open_store_at(&db_path).unwrap();
        Self { root: TestRoot(path), home, db_path, conn }
    }
    fn sync(&mut self) -> AgentUsageSyncResult { sync(&mut self.conn, &self.home, None, |_| {}).unwrap() }
    fn report(&self, q: &AgentUsageQuery) -> AgentUsageReport { report(&self.conn, q).unwrap() }
    fn report_range(&self, range: &str) -> AgentUsageReport { self.report(&q(range)) }
    fn write_home(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, content).unwrap();
        p
    }
    fn write_agy(&self, rel: &str, ts: &str, input: u64, output: u64) -> PathBuf {
        self.write_home(rel, &format!("{}\n", json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": ts, "input_tokens": input, "output_tokens": output, "cache_read_tokens": 0})))
    }
    fn append_pi(&self, rel: &str, input: u64, output: u64) -> PathBuf {
        let p = self.home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut f = fs::OpenOptions::new().create(true).append(true).open(&p).unwrap();
        writeln!(f, "{}", json!({"timestamp": local_ts(2026, 10, 29, 12), "model": "model-a", "usage": {"input": input, "output": output}})).unwrap();
        p
    }
    fn seed_file(&self, key: &str, source: &str, path: &str, present: i64) {
        self.conn.execute("INSERT OR REPLACE INTO agent_usage_files (file_key, source, path, size, mtime_ns, scanned_at, present) VALUES (?1, ?2, ?3, 1, 1, 1, ?4)", params![key, source, path, present]).unwrap();
    }
    fn seed_daily(&self, key: &str, source: &str, day: &str, model: &str, input: i64, output: i64, total: i64) {
        self.conn.execute("INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens, total_tokens, samples) VALUES (?1,?2,?3,?4,?5,?6,0,0,0,?7,1)", params![key, source, day, model, input, output, total]).unwrap();
    }
    fn seed_hourly(&self, key: &str, source: &str, day: &str, hour: u8, input: i64, output: i64, total: i64) {
        self.conn.execute("INSERT INTO agent_usage_hourly (file_key, source, day, hour, model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens, total_tokens, samples) VALUES (?1,?2,?3,?4,'m',?5,?6,0,0,0,?7,1)", params![key, source, day, hour, input, output, total]).unwrap();
    }
    fn seed_agy(&self, keys: &[(String, i64)]) {
        for (key, tokens) in keys {
            self.seed_file(key, "antigravity", key, 1);
            self.seed_daily(key, "antigravity", "2026-11-17", "m", *tokens, 0, *tokens);
        }
    }
    fn agy_tokens(&self, like: Option<&str>) -> i64 {
        match like {
            Some(pat) => self.conn.query_row("SELECT COALESCE(SUM(total_tokens), 0) FROM agent_usage_daily WHERE source = 'antigravity' AND file_key LIKE ?1", [pat], |r| r.get(0)).unwrap(),
            None => self.conn.query_row("SELECT COALESCE(SUM(total_tokens), 0) FROM agent_usage_daily WHERE source = 'antigravity'", [], |r| r.get(0)).unwrap(),
        }
    }
}

fn local_ts(y: i32, m: u32, d: u32, h: u32) -> String { Local.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap().to_rfc3339() }
fn day_offset(offset: i64) -> String { fmt_day(Local::now().date_naive() - Duration::days(offset)) }
fn q(range: &str) -> AgentUsageQuery { AgentUsageQuery { range: range.to_string(), ..Default::default() } }
fn src<'a>(rep: &'a AgentUsageReport, name: &str) -> &'a AgentUsageSource { rep.sources.iter().find(|s| s.source == name).unwrap() }

// ---------------------------------------------------------------------------
// Incremental sync, archive lifecycle, retention, present-flag, clear, ordering
// ---------------------------------------------------------------------------

#[test]
fn incremental_sync_archival_retention_present_flag_and_clear() {
    // Incremental change detection & row replacement
    let mut db = TestAgentUsageDb::new("incremental");
    let pi_rel = ".pi/agent/sessions/session.jsonl";
    db.append_pi(pi_rel, 100, 10);
    assert_eq!(db.sync().changed_files, 1);
    assert_eq!(db.sync().changed_files, 0);
    db.append_pi(pi_rel, 5, 1);
    assert_eq!(db.sync().changed_files, 1);
    let rep = db.report_range("all");
    let pi = src(&rep, "pi");
    assert_eq!((pi.status.as_str(), pi.totals.input_tokens, pi.totals.output_tokens, pi.totals.samples), ("ok", 105, 11, 2));

    // Restores present flag when an unchanged file reappears
    db.conn.execute("UPDATE agent_usage_files SET present = 0", []).unwrap();
    db.sync();
    let present: i64 = db.conn.query_row("SELECT present FROM agent_usage_files WHERE source = 'pi'", [], |r| r.get(0)).unwrap();
    assert_eq!(present, 1);

    // Keeps history & marks archived after files disappear
    fs::remove_dir_all(db.home.join(".pi/agent/sessions")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    db.sync();
    let rep = db.report_range("all");
    let pi = src(&rep, "pi");
    assert_eq!((pi.status.as_str(), pi.totals.total_tokens), ("archived", 116));
    assert!(!pi.archived_at.is_empty());

    // Prunes hourly rows beyond retention window
    let old_day = day_offset(HOURLY_RETENTION_DAYS + 1);
    db.seed_hourly("x", "pi", &old_day, 3, 1, 1, 2);
    db.sync();
    let remaining: i64 = db.conn.query_row("SELECT COUNT(*) FROM agent_usage_hourly WHERE day = ?1", [&old_day], |r| r.get(0)).unwrap();
    assert_eq!(remaining, 0);

    // Clears every stored row
    clear(&db.conn).unwrap();
    let st = storage(&db.conn, &db.db_path).unwrap();
    assert_eq!((st.daily_rows, st.file_rows), (0, 0));

    // Parses newest files first
    let older = db.root.0.join("older.jsonl");
    let newer = db.root.0.join("newer.jsonl");
    fs::write(&older, "{}\n").unwrap();
    fs::write(&newer, "{}\n").unwrap();
    let past = SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options().write(true).open(&older).unwrap().set_modified(past).unwrap();
    assert_eq!(newest_first(vec![older.clone(), newer.clone()]).into_iter().map(|(p, _)| p).collect::<Vec<_>>(), vec![newer, older]);
}

// ---------------------------------------------------------------------------
// Antigravity deduplication, batching, archival & native DB resync
// ---------------------------------------------------------------------------

#[test]
fn antigravity_dedup_migration_archival_and_batch_safety() {
    let ts = local_ts(2026, 11, 17, 3);

    // 1. Keeps cached rows when a canonical chunk cannot be read
    let mut db = TestAgentUsageDb::new("agy-unreadable");
    let good = db.write_agy(".gemini/antigravity/brain/66666666-6666-6666-6666-666666666666/.system_generated/logs/chunks/transcript/00000000.jsonl", &ts, 10, 1);
    let bad = db.home.join(".gemini/antigravity/brain/66666666-6666-6666-6666-666666666666/.system_generated/logs/chunks/transcript/00000001.jsonl");
    fs::create_dir_all(&bad).unwrap();
    db.seed_agy(&[(format!("antigravity:{}", good.display()), 10), (format!("antigravity:{}", bad.display()), 50)]);
    db.sync();
    assert!(db.agy_tokens(None) >= 60);

    // 2. Migrates legacy-only antigravity rows without double counting
    let mut db = TestAgentUsageDb::new("agy-legacy");
    let legacy = db.write_agy(".antigravity-ide/logs/session.jsonl", &ts, 40, 4);
    db.seed_agy(&[(format!("antigravity:{}", legacy.display()), 44)]);
    db.sync();
    assert_eq!(db.agy_tokens(None), 44);

    // 3. Keeps archived chunk sets instead of guessing a survivor
    let mut db = TestAgentUsageDb::new("agy-archived-chunks");
    let base = db.home.join(".gemini/antigravity/brain/77777777-7777-7777-7777-777777777777/.system_generated/logs/chunks/transcript");
    db.seed_agy(&[(format!("antigravity:{}", base.join("00000000.jsonl").display()), 10), (format!("antigravity:{}", base.join("00000001.jsonl").display()), 20)]);
    db.sync();
    assert_eq!(db.agy_tokens(None), 30);

    // 4. Archived legacy + v2 pair keeps one complete copy
    let mut db = TestAgentUsageDb::new("agy-keeper-pair");
    db.write_agy(".gemini/antigravity/brain/aaaaaaaa-1111-1111-1111-111111111111/.system_generated/logs/transcript.jsonl", &ts, 5, 1);
    let archived = "bbbbbbbb-2222-2222-2222-222222222222";
    let ap = db.home.join(format!(".gemini/antigravity/brain/{archived}/.system_generated/logs/transcript.jsonl"));
    db.seed_agy(&[(format!("antigravity:{}", ap.display()), 100), (format!("antigravity:v2:{}", ap.display()), 100)]);
    db.sync();
    assert_eq!(db.agy_tokens(Some(&format!("%{archived}%"))), 100);

    // 5. Batch cleanup (40 sessions > SYNC_BATCH_FILES) never drops unscanned sessions
    let mut db = TestAgentUsageDb::new("agy-batch");
    let seeded: Vec<_> = (0..40u32).map(|i| {
        let p = db.write_agy(&format!(".gemini/antigravity/brain/dddddddd-{i:04}-0000-0000-000000000000/.system_generated/logs/transcript.jsonl"), &ts, 10, 1);
        (format!("antigravity:{}", p.display()), 11)
    }).collect();
    db.seed_agy(&seeded);
    db.sync();
    assert_eq!(db.agy_tokens(None), 40 * 11);

    // 6. Drops mirrors when canonical transcript exists, drops stale files, collapses archived mirror group
    let mut db = TestAgentUsageDb::new("agy-mirror");
    let s9 = "99999999-9999-9999-9999-999999999999";
    let transcript = db.write_agy(&format!(".gemini/antigravity/brain/{s9}/.system_generated/logs/transcript.jsonl"), &ts, 100, 10);
    let mirror = db.write_agy(&format!(".gemini/antigravity/brain/{s9}/.system_generated/logs/transcript_full.jsonl"), &ts, 100, 10);
    for p in [&transcript, &mirror] {
        let k = format!("antigravity:{}", p.display());
        db.seed_file(&k, "antigravity", &p.to_string_lossy(), 1);
        db.seed_daily(&k, "antigravity", "2026-11-17", "", 100, 10, 110);
    }
    let stale = db.write_home(".gemini/antigravity/config.json", "{}\n");
    let stale_key = format!("antigravity:{}", stale.display());
    db.seed_file(&stale_key, "antigravity", &stale.to_string_lossy(), 0);
    let s8 = "88888888-8888-8888-8888-888888888888";
    for name in ["transcript.jsonl", "transcript_full.jsonl", "chunks/transcript/00000000.jsonl", "chunks/transcript_full/00000000.jsonl"] {
        let p = db.home.join(format!(".gemini/antigravity/brain/{s8}/.system_generated/logs/{name}"));
        let k = format!("antigravity:{}", p.display());
        db.seed_file(&k, "antigravity", &p.to_string_lossy(), 1);
        db.seed_daily(&k, "antigravity", "2026-11-17", "archived", 10, 0, 10);
    }
    db.sync();
    let ckey = file_key("antigravity", &transcript);
    let canon: (i64, i64, i64) = db.conn.query_row("SELECT COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(samples),0) FROM agent_usage_daily WHERE file_key = ?1", [&ckey], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    let mirrors: i64 = db.conn.query_row("SELECT COUNT(*) FROM agent_usage_daily WHERE source = 'antigravity' AND file_key NOT LIKE 'antigravity:v2:%'", [], |r| r.get(0)).unwrap();
    let stale_cnt: i64 = db.conn.query_row("SELECT COUNT(*) FROM agent_usage_files WHERE source = 'antigravity' AND file_key = ?1", [&stale_key], |r| r.get(0)).unwrap();
    let archived: (i64, i64) = db.conn.query_row("SELECT COUNT(*), COALESCE(SUM(total_tokens),0) FROM agent_usage_daily WHERE source = 'antigravity' AND file_key LIKE ?1", [format!("%{s8}%")], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((canon, mirrors, stale_cnt, archived), ((100, 10, 1), 1, 0, (1, 10)));

    // 7. Resyncs transcript when session conversation DB updates later
    let mut db = TestAgentUsageDb::new("agy-db-resync");
    let s7 = "77777777-7777-7777-7777-777777777777";
    db.write_agy(&format!(".gemini/antigravity/brain/{s7}/.system_generated/logs/transcript.jsonl"), &local_ts(2026, 11, 18, 1), 80, 20);
    assert_eq!(db.sync().changed_files, 1);
    let empty_before: i64 = db.conn.query_row("SELECT COUNT(*) FROM agent_usage_daily WHERE source = 'antigravity' AND model = ''", [], |r| r.get(0)).unwrap();
    assert_eq!(empty_before, 1);
    let conv_db = db.home.join(format!(".gemini/antigravity/conversations/{s7}.db"));
    fs::create_dir_all(conv_db.parent().unwrap()).unwrap();
    let model = b"gemini-pro-orchestrator";
    let inner = [&[0x9a, 0x01, model.len() as u8][..], model].concat();
    let outer = [&[0x0a, inner.len() as u8][..], &inner].concat();
    let c = Connection::open(&conv_db).unwrap();
    c.execute("CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB NOT NULL)", []).unwrap();
    c.execute("INSERT INTO gen_metadata VALUES (0, ?1)", [outer]).unwrap();
    drop(c);
    assert_eq!(db.sync().changed_files, 1);
    let attributed: (String, i64) = db.conn.query_row("SELECT model, total_tokens FROM agent_usage_daily WHERE source = 'antigravity'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(attributed, ("gemini-4-carbon".to_string(), 100));
}

// ---------------------------------------------------------------------------
// Reporting: ranges, granularity, custom bounds, activity views, grouping, serde
// ---------------------------------------------------------------------------

#[test]
fn report_ranges_granularity_custom_bounds_and_source_filtering() {
    // Buckets, long range, source filter
    let db = TestAgentUsageDb::new("buckets");
    for off in [0, 40] { db.seed_daily("x", "pi", &day_offset(off), "m", 10, 5, 15); }
    let r30 = db.report_range("30d");
    assert_eq!((r30.bucket.as_str(), r30.totals.total_tokens), ("day", 15));
    let rall = db.report_range("all");
    assert_eq!((rall.bucket.as_str(), rall.totals.total_tokens, rall.timeline.len()), ("day", 30, 41));
    assert_eq!(db.report(&AgentUsageQuery { range: "all".into(), sources: vec!["codex".into()], ..Default::default() }).totals.total_tokens, 0);

    // Hourly grid for day ranges within retention
    let db = TestAgentUsageDb::new("hourly-grid");
    let today = Local::now().date_naive();
    for hour in [9, 10] { db.seed_hourly("x", "pi", &fmt_day(today), hour, 10, 5, 15); }
    assert!(db.report_range("7d").hourly.iter().any(|r| r.weekday == today.weekday().num_days_from_monday() as u8 && r.hour == 9 && r.total_tokens == 15));

    // Activity views cover full history regardless of range
    let db = TestAgentUsageDb::new("activity");
    let (old_day, recent) = (day_offset(200), today - Duration::days(10));
    let recent_str = fmt_day(recent);
    db.seed_daily("f1", "pi", &old_day, "m", 40, 5, 40);
    db.seed_daily("f2", "pi", &recent_str, "m", 15, 5, 15);
    db.seed_hourly("f2", "pi", &recent_str, 9, 10, 5, 15);
    let rtoday = db.report_range("today");
    assert_eq!(rtoday.totals.total_tokens, 0);
    assert_eq!(rtoday.calendar.iter().map(|r| (r.date.clone(), r.total_tokens)).collect::<Vec<_>>(), vec![(old_day, 40), (recent_str, 15)]);
    assert!(rtoday.hourly.iter().any(|r| r.weekday == recent.weekday().num_days_from_monday() as u8 && r.hour == 9 && r.total_tokens == 15));
    let filtered = db.report(&AgentUsageQuery { range: "today".into(), sources: vec!["codex".into()], ..Default::default() });
    assert!(filtered.calendar.is_empty() && filtered.hourly.is_empty());

    // Granularity overrides across ranges
    let db = TestAgentUsageDb::new("granularity");
    db.seed_daily("f1", "pi", &day_offset(0), "m", 10, 5, 10);
    db.seed_daily("f2", "pi", &day_offset(200), "m", 10, 5, 10);
    let r_days = db.report(&AgentUsageQuery { range: "all".into(), granularity: "day".into(), ..Default::default() });
    assert_eq!((r_days.bucket.as_str(), r_days.timeline.len()), ("day", 201));
    assert_eq!(db.report(&AgentUsageQuery { range: "all".into(), granularity: "hour".into(), ..Default::default() }).bucket, "day");
    let r_months = db.report(&AgentUsageQuery { range: "30d".into(), granularity: "month".into(), ..Default::default() });
    assert_eq!(r_months.bucket, "month");
    assert!(r_months.timeline.iter().all(|r| r.bucket.len() == 7));
    let r_hours = db.report(&AgentUsageQuery { range: "7d".into(), granularity: "hour".into(), ..Default::default() });
    assert_eq!((r_hours.bucket.as_str(), r_hours.timeline.len() as u32), ("hour", 6 * 24 + Local::now().hour() + 1));

    // Custom date ranges vs previous period
    let db = TestAgentUsageDb::new("custom-range");
    for (k, off, tok) in [("f1", 2, 10), ("f2", 5, 7), ("f3", 10, 100)] { db.seed_daily(k, "pi", &day_offset(off), "m", tok, 5, tok); }
    let r_custom = db.report(&AgentUsageQuery { range: "custom".into(), start: day_offset(4), end: day_offset(2), ..Default::default() });
    assert_eq!((r_custom.bucket.as_str(), r_custom.timeline.len(), r_custom.totals.total_tokens, r_custom.previous.as_ref().unwrap().total_tokens), ("day", 3, 10, 7));
    let r_1d = db.report(&AgentUsageQuery { range: "custom".into(), start: day_offset(2), end: day_offset(2), ..Default::default() });
    assert_eq!((r_1d.bucket.as_str(), r_1d.timeline.len()), ("hour", 24));
    assert_eq!(db.report(&AgentUsageQuery { range: "custom".into(), start: day_offset(40), end: day_offset(1), granularity: "hour".into(), ..Default::default() }).bucket, "day");
    assert_eq!(db.report(&AgentUsageQuery { range: "custom".into(), start: day_offset(3), end: day_offset(-5), ..Default::default() }).timeline.len(), 4);

    // Multi-source filtering + previous period + all.previous is None
    let db = TestAgentUsageDb::new("multi-source");
    for (k, s, off, tok) in [("f1", "pi", 0, 10), ("f2", "codex", 1, 20), ("f3", "claude", 2, 40), ("f4", "pi", 8, 7)] {
        db.seed_daily(k, s, &day_offset(off), "m", tok, 5, tok);
    }
    let rep = db.report(&AgentUsageQuery { range: "7d".into(), sources: vec!["pi".into(), "codex".into()], ..Default::default() });
    assert_eq!((rep.totals.total_tokens, rep.previous.as_ref().unwrap().total_tokens), (30, 7));
    let claude = src(&rep, "claude");
    assert_eq!(claude.totals.total_tokens, 40);
    assert!(claude.models.is_empty() && db.report_range("all").previous.is_none());
}

#[test]
fn report_days_grouping_model_normalization_and_serde_cost_key() {
    // Active days, empty buckets, distinct days per source, group_by model timeline
    let db = TestAgentUsageDb::new("days-and-group");
    db.seed_daily("f1", "pi", &day_offset(0), "m", 10, 5, 10);
    db.seed_daily("f2", "codex", &day_offset(0), "m", 10, 5, 10);
    db.seed_daily("f3", "pi", &day_offset(3), "m", 10, 5, 10);
    db.seed_daily("f4", "pi", &day_offset(3), "m", 10, 5, 10);
    let r7 = db.report_range("7d");
    assert_eq!((r7.totals.days, src(&r7, "pi").totals.days, r7.timeline.len(), r7.timeline.iter().filter(|r| r.total_tokens == 0).count()), (2, 2, 7, 5));

    let grouped = db.report(&AgentUsageQuery { range: "30d".into(), group_by: "model".into(), ..Default::default() });
    assert_eq!((grouped.timeline.len(), grouped.timeline.iter().filter(|r| r.total_tokens > 0).count()), (30, 2));
    assert!(grouped.timeline.iter().all(|r| !r.bucket.contains('|')));
    assert!(grouped.sources.iter().flat_map(|s| &s.series).any(|r| r.bucket.contains('|')));

    // Serde costUSD contract across all DTOs
    let json = serde_json::to_value(db.report_range("all")).unwrap();
    let pi_json = json["sources"].as_array().unwrap().iter().find(|s| s["source"] == "pi").unwrap();
    for obj in [&json["totals"], &json["timeline"][0], &json["calendar"][0], &pi_json["totals"], &pi_json["models"][0]] {
        assert!(obj.get("costUSD").is_some());
    }

    // Model name normalization & dropping zero-token models
    let db = TestAgentUsageDb::new("model-names");
    let today = day_offset(0);
    for (k, s, m, tok) in [
        ("f1", "pi", "deepseek-v4.1-flash", 10), ("f2", "pi", "DeepSeek-V4.1-Flash", 20),
        ("f3", "pi", "workbuddyglobal-deepseek-v4.1-flash", 30), ("f4", "pi", "qwen/Qwen3.8-27b", 5),
        ("f5", "claude", "<synthetic>", 0),
    ] {
        db.seed_daily(k, s, &today, m, tok, 0, tok);
    }
    let models: Vec<_> = db.report_range("7d").sources.into_iter().flat_map(|s| s.models.into_iter().map(|m| (m.model, m.metrics.total_tokens))).collect();
    assert_eq!(models, vec![("deepseek-v4.1-flash".into(), 60), ("qwen3.8-27b".into(), 5)]);
}

// ---------------------------------------------------------------------------
// Source edge cases: Codex archive move, SQLite WAL growth, Copilot JSONC, cross-file dedup, v1->v2 migration
// ---------------------------------------------------------------------------

#[test]
fn source_sync_edge_cases_and_v1_migration() {
    let ts = local_ts(2026, 10, 29, 12);

    // 1. Codex session moved to archived_sessions does not double-count
    let mut db = TestAgentUsageDb::new("codex-move");
    let active = db.write_home(".codex/sessions/2026/10/29/rollout-a.jsonl", &format!("{}\n", json!({"timestamp": ts, "type": "event_msg", "payload": {"type": "token_count", "info": {"last_token_usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}}}})));
    db.sync();
    let before = db.report_range("all").totals.total_tokens;
    assert!(before > 0);
    let archived = db.home.join(".codex/archived_sessions/rollout-a.jsonl");
    fs::create_dir_all(archived.parent().unwrap()).unwrap();
    fs::rename(&active, &archived).unwrap();
    db.sync();
    assert_eq!(db.report_range("all").totals.total_tokens, before);

    // 2. Resyncs SQLite sources when only WAL grows
    let mut db = TestAgentUsageDb::new("sqlite-wal");
    let opencode_db = db.home.join(".local/share/opencode/opencode.db");
    fs::create_dir_all(opencode_db.parent().unwrap()).unwrap();
    let writer = Connection::open(&opencode_db).unwrap();
    writer.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE message (data TEXT NOT NULL);").unwrap();
    let created = Local.with_ymd_and_hms(2026, 10, 29, 12, 0, 0).unwrap().timestamp_millis();
    let insert = |input: u64| {
        let v = json!({"role": "assistant", "modelID": "model", "time": {"created": created, "completed": created + 100}, "tokens": {"input": input, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}}});
        writer.execute("INSERT INTO message VALUES (?1)", [v.to_string()]).unwrap();
    };
    insert(10);
    db.sync();
    assert_eq!(db.report_range("all").totals.total_tokens, 11);
    let main_size = fs::metadata(&opencode_db).unwrap().len();
    insert(20);
    assert_eq!(fs::metadata(&opencode_db).unwrap().len(), main_size);
    assert_eq!(db.sync().changed_files, 1);
    assert_eq!(db.report_range("all").totals.total_tokens, 32);
    drop(writer);

    // 3. Copilot JSONC config causes no sync error and still counts events.jsonl
    let mut db = TestAgentUsageDb::new("copilot-sync");
    db.write_home(".copilot/config.json", "// User settings belong in settings.json.\n{\"firstLaunchAt\": \"2026-01-01T00:00:00.000Z\"}\n");
    assert_eq!(db.sync().changed_files, 0);
    let rep = db.report_range("all");
    let cop = src(&rep, "copilot");
    assert_ne!(cop.status, "error");
    assert_ne!(cop.error, "Unable to read local usage records");
    db.write_home(".copilot/session-state/extra.json", "// Session notes\n{\"customInfo\": \"value\"}\n");
    db.write_home(".copilot/session-state/events.jsonl", &format!("{}\n", json!({"timestamp": ts, "model": "copilot-model", "usage": {"input_tokens": 100, "output_tokens": 50, "total_tokens": 150}})));
    db.sync();
    let rep = db.report_range("all");
    let cop = src(&rep, "copilot");
    assert_eq!((cop.status.as_str(), cop.error.as_str(), cop.totals.total_tokens), ("ok", "", 150));

    // 4. Cross-file dedup of shared message IDs across forked Claude sessions
    let mut db = TestAgentUsageDb::new("cross-file-dedup");
    let shared = json!({"type": "assistant", "timestamp": ts, "message": {"id": "msg-shared-1", "model": "claude-sonnet-4-6", "stop_reason": "end_turn", "usage": {"input_tokens": 100, "output_tokens": 20}}});
    let fork_only = json!({"type": "assistant", "timestamp": ts, "message": {"id": "msg-fork-2", "model": "claude-sonnet-4-6", "stop_reason": "end_turn", "usage": {"input_tokens": 50, "output_tokens": 10}}});
    db.write_home(".claude/projects/myproj/parent.jsonl", &format!("{shared}\n"));
    db.write_home(".claude/projects/myproj/fork.jsonl", &format!("{shared}\n{fork_only}\n"));
    db.sync();
    let rep = db.report_range("all");
    let cl = src(&rep, "claude");
    assert_eq!((cl.totals.samples, cl.totals.total_tokens, cl.status.as_str()), (2, 180, "ok"));

    // 5. Migrates v1 DB -> v2, rescans present files, preserves archived, retires v1 opencode json
    let root = TestRoot(std::env::temp_dir().join("ecpa-agent-usage-store-tests").join(format!("cpa-agent-store-v1-to-v2-{}", std::process::id())));
    let _ = fs::remove_dir_all(&root.0);
    fs::create_dir_all(&root.0).unwrap();
    let (home, db_path) = (root.0.join("home"), root.0.join("agent_usage.db"));
    let live = home.join(".pi/agent/sessions/live.jsonl");
    fs::create_dir_all(live.parent().unwrap()).unwrap();
    fs::write(&live, format!("{}\n", json!({"timestamp": ts, "model": "model-a", "usage": {"input": 100, "output": 20}}))).unwrap();
    let (size, mtime) = file_stamp(&live).unwrap();
    let raw = Connection::open(&db_path).unwrap();
    raw.execute_batch(
        "CREATE TABLE agent_usage_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
         CREATE TABLE agent_usage_sources (source TEXT PRIMARY KEY NOT NULL, last_present_at INTEGER NOT NULL DEFAULT 0, last_scan_at INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'empty', error TEXT NOT NULL DEFAULT '');
         CREATE TABLE agent_usage_files (file_key TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, scanned_at INTEGER NOT NULL, present INTEGER NOT NULL DEFAULT 1);
         CREATE TABLE agent_usage_daily (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, PRIMARY KEY (file_key, day, model)) WITHOUT ROWID;
         CREATE TABLE agent_usage_hourly (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, PRIMARY KEY (file_key, day, hour, model)) WITHOUT ROWID;
         PRAGMA user_version = 1;",
    ).unwrap();
    let live_key = format!("pi:{}", live.to_string_lossy().replace('\\', "/"));
    raw.execute("INSERT INTO agent_usage_files VALUES (?1, 'pi', ?2, ?3, ?4, 1, 1)", params![live_key, live.to_string_lossy().to_string(), size, mtime]).unwrap();
    raw.execute("INSERT INTO agent_usage_daily VALUES (?1, 'pi', '2026-10-29', 'model-a', 9999, 0, 0, 0, 0, 9999, 1)", [&live_key]).unwrap();
    raw.execute_batch(
        "INSERT INTO agent_usage_files VALUES ('pi:archived', 'pi', 'archived', 1, 1, 1, 0);
         INSERT INTO agent_usage_daily VALUES ('pi:archived', 'pi', '2026-10-28', 'model-a', 50, 0, 0, 0, 0, 50, 1);
         INSERT INTO agent_usage_files VALUES ('opencode:db.db', 'opencode', 'db.db', 1, 1, 1, 1);
         INSERT INTO agent_usage_files VALUES ('opencode:storage/msg.json', 'opencode', 'storage/msg.json', 1, 1, 1, 1);
         INSERT INTO agent_usage_daily VALUES ('opencode:storage/msg.json', 'opencode', '2026-10-29', 'gpt-5', 777, 0, 0, 0, 0, 777, 1);",
    ).unwrap();
    drop(raw);

    let mut conn = open_store_at(&db_path).unwrap();
    assert_eq!(sync(&mut conn, &home, None, |_| {}).unwrap().changed_files, 1);
    let rep = report(&conn, &q("all")).unwrap();
    let pi = src(&rep, "pi");
    assert_eq!((pi.totals.total_tokens, pi.status.as_str(), src(&rep, "opencode").totals.total_tokens), (170, "ok", 0));
}

// ---------------------------------------------------------------------------
// Pricing & cost calculation tests
// ---------------------------------------------------------------------------

#[test]
fn pricing_net_input_native_cost_1h_cache_and_model_variants() {
    // Charges net input tokens without double-subtracting cache
    let c = UsageCounter { input_tokens: 1_000_000, output_tokens: 1_000_000, cache_read_tokens: 1_000_000, cache_creation_tokens: 1_000_000, ..Default::default() };
    assert!((cost_for_tokens(&c, 1.0, 2.0, 0.5, 0.25) - 3.75).abs() < 1e-9);

    // Preserves native reported cost and 1h cache creation multiplier
    let db = TestAgentUsageDb::new("native-cost-1h");
    let today = day_offset(0);
    db.conn.execute(
        "INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens, total_tokens, samples, cache_creation_1h_tokens, reported_cost_usd, reported_samples) VALUES ('f1', 'opencode', ?1, 'unlisted-custom-model', 1000, 500, 0, 0, 0, 1500, 1, 0, 0.42, 1)",
        [&today],
    ).unwrap();
    db.conn.execute(
        "INSERT INTO agent_usage_daily (file_key, source, day, model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, reasoning_tokens, total_tokens, samples, cache_creation_1h_tokens, reported_cost_usd, reported_samples) VALUES ('f2', 'claude', ?1, 'claude-opus-4-6', 0, 0, 0, 1000000, 0, 1000000, 1, 600000, 0.0, 0)",
        [&today],
    ).unwrap();
    let rep = db.report_range("7d");
    let (oc, cl) = (src(&rep, "opencode"), src(&rep, "claude"));
    assert!(oc.models.len() == 1 && oc.models[0].priced && (oc.models[0].cost_usd - 0.42).abs() < 1e-9);
    assert!(cl.models.len() == 1 && cl.models[0].priced && (cl.models[0].cost_usd - 8.50).abs() < 1e-6);

    // Resolves variants & suffixes and preserves distinct -max model pricing
    let prices = load_agent_usage_prices();
    for model in [
        "gemini-4-carbon", "gemini-4-argon-high", "gemini-4-neon-xhigh", "gemini-4-hydrogen-tiered",
        "gemini-flash-worker-agy", "gemini-pro-orchestrator", "gemini-3.8-flash-tiered",
        "claude-opus-4-6-thinking", "claude-opus-4.6", "claude-sonnet-5-5-max", "claude-opus-5-5@default",
        "claude-sonnet-4-6[1m]", "anthropic.claude-sonnet-4-5-20250929-v1", "gpt-5.4-high",
        "gpt-5.1-codex-max", "global:deepseek-v4.1-flash", "custom-local:deepseek-flash",
        "workbuddyglobal-deepseek-v4.1-flash", "grok-4.6-build", "kimi-k3.1-pro",
        "minimax-m2.7", "glm-5.3", "qwen4-max",
    ] {
        assert!(resolve_agent_usage_price(&prices, model).is_some(), "expected pricing match for `{model}`");
    }
    assert!((resolve_agent_usage_price(&prices, "qwen4-max").unwrap().prompt - 1.5).abs() < 1e-9);
    assert!((resolve_agent_usage_price(&prices, "gpt-5.1-codex-max").unwrap().prompt - 1.25).abs() < 1e-9);
}

#[test]
fn migrates_v3_to_v4_rescans_only_antigravity_internal_model_enum_files() {
    let root = TestRoot(std::env::temp_dir().join("ecpa-agent-usage-store-tests").join(format!("cpa-agent-store-v3-to-v4-{}", std::process::id())));
    let _ = fs::remove_dir_all(&root.0);
    fs::create_dir_all(&root.0).unwrap();
    let (home, db_path) = (root.0.join("home"), root.0.join("agent_usage.db"));
    let ts = local_ts(2026, 12, 11, 10);

    // 1. Affected Antigravity BYOM file + companion conversation DB
    let sid_byom = "88888888-1111-1111-1111-111111111111";
    let byom_path = home.join(format!(".gemini/antigravity/brain/{sid_byom}/.system_generated/logs/transcript.jsonl"));
    fs::create_dir_all(byom_path.parent().unwrap()).unwrap();
    fs::write(
        &byom_path,
        format!("{}\n", json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "MODEL_GOOGLE_GEMINI_INTERNAL_BYOM", "created_at": ts, "input_tokens": 500, "output_tokens": 50, "cache_read_tokens": 400})),
    ).unwrap();
    let conv_db = home.join(format!(".gemini/antigravity/conversations/{sid_byom}.db"));
    fs::create_dir_all(conv_db.parent().unwrap()).unwrap();
    let model = b"gpt-6.2-astra";
    let inner = [&[0x9a, 0x01, model.len() as u8][..], model].concat();
    let outer = [&[0x0a, inner.len() as u8][..], &inner].concat();
    let c = Connection::open(&conv_db).unwrap();
    c.execute("CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB NOT NULL)", []).unwrap();
    c.execute("INSERT INTO gen_metadata VALUES (0, ?1)", [outer]).unwrap();
    drop(c);

    // 2. Unaffected Antigravity file (normal model) and unaffected Pi file
    let sid_ok = "88888888-2222-2222-2222-222222222222";
    let ok_agy_path = home.join(format!(".gemini/antigravity/brain/{sid_ok}/.system_generated/logs/transcript.jsonl"));
    fs::create_dir_all(ok_agy_path.parent().unwrap()).unwrap();
    fs::write(
        &ok_agy_path,
        format!("{}\n", json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "created_at": ts, "input_tokens": 200, "output_tokens": 20})),
    ).unwrap();
    let pi_path = home.join(".pi/agent/sessions/ok.jsonl");
    fs::create_dir_all(pi_path.parent().unwrap()).unwrap();
    fs::write(&pi_path, format!("{}\n", json!({"timestamp": ts, "model": "model-a", "usage": {"input": 100, "output": 10}}))).unwrap();

    let (byom_sz, byom_mt) = file_stamp_for_source("antigravity", &byom_path).unwrap();
    let (ok_sz, ok_mt) = file_stamp_for_source("antigravity", &ok_agy_path).unwrap();
    let (pi_sz, pi_mt) = file_stamp_for_source("pi", &pi_path).unwrap();
    let byom_key = file_key("antigravity", &byom_path);
    let ok_key = file_key("antigravity", &ok_agy_path);
    let pi_key = file_key("pi", &pi_path);

    // Seed a schema v3 database with cached MODEL_GOOGLE_GEMINI_INTERNAL_BYOM row
    let raw = Connection::open(&db_path).unwrap();
    raw.execute_batch(
        "CREATE TABLE agent_usage_meta (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);
         CREATE TABLE agent_usage_sources (source TEXT PRIMARY KEY NOT NULL, last_present_at INTEGER NOT NULL DEFAULT 0, last_scan_at INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL DEFAULT 'empty', error TEXT NOT NULL DEFAULT '');
         CREATE TABLE agent_usage_files (file_key TEXT PRIMARY KEY NOT NULL, source TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, scanned_at INTEGER NOT NULL, present INTEGER NOT NULL DEFAULT 1);
         CREATE TABLE agent_usage_daily (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0, reported_cost_usd REAL NOT NULL DEFAULT 0, reported_samples INTEGER NOT NULL DEFAULT 0, speed_output_tokens INTEGER NOT NULL DEFAULT 0, speed_generation_ms INTEGER NOT NULL DEFAULT 0, est_speed_output_tokens INTEGER NOT NULL DEFAULT 0, est_speed_duration_ms INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (file_key, day, model)) WITHOUT ROWID;
         CREATE TABLE agent_usage_hourly (file_key TEXT NOT NULL, source TEXT NOT NULL, day TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_creation_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, total_tokens INTEGER NOT NULL, samples INTEGER NOT NULL, cache_creation_1h_tokens INTEGER NOT NULL DEFAULT 0, reported_cost_usd REAL NOT NULL DEFAULT 0, reported_samples INTEGER NOT NULL DEFAULT 0, speed_output_tokens INTEGER NOT NULL DEFAULT 0, speed_generation_ms INTEGER NOT NULL DEFAULT 0, est_speed_output_tokens INTEGER NOT NULL DEFAULT 0, est_speed_duration_ms INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (file_key, day, hour, model)) WITHOUT ROWID;
         CREATE TABLE agent_usage_seen_ids (source TEXT NOT NULL, msg_id TEXT NOT NULL, owner_file_key TEXT NOT NULL, PRIMARY KEY (source, msg_id)) WITHOUT ROWID;
         PRAGMA user_version = 3;",
    ).unwrap();
    raw.execute("INSERT INTO agent_usage_files VALUES (?1, 'antigravity', ?2, ?3, ?4, 1, 1)", params![byom_key, byom_path.to_string_lossy().to_string(), byom_sz, byom_mt]).unwrap();
    raw.execute("INSERT INTO agent_usage_files VALUES (?1, 'antigravity', ?2, ?3, ?4, 1, 1)", params![ok_key, ok_agy_path.to_string_lossy().to_string(), ok_sz, ok_mt]).unwrap();
    raw.execute("INSERT INTO agent_usage_files VALUES (?1, 'pi', ?2, ?3, ?4, 1, 1)", params![pi_key, pi_path.to_string_lossy().to_string(), pi_sz, pi_mt]).unwrap();
    raw.execute(&format!("INSERT INTO agent_usage_daily (file_key, source, day, model, {COUNTER_COLS}) VALUES (?1, 'antigravity', '2026-12-11', 'MODEL_GOOGLE_GEMINI_INTERNAL_BYOM', 500, 50, 400, 0, 0, 950, 1, 0, 0, 0, 0, 0, 0, 0)"), [&byom_key]).unwrap();
    raw.execute(&format!("INSERT INTO agent_usage_daily (file_key, source, day, model, {COUNTER_COLS}) VALUES (?1, 'antigravity', '2026-12-11', 'gemini-4-neon-high', 200, 20, 0, 0, 0, 220, 1, 0, 0, 0, 0, 0, 0, 0)"), [&ok_key]).unwrap();
    raw.execute(&format!("INSERT INTO agent_usage_daily (file_key, source, day, model, {COUNTER_COLS}) VALUES (?1, 'pi', '2026-12-11', 'model-a', 100, 10, 0, 0, 0, 110, 1, 0, 0, 0, 0, 0, 0, 0)"), [&pi_key]).unwrap();
    drop(raw);

    let mut conn = open_store_at(&db_path).unwrap();
    let ver: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(ver, STORE_SCHEMA_VERSION);
    let res = sync(&mut conn, &home, None, |_| {}).unwrap();
    assert_eq!(res.changed_files, 1, "only the MODEL_* antigravity file should be rescanned");

    let rep = report(&conn, &q("all")).unwrap();
    let agy = src(&rep, "antigravity");
    let models: Vec<&str> = agy.models.iter().map(|m| m.model.as_str()).collect();
    assert!(models.contains(&"gpt-6.2-astra"), "expected resolved BYOM model in {models:?}");
    assert!(models.contains(&"gemini-4-neon-high"), "expected untouched model in {models:?}");
    assert!(!models.iter().any(|m| m.contains("MODEL_")), "internal enum should be gone: {models:?}");
}
