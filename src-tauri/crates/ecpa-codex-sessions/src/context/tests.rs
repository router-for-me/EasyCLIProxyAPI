use super::*;
use crate::tests::TestCodexHome;

fn dyn_id() -> String { TestCodexHome::dyn_id() }

fn with_ord(mut v: Value, ord: Option<i64>) -> Value {
    if let Some(o) = ord { v["ordinal"] = json!(o); }
    v
}
fn j_meta(id: &str, ord: Option<i64>) -> Value { with_ord(json!({"type": "session_meta", "payload": {"id": id}}), ord) }
fn j_start(turn: &str, ord: Option<i64>) -> Value { with_ord(json!({"type": "event_msg", "payload": {"type": "task_started", "turn_id": turn}}), ord) }
fn j_complete(turn: &str, msg: &str, ord: Option<i64>) -> Value {
    with_ord(json!({"type": "event_msg", "payload": {"type": "task_complete", "turn_id": turn, "last_agent_message": msg}}), ord)
}
fn j_msg(role: &str, text: &str, retained: Option<(&str, &str)>, ord: Option<i64>) -> Value {
    let ct = if role == "assistant" { "output_text" } else { "input_text" };
    let mut v = json!({"type": "response_item", "payload": {"type": "message", "role": role, "content": [{"type": ct, "text": text}]}});
    if let Some((turn, id)) = retained {
        v["metadata"] = json!({"retained_source": {"id": {"message_id": id, "role": role, "turn_id": turn}}});
    }
    with_ord(v, ord)
}
fn j_ev_agent(sid: &str, turn: &str, id: &str, text: &str, ord: Option<i64>) -> Value {
    with_ord(json!({"type": "event_msg", "payload": {"type": "item_completed", "thread_id": sid, "turn_id": turn, "item": {"id": id, "type": "AgentMessage", "content": [{"type": "Text", "text": text}]}}}), ord)
}
fn j_ev_user(sid: &str, turn: &str, id: &str, text: &str, ord: Option<i64>) -> Value {
    with_ord(json!({"type": "event_msg", "payload": {"type": "item_completed", "thread_id": sid, "turn_id": turn, "item": {"id": id, "type": "UserMessage", "content": [{"type": "text", "text": text, "text_elements": []}]}}}), ord)
}

fn empty_req(session_id: impl Into<String>, sha: Option<String>) -> SaveCodexSessionContextRequest {
    SaveCodexSessionContextRequest {
        session_id: session_id.into(), expected_rollout_sha256: sha,
        title: None, cwd: None, model_provider: None, model: None, archived: None,
        message_updates: None, new_messages: None,
    }
}
fn req_from(d: &CodexSessionContextDetail) -> SaveCodexSessionContextRequest { empty_req(d.id.clone(), d.rollout_sha256.clone()) }
fn upd_edit(line: usize, text: &str) -> CodexSessionMessageUpdate {
    CodexSessionMessageUpdate { line_number: line, role: None, content: Some(text.into()), deleted: None }
}
fn upd_del(line: usize) -> CodexSessionMessageUpdate {
    CodexSessionMessageUpdate { line_number: line, role: None, content: None, deleted: Some(true) }
}
fn upd_opt(line: usize, text: Option<&str>, deleted: Option<bool>) -> CodexSessionMessageUpdate {
    CodexSessionMessageUpdate { line_number: line, role: None, content: text.map(str::to_string), deleted }
}
fn req_updates(sid: &str, updates: Vec<CodexSessionMessageUpdate>) -> SaveCodexSessionContextRequest {
    SaveCodexSessionContextRequest { message_updates: Some(updates), ..empty_req(sid, None) }
}
fn req_new(sid: &str, msgs: Vec<CodexSessionNewMessage>) -> SaveCodexSessionContextRequest {
    SaveCodexSessionContextRequest { new_messages: Some(msgs), ..empty_req(sid, None) }
}
fn run_build(orig: &[Value], nl: &str, sid: &str, req: &SaveCodexSessionContextRequest) -> (Vec<u8>, RolloutSyncPlan) {
    build_updated_rollout(&serialize_jsonl(orig, nl).unwrap(), sid, req).unwrap()
}
fn new_msg(role: &str, content: &str) -> CodexSessionNewMessage { CodexSessionNewMessage { role: role.into(), content: content.into() } }
fn line_for(ctx: &CodexSessionContextDetail, role: &str) -> usize { ctx.messages.iter().find(|m| m.role == role).unwrap().line_number }
fn parse_records(bytes: &[u8], sid: &str) -> Vec<Value> {
    validate_raw_jsonl(std::str::from_utf8(bytes).unwrap(), sid).unwrap().into_iter().map(|(_, r)| r).collect()
}

const HISTORY_SCHEMA: &str = "
    CREATE TABLE thread_items (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, item_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, created_at_ms INTEGER NOT NULL, item_json TEXT NOT NULL, item_type TEXT NOT NULL, updated_at_ordinal INTEGER NOT NULL, started_at_ms INTEGER, completed_at_ms INTEGER, PRIMARY KEY (thread_id, turn_id, item_id));
    CREATE TABLE thread_turns (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, status TEXT NOT NULL, error_json TEXT, started_at INTEGER, completed_at INTEGER, duration_ms INTEGER, first_user_item_id TEXT, final_agent_item_id TEXT, PRIMARY KEY (thread_id, turn_id));
    CREATE TABLE thread_history_projection_state (thread_id TEXT PRIMARY KEY, next_rollout_byte_offset INTEGER NOT NULL, next_rollout_ordinal INTEGER NOT NULL);";

struct ContextFixture {
    home: TestCodexHome,
    id: String,
    rollout: PathBuf,
    state_db: PathBuf,
    history_db: PathBuf,
}

impl ContextFixture {
    const AGENT_ID: &'static str = "item-agent-fixture";
    const REASONING_ID: &'static str = "item-reasoning-fixture";

    fn seed(name: &str) -> Self {
        let home = TestCodexHome::new(name);
        let id = dyn_id();
        let turn = "turn-fixture";
        let lines = vec![
            json!({"ordinal": 0, "type": "session_meta", "payload": {"id": id, "title": "Original Title", "cwd": "/old", "model_provider": "openai"}}),
            j_start(turn, Some(1)),
            j_msg("user", "Question", Some((turn, "item-user-fixture")), Some(2)),
            j_ev_user(&id, turn, "item-user-fixture", "Question", Some(3)),
            json!({"ordinal": 4, "type": "response_item", "payload": {"type": "reasoning", "id": Self::REASONING_ID, "summary": [{"type": "summary_text", "text": "Original thoughts"}], "content": [], "signature": "fake-signature", "encrypted_content": "encrypted-blob"}}),
            json!({"ordinal": 5, "type": "event_msg", "payload": {"type": "item_completed", "thread_id": id, "turn_id": turn, "item": {"id": Self::REASONING_ID, "type": "Reasoning", "summary_text": ["Original thoughts"], "raw_content": ["Original raw thoughts"], "signature": "fake-signature"}}}),
            j_msg("assistant", "Answer", Some((turn, Self::AGENT_ID)), Some(6)),
            j_ev_agent(&id, turn, Self::AGENT_ID, "Answer", Some(7)),
            j_complete(turn, "Answer", Some(8)),
        ];
        let rollout_bytes = serialize_jsonl(&lines, "\n").unwrap();
        let rollout = home.write(&format!("sessions/rollout-{id}.jsonl"), &rollout_bytes);
        let state_db = home.exec("state_5.sqlite", "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT, cwd TEXT, model_provider TEXT, archived INTEGER, updated_at_ms INTEGER); CREATE TABLE local_thread_catalog (thread_id TEXT PRIMARY KEY, display_title TEXT, cwd TEXT, model_provider TEXT, source_updated_at REAL);");
        home.exec_params("state_5.sqlite", "INSERT INTO threads VALUES (?1, ?2, 'Original Title', '/old', 'openai', 0, 100)", rusqlite::params![&id, rollout.to_string_lossy().as_ref()]);
        home.exec_params("state_5.sqlite", "INSERT INTO local_thread_catalog VALUES (?1, 'Original Title', '/old', 'openai', 1.0)", [&id]);
        let history_db = home.exec("thread_history_1.sqlite", HISTORY_SCHEMA);
        home.exec_params("thread_history_1.sqlite", "INSERT INTO thread_items VALUES (?1, ?2, ?3, 6, 1500, ?4, 'agentMessage', 0, 1500, 1500)", rusqlite::params![&id, turn, Self::AGENT_ID, json!({"type": "agentMessage", "id": Self::AGENT_ID, "text": "Answer"}).to_string()]);
        home.exec_params("thread_history_1.sqlite", "INSERT INTO thread_items VALUES (?1, ?2, ?3, 4, 1500, ?4, 'reasoning', 0, 1500, 1500)", rusqlite::params![&id, turn, Self::REASONING_ID, json!({"type": "reasoning", "id": Self::REASONING_ID, "summary": ["Original thoughts"], "content": ["Original raw thoughts"], "signature": "fake-signature", "encrypted_content": "encrypted-blob"}).to_string()]);
        home.exec_params("thread_history_1.sqlite", "INSERT INTO thread_history_projection_state VALUES (?1, ?2, 9)", rusqlite::params![&id, rollout_bytes.len() as i64]);
        Self { home, id, rollout, state_db, history_db }
    }

    fn get(&self) -> CodexSessionContextDetail { get_codex_session_context_from_home(&self.home.root, &self.id).unwrap() }
    fn save(&self, req: SaveCodexSessionContextRequest) -> Result<SaveCodexSessionContextResult, String> { save_codex_session_context_from_home(&self.home.root, req) }
    fn save_updates(&self, updates: Vec<CodexSessionMessageUpdate>) -> Result<SaveCodexSessionContextResult, String> {
        self.save(SaveCodexSessionContextRequest { message_updates: Some(updates), ..req_from(&self.get()) })
    }
    fn h_exec(&self, sql: &str, params: impl rusqlite::Params) { self.home.exec_params("thread_history_1.sqlite", sql, params); }
    fn item_json(&self, item_id: &str) -> String {
        self.home.query("thread_history_1.sqlite", "SELECT item_json FROM thread_items WHERE thread_id = ?1 AND item_id = ?2", rusqlite::params![&self.id, item_id], |r| r.get(0))
    }
    fn state_title(&self) -> String { self.home.query("state_5.sqlite", "SELECT title FROM threads WHERE id = ?1", [&self.id], |r| r.get(0)) }
}

fn item_json_for_turn(db: &Path, sid: &str, turn: &str, item_id: &str) -> String {
    Connection::open(db).unwrap()
        .query_row("SELECT item_json FROM thread_items WHERE thread_id = ?1 AND turn_id = ?2 AND item_id = ?3", rusqlite::params![sid, turn, item_id], |r| r.get(0))
        .unwrap()
}

#[test]
fn context_save_updates_existing_thread_settings_applied_fields() {
    let req: SaveCodexSessionContextRequest = serde_json::from_value(json!({"sessionId": "thread-1", "cwd": "/new", "model": "gpt-6", "modelProvider": "cpa-gui"})).unwrap();
    let mut record = json!({"type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":{"cwd":"/old","model_provider_id":"openai","service_tier":"default"}}});
    apply_rollout_metadata(&mut record, &req);
    assert_eq!(record["payload"]["thread_settings"], json!({"cwd":"/new","model_provider_id":"cpa-gui","service_tier":"default"}));
}

#[test]
fn validation_and_structured_line_rejection() {
    for bad in ["../etc/passwd", "..\\windows\\system32", "test/session", "test:session", "", "   ", &"a".repeat(129)] {
        assert!(validate_session_id(bad).is_err(), "{bad}");
    }
    assert_eq!(validate_session_id("01a0ba19-e1ac-7d00-9136-563b25bbdb86").unwrap(), "01a0ba19-e1ac-7d00-9136-563b25bbdb86");
    assert!(validate_session_id(&"a".repeat(128)).is_ok());

    let src = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"s\"}}\n{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[]}}\n";
    for line in [0, 2] {
        for deleted in [true, false] {
            assert!(build_updated_rollout(src, "s", &req_updates("s", vec![upd_opt(line, Some("invalid update"), Some(deleted))])).is_err());
        }
    }
}

#[test]
fn legacy_message_copies_follow_edits_and_deletions_in_their_turn() {
    for canonical in [false, true] {
        for deleted in [false, true] {
            for role in ["user", "assistant"] {
                let f = ContextFixture::seed("legacy-message-mirrors");
                let mut records = vec![j_meta(&f.id, None)];
                for turn in ["edited-turn", "untouched-turn"] {
                    records.extend([
                        j_start(turn, None),
                        json!({"type":"event_msg","payload":{"type":"user_message","message":"Repeated user","images":[],"local_images":[]}}),
                        j_msg("user", "Repeated user", None, None),
                    ]);
                    if canonical { records.push(j_ev_user(&f.id, turn, "user-id", "Repeated user", None)); }
                    records.extend([
                        j_msg("assistant", "Repeated answer", None, None),
                        json!({"type":"event_msg","payload":{"type":"agent_message","message":"Repeated answer","phase":"final_answer"}}),
                    ]);
                    if canonical { records.push(j_ev_agent(&f.id, turn, "agent-id", "Repeated answer", None)); }
                    records.push(j_complete(turn, "Repeated answer", None));
                }
                let orig = serialize_jsonl(&records, "\r\n").unwrap();
                fs::write(&f.rollout, &orig).unwrap();
                f.h_exec("UPDATE thread_history_projection_state SET next_rollout_byte_offset=?1, next_rollout_ordinal=?2", rusqlite::params![orig.len() as i64, records.len() as i64]);
                let line = line_for(&f.get(), role);
                f.save_updates(vec![upd_opt(line, Some("Changed message"), Some(deleted))]).unwrap();
                let saved = fs::read_to_string(&f.rollout).unwrap();
                let (ev_type, untouched) = if role == "user" { ("user_message", "Repeated user") } else { ("agent_message", "Repeated answer") };
                let msgs: Vec<_> = validate_raw_jsonl(&saved, &f.id).unwrap().into_iter()
                    .filter(|(_, r)| r["payload"]["type"] == ev_type)
                    .map(|(_, r)| r["payload"]["message"].as_str().unwrap().to_string())
                    .collect();
                assert_eq!(msgs, if deleted { vec![untouched] } else { vec!["Changed message", untouched] });
                assert!(saved.contains("\r\n"));
            }
        }
    }
}

#[test]
fn appending_to_an_empty_fork_creates_a_readable_turn_and_rolls_back_on_failure() {
    for fail_summary in [false, true] {
        let f = ContextFixture::seed("context-empty-fork-turn");
        let orig = serialize_jsonl(&[json!({"type":"session_meta","payload":{"id":f.id,"forked_from_id":"parent-thread"}})], "\n").unwrap();
        fs::write(&f.rollout, &orig).unwrap();
        f.home.exec("thread_history_1.sqlite", "DELETE FROM thread_items; ALTER TABLE thread_turns ADD COLUMN rollout_byte_offset INTEGER; ALTER TABLE thread_turns ADD COLUMN rollout_end_ordinal INTEGER; ALTER TABLE thread_turns ADD COLUMN rollout_end_byte_offset INTEGER; CREATE UNIQUE INDEX turns_page ON thread_turns(thread_id, rollout_ordinal);");
        f.h_exec("UPDATE thread_history_projection_state SET next_rollout_byte_offset=?1, next_rollout_ordinal=1", [orig.len() as i64]);
        if fail_summary {
            f.home.exec("thread_history_1.sqlite", "CREATE TRIGGER fail_summary BEFORE UPDATE OF first_user_item_id ON thread_turns BEGIN SELECT RAISE(ABORT, 'summary failure'); END;");
        }
        let res = f.save(SaveCodexSessionContextRequest { new_messages: Some(vec![new_msg("user", "New question"), new_msg("assistant", "New answer")]), ..req_from(&f.get()) });
        if fail_summary {
            assert!(res.unwrap_err().contains("summary failure"));
            assert_eq!(fs::read(&f.rollout).unwrap(), orig);
            assert_eq!((f.home.count("thread_history_1.sqlite", "thread_items"), f.home.count("thread_history_1.sqlite", "thread_turns")), (0, 0));
        } else {
            res.unwrap();
            let s: (String, String, String, i64, i64) = f.home.query(
                "thread_history_1.sqlite",
                "SELECT turns.status, user.item_json, agent.item_json, turns.rollout_ordinal, turns.rollout_end_byte_offset FROM thread_turns turns JOIN thread_items user ON user.thread_id=turns.thread_id AND user.turn_id=turns.turn_id AND user.item_id=turns.first_user_item_id JOIN thread_items agent ON agent.thread_id=turns.thread_id AND agent.turn_id=turns.turn_id AND agent.item_id=turns.final_agent_item_id WHERE turns.thread_id=?1",
                [&f.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            );
            assert_eq!((s.0.as_str(), s.3, s.4), ("completed", 1, fs::metadata(&f.rollout).unwrap().len() as i64));
            assert!(s.1.contains("New question") && s.2.contains("New answer"));
            let saved = fs::read_to_string(&f.rollout).unwrap();
            assert!(saved.contains("\"type\":\"task_started\"") && saved.contains("\"last_agent_message\":\"New answer\""));
        }
    }
}

#[test]
fn rollout_lookup_ignores_unrelated_and_parent_ids_and_enforces_export_limit() {
    // Does not open unrelated rollouts
    let h = TestCodexHome::new("context-lookup");
    let (sid, other, parent, child) = (dyn_id(), dyn_id(), dyn_id(), dyn_id());
    h.write(&format!("sessions/rollout-{other}.jsonl"), format!("{}\n", j_meta(&sid, None)));
    assert!(find_rollout_for_session(&h.root, &sid).unwrap().is_none());

    // Parent ID inside child filename matches only child
    let nested = h.write(&format!("sessions/2026/10/05/rollout-2026-10-05T12-00-00-{parent}_{child}.jsonl"), format!("{}\n", j_meta(&child, None)));
    assert_eq!(find_rollout_for_session(&h.root, &child).unwrap(), Some(fs::canonicalize(&nested).unwrap()));
    assert!(find_rollout_for_session(&h.root, &parent).unwrap().is_none());

    // Export JSONL size boundary (<= MAX vs > MAX streaming) + non-UTF8 trailing byte
    let path = h.write(&format!("sessions/rollout-{sid}.jsonl"), "");
    let record = j_msg("user", "still readable", None, None).to_string();
    for size in [MAX_RAW_JSONL_BYTES, MAX_RAW_JSONL_BYTES + 1] {
        let mut bytes = format!("{record}\n").into_bytes();
        bytes.resize(size as usize, b' ');
        fs::write(&path, &bytes).unwrap();
        let detail = get_codex_session_context_from_home(&h.root, &sid).unwrap();
        assert_eq!((detail.raw_jsonl_available, detail.raw_jsonl.is_some()), (size <= MAX_RAW_JSONL_BYTES, size <= MAX_RAW_JSONL_BYTES));
        assert_eq!(detail.rollout_sha256.as_deref(), Some(sha256_hex(&bytes).as_str()));
        assert_eq!((detail.stats.file_size_bytes, detail.messages[0].content.as_str()), (bytes.len() as u64, "still readable"));
        if let Some(raw) = detail.raw_jsonl.as_ref() { assert_eq!(raw.as_bytes(), bytes); }
        assert_eq!(find_rollout_for_session(&h.root, &sid).unwrap().unwrap(), fs::canonicalize(&path).unwrap());
    }
    fs::write(&path, [record.as_bytes(), b"\n\xff"].concat()).unwrap();
    let detail = get_codex_session_context_from_home(&h.root, &sid).unwrap();
    assert!(!detail.raw_jsonl_available && detail.messages[0].content == "still readable");
}

#[test]
fn session_context_get_and_save_workflow() {
    let h = TestCodexHome::new("context-workflow");
    let sid = "019f1234-abcd-7000-8000-000000000001";
    let rollout = h.write(
        &format!("sessions/2026/10/05/rollout-2026-10-05T12-00-00-{sid}.jsonl"),
        serialize_jsonl(&[
            json!({"type":"session_meta","payload":{"id":sid,"title":"Initial Title","cwd":"C:\\Repo","model_provider":"openai"}}),
            json!({"type":"turn_context","payload":{"model":"gpt-5.4","cwd":"C:\\Repo"}}),
            j_msg("user", "First prompt", None, None),
            j_msg("assistant", "First answer", None, None),
        ], "\n").unwrap(),
    );
    h.exec("state_5.sqlite", "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT NOT NULL, title TEXT, cwd TEXT, model_provider TEXT, model TEXT, archived INTEGER NOT NULL DEFAULT 0, archived_at INTEGER, updated_at INTEGER, updated_at_ms INTEGER); CREATE TABLE local_thread_catalog (thread_id TEXT PRIMARY KEY, display_title TEXT, cwd TEXT, model_provider TEXT, source_updated_at REAL);");
    h.exec_params("state_5.sqlite", "INSERT INTO threads (id, rollout_path, title, cwd, model_provider, model, archived, updated_at, updated_at_ms) VALUES (?1, ?2, 'Initial Title', 'C:\\Repo', 'openai', 'gpt-5.4', 0, 1, 1000)", rusqlite::params![sid, rollout.to_string_lossy().as_ref()]);
    h.exec_params("state_5.sqlite", "INSERT INTO local_thread_catalog VALUES (?1, 'Initial Title', 'C:\\Repo', 'openai', 1)", [sid]);

    let detail = get_codex_session_context_from_home(&h.root, sid).unwrap();
    assert_eq!((detail.id.as_str(), detail.title.as_str(), detail.cwd.as_str(), detail.model_provider.as_str()), (sid, "Initial Title", "C:\\Repo", "openai"));
    assert_eq!((detail.stats.user_message_count, detail.stats.assistant_message_count, detail.messages.len()), (1, 1, 2));
    assert_eq!((detail.messages[0].content.as_str(), detail.messages[1].content.as_str()), ("First prompt", "First answer"));

    let save_res = save_codex_session_context_from_home(&h.root, SaveCodexSessionContextRequest {
        title: Some("Updated Title".into()), cwd: Some("C:\\NewRepo".into()), model_provider: Some("cpa-gui".into()),
        model: Some("deepseek-v4.1".into()), archived: Some(true),
        message_updates: Some(vec![upd_edit(2, "Modified prompt"), upd_del(3)]),
        new_messages: Some(vec![new_msg("assistant", "Brand new response")]),
        ..req_from(&detail)
    }).unwrap();
    assert!(save_res.success && PathBuf::from(save_res.backup_path.unwrap()).join("database-rows.json").is_file());

    let archived_rollout = h.root.join("archived_sessions").join(rollout.file_name().unwrap());
    assert!(!rollout.exists() && archived_rollout.is_file());
    let saved = fs::read_to_string(&archived_rollout).unwrap();
    assert!(saved.contains("\"model\":\"deepseek-v4.1\"") && saved.contains("\"type\":\"output_text\""));
    let db: (i64, Option<i64>, String, String) = h.query("state_5.sqlite", "SELECT archived, archived_at, rollout_path, model FROM threads WHERE id = ?1", [sid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)));
    assert_eq!((db.0, db.1.is_some(), PathBuf::from(db.2), db.3.as_str()), (1, true, archived_rollout.clone(), "deepseek-v4.1"));

    let updated = get_codex_session_context_from_home(&h.root, sid).unwrap();
    assert_eq!((updated.title.as_str(), updated.cwd.as_str(), updated.model_provider.as_str(), updated.messages.len()), ("Updated Title", "C:\\NewRepo", "cpa-gui", 2));
    assert_eq!((updated.messages[0].content.as_str(), updated.messages[1].content.as_str()), ("Modified prompt", "Brand new response"));

    save_codex_session_context_from_home(&h.root, SaveCodexSessionContextRequest { archived: Some(false), ..req_from(&updated) }).unwrap();
    assert!(rollout.is_file() && !archived_rollout.exists());
    let restored: (i64, Option<i64>, String) = h.query("state_5.sqlite", "SELECT archived, archived_at, rollout_path FROM threads WHERE id = ?1", [sid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
    assert_eq!((restored.0, restored.1.is_none(), PathBuf::from(restored.2)), (0, true, rollout));
}

#[test]
fn outside_rollout_legacy_schemas_latest_model_and_stale_snapshot() {
    // Refuses DB rollout outside CODEX_HOME
    let mut h = TestCodexHome::new("context-outside");
    let sid = dyn_id();
    let contents = format!("{}\n", j_meta(&sid, None));
    let outside = h.write_outside("outside.jsonl", &contents);
    h.exec("state_5.sqlite", "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT);");
    h.exec_params("state_5.sqlite", "INSERT INTO threads VALUES (?1, ?2, 'Outside')", rusqlite::params![&sid, outside.to_string_lossy().as_ref()]);
    assert!(find_rollout_for_session(&h.root, &sid).unwrap().is_none());
    assert!(get_codex_session_context_from_home(&h.root, &sid).unwrap().rollout_path.is_none());
    assert!(save_codex_session_context_from_home(&h.root, empty_req(&sid, None)).is_err());
    assert_eq!(fs::read_to_string(&outside).unwrap(), contents);

    // Legacy schemas: missing optional columns (title) + legacy name column
    for (schema, insert, new_title) in [
        ("CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT, cwd TEXT, model_provider TEXT);",
         "INSERT INTO threads VALUES (?1, ?2, 'Legacy', 'C:\\Repo', 'openai')", "Updated legacy"),
        ("CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, name TEXT);",
         "INSERT INTO threads VALUES (?1, ?2, 'Legacy')", "Updated legacy name"),
    ] {
        let h = TestCodexHome::new("context-legacy");
        let sid = dyn_id();
        let rollout = h.write(&format!("sessions/rollout-{sid}.jsonl"), format!("{}\n", json!({"type":"session_meta","payload":{"id":sid,"title":"Legacy"}})));
        h.exec("state_5.sqlite", schema);
        h.exec_params("state_5.sqlite", insert, rusqlite::params![&sid, rollout.to_string_lossy().as_ref()]);
        let d = get_codex_session_context_from_home(&h.root, &sid).unwrap();
        assert_eq!((d.model.as_deref(), d.updated_at_ms, d.title.as_str()), (None, None, "Legacy"));
        save_codex_session_context_from_home(&h.root, SaveCodexSessionContextRequest { title: Some(new_title.into()), ..req_from(&d) }).unwrap();
        assert_eq!(get_codex_session_context_from_home(&h.root, &sid).unwrap().title, new_title);
    }

    // Latest model & per-turn message models
    let h_m = TestCodexHome::new("context-models");
    let sid = dyn_id();
    h_m.write(&format!("sessions/rollout-{sid}.jsonl"), serialize_jsonl(&[
        j_meta(&sid, None),
        json!({"type":"turn_context","payload":{"model":"first-model"}}),
        j_msg("user", "First turn", None, None),
        json!({"type":"turn_context","payload":{"model":"latest-model"}}),
        j_msg("assistant", "Latest turn", None, None),
    ], "\n").unwrap());
    let d = get_codex_session_context_from_home(&h_m.root, &sid).unwrap();
    assert_eq!((d.model.as_deref(), d.messages[0].model.as_deref(), d.messages[1].model.as_deref()), (Some("latest-model"), Some("first-model"), Some("latest-model")));

    // Rejects stale rollout snapshot
    let h_s = TestCodexHome::new("context-stale");
    let sid = dyn_id();
    let init = format!("{}\n", json!({"type":"session_meta","payload":{"id":sid,"title":"Initial"}}));
    let rollout = h_s.write(&format!("sessions/rollout-{sid}.jsonl"), &init);
    let d = get_codex_session_context_from_home(&h_s.root, &sid).unwrap();
    let changed = format!("{init}{}\n", j_msg("user", "Concurrent append", None, None));
    fs::write(&rollout, &changed).unwrap();
    let err = save_codex_session_context_from_home(&h_s.root, SaveCodexSessionContextRequest { title: Some("Blocked".into()), ..req_from(&d) }).unwrap_err();
    assert!(err.contains("changed after it was loaded") && fs::read_to_string(&rollout).unwrap() == changed);
}

#[test]
fn rollbacks_on_database_and_history_failures_and_corrupt_dbs() {
    // Rollback rollout (+ optional session_index) when threads DB update fails
    for with_index in [false, true] {
        let h = TestCodexHome::new("context-db-rollback");
        let sid = dyn_id();
        let init = format!("{}\n", json!({"type":"session_meta","payload":{"id":sid,"title":"Initial"}}));
        let rollout = h.write(&format!("sessions/rollout-{sid}.jsonl"), &init);
        let init_idx = format!("{}\r\n", json!({"id":sid,"thread_name":"Initial","updated_at":"2026-10-05T00:00:00Z"}));
        if with_index { h.write("session_index.jsonl", &init_idx); }
        h.exec("state_5.sqlite", "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT); CREATE TRIGGER reject_context_update BEFORE UPDATE ON threads BEGIN SELECT RAISE(ABORT, 'blocked'); END;");
        h.exec_params("state_5.sqlite", "INSERT INTO threads VALUES (?1, ?2, 'Initial')", rusqlite::params![&sid, rollout.to_string_lossy().as_ref()]);
        let d = get_codex_session_context_from_home(&h.root, &sid).unwrap();
        let err = save_codex_session_context_from_home(&h.root, SaveCodexSessionContextRequest { title: Some("Updated".into()), ..req_from(&d) }).unwrap_err();
        assert!(err.contains("rollout restored") && fs::read_to_string(&rollout).unwrap() == init);
        assert_eq!(h.query::<String>("state_5.sqlite", "SELECT title FROM threads WHERE id = ?1", [&sid], |r| r.get(0)), "Initial");
        let backup = fs::read_dir(backup_category_root(&h.root, "session-context-edits")).unwrap().next().unwrap().unwrap().path();
        assert!(backup.join("database-rows.json").is_file());
        if with_index {
            assert!(err.contains("session index restored"));
            let saved_idx = fs::read(h.path("session_index.jsonl")).unwrap();
            assert!(saved_idx.starts_with(init_idx.as_bytes()));
            assert_eq!(latest_session_index_entry(&saved_idx, &sid).unwrap().unwrap()["thread_name"], "Initial");
        }
    }

    // Rollback state DB + rollout when thread_history_1 triggers fail (items vs projection cursor)
    for (trigger, expected_errs) in [
        ("CREATE TRIGGER fail_upd BEFORE UPDATE ON thread_items BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;", &["Thread history sync failed", "session database restored"][..]),
        ("CREATE TRIGGER fail_cur BEFORE UPDATE ON thread_history_projection_state BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;", &["projection cursor"][..]),
    ] {
        let f = ContextFixture::seed("context-history-rollback");
        f.home.exec("thread_history_1.sqlite", trigger);
        let ctx = f.get();
        let err = f.save(SaveCodexSessionContextRequest { title: Some("Changed Title".into()), message_updates: Some(vec![upd_edit(line_for(&ctx, "assistant"), "Answer edited")]), ..req_from(&ctx) }).unwrap_err();
        for needle in expected_errs { assert!(err.contains(needle), "{err}"); }
        let rollout = fs::read_to_string(&f.rollout).unwrap();
        assert!(rollout.contains("Answer") && !rollout.contains("Answer edited") && rollout.contains("Original Title"));
        assert_eq!(f.state_title(), "Original Title");
        let cat: (String, f64) = f.home.query("state_5.sqlite", "SELECT display_title, source_updated_at FROM local_thread_catalog WHERE thread_id = ?1", [&f.id], |r| Ok((r.get(0)?, r.get(1)?)));
        assert_eq!(cat, ("Original Title".into(), 1.0));
    }

    // Corrupt state DB or corrupt history DB aborts before writing
    let h_bad = TestCodexHome::new("context-corrupt-state");
    let sid = dyn_id();
    let orig = format!("{}\n", j_meta(&sid, None));
    let rollout = h_bad.write(&format!("sessions/rollout-{sid}.jsonl"), &orig);
    let d = get_codex_session_context_from_home(&h_bad.root, &sid).unwrap();
    h_bad.write("state_5.sqlite", b"not a database");
    assert!(save_codex_session_context_from_home(&h_bad.root, SaveCodexSessionContextRequest { title: Some("Blocked".into()), ..req_from(&d) }).unwrap_err().contains("saving aborted"));
    assert_eq!(fs::read_to_string(&rollout).unwrap(), orig);

    let f_bad = ContextFixture::seed("context-corrupt-history");
    let before = fs::read_to_string(&f_bad.rollout).unwrap();
    f_bad.home.write("thread_history_broken.sqlite", b"not a sqlite database");
    let ctx = f_bad.get();
    assert!(f_bad.save(SaveCodexSessionContextRequest { title: Some("Renamed Title".into()), message_updates: Some(vec![upd_edit(line_for(&ctx, "assistant"), "Answer edited")]), ..req_from(&ctx) }).unwrap_err().contains("Failed to inspect thread history projection"));
    assert_eq!((fs::read_to_string(&f_bad.rollout).unwrap(), f_bad.state_title()), (before, "Original Title".into()));
    assert!(f_bad.item_json(ContextFixture::AGENT_ID).contains("\"text\":\"Answer\""));
}

#[test]
fn writer_locks_block_active_session_and_coordination_writes() {
    let h = TestCodexHome::new("context-locks");
    let sid = dyn_id();
    h.write(&format!("sessions/rollout-{sid}.jsonl"), format!("{}\n", j_meta(&sid, None)));
    let d = get_codex_session_context_from_home(&h.root, &sid).unwrap();
    let lock_dir = h.path("thread-writer-locks");
    fs::create_dir_all(&lock_dir).unwrap();
    let active = File::create(lock_dir.join(format!("{sid}.lock"))).unwrap();
    active.lock().unwrap();
    assert!(save_codex_session_context_from_home(&h.root, SaveCodexSessionContextRequest { title: Some("Blocked".into()), ..req_from(&d) }).unwrap_err().contains("currently active"));
    active.unlock().unwrap();

    let sid2 = dyn_id();
    let coord = File::create(lock_dir.join(".coordination.lock")).unwrap();
    coord.lock().unwrap();
    assert!(acquire_session_writer_lock(&h.root, &sid2).is_err());
    assert!(!lock_dir.join(format!("{sid2}.lock")).exists());
    coord.unlock().unwrap();
    drop(acquire_session_writer_lock(&h.root, &sid2).unwrap());
}

#[test]
fn session_index_sync_crlf_append_handles_rollback_and_unterminated() {
    // Syncs title, preserves CRLF, backs up session_index.jsonl
    let h = TestCodexHome::new("context-sync-index");
    let sid = dyn_id();
    let rollout = h.write(&format!("sessions/rollout-{sid}.jsonl"), serialize_jsonl(&[json!({"type":"session_meta","payload":{"id":sid,"title":"Old Title"}}), j_msg("user", "Hi", None, None)], "\r\n").unwrap());
    let entry = json!({"id":sid,"thread_name":"Old Title","updated_at":"2026-10-05T00:00:00Z"}).to_string();
    let idx = h.write("session_index.jsonl", format!("{entry}\r\n"));
    let d = get_codex_session_context_from_home(&h.root, &sid).unwrap();
    assert_eq!(d.title, "Old Title");
    let res = save_codex_session_context_from_home(&h.root, SaveCodexSessionContextRequest { title: Some("Renamed Thread".into()), ..req_from(&d) }).unwrap();
    assert!(res.success && PathBuf::from(res.backup_path.unwrap()).join("session_index.jsonl.bak").is_file());
    assert!(fs::read(&rollout).unwrap().windows(2).any(|w| w == b"\r\n"));
    let updated_idx = fs::read_to_string(&idx).unwrap();
    assert!(updated_idx.starts_with(&format!("{entry}\r\n")) && updated_idx.ends_with("\r\n"));
    assert_eq!(latest_session_index_entry(updated_idx.as_bytes(), &sid).unwrap().unwrap()["thread_name"], "Renamed Thread");

    // External concurrent appends preserved during save + rollback; external change to same ID blocks overwrite
    let h2 = TestCodexHome::new("context-index-concurrent");
    let (id, other) = (dyn_id(), dyn_id());
    let orig = format!("{}\n", json!({"id":id,"thread_name":"original"}));
    let p = h2.write("session_index.jsonl", &orig);
    let update = build_session_index_title_update(&h2.root, &id, "updated").unwrap().unwrap();
    let mut writer = OpenOptions::new().append(true).open(&p).unwrap();
    writeln!(writer, "{}", json!({"id":other,"thread_name":"other"})).unwrap();
    apply_session_index_title_update(&update).unwrap();
    writeln!(writer, "{}", json!({"id":other,"thread_name":"newer other"})).unwrap();
    writer.flush().unwrap();
    restore_session_index(&update).unwrap();
    let cur = fs::read(&p).unwrap();
    assert!(cur.starts_with(orig.as_bytes()));
    assert_eq!(latest_session_index_entry(&cur, &id).unwrap().unwrap()["thread_name"], "original");
    assert_eq!(latest_session_index_entry(&cur, &other).unwrap().unwrap()["thread_name"], "newer other");

    let update2 = build_session_index_title_update(&h2.root, &id, "updated again").unwrap().unwrap();
    apply_session_index_title_update(&update2).unwrap();
    writeln!(writer, "{}", json!({"id":id,"thread_name":"external"})).unwrap();
    let ext = fs::read(&p).unwrap();
    assert!(restore_session_index(&update2).unwrap_err().contains("refusing to overwrite"));
    assert!(apply_session_index_title_update(&update2).is_err());
    assert_eq!(fs::read(&p).unwrap(), ext);
    drop(writer);

    // Latest record wins, no-op when unchanged, rejects unterminated file
    let h3 = TestCodexHome::new("context-index-latest");
    let id3 = dyn_id();
    let orig3 = format!("{}\n{}\n", json!({"id":id3,"thread_name":"first"}), json!({"id":id3,"thread_name":"latest"}));
    let p3 = h3.write("session_index.jsonl", &orig3);
    assert!(build_session_index_title_update(&h3.root, &id3, "latest").unwrap().is_none());
    let u3 = build_session_index_title_update(&h3.root, &id3, "new").unwrap().unwrap();
    assert_eq!(u3.previous["thread_name"], "latest");
    apply_session_index_title_update(&u3).unwrap();
    restore_session_index(&u3).unwrap();
    assert_eq!(latest_session_index_entry(&fs::read(&p3).unwrap(), &id3).unwrap().unwrap()["thread_name"], "latest");
    fs::write(&p3, orig3.trim_end()).unwrap();
    let u4 = build_session_index_title_update(&h3.root, &id3, "new").unwrap().unwrap();
    assert!(apply_session_index_title_update(&u4).unwrap_err().contains("unterminated"));
    assert_eq!(fs::read_to_string(&p3).unwrap(), orig3.trim_end());
}

#[test]
fn content_parts_images_and_tool_pair_removal() {
    let img = json!({"type":"input_image","image_url":"data:image/png;base64,fixture"});
    let mut content = json!([{"type":"input_text","text":"First part"}, img.clone(), {"type":"input_text","text":"Second part"}, "Third part"]);
    update_content_text(&mut content, "Replacement", "output_text");
    assert_eq!((extract_content_text(&content).as_str(), &content), ("Replacement", &json!([{"type":"output_text","text":"Replacement"}, img.clone()])));
    let mut img_only = json!([img.clone()]);
    update_content_text(&mut img_only, "New caption", "input_text");
    assert_eq!(img_only, json!([img, {"type":"input_text","text":"New caption"}]));

    let h = TestCodexHome::new("context-tool-pairs");
    let sid = dyn_id();
    let rollout = h.write(&format!("sessions/rollout-{sid}.jsonl"), serialize_jsonl(&[
        j_meta(&sid, None),
        json!({"type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{}","call_id":"call-1"}}),
        json!({"type":"response_item","payload":{"type":"function_call_output","output":"Output 1","call_id":"call-1"}}),
        json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","input":"patch","call_id":"call-2"}}),
        json!({"type":"response_item","payload":{"type":"custom_tool_call_output","output":"Output 2","call_id":"call-2"}}),
    ], "\n").unwrap());
    let d = get_codex_session_context_from_home(&h.root, &sid).unwrap();
    assert_eq!((d.stats.tool_count, d.messages[1].content.as_str(), d.messages[1].call_id.as_deref(), d.messages[2].content.as_str()), (4, "Output 1", Some("call-1"), "apply_patch(patch)"));
    let mut edit_req = req_from(&d);
    edit_req.message_updates = Some(vec![upd_edit(2, "Blocked edit")]);
    assert!(save_codex_session_context_from_home(&h.root, edit_req).unwrap_err().contains("only supports removal"));
    let mut del_req = req_from(&d);
    del_req.message_updates = Some(vec![upd_del(2)]);
    save_codex_session_context_from_home(&h.root, del_req).unwrap();
    let saved = fs::read_to_string(&rollout).unwrap();
    assert!(!saved.contains("call-1") && saved.contains("call-2"));
    assert_eq!(get_codex_session_context_from_home(&h.root, &sid).unwrap().stats.tool_count, 2);
}

#[test]
fn session_context_syncs_and_deletes_thread_history_and_events() {
    for deleted in [false, true] {
        for event_first in [false, true] {
            for retained_source in [false, true] {
                let f = ContextFixture::seed("context-projection-edit");
                let mut records = parse_records(&fs::read(&f.rollout).unwrap(), &f.id);
                if !retained_source { for r in &mut records { r.as_object_mut().unwrap().remove("metadata"); } }
                if event_first { records.swap(6, 7); }
                let bytes = serialize_jsonl(&records, "\n").unwrap();
                fs::write(&f.rollout, &bytes).unwrap();
                f.h_exec("UPDATE thread_history_projection_state SET next_rollout_byte_offset=?1 WHERE thread_id=?2", rusqlite::params![bytes.len() as i64, &f.id]);
                f.h_exec("INSERT INTO thread_items VALUES (?1,'turn-fixture','item-user-fixture',3,1,?2,'userMessage',0,1,1)", rusqlite::params![&f.id, json!({"type":"userMessage","content":[{"type":"text","text":"Question"}]}).to_string()]);
                f.h_exec("INSERT INTO thread_turns VALUES (?1,'turn-fixture',1,'completed',NULL,1,1,0,'item-user-fixture',?2)", rusqlite::params![&f.id, ContextFixture::AGENT_ID]);

                let line = line_for(&f.get(), "assistant");
                let res = f.save_updates(vec![upd_opt(line, Some("Edited answer"), Some(deleted))]).unwrap();
                let saved = fs::read_to_string(&f.rollout).unwrap();
                let agent: Option<String> = f.home.query_opt("thread_history_1.sqlite", "SELECT item_json FROM thread_items WHERE item_id = ?1", [ContextFixture::AGENT_ID], |r| r.get(0));
                if deleted {
                    assert!(agent.is_none() && !saved.contains(ContextFixture::AGENT_ID));
                    assert!(f.home.query::<Option<String>>("thread_history_1.sqlite", "SELECT final_agent_item_id FROM thread_turns", [], |r| r.get(0)).is_none());
                } else {
                    assert!(agent.unwrap().contains("Edited answer") && saved.matches("Edited answer").count() == 3);
                    let recs = parse_records(saved.as_bytes(), &f.id);
                    let ev = recs.iter().find(|r| r["payload"]["item"]["id"] == ContextFixture::AGENT_ID).unwrap();
                    assert_eq!(ev["payload"]["item"]["content"][0]["type"], "Text");
                }
                let cursor: (i64, i64) = f.home.query("thread_history_1.sqlite", "SELECT next_rollout_byte_offset, next_rollout_ordinal FROM thread_history_projection_state", [], |r| Ok((r.get(0)?, r.get(1)?)));
                assert_eq!(cursor, (saved.len() as i64, 9));
                assert!(f.item_json("item-user-fixture").contains("Question"));
                assert!(PathBuf::from(res.backup_path.unwrap()).join("thread-history-rows.json").is_file());
            }
        }
    }
}

#[test]
fn reasoning_edits_strip_signatures_preserve_untouched_and_handle_shapes() {
    // Editing reasoning strips signature/encrypted_content & updates canonical + projected fields
    let f = ContextFixture::seed("context-reasoning-edit");
    f.save_updates(vec![upd_edit(line_for(&f.get(), "reasoning"), "Edited thoughts")]).unwrap();
    let rollout = fs::read_to_string(&f.rollout).unwrap();
    let projected_raw = f.item_json(ContextFixture::REASONING_ID);
    for copy in [&rollout, &projected_raw] {
        assert!(copy.contains("Edited thoughts") && copy.contains("\"signature_stripped\":true") && !copy.contains("fake-signature") && !copy.contains("encrypted-blob"));
    }
    let recs = parse_records(rollout.as_bytes(), &f.id);
    assert_eq!((&recs[5]["payload"]["item"]["summary_text"], &recs[5]["payload"]["item"]["raw_content"]), (&json!(["Edited thoughts"]), &json!([])));
    assert!(recs[5]["payload"]["item"].get("signature").is_none());
    let proj: Value = serde_json::from_str(&projected_raw).unwrap();
    assert_eq!((&proj["summary"], &proj["content"]), (&json!(["Edited thoughts"]), &json!([])));

    // Assistant edit leaves untouched reasoning byte-identical in rollout and SQLite
    let f2 = ContextFixture::seed("context-reasoning-untouched");
    let orig_proj = f2.item_json(ContextFixture::REASONING_ID);
    let orig_recs = parse_records(&fs::read(&f2.rollout).unwrap(), &f2.id);
    f2.save_updates(vec![upd_edit(line_for(&f2.get(), "assistant"), "Answer edited")]).unwrap();
    let saved2 = fs::read_to_string(&f2.rollout).unwrap();
    assert!(saved2.contains("Answer edited"));
    let saved_recs = parse_records(saved2.as_bytes(), &f2.id);
    assert_eq!((&saved_recs[4], &saved_recs[5]), (&orig_recs[4], &orig_recs[5]));
    assert_eq!(f2.item_json(ContextFixture::REASONING_ID), orig_proj);

    // Thinking field rewritten in-place
    let h = TestCodexHome::new("context-thinking");
    let sid = dyn_id();
    let rollout = h.write(&format!("sessions/rollout-{sid}.jsonl"), serialize_jsonl(&[
        json!({"type": "session_meta", "payload": {"id": sid, "title": "Thinking"}}),
        json!({"type": "response_item", "payload": {"type": "thinking", "id": "thinking-item", "thinking": "Original thinking", "signature": "thinking-signature"}}),
    ], "\n").unwrap());
    let d = get_codex_session_context_from_home(&h.root, &sid).unwrap();
    let mut req3 = req_from(&d);
    req3.message_updates = Some(vec![upd_edit(line_for(&d, "reasoning"), "Edited thinking")]);
    save_codex_session_context_from_home(&h.root, req3).unwrap();
    let u = get_codex_session_context_from_home(&h.root, &sid).unwrap();
    let r = u.messages.iter().find(|m| m.role == "reasoning").unwrap();
    assert_eq!((r.content.as_str(), r.signature_stripped), ("Edited thinking", Some(true)));
    let s3 = fs::read_to_string(&rollout).unwrap();
    assert!(s3.contains("\"thinking\":\"Edited thinking\"") && !s3.contains("Original thinking") && !s3.contains("thinking-signature"));

    // Reasoning shapes read + rewrite
    for (val, expected) in [
        (json!({"summary_text":["a","b"],"raw_content":["raw"]}), "a\nb"),
        (json!({"summary_text":[],"raw_content":["raw"]}), "raw"),
        (json!({"summary":[{"type":"summary_text","text":"summary"}],"content":[]}), "summary"),
        (json!({"summary":[],"content":[{"type":"text","text":"content"}]}), "content"),
    ] {
        assert_eq!(extract_reasoning_text(&val), expected);
        let mut item = val.as_object().unwrap().clone();
        item.insert("id".into(), json!("r"));
        rewrite_event_item_text(&mut item, TrackedItemKind::Reasoning, "edited🙂");
        assert_eq!((&item["summary_text"], &item["raw_content"], &item["id"]), (&json!(["edited🙂"]), &json!([]), &json!("r")));
    }
}

#[test]
fn role_change_guard_no_rollout_cursor_turn_summaries_and_multi_assistant() {
    // Role-only change cannot blank projected text
    let f = ContextFixture::seed("context-role-only");
    let before = fs::read_to_string(&f.rollout).unwrap();
    let err = f.save_updates(vec![CodexSessionMessageUpdate { line_number: line_for(&f.get(), "assistant"), role: Some("user".into()), content: None, deleted: None }]).unwrap_err();
    assert!(err.contains("cannot change the message role") && fs::read_to_string(&f.rollout).unwrap() == before);
    assert!(f.item_json(ContextFixture::AGENT_ID).contains("\"text\":\"Answer\""));

    // Metadata save without rollout keeps projection cursor untouched
    let h = TestCodexHome::new("context-no-rollout-cursor");
    let sid = dyn_id();
    h.exec("state_5.sqlite", "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT, cwd TEXT, model_provider TEXT, archived INTEGER, updated_at_ms INTEGER); CREATE TABLE local_thread_catalog (thread_id TEXT PRIMARY KEY, display_title TEXT, cwd TEXT, model_provider TEXT, source_updated_at REAL);");
    h.exec_params("state_5.sqlite", "INSERT INTO threads VALUES (?1, ?2, 'Original Title', '/old', 'openai', 0, 100)", rusqlite::params![&sid, h.path("sessions/missing.jsonl").to_string_lossy().as_ref()]);
    h.exec_params("state_5.sqlite", "INSERT INTO local_thread_catalog VALUES (?1, 'Original Title', '/old', 'openai', 1.0)", [&sid]);
    h.exec("thread_history_no_rollout.sqlite", "CREATE TABLE thread_items (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, item_id TEXT NOT NULL, item_type TEXT NOT NULL, item_json TEXT NOT NULL); CREATE TABLE thread_turns (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, first_user_item_id TEXT, final_agent_item_id TEXT); CREATE TABLE thread_history_projection_state (thread_id TEXT PRIMARY KEY, next_rollout_byte_offset INTEGER NOT NULL, next_rollout_ordinal INTEGER NOT NULL);");
    h.exec_params("thread_history_no_rollout.sqlite", "INSERT INTO thread_history_projection_state VALUES (?1, 100, 9)", [&sid]);
    let d = get_codex_session_context_from_home(&h.root, &sid).unwrap();
    save_codex_session_context_from_home(&h.root, SaveCodexSessionContextRequest { title: Some("Renamed Title".into()), ..req_from(&d) }).unwrap();
    assert_eq!(h.query::<(i64, i64)>("thread_history_no_rollout.sqlite", "SELECT next_rollout_byte_offset, next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1", [&sid], |r| Ok((r.get(0)?, r.get(1)?))), (100, 9));
    assert_eq!(h.query::<String>("state_5.sqlite", "SELECT title FROM threads WHERE id = ?1", [&sid], |r| r.get(0)), "Renamed Title");

    // Added messages update turn summary IDs
    let f2 = ContextFixture::seed("context-added-turn-summary");
    f2.h_exec("INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status) VALUES (?1, 'turn-fixture', 1, 'completed')", [&f2.id]);
    f2.save(SaveCodexSessionContextRequest { new_messages: Some(vec![new_msg("user", "Follow-up question"), new_msg("assistant", "Follow-up answer")]), ..req_from(&f2.get()) }).unwrap();
    let (uid, aid): (Option<String>, Option<String>) = f2.home.query("thread_history_1.sqlite", "SELECT first_user_item_id, final_agent_item_id FROM thread_turns WHERE thread_id = ?1 AND turn_id = 'turn-fixture'", [&f2.id], |r| Ok((r.get(0)?, r.get(1)?)));
    assert!(f2.item_json(&uid.unwrap()).contains("Follow-up question") && f2.item_json(&aid.unwrap()).contains("Follow-up answer"));

    // Deleting final assistant restores previous SQLite summary
    let f3 = ContextFixture::seed("audit-final-agent-summary");
    let mut recs = parse_records(&fs::read(&f3.rollout).unwrap(), &f3.id);
    recs[8]["ordinal"] = json!(10);
    recs[8]["payload"]["last_agent_message"] = json!("Second answer");
    recs.splice(8..8, [j_msg("assistant", "Second answer", Some(("turn-fixture", "second")), Some(8)), j_ev_agent(&f3.id, "turn-fixture", "second", "Second answer", Some(9))]);
    let orig3 = serialize_jsonl(&recs, "\n").unwrap();
    fs::write(&f3.rollout, &orig3).unwrap();
    f3.h_exec("INSERT INTO thread_items VALUES (?1,'turn-fixture','second',9,1500,?2,'agentMessage',0,1500,1500)", rusqlite::params![&f3.id, json!({"type":"agentMessage","id":"second","text":"Second answer"}).to_string()]);
    f3.h_exec("INSERT INTO thread_turns (thread_id,turn_id,rollout_ordinal,status,final_agent_item_id) VALUES (?1,'turn-fixture',1,'completed','second')", [&f3.id]);
    f3.h_exec("UPDATE thread_history_projection_state SET next_rollout_byte_offset=?1, next_rollout_ordinal=11 WHERE thread_id=?2", rusqlite::params![orig3.len() as i64, &f3.id]);
    f3.save_updates(vec![upd_del(8)]).unwrap();
    assert_eq!(f3.home.query::<Option<String>>("thread_history_1.sqlite", "SELECT final_agent_item_id FROM thread_turns WHERE thread_id=?1", [&f3.id], |r| r.get(0)).as_deref(), Some(ContextFixture::AGENT_ID));

    // Same-turn assistant edits resolve last_agent_message deterministically
    let h4 = TestCodexHome::new("context-last-agent");
    let sid4 = dyn_id();
    let rollout4 = h4.write(&format!("sessions/rollout-{sid4}.jsonl"), serialize_jsonl(&[
        json!({"ordinal": 0, "type": "session_meta", "payload": {"id": sid4, "title": "Two answers"}}),
        j_start("t", Some(1)),
        j_msg("assistant", "First answer", Some(("t", "a1")), Some(2)), j_ev_agent(&sid4, "t", "a1", "First answer", Some(3)),
        j_msg("assistant", "Second answer", Some(("t", "a2")), Some(4)), j_ev_agent(&sid4, "t", "a2", "Second answer", Some(5)),
        j_complete("t", "Second answer", Some(6)),
    ], "\n").unwrap());
    let d4 = get_codex_session_context_from_home(&h4.root, &sid4).unwrap();
    let lines: Vec<_> = d4.messages.iter().filter(|m| m.role == "assistant").map(|m| m.line_number).collect();
    assert_eq!(lines.len(), 2);
    let mut req4 = req_from(&d4);
    req4.message_updates = Some(vec![upd_edit(lines[0], "First edited"), upd_edit(lines[1], "Second edited")]);
    save_codex_session_context_from_home(&h4.root, req4).unwrap();
    let s4 = fs::read_to_string(&rollout4).unwrap();
    assert!(s4.contains("\"last_agent_message\":\"Second edited\"") && !s4.contains("\"last_agent_message\":\"First edited\"") && s4.matches("Second edited").count() == 3);
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum CanonicalUserInput {
    Text { text: String, #[serde(default)] text_elements: Vec<Value> },
}

#[test]
fn regression_user_edit_and_append_official_event_schema() {
    let base = |id: &str| vec![j_meta(id, None), j_start("turn", None), j_msg("user", "old", None, None), j_ev_user(id, "turn", "user", "old", None)];
    let img = json!({"type":"image","image_url":"https://example.invalid/image.png"});
    for nl in ["\n", "\r\n"] {
        for text in ["edited", "中文🙂\nsecond line"] {
            let id = dyn_id();
            let mut orig = base(&id);
            orig[2]["metadata"] = json!({"retained_source":{"id":{"message_id":"user","turn_id":"turn"}}});
            orig[3]["payload"]["item"]["content"] = json!([{"type":"text","text":"old","text_elements":[{"byte_range":{"start":0,"end":3}}]}, img, {"type":"text","text":"other","text_elements":[]}]);
            let mut req = empty_req(&id, None);
            req.message_updates = Some(vec![upd_edit(2, text)]);
            let (saved, _) = build_updated_rollout(&serialize_jsonl(&orig, nl).unwrap(), &id, &req).unwrap();
            let recs = parse_records(&saved, &id);
            let content = &recs[3]["payload"]["item"]["content"];
            let CanonicalUserInput::Text { text: actual, text_elements } = serde_json::from_value(content[0].clone()).unwrap();
            assert_eq!((actual.as_str(), text_elements.is_empty(), &content[1], content.as_array().unwrap().len()), (text, true, &img, 2));
            assert_eq!((&recs[2]["payload"]["content"][0]["type"], &recs[2]["payload"]["content"][0]["text"]), (&json!("input_text"), &json!(text)));
        }
    }
    for role in ["user", "assistant"] {
        let id = dyn_id();
        let mut req = empty_req(&id, None);
        req.new_messages = Some(vec![new_msg(role, "new🙂")]);
        let (saved, _) = build_updated_rollout(&serialize_jsonl(&base(&id), "\n").unwrap(), &id, &req).unwrap();
        let recs = parse_records(&saved, &id);
        let content = &recs.iter().rev().find(|r| r["payload"]["type"] == "item_completed").unwrap()["payload"]["item"]["content"];
        assert_eq!(content[0]["text"], "new🙂");
        if role == "user" { assert!(serde_json::from_value::<Vec<CanonicalUserInput>>(content.clone()).is_ok()); }
        else { assert_eq!(content[0]["type"], "Text"); }
    }
}

#[test]
fn projection_preflight_covers_save_actions_and_cursor_states() {
    for action in ["metadata", "edit", "delete", "append"] {
        for state in ["complete", "partial", "wrong-bytes", "wrong-ordinal", "past-eof", "missing"] {
            let f = ContextFixture::seed("projection-preflight");
            let orig = fs::read(&f.rollout).unwrap();
            match state {
                "partial" => {
                    if action == "metadata" { f.home.exec_params("thread_history_1.sqlite", "DELETE FROM thread_items WHERE thread_id=?1", [&f.id]); }
                    f.home.exec("thread_history_1.sqlite", "UPDATE thread_history_projection_state SET next_rollout_byte_offset=0, next_rollout_ordinal=0");
                }
                "wrong-bytes" => { f.home.exec("thread_history_1.sqlite", "UPDATE thread_history_projection_state SET next_rollout_byte_offset=0"); }
                "wrong-ordinal" => { f.home.exec("thread_history_1.sqlite", "UPDATE thread_history_projection_state SET next_rollout_ordinal=0"); }
                "past-eof" => { f.home.exec("thread_history_1.sqlite", "UPDATE thread_history_projection_state SET next_rollout_byte_offset=next_rollout_byte_offset+1"); }
                "missing" => { f.home.exec("thread_history_1.sqlite", "DELETE FROM thread_history_projection_state"); }
                _ => {}
            }
            let (before_hist, before_state) = (fs::read(&f.history_db).unwrap(), fs::read(&f.state_db).unwrap());
            let ctx = f.get();
            let mut req = req_from(&ctx);
            match action {
                "metadata" => req.title = Some("Renamed🙂".into()),
                "append" => req.new_messages = Some(vec![new_msg("user", "new🙂")]),
                _ => req.message_updates = Some(vec![upd_opt(line_for(&ctx, "assistant"), Some("edited🙂"), Some(action == "delete"))]),
            }
            let res = f.save(req);
            if matches!(state, "complete" | "missing") {
                res.unwrap();
                let cur: Option<i64> = f.home.query_opt("thread_history_1.sqlite", "SELECT next_rollout_byte_offset FROM thread_history_projection_state", [], |r| r.get(0));
                assert_eq!(cur, (state != "missing").then(|| fs::metadata(&f.rollout).unwrap().len() as i64));
            } else {
                assert!(res.unwrap_err().contains("projection is incomplete or stale"));
                assert_eq!((fs::read(&f.rollout).unwrap(), fs::read(&f.history_db).unwrap(), fs::read(&f.state_db).unwrap()), (orig, before_hist, before_state));
                if state == "partial" && action == "metadata" {
                    assert_eq!((f.home.count("thread_history_1.sqlite", "thread_items"), f.home.query::<i64>("thread_history_1.sqlite", "SELECT next_rollout_byte_offset FROM thread_history_projection_state", [], |r| r.get(0))), (0, 0));
                }
            }
        }
    }
}

#[cfg(test)]
mod projection_regressions {
    use super::*;

    fn hist_db(name: &str) -> (TestCodexHome, PathBuf) {
        let h = TestCodexHome::new(name);
        let p = h.exec("history.sqlite", "CREATE TABLE thread_items (thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, item_id TEXT NOT NULL, rollout_ordinal INTEGER NOT NULL, created_at_ms INTEGER NOT NULL, item_json TEXT NOT NULL, item_type TEXT NOT NULL, updated_at_ordinal INTEGER NOT NULL, started_at_ms INTEGER, completed_at_ms INTEGER, PRIMARY KEY(thread_id,turn_id,item_id)); CREATE TABLE thread_turns (thread_id TEXT,turn_id TEXT,first_user_item_id TEXT,final_agent_item_id TEXT);");
        (h, p)
    }

    fn sync_hist(p: &PathBuf, sid: &str, plan: &RolloutSyncPlan) {
        sync_thread_history_projection_databases(std::slice::from_ref(p), sid, plan).unwrap();
    }

    fn strip_ordinals(records: &mut [Value], keep: bool) {
        if !keep { for r in records { r.as_object_mut().unwrap().remove("ordinal"); } }
    }

    #[test]
    fn appending_messages_preserves_turn_terminal_and_timing() {
        for explicit in [false, true] {
            for nl in ["\n", "\r\n"] {
                for terminal in [None, Some("task_complete"), Some("turn_aborted")] {
                    for started in [false, true] {
                        let mut orig = vec![j_meta("s", Some(0)), j_start("earlier", Some(10)), j_complete("earlier", "earlier", Some(20))];
                        if started { orig.push(j_start("t1", Some(30))); }
                        orig.extend([j_msg("assistant", "old", Some(("t1", "old")), Some(40)), j_ev_agent("s", "t1", "old", "old", Some(50))]);
                        if let Some(kind) = terminal {
                            orig.push(json!({"ordinal":60,"timestamp":"original-time","type":"event_msg","payload":{"type":kind,"turn_id":"t1","last_agent_message":"old","completed_at":123,"duration_ms":456,"reason":"interrupted"}}));
                        }
                        orig.push(json!({"ordinal":70,"type":"event_msg","payload":{"type":"token_count","info":{"total_tokens":99}}}));
                        strip_ordinals(&mut orig, explicit);
                        let old_term = orig.iter().find(|r| r["payload"]["type"] == terminal.unwrap_or("absent") && r["payload"]["turn_id"] == "t1").cloned();
                        let (saved, plan) = run_build(&orig, nl, "s", &req_new("s", vec![new_msg("user", "question"), new_msg("assistant", "first added"), new_msg("assistant", "last added")]));
                        let recs = parse_records(&saved, "s");
                        let terms: Vec<_> = recs.iter().enumerate()
                            .filter(|(_, r)| r["payload"]["turn_id"] == "t1" && matches!(r["payload"]["type"].as_str(), Some("task_complete" | "turn_aborted")))
                            .collect();
                        assert_eq!((terms.len(), &recs[2]), (usize::from(terminal.is_some()), &orig[2]));
                        if let Some(mut expected) = old_term {
                            if explicit { expected["ordinal"] = json!(66); }
                            if terminal == Some("task_complete") { expected["payload"]["last_agent_message"] = json!("last added"); }
                            assert_eq!(*terms[0].1, expected);
                            for item in &plan.new_items {
                                assert!(recs.iter().position(|r| r["payload"]["item"]["id"] == item.item_id).unwrap() < terms[0].0);
                            }
                        }
                        let ords: Vec<i64> = recs.iter().enumerate().map(|(i, r)| record_ordinal(r, i)).collect();
                        assert!(ords.windows(2).all(|p| p[0] < p[1]));
                        assert_eq!(plan.projection_cursor.unwrap().next_ordinal, ords.last().unwrap() + 1);
                        let pos = &plan.turn_positions["t1"];
                        assert_eq!(pos.end_ordinal.is_some(), terminal.is_some());
                        if let Some(&(idx, rec)) = terms.first() {
                            let end_off: i64 = saved.split_inclusive(|&b| b == b'\n').take(idx + 1).map(|l| l.len() as i64).sum();
                            assert_eq!((pos.end_ordinal, pos.end_byte_offset), (Some(record_ordinal(rec, idx)), Some(end_off)));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn tool_deletion_syncs_canonical_events_and_sqlite_without_task_started() {
        for started in [false, true] {
            for output_sel in [false, true] {
                for tool_type in ["CommandExecution", "FileChange", "DynamicToolCall", "McpToolCall"] {
                    let mut orig = vec![j_meta("s", Some(0))];
                    if started { orig.push(j_start("t1", Some(1))); }
                    let sel = orig.len() + usize::from(output_sel);
                    orig.extend([
                        json!({"type":"response_item","payload":{"type":"function_call","name":"fixture_tool","arguments":"{}","call_id":"call-1"}}),
                        json!({"type":"response_item","payload":{"type":"function_call_output","output":"output","call_id":"call-1"}}),
                        json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":tool_type,"id":"call-1"}}}),
                        json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":tool_type,"id":"keep"}}}),
                    ]);
                    let (saved, plan) = run_build(&orig, "\n", "s", &req_updates("s", vec![upd_del(sel)]));
                    assert!(!String::from_utf8(saved).unwrap().contains("call-1"));
                    let (h, p) = hist_db("tool-del");
                    for (t, turn, id) in [("s", "t1", "call-1"), ("s", "t1", "keep"), ("s", "other-turn", "call-1"), ("other-thread", "t1", "call-1")] {
                        h.exec_params("history.sqlite", "INSERT INTO thread_items VALUES (?1,?2,?3,1,1,'{}','commandExecution',0,1,1)", rusqlite::params![t, turn, id]);
                    }
                    sync_hist(&p, "s", &plan);
                    assert_eq!(h.count("history.sqlite", "thread_items"), 3);
                    assert_eq!(h.query::<i64>("history.sqlite", "SELECT COUNT(*) FROM thread_items WHERE thread_id='s' AND turn_id='t1' AND item_id='call-1'", [], |r| r.get(0)), 0);
                }
            }
        }
    }

    #[test]
    fn partial_assistant_edits_and_deletions_recompute_retained_summaries() {
        let orig = vec![
            j_meta("s", Some(0)), j_start("t1", Some(1)),
            j_msg("assistant", "A", Some(("t1", "a1")), Some(2)), j_ev_agent("s", "t1", "a1", "A", Some(3)),
            j_msg("assistant", "B", Some(("t1", "a2")), Some(4)), j_ev_agent("s", "t1", "a2", "B", Some(5)),
            j_complete("t1", "B", Some(6)), j_start("t2", Some(7)),
            j_msg("assistant", "C", Some(("t2", "a3")), Some(8)), j_ev_agent("s", "t2", "a3", "C", Some(9)),
            j_complete("t2", "C", Some(10)),
        ];
        for (lines, deleted, expected) in [
            (vec![2], None, json!("B")), (vec![2], Some(false), json!("B")), (vec![4], Some(false), json!("Edited")),
            (vec![2], Some(true), json!("B")), (vec![4], Some(true), json!("A")), (vec![2, 4], Some(true), Value::Null),
        ] {
            let (saved, _) = run_build(&orig, "\n", "s", &req_updates("s", lines.iter().map(|&l| upd_opt(l, Some("Edited"), deleted)).collect()));
            let recs = parse_records(&saved, "s");
            for (turn, text) in [("t1", expected.clone()), ("t2", json!("C"))] {
                let comp = recs.iter().find(|r| r["payload"]["type"] == "task_complete" && r["payload"]["turn_id"] == turn).unwrap();
                assert_eq!(comp["payload"]["last_agent_message"], text, "deleted={deleted:?}, lines={lines:?}");
            }
        }
    }

    #[test]
    fn unmatched_context_does_not_modify_another_message_or_its_projection() {
        for context_first in [true, false] {
            for edit_context in [true, false] {
                for deleted in [true, false] {
                    let texts = if context_first { ["extra context", "actual message"] } else { ["actual message", "extra context"] };
                    let orig = vec![
                        j_meta("s", Some(0)), j_start("t1", Some(1)),
                        j_msg("user", texts[0], None, None), j_msg("user", texts[1], None, None),
                        j_ev_user("s", "t1", "real", "actual message", None),
                    ];
                    let sel = if edit_context == context_first { 2 } else { 3 };
                    let untouched = orig[if sel == 2 { 3 } else { 2 }].clone();
                    let (saved, plan) = run_build(&orig, "\n", "s", &req_updates("s", vec![upd_opt(sel, (!deleted).then_some("edited"), Some(deleted))]));
                    let recs = parse_records(&saved, "s");
                    assert!(recs.iter().any(|r| r["payload"] == untouched["payload"]));
                    let canon = recs.iter().find(|r| r["payload"]["type"] == "item_completed");
                    if edit_context {
                        assert_eq!(canon.unwrap()["payload"], orig[4]["payload"]);
                        assert!(plan.updated_items.is_empty() && plan.deleted_item_keys.is_empty());
                    } else if deleted {
                        assert!(canon.is_none() && plan.deleted_item_keys.contains(&("real".into(), "t1".into())));
                    } else {
                        assert_eq!((&canon.unwrap()["payload"]["item"]["content"][0]["text"], plan.updated_items.len(), plan.updated_items[0].item_id.as_str()), (&json!("edited"), 1, "real"));
                    }
                    let (h, p) = hist_db("unmatched-ctx");
                    let raw = json!({"id":"real","type":"userMessage","content":[{"type":"text","text":"actual message"}]}).to_string();
                    h.exec_params("history.sqlite", "INSERT INTO thread_items VALUES ('s','t1','real',4,1,?1,'userMessage',0,1,1)", [&raw]);
                    sync_hist(&p, "s", &plan);
                    let proj: Option<String> = h.query_opt("history.sqlite", "SELECT item_json FROM thread_items WHERE item_id='real'", [], |r| r.get(0));
                    if edit_context { assert_eq!(proj.as_deref(), Some(raw.as_str())); }
                    else if deleted { assert!(proj.is_none()); }
                    else { assert_eq!(extract_content_text(&serde_json::from_str::<Value>(&proj.unwrap()).unwrap()["content"]), "edited"); }
                }
            }
        }
    }

    #[test]
    fn appended_item_ordinals_match_canonical_events_in_sqlite() {
        for (with_complete, explicit) in [(true, true), (false, false), (false, true)] {
            let mut orig = vec![j_meta("s", Some(0)), j_start("t1", Some(if with_complete { 1 } else { 40 }))];
            if with_complete { orig.push(j_complete("t1", "", Some(2))); }
            strip_ordinals(&mut orig, explicit);
            let msgs = if with_complete { vec![new_msg("user", "new")] } else { vec![new_msg("user", "new"), new_msg("assistant", "answer")] };
            let (saved, plan) = run_build(&orig, "\n", "s", &req_new("s", msgs));
            let recs = parse_records(&saved, "s");
            let (h, p) = hist_db("canonical-ordinals");
            sync_hist(&p, "s", &plan);
            for item in &plan.new_items {
                let (pos, rec) = recs.iter().enumerate().find(|(_, r)| r["payload"]["item"]["id"] == item.item_id).unwrap();
                let expected = record_ordinal(rec, pos);
                let actual: i64 = h.query("history.sqlite", "SELECT rollout_ordinal FROM thread_items WHERE item_id = ?1", [&item.item_id], |r| r.get(0));
                assert_eq!(actual, expected);
                assert!(expected < plan.projection_cursor.unwrap().next_ordinal);
            }
        }
    }

    #[test]
    fn duplicate_item_ids_are_scoped_to_their_turn() {
        for deleted in [false, true] {
            let sid = dyn_id();
            let item_id = format!("item-{sid}");
            let orig = vec![
                j_meta(&sid, Some(0)),
                j_start("t1", Some(1)), j_msg("assistant", "first", Some(("t1", &item_id)), Some(2)), j_ev_agent(&sid, "t1", &item_id, "first", Some(3)), j_complete("t1", "first", Some(4)),
                j_start("t2", Some(5)), j_msg("assistant", "second", Some(("t2", &item_id)), Some(6)), j_ev_agent(&sid, "t2", &item_id, "second", Some(7)), j_complete("t2", "second", Some(8)),
            ];
            let (saved, plan) = run_build(&orig, "\n", &sid, &req_updates(&sid, vec![upd_opt(6, Some("edited second"), Some(deleted))]));
            let (h, p) = hist_db("dup-item-id");
            for (turn, text, ord) in [("t1", "first", 3), ("t2", "second", 7)] {
                h.exec_params("history.sqlite", "INSERT INTO thread_items VALUES (?1,?2,?3,?4,1,?5,'agentMessage',0,1,1)", rusqlite::params![&sid, turn, &item_id, ord, json!({"type":"agentMessage","id":item_id,"text":text}).to_string()]);
                h.exec_params("history.sqlite", "INSERT INTO thread_turns VALUES (?1,?2,NULL,?3)", rusqlite::params![&sid, turn, &item_id]);
            }
            sync_hist(&p, &sid, &plan);
            assert!(item_json_for_turn(&p, &sid, "t1", &item_id).contains("first"));
            assert_eq!(h.query::<String>("history.sqlite", "SELECT final_agent_item_id FROM thread_turns WHERE turn_id = 't1'", [], |r| r.get(0)), item_id);
            if deleted {
                assert_eq!(h.query::<i64>("history.sqlite", "SELECT COUNT(*) FROM thread_items WHERE turn_id = 't2'", [], |r| r.get(0)), 0);
            } else {
                assert!(item_json_for_turn(&p, &sid, "t2", &item_id).contains("edited second") && String::from_utf8(saved).unwrap().contains("edited second"));
            }
        }
    }

    #[test]
    fn rewritten_rollouts_keep_all_projection_positions_in_sync() {
        for explicit in [false, true] {
            for nl in ["\n", "\r\n"] {
                for action in ["metadata", "edit", "delete", "append"] {
                    let sid = dyn_id();
                    let (first_id, second_id, tool_id) = (format!("first-{sid}"), format!("second-{sid}"), format!("tool-{sid}"));
                    let mut orig = vec![
                        json!({"ordinal":0,"type":"session_meta","payload":{"id":sid,"title":"old"}}),
                        j_start("t1", Some(10)), j_msg("assistant", "first", Some(("t1", &first_id)), Some(20)), j_ev_agent(&sid, "t1", &first_id, "first", Some(30)), j_complete("t1", "first", Some(40)),
                        j_start("t2", Some(50)), j_msg("assistant", "second", Some(("t2", &second_id)), Some(60)), j_ev_agent(&sid, "t2", &second_id, "second", Some(70)),
                        json!({"ordinal":75,"type":"event_msg","payload":{"type":"item_completed","turn_id":"t2","item":{"id":tool_id,"type":"ShellToolCall","status":"completed"}}}),
                        j_complete("t2", "second", Some(80)),
                    ];
                    strip_ordinals(&mut orig, explicit);
                    let req = match action {
                        "metadata" => SaveCodexSessionContextRequest { title: Some("元数据🙂: a longer title".into()), ..empty_req(&sid, None) },
                        "edit" | "delete" => req_updates(&sid, vec![upd_opt(2, Some("edited🙂 longer message"), Some(action == "delete"))]),
                        _ => req_new(&sid, vec![new_msg("assistant", "added")]),
                    };
                    let (saved, plan) = run_build(&orig, nl, &sid, &req);
                    let (h, p) = hist_db("projection-positions");
                    h.exec("history.sqlite", "ALTER TABLE thread_turns ADD COLUMN rollout_ordinal INTEGER; ALTER TABLE thread_turns ADD COLUMN rollout_byte_offset INTEGER; ALTER TABLE thread_turns ADD COLUMN rollout_end_ordinal INTEGER; ALTER TABLE thread_turns ADD COLUMN rollout_end_byte_offset INTEGER; CREATE TABLE thread_history_projection_state (thread_id TEXT PRIMARY KEY, next_rollout_byte_offset INTEGER, next_rollout_ordinal INTEGER);");
                    let cur0 = plan.original_projection_cursor.unwrap();
                    h.exec_params("history.sqlite", "INSERT INTO thread_history_projection_state VALUES (?1, ?2, ?3)", rusqlite::params![&sid, cur0.byte_offset, cur0.next_ordinal]);
                    for (turn, id, ord) in [("t1", &first_id, 30), ("t2", &second_id, 70)] {
                        h.exec_params("history.sqlite", "INSERT INTO thread_items VALUES (?1,?2,?3,?4,1,?5,'agentMessage',0,1,1)", rusqlite::params![&sid, turn, id, ord, json!({"type":"agentMessage","text":id}).to_string()]);
                        h.exec_params("history.sqlite", "INSERT INTO thread_turns (thread_id,turn_id,rollout_ordinal,rollout_byte_offset,rollout_end_ordinal,rollout_end_byte_offset) VALUES (?1,?2,999,999,999,999)", rusqlite::params![&sid, turn]);
                    }
                    h.exec_params("history.sqlite", "INSERT INTO thread_items VALUES (?1,'t2',?2,75,1,?3,'commandExecution',0,1,1)", rusqlite::params![&sid, &tool_id, json!({"id":tool_id,"type":"commandExecution"}).to_string()]);
                    sync_hist(&p, &sid, &plan);

                    let lines: Vec<_> = saved.split_inclusive(|&b| b == b'\n').collect();
                    let parsed: Vec<Value> = lines.iter().map(|l| serde_json::from_slice(l).unwrap()).collect();
                    let mut last_comp = HashMap::new();
                    for (i, r) in parsed.iter().enumerate() {
                        if r["payload"]["type"] == "task_complete" { last_comp.insert(r["payload"]["turn_id"].as_str().unwrap(), i); }
                    }
                    let (mut off, mut next_ord, mut completed_items) = (0i64, 0i64, 0i64);
                    for (i, (line, r)) in lines.iter().zip(&parsed).enumerate() {
                        let ord = record_ordinal(r, i);
                        next_ord = next_ord.max(ord + 1);
                        let (ev, turn) = (str_field(&r["payload"], "type"), str_field(&r["payload"], "turn_id"));
                        if ev == "task_started" {
                            assert_eq!(h.query::<(i64, i64)>("history.sqlite", "SELECT rollout_ordinal, rollout_byte_offset FROM thread_turns WHERE turn_id=?1", [turn], |r| Ok((r.get(0)?, r.get(1)?))), (ord, off));
                        } else if ev == "task_complete" && last_comp.get(turn) == Some(&i) {
                            assert_eq!(h.query::<(i64, i64)>("history.sqlite", "SELECT rollout_end_ordinal, rollout_end_byte_offset FROM thread_turns WHERE turn_id=?1", [turn], |r| Ok((r.get(0)?, r.get(1)?))), (ord, off + line.len() as i64));
                        } else if ev == "item_completed" {
                            let iid = r["payload"]["item"]["id"].as_str().unwrap();
                            assert_eq!(h.query::<i64>("history.sqlite", "SELECT rollout_ordinal FROM thread_items WHERE thread_id=?1 AND turn_id=?2 AND item_id=?3", rusqlite::params![&sid, turn, iid], |r| r.get(0)), ord);
                            completed_items += 1;
                        }
                        off += line.len() as i64;
                    }
                    assert_eq!(h.query::<(i64, i64)>("history.sqlite", "SELECT next_rollout_byte_offset, next_rollout_ordinal FROM thread_history_projection_state", [], |r| Ok((r.get(0)?, r.get(1)?))), (saved.len() as i64, next_ord));
                    assert_eq!(h.count("history.sqlite", "thread_items"), completed_items);
                }
            }
        }
    }

    #[test]
    fn open_and_interrupted_turn_positions_and_user_mixed_content() {
        for terminal in [None, Some("turn_aborted")] {
            let sid = dyn_id();
            let mut recs = vec![j_meta(&sid, None), j_start("t1", Some(10))];
            if let Some(ev) = terminal { recs.push(json!({"ordinal":20,"type":"event_msg","payload":{"type":ev,"turn_id":"t1"}})); }
            let (saved, plan) = run_build(&recs, "\r\n", &sid, &SaveCodexSessionContextRequest { title: Some("a longer title🙂".into()), ..empty_req(&sid, None) });
            let (h, p) = hist_db("turn-terminal");
            h.exec("history.sqlite", "ALTER TABLE thread_turns ADD COLUMN rollout_byte_offset INTEGER; ALTER TABLE thread_turns ADD COLUMN rollout_end_ordinal INTEGER; ALTER TABLE thread_turns ADD COLUMN rollout_end_byte_offset INTEGER;");
            h.exec_params("history.sqlite", "INSERT INTO thread_turns (thread_id,turn_id,rollout_byte_offset,rollout_end_ordinal,rollout_end_byte_offset) VALUES (?1,'t1',999,999,999)", [&sid]);
            sync_hist(&p, &sid, &plan);
            let pos: (i64, Option<i64>, Option<i64>) = h.query("history.sqlite", "SELECT rollout_byte_offset, rollout_end_ordinal, rollout_end_byte_offset FROM thread_turns", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
            let first_len = saved.split_inclusive(|&b| b == b'\n').next().unwrap().len() as i64;
            assert_eq!(pos, (first_len, terminal.map(|_| 20), terminal.map(|_| saved.len() as i64)));
        }

        let (img, audio) = (json!({"type":"image","url":"fixture-image"}), json!({"type":"audio","data":"fixture-audio"}));
        for content in [
            json!([{"type":"text","text":"old"}, img.clone(), audio.clone()]),
            json!([img.clone(), {"type":"text","text":"first"}, {"type":"text","text":"second"}, audio.clone()]),
            json!([img.clone(), audio.clone()]),
        ] {
            let sid = dyn_id();
            let (h, p) = hist_db("user-mixed");
            h.exec_params("history.sqlite", "INSERT INTO thread_items VALUES (?1,'t1','user-1',2,1,?2,'userMessage',0,1,1)", rusqlite::params![&sid, json!({"type":"userMessage","id":"user-1","clientId":"keep","content":content}).to_string()]);
            let plan = RolloutSyncPlan { updated_items: vec![RolloutItemSync { item_id: "user-1".into(), turn_id: "t1".into(), item_type: "userMessage".into(), text: "new text🙂".into() }], ..Default::default() };
            sync_hist(&p, &sid, &plan);
            let item: Value = serde_json::from_str(&item_json_for_turn(&p, &sid, "t1", "user-1")).unwrap();
            assert_eq!((extract_content_text(&item["content"]).as_str(), &item["clientId"]), ("new text🙂", &json!("keep")));
            let parts = item["content"].as_array().unwrap();
            assert_eq!(parts.iter().filter(|p| p.get("text").is_none()).cloned().collect::<Vec<_>>(), vec![img.clone(), audio.clone()]);
            assert_eq!(parts.iter().find(|p| p.get("text").is_some()).unwrap()["type"], "text");
        }
    }

    #[test]
    fn deleted_summary_items_follow_official_phase_and_status_rules() {
        for status in ["completed", "interrupted", "failed", "inProgress", "legacy"] {
            for phase in [None, Some("final_answer"), Some("commentary"), Some("absent")] {
                for earlier_final in [false, true] {
                    let (h, p) = hist_db("summary-selection");
                    if status != "legacy" { h.exec("history.sqlite", "ALTER TABLE thread_turns ADD COLUMN status TEXT"); }
                    h.exec("history.sqlite", "INSERT INTO thread_turns (thread_id,turn_id,first_user_item_id,final_agent_item_id) VALUES ('s','t1','gone-user','gone-agent'),('s','other','sentinel','sentinel'),('other','t1','sentinel','sentinel')");
                    if status != "legacy" { h.exec_params("history.sqlite", "UPDATE thread_turns SET status=?1", [status]); }
                    let mut items = vec![("gone-user", 0, "userMessage", None), ("user-first", 10, "userMessage", None), ("user-second", 20, "userMessage", None), ("gone-agent", 50, "agentMessage", Some("final_answer"))];
                    if earlier_final { items.push(("earlier-final", 30, "agentMessage", Some("final_answer"))); }
                    if phase != Some("absent") { items.push(("retained-agent", 40, "agentMessage", phase)); }
                    for (id, ord, kind, ph) in items {
                        h.exec_params("history.sqlite", "INSERT INTO thread_items VALUES ('s','t1',?1,?2,1,?3,?4,0,1,1)", rusqlite::params![id, ord, json!({"id":id,"type":kind,"phase":ph}).to_string(), kind]);
                    }
                    let plan = RolloutSyncPlan { deleted_item_keys: [("gone-user".into(), "t1".into()), ("gone-agent".into(), "t1".into())].into(), ..Default::default() };
                    sync_hist(&p, "s", &plan);
                    let actual: (Option<String>, Option<String>) = h.query("history.sqlite", "SELECT first_user_item_id, final_agent_item_id FROM thread_turns WHERE thread_id='s' AND turn_id='t1'", [], |r| Ok((r.get(0)?, r.get(1)?)));
                    let expected = if phase == Some("final_answer") { Some("retained-agent") }
                        else if earlier_final { Some("earlier-final") }
                        else if phase.is_none() && status != "inProgress" { Some("retained-agent") }
                        else { None };
                    assert_eq!((actual.0.as_deref(), actual.1.as_deref()), (Some("user-first"), expected), "status={status}, phase={phase:?}, earlier_final={earlier_final}");
                    assert_eq!(h.query::<i64>("history.sqlite", "SELECT COUNT(*) FROM thread_turns WHERE final_agent_item_id='sentinel' AND first_user_item_id='sentinel'", [], |r| r.get(0)), 2);
                }
            }
        }
    }
}

#[test]
fn zstd_rollout_context_get_and_save_workflow() {
    let h = TestCodexHome::new("context-zstd");
    let sid = dyn_id();
    let plain = serialize_jsonl(
        &[
            json!({"ordinal":0,"type":"session_meta","payload":{"id":sid,"title":"Compressed Title","cwd":"/repo","model_provider":"openai"}}),
            json!({"ordinal":1,"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Hello zstd"}]}}),
            json!({"ordinal":2,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Hi there"}]}}),
        ],
        "\n",
    )
    .unwrap();
    let zst_bytes = encode_rollout_bytes(&plain, true, "seed").unwrap();
    let zst_path = h.write(&format!("sessions/2026/10/20/rollout-2026-10-20T00-00-00-{sid}.jsonl.zst"), &zst_bytes);
    let stored_jsonl = zst_path.to_string_lossy().trim_end_matches(".zst").to_string();

    h.exec(
        "state_5.sqlite",
        "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, title TEXT, cwd TEXT, model_provider TEXT, archived INTEGER, updated_at INTEGER, updated_at_ms INTEGER);",
    );
    h.exec_params(
        "state_5.sqlite",
        "INSERT INTO threads VALUES (?1, ?2, 'Compressed Title', '/repo', 'openai', 0, 1, 1000)",
        rusqlite::params![&sid, &stored_jsonl],
    );

    let detail = get_codex_session_context_from_home(&h.root, &sid).unwrap();
    assert_eq!(detail.title, "Compressed Title");
    assert_eq!(detail.messages.len(), 2);
    assert!(detail.raw_jsonl_available);
    assert!(detail.raw_jsonl.as_deref().unwrap().contains("Hello zstd"));

    let save = save_codex_session_context_from_home(
        &h.root,
        SaveCodexSessionContextRequest {
            title: Some("Edited Zstd".into()),
            model_provider: Some("cpa-gui".into()),
            message_updates: Some(vec![upd_edit(line_for(&detail, "assistant"), "Updated answer")]),
            ..req_from(&detail)
        },
    )
    .unwrap();
    assert!(save.success);

    let raw_after = fs::read(&zst_path).unwrap();
    assert!(raw_after.starts_with(&crate::rollout::ZSTD_MAGIC));
    let (plain_after, was_zst) = decode_rollout_bytes(&raw_after, true, "verify").unwrap();
    assert!(was_zst);
    let text_after = String::from_utf8(plain_after).unwrap();
    assert!(text_after.contains("Updated answer") && text_after.contains("cpa-gui"));
    let db_path_after: String = h.query(
        "state_5.sqlite",
        "SELECT rollout_path FROM threads WHERE id = ?1",
        [&sid],
        |r| r.get(0),
    );
    assert!(db_path_after.ends_with(".jsonl"), "expected logical .jsonl path in sqlite, got {db_path_after}");
}
