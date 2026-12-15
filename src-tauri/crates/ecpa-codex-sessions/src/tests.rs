use super::*;
use crate::repair::{create_repair_backup, normalize_workspace_path, prune_repair_backups};
use crate::rollout::encode_rollout_bytes;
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
        // Match the native separators returned by directory enumeration.
        let p = self.root.join(Path::new(rel).components().collect::<PathBuf>());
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
fn provider_repair_streams_parallel_rollouts_and_reports_each_phase() {
    let home = TestCodexHome::new("stream-repair");
    let message = format!("{{\"type\":\"event_msg\",\"payload\":{{\"text\":\"{}\"}}}}\n", "x".repeat(8192));
    let body = message.repeat(64);
    let mut paths = Vec::new();
    for n in 0..8 {
        let meta = json!({"type":"session_meta", "payload":{"id":format!("thread-{n}"),"model_provider":"openai"}});
        let input = format!("{meta}\n{body}");
        // Alternate plain and compressed content, even with the same extension.
        let bytes = if n % 2 == 0 { input.into_bytes() } else { zstd::encode_all(input.as_bytes(), 3).unwrap() };
        paths.push(home.write(&format!("sessions/rollout-{n}.jsonl"), bytes));
    }
    let coord = home.write("thread-writer-locks/.coordination.lock", b"");
    let external = fs::OpenOptions::new().read(true).write(true).open(&coord).unwrap();
    external.try_lock().unwrap();
    let blocked = crate::repair::sync_history_from_home(&home.root, "cpa-gui", true, |_| {});
    assert!(matches!(blocked, Err(e) if e.contains("coordination is busy")));
    assert!(fs::read_to_string(&paths[0]).unwrap().contains("openai"));
    drop(external);
    let mut events = Vec::new();
    let result = crate::repair::sync_history_from_home(&home.root, "cpa-gui", true, |p| events.push(p)).unwrap();
    assert!(coord.is_file());
    assert_eq!(result.changed_rollout_files, paths.len());
    assert!(events.windows(2).all(|w| w[0].percent <= w[1].percent));
    for phase in ["scanning", "backingUp", "rewriting"] {
        assert!(events.iter().any(|p| p.phase == phase && p.processed == paths.len() && p.total == paths.len()));
    }
    for (n, path) in paths.iter().enumerate() {
        let raw = fs::read(path).unwrap();
        let (plain, compressed) = crate::rollout::decode_rollout_bytes(&raw, false, "test").unwrap();
        assert_eq!(compressed, n % 2 == 1);
        let (meta, rest) = std::str::from_utf8(&plain).unwrap().split_once('\n').unwrap();
        assert_eq!(serde_json::from_str::<Value>(meta).unwrap()["payload"]["model_provider"], "cpa-gui");
        assert_eq!(rest, body);
    }
    assert_eq!(fs::read_dir(home.path("sessions")).unwrap().count(), paths.len());
}

#[test]
fn configuration_sync_retries_locked_history_without_moving_its_sqlite_index() {
    let h = TestCodexHome::new("config-sync");
    h.write("config.toml", "model_provider = \"cpa-gui\"\n");
    let original = "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\",\"model_provider\":\"openai\"}}\n";
    let rollout = h.write("sessions/rollout.jsonl", original);
    h.seed_threads_db(&rollout);
    let other = h.write("archived_sessions/rollout-other.jsonl", original.replace("thread-1", "thread-2"));
    let lock = h.write("thread-writer-locks/thread-1.lock", b"");
    let file = fs::OpenOptions::new().read(true).write(true).open(lock).unwrap();
    file.try_lock().unwrap();
    let sync = || crate::repair::sync_history_from_home(&h.root, "cpa-gui", true, |_| {});
    let provider = || h.query::<String>("state_5.sqlite", "SELECT model_provider FROM threads WHERE id='thread-1'", [], |r| r.get(0));
    assert!(sync().is_err());
    assert_eq!(provider(), "openai");
    assert_eq!(fs::read_to_string(&rollout).unwrap(), original);
    assert!(fs::read_to_string(&other).unwrap().contains("openai"));
    drop(file);
    let result = sync().unwrap();
    assert_eq!(result.changed_rollout_files, 2);
    assert_eq!(provider(), "cpa-gui");
    let backup = PathBuf::from(result.backup_path.unwrap());
    assert!(backup.join("config.toml").is_file());
    assert!(backup.join("databases/state_5.sqlite").is_file());
    assert_eq!(sync().unwrap().changed_rollout_files, 0);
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
    assert_eq!(crate::repair::provider_mismatch_count(&h.root, "cpa-gui", &HashSet::new()).unwrap(), 2);
    let result = repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!((result.checked_files, result.changed_rollout_files, result.mismatched_rows), (1, 1, Some(0)));
    assert!(result.unresolved_files.is_empty());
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
fn deep_sync_preserves_windows_bom_and_reports_unrecognized_rollouts() {
    let h = TestCodexHome::new("sync-bom");
    let path = h.write("sessions/rollout-old.jsonl", "\u{feff}{\"type\":\"session_meta\",\"payload\":{\"model_provider\":\"openai\"}}\r\n");
    let unknown = h.write("sessions/rollout-unknown.jsonl", "{}\n");
    let result = crate::repair::sync_history_from_home(&h.root, "cpa-gui", true, |_| {}).unwrap();
    assert_eq!(result.checked_files, 2);
    assert_eq!(result.unresolved_files, vec![unknown.to_string_lossy().to_string()]);
    let content = fs::read_to_string(path).unwrap();
    assert!(content.starts_with('\u{feff}') && content.ends_with("\r\n") && content.contains("cpa-gui"));
}

#[test]
fn deep_sync_finds_file_only_residue_and_rechecks_published_files_and_index() {
    let h = TestCodexHome::new("sync-residue");
    let stale = concat!(
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-1\",\"model_provider\":\"cpa-gui\"}}\n",
        "{\"type\":\"event_msg\",\"payload\":{\"type\":\"thread_settings_applied\",\"thread_settings\":{\"model_provider_id\":null}}}\n"
    );
    let path = h.write("archived_sessions/rollout-old.jsonl", stale);
    h.seed_threads_db(&path);
    h.exec("state_5.sqlite", "UPDATE threads SET model_provider='cpa-gui'");
    assert_eq!(crate::repair::provider_mismatch_count(&h.root, "cpa-gui", &HashSet::new()).unwrap(), 0);
    let result = crate::repair::sync_history_from_home(&h.root, "cpa-gui", true, |progress| {
        if progress.phase == "verifying" && progress.processed == 0 {
            assert!(fs::read_to_string(&path).unwrap().contains("\"model_provider_id\":\"cpa-gui\""));
            fs::write(&path, stale).unwrap();
            h.exec("state_5.sqlite", "UPDATE threads SET model_provider='openai'");
        }
    }).unwrap();
    assert_eq!(result.unresolved_files, vec![path.to_string_lossy().to_string()]);
    assert_eq!(result.mismatched_rows, Some(1));
    let retry = crate::repair::sync_history_from_home(&h.root, "cpa-gui", true, |_| {}).unwrap();
    assert!(retry.unresolved_files.is_empty());
    assert_eq!(retry.mismatched_rows, Some(0));
}

#[test]
fn repair_backup_wal_vacuum_rotation_and_lock_detection() {
    let h = TestCodexHome::new("repair-wal-vacuum");
    let db = h.exec(
        "state_5.sqlite",
        "PRAGMA journal_mode=WAL; CREATE TABLE threads (id TEXT PRIMARY KEY, model_provider TEXT); INSERT INTO threads VALUES ('thread-1', 'openai');",
    );
    // Keep a WAL writer connection open so `-wal`/`-shm` are active while backing up.
    let live_conn = Connection::open(&db).unwrap();
    live_conn.execute("INSERT INTO threads VALUES ('thread-2', 'legacy')", []).unwrap();
    h.write(".codex-global-state.json", b"{}");
    let backup = create_repair_backup(
        &h.root,
        std::slice::from_ref(&db),
        &[],
        &[],
        &HashSet::new(),
        &HashSet::new(),
        "provider-repair",
        "cpa-gui",
        |_| {},
    )
    .unwrap();
    let backed_db = backup.dir.join("databases/state_5.sqlite");
    assert!(backed_db.is_file());
    assert!(!backup.dir.join("databases/state_5.sqlite-wal").exists());
    assert!(!backup.dir.join("databases/state_5.sqlite-shm").exists());
    // Self-contained VACUUM INTO snapshot includes the live WAL transaction.
    let backed_conn = Connection::open(&backed_db).unwrap();
    let count: i64 = backed_conn.query_row("SELECT COUNT(*) FROM threads", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 2);
    assert!(backup.dir.join(".codex-global-state.json").is_file());
    drop(live_conn);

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

#[test]
fn provider_repair_zstd_rollout_and_exact_projection_remapping() {
    let h = TestCodexHome::new("repair-zstd-proj");
    let tid = "019f480d-bbc6-7b62-8a46-99597db8a001";
    let line0 = format!(
        "{{\"timestamp\":\"2026-10-20T00:00:00Z\",\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{{\"id\":\"{tid}\",\"cwd\":\"/work/repo\",\"model_provider\":\"cliproxyapi\"}}}}\n"
    );
    let line1 = format!(
        "{{\"timestamp\":\"2026-10-20T00:00:01Z\",\"ordinal\":1,\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_started\",\"turn_id\":\"turn-1\"}}}}\n"
    );
    let line2 = format!(
        "{{\"timestamp\":\"2026-10-20T00:00:02Z\",\"ordinal\":2,\"type\":\"event_msg\",\"payload\":{{\"type\":\"thread_settings_applied\",\"thread_id\":\"{tid}\",\"thread_settings\":{{\"model\":\"gpt-5.4\",\"model_provider_id\":\"cliproxyapi\"}}}}}}\n"
    );
    let line3 = format!(
        "{{\"timestamp\":\"2026-10-20T00:00:03Z\",\"ordinal\":3,\"type\":\"event_msg\",\"payload\":{{\"type\":\"task_complete\",\"turn_id\":\"turn-1\"}}}}\n"
    );
    let orig_plain = format!("{line0}{line1}{line2}{line3}");
    let turn_start = line0.len() as i64;
    let turn_end = (line0.len() + line1.len() + line2.len()) as i64;
    let orig_total = orig_plain.len() as i64;

    let compressed = encode_rollout_bytes(orig_plain.as_bytes(), true, "test").unwrap();
    let rel_zst = format!("sessions/2026/10/20/rollout-2026-10-20T00-00-00-{tid}.jsonl.zst");
    let zst_path = h.write(&rel_zst, &compressed);
    let stored_jsonl_path = zst_path.to_string_lossy().trim_end_matches(".zst").to_string();

    h.exec(
        "state_5.sqlite",
        "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT, cwd TEXT, model_provider TEXT, archived INTEGER, has_user_event INTEGER, first_user_message TEXT, updated_at_ms INTEGER);",
    );
    h.exec_params(
        "state_5.sqlite",
        "INSERT INTO threads VALUES (?1, ?2, 'Test', '/work/repo', 'cliproxyapi', 0, 0, 'Hi', 1000)",
        (tid, stored_jsonl_path.as_str()),
    );
    h.exec(
        "thread_history_1.sqlite",
        "CREATE TABLE thread_history_projection_state (thread_id TEXT PRIMARY KEY, next_rollout_byte_offset INTEGER NOT NULL, next_rollout_ordinal INTEGER NOT NULL);\n\
         CREATE TABLE thread_turns (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, status TEXT NOT NULL, rollout_byte_offset INTEGER, rollout_end_ordinal INTEGER, rollout_end_byte_offset INTEGER, PRIMARY KEY (thread_id, turn_id));\n\
         CREATE TABLE thread_items (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, item_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, item_json TEXT NOT NULL, PRIMARY KEY (thread_id, turn_id, item_id));\n\
         CREATE TABLE thread_realtime_items (thread_id TEXT NOT NULL, item_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, item_json TEXT NOT NULL, PRIMARY KEY (thread_id, item_id));",
    );
    h.exec_params(
        "thread_history_1.sqlite",
        "INSERT INTO thread_history_projection_state VALUES (?1, ?2, 4)",
        (tid, orig_total),
    );
    h.exec_params(
        "thread_history_1.sqlite",
        "INSERT INTO thread_turns VALUES (?1, 'turn-1', 1, 'completed', ?2, 3, ?3)",
        (tid, turn_start, turn_end),
    );

    let res = repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!(res.changed_rollout_files, 1);
    assert!(res.warnings.is_empty(), "unexpected warnings: {:?}", res.warnings);

    // Verify zstd rollout decompresses cleanly and shrunk by 8 bytes (2 * ("cliproxyapi" - "cpa-gui")).
    let raw_after = fs::read(&zst_path).unwrap();
    assert!(raw_after.starts_with(&crate::rollout::ZSTD_MAGIC));
    let (plain_after, was_zst) = crate::rollout::decode_rollout_bytes(&raw_after, true, "verify").unwrap();
    assert!(was_zst);
    let text_after = String::from_utf8(plain_after).unwrap();
    assert!(!text_after.contains("cliproxyapi"));
    assert_eq!(text_after.matches("cpa-gui").count(), 2);

    let new_lines: Vec<&str> = text_after.split_inclusive('\n').collect();
    let expected_start = new_lines[0].len() as i64;
    let expected_end = (new_lines[0].len() + new_lines[1].len() + new_lines[2].len()) as i64;
    let expected_total = text_after.len() as i64;
    assert_eq!(expected_total, orig_total - 8);

    let cursor: i64 = h.query(
        "thread_history_1.sqlite",
        "SELECT next_rollout_byte_offset FROM thread_history_projection_state WHERE thread_id = ?1",
        [tid],
        |r| r.get(0),
    );
    let turn_offsets: (i64, i64) = h.query(
        "thread_history_1.sqlite",
        "SELECT rollout_byte_offset, rollout_end_byte_offset FROM thread_turns WHERE thread_id = ?1 AND turn_id = 'turn-1'",
        [tid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    );
    assert_eq!(cursor, expected_total);
    assert_eq!(turn_offsets, (expected_start, expected_end));

    let backup_dir = PathBuf::from(res.backup_path.expect("backup created"));
    let hist_backup_path = backup_dir.join("thread-history-rows.json");
    assert!(hist_backup_path.is_file());
    let hist_backup: Value = serde_json::from_str(&fs::read_to_string(&hist_backup_path).unwrap()).unwrap();
    assert_eq!(hist_backup[0]["mode"], json!("offset"));
    assert!(hist_backup[0]["tables"].get("thread_items").is_none());
    assert!(backup_dir.join("databases/state_5.sqlite").is_file());

    // Second run is a clean no-op.
    let res2 = repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!((res2.changed_rollout_files, res2.sqlite_rows_updated, res2.backup_path), (0, 0, None));
}

#[test]
fn provider_repair_heals_shrunk_projection_and_protects_history_base_ancestors() {
    let h = TestCodexHome::new("repair-shrunk-ancestor");
    let shrunk_id = "019f480d-bbc6-7b62-8a46-99597db8b001";
    let logical_id = "019f480d-bbc6-7b62-8a46-99597db8b002";
    let physical_id = "019f480d-bbc6-7b62-8a46-99597db8b003";

    // 1. Pre-existing shrunk rollout (already on cpa-gui, but projection cursor > file len).
    let shrunk_plain = format!(
        "{{\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{{\"id\":\"{shrunk_id}\",\"model_provider\":\"cpa-gui\"}}}}\n"
    );
    h.write(
        &format!("sessions/rollout-2026-10-20T00-00-00-{shrunk_id}.jsonl.zst"),
        encode_rollout_bytes(shrunk_plain.as_bytes(), true, "test").unwrap(),
    );

    // 2. Reverted thread: ancestor + head referencing ancestor via history_base.thread_id.
    let anc_plain = format!(
        "{{\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{{\"id\":\"{logical_id}\",\"model_provider\":\"cliproxyapi\"}}}}\n"
    );
    let anc_bytes = encode_rollout_bytes(anc_plain.as_bytes(), true, "test").unwrap();
    let anc_path = h.write(
        &format!("sessions/rollout-2026-10-20T00-00-01-{logical_id}.jsonl.zst"),
        &anc_bytes,
    );
    let head_plain = format!(
        "{{\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{{\"id\":\"{logical_id}\",\"model_provider\":\"cliproxyapi\",\"history_base\":{{\"thread_id\":\"{logical_id}\",\"end_ordinal_exclusive\":1,\"end_byte_offset\":{}}}}}}}\n",
        anc_plain.len()
    );
    let head_path = h.write(
        &format!("sessions/rollout-2026-10-20T00-00-02-{logical_id}_{physical_id}.jsonl.zst"),
        encode_rollout_bytes(head_plain.as_bytes(), true, "test").unwrap(),
    );

    h.exec(
        "thread_history_1.sqlite",
        "CREATE TABLE thread_history_projection_state (thread_id TEXT PRIMARY KEY, next_rollout_byte_offset INTEGER NOT NULL, next_rollout_ordinal INTEGER NOT NULL);\n\
         CREATE TABLE thread_turns (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, status TEXT NOT NULL, rollout_byte_offset INTEGER, rollout_end_ordinal INTEGER, rollout_end_byte_offset INTEGER, PRIMARY KEY (thread_id, turn_id));\n\
         CREATE TABLE thread_items (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, item_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, item_json TEXT NOT NULL, PRIMARY KEY (thread_id, turn_id, item_id));\n\
         CREATE TABLE thread_realtime_items (thread_id TEXT NOT NULL, item_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, item_json TEXT NOT NULL, PRIMARY KEY (thread_id, item_id));",
    );
    h.exec_params(
        "thread_history_1.sqlite",
        "INSERT INTO thread_history_projection_state VALUES (?1, ?2, 1)",
        (shrunk_id, (shrunk_plain.len() + 50) as i64),
    );
    h.exec_params(
        "thread_history_1.sqlite",
        "INSERT INTO thread_items VALUES (?1, 't1', 'i1', 0, '{}')",
        [shrunk_id],
    );
    h.exec_params(
        "thread_history_1.sqlite",
        "INSERT INTO thread_history_projection_state VALUES (?1, ?2, 1)",
        (physical_id, head_plain.len() as i64),
    );

    let res = repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!(res.unresolved_files.len(), 1);
    // Only the head rollout is rewritten; ancestor is strictly preserved untouched!
    assert_eq!(res.changed_rollout_files, 1);
    assert_eq!(fs::read(&anc_path).unwrap(), anc_bytes);

    let (head_after, _) = crate::rollout::decode_rollout_bytes(&fs::read(&head_path).unwrap(), true, "verify").unwrap();
    let head_text = String::from_utf8(head_after).unwrap();
    assert!(head_text.contains("\"model_provider\":\"cpa-gui\""));

    // Pre-existing shrunk projection rows were cleared so Codex cleanly re-projects.
    assert_eq!(
        h.query::<i64>(
            "thread_history_1.sqlite",
            "SELECT COUNT(*) FROM thread_history_projection_state WHERE thread_id = ?1",
            [shrunk_id],
            |r| r.get(0),
        ),
        0
    );
    assert_eq!(
        h.query::<i64>(
            "thread_history_1.sqlite",
            "SELECT COUNT(*) FROM thread_items WHERE thread_id = ?1",
            [shrunk_id],
            |r| r.get(0),
        ),
        0
    );
    // Physical head projection offset was updated to match rewritten head byte length.
    assert_eq!(
        h.query::<i64>(
            "thread_history_1.sqlite",
            "SELECT next_rollout_byte_offset FROM thread_history_projection_state WHERE thread_id = ?1",
            [physical_id],
            |r| r.get(0),
        ),
        head_text.len() as i64
    );
}

#[test]
fn provider_repair_restores_explicit_local_projects_across_switches() {
    let h = TestCodexHome::new("repair-projects");
    let local = json!({"projectKind":"local", "projectId":"legacy"});
    h.write(".codex-global-state.json", json!({
        "app-server-project-id-by-legacy-project-id-by-host": {
            (format!("local:{}", h.root.display())): {"legacy":"new", "deleted":"gone"},
            "local:other": {"legacy":"other"}
        },
        "thread-project-assignments": {
            "root":local, "keep":local, "free":local,
            "remote":{"projectKind":"remote", "projectId":"legacy"},
            "deleted":{"projectKind":"local", "projectId":"deleted"}
        },
        "projectless-thread-ids":["free"]
    }).to_string());
    h.exec("state_5.sqlite", "CREATE TABLE projects(id TEXT PRIMARY KEY);
        INSERT INTO projects VALUES ('new'), ('other');
        CREATE TABLE threads(id TEXT PRIMARY KEY, model_provider TEXT DEFAULT 'cpa-gui', project_id TEXT);
        INSERT INTO threads(id,project_id) VALUES ('root',NULL), ('keep','other'), ('free',NULL), ('remote',NULL), ('deleted',NULL);");
    h.exec("sqlite/codex.db", "CREATE TABLE local_thread_catalog(host_id TEXT, thread_id TEXT, model_provider TEXT, project_id TEXT);
        INSERT INTO local_thread_catalog VALUES ('local','root','cpa-gui',NULL), ('ssh:box','root','openai',NULL), ('local','keep','cpa-gui','other');");
    for provider in ["cpa-gui", "openai", "cpa-gui"] {
        repair_codex_session_metadata_from_home(&h.root, provider, |_| {}).unwrap();
        for (db, table, id) in [("state_5.sqlite", "threads", "id"), ("sqlite/codex.db", "local_thread_catalog", "thread_id")] {
            let sql = format!("SELECT COUNT(*) FROM {table} WHERE project_id IS NOT NULL");
            assert_eq!(h.query::<i64>(db, &sql, [], |r| r.get(0)), 2);
            let sql = format!("SELECT COUNT(*) FROM {table} WHERE model_provider=?1 AND (({id}='root' AND project_id='new') OR ({id}='keep' AND project_id='other'))");
            assert_eq!(h.query::<i64>(db, &sql, [provider], |r| r.get(0)), 2);
        }
    }
}

#[test]
fn provider_repair_merges_shared_local_and_remote_projects_only_into_api_sidebar() {
    let h = TestCodexHome::new("sidebar-sync");
    let db = ".codex-global-state.sqlite";
    let api = "electron-owner-atoms:signed-out";
    let oauth = "electron-owner-atoms:other";
    let key = "unified-sidebar-project-order-v1";
    h.exec(db, "CREATE TABLE settings(scope TEXT, key TEXT, value TEXT, PRIMARY KEY(scope,key));");
    for (scope, name, value) in [
        ("global", "project-order", json!(["remote","recent","gone","pin","existing"])),
        ("global", "local-projects", json!({"recent":{},"existing":{},"pin":{}})),
        ("global", "pinned-project-ids", json!(["pin"])),
        ("global", "remote-projects", json!([{"id":"remote","hostId":"ssh:box"}])),
        ("global", "thread-project-assignments", json!({"one":{"projectId":"remote"},"two":{"projectId":"recent"}})),
        (api, key, json!(["custom","codex:project:existing"])),
        (api, "sidebar-project-expanded-v1-codex:recent", json!(false)),
        (oauth, key, json!(["private"])),
    ] {
        h.exec_params(db, "INSERT INTO settings VALUES (?1,?2,?3)", (scope, name, value.to_string()));
    }
    let get = |scope: &str, name: &str| h.query::<String>(db,
        "SELECT value FROM settings WHERE scope=?1 AND key=?2", [scope, name], |r| r.get(0));
    let repair = |provider| repair_codex_session_metadata_from_home(&h.root, provider, |_| {}).unwrap();
    repair("openai");
    let original = get(api, key);
    assert_eq!(original, json!(["custom","codex:project:existing"]).to_string());
    let result = repair("cpa-gui");
    let backup = PathBuf::from(result.backup_path.unwrap()).join("databases").join(db);
    let saved = Connection::open_with_flags(backup, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(saved.query_row("SELECT value FROM settings WHERE scope=?1 AND key=?2", [api, key], |r| r.get::<_, String>(0)).unwrap(), original);
    assert_eq!(get(api, key), json!(["custom","codex:project:remote","codex:project:recent","codex:project:existing"]).to_string());
    assert_eq!(get(api, "sidebar-project-expanded-v1-codex:recent"), "false");
    assert_eq!(get(api, "sidebar-project-expanded-v1-codex:remote"), "true");
    assert_eq!(get(oauth, key), json!(["private"]).to_string());
    assert!(repair("cpa-gui").backup_path.is_none());
}

#[test]
fn provider_repair_prefers_live_global_settings_over_stale_json() {
    let h = TestCodexHome::new("sqlite-projects");
    let db = ".codex-global-state.sqlite";
    let mapping = json!({(format!("local:{}", h.root.display())): {"a":"current", "b":"old"}});
    let local = json!({"projectKind":"local", "projectId":"a"});
    let stale = json!({
        "app-server-project-id-by-legacy-project-id-by-host": mapping,
        "thread-project-assignments": {"removed": local},
        "projectless-thread-ids": ["recent"]
    }).to_string();
    h.write(".codex-global-state.json", &stale);
    h.exec(db, "CREATE TABLE settings(scope TEXT, key TEXT, value TEXT, PRIMARY KEY(scope,key));");
    for (key, value) in [
        ("app-server-project-id-by-legacy-project-id-by-host", mapping),
        ("thread-project-assignments", json!({"recent":local, "free":local})),
        ("projectless-thread-ids", json!(["free"])),
    ] {
        h.exec_params(db, "INSERT INTO settings VALUES ('global',?1,?2)", (key, value.to_string()));
    }
    h.exec_params(db, "INSERT INTO settings VALUES ('owner','thread-project-assignments',?1)",
        [json!({"recent":{"projectKind":"local","projectId":"b"}}).to_string()]);
    h.exec("state_5.sqlite", "CREATE TABLE projects(id TEXT PRIMARY KEY);
        INSERT INTO projects VALUES ('current'), ('old');
        CREATE TABLE threads(id TEXT PRIMARY KEY, model_provider TEXT DEFAULT 'openai', project_id TEXT);
        INSERT INTO threads(id) VALUES ('recent'), ('free'), ('removed');");
    h.exec("sqlite/codex.db", "CREATE TABLE local_thread_catalog(host_id TEXT, thread_id TEXT, model_provider TEXT, project_id TEXT);
        INSERT INTO local_thread_catalog VALUES ('local','recent','openai',NULL);");
    for provider in ["cpa-gui", "openai"] {
        repair_codex_session_metadata_from_home(&h.root, provider, |_| {}).unwrap();
        assert_eq!(h.query::<String>("state_5.sqlite", "SELECT group_concat(id || ':' || project_id) FROM threads", [], |r| r.get(0)), "recent:current");
        assert_eq!(h.query::<String>("sqlite/codex.db", "SELECT project_id FROM local_thread_catalog WHERE model_provider=?1", [provider], |r| r.get(0)), "current");
        assert_eq!(fs::read_to_string(h.path(".codex-global-state.json")).unwrap(), stale);
    }
}

#[test]
fn provider_repair_reconciles_threads_subagents_catalog_and_global_state() {
    let h = TestCodexHome::new("repair-full-reconcile");
    // UTF-8 BOM in global state + extended projectless keys + Windows verbatim paths + project IDs.
    let global_state = concat!(
        "\u{feff}{",
        "\"projectless-thread-ids\":[\"projless-1\"],",
        "\"electron-owner-value:projectless-thread-ids:acct1\":[\"projless-2\"],",
        "\"thread-projectless-output-directories\":{\"projless-3\":\"/tmp/out\"},",
        "\"electron-saved-workspace-roots\":[\"\\\\\\\\?\\\\C:\\\\Users\\\\dev\\\\repo\\\\\",\"C:\\\\Users\\\\dev\\\\repo\"],",
        "\"active-workspace-roots\":\"\\\\\\\\?\\\\C:\\\\Users\\\\dev\\\\repo\\\\\",",
        "\"project-order\":[\"proj-CaseSensitive-ID\",\"\\\\\\\\?\\\\C:\\\\Users\\\\dev\\\\repo\\\\\"],",
        "\"electron-workspace-root-labels\":{\"\\\\\\\\?\\\\C:\\\\Users\\\\dev\\\\repo\\\\\":\"My Repo\"},",
        "\"open-in-target-preferences\":{\"perPath\":{\"\\\\\\\\?\\\\C:\\\\Users\\\\dev\\\\repo\\\\\":\"vscode\"}}",
        "}"
    );
    h.write(".codex-global-state.json", global_state);

    let root_rollout = h.write(
        "sessions/rollout-root.jsonl",
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"root-1\",\"cwd\":\"\\\\\\\\?\\\\C:\\\\Users\\\\dev\\\\repo\\\\\",\"model_provider\":\"openai\"}}\n",
    );
    h.write(
        "sessions/rollout-projless2.jsonl",
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"projless-2\",\"cwd\":\"C:\\\\new\",\"model_provider\":\"cpa-gui\"}}\n",
    );
    h.write(
        "sessions/rollout-subagent.jsonl",
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sub-1\",\"source\":{\"subagent\":\"review\"},\"model_provider\":\"openai\"}}\n",
    );

    h.exec(
        "state_6.sqlite",
        "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, created_at INTEGER, updated_at INTEGER, source TEXT, model_provider TEXT, cwd TEXT, title TEXT, archived INTEGER, has_user_event INTEGER, first_user_message TEXT, thread_source TEXT, preview TEXT, recency_at INTEGER);\n\
         CREATE TABLE thread_spawn_edges (parent_thread_id TEXT, child_thread_id TEXT);\n\
         INSERT INTO thread_spawn_edges VALUES ('root-1', 'child-edge-1');",
    );
    h.exec_params(
        "state_6.sqlite",
        "INSERT INTO threads VALUES ('root-1', ?1, 100, 200, 'vscode', 'openai', '\\\\?\\C:\\Users\\dev\\repo\\', '', 0, 0, 'Fix sync bug', '', '', 180)",
        [root_rollout.to_string_lossy().as_ref()],
    );
    h.exec(
        "state_6.sqlite",
        "INSERT INTO threads VALUES ('projless-2', '', 100, 150, 'vscode', 'cpa-gui', 'C:\\keep', 'Keep', 0, 1, 'Hi', 'user', 'Hi', 150);\n\
         INSERT INTO threads VALUES ('exec-batch-1', '', 100, 155, 'exec', 'openai', 'C:\\Users\\dev\\repo', 'Batch', 0, 1, 'Run', 'user', 'Run', 155);\n\
         INSERT INTO threads VALUES ('archived-1', '', 100, 156, 'vscode', 'openai', 'C:\\Users\\dev\\repo', 'Old', 1, 1, 'Old', 'user', 'Old', 156);\n\
         INSERT INTO threads VALUES ('sub-1', '', 100, 160, '{\"subagent\":\"review\"}', 'openai', 'C:\\Users\\dev\\repo', 'Review', 0, 0, 'Sub', 'subagent', '', 160);\n\
         INSERT INTO threads VALUES ('child-edge-1', '', 100, 170, 'cli', 'openai', 'C:\\Users\\dev\\repo', 'Spawned', 0, 0, 'Child', '', '', 170);",
    );

    // Catalog-only database (no `inbox_items` table!) to verify catalog discovery + full reconciliation.
    h.exec(
        "sqlite/codex.db",
        "CREATE TABLE local_thread_catalog_hosts (host_id TEXT PRIMARY KEY, host_kind TEXT NOT NULL);\n\
         CREATE TABLE local_thread_catalog_metadata (id INTEGER PRIMARY KEY, catalog_revision INTEGER NOT NULL);\n\
         CREATE TABLE local_thread_catalog_sync_state (host_id TEXT PRIMARY KEY, watermark_updated_at REAL, initial_build_complete INTEGER, observation_sequence INTEGER, last_full_reconciled_at INTEGER);\n\
         CREATE TABLE local_thread_catalog (host_id TEXT, thread_id TEXT, display_title TEXT, source_created_at REAL, source_updated_at REAL, cwd TEXT, source_kind TEXT, source_detail TEXT, model_provider TEXT, git_branch TEXT, observation_sequence INTEGER, missing_candidate INTEGER, thread_source TEXT, source_recency_at REAL, pending_observed_title INTEGER, project_id TEXT, PRIMARY KEY (host_id, thread_id));\n\
         INSERT INTO local_thread_catalog_hosts VALUES ('local', 'local'), ('ssh:box', 'ssh');\n\
         INSERT INTO local_thread_catalog_metadata VALUES (1, 5);\n\
         INSERT INTO local_thread_catalog_sync_state VALUES ('local', 50.0, 0, 1, 0);\n\
         INSERT INTO local_thread_catalog VALUES ('local', 'sub-1', 'Review', 100, 160, 'C:\\Users\\dev\\repo', 'subagent', '', 'openai', NULL, 1, 0, 'subagent', 160, 0, NULL);\n\
         INSERT INTO local_thread_catalog VALUES ('local', 'projless-2', 'Keep', 100, 150, '\\\\?\\C:\\Users\\dev\\repo\\', 'vscode', 'vscode', 'openai', NULL, 2, 1, 'user', 150, 0, NULL);\n\
         INSERT INTO local_thread_catalog VALUES ('ssh:box', 'remote-1', 'Remote', 100, 150, '/srv', 'cli', 'cli', 'openai', NULL, 3, 0, 'user', 150, 0, NULL);",
    );

    let res = repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    // Only root-1 rollout changed (sub-1 subagent rollout untouched).
    assert_eq!(res.changed_rollout_files, 1);

    // Root thread fully repaired; backslashes preserved on Windows path.
    let root_row: (String, i64, String, String, String) = h.query(
        "state_6.sqlite",
        "SELECT model_provider, has_user_event, thread_source, preview, cwd FROM threads WHERE id = 'root-1'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    );
    assert_eq!(
        root_row,
        (
            "cpa-gui".into(),
            1,
            "user".into(),
            "Fix sync bug".into(),
            r"C:\Users\dev\repo".into()
        )
    );

    // Extended owner-scoped projectless thread kept its original cwd.
    let projless_cwd: String = h.query(
        "state_6.sqlite",
        "SELECT cwd FROM threads WHERE id = 'projless-2'",
        [],
        |r| r.get(0),
    );
    assert_eq!(projless_cwd, r"C:\keep");

    // Non-root threads excluded from repair.
    let sub_mp: String = h.query("state_6.sqlite", "SELECT model_provider FROM threads WHERE id = 'sub-1'", [], |r| r.get(0));
    let child_mp: String = h.query("state_6.sqlite", "SELECT model_provider FROM threads WHERE id = 'child-edge-1'", [], |r| r.get(0));
    assert_eq!((sub_mp.as_str(), child_mp.as_str()), ("openai", "openai"));

    // Catalog reconciled: sub-1 removed, projless-2 updated + missing_candidate cleared + cwd normalized,
    // root-1 backfilled, headless exec & archived threads NOT backfilled into active catalog,
    // ssh:box untouched, revision incremented, sync_state updated.
    for excluded in ["sub-1", "exec-batch-1", "archived-1"] {
        assert!(
            h.query_opt::<String>(
                "sqlite/codex.db",
                "SELECT thread_id FROM local_thread_catalog WHERE host_id = 'local' AND thread_id = ?1",
                [excluded],
                |r| r.get(0),
            )
            .is_none(),
            "thread {excluded} should not appear in local_thread_catalog"
        );
    }
    let projless_cat: (String, i64, String) = h.query(
        "sqlite/codex.db",
        "SELECT model_provider, missing_candidate, cwd FROM local_thread_catalog WHERE host_id = 'local' AND thread_id = 'projless-2'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    );
    assert_eq!(projless_cat, ("cpa-gui".into(), 0, r"C:\Users\dev\repo".into()));
    let backfilled: (String, String, f64) = h.query(
        "sqlite/codex.db",
        "SELECT display_title, model_provider, source_recency_at FROM local_thread_catalog WHERE host_id = 'local' AND thread_id = 'root-1'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    );
    assert_eq!(backfilled, ("Fix sync bug".into(), "cpa-gui".into(), 180.0));
    let remote_mp: String = h.query(
        "sqlite/codex.db",
        "SELECT model_provider FROM local_thread_catalog WHERE host_id = 'ssh:box' AND thread_id = 'remote-1'",
        [],
        |r| r.get(0),
    );
    assert_eq!(remote_mp, "openai");
    let revision: i64 = h.query(
        "sqlite/codex.db",
        "SELECT catalog_revision FROM local_thread_catalog_metadata WHERE id = 1",
        [],
        |r| r.get(0),
    );
    assert!(revision > 5);
    let sync_complete: i64 = h.query(
        "sqlite/codex.db",
        "SELECT initial_build_complete FROM local_thread_catalog_sync_state WHERE host_id = 'local'",
        [],
        |r| r.get(0),
    );
    assert_eq!(sync_complete, 1);

    // Global state workspace paths normalized without altering project ID casing.
    let gs_after: Value = serde_json::from_str(&fs::read_to_string(h.path(".codex-global-state.json")).unwrap()).unwrap();
    assert_eq!(gs_after["electron-saved-workspace-roots"], json!([r"C:\Users\dev\repo"]));
    assert_eq!(gs_after["active-workspace-roots"], json!(r"C:\Users\dev\repo"));
    assert_eq!(gs_after["project-order"], json!(["proj-CaseSensitive-ID", r"C:\Users\dev\repo"]));
    assert_eq!(gs_after["electron-workspace-root-labels"][r"C:\Users\dev\repo"], json!("My Repo"));
    assert_eq!(gs_after["open-in-target-preferences"]["perPath"][r"C:\Users\dev\repo"], json!("vscode"));
}

#[test]
fn provider_repair_keeps_attached_user_chats_out_of_root_catalog() {
    let h = TestCodexHome::new("repair-attached-user-chats");
    let rollout = h.write(
        "sessions/rollout-attached.jsonl",
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"side-chat\",\"source\":\"vscode\",\"thread_source\":\"user\",\"model_provider\":\"openai\",\"attached_thread\":true,\"forked_from_id\":\"root-chat\"}}\n{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"Keep side chat contents\"}}\n",
    );
    h.exec(
        "state_5.sqlite",
        "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT, source TEXT, thread_source TEXT, model_provider TEXT, attached_thread_parent_id TEXT);\n\
         INSERT INTO threads VALUES ('root-chat', 'Root', 'vscode', 'user', 'cpa-gui', NULL), ('empty-parent', 'Root with empty parent', 'vscode', 'user', 'cpa-gui', ''), ('side-chat', 'Side', 'vscode', 'user', 'openai', 'root-chat');",
    );
    // Older databases can still carry an explicit user row without attachment metadata.
    h.exec(
        "sqlite/state_5.sqlite",
        "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT, source TEXT, thread_source TEXT, model_provider TEXT);\n\
         INSERT INTO threads VALUES ('side-chat', 'Side', 'vscode', 'user', 'openai');",
    );
    h.exec(
        "sqlite/codex.db",
        "CREATE TABLE local_thread_catalog_hosts (host_id TEXT PRIMARY KEY, host_kind TEXT NOT NULL);\n\
         INSERT INTO local_thread_catalog_hosts VALUES ('local', 'local'), ('ssh:box', 'ssh');\n\
         CREATE TABLE local_thread_catalog_metadata (id INTEGER PRIMARY KEY, catalog_revision INTEGER NOT NULL);\n\
         INSERT INTO local_thread_catalog_metadata VALUES (1, 10);\n\
         CREATE TABLE local_thread_catalog (host_id TEXT, thread_id TEXT, display_title TEXT, source_created_at REAL, source_updated_at REAL, cwd TEXT, source_kind TEXT, model_provider TEXT, observation_sequence INTEGER, thread_source TEXT, PRIMARY KEY (host_id, thread_id));\n\
         INSERT INTO local_thread_catalog VALUES ('ssh:box', 'side-chat', 'Remote', 1, 2, '/srv', 'vscode', 'openai', 1, 'user');",
    );

    let message_before = fs::read_to_string(&rollout).unwrap().lines().nth(1).unwrap().to_string();
    repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!(h.query::<i64>("sqlite/codex.db", "SELECT COUNT(*) FROM local_thread_catalog WHERE host_id = 'local' AND thread_id = 'side-chat'", [], |r| r.get(0)), 0, "attached user chat must not be backfilled as a root chat");
    assert_eq!(h.query::<i64>("sqlite/codex.db", "SELECT COUNT(*) FROM local_thread_catalog WHERE host_id = 'local' AND thread_id = 'root-chat'", [], |r| r.get(0)), 1);
    assert_eq!(h.query::<i64>("sqlite/codex.db", "SELECT COUNT(*) FROM local_thread_catalog WHERE host_id = 'local' AND thread_id = 'empty-parent'", [], |r| r.get(0)), 1);
    for db in ["state_5.sqlite", "sqlite/state_5.sqlite"] {
        assert_eq!(h.query::<String>(db, "SELECT model_provider FROM threads WHERE id = 'side-chat'", [], |r| r.get(0)), "cpa-gui");
    }

    // Heal entries created by an earlier synchronization, without deleting the chat itself.
    let revision_before: i64 = h.query("sqlite/codex.db", "SELECT catalog_revision FROM local_thread_catalog_metadata", [], |r| r.get(0));
    // No root candidates remain: cleanup alone must still invalidate the catalog cache.
    h.exec("state_5.sqlite", "DELETE FROM threads WHERE id IN ('root-chat', 'empty-parent');");
    h.exec("sqlite/codex.db", "INSERT INTO local_thread_catalog VALUES ('local', 'side-chat', 'Side', 1, 2, '/tmp', 'vscode', 'cpa-gui', 2, 'user');");
    repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    assert_eq!(h.query::<i64>("sqlite/codex.db", "SELECT COUNT(*) FROM local_thread_catalog WHERE host_id = 'local' AND thread_id = 'side-chat'", [], |r| r.get(0)), 0, "previously backfilled side chat must be removed from the local root catalog");
    assert_eq!(h.query::<String>("state_5.sqlite", "SELECT attached_thread_parent_id FROM threads WHERE id = 'side-chat'", [], |r| r.get(0)), "root-chat");
    assert_eq!(h.query::<String>("sqlite/codex.db", "SELECT model_provider FROM local_thread_catalog WHERE host_id = 'ssh:box' AND thread_id = 'side-chat'", [], |r| r.get(0)), "openai");
    assert!(h.query::<i64>("sqlite/codex.db", "SELECT catalog_revision FROM local_thread_catalog_metadata", [], |r| r.get(0)) > revision_before);
    let rollout_after = fs::read_to_string(rollout).unwrap();
    let meta: Value = serde_json::from_str(rollout_after.lines().next().unwrap()).unwrap();
    assert_eq!(meta["payload"]["model_provider"], "cpa-gui");
    assert_eq!(meta["payload"]["attached_thread"], true);
    assert_eq!(meta["payload"]["forked_from_id"], "root-chat");
    assert_eq!(rollout_after.lines().nth(1).unwrap(), message_before);
}

#[test]
fn provider_repair_tolerates_bom_utf16_malformed_projects_corrupt_db_non_utf8_and_writer_lock() {
    // 1. UTF-8 BOM + malformed [projects.*] section in config.toml.
    let h_cfg = TestCodexHome::new("config-tolerant");
    h_cfg.write(
        "config.toml",
        "\u{feff}model_provider = \"cpa-gui\"\n[projects.\"C:\\bad\\escape\"]\ntrust_level = \"trusted\"\n",
    );
    assert_eq!(resolve_current_codex_provider(&h_cfg.root).unwrap(), "cpa-gui");

    // 2. UTF-16 LE BOM in config.toml.
    let h_utf16 = TestCodexHome::new("config-utf16");
    let mut utf16_bytes = vec![0xFFu8, 0xFEu8];
    for unit in "model_provider = \"cpa-alt\"\n".encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    h_utf16.write("config.toml", &utf16_bytes);
    assert_eq!(resolve_current_codex_provider(&h_utf16.root).unwrap(), "cpa-alt");

    // 3. Corrupt SQLite DB, binary non-UTF-8 rollout, malformed global state, and active writer lock.
    let h = TestCodexHome::new("repair-resilience");
    h.write(".codex-global-state.json", "{ broken json");
    h.write("sqlite/corrupt.db", b"definitely not a sqlite database");
    h.write("sessions/rollout-binary.jsonl", b"\x80\x81\xfe\xffbinary\n");
    let ok_rollout = h.write(
        "sessions/rollout-ok.jsonl",
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"thread-ok\",\"model_provider\":\"openai\"}}\n",
    );
    let locked_id = "019f480d-bbc6-7b62-8a46-99597db8c001";
    let locked_rollout = h.write(
        &format!("sessions/rollout-2026-{locked_id}.jsonl"),
        &format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{locked_id}\",\"model_provider\":\"openai\"}}}}\n"),
    );
    h.seed_threads_db(&ok_rollout);

    // Hold advisory lock on `thread-writer-locks/{locked_id}.lock`.
    let lock_path = h.write(&format!("thread-writer-locks/{locked_id}.lock"), b"");
    let lock_file = fs::OpenOptions::new().read(true).write(true).open(&lock_path).unwrap();
    lock_file.try_lock().unwrap();

    let res = repair_codex_session_metadata_from_home(&h.root, "cpa-gui", |_| {}).unwrap();
    drop(lock_file);

    assert_eq!(res.changed_rollout_files, 1);
    assert!(fs::read_to_string(&ok_rollout).unwrap().contains("cpa-gui"));
    assert!(fs::read_to_string(&locked_rollout).unwrap().contains("openai"));
    assert_eq!(res.skipped_locked_files, vec![locked_rollout.to_string_lossy().to_string()]);
    assert!(res.warnings.iter().any(|w| w.contains("non-UTF-8")));
    assert!(res.warnings.iter().any(|w| w.contains("global state")));
    assert!(res.warnings.iter().any(|w| w.contains("corrupt.db")));
}

#[test]
fn zstd_rollouts_work_across_list_delete_index_cleanup_and_workspace_normalization() {
    assert_eq!(normalize_workspace_path(r"\\?\C:\Users\dev\repo\").as_deref(), Some(r"C:\Users\dev\repo"));
    assert_eq!(normalize_workspace_path(r"\\?\C:\").as_deref(), Some(r"C:\"));
    assert_eq!(normalize_workspace_path(r"\\?\UNC\srv\share\dir\").as_deref(), Some(r"\\srv\share\dir"));
    assert_eq!(normalize_workspace_path("/home/user/repo").as_deref(), Some("/home/user/repo"));

    let h = TestCodexHome::new("zstd-lifecycle");
    let live_logical = "019f480d-bbc6-7b62-8a46-99597db8d001";
    let live_physical = "019f480d-bbc6-7b62-8a46-99597db8d002";
    let delete_id = "019f480d-bbc6-7b62-8a46-99597db8d003";
    let stale_id = "019f480d-bbc6-7b62-8a46-99597db8d004";

    let live_plain = format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{live_logical}\",\"model_provider\":\"cpa-gui\"}}}}\n");
    h.write(
        &format!("sessions/2026/10/20/rollout-2026-10-20T00-00-00-{live_logical}_{live_physical}.jsonl.zst"),
        encode_rollout_bytes(live_plain.as_bytes(), true, "test").unwrap(),
    );
    let del_zst = h.write(
        &format!("sessions/2026/10/20/rollout-2026-10-20T00-00-01-{delete_id}.jsonl.zst"),
        encode_rollout_bytes(b"{}\n", true, "test").unwrap(),
    );
    let stored_del_path = del_zst.to_string_lossy().trim_end_matches(".zst").to_string();
    h.exec(
        "state_5.sqlite",
        "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT, cwd TEXT, model_provider TEXT, archived INTEGER, updated_at_ms INTEGER);",
    );
    h.exec_params(
        "state_5.sqlite",
        "INSERT INTO threads VALUES (?1, ?2, 'Delete me', '/work', 'cpa-gui', 0, 500)",
        (delete_id, stored_del_path.as_str()),
    );

    h.write(
        "session_index.jsonl",
        format!(
            "{}\n{}\n",
            json!({"id": live_logical, "thread_name": "Reverted live", "updated_at": "2026-10-20T00:00:00Z"}),
            json!({"id": stale_id, "thread_name": "Stale", "updated_at": "2026-10-20T00:00:00Z"}),
        ),
    );

    // Listing discovers unindexed `.jsonl.zst` rollouts.
    let page = list_codex_sessions_from_home(&h.root, 0, 50).unwrap();
    assert_eq!(page.total_count, 2);

    // Index cleanup recognizes `<logical>_<physical>.jsonl.zst` as live and only flags `stale_id`.
    let preview = preview_session_index_cleanup_from_home(&h.root).unwrap();
    assert_eq!(preview.candidates.len(), 1);
    assert_eq!(preview.candidates[0].id, stale_id);

    // Deleting a thread whose `rollout_path` ends in `.jsonl` backs up and removes its `.jsonl.zst` file on disk.
    let del_res = delete_codex_sessions_from_home(&h.root, vec![delete_id.into()], false).unwrap();
    assert_eq!(del_res.deleted_count, 1);
    assert_eq!(del_res.results[0].status, "deleted");
    assert!(!del_zst.exists());
}
