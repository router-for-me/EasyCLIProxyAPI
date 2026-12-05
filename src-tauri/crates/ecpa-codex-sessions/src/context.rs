use super::*;
use rusqlite::OptionalExtension;
use std::fs::OpenOptions;
use std::io::Write;

const MAX_RAW_JSONL_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GetCodexSessionContextRequest {
    pub(crate) session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionMessageItem {
    pub(crate) id: String,
    pub(crate) line_number: usize,
    pub(crate) role: String,
    pub(crate) timestamp: Option<String>,
    pub(crate) content: String,
    pub(crate) raw_type: String,
    pub(crate) model: Option<String>,
    pub(crate) call_id: Option<String>,
    #[serde(default)]
    pub(crate) signature_stripped: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionContextStats {
    pub(crate) total_lines: usize,
    pub(crate) message_count: usize,
    pub(crate) user_message_count: usize,
    pub(crate) assistant_message_count: usize,
    pub(crate) tool_count: usize,
    #[serde(default)]
    pub(crate) reasoning_count: usize,
    pub(crate) file_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionContextDetail {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) cwd: String,
    pub(crate) model_provider: String,
    pub(crate) model: Option<String>,
    pub(crate) archived: bool,
    pub(crate) updated_at_ms: Option<i64>,
    pub(crate) rollout_path: Option<String>,
    pub(crate) database_path: Option<String>,
    pub(crate) messages: Vec<CodexSessionMessageItem>,
    pub(crate) stats: CodexSessionContextStats,
    pub(crate) raw_jsonl: Option<String>,
    pub(crate) raw_jsonl_available: bool,
    pub(crate) rollout_sha256: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionMessageUpdate {
    pub(crate) line_number: usize,
    pub(crate) role: Option<String>,
    pub(crate) content: Option<String>,
    pub(crate) deleted: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexSessionNewMessage {
    pub(crate) role: String,
    pub(crate) content: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveCodexSessionContextRequest {
    pub(crate) session_id: String,
    pub(crate) expected_rollout_sha256: Option<String>,
    pub(crate) title: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) model_provider: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) archived: Option<bool>,
    pub(crate) message_updates: Option<Vec<CodexSessionMessageUpdate>>,
    pub(crate) new_messages: Option<Vec<CodexSessionNewMessage>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveCodexSessionContextResult {
    pub(crate) success: bool,
    pub(crate) session_id: String,
    pub(crate) backup_path: Option<String>,
    pub(crate) message: String,
}
#[derive(Debug, Clone, Default)]
struct RolloutItemSync {
    item_id: String,
    turn_id: String,
    item_type: String,
    text: String,
}

#[derive(Debug, Clone, Default)]
struct RolloutSyncPlan {
    updated_items: Vec<RolloutItemSync>,
    deleted_item_keys: HashSet<(String, String)>,
    new_items: Vec<RolloutItemSync>,
    /// `None` when no rollout was rewritten, so an existing projection cursor is
    /// left untouched instead of being reset to zero.
    projection_cursor: Option<RolloutProjectionCursor>,
    original_projection_cursor: Option<RolloutProjectionCursor>,
    /// Fallback ordinal for a projected item without a canonical rollout copy.
    appended_ordinal: i64,
    /// Rollout ordinal each projected item already carries, so the local history
    /// rows keep the position the rollout stores instead of a re-sequenced line
    /// number.
    item_ordinals: HashMap<(String, String), i64>,
    turn_positions: HashMap<String, RolloutTurnPosition>,
}

#[derive(Debug, Clone)]
struct RolloutTurnPosition {
    ordinal: i64,
    byte_offset: i64,
    end_ordinal: Option<i64>,
    end_byte_offset: Option<i64>,
    status: &'static str,
    started_at: Option<i64>,
    completed_at: Option<i64>,
    duration_ms: Option<i64>,
    error_json: Option<String>,
    root_turn_id: Option<String>,
}

/// Byte offset and next ordinal the local history projection must resume from
/// after a rollout rewrite.
#[derive(Debug, Clone, Copy)]
struct RolloutProjectionCursor {
    byte_offset: i64,
    next_ordinal: i64,
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn get_codex_session_context(
    app: ecpa_runtime::runtime::AppHandle,
    request: GetCodexSessionContextRequest,
) -> Result<CodexSessionContextDetail, String> {
    let user_home = app
        .path()
        .home_dir()
        .map_err(|error| format!("Failed to get user directory: {error}"))?;
    let codex_home = resolve_codex_home(&user_home);
    ecpa_runtime::runtime::async_runtime::spawn_blocking(move || {
        get_codex_session_context_from_home(&codex_home, &request.session_id)
    })
    .await
    .map_err(|error| format!("Failed to read Codex session context: {error}"))?
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn save_codex_session_context(
    app: ecpa_runtime::runtime::AppHandle,
    request: SaveCodexSessionContextRequest,
) -> Result<SaveCodexSessionContextResult, String> {
    let user_home = app
        .path()
        .home_dir()
        .map_err(|error| format!("Failed to get user directory: {error}"))?;
    let codex_home = resolve_codex_home(&user_home);
    ecpa_runtime::runtime::async_runtime::spawn_blocking(move || {
        save_codex_session_context_from_home(&codex_home, request)
    })
    .await
    .map_err(|error| format!("Failed to save Codex session context: {error}"))?
}

#[ecpa_macros::ecpa_command]
pub(crate) async fn open_codex_session_rollout(
    app: ecpa_runtime::runtime::AppHandle,
    request: GetCodexSessionContextRequest,
) -> Result<(), String> {
    let user_home = app
        .path()
        .home_dir()
        .map_err(|error| format!("Failed to get user directory: {error}"))?;
    let codex_home = resolve_codex_home(&user_home);
    let session_id = validate_session_id(&normalize_thread_id(&request.session_id))?;
    let path = ecpa_runtime::runtime::async_runtime::spawn_blocking(move || {
        find_rollout_for_session(&codex_home, &session_id)?
            .ok_or_else(|| "This session has no rollout file to open".to_string())
    })
    .await
    .map_err(|error| format!("Failed to locate session rollout: {error}"))??;
    app.host()
        .open_path(&path)
        .map_err(|error| format!("Failed to open rollout with the default application: {error}"))
}

fn discover_thread_history_databases(codex_home: &Path) -> Vec<PathBuf> {
    let sqlite_home = resolve_sqlite_home(codex_home);
    let mut candidates = Vec::new();
    let scan_directories = [
        codex_home.to_path_buf(),
        sqlite_home.clone(),
        sqlite_home.join("sqlite"),
    ];
    for directory in scan_directories {
        if let Ok(entries) = fs::read_dir(&directory) {
            for entry in entries.flatten() {
                let candidate_path = entry.path();
                if candidate_path.is_file() && sqlite_candidate(&candidate_path) {
                    if let Some(file_name) = candidate_path.file_name().and_then(OsStr::to_str) {
                        if file_name.starts_with("thread_history")
                            && !candidates.contains(&candidate_path)
                        {
                            candidates.push(candidate_path);
                        }
                    }
                }
            }
        }
    }
    candidates.sort();
    candidates
}

fn acquire_session_writer_lock(codex_home: &Path, session_id: &str) -> Result<fs::File, String> {
    let lock_directory = codex_home.join("thread-writer-locks");
    ensure_context_path_in_home(codex_home, &lock_directory)?;
    fs::create_dir_all(&lock_directory).map_err(|error| {
        format!(
            "Failed to create session writer lock directory {}: {error}",
            lock_directory.display()
        )
    })?;
    // Codex coordinates lock-file cleanup and rollout publication before opening
    // the per-thread lock. Honor that same order to avoid locking a stale inode.
    let _coordination = acquire_context_lock_file(
        codex_home,
        &lock_directory.join(".coordination.lock"),
        "Codex writer coordination is busy. Retry after current writes finish",
    )?;
    let lock_path = lock_directory.join(format!("{session_id}.lock"));
    acquire_context_lock_file(
        codex_home, &lock_path,
        &format!("Session {session_id} is currently active. Close the session before editing its context"),
    )
}

fn acquire_context_lock_file(
    codex_home: &Path,
    lock_path: &Path,
    busy_message: &str,
) -> Result<fs::File, String> {
    ensure_context_path_in_home(codex_home, lock_path)?;
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
    {
        Ok(file) => file,
        Err(error) if is_locked_io_error(&error) => {
            return Err(busy_message.to_string());
        }
        Err(error) => {
            return Err(format!(
                "Failed to verify the session writer lock {}: {error}",
                lock_path.display()
            ));
        }
    };
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(busy_message.to_string()),
        Err(std::fs::TryLockError::Error(error)) if is_locked_io_error(&error) => {
            Err(busy_message.to_string())
        }
        Err(std::fs::TryLockError::Error(error)) => Err(format!(
            "Failed to verify the session writer lock {}: {error}",
            lock_path.display()
        )),
    }
}

fn validate_session_id(id: &str) -> Result<String, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err("Session ID cannot be empty".to_string());
    }
    if trimmed.len() > 128 {
        return Err("Session ID exceeds maximum length".to_string());
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains(':')
    {
        return Err("Session ID contains invalid path characters".to_string());
    }
    if !trimmed
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
    {
        return Err("Session ID contains disallowed characters".to_string());
    }
    Ok(trimmed.to_string())
}

fn extract_content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    parts.push(text);
                } else if let Some(text) = item.as_str() {
                    parts.push(text);
                }
            }
            parts.join("\n")
        }
        Value::Object(obj) => obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        _ => String::new(),
    }
}

fn extract_reasoning_text(payload: &Value) -> String {
    if let Some(text) = payload.get("thinking").and_then(Value::as_str) {
        return text.to_string();
    }
    for field in ["summary_text", "raw_content", "summary", "content"] {
        if let Some(value) = payload.get(field) {
            let text = extract_content_text(value);
            if !text.is_empty() {
                return text;
            }
        }
    }
    if payload.get("encrypted_content").is_some() {
        return String::from("[Encrypted reasoning block]");
    }
    String::new()
}

fn message_content_type(role: Option<&str>) -> &'static str {
    if role == Some("assistant") {
        "output_text"
    } else {
        "input_text"
    }
}

fn is_tool_response(payload_type: &str) -> bool {
    matches!(payload_type, "function_call" | "function_call_output")
        || payload_type.contains("tool")
}

fn update_content_text(content: &mut Value, new_text: &str, content_type: &str) {
    match content {
        Value::String(_) => {
            *content = Value::String(new_text.to_string());
        }
        Value::Array(arr) => {
            let original = std::mem::take(arr);
            let mut replacement = Vec::with_capacity(original.len());
            let mut updated = false;
            for mut item in original {
                if item.is_string() {
                    if updated {
                        continue;
                    }
                    replacement.push(json!(new_text));
                    updated = true;
                    continue;
                }
                if let Some(obj) = item.as_object_mut() {
                    if obj.contains_key("text") {
                        if updated {
                            continue;
                        }
                        obj.insert("text".to_string(), json!(new_text));
                        if obj.contains_key("text_elements") {
                            obj.insert("text_elements".to_string(), json!([]));
                        }
                        if obj.contains_key("type") {
                            obj.insert("type".to_string(), json!(content_type));
                        }
                        updated = true;
                    }
                }
                replacement.push(item);
            }
            if updated {
                *arr = replacement;
            } else {
                replacement.push(json!({"type": content_type, "text": new_text}));
                *arr = replacement;
            }
        }
        Value::Object(object) if object.contains_key("text") => {
            object.insert("text".to_string(), json!(new_text));
            if object.contains_key("text_elements") {
                object.insert("text_elements".to_string(), json!([]));
            }
            if object.contains_key("type") {
                object.insert("type".to_string(), json!(content_type));
            }
        }
        _ => {
            *content = json!([{"type": content_type, "text": new_text}]);
        }
    }
}

fn validate_raw_jsonl(raw_jsonl: &str, session_id: &str) -> Result<Vec<(usize, Value)>, String> {
    let mut records = Vec::new();
    let mut matching_session_meta = false;
    for (line_idx, line) in raw_jsonl.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let record = serde_json::from_str::<Value>(trimmed)
            .map_err(|error| format!("Validation error at line {}: {error}", line_idx + 1))?;
        if !record.is_object() {
            return Err(format!(
                "Validation error at line {}: Each JSONL record must be an object",
                line_idx + 1
            ));
        }
        if record.get("type").and_then(Value::as_str) == Some("session_meta") {
            let record_id = record
                .get("payload")
                .and_then(|payload| payload.get("id"))
                .and_then(Value::as_str);
            if record_id != Some(session_id) {
                return Err(format!(
                    "Validation error at line {}: session_meta belongs to a different session",
                    line_idx + 1
                ));
            }
            matching_session_meta = true;
        }
        records.push((line_idx, record));
    }
    if records.is_empty() {
        return Err("Raw JSONL cannot be empty".to_string());
    }
    if !matching_session_meta {
        return Err(format!(
            "Raw JSONL does not contain session_meta for session {session_id}"
        ));
    }
    Ok(records)
}

fn apply_rollout_metadata(record: &mut Value, request: &SaveCodexSessionContextRequest) {
    let record_type = record.get("type").and_then(Value::as_str);
    if record_type == Some("session_meta") {
        if let Some(payload) = record.get_mut("payload").and_then(Value::as_object_mut) {
            if let Some(title) = request.title.as_ref() {
                payload.insert("title".to_string(), json!(title));
            }
            if let Some(cwd) = request.cwd.as_ref() {
                payload.insert("cwd".to_string(), json!(cwd));
            }
            if let Some(provider) = request.model_provider.as_ref() {
                payload.insert("model_provider".to_string(), json!(provider));
            }
        }
    } else if record_type == Some("turn_context") {
        if let Some(payload) = record.get_mut("payload").and_then(Value::as_object_mut) {
            if let Some(cwd) = request.cwd.as_ref() {
                payload.insert("cwd".to_string(), json!(cwd));
            }
            if let Some(model) = request.model.as_ref() {
                payload.insert("model".to_string(), json!(model));
            }
        }
    } else if record_type == Some("event_msg") {
        if let Some(payload) = record.get_mut("payload").and_then(Value::as_object_mut) {
            if payload.get("type").and_then(Value::as_str) == Some("thread_settings_applied") {
                if let Some(thread_settings) = payload
                    .get_mut("thread_settings")
                    .and_then(Value::as_object_mut)
                {
                    for (key, value) in [
                        ("cwd", request.cwd.as_ref()),
                        ("model", request.model.as_ref()),
                        ("model_provider_id", request.model_provider.as_ref()),
                    ] {
                        if let Some(value) = value {
                            if thread_settings.contains_key(key) {
                                thread_settings.insert(key.to_string(), json!(value));
                            }
                        }
                    }
                }
            }
        }
    }
}

fn serialize_jsonl(records: &[Value], line_ending: &str) -> Result<Vec<u8>, String> {
    let mut output = String::new();
    for record in records {
        output.push_str(
            &serde_json::to_string(record)
                .map_err(|error| format!("Failed to serialize rollout record: {error}"))?,
        );
        output.push_str(line_ending);
    }
    Ok(output.into_bytes())
}

fn find_rollout_for_session(
    codex_home: &Path,
    session_id: &str,
) -> Result<Option<PathBuf>, String> {
    let (database_paths, _) = discover_database_paths(codex_home, false);
    for db_path in &database_paths {
        if let Ok(conn) = open_read_only(db_path) {
            if let Ok(true) = table_exists(&conn, "threads") {
                if let Ok(mut stmt) =
                    conn.prepare("SELECT rollout_path FROM threads WHERE id = ?1 LIMIT 1")
                {
                    if let Ok(mut rows) = stmt.query([session_id]) {
                        if let Ok(Some(row)) = rows.next() {
                            if let Ok(Some(path_str)) = row.get::<_, Option<String>>(0) {
                                let path = PathBuf::from(&path_str);
                                if let Some(validated) = validated_rollout_path(codex_home, &path)?
                                {
                                    return Ok(Some(validated));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Ok(rollout_files) = collect_rollout_files(codex_home) {
        for path in &rollout_files {
            if let Some(id) = rollout_thread_id_from_file_name(path) {
                if id == session_id {
                    return validated_rollout_path(codex_home, path);
                }
            }
        }
    }
    Ok(None)
}

fn prune_context_edit_backups(codex_home: &Path) -> Result<(), String> {
    let root = codex_home
        .join("backups_state")
        .join("easy-cli-proxy-api")
        .join("session-context-edits");
    if !root.is_dir() {
        return Ok(());
    }
    ensure_context_path_in_home(codex_home, &root)?;
    let mut directories = fs::read_dir(&root)
        .map_err(|error| format!("Failed to read context edit backup directory: {error}"))?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|file_type| file_type.is_dir()))
        .collect::<Vec<_>>();
    directories.sort_by_key(|entry| entry.file_name());
    let keep_count = 10;
    let remove_count = directories.len().saturating_sub(keep_count);
    for entry in directories.into_iter().take(remove_count) {
        let _ = fs::remove_dir_all(entry.path());
    }
    Ok(())
}

fn find_session_database_path(
    codex_home: &Path,
    session_id: &str,
) -> Result<Option<PathBuf>, String> {
    let (database_paths, warnings) = discover_database_paths(codex_home, false);
    if !warnings.is_empty() {
        return Err(format!(
            "Unable to safely inspect all Codex session databases; saving aborted: {}",
            warnings.join("; ")
        ));
    }
    let mut matches = Vec::new();
    for path in database_paths {
        let connection = open_read_only(&path)?;
        if !table_columns(&connection, "threads")?.contains("id") {
            continue;
        }
        let exists = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM threads WHERE id = ?1)",
                [session_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|error| {
                format!(
                    "Failed to locate session {session_id} in {}: {error}",
                    path.display()
                )
            })?
            != 0;
        if exists {
            matches.push(path);
        }
    }
    if matches.len() > 1 {
        return Err(format!(
            "Session {session_id} exists in multiple Codex databases; refusing an ambiguous update"
        ));
    }
    Ok(matches.pop())
}

fn rollout_archive_target(
    codex_home: &Path,
    current_path: &Path,
    archived: Option<bool>,
) -> Result<PathBuf, String> {
    let Some(archived) = archived else {
        return Ok(current_path.to_path_buf());
    };
    let archived_root = validated_session_root(codex_home, "archived_sessions")?;
    let sessions_root = validated_session_root(codex_home, "sessions")?;
    let current_is_archived = is_archived_rollout_path(codex_home, current_path);
    if archived == current_is_archived {
        return Ok(current_path.to_path_buf());
    }
    let file_name = current_path
        .file_name()
        .ok_or_else(|| format!("Rollout path has no file name: {}", current_path.display()))?;
    if archived {
        return Ok(archived_root.join(file_name));
    }
    let name = file_name.to_string_lossy();
    let date = name
        .strip_prefix("rollout-")
        .and_then(|value| value.get(..10))
        .filter(|value| {
            value
                .chars()
                .enumerate()
                .all(|(index, character)| match index {
                    4 | 7 => character == '-',
                    _ => character.is_ascii_digit(),
                })
        });
    let target_dir = date.map_or(sessions_root.clone(), |date| {
        sessions_root
            .join(&date[0..4])
            .join(&date[5..7])
            .join(&date[8..10])
    });
    Ok(target_dir.join(file_name))
}

fn is_archived_rollout_path(codex_home: &Path, path: &Path) -> bool {
    let Ok(archived_root) = fs::canonicalize(codex_home.join("archived_sessions")) else {
        return false;
    };
    path.starts_with(archived_root)
}

fn validated_session_root(codex_home: &Path, directory: &str) -> Result<PathBuf, String> {
    let home = fs::canonicalize(codex_home).map_err(|error| {
        format!(
            "Failed to resolve Codex home {}: {error}",
            codex_home.display()
        )
    })?;
    let root = codex_home.join(directory);
    match fs::symlink_metadata(&root) {
        Ok(_) => {
            let canonical = fs::canonicalize(&root).map_err(|error| {
                format!(
                    "Failed to resolve session directory {}: {error}",
                    root.display()
                )
            })?;
            if !canonical.starts_with(&home) {
                return Err(format!(
                    "Session directory {} resolves outside Codex home",
                    root.display()
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Failed to inspect session directory {}: {error}",
                root.display()
            ));
        }
    }
    Ok(root)
}

fn ensure_context_path_in_home(codex_home: &Path, path: &Path) -> Result<(), String> {
    let home = fs::canonicalize(codex_home)
        .map_err(|error| format!("Failed to resolve Codex home: {error}"))?;
    let mut ancestor = path;
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let canonical = fs::canonicalize(ancestor).map_err(|error| {
                    format!(
                        "Failed to resolve context path {}: {error}",
                        ancestor.display()
                    )
                })?;
                if !canonical.starts_with(&home) {
                    return Err(format!(
                        "Context path {} resolves outside Codex home",
                        path.display()
                    ));
                }
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| "Context path has no existing parent".to_string())?;
            }
            Err(error) => {
                return Err(format!(
                    "Failed to inspect context path {}: {error}",
                    ancestor.display()
                ))
            }
        }
    }
}

fn create_context_edit_backup(
    codex_home: &Path,
    session_id: &str,
    rollout_path: Option<&Path>,
    rollout_bytes: Option<&[u8]>,
    database_path: Option<&Path>,
    session_index_bytes: Option<&[u8]>,
    thread_history_databases: &[PathBuf],
) -> Result<PathBuf, String> {
    ensure_context_path_in_home(
        codex_home,
        &codex_home.join("backups_state/easy-cli-proxy-api/session-context-edits"),
    )?;
    let directory = create_operation_directory(codex_home, "session-context-edits", session_id)?;
    let mut rollout_backup = Value::Null;
    if let (Some(path), Some(bytes)) = (rollout_path, rollout_bytes) {
        let file_name = path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("rollout.jsonl");
        let relative = PathBuf::from("rollouts").join(file_name);
        let target = directory.join(&relative);
        fs::create_dir_all(target.parent().unwrap_or(&directory))
            .map_err(|error| format!("Failed to create context backup directory: {error}"))?;
        ecpa_runtime::write_bytes_atomically(&target, bytes)?;
        rollout_backup = json!({
            "originalPath": path.to_string_lossy(),
            "backupPath": relative.to_string_lossy().replace('\\', "/"),
            "sha256": sha256_hex(bytes)
        });
    }
    let mut database_backup = Value::Null;
    if let Some(path) = database_path {
        let connection = open_read_only(path)?;
        let mut tables = Map::new();
        for (table, key) in [("threads", "id"), ("local_thread_catalog", "thread_id")] {
            let rows = select_rows_if_supported(
                &connection,
                table,
                &[key],
                &format!("{key} = ?1"),
                &[&session_id],
            )?;
            if !rows.is_empty() {
                tables.insert(table.to_string(), Value::Array(rows));
            }
        }
        database_backup = json!({
            "databasePath": path.to_string_lossy(),
            "tables": tables
        });
        write_json_atomically(&directory.join("database-rows.json"), &database_backup)?;
    }
    if !thread_history_databases.is_empty() {
        let mut history_backups = Vec::new();
        for database_path in thread_history_databases {
            let connection = open_read_only(database_path)?;
            let mut tables_map = Map::new();
            for (table_name, column_name) in [
                ("thread_items", "thread_id"),
                ("thread_turns", "thread_id"),
                ("thread_history_projection_state", "thread_id"),
            ] {
                let rows = select_rows_if_supported(
                    &connection,
                    table_name,
                    &[column_name],
                    &format!("{column_name} = ?1"),
                    &[&session_id],
                )
                .map_err(|error| {
                    format!(
                        "Failed to back up {table_name} from {}: {error}",
                        database_path.display()
                    )
                })?;
                if !rows.is_empty() {
                    tables_map.insert(table_name.to_string(), Value::Array(rows));
                }
            }
            history_backups.push(json!({
                "databasePath": database_path.to_string_lossy(),
                "tables": tables_map
            }));
        }
        if !history_backups.is_empty() {
            write_json_atomically(
                &directory.join("thread-history-rows.json"),
                &Value::Array(history_backups),
            )?;
        }
    }
    if let Some(bytes) = session_index_bytes {
        ecpa_runtime::write_bytes_atomically(&directory.join("session_index.jsonl.bak"), bytes)?;
    }
    write_json_atomically(
        &directory.join("metadata.json"),
        &json!({
            "schemaVersion": 1,
            "kind": "session-context-edit",
            "createdAt": Utc::now().to_rfc3339(),
            "sessionId": session_id,
            "rollout": rollout_backup,
            "database": database_backup,
            "threadHistoryBackedUp": !thread_history_databases.is_empty(),
            "sessionIndexBackedUp": session_index_bytes.is_some(),
            "managedBy": "EasyCLIProxyAPI"
        }),
    )?;
    Ok(directory)
}

fn sqlite_param_for_json(value: Option<&Value>) -> Box<dyn ToSql> {
    match value {
        Some(Value::String(text)) => Box::new(text.clone()),
        Some(Value::Number(number)) => {
            if let Some(integer) = number.as_i64() {
                Box::new(integer)
            } else if let Some(float) = number.as_f64() {
                Box::new(float)
            } else {
                Box::new(None::<String>)
            }
        }
        Some(Value::Bool(flag)) => Box::new(*flag),
        _ => Box::new(None::<String>),
    }
}

/// Restores the `threads` / `local_thread_catalog` rows captured before the
/// save. `update_session_database` commits before the later rollout-index and
/// thread-history steps run, so a late failure must roll this back as well.
fn restore_session_database_backup(backup_dir: &Path) -> Result<(), String> {
    let backup_file = backup_dir.join("database-rows.json");
    if !backup_file.is_file() {
        return Ok(());
    }
    let content = fs::read_to_string(&backup_file).map_err(|error| {
        format!(
            "Failed to read database backup {}: {error}",
            backup_file.display()
        )
    })?;
    let entry: Value = serde_json::from_str(&content).map_err(|error| {
        format!(
            "Failed to parse database backup {}: {error}",
            backup_file.display()
        )
    })?;
    let Some(db_path) = entry.get("databasePath").and_then(Value::as_str) else {
        return Ok(());
    };
    let db_path = PathBuf::from(db_path);
    if !db_path.exists() {
        return Ok(());
    }
    let mut connection = open_read_write(&db_path)?;
    let transaction = connection.transaction().map_err(|error| {
        format!(
            "Failed to start the session database rollback for {}: {error}",
            db_path.display()
        )
    })?;
    if let Some(tables) = entry.get("tables").and_then(Value::as_object) {
        for (table_name, rows_value) in tables {
            if !table_exists(&transaction, table_name)? {
                continue;
            }
            let Some(rows) = rows_value.as_array() else {
                continue;
            };
            for row in rows {
                let Some(row_map) = row.as_object() else {
                    continue;
                };
                let columns: Vec<&str> = row_map.keys().map(String::as_str).collect();
                let placeholders: Vec<String> =
                    (1..=columns.len()).map(|idx| format!("?{idx}")).collect();
                let sql = format!(
                    "INSERT OR REPLACE INTO \"{}\" ({}) VALUES ({})",
                    table_name.replace('"', "\"\""),
                    columns.join(", "),
                    placeholders.join(", ")
                );
                let params: Vec<Box<dyn ToSql>> = columns
                    .iter()
                    .map(|column| sqlite_param_for_json(row_map.get(*column)))
                    .collect();
                let refs: Vec<&dyn ToSql> = params.iter().map(|item| item.as_ref()).collect();
                transaction
                    .execute(&sql, refs.as_slice())
                    .map_err(|error| {
                        format!(
                            "Failed to restore {table_name} in {} during rollback: {error}",
                            db_path.display()
                        )
                    })?;
            }
        }
    }
    transaction.commit().map_err(|error| {
        format!(
            "Failed to commit the session database rollback for {}: {error}",
            db_path.display()
        )
    })
}

fn restore_thread_history_backup(backup_dir: &Path, session_id: &str) -> Result<(), String> {
    let backup_file = backup_dir.join("thread-history-rows.json");
    if !backup_file.is_file() {
        return Ok(());
    }
    let content = fs::read_to_string(&backup_file).map_err(|error| {
        format!(
            "Failed to read thread history backup {}: {error}",
            backup_file.display()
        )
    })?;
    let entries: Vec<Value> = serde_json::from_str(&content).map_err(|error| {
        format!(
            "Failed to parse thread history backup {}: {error}",
            backup_file.display()
        )
    })?;

    for entry in entries {
        let db_path_str = match entry.get("databasePath").and_then(Value::as_str) {
            Some(path) => path,
            None => continue,
        };
        let db_path = PathBuf::from(db_path_str);
        if !db_path.exists() {
            continue;
        }
        let mut connection = open_read_write(&db_path)?;
        let transaction = connection.transaction().map_err(|error| {
            format!(
                "Failed to start rollback transaction for {}: {error}",
                db_path.display()
            )
        })?;

        for table_name in [
            "thread_items",
            "thread_turns",
            "thread_history_projection_state",
        ] {
            if !table_exists(&transaction, table_name)? {
                continue;
            }
            transaction
                .execute(
                    &format!("DELETE FROM \"{table_name}\" WHERE thread_id = ?1"),
                    [session_id],
                )
                .map_err(|error| {
                    format!(
                        "Failed to clear {table_name} in {} during rollback: {error}",
                        db_path.display()
                    )
                })?;
        }

        if let Some(tables) = entry.get("tables").and_then(Value::as_object) {
            for (table_name, rows_val) in tables {
                if let Some(rows) = rows_val.as_array() {
                    for row in rows {
                        if let Some(row_map) = row.as_object() {
                            if !table_exists(&transaction, table_name)? {
                                continue;
                            }
                            let columns: Vec<&str> = row_map.keys().map(String::as_str).collect();
                            let placeholders: Vec<String> =
                                (1..=columns.len()).map(|idx| format!("?{idx}")).collect();
                            let sql = format!(
                                "INSERT OR REPLACE INTO \"{}\" ({}) VALUES ({})",
                                table_name.replace('"', "\"\""),
                                columns.join(", "),
                                placeholders.join(", ")
                            );
                            let params_vec: Vec<Box<dyn ToSql>> = columns
                                .iter()
                                .map(|col| sqlite_param_for_json(row_map.get(*col)))
                                .collect();
                            let refs: Vec<&dyn ToSql> =
                                params_vec.iter().map(|item| item.as_ref()).collect();
                            transaction.execute(&sql, refs.as_slice()).map_err(|error| {
                                format!(
                                    "Failed to restore {table_name} rows in {} during rollback: {error}",
                                    db_path.display()
                                )
                            })?;
                        }
                    }
                }
            }
        }
        transaction.commit().map_err(|error| {
            format!(
                "Failed to commit rollback transaction for {}: {error}",
                db_path.display()
            )
        })?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackedItemKind {
    UserMessage,
    AgentMessage,
    Reasoning,
}

fn response_item_retained_id(record: &Value) -> Option<String> {
    record
        .get("metadata")
        .and_then(|metadata| metadata.get("retained_source"))
        .and_then(|source| source.get("id"))
        .and_then(|id_object| id_object.get("message_id"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn tracked_item_text(item: &Value, kind: TrackedItemKind) -> String {
    if kind == TrackedItemKind::Reasoning {
        return extract_reasoning_text(item);
    }
    if let Some(text) = item.get("text").and_then(Value::as_str) {
        if !text.is_empty() {
            return text.to_string();
        }
    }
    extract_content_text(item.get("content").unwrap_or(&Value::Null))
}

fn response_item_text(record: &Value) -> Option<String> {
    if record.get("type").and_then(Value::as_str) != Some("response_item") {
        return None;
    }
    let payload = record.get("payload")?;
    match payload
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "message" => Some(extract_content_text(
            payload.get("content").unwrap_or(&Value::Null),
        )),
        "reasoning" | "thinking" => Some(extract_reasoning_text(payload)),
        _ => None,
    }
}

/// Writes reasoning text back into the field shape the record already used so a
/// re-read returns the edited value instead of the stale original.
fn write_reasoning_text(payload: &mut Map<String, Value>, text: &str) {
    if payload.get("thinking").and_then(Value::as_str).is_some() {
        payload.insert("thinking".to_string(), json!(text));
        return;
    }
    if payload.contains_key("summary") {
        payload.insert(
            "summary".to_string(),
            json!([{ "type": "summary_text", "text": text }]),
        );
        if payload.contains_key("content") {
            payload.insert("content".to_string(), json!([]));
        }
        return;
    }
    if payload.contains_key("content") {
        payload.insert(
            "content".to_string(),
            json!([{ "type": "text", "text": text }]),
        );
        return;
    }
    payload.insert(
        "summary".to_string(),
        json!([{ "type": "summary_text", "text": text }]),
    );
}

/// One physical copy of a projected item inside a rollout. Codex stores every
/// message twice, as a `response_item` plus an `event_msg/item_completed`
/// mirror, so one logical item can own several copies.
#[derive(Debug, Clone)]
struct TrackedCopy {
    line_index: usize,
    kind: TrackedItemKind,
    text: String,
    is_event_copy: bool,
    is_legacy_copy: bool,
    turn_id: String,
    explicit_id: Option<String>,
}

/// Every copy of one logical item, keyed by the stable item id when the rollout
/// exposes one. Codex records without `retained_source` metadata inherit the id
/// of the duplicated copy they belong to.
#[derive(Debug, Clone)]
struct TrackedGroup {
    id: Option<String>,
    kind: TrackedItemKind,
    copies: Vec<TrackedCopy>,
}

impl TrackedGroup {
    fn first_line_index(&self) -> usize {
        self.copies
            .iter()
            .map(|copy| copy.line_index)
            .min()
            .unwrap_or_default()
    }
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn tracked_kind_from_item_type(item_type: &str) -> Option<TrackedItemKind> {
    match item_type {
        "UserMessage" => Some(TrackedItemKind::UserMessage),
        "AgentMessage" => Some(TrackedItemKind::AgentMessage),
        "Reasoning" | "reasoning" => Some(TrackedItemKind::Reasoning),
        _ => None,
    }
}

fn tracked_kind_from_role(role: &str) -> Option<TrackedItemKind> {
    match role {
        "user" => Some(TrackedItemKind::UserMessage),
        "assistant" => Some(TrackedItemKind::AgentMessage),
        _ => None,
    }
}

fn tracked_copies(records: &[Value]) -> Vec<TrackedCopy> {
    let mut copies = Vec::new();
    let mut current_turn_id = String::new();
    for (line_index, record) in records.iter().enumerate() {
        let record_type = record
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(payload) = record.get("payload") else {
            continue;
        };
        if record_type == "event_msg" {
            let event_type = payload
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if event_type == "task_started" {
                if let Some(turn_id) = payload.get("turn_id").and_then(Value::as_str) {
                    if !turn_id.is_empty() {
                        current_turn_id = turn_id.to_string();
                    }
                }
                continue;
            }
            let turn_id = payload
                .get("turn_id")
                .and_then(Value::as_str)
                .filter(|turn_id| !turn_id.is_empty())
                .unwrap_or(current_turn_id.as_str())
                .to_string();
            if matches!(event_type, "user_message" | "agent_message") {
                copies.push(TrackedCopy {
                    line_index,
                    kind: if event_type == "user_message" {
                        TrackedItemKind::UserMessage
                    } else {
                        TrackedItemKind::AgentMessage
                    },
                    text: payload["message"].as_str().unwrap_or_default().to_string(),
                    is_event_copy: true,
                    is_legacy_copy: true,
                    turn_id,
                    explicit_id: None,
                });
                continue;
            }
            if event_type != "item_completed" {
                continue;
            }
            let Some(item) = payload.get("item") else {
                continue;
            };
            let Some(kind) = tracked_kind_from_item_type(
                item.get("type").and_then(Value::as_str).unwrap_or_default(),
            ) else {
                continue;
            };
            copies.push(TrackedCopy {
                line_index,
                kind,
                text: tracked_item_text(item, kind),
                is_event_copy: true,
                is_legacy_copy: false,
                turn_id,
                explicit_id: non_empty_string(item.get("id")),
            });
            continue;
        }
        if record_type != "response_item" {
            continue;
        }
        let retained_turn_id = record
            .get("metadata")
            .and_then(|metadata| metadata.get("retained_source"))
            .and_then(|source| source.get("id"))
            .and_then(|id_object| id_object.get("turn_id"))
            .and_then(Value::as_str)
            .filter(|turn_id| !turn_id.is_empty());
        let turn_id = retained_turn_id
            .unwrap_or(current_turn_id.as_str())
            .to_string();
        match payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "message" => {
                let Some(kind) = tracked_kind_from_role(
                    payload
                        .get("role")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ) else {
                    continue;
                };
                copies.push(TrackedCopy {
                    line_index,
                    kind,
                    text: tracked_item_text(payload, kind),
                    is_event_copy: false,
                    is_legacy_copy: false,
                    turn_id,
                    explicit_id: response_item_retained_id(record),
                });
            }
            "reasoning" | "thinking" => copies.push(TrackedCopy {
                line_index,
                kind: TrackedItemKind::Reasoning,
                text: tracked_item_text(payload, TrackedItemKind::Reasoning),
                is_event_copy: false,
                is_legacy_copy: false,
                turn_id,
                explicit_id: non_empty_string(payload.get("id"))
                    .or_else(|| response_item_retained_id(record)),
            }),
            _ => {}
        }
    }
    copies
}

/// Groups identified copies by (item id, turn); id-less mirrors still match by
/// identical text within the turn. Order alone cannot distinguish an injected
/// context message from a mirror of an actual user message.
fn group_tracked_copies(copies: Vec<TrackedCopy>) -> Vec<TrackedGroup> {
    let mut groups: Vec<TrackedGroup> = Vec::new();
    let mut group_index_by_key: HashMap<(String, String), usize> = HashMap::new();
    let mut orphans: Vec<TrackedCopy> = Vec::new();

    for copy in copies {
        match copy.explicit_id.clone() {
            Some(id) => {
                let key = (id.clone(), copy.turn_id.clone());
                match group_index_by_key.get(&key).copied() {
                    Some(index) => groups[index].copies.push(copy),
                    None => {
                        group_index_by_key.insert(key, groups.len());
                        groups.push(TrackedGroup {
                            id: Some(id),
                            kind: copy.kind,
                            copies: vec![copy],
                        });
                    }
                }
            }
            None => orphans.push(copy),
        }
    }

    for orphan in orphans {
        let mut text_match: Option<usize> = None;
        for (index, group) in groups.iter().enumerate() {
            if group.kind != orphan.kind {
                continue;
            }
            if group.copies.iter().any(|copy| {
                copy.is_event_copy == orphan.is_event_copy
                    && copy.is_legacy_copy == orphan.is_legacy_copy
            }) {
                continue;
            }
            if !orphan.turn_id.is_empty()
                && group
                    .copies
                    .iter()
                    .all(|copy| copy.turn_id != orphan.turn_id)
            {
                continue;
            }
            if group.copies.iter().any(|copy| copy.text == orphan.text) {
                text_match = Some(index);
                break;
            }
        }
        match text_match {
            Some(index) => groups[index].copies.push(orphan),
            None => {
                let kind = orphan.kind;
                groups.push(TrackedGroup {
                    id: None,
                    kind,
                    copies: vec![orphan],
                });
            }
        }
    }

    for group in groups.iter_mut() {
        group.copies.sort_by_key(|copy| copy.line_index);
    }
    groups.sort_by_key(TrackedGroup::first_line_index);
    groups
}

fn group_turn_id(group: &TrackedGroup, fallback: &str) -> String {
    group
        .copies
        .iter()
        .map(|copy| copy.turn_id.as_str())
        .find(|turn| !turn.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn group_ordinal(records: &[Value], group: &TrackedGroup) -> Option<i64> {
    let copy = group
        .copies
        .iter()
        .find(|copy| copy.is_event_copy && !copy.is_legacy_copy)
        .or_else(|| group.copies.iter().find(|copy| !copy.is_event_copy))
        .or_else(|| group.copies.first())?;
    Some(
        records
            .get(copy.line_index)?
            .get("ordinal")
            .and_then(Value::as_i64)
            .unwrap_or(copy.line_index as i64),
    )
}

/// Resolve item positions after missing ordinals have been stamped.
fn collect_projection_positions(records: &[Value], serialized: &[u8], plan: &mut RolloutSyncPlan) {
    let fallback_turn_id = rollout_last_turn_id(records, "");
    for group in group_tracked_copies(tracked_copies(records)) {
        if let (Some(id), Some(ordinal)) = (group.id.as_ref(), group_ordinal(records, &group)) {
            let turn_id = group_turn_id(&group, &fallback_turn_id);
            plan.item_ordinals.insert((id.clone(), turn_id), ordinal);
        }
    }
    let mut byte_offset = 0;
    let mut current_turn = String::new();
    for (index, (record, line)) in records
        .iter()
        .zip(serialized.split_inclusive(|byte| *byte == b'\n'))
        .enumerate()
    {
        let end_offset = byte_offset + line.len() as i64;
        let ordinal = record
            .get("ordinal")
            .and_then(Value::as_i64)
            .unwrap_or(index as i64);
        if record.get("type").and_then(Value::as_str) == Some("event_msg") {
            if let Some(payload) = record.get("payload") {
                let event_type = payload
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let turn_id = payload
                    .get("turn_id")
                    .and_then(Value::as_str)
                    .unwrap_or(&current_turn)
                    .to_string();
                if event_type == "task_started" {
                    current_turn = turn_id.clone();
                }
                if !turn_id.is_empty()
                    && matches!(
                        event_type,
                        "task_started" | "item_completed" | "task_complete" | "turn_aborted"
                    )
                {
                    let position =
                        plan.turn_positions
                            .entry(turn_id.clone())
                            .or_insert(RolloutTurnPosition {
                                ordinal,
                                byte_offset,
                                end_ordinal: None,
                                end_byte_offset: None,
                                status: "inProgress",
                                started_at: None,
                                completed_at: None,
                                duration_ms: None,
                                error_json: None,
                                root_turn_id: None,
                            });
                    position.started_at = payload["started_at"].as_i64().or(position.started_at);
                    position.root_turn_id = non_empty_string(payload.get("root_turn_id"))
                        .or_else(|| position.root_turn_id.clone());
                    if matches!(event_type, "task_complete" | "turn_aborted") {
                        position.end_ordinal = Some(ordinal);
                        position.end_byte_offset = Some(end_offset);
                        position.error_json = payload
                            .get("error")
                            .filter(|error| !error.is_null())
                            .map(Value::to_string);
                        position.status = if event_type == "turn_aborted" {
                            "interrupted"
                        } else if position.error_json.is_some() {
                            "failed"
                        } else {
                            "completed"
                        };
                        position.completed_at = payload["completed_at"].as_i64();
                        position.duration_ms = payload["duration_ms"].as_i64();
                    }
                    // Tool items also have canonical completion records.
                    if event_type == "item_completed" {
                        if let Some(id) = payload
                            .get("item")
                            .and_then(|item| item.get("id"))
                            .and_then(Value::as_str)
                        {
                            plan.item_ordinals
                                .insert((id.to_string(), turn_id), ordinal);
                        }
                    }
                }
            }
        }
        byte_offset = end_offset;
    }
}

/// Each completion summarizes only the retained assistants preceding it in its turn.
fn refresh_task_complete_messages(
    records: &mut [Value],
    turns: &HashSet<String>,
    session_id: &str,
) {
    let groups = group_tracked_copies(tracked_copies(records));
    let mut agents_by_line = HashMap::new();
    for group in &groups {
        if group.kind != TrackedItemKind::AgentMessage {
            continue;
        }
        if let Some(copy) = group
            .copies
            .iter()
            .find(|copy| copy.is_event_copy && !copy.is_legacy_copy)
            .or_else(|| group.copies.iter().find(|copy| !copy.is_event_copy))
            .or_else(|| group.copies.first())
        {
            agents_by_line.insert(
                copy.line_index,
                (group_turn_id(group, session_id), copy.text.clone()),
            );
        }
    }
    let mut last_by_turn = HashMap::new();
    let mut current_turn = session_id.to_string();
    for (line_index, record) in records.iter_mut().enumerate() {
        if let Some((turn, text)) = agents_by_line.get(&line_index) {
            last_by_turn.insert(turn.clone(), text.clone());
        }
        if record.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        let Some(payload) = record.get_mut("payload").and_then(Value::as_object_mut) else {
            continue;
        };
        if payload.get("type").and_then(Value::as_str) == Some("task_started") {
            if let Some(turn) = non_empty_string(payload.get("turn_id")) {
                current_turn = turn;
            }
        } else if payload.get("type").and_then(Value::as_str) == Some("task_complete") {
            let turn =
                non_empty_string(payload.get("turn_id")).unwrap_or_else(|| current_turn.clone());
            if turns.contains(&turn) {
                payload.insert(
                    "last_agent_message".to_string(),
                    last_by_turn
                        .get(&turn)
                        .cloned()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                );
            }
        }
    }
}

fn strip_reasoning_signature(object: &mut Map<String, Value>) {
    object.remove("signature");
    object.remove("encrypted_content");
    object.insert("signature_stripped".to_string(), json!(true));
}

fn rollout_last_turn_id(records: &[Value], session_id: &str) -> String {
    let mut last_turn_id = String::new();
    for record in records {
        if record.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        let Some(payload) = record.get("payload") else {
            continue;
        };
        match payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "task_started" | "item_completed" | "task_complete" | "turn_aborted" => {
                if let Some(turn_id) = payload.get("turn_id").and_then(Value::as_str) {
                    if !turn_id.is_empty() {
                        last_turn_id = turn_id.to_string();
                    }
                }
            }
            _ => {}
        }
    }
    if last_turn_id.is_empty() {
        session_id.to_string()
    } else {
        last_turn_id
    }
}

fn rewrite_event_item_text(
    item_object: &mut Map<String, Value>,
    kind: TrackedItemKind,
    text: &str,
) {
    if kind == TrackedItemKind::Reasoning {
        item_object.insert("summary_text".to_string(), json!([text]));
        item_object.insert("raw_content".to_string(), json!([]));
        strip_reasoning_signature(item_object);
        return;
    }
    if item_object.contains_key("text") {
        item_object.insert("text".to_string(), json!(text));
    }
    let content = item_object.entry("content").or_insert_with(|| json!([]));
    update_content_text(
        content,
        text,
        if kind == TrackedItemKind::UserMessage {
            "text"
        } else {
            "Text"
        },
    );
}

/// Keeps the ordinals a rollout already stores and only stamps the next
/// sequential values onto records that lack one, so ordinal gaps, unknown
/// records and existing history bases keep their meaning. Returns the ordinal
/// that follows the last record.
fn stamp_rollout_ordinals(mut records: Vec<Value>) -> (Vec<Value>, i64) {
    let highest = records
        .iter()
        .filter_map(|record| record.get("ordinal").and_then(Value::as_i64))
        .max();
    let Some(highest) = highest else {
        let line_count = records.len() as i64;
        return (records, line_count);
    };
    let mut next_ordinal = highest + 1;
    for record in records.iter_mut() {
        let Some(record_map) = record.as_object_mut() else {
            continue;
        };
        if !record_map.contains_key("ordinal") {
            record_map.insert("ordinal".to_string(), json!(next_ordinal));
            next_ordinal += 1;
        }
    }
    (records, next_ordinal)
}

fn build_updated_rollout(
    original: &[u8],
    session_id: &str,
    request: &SaveCodexSessionContextRequest,
) -> Result<(Vec<u8>, RolloutSyncPlan), String> {
    let source = std::str::from_utf8(original)
        .map_err(|error| format!("Rollout JSONL is not UTF-8: {error}"))?;
    let line_ending = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let parsed = validate_raw_jsonl(source, session_id)?;

    let mut sync_plan = RolloutSyncPlan::default();
    let updates = request
        .message_updates
        .as_ref()
        .map(|items| {
            items
                .iter()
                .map(|item| (item.line_number, item))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();

    let removed_call_ids = parsed
        .iter()
        .filter(|(line_number, _)| {
            updates
                .get(line_number)
                .is_some_and(|update| update.deleted == Some(true))
        })
        .filter_map(|(_, record)| {
            let payload = record.get("payload")?;
            let payload_type = payload.get("type")?.as_str()?;
            if record.get("type").and_then(Value::as_str) != Some("response_item")
                || !is_tool_response(payload_type)
            {
                return None;
            }
            payload
                .get("call_id")?
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .collect::<HashSet<_>>();

    let original_records = parsed
        .iter()
        .map(|(_, record)| record.clone())
        .collect::<Vec<_>>();
    sync_plan.original_projection_cursor = Some(RolloutProjectionCursor {
        byte_offset: original.len() as i64,
        next_ordinal: original_records
            .iter()
            .filter_map(|record| record["ordinal"].as_i64())
            .max()
            .map_or(original_records.len() as i64, |ordinal| ordinal + 1),
    });
    let groups = group_tracked_copies(tracked_copies(&original_records));
    let last_turn_id = rollout_last_turn_id(&original_records, session_id);
    let mut response_to_sync_info = HashMap::new();
    for group in &groups {
        let turn = group_turn_id(group, &last_turn_id);
        let role = match group.kind {
            TrackedItemKind::UserMessage => "user",
            TrackedItemKind::AgentMessage => "assistant",
            TrackedItemKind::Reasoning => "reasoning",
        };
        let events = group
            .copies
            .iter()
            .filter(|copy| copy.is_event_copy)
            .map(|copy| parsed[copy.line_index].0)
            .collect::<Vec<_>>();
        for copy in group.copies.iter().filter(|copy| !copy.is_event_copy) {
            response_to_sync_info.insert(
                parsed[copy.line_index].0,
                (
                    turn.clone(),
                    role.to_string(),
                    group.id.clone(),
                    events.clone(),
                ),
            );
        }
    }

    let mut deleted_lines = HashSet::new();
    let mut updated_event_content = HashMap::new();
    let mut touched_agent_turns = HashSet::new();
    let mut original_line_text: HashMap<usize, String> = HashMap::new();
    for (line_idx, record) in &parsed {
        if let Some(text) = response_item_text(record) {
            original_line_text.insert(*line_idx, text);
        }
    }

    let mut update_line_numbers = updates.keys().copied().collect::<Vec<_>>();
    update_line_numbers.sort_unstable();
    for line_number in update_line_numbers {
        let update = updates[&line_number];
        if update.deleted == Some(true) {
            deleted_lines.insert(line_number);
            if let Some((turn_id, role, item_id, event_lines)) =
                response_to_sync_info.get(&line_number)
            {
                deleted_lines.extend(event_lines);
                if let Some(item_id) = item_id {
                    sync_plan
                        .deleted_item_keys
                        .insert((item_id.clone(), turn_id.clone()));
                }
                if role == "assistant" {
                    touched_agent_turns.insert(turn_id.clone());
                }
            }
        } else if update.content.is_some() || update.role.is_some() {
            if let Some((turn_id, original_role, item_id, event_lines)) =
                response_to_sync_info.get(&line_number)
            {
                if let Some(requested_role) = update.role.as_deref() {
                    if requested_role != original_role {
                        return Err(format!(
                            "Line {} cannot change the message role from {original_role} to {requested_role}; remove the message and add a new one instead",
                            line_number + 1
                        ));
                    }
                }
                let new_text = update
                    .content
                    .clone()
                    .or_else(|| original_line_text.get(&line_number).cloned())
                    .ok_or_else(|| format!("Line {} has no editable text", line_number + 1))?;
                for event_line in event_lines {
                    updated_event_content.insert(*event_line, new_text.clone());
                }
                if let Some(item_id) = item_id {
                    sync_plan.updated_items.push(RolloutItemSync {
                        item_id: item_id.clone(),
                        turn_id: turn_id.clone(),
                        item_type: match original_role.as_str() {
                            "user" => "userMessage",
                            "reasoning" => "reasoning",
                            _ => "agentMessage",
                        }
                        .to_string(),
                        text: new_text.clone(),
                    });
                }
                if original_role == "assistant" {
                    touched_agent_turns.insert(turn_id.clone());
                }
            }
        }
    }

    let mut tool_turn_id = String::new();
    for (line_idx, record) in &parsed {
        if record.get("type").and_then(Value::as_str) == Some("response_item") {
            if let Some(call_id) = record
                .get("payload")
                .and_then(|payload| payload.get("call_id"))
                .and_then(Value::as_str)
            {
                if removed_call_ids.contains(call_id) && !tool_turn_id.is_empty() {
                    sync_plan
                        .deleted_item_keys
                        .insert((call_id.to_string(), tool_turn_id.clone()));
                }
            }
        }
        if record.get("type").and_then(Value::as_str) == Some("event_msg") {
            if let Some(payload) = record.get("payload") {
                if payload.get("type").and_then(Value::as_str) == Some("task_started") {
                    tool_turn_id = payload
                        .get("turn_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                }
                if payload.get("type").and_then(Value::as_str) == Some("item_completed") {
                    if let Some(item) = payload.get("item") {
                        if let Some(item_id) = item.get("id").and_then(Value::as_str) {
                            if removed_call_ids.contains(item_id) {
                                deleted_lines.insert(*line_idx);
                                let turn_id = payload
                                    .get("turn_id")
                                    .and_then(Value::as_str)
                                    .unwrap_or(&tool_turn_id);
                                if !turn_id.is_empty() {
                                    sync_plan
                                        .deleted_item_keys
                                        .insert((item_id.to_string(), turn_id.to_string()));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut applied_updates = HashSet::new();
    let mut records = Vec::with_capacity(parsed.len());
    for (line_number, mut record) in parsed {
        if let Some(update) = updates.get(&line_number) {
            let payload_type = record
                .get("payload")
                .and_then(|payload| payload.get("type"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let editable = record.get("type").and_then(Value::as_str) == Some("response_item")
                && (payload_type == "message"
                    || is_tool_response(payload_type)
                    || payload_type == "reasoning"
                    || payload_type == "thinking");
            if !editable {
                return Err(format!(
                    "Line {} is not an editable session message",
                    line_number + 1
                ));
            }
            applied_updates.insert(line_number);
            if update.deleted == Some(true) {
                continue;
            }
            if update.content.is_some() || update.role.is_some() {
                if payload_type == "message" {
                    let payload = record
                        .get_mut("payload")
                        .and_then(Value::as_object_mut)
                        .ok_or_else(|| {
                            format!("Line {} has no message payload", line_number + 1)
                        })?;
                    if let Some(role) = update.role.as_ref() {
                        if !matches!(role.as_str(), "user" | "assistant" | "system" | "developer") {
                            return Err(format!("Unsupported message role: {role}"));
                        }
                        payload.insert("role".to_string(), json!(role));
                    }
                    let role = payload
                        .get("role")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let content_value = payload.get_mut("content").ok_or_else(|| {
                        format!("Line {} has no message content", line_number + 1)
                    })?;
                    let text = update
                        .content
                        .clone()
                        .unwrap_or_else(|| extract_content_text(content_value));
                    update_content_text(
                        content_value,
                        &text,
                        message_content_type(role.as_deref()),
                    );
                } else if payload_type == "reasoning" || payload_type == "thinking" {
                    let payload = record
                        .get_mut("payload")
                        .and_then(Value::as_object_mut)
                        .ok_or_else(|| {
                            format!("Line {} has no reasoning payload", line_number + 1)
                        })?;
                    let existing_text = extract_reasoning_text(&Value::Object(payload.clone()));
                    let text = update.content.clone().unwrap_or(existing_text);
                    strip_reasoning_signature(payload);
                    write_reasoning_text(payload, &text);
                } else {
                    return Err(format!(
                        "Line {} only supports removal, not message editing",
                        line_number + 1
                    ));
                }
            }
        }

        if deleted_lines.contains(&line_number) {
            continue;
        }

        if record.get("type").and_then(Value::as_str) == Some("response_item") {
            if let Some(payload) = record.get("payload") {
                if is_tool_response(
                    payload
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ) && payload
                    .get("call_id")
                    .and_then(Value::as_str)
                    .is_some_and(|call_id| removed_call_ids.contains(call_id))
                {
                    continue;
                }
            }
        } else if record.get("type").and_then(Value::as_str) == Some("event_msg") {
            if let Some(new_text) = updated_event_content.get(&line_number) {
                if matches!(
                    record["payload"]["type"].as_str(),
                    Some("user_message" | "agent_message")
                ) {
                    record["payload"]["message"] = json!(new_text);
                }
                if let Some(item_obj) = record
                    .get_mut("payload")
                    .and_then(|p| p.get_mut("item"))
                    .and_then(Value::as_object_mut)
                {
                    let item_type = item_obj
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let kind = tracked_kind_from_item_type(item_type)
                        .unwrap_or(TrackedItemKind::AgentMessage);
                    rewrite_event_item_text(item_obj, kind, new_text);
                }
            }
        }

        apply_rollout_metadata(&mut record, request);
        records.push(record);
    }

    if applied_updates.len() != updates.len() {
        return Err(
            "One or more edited message lines no longer exist; reload the session".to_string(),
        );
    }

    let mut added_records = Vec::new();
    for (message_index, message) in request
        .new_messages
        .as_deref()
        .unwrap_or_default()
        .iter()
        .enumerate()
    {
        if message.content.trim().is_empty() {
            continue;
        }
        if !matches!(message.role.as_str(), "user" | "assistant") {
            return Err(format!("Unsupported new message role: {}", message.role));
        }
        let now_ts = Utc::now().to_rfc3339();
        let now_ms = Utc::now().timestamp_millis();
        let unique_item_id = format!("msg-added-{:x}-{:x}", now_ms, message_index);
        let content_type = message_content_type(Some(&message.role));

        let response = json!({
            "timestamp": now_ts, "type": "response_item",
            "payload": { "type": "message", "role": message.role,
                "content": [{ "type": content_type, "text": message.content }] }
        });
        let event = json!({
            "timestamp": now_ts, "type": "event_msg",
            "payload": { "type": "item_completed", "thread_id": session_id,
                "turn_id": last_turn_id, "completed_at_ms": now_ms, "started_at_ms": now_ms,
                "item": { "id": unique_item_id,
                    "type": if message.role == "user" { "UserMessage" } else { "AgentMessage" },
                    "content": [{ "type": if message.role == "user" { "text" } else { "Text" }, "text": message.content }] } }
        });
        if message.role == "user" {
            added_records.extend([response, event]);
        } else {
            added_records.extend([event, response]);
            touched_agent_turns.insert(last_turn_id.clone());
        }
        sync_plan.new_items.push(RolloutItemSync {
            item_id: unique_item_id,
            turn_id: last_turn_id.clone(),
            item_type: if message.role == "user" {
                "userMessage"
            } else {
                "agentMessage"
            }
            .to_string(),
            text: message.content.clone(),
        });
    }

    if !added_records.is_empty() {
        let has_turn = original_records.iter().any(|record| {
            record["type"] == "event_msg"
                && matches!(
                    record["payload"]["type"].as_str(),
                    Some("task_started" | "item_completed" | "task_complete" | "turn_aborted")
                )
                && record["payload"]["turn_id"].as_str() == Some(last_turn_id.as_str())
        });
        if !has_turn {
            let timestamp = Utc::now();
            added_records.insert(
                0,
                json!({
                    "timestamp": timestamp.to_rfc3339(), "type": "event_msg",
                    "payload": { "type": "task_started", "turn_id": last_turn_id,
                        "started_at": timestamp.timestamp() }
                }),
            );
            added_records.push(json!({
                "timestamp": timestamp.to_rfc3339(), "type": "event_msg",
                "payload": { "type": "task_complete", "turn_id": last_turn_id,
                    "started_at": timestamp.timestamp(), "completed_at": timestamp.timestamp(),
                    "duration_ms": 0, "last_agent_message": null }
            }));
        }
        // Add within the last turn, before its existing terminal record. Keep
        // completed/aborted status and timing; an open turn stays open.
        let mut insertion = records.len();
        let mut current_turn = session_id.to_string();
        for (index, record) in records.iter().enumerate() {
            if record["type"] != "event_msg" {
                continue;
            }
            let payload = &record["payload"];
            if payload["type"] == "task_started" {
                if let Some(turn) = non_empty_string(payload.get("turn_id")) {
                    current_turn = turn;
                }
            }
            let turn = payload["turn_id"]
                .as_str()
                .filter(|turn| !turn.is_empty())
                .unwrap_or(&current_turn);
            if turn == last_turn_id
                && matches!(
                    payload["type"].as_str(),
                    Some("task_complete" | "turn_aborted")
                )
            {
                insertion = index;
            }
        }
        // Explicit ordinals must remain increasing across an insertion. Shift
        // only the suffix; preserve earlier positions and existing gaps.
        let (mut stamped, _) = stamp_rollout_ordinals(records);
        if let Some(first) = stamped
            .get(insertion)
            .and_then(|record| record["ordinal"].as_i64())
        {
            for (index, record) in added_records.iter_mut().enumerate() {
                record["ordinal"] = json!(first + index as i64);
            }
            for record in &mut stamped[insertion..] {
                if let Some(ordinal) = record["ordinal"].as_i64() {
                    record["ordinal"] = json!(ordinal + added_records.len() as i64);
                }
            }
        }
        stamped.splice(insertion..insertion, added_records);
        records = stamped;
    }
    refresh_task_complete_messages(&mut records, &touched_agent_turns, session_id);

    let (records, next_ordinal) = stamp_rollout_ordinals(records);
    let serialized = serialize_jsonl(&records, line_ending)?;
    collect_projection_positions(&records, &serialized, &mut sync_plan);
    sync_plan.appended_ordinal = next_ordinal;
    sync_plan.projection_cursor = Some(RolloutProjectionCursor {
        byte_offset: serialized.len() as i64,
        next_ordinal,
    });
    Ok((serialized, sync_plan))
}

fn update_session_database(
    path: &Path,
    session_id: &str,
    request: &SaveCodexSessionContextRequest,
    rollout_path: Option<&Path>,
) -> Result<(), String> {
    let mut connection = open_read_write(path)?;
    let transaction = connection.transaction().map_err(|error| {
        format!(
            "Failed to begin session context transaction {}: {error}",
            path.display()
        )
    })?;
    let columns = table_columns(&transaction, "threads")?;
    let mut updates = Vec::new();
    let mut params: Vec<Box<dyn ToSql>> = Vec::new();
    let title_column = if columns.contains("title") {
        "title"
    } else {
        "name"
    };
    for (column, value) in [
        (title_column, request.title.as_ref()),
        ("cwd", request.cwd.as_ref()),
        ("model", request.model.as_ref()),
        ("model_provider", request.model_provider.as_ref()),
    ] {
        if columns.contains(column) {
            if let Some(value) = value {
                updates.push(format!("{column} = ?"));
                params.push(Box::new(value.clone()));
            }
        }
    }
    if let Some(archived) = request.archived {
        if columns.contains("archived") {
            updates.push("archived = ?".to_string());
            params.push(Box::new(i64::from(archived)));
        }
        if columns.contains("archived_at") {
            updates.push("archived_at = ?".to_string());
            params.push(Box::new(if archived {
                Some(Utc::now().timestamp())
            } else {
                None::<i64>
            }));
        }
    }
    if let Some(rollout_path) = rollout_path {
        if columns.contains("rollout_path") {
            updates.push("rollout_path = ?".to_string());
            params.push(Box::new(rollout_path.to_string_lossy().to_string()));
        }
    }
    let now_ts = Utc::now().timestamp();
    let now_ms = Utc::now().timestamp_millis();
    if columns.contains("updated_at") {
        updates.push("updated_at = ?".to_string());
        params.push(Box::new(now_ts));
    }
    if columns.contains("updated_at_ms") {
        updates.push("updated_at_ms = ?".to_string());
        params.push(Box::new(now_ms));
    }
    if updates.is_empty() {
        return Err(format!(
            "Database {} has no supported thread columns",
            path.display()
        ));
    }
    params.push(Box::new(session_id.to_string()));
    let sql = format!("UPDATE threads SET {} WHERE id = ?", updates.join(", "));
    let refs = params
        .iter()
        .map(|value| value.as_ref())
        .collect::<Vec<_>>();
    let changed = transaction
        .execute(&sql, refs.as_slice())
        .map_err(|error| {
            format!(
                "Failed to update session database {}: {error}",
                path.display()
            )
        })?;
    if changed != 1 {
        return Err(format!(
            "Session {session_id} disappeared from database {} during the update",
            path.display()
        ));
    }
    if table_exists(&transaction, "local_thread_catalog")? {
        let columns = table_columns(&transaction, "local_thread_catalog")?;
        let mut updates = Vec::new();
        let mut params: Vec<Box<dyn ToSql>> = Vec::new();
        for (column, value) in [
            ("display_title", request.title.as_ref()),
            ("cwd", request.cwd.as_ref()),
            ("model_provider", request.model_provider.as_ref()),
        ] {
            if columns.contains(column) {
                if let Some(value) = value {
                    updates.push(format!("{column} = ?"));
                    params.push(Box::new(value.clone()));
                }
            }
        }
        if columns.contains("source_updated_at") {
            updates.push("source_updated_at = ?".to_string());
            params.push(Box::new(now_ts as f64));
        }
        if !updates.is_empty() {
            params.push(Box::new(session_id.to_string()));
            let sql = format!(
                "UPDATE local_thread_catalog SET {} WHERE thread_id = ?",
                updates.join(", ")
            );
            let refs = params
                .iter()
                .map(|value| value.as_ref())
                .collect::<Vec<_>>();
            transaction
                .execute(&sql, refs.as_slice())
                .map_err(|error| {
                    format!(
                        "Failed to update local session catalog {}: {error}",
                        path.display()
                    )
                })?;
        }
    }
    transaction.commit().map_err(|error| {
        format!(
            "Failed to commit session context transaction {}: {error}",
            path.display()
        )
    })
}

struct SessionIndexTitleUpdate {
    path: PathBuf,
    original: Vec<u8>,
    previous: Value,
    next: Value,
}

fn latest_session_index_entry(bytes: &[u8], session_id: &str) -> Result<Option<Value>, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| format!("session_index.jsonl is not UTF-8: {error}"))?;
    let target = normalize_thread_id(session_id);
    Ok(text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|record| {
            record
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| normalize_thread_id(id) == target)
        })
        .last())
}

fn build_session_index_title_update(
    codex_home: &Path,
    session_id: &str,
    new_title: &str,
) -> Result<Option<SessionIndexTitleUpdate>, String> {
    let path = codex_home.join("session_index.jsonl");
    if !path.is_file() {
        return Ok(None);
    }
    let canonical_home = fs::canonicalize(codex_home)
        .map_err(|error| format!("Failed to resolve Codex home: {error}"))?;
    let path = fs::canonicalize(&path)
        .map_err(|error| format!("Failed to resolve session_index.jsonl: {error}"))?;
    if !path.starts_with(&canonical_home) {
        return Err("session_index.jsonl resolves outside Codex home".to_string());
    }
    let original =
        fs::read(&path).map_err(|error| format!("Failed to read session_index.jsonl: {error}"))?;
    let Some(previous) = latest_session_index_entry(&original, session_id)? else {
        return Ok(None);
    };
    if previous["thread_name"].as_str() == Some(new_title) {
        return Ok(None);
    }
    let mut next = previous.clone();
    next["thread_name"] = json!(new_title);
    next["updated_at"] = json!(Utc::now().to_rfc3339());
    Ok(Some(SessionIndexTitleUpdate {
        path,
        original,
        previous,
        next,
    }))
}

fn append_session_index_entry(path: &Path, current: &[u8], entry: &Value) -> Result<(), String> {
    // Preserve the file identity: Codex may already hold an append handle.
    if !current.is_empty() && !current.ends_with(b"\n") {
        return Err(
            "session_index.jsonl has an unterminated record; reload after its writer finishes"
                .to_string(),
        );
    }
    let newline = if current.ends_with(b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let bytes = format!("{entry}{newline}");
    OpenOptions::new()
        .append(true)
        .open(path)
        .and_then(|mut file| {
            file.write_all(bytes.as_bytes())?;
            file.sync_all()
        })
        .map_err(|error| format!("Failed to append session_index.jsonl: {error}"))
}

fn apply_session_index_title_update(update: &SessionIndexTitleUpdate) -> Result<(), String> {
    let current = fs::read(&update.path)
        .map_err(|error| format!("Failed to reread session_index.jsonl before saving: {error}"))?;
    let id = update.previous["id"].as_str().unwrap_or_default();
    if latest_session_index_entry(&current, id)?.as_ref() != Some(&update.previous) {
        return Err(
            "The session index entry changed during saving; reload before editing".to_string(),
        );
    }
    append_session_index_entry(&update.path, &current, &update.next)
}

fn restore_session_index(update: &SessionIndexTitleUpdate) -> Result<(), String> {
    let current = fs::read(&update.path).map_err(|error| {
        format!("Failed to reread session_index.jsonl before rollback: {error}")
    })?;
    let id = update.previous["id"].as_str().unwrap_or_default();
    let latest = latest_session_index_entry(&current, id)?;
    if latest.as_ref() == Some(&update.previous) {
        return Ok(());
    }
    if latest.as_ref() != Some(&update.next) {
        return Err(
            "session_index.jsonl changed externally; refusing to overwrite newer index records"
                .to_string(),
        );
    }
    let mut restored = update.previous.clone();
    restored["updated_at"] = json!(Utc::now().to_rfc3339());
    append_session_index_entry(&update.path, &current, &restored)
}

fn sync_thread_history_projection_databases(
    database_paths: &[PathBuf],
    session_id: &str,
    plan: &RolloutSyncPlan,
) -> Result<usize, String> {
    let mut total_rows_affected = 0;
    for db_path in database_paths {
        let mut connection = open_read_write(db_path)?;
        let transaction = connection.transaction().map_err(|error| {
            format!(
                "Failed to start transaction for {}: {error}",
                db_path.display()
            )
        })?;

        validate_projection_cursor(&transaction, session_id, plan.original_projection_cursor)?;

        let has_items = table_exists(&transaction, "thread_items")?;
        if !has_items {
            continue;
        }

        let turn_columns = table_columns(&transaction, "thread_turns")?;

        for item in &plan.updated_items {
            let existing_json: Option<String> = transaction
                .query_row(
                    "SELECT item_json FROM thread_items WHERE thread_id = ?1 AND turn_id = ?2 AND item_id = ?3",
                    rusqlite::params![session_id, item.turn_id, item.item_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| format!("Failed to read thread item {}: {error}", item.item_id))?;

            if let Some(raw_json) = existing_json {
                if let Ok(mut val) = serde_json::from_str::<Value>(&raw_json) {
                    let mut changed = false;
                    if item.item_type == "agentMessage" {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("text".to_string(), json!(item.text));
                            changed = true;
                        }
                    } else if item.item_type == "userMessage" {
                        if let Some(obj) = val.as_object_mut() {
                            let content = obj.entry("content").or_insert_with(|| json!([]));
                            update_content_text(content, &item.text, "text");
                            changed = true;
                        }
                    } else if item.item_type == "reasoning" {
                        if let Some(obj) = val.as_object_mut() {
                            obj.remove("signature");
                            obj.remove("encrypted_content");
                            obj.insert("signature_stripped".to_string(), json!(true));
                            obj.insert("summary".to_string(), json!([item.text]));
                            obj.insert("content".to_string(), json!([]));
                            changed = true;
                        }
                    }
                    if changed {
                        if let Ok(new_json_str) = serde_json::to_string(&val) {
                            let updated = transaction
                                .execute(
                                    "UPDATE thread_items SET item_json = ?1 WHERE thread_id = ?2 AND turn_id = ?3 AND item_id = ?4",
                                    rusqlite::params![new_json_str, session_id, item.turn_id, item.item_id],
                                )
                                .map_err(|error| format!("Failed to update thread item {}: {error}", item.item_id))?;
                            total_rows_affected += updated;
                        }
                    }
                }
            }
        }

        for (deleted_id, turn_id) in &plan.deleted_item_keys {
            let deleted = transaction.execute(
                "DELETE FROM thread_items WHERE thread_id = ?1 AND turn_id = ?2 AND item_id = ?3",
                rusqlite::params![session_id, turn_id, deleted_id],
            ).map_err(|error| format!("Failed to delete thread item {deleted_id}: {error}"))?;
            total_rows_affected += deleted;
        }

        let mut new_turns = HashSet::new();
        for new_item in &plan.new_items {
            if !new_turns.insert(new_item.turn_id.as_str()) || turn_columns.is_empty() {
                continue;
            }
            let position = plan.turn_positions.get(&new_item.turn_id).ok_or_else(|| {
                format!("Missing rollout position for new turn {}", new_item.turn_id)
            })?;
            let mut columns = vec!["thread_id", "turn_id"];
            let mut values: Vec<Box<dyn ToSql>> = vec![
                Box::new(session_id.to_string()),
                Box::new(new_item.turn_id.clone()),
            ];
            for (column, value) in [
                ("rollout_ordinal", json!(position.ordinal)),
                ("rollout_byte_offset", json!(position.byte_offset)),
                ("rollout_end_ordinal", json!(position.end_ordinal)),
                ("rollout_end_byte_offset", json!(position.end_byte_offset)),
                ("status", json!(position.status)),
                ("started_at", json!(position.started_at)),
                ("completed_at", json!(position.completed_at)),
                ("duration_ms", json!(position.duration_ms)),
                ("error_json", json!(position.error_json)),
                ("root_turn_id", json!(position.root_turn_id)),
            ] {
                if turn_columns.contains(column) {
                    columns.push(column);
                    values.push(sqlite_param_for_json(Some(&value)));
                }
            }
            let placeholders = vec!["?"; columns.len()].join(", ");
            let refs = values
                .iter()
                .map(|value| value.as_ref())
                .collect::<Vec<_>>();
            total_rows_affected += transaction.execute(
                &format!("INSERT INTO thread_turns ({}) SELECT {placeholders} WHERE NOT EXISTS (SELECT 1 FROM thread_turns WHERE thread_id = ? AND turn_id = ?)", columns.join(", ")),
                rusqlite::params_from_iter(refs.into_iter().chain([
                    &session_id as &dyn ToSql, &new_item.turn_id as &dyn ToSql,
                ])),
            ).map_err(|error| format!("Failed to create thread turn {}: {error}", new_item.turn_id))?;
        }

        for (index, new_item) in plan.new_items.iter().enumerate() {
            let item_json = if new_item.item_type == "agentMessage" {
                json!({
                    "type": "agentMessage",
                    "id": new_item.item_id,
                    "text": new_item.text,
                    "phase": null,
                    "memoryCitation": null
                })
            } else {
                json!({
                    "type": "userMessage",
                    "id": new_item.item_id,
                    "clientId": null,
                    "content": [{"type": "text", "text": new_item.text}]
                })
            };
            let now_ms = Utc::now().timestamp_millis();
            let inserted = transaction
                .execute(
                    "INSERT OR REPLACE INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal, started_at_ms, completed_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    rusqlite::params![
                        session_id,
                        new_item.turn_id,
                        new_item.item_id,
                        plan.item_ordinals
                            .get(&(new_item.item_id.clone(), new_item.turn_id.clone()))
                            .copied()
                            .unwrap_or(plan.appended_ordinal + index as i64),
                        now_ms,
                        item_json.to_string(),
                        new_item.item_type,
                        0i64,
                        now_ms,
                        now_ms
                    ],
                )
                .map_err(|error| format!("Failed to insert thread item {}: {error}", new_item.item_id))?;
            total_rows_affected += inserted;
        }

        for ((item_id, turn_id), ordinal) in &plan.item_ordinals {
            total_rows_affected += transaction
                .execute(
                    "UPDATE thread_items SET rollout_ordinal = ?1 WHERE thread_id = ?2 AND turn_id = ?3 AND item_id = ?4",
                    rusqlite::params![ordinal, session_id, turn_id, item_id],
                )
                .map_err(|error| {
                    format!("Failed to update rollout ordinal for thread item {item_id}: {error}")
                })?;
        }

        let affected_turns: HashSet<&str> = plan
            .deleted_item_keys
            .iter()
            .map(|(_, turn)| turn.as_str())
            .chain(plan.new_items.iter().map(|item| item.turn_id.as_str()))
            .collect();
        for turn_id in affected_turns {
            let user_type = "(item_type = 'userMessage' OR (item_type = '' AND json_extract(item_json, '$.type') = 'userMessage'))";
            let agent_type = "(item_type = 'agentMessage' OR (item_type = '' AND json_extract(item_json, '$.type') = 'agentMessage'))";
            if turn_columns.contains("first_user_item_id") {
                total_rows_affected += transaction.execute(
                    &format!("UPDATE thread_turns SET first_user_item_id = (SELECT item_id FROM thread_items WHERE thread_id = ?1 AND turn_id = ?2 AND {user_type} ORDER BY rollout_ordinal LIMIT 1) WHERE thread_id = ?1 AND turn_id = ?2"),
                    rusqlite::params![session_id, turn_id],
                ).map_err(|error| format!("Failed to refresh the first user item for {turn_id}: {error}"))?;
            }
            if turn_columns.contains("final_agent_item_id") {
                let terminal = if turn_columns.contains("status") {
                    "status IN ('completed', 'interrupted', 'failed')"
                } else {
                    "1"
                };
                total_rows_affected += transaction.execute(
                    &format!("UPDATE thread_turns SET final_agent_item_id = COALESCE((SELECT item_id FROM thread_items WHERE thread_id = ?1 AND turn_id = ?2 AND {agent_type} AND json_extract(item_json, '$.phase') = 'final_answer' ORDER BY rollout_ordinal DESC LIMIT 1), CASE WHEN {terminal} THEN (SELECT item_id FROM thread_items WHERE thread_id = ?1 AND turn_id = ?2 AND {agent_type} AND json_extract(item_json, '$.phase') IS NULL ORDER BY rollout_ordinal DESC LIMIT 1) END) WHERE thread_id = ?1 AND turn_id = ?2"),
                    rusqlite::params![session_id, turn_id],
                ).map_err(|error| format!("Failed to refresh the final agent item for {turn_id}: {error}"))?;
            }
        }

        for (turn_id, position) in &plan.turn_positions {
            for (column, value) in [
                ("rollout_ordinal", Some(position.ordinal)),
                ("rollout_byte_offset", Some(position.byte_offset)),
                ("rollout_end_ordinal", position.end_ordinal),
                ("rollout_end_byte_offset", position.end_byte_offset),
            ] {
                if turn_columns.contains(column) {
                    total_rows_affected += transaction.execute(
                        &format!("UPDATE thread_turns SET {column} = ?1 WHERE thread_id = ?2 AND turn_id = ?3"),
                        rusqlite::params![value, session_id, turn_id],
                    ).map_err(|error| format!("Failed to update {column} for turn {turn_id}: {error}"))?;
                }
            }
        }

        if table_exists(&transaction, "thread_history_projection_state")? {
            if let Some(cursor) = plan.projection_cursor {
                let has_state: bool = transaction
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM thread_history_projection_state WHERE thread_id = ?1)",
                        [session_id],
                        |row| row.get(0),
                    )
                    .map_err(|error| {
                        format!(
                            "Failed to read the thread history projection cursor for {session_id}: {error}"
                        )
                    })?;
                if has_state {
                    transaction.execute(
                        "UPDATE thread_history_projection_state SET next_rollout_byte_offset = ?1, next_rollout_ordinal = ?2 WHERE thread_id = ?3",
                        rusqlite::params![cursor.byte_offset, cursor.next_ordinal, session_id],
                    ).map_err(|error| {
                        format!("Failed to update the thread history projection cursor for {session_id}: {error}")
                    })?;
                }
            }
        }

        transaction.commit().map_err(|error| {
            format!(
                "Failed to commit thread history transaction {}: {error}",
                db_path.display()
            )
        })?;
    }
    Ok(total_rows_affected)
}

/// Advancing a cursor is safe only when the original durable prefix was fully
/// materialized. Refuse incomplete/stale projections rather than skipping rows.
fn validate_projection_cursor(
    connection: &Connection,
    session_id: &str,
    expected: Option<RolloutProjectionCursor>,
) -> Result<(), String> {
    let Some(expected) = expected else {
        return Ok(());
    };
    if !table_exists(connection, "thread_history_projection_state")? {
        return Ok(());
    }
    let current: Option<(i64, i64)> = connection.query_row(
        "SELECT next_rollout_byte_offset, next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1",
        [session_id], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional().map_err(|error| format!("Failed to inspect the projection cursor: {error}"))?;
    if current.is_some_and(|cursor| cursor != (expected.byte_offset, expected.next_ordinal)) {
        return Err("The thread history projection is incomplete or stale. Let Codex finish indexing this session, close it, and reload before editing".to_string());
    }
    Ok(())
}

fn format_save_rollback_error(
    base_error: String,
    rollout_rollback: Option<Result<(), String>>,
    index_rollback: Option<Result<(), String>>,
    database_rollback: Option<Result<(), String>>,
    history_rollback: Option<Result<(), String>>,
    backup_dir: &Path,
) -> String {
    let mut details = Vec::new();
    for (name, result) in [
        ("rollout", rollout_rollback),
        ("session index", index_rollback),
        ("thread history", history_rollback),
        ("session database", database_rollback),
    ] {
        if let Some(result) = result {
            details.push(match result {
                Ok(()) => format!("{name} restored"),
                Err(error) => format!("{name} rollback failed: {error}"),
            });
        }
    }
    if details.is_empty() {
        format!("{base_error}. Backup: {}", backup_dir.display())
    } else {
        format!(
            "{base_error}; {}. Backup: {}",
            details.join("; "),
            backup_dir.display()
        )
    }
}

fn rollback_rollout(
    original_path: &Path,
    current_path: &Path,
    original_bytes: &[u8],
) -> Result<(), String> {
    if current_path != original_path && current_path.exists() {
        if let Some(parent) = original_path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                format!("Failed to recreate rollout directory during rollback: {error}")
            })?;
        }
        fs::rename(current_path, original_path).map_err(|error| {
            format!(
                "Failed to restore rollout path {}: {error}",
                original_path.display()
            )
        })?;
    }
    ecpa_runtime::write_bytes_atomically(original_path, original_bytes)
}

fn get_codex_session_context_from_home(
    codex_home: &Path,
    raw_session_id: &str,
) -> Result<CodexSessionContextDetail, String> {
    let session_id = validate_session_id(&normalize_thread_id(raw_session_id))?;
    let (database_paths, _) = discover_database_paths(codex_home, false);

    let mut title = String::new();
    let mut cwd = String::new();
    let mut model_provider = String::new();
    let mut model = None;
    let mut archived = false;
    let mut updated_at_ms = None;
    let mut matched_database_path = None;
    let mut rollout_path_buf = None;

    for db_path in &database_paths {
        if let Ok(conn) = open_read_only(db_path) {
            if let Ok(true) = table_exists(&conn, "threads") {
                let columns = table_columns(&conn, "threads").unwrap_or_default();
                let title_col =
                    optional_column(&columns, "title", optional_column(&columns, "name", "id"));
                let cwd_col = optional_column(&columns, "cwd", "''");
                let provider_col = optional_column(&columns, "model_provider", "''");
                let model_col = optional_column(&columns, "model", "''");
                let archived_col = optional_column(&columns, "archived", "0");
                let rollout_col = optional_column(&columns, "rollout_path", "''");
                let time_col = optional_column(
                    &columns,
                    "updated_at_ms",
                    optional_column(&columns, "updated_at", "NULL"),
                );

                let query = format!(
                    "SELECT {title_col}, {cwd_col}, {provider_col}, {model_col}, {archived_col}, {rollout_col}, {time_col} FROM threads WHERE id = ?1 LIMIT 1"
                );
                if let Ok(mut stmt) = conn.prepare(&query) {
                    if let Ok(mut rows) = stmt.query([&session_id]) {
                        if let Ok(Some(row)) = rows.next() {
                            matched_database_path = Some(db_path.to_string_lossy().to_string());
                            for (index, field) in
                                [(0, &mut title), (1, &mut cwd), (2, &mut model_provider)]
                            {
                                if let Ok(Some(value)) = row.get::<_, Option<String>>(index) {
                                    if !value.trim().is_empty() {
                                        *field = value;
                                    }
                                }
                            }
                            if let Ok(Some(val)) = row.get::<_, Option<String>>(3) {
                                if !val.trim().is_empty() {
                                    model = Some(val);
                                }
                            }
                            if let Ok(Some(val)) = row.get::<_, Option<i64>>(4) {
                                archived = val != 0;
                            }
                            if let Ok(Some(val)) = row.get::<_, Option<String>>(5) {
                                if !val.trim().is_empty() {
                                    let path = PathBuf::from(val);
                                    rollout_path_buf = validated_rollout_path(codex_home, &path)?;
                                }
                            }
                            if let Ok(Some(val)) = row.get::<_, Option<i64>>(6) {
                                updated_at_ms = Some(if val < 100_000_000_000 {
                                    val.saturating_mul(1000)
                                } else {
                                    val
                                });
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    if rollout_path_buf.is_none() {
        rollout_path_buf = find_rollout_for_session(codex_home, &session_id)?;
    }
    if title.is_empty() {
        if let Some(metadata) = read_session_index_metadata(codex_home)?.get(&session_id) {
            title = metadata.title.clone();
        }
    }
    if let Some(path) = rollout_path_buf.as_deref() {
        archived = archived || is_archived_rollout_path(codex_home, path);
    }

    let mut messages = Vec::new();
    let mut rollout_model = None;
    let mut total_lines = 0usize;
    let mut user_count = 0usize;
    let mut assistant_count = 0usize;
    let mut tool_count = 0usize;
    let mut reasoning_count = 0usize;
    let mut file_size_bytes = 0u64;
    let mut raw_jsonl = None;
    let mut rollout_sha256 = None;

    if let Some(ref path) = rollout_path_buf {
        let file = fs::File::open(path)
            .map_err(|error| format!("Failed to read rollout {}: {error}", path.display()))?;
        let mut hasher = Sha256::new();
        let mut raw_bytes = Some(Vec::new());
        {
            let mut reader = BufReader::new(file);
            let mut line = Vec::new();
            loop {
                line.clear();
                let read = reader.read_until(b'\n', &mut line).map_err(|error| {
                    format!("Failed to read rollout {}: {error}", path.display())
                })?;
                if read == 0 {
                    break;
                }
                hasher.update(&line);
                file_size_bytes += read as u64;
                if file_size_bytes > MAX_RAW_JSONL_BYTES {
                    raw_bytes = None;
                } else if let Some(bytes) = raw_bytes.as_mut() {
                    bytes.extend_from_slice(&line);
                }
                let idx = total_lines;
                total_lines += 1;
                let Ok(record) = serde_json::from_slice::<Value>(&line) else {
                    continue;
                };
                let rec_type = record
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let payload = record.get("payload");

                if rec_type == "session_meta" {
                    if let Some(payload) = payload {
                        if title.is_empty() {
                            title = payload
                                .get("title")
                                .or_else(|| payload.get("name"))
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                        }
                        if cwd.is_empty() {
                            cwd = payload
                                .get("cwd")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                        }
                        if model_provider.is_empty() {
                            model_provider = payload
                                .get("model_provider")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                        }
                    }
                } else if rec_type == "turn_context" {
                    if let Some(payload) = payload {
                        if let Some(turn_model) = payload.get("model").and_then(Value::as_str) {
                            rollout_model = Some(turn_model.to_string());
                        }
                        if cwd.is_empty() {
                            cwd = payload
                                .get("cwd")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                        }
                    }
                } else if rec_type == "response_item" {
                    let Some(payload) = payload else { continue };
                    let p_type = payload["type"].as_str().unwrap_or_default();
                    let (prefix, role, content) = match p_type {
                        "message" => {
                            let role = payload["role"].as_str().unwrap_or("unknown");
                            match role {
                                "user" => user_count += 1,
                                "assistant" => assistant_count += 1,
                                _ => {}
                            }
                            ("msg", role, extract_content_text(&payload["content"]))
                        }
                        "reasoning" | "thinking" => {
                            reasoning_count += 1;
                            ("reasoning", "reasoning", extract_reasoning_text(payload))
                        }
                        tool if is_tool_response(tool) => {
                            tool_count += 1;
                            let content = if tool.ends_with("_output") {
                                payload
                                    .get("output")
                                    .map(|output| {
                                        output
                                            .as_str()
                                            .map(str::to_string)
                                            .unwrap_or_else(|| output.to_string())
                                    })
                                    .unwrap_or_default()
                            } else {
                                let name = payload["name"].as_str().unwrap_or("unknown_tool");
                                let args = payload
                                    .get("arguments")
                                    .or_else(|| payload.get("input"))
                                    .and_then(Value::as_str)
                                    .unwrap_or_default();
                                format!("{name}({args})")
                            };
                            ("tool", "tool", content)
                        }
                        _ => continue,
                    };
                    messages.push(CodexSessionMessageItem {
                        id: format!("{prefix}-{idx}"),
                        line_number: idx,
                        role: role.to_string(),
                        timestamp: record["timestamp"].as_str().map(str::to_string),
                        content,
                        raw_type: rec_type.to_string(),
                        model: rollout_model.clone().or_else(|| model.clone()),
                        call_id: if role == "tool" {
                            payload["call_id"].as_str().map(str::to_string)
                        } else {
                            None
                        },
                        signature_stripped: if role == "reasoning" {
                            payload["signature_stripped"].as_bool()
                        } else {
                            None
                        },
                    });
                }
            }
        }
        raw_jsonl = raw_bytes.and_then(|bytes| String::from_utf8(bytes).ok());
        rollout_sha256 = Some(format!("{:x}", hasher.finalize()));
    } else if matched_database_path.is_none() {
        return Err(format!(
            "Session {session_id} not found in database or rollout files"
        ));
    }

    if model.is_none() {
        model = rollout_model;
    }
    Ok(CodexSessionContextDetail {
        id: session_id,
        title,
        cwd,
        model_provider,
        model,
        archived,
        updated_at_ms,
        rollout_path: rollout_path_buf.map(|path| path.to_string_lossy().to_string()),
        database_path: matched_database_path,
        messages,
        stats: CodexSessionContextStats {
            total_lines,
            message_count: user_count + assistant_count + reasoning_count,
            user_message_count: user_count,
            assistant_message_count: assistant_count,
            tool_count,
            reasoning_count,
            file_size_bytes,
        },
        raw_jsonl_available: raw_jsonl.is_some(),
        raw_jsonl,
        rollout_sha256,
    })
}

fn save_codex_session_context_from_home(
    codex_home: &Path,
    request: SaveCodexSessionContextRequest,
) -> Result<SaveCodexSessionContextResult, String> {
    let session_id = validate_session_id(&normalize_thread_id(&request.session_id))?;
    let _guard = CODEX_SESSION_WRITE_LOCK
        .lock()
        .map_err(|_| "Codex session write lock is poisoned".to_string())?;
    let rollout_path = find_rollout_for_session(codex_home, &session_id)?;
    let _writer_lock = rollout_path
        .as_ref()
        .map(|_| acquire_session_writer_lock(codex_home, &session_id))
        .transpose()?;
    let database_path = find_session_database_path(codex_home, &session_id)?;
    let thread_history_paths = discover_thread_history_databases(codex_home);
    if rollout_path.is_none() && database_path.is_none() && thread_history_paths.is_empty() {
        return Err(format!("Session {session_id} was not found"));
    }
    let has_structured_changes = request
        .message_updates
        .as_ref()
        .is_some_and(|updates| !updates.is_empty())
        || request
            .new_messages
            .as_ref()
            .is_some_and(|messages| !messages.is_empty());
    if rollout_path.is_none() && has_structured_changes {
        return Err("This session has no rollout file to edit".to_string());
    }
    if rollout_path.is_none() && request.archived.is_some() {
        return Err("This session has no rollout file to archive or restore".to_string());
    }

    let mut original_rollout: Option<Vec<u8>> = None;
    let mut next_rollout: Option<Vec<u8>> = None;
    let mut target_rollout: Option<PathBuf> = None;
    let mut sync_plan = RolloutSyncPlan::default();
    if let Some(path) = rollout_path.as_deref() {
        let original = fs::read(path)
            .map_err(|error| format!("Failed to read rollout {}: {error}", path.display()))?;
        let current_sha256 = sha256_hex(&original);
        let expected_sha256 = request
            .expected_rollout_sha256
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                "The rollout snapshot is missing. Reload the session before saving".to_string()
            })?;
        if current_sha256 != expected_sha256 {
            return Err(
                "The rollout changed after it was loaded. Reload the session before saving"
                    .to_string(),
            );
        }
        let (next, plan) = build_updated_rollout(&original, &session_id, &request)?;
        let target = rollout_archive_target(codex_home, path, request.archived)?;
        ensure_context_path_in_home(codex_home, &target)?;
        if target != path && target.exists() {
            return Err(format!(
                "The archive destination already exists: {}",
                target.display()
            ));
        }
        original_rollout = Some(original);
        next_rollout = Some(next);
        target_rollout = Some(target);
        sync_plan = plan;
    }

    let session_index_update = request
        .title
        .as_deref()
        .map(|title| build_session_index_title_update(codex_home, &session_id, title))
        .transpose()?
        .flatten();

    for path in &thread_history_paths {
        validate_projection_cursor(
            &open_read_only(path)?,
            &session_id,
            sync_plan.original_projection_cursor,
        )
        .map_err(|error| {
            format!("Failed to inspect thread history projection before saving: {error}")
        })?;
    }

    let backup_dir = create_context_edit_backup(
        codex_home,
        &session_id,
        rollout_path.as_deref(),
        original_rollout.as_deref(),
        database_path.as_deref(),
        session_index_update
            .as_ref()
            .map(|update| update.original.as_slice()),
        &thread_history_paths,
    )?;

    let mut written_rollout = rollout_path.clone();
    if let (Some(source), Some(original), Some(next), Some(target)) = (
        rollout_path.as_deref(),
        original_rollout.as_deref(),
        next_rollout.as_deref(),
        target_rollout.as_deref(),
    ) {
        let current = fs::read(source).map_err(|error| {
            format!(
                "Failed to reread rollout {} before saving: {error}",
                source.display()
            )
        })?;
        if current != original {
            return Err(format!(
                "The rollout changed during the save operation; nothing was overwritten. Backup: {}",
                backup_dir.display()
            ));
        }
        if next != original {
            ecpa_runtime::write_bytes_atomically(source, next)?;
        }
        if target != source {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    let _ = rollback_rollout(source, source, original);
                    format!(
                        "Failed to create archive directory {}: {error}",
                        parent.display()
                    )
                })?;
            }
            if let Err(error) = fs::rename(source, target) {
                let rollback = rollback_rollout(source, source, original);
                return Err(match rollback {
                    Ok(()) => format!("Failed to move rollout to {}: {error}", target.display()),
                    Err(rollback_error) => format!(
                        "Failed to move rollout to {}: {error}; rollback also failed: {rollback_error}. Backup: {}",
                        target.display(),
                        backup_dir.display()
                    ),
                });
            }
            written_rollout = Some(target.to_path_buf());
        }
    }

    if let Some(update) = session_index_update.as_ref() {
        if let Err(error) = apply_session_index_title_update(update) {
            let rollout_rollback =
                if let (Some(original_path), Some(current_path), Some(original)) = (
                    rollout_path.as_deref(),
                    written_rollout.as_deref(),
                    original_rollout.as_deref(),
                ) {
                    Some(rollback_rollout(original_path, current_path, original))
                } else {
                    None
                };
            let index_rollback = Some(restore_session_index(update));
            let history_rollback = Some(restore_thread_history_backup(&backup_dir, &session_id));
            return Err(format_save_rollback_error(
                format!("Failed to update session index: {error}"),
                rollout_rollback,
                index_rollback,
                None,
                history_rollback,
                &backup_dir,
            ));
        }
    }

    if let Some(path) = database_path.as_deref() {
        if let Err(error) =
            update_session_database(path, &session_id, &request, written_rollout.as_deref())
        {
            let rollout_rollback =
                if let (Some(original_path), Some(current_path), Some(original)) = (
                    rollout_path.as_deref(),
                    written_rollout.as_deref(),
                    original_rollout.as_deref(),
                ) {
                    Some(rollback_rollout(original_path, current_path, original))
                } else {
                    None
                };
            let index_rollback = session_index_update.as_ref().map(restore_session_index);
            let history_rollback = Some(restore_thread_history_backup(&backup_dir, &session_id));
            return Err(format_save_rollback_error(
                format!("Database update failed: {error}"),
                rollout_rollback,
                index_rollback,
                None,
                history_rollback,
                &backup_dir,
            ));
        }
    }

    if !thread_history_paths.is_empty() {
        if let Err(error) =
            sync_thread_history_projection_databases(&thread_history_paths, &session_id, &sync_plan)
        {
            let rollout_rollback =
                if let (Some(original_path), Some(current_path), Some(original)) = (
                    rollout_path.as_deref(),
                    written_rollout.as_deref(),
                    original_rollout.as_deref(),
                ) {
                    Some(rollback_rollout(original_path, current_path, original))
                } else {
                    None
                };
            let index_rollback = session_index_update.as_ref().map(restore_session_index);
            let history_rollback = Some(restore_thread_history_backup(&backup_dir, &session_id));
            let database_rollback = Some(restore_session_database_backup(&backup_dir));
            return Err(format_save_rollback_error(
                format!("Thread history sync failed: {error}"),
                rollout_rollback,
                index_rollback,
                database_rollback,
                history_rollback,
                &backup_dir,
            ));
        }
    }

    let _ = prune_context_edit_backups(codex_home);

    Ok(SaveCodexSessionContextResult {
        success: true,
        session_id,
        backup_path: Some(backup_dir.to_string_lossy().to_string()),
        message: "Session context successfully updated".to_string(),
    })
}

#[cfg(test)]
mod tests;
