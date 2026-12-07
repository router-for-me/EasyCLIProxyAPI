use super::*;
use rusqlite::OptionalExtension;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TestCodexHome {
    pub root: PathBuf,
    extra_files: Vec<PathBuf>,
}

impl TestCodexHome {
    pub(crate) fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "easy-cli-proxy-codex-sessions-{name}-{}-{}",
            std::process::id(),
            TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        Self { root, extra_files: Vec::new() }
    }

    pub(crate) fn dyn_id() -> String {
        format!("019f1234-abcd-7000-8000-{:012x}", TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed))
    }

    pub(crate) fn path(&self, rel: &str) -> PathBuf { self.root.join(rel) }

    pub(crate) fn write(&self, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.root.join(rel);
        if let Some(parent) = p.parent() { fs::create_dir_all(parent).unwrap(); }
        fs::write(&p, data).unwrap();
        p
    }

    pub(crate) fn write_outside(&mut self, suffix: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.root.with_extension(suffix);
        fs::write(&p, data).unwrap();
        self.extra_files.push(p.clone());
        p
    }

    pub(crate) fn exec(&self, db_rel: &str, sql: &str) -> PathBuf {
        let p = self.root.join(db_rel);
        if let Some(parent) = p.parent() { fs::create_dir_all(parent).unwrap(); }
        Connection::open(&p).unwrap().execute_batch(sql).unwrap();
        p
    }

    pub(crate) fn exec_params(&self, db_rel: &str, sql: &str, params: impl rusqlite::Params) {
        let p = self.root.join(db_rel);
        if let Some(parent) = p.parent() { fs::create_dir_all(parent).unwrap(); }
        Connection::open(&p).unwrap().execute(sql, params).unwrap();
    }

    pub(crate) fn query<T>(&self, db_rel: &str, sql: &str, params: impl rusqlite::Params, f: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>) -> T {
        Connection::open(self.root.join(db_rel)).unwrap().query_row(sql, params, f).unwrap()
    }

    pub(crate) fn query_opt<T>(&self, db_rel: &str, sql: &str, params: impl rusqlite::Params, f: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>) -> Option<T> {
        Connection::open(self.root.join(db_rel)).unwrap().query_row(sql, params, f).optional().unwrap()
    }

    pub(crate) fn count(&self, db_rel: &str, table: &str) -> i64 {
        self.query(db_rel, &format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
    }

    fn seed_threads_db(&self, rollout: &Path) -> PathBuf {
        let db = self.exec(
            "state_5.sqlite",
            "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT, cwd TEXT, model_provider TEXT, archived INTEGER, has_user_event INTEGER, updated_at_ms INTEGER);\n\
             CREATE TABLE thread_dynamic_tools (thread_id TEXT, name TEXT);\n\
             CREATE TABLE thread_spawn_edges (parent_thread_id TEXT, child_thread_id TEXT);\n\
             INSERT INTO thread_dynamic_tools VALUES ('thread-1', 'tool');",
        );
        self.exec_params("state_5.sqlite", "INSERT INTO threads VALUES ('thread-1', ?1, 'First', 'C:/old', 'openai', 0, 0, 200)", [rollout.to_string_lossy().as_ref()]);
        db
    }
}

impl Drop for TestCodexHome {
    fn drop(&mut self) {
        for f in &self.extra_files { let _ = fs::remove_file(f); }
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[cfg(target_os = "windows")]
#[test]
fn windows_tasklist_parser_accepts_csv_rows_and_ignores_status_messages() {
    let output = b"\"ChatGPT.exe\",\"1234\",\"Console\",\"1\",\"10,000 K\"\r\nINFO: No tasks are running which match the specified criteria.\r\n\"ChatGPT.exe\",\"5678\",\"Console\",\"1\",\"20,000 K\"\r\n";
    assert_eq!(parse_windows_tasklist_process_ids(output), vec![1234, 5678]);
}

#[test]
fn list_merges_threads_and_automation_rows_in_update_order() {
    let h = TestCodexHome::new("list");
    let rollout = h.write("sessions/rollout.jsonl", "{}\n");
    h.seed_threads_db(&rollout);
    h.exec("sqlite/codex-dev.db", "CREATE TABLE automation_runs (thread_id TEXT PRIMARY KEY, status TEXT, thread_title TEXT, source_cwd TEXT, updated_at INTEGER);\nINSERT INTO automation_runs VALUES ('thread-1', 'running', 'First new', 'C:/newer', 4), ('thread-2', 'archived', 'Second', 'C:/new', 3);");

    let page = list_codex_sessions_from_home(&h.root, 0, 50).unwrap();
    assert_eq!((page.sessions.len(), page.total_count), (2, 2));
    assert_eq!((page.sessions[0].id.as_str(), page.sessions[0].title.as_str(), page.sessions[0].updated_at_ms), ("thread-1", "First new", Some(4000)));
    assert_eq!((page.sessions[1].id.as_str(), page.sessions[1].archived), ("thread-2", true));

    let p2 = list_codex_sessions_from_home(&h.root, 1, 1).unwrap();
    assert_eq!((p2.sessions.len(), p2.total_count, p2.sessions[0].id.as_str(), p2.has_more), (1, 2, "thread-2", false));
}

#[test]
fn list_unindexed_rollouts_uses_filenames_and_index_without_parsing() {
    // RFC3339 timestamps across active & archived rollouts
    let h = TestCodexHome::new("list-all-providers");
    let (api_id, oauth_id) = ("019f1234-abcd-7000-8000-000000000001", "019f1234-abcd-7000-8000-000000000002");
    h.write(&format!("sessions/rollout-2026-08-04T12-00-00-{api_id}.jsonl"), "not parsed by the session list\n");
    h.write(&format!("archived_sessions/rollout-2026-08-03T12-00-00-{oauth_id}.jsonl"), "not parsed by the session list\n");
    h.write("session_index.jsonl", format!(
        "{}\n{}\n",
        json!({"id": api_id, "thread_name": "API session", "updated_at": "2026-08-04T12:00:00Z"}),
        json!({"id": oauth_id, "thread_name": "OAuth session", "updated_at": "2026-08-03T12:00:00Z"}),
    ));
    let page = list_codex_sessions_from_home(&h.root, 0, 50).unwrap();
    assert_eq!(page.sessions.len(), 2);
    assert_eq!((page.sessions[0].id.as_str(), page.sessions[0].title.as_str(), page.sessions[0].archived), (api_id, "API session", false));
    assert_eq!((page.sessions[1].id.as_str(), page.sessions[1].title.as_str(), page.sessions[1].archived), (oauth_id, "OAuth session", true));
    assert!(page.sessions.iter().all(|s| s.cwd.is_empty() && s.model_provider.is_empty()));

    // Non-UTF8 rollout bytes + numeric timestamps + pagination
    let h2 = TestCodexHome::new("list-no-rollout-reads");
    let mut index = String::new();
    for n in 0..6 {
        let id = format!("019f1234-abcd-7000-8000-{n:012}");
        let dir = if n % 2 == 0 { "sessions" } else { "archived_sessions" };
        h2.write(&format!("{dir}/rollout-2026-10-10T10-00-00-{id}.jsonl"), b"not JSON; listing must not read or parse this file\xff");
        index.push_str(&format!("{}\n", json!({"id": id, "thread_name": format!("Session {n}"), "updated_at": (1000 + n).to_string()})));
    }
    h2.write("session_index.jsonl", index);
    let p = list_codex_sessions_from_home(&h2.root, 2, 2).unwrap();
    assert_eq!((p.total_count, p.sessions.len(), p.has_more), (6, 2, true));
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    assert_eq!((p.sessions[0].title.as_str(), p.sessions[0].archived), ("Session 3", true));
    assert_eq!((p.sessions[1].title.as_str(), p.sessions[1].archived), ("Session 2", false));
    assert!(p.sessions.iter().all(|s| s.cwd.is_empty() && s.model_provider.is_empty()));
    assert!(!h2.path("backups_state").exists());
}

#[cfg(windows)]
#[test]
fn listing_succeeds_when_every_rollout_is_locked_against_reads() {
    use std::os::windows::fs::OpenOptionsExt;
    let h = TestCodexHome::new("list-locked-rollouts");
    let mut guards = Vec::new();
    for n in 0..4 {
        let path = h.write(&format!("sessions/rollout-019f1234-abcd-7000-8000-{n:012}.jsonl"), "secret message contents");
        guards.push(fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap());
        assert!(File::open(&path).is_err());
    }
    for offset in [0, 2] {
        let page = list_codex_sessions_from_home(&h.root, offset, 2).unwrap();
        assert_eq!((page.total_count, page.sessions.len()), (4, 2));
        assert!(page.warnings.is_empty(), "{:?}", page.warnings);
    }
    drop(guards);
}

#[test]
fn list_accepts_optional_thread_columns_and_warns_about_a_broken_database() {
    let h = TestCodexHome::new("list-optional");
    h.exec("sqlite/optional.sqlite3", "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT);\nCREATE TABLE inbox_items (id TEXT PRIMARY KEY);\nINSERT INTO threads VALUES ('optional-thread', 'Optional');");
    h.write("sqlite/broken.db", b"not a sqlite database");

    let page = list_codex_sessions_from_home(&h.root, 0, 0).unwrap();
    assert_eq!((page.limit, page.sessions.len()), (1, 1));
    assert_eq!((page.sessions[0].id.as_str(), page.sessions[0].cwd.as_str(), page.sessions[0].updated_at_ms), ("optional-thread", "", None));
    assert!(page.warnings.iter().any(|w| w.contains("broken.db")));
    assert_eq!(list_codex_sessions_from_home(&h.root, 0, usize::MAX).unwrap().limit, MAX_PAGE_SIZE);
}

#[test]
fn deletion_backup_and_skip_backup_modes() {
    let req: DeleteCodexSessionsRequest = serde_json::from_value(json!({"sessionIds": ["thread-1"]})).unwrap();
    assert!(!req.skip_backup);

    for skip_backup in [false, true] {
        let h = TestCodexHome::new("delete-mode");
        let rollout = h.write("sessions/2026/rollout.jsonl", "session\n");
        h.seed_threads_db(&rollout);
        let res = delete_codex_sessions_from_home(&h.root, vec!["thread-1".into()], skip_backup).unwrap();
        assert_eq!((res.deleted_count, res.results[0].status.as_str()), (1, "deleted"));
        assert!(!rollout.exists());
        assert_eq!(h.count("state_5.sqlite", "threads"), 0);
        if skip_backup {
            assert!(res.results[0].backup_path.is_none());
            assert!(!h.path("backups_state").exists());
        } else {
            let backup = PathBuf::from(res.results[0].backup_path.as_ref().unwrap());
            assert!(backup.join("metadata.json").is_file() && backup.join("database-0-rows.json").is_file());
        }
    }
}

#[test]
fn deletion_cleans_known_relations_and_preserves_outside_rollouts() {
    let mut h = TestCodexHome::new("delete-relations");
    let outside = h.write_outside("outside.jsonl", "outside\n");
    h.seed_threads_db(&outside);
    h.exec("state_5.sqlite", "
        CREATE TABLE thread_goals (thread_id TEXT, goal TEXT);
        CREATE TABLE stage1_outputs (thread_id TEXT, output TEXT);
        CREATE TABLE local_thread_catalog (thread_id TEXT, value TEXT);
        CREATE TABLE thread_timeline_ledger (thread_id TEXT, value TEXT);
        CREATE TABLE automation_runs (thread_id TEXT, title TEXT);
        CREATE TABLE inbox_items (id TEXT, thread_id TEXT);
        CREATE TABLE agent_job_items (id TEXT, assigned_thread_id TEXT);
        INSERT INTO thread_goals VALUES ('thread-1', 'goal');
        INSERT INTO thread_spawn_edges VALUES ('thread-1', 'child');
        INSERT INTO stage1_outputs VALUES ('thread-1', 'output');
        INSERT INTO local_thread_catalog VALUES ('thread-1', 'catalog');
        INSERT INTO thread_timeline_ledger VALUES ('thread-1', 'timeline');
        INSERT INTO automation_runs VALUES ('thread-1', 'automation');
        INSERT INTO inbox_items VALUES ('inbox-1', 'thread-1');
        INSERT INTO agent_job_items VALUES ('job-1', 'thread-1');
    ");
    let res = delete_codex_sessions_from_home(&h.root, vec!["thread-1".into()], false).unwrap();
    assert_eq!(res.results[0].status, "partial");
    assert!(outside.is_file());
    let metadata = fs::read_to_string(PathBuf::from(res.results[0].backup_path.as_ref().unwrap()).join("metadata.json")).unwrap();
    assert!(metadata.contains("outside Codex session directories"));
    for t in ["threads", "thread_dynamic_tools", "thread_goals", "thread_spawn_edges", "stage1_outputs", "local_thread_catalog", "thread_timeline_ledger", "automation_runs", "inbox_items"] {
        assert_eq!(h.count("state_5.sqlite", t), 0, "{t} should be cleaned");
    }
    assert_eq!(h.query::<i64>("state_5.sqlite", "SELECT COUNT(*) FROM agent_job_items WHERE assigned_thread_id IS NULL", [], |r| r.get(0)), 1);
}

#[test]
fn deletion_skips_optional_columns_and_handles_transaction_failures() {
    // Missing optional thread_id columns are left untouched
    let h = TestCodexHome::new("delete-optional");
    let rollout = h.write("sessions/rollout.jsonl", "session\n");
    h.seed_threads_db(&rollout);
    h.exec("state_5.sqlite", "CREATE TABLE thread_goals (id TEXT PRIMARY KEY); CREATE TABLE inbox_items (id TEXT PRIMARY KEY); INSERT INTO thread_goals VALUES ('goal-1'); INSERT INTO inbox_items VALUES ('inbox-1');");
    assert_eq!(delete_codex_sessions_from_home(&h.root, vec!["thread-1".into()], false).unwrap().results[0].status, "deleted");
    assert_eq!((h.count("state_5.sqlite", "thread_goals"), h.count("state_5.sqlite", "inbox_items")), (1, 1));

    // Blocked delete trigger: alone -> failed; after earlier DB committed -> partial
    for with_earlier_db in [false, true] {
        let h = TestCodexHome::new("delete-failure");
        let rollout = h.write("sessions/rollout.jsonl", "session\n");
        h.seed_threads_db(&rollout);
        h.exec("state_5.sqlite", "CREATE TRIGGER block_thread_delete BEFORE DELETE ON threads BEGIN SELECT RAISE(ABORT, 'blocked by test'); END;");
        if with_earlier_db {
            h.exec("sqlite/codex-dev.db", "CREATE TABLE automation_runs (thread_id TEXT PRIMARY KEY); CREATE TABLE inbox_items (id TEXT PRIMARY KEY, thread_id TEXT); INSERT INTO automation_runs VALUES ('thread-1'); INSERT INTO inbox_items VALUES ('inbox-1', 'thread-1');");
        }
        let res = delete_codex_sessions_from_home(&h.root, vec!["thread-1".into()], false).unwrap();
        let backup = PathBuf::from(res.results[0].backup_path.as_ref().unwrap());
        assert!(backup.join("database-0-rows.json").is_file());
        assert!(rollout.is_file());
        assert_eq!((h.count("state_5.sqlite", "threads"), h.count("state_5.sqlite", "thread_dynamic_tools")), (1, 1));
        if with_earlier_db {
            assert_eq!((res.results[0].status.as_str(), res.deleted_count), ("partial", 1));
            assert_eq!(h.count("sqlite/codex-dev.db", "automation_runs"), 0);
        } else {
            assert_eq!(res.results[0].status, "failed");
        }
    }
}

#[test]
fn provider_repair_rollout_sqlite_projectless_no_change_and_crlf() {
    // Updates rollout + sqlite, preserves projectless cwd
    let h = TestCodexHome::new("repair");
    h.write("config.toml", "model_provider = \"cpa-gui\"\n");
    h.write(".codex-global-state.json", r#"{"projectless-thread-ids":["thread-1"]}"#);
    let rollout = h.write("sessions/rollout.jsonl", "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\",\"cwd\":\"C:/new\",\"model_provider\":\"openai\"}}\n{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\"}}\n");
    h.seed_threads_db(&rollout);
    let res = repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!((res.changed_rollout_files, res.sqlite_rows_updated), (1, 2));
    let backup = PathBuf::from(res.backup_path.unwrap());
    assert!(backup.join("databases/state_5.sqlite").is_file() && backup.join(".codex-global-state.json").is_file());
    assert!(fs::read_to_string(&rollout).unwrap().contains("cpa-gui"));
    let row: (String, i64, String) = h.query("state_5.sqlite", "SELECT model_provider, has_user_event, cwd FROM threads WHERE id = 'thread-1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
    assert_eq!(row, ("cpa-gui".into(), 1, "C:/old".into()));

    // No-op creates no backup
    let h_noop = TestCodexHome::new("repair-no-change");
    h_noop.write("sessions/rollout.jsonl", "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\",\"model_provider\":\"cpa-gui\"}}\n");
    let res = repair_codex_session_metadata_from_home(&h_noop.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!((res.changed_rollout_files, res.sqlite_rows_updated, res.backup_path), (0, 0, None));
    assert!(!h_noop.path("backups_state").exists());

    // Multiple session_meta lines + encrypted_content warning + CRLF + mtime preserved
    let h_crlf = TestCodexHome::new("repair-multiple-meta");
    let rollout = h_crlf.write("archived_sessions/2026/07/rollout.jsonl", concat!(
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\",\"model_provider\":\"openai\"}}\r\n",
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\",\"model_provider\":\"legacy\"}}\r\n",
        "{\"type\":\"response_item\",\"payload\":{\"encrypted_content\":\"ciphertext\"}}\r\n"
    ));
    let expected_mtime = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    File::options().write(true).open(&rollout).unwrap().set_times(fs::FileTimes::new().set_modified(expected_mtime)).unwrap();
    let before_mtime = fs::metadata(&rollout).unwrap().modified().unwrap();
    let res = repair_codex_session_metadata_from_home(&h_crlf.root, "cpa-gui", |_| {}).unwrap();
    assert!(res.changed_rollout_files == 1 && res.encrypted_content_warning.is_some());
    let next = fs::read(&rollout).unwrap();
    assert_eq!(String::from_utf8(next.clone()).unwrap().matches("cpa-gui").count(), 2);
    assert!(next.iter().enumerate().filter(|(_, b)| **b == b'\n').all(|(i, _)| i > 0 && next[i - 1] == b'\r'));
    assert_eq!(fs::metadata(&rollout).unwrap().modified().unwrap(), before_mtime);
}

#[test]
fn provider_repair_thread_settings_and_local_catalog_backup() {
    // thread_settings_applied + local_thread_catalog scoped to local hosts
    let h = TestCodexHome::new("repair-thread-settings-applied");
    let rollout = h.write("sessions/rollout.jsonl", concat!(
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\",\"model_provider\":\"cpa-gui\"}}\n",
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"thread_settings_applied\",\"thread_id\":\"thread-1\",\"thread_settings\":{\"model\":\"claude-opus-5-5\",\"model_provider_id\":\"openai\"}}}\n"
    ));
    h.seed_threads_db(&rollout);
    h.exec("sqlite/codex-dev.db", "
        CREATE TABLE inbox_items (id TEXT, thread_id TEXT);
        CREATE TABLE local_thread_catalog_hosts (host_id TEXT PRIMARY KEY, host_kind TEXT NOT NULL);
        CREATE TABLE local_thread_catalog (host_id TEXT, thread_id TEXT, model_provider TEXT, PRIMARY KEY (host_id, thread_id));
        INSERT INTO local_thread_catalog_hosts VALUES ('local', 'local'), ('chatgpt:account', 'chatgpt'), ('ssh:box', 'ssh');
        INSERT INTO local_thread_catalog VALUES ('local', 'thread-1', 'openai'), ('chatgpt:account', 'cloud-1', NULL), ('ssh:box', 'remote-1', 'openai');
    ");
    assert_eq!(repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap().changed_rollout_files, 1);
    let updated = fs::read_to_string(&rollout).unwrap();
    assert!(!updated.contains("\"model_provider_id\":\"openai\"") && updated.contains("\"model_provider_id\":\"cpa-gui\""));
    let provider_of = |t: &str| h.query::<Option<String>>("sqlite/codex-dev.db", "SELECT model_provider FROM local_thread_catalog WHERE thread_id = ?1", [t], |r| r.get(0));
    assert_eq!((provider_of("thread-1").as_deref(), provider_of("cloud-1"), provider_of("remote-1").as_deref()), (Some("cpa-gui"), None, Some("openai")));

    // Catalog-only provider change still creates a backup before applying
    let h2 = TestCodexHome::new("repair-catalog-backup");
    h2.write("sessions/rollout.jsonl", "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\",\"model_provider\":\"cpa-gui\"}}\n");
    h2.exec("sqlite/codex-dev.db", "CREATE TABLE inbox_items (id TEXT, thread_id TEXT); CREATE TABLE local_thread_catalog (host_id TEXT, thread_id TEXT, model_provider TEXT, PRIMARY KEY (host_id, thread_id)); INSERT INTO local_thread_catalog VALUES ('local', 'thread-1', 'openai');");
    let res = repair_codex_session_metadata_from_home(&h2.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!((res.changed_rollout_files, res.sqlite_rows_updated), (0, 1));
    let backed = Connection::open(PathBuf::from(res.backup_path.expect("catalog rewrite needs backup")).join("databases/sqlite/codex-dev.db")).unwrap();
    assert_eq!(backed.query_row("SELECT model_provider FROM local_thread_catalog", [], |r| r.get::<_, String>(0)).unwrap(), "openai");
}

#[test]
fn repair_backup_sidecars_rotation_and_lock_detection() {
    let h = TestCodexHome::new("repair-sidecars");
    let db = h.write("state_5.sqlite", b"database");
    h.write("state_5.sqlite-wal", b"wal");
    h.write("state_5.sqlite-shm", b"shm");
    h.write(".codex-global-state.json", b"{}");
    let backup = create_repair_backup(&h.root, std::slice::from_ref(&db), &[], "provider-repair", "cpa-gui").unwrap();
    for name in ["state_5.sqlite", "state_5.sqlite-wal", "state_5.sqlite-shm"] {
        assert!(backup.join("databases").join(name).is_file());
    }
    assert!(backup.join(".codex-global-state.json").is_file());

    let h_rot = TestCodexHome::new("repair-rotation");
    for i in 0..7 {
        let dir = create_operation_directory(&h_rot.root, "session-repair", &format!("repair-{i}")).unwrap();
        fs::write(dir.join("marker"), i.to_string()).unwrap();
    }
    prune_repair_backups(&h_rot.root).unwrap();
    let count = fs::read_dir(backup_category_root(&h_rot.root, "session-repair")).unwrap()
        .filter_map(Result::ok).filter(|e| e.path().is_dir()).count();
    assert_eq!(count, REPAIR_BACKUP_KEEP_COUNT);

    for (msg, expected) in [
        ("os error 32", true),
        ("database is locked", true),
        ("The process cannot access the file because it is being used by another process", true),
        ("database disk image is malformed", false),
    ] {
        assert_eq!(is_locked_error_message(msg), expected, "{msg}");
    }
}

#[test]
fn session_index_cleanup_and_corrupt_database_guard() {
    let h = TestCodexHome::new("index");
    let (live, db_live, stale) = (
        "019f480d-bbc6-7b62-8a46-99597db8bde7",
        "019f480d-bbc6-7b62-8a46-99597db8bde8",
        "019f4e36-490e-7ae0-8e78-a8b3ab33a428",
    );
    h.write(&format!("sessions/rollout-2026-{live}.jsonl"), "{}\n");
    h.exec("state_5.sqlite", &format!("CREATE TABLE threads (id TEXT PRIMARY KEY); INSERT INTO threads VALUES ('{db_live}');"));
    let line = |id: &str, title: &str| json!({"id": id, "thread_name": title, "updated_at": "2026-07-25T00:00:00Z"}).to_string();
    h.write("session_index.jsonl", format!(
        "{}\n{}\n{}\n{{\"id\":\"future-id\",\"thread_name\":\"Future\",\"updated_at\":\"now\",\"future\":true}}\n{{\"kind\":\"future\"}}\n",
        line(live, "Live"), line(db_live, "Database live"), line(stale, "Stale")
    ));

    let preview = preview_session_index_cleanup_from_home(&h.root).unwrap();
    assert_eq!((preview.candidates.len(), preview.candidates[0].id.as_str()), (1, stale));
    assert!(apply_session_index_cleanup_from_home(&h.root, "bad-snapshot", &[stale.into()], false).is_err());
    let res = apply_session_index_cleanup_from_home(&h.root, &preview.snapshot_sha256, &[stale.into()], false).unwrap();
    assert_eq!(res.pruned_entries, 1);
    assert!(PathBuf::from(res.backup_path.unwrap()).join("session_index.jsonl").is_file());
    let next = fs::read_to_string(h.path("session_index.jsonl")).unwrap();
    assert!(next.contains(live) && next.contains(db_live) && !next.contains(stale) && next.contains("future"));

    // Corrupt database refuses to guess
    let h2 = TestCodexHome::new("index-corrupt-database");
    h2.write("sqlite/broken.db", b"not sqlite");
    h2.write("session_index.jsonl", "{\"id\":\"thread-1\",\"thread_name\":\"Maybe live\",\"updated_at\":\"now\"}\n");
    assert!(preview_session_index_cleanup_from_home(&h2.root).unwrap_err().contains("invalid session record check aborted"));
    assert!(h2.path("session_index.jsonl").is_file());
}
