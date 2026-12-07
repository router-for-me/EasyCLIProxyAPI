use chrono::{DateTime, Local};
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::UNIX_EPOCH;

use super::{
    collect_files_under, env_path, for_each_jsonl_bytes, has_ext, is_non_empty_regular_file,
    is_transient_sqlite_error, par_map, parse_timestamp_value, record_sample,
    sanitize_model_name, sqlite_table_exists, with_sqlite_readonly, FileDelta, UsageCounter,
    MAX_MODEL_NAME_CHARS,
};

type CoveredStepsCacheEntry = ((u64, u128), Arc<BTreeSet<u64>>);
static COVERED_STEPS_CACHE: LazyLock<Mutex<HashMap<PathBuf, CoveredStepsCacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn discover_files(home: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut roots = vec![
        home.join(".gemini/antigravity"),
        home.join(".gemini/antigravity-cli"),
        home.join(".gemini/antigravity-ide"),
        home.join(".gemini/antigravity-acp"),
        home.join(".gemini/antigravity-backup"),
    ];
    let t3_home = env_path("T3CODE_HOME").unwrap_or_else(|| home.join(".t3"));
    for env_sub in ["userdata", "dev"] {
        if let Ok(entries) = fs::read_dir(t3_home.join(env_sub).join("providers/antigravity")) {
            for entry in entries.flatten() {
                let candidate = entry.path().join("antigravity-acp");
                if is_regular_dir(&candidate) {
                    roots.push(candidate);
                }
            }
        }
    }

    let mut sessions_by_id: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for root in roots {
        let brain = root.join("brain");
        if !is_regular_dir(&root) || !is_regular_dir(&brain) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&brain) else { continue };
        for entry in entries.flatten() {
            let session_dir = entry.path();
            if !is_regular_dir(&session_dir) {
                continue;
            }
            let Some(id) = session_dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
            let logs = session_dir.join(".system_generated/logs");
            if is_regular_dir(&logs) {
                sessions_by_id.entry(id).or_default().push(logs);
            }
        }
    }

    let session_groups: Vec<Vec<PathBuf>> = sessions_by_id.into_values().collect();
    for selected in par_map(&session_groups, 4, |log_dirs| select_canonical_session_files(log_dirs)) {
        if let Some(paths) = selected {
            files.extend(paths);
        }
    }

    let legacy = home.join(".antigravity-ide/logs");
    if is_regular_dir(&legacy) {
        collect_files_under(&legacy, &mut files, &|p| has_ext(p, "jsonl"));
    }
    files
}

fn is_regular_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|m| m.file_type().is_dir() && !m.file_type().is_symlink()).unwrap_or(false)
}

fn select_canonical_session_files(log_dirs: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let mut candidates: Vec<(u8, Vec<PathBuf>)> = Vec::new();
    for logs in log_dirs {
        for (rank, name) in [(4u8, "transcript.jsonl"), (3, "transcript_full.jsonl")] {
            let p = logs.join(name);
            if is_non_empty_regular_file(&p) {
                candidates.push((rank, vec![p]));
            }
        }
        for (rank, sub) in [(2u8, "chunks/transcript"), (1, "chunks/transcript_full")] {
            let chunks = collect_chunk_files(&logs.join(sub));
            if !chunks.is_empty() {
                candidates.push((rank, chunks));
            }
        }
    }
    if candidates.len() <= 1 {
        return candidates.into_iter().next().map(|(_, p)| p);
    }
    let mut best: Option<(usize, u8, Vec<PathBuf>)> = None;
    for (rank, paths) in candidates {
        let count = if paths.len() == 1 {
            covered_steps(&paths[0]).map_or(0, |s| s.len())
        } else {
            let mut merged = BTreeSet::new();
            for p in &paths {
                if let Some(steps) = covered_steps(p) {
                    merged.extend(steps.iter().copied());
                }
            }
            merged.len()
        };
        if best.as_ref().is_none_or(|(bc, br, _)| (count, rank) > (*bc, *br)) {
            best = Some((count, rank, paths));
        }
    }
    best.map(|(_, _, p)| p)
}

fn collect_chunk_files(dir: &Path) -> Vec<PathBuf> {
    if !is_regular_dir(dir) {
        return Vec::new();
    }
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_non_empty_regular_file(p) && has_ext(p, "jsonl"))
        .collect();
    files.sort();
    files
}

pub(crate) fn session_root(path: &Path) -> Option<(PathBuf, String)> {
    let brain = path.ancestors().find(|c| c.file_name().is_some_and(|n| n.eq_ignore_ascii_case("brain")))?;
    let root = brain.parent()?.to_path_buf();
    let session = path.strip_prefix(brain).ok()?.components().next()?.as_os_str().to_string_lossy().to_string();
    Some((root, session))
}

pub(crate) fn session_id(path: &Path) -> Option<String> {
    session_root(path).map(|(_, session)| session)
}

pub(crate) fn session_database(path: &Path) -> Option<PathBuf> {
    let (root, session) = session_root(path)?;
    Some(root.join("conversations").join(format!("{session}.db")))
}

#[derive(Default, Deserialize)]
struct AgyTokens {
    #[serde(default, alias = "inputTokens")]
    input_tokens: Option<f64>,
    #[serde(default, alias = "outputTokens")]
    output_tokens: Option<f64>,
    #[serde(default, alias = "cacheReadTokens")]
    cache_read_tokens: Option<f64>,
    #[serde(default, alias = "cacheWriteTokens", alias = "cache_creation_tokens", alias = "cacheCreationTokens")]
    cache_write_tokens: Option<f64>,
}

fn opt_u64(v: Option<f64>) -> u64 {
    v.filter(|n| n.is_finite() && *n >= 0.0 && *n <= u64::MAX as f64)
        .map_or(0, |n| n.round() as u64)
}

#[derive(Deserialize)]
struct AgyRow {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    step_index: Option<u64>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    usage: Option<AgyTokens>,
    #[serde(rename = "usageMetadata", default)]
    usage_metadata: Option<AgyTokens>,
    #[serde(flatten)]
    top_tokens: AgyTokens,
    #[serde(default)]
    timestamp: Option<Value>,
    #[serde(default)]
    time: Option<Value>,
    #[serde(default)]
    created_at: Option<Value>,
    #[serde(rename = "createdAt", default)]
    created_at_camel: Option<Value>,
    #[serde(default)]
    date: Option<Value>,
}

impl AgyRow {
    fn is_countable(&self) -> bool {
        self.kind.as_deref().is_none_or(|t| t == "PLANNER_RESPONSE")
            && self.status.as_deref().is_none_or(|s| s == "DONE")
    }

    fn extract_tokens(&self) -> Option<UsageCounter> {
        let t = self.usage.as_ref().or(self.usage_metadata.as_ref()).unwrap_or(&self.top_tokens);
        UsageCounter::new(
            opt_u64(t.input_tokens),
            opt_u64(t.output_tokens),
            opt_u64(t.cache_read_tokens),
            opt_u64(t.cache_write_tokens),
            0,
        )
    }

    fn extract_settings_model(&self) -> Option<String> {
        let is_user = self.kind.as_deref() == Some("USER_INPUT")
            || self.source.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("USER_EXPLICIT"));
        if !is_user {
            return None;
        }
        extract_settings_model_from_content(self.content.as_deref()?)
    }

    fn time(&self, file_mtime: Option<DateTime<Local>>) -> Option<DateTime<Local>> {
        [&self.timestamp, &self.time, &self.created_at, &self.created_at_camel, &self.date]
            .into_iter()
            .flatten()
            .find_map(parse_timestamp_value)
            .or(file_mtime)
    }
}

/// Cached `(len, mtime_ns)` lookup of completed countable step indices in a transcript file.
pub(crate) fn covered_steps(path: &Path) -> Option<Arc<BTreeSet<u64>>> {
    let meta = fs::metadata(path).ok()?;
    let stamp = (
        meta.len(),
        meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()),
    );
    if let Ok(cache) = COVERED_STEPS_CACHE.lock() {
        if let Some((cached_stamp, steps)) = cache.get(path) {
            if *cached_stamp == stamp {
                return Some(Arc::clone(steps));
            }
        }
    }
    let mut steps = BTreeSet::new();
    for_each_jsonl_bytes(path, &[b"PLANNER_RESPONSE", b"input_tokens", b"inputTokens"], |_, bytes| {
        let Ok(row) = serde_json::from_slice::<AgyRow>(bytes) else { return };
        if row.is_countable() {
            if let Some(step) = row.step_index {
                if row.extract_tokens().is_some() {
                    steps.insert(step);
                }
            }
        }
    })
    .ok()?;
    let arc = Arc::new(steps);
    if let Ok(mut cache) = COVERED_STEPS_CACHE.lock() {
        if cache.len() >= 4096 {
            cache.clear();
        }
        cache.insert(path.to_path_buf(), (stamp, Arc::clone(&arc)));
    }
    Some(arc)
}

pub(super) fn model_id_of(display: &str) -> String {
    let trimmed = display.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lowered = trimmed.to_ascii_lowercase();
    match lowered.as_str() {
        "gemini 3.8 flash (dynamic)" | "gemini 3.8 flash (tiered)" => return "gemini-3.8-flash-tiered".to_string(),
        "gemini 3.8 flash lite" => return "gemini-3.5-flash-lite".to_string(),
        "gemini 3.1 pro" => return "gemini-3.1-pro-preview".to_string(),
        _ => {}
    }
    if !trimmed.contains(' ') {
        return sanitize_model_name(trimmed);
    }
    let slug = lowered.replace(" (", "-").replace(['(', ')'], "").split_whitespace().collect::<Vec<_>>().join("-");
    let normalized = if slug.starts_with("claude-") && slug.contains('.') { slug.replace('.', "-") } else { slug };
    sanitize_model_name(&normalized)
}

fn orchestrator_mode(model: &str) -> Option<&'static str> {
    match model_id_of(model).to_ascii_lowercase().as_str() {
        "orchestrator" | "orchestrator-carbon" | "gemini-pro-orchestrator" => Some("carbon"),
        "orchestrator-argon" | "gemini-pro-orchestrator-argon" | "gemini-pro-orchestrator-g1-pro" => Some("argon"),
        "orchestrator-neon" | "gemini-pro-orchestrator-neon" => Some("neon"),
        _ => None,
    }
}

fn orchestrator_base_model(mode: &str) -> &'static str {
    match mode { "argon" => "gemini-4-argon", "neon" => "gemini-4-neon", _ => "gemini-4-carbon" }
}

fn is_orchestrator(model: &str) -> bool {
    orchestrator_mode(model).is_some()
}
fn is_orchestrator_worker(model: &str) -> bool {
    model_id_of(model).eq_ignore_ascii_case("gemini-flash-worker-agy")
}
fn is_unresolved_worker_target(model: &str) -> bool {
    let id = model_id_of(model);
    id.is_empty() || id.eq_ignore_ascii_case("unknown") || is_orchestrator(&id) || is_orchestrator_worker(&id) || id == "gemini-flash"
}

pub(super) fn is_valid_model_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_MODEL_NAME_CHARS
        && !value.eq_ignore_ascii_case("none")
        && !value.eq_ignore_ascii_case("unknown")
        && !value.starts_with("MODEL_PLACEHOLDER_")
        && value.chars().any(|c| c.is_ascii_alphabetic())
        && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '@'))
}

pub(super) fn parse_model_label(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("unknown model")
    {
        return None;
    }
    if trimmed.contains(' ') {
        let id = model_id_of(trimmed);
        return is_valid_model_id(&id).then_some(id);
    }
    is_valid_model_id(trimmed).then(|| sanitize_model_name(trimmed))
}

fn settings_scope(content: &str) -> Option<&str> {
    if let Some((_, tail)) = content.rsplit_once("<USER_SETTINGS_CHANGE>") {
        return Some(tail.split_once("</USER_SETTINGS_CHANGE>").map_or(tail, |(b, _)| b));
    }
    (!content.contains("<USER_REQUEST>")).then_some(content)
}

fn extract_settings_model_from_content(content: &str) -> Option<String> {
    let scope = settings_scope(content)?;
    let marker = "changed setting `Model Selection` ";
    let line = scope[scope.rfind(marker)? + marker.len()..].lines().next()?;
    let clause = line.split_once(". ").map_or(line, |(h, _)| h).trim().trim_end_matches('.');
    let label = clause.strip_prefix("to ").or_else(|| {
        clause.starts_with("from ").then(|| clause.rsplit_once(" to ").map(|(_, t)| t)).flatten()
    })?;
    parse_model_label(label)
}

fn sibling_settings_model(path: &Path) -> Option<String> {
    let mut logs_dir = path.parent()?;
    while logs_dir.file_name().is_some_and(|n| {
        n.eq_ignore_ascii_case("chunks") || n.eq_ignore_ascii_case("transcript") || n.eq_ignore_ascii_case("transcript_full")
    }) {
        logs_dir = logs_dir.parent()?;
    }
    if !logs_dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("logs")) {
        return None;
    }
    for name in ["transcript.jsonl", "transcript_full.jsonl"] {
        let sibling = logs_dir.join(name);
        if !sibling.is_file() || sibling == path {
            continue;
        }
        let mut found = None;
        let _ = for_each_jsonl_bytes(&sibling, &[b"Model Selection"], |_, bytes| {
            if found.is_none() {
                if let Ok(row) = serde_json::from_slice::<AgyRow>(bytes) {
                    found = row.extract_settings_model();
                }
            }
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Native conversations/<id>.db protobuf decoding
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub(super) struct NativeModelIndex {
    exact_by_step: HashMap<u64, String>,
    range_by_step: BTreeMap<u64, String>,
    default: Option<String>,
}

impl NativeModelIndex {
    fn model_for_step(&self, step: Option<u64>) -> Option<&str> {
        if let Some(step) = step {
            if let Some(m) = self.exact_by_step.get(&step) {
                return Some(m.as_str());
            }
            if let Some((_, m)) = self.range_by_step.range(..=step).next_back().or_else(|| self.range_by_step.iter().next()) {
                return Some(m.as_str());
            }
        }
        self.default.as_deref()
    }
}

fn load_native_model_index(path: &Path) -> Option<NativeModelIndex> {
    let database = session_database(path)?;
    if !is_non_empty_regular_file(&database) {
        return None;
    }
    with_sqlite_readonly(&database, "cpa-agy-model", read_native_database).ok().flatten()
}

fn sqlite_opt<T>(res: rusqlite::Result<T>) -> Result<Option<T>, ()> {
    match res {
        Ok(v) => Ok(Some(v)),
        Err(e) if is_transient_sqlite_error(&e) => Err(()),
        Err(_) => Ok(None),
    }
}

fn read_native_database(conn: &Connection) -> Result<Option<NativeModelIndex>, ()> {
    if !sqlite_table_exists(conn, "gen_metadata") { return Ok(None); }
    let (mut gen_models, mut range_by_step, mut counts) = (HashMap::new(), BTreeMap::new(), BTreeMap::<String, u64>::new());
    {
        let Some(mut stmt) = sqlite_opt(conn.prepare("SELECT idx, data FROM gen_metadata ORDER BY idx"))? else { return Ok(None) };
        let Some(rows) = sqlite_opt(stmt.query_map([], |row| {
            let data = match row.get_ref(1)? { ValueRef::Blob(b) | ValueRef::Text(b) => b.to_vec(), _ => Vec::new() };
            Ok((row.get::<_, i64>(0)?, data))
        }))? else { return Ok(None) };
        for row in rows {
            let Some((idx, data)) = sqlite_opt(row)? else { continue };
            if let Some(ParsedGenMeta { model: Some(model), last_step_index }) = parse_generation_blob(&data) {
                *counts.entry(model.clone()).or_default() += 1;
                if let Ok(u_idx) = u64::try_from(idx) { gen_models.insert(u_idx, model.clone()); }
                if let Some(last_step) = last_step_index { range_by_step.insert(last_step, model); }
            }
        }
    }

    let mut exact_by_step = HashMap::new();
    if sqlite_table_exists(conn, "steps") {
        if let Ok(mut stmt) = conn.prepare("SELECT idx, metadata FROM steps WHERE step_type = 15 AND metadata IS NOT NULL") {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, match r.get_ref(1)? { ValueRef::Blob(b) => b.to_vec(), _ => Vec::new() }))
            }) {
                for (step_idx, bytes) in rows.flatten() {
                    if let (Ok(step), Some(gen_idx)) = (u64::try_from(step_idx), decode_step_generation_index(&bytes)) {
                        if let Some(model) = gen_models.get(&gen_idx) { exact_by_step.insert(step, model.clone()); }
                    }
                }
            }
        }
    }

    let default = counts.into_iter().max_by(|l, r| l.1.cmp(&r.1).then_with(|| r.0.cmp(&l.0))).map(|(m, _)| m);
    Ok((!exact_by_step.is_empty() || !range_by_step.is_empty() || default.is_some()).then_some(NativeModelIndex { exact_by_step, range_by_step, default }))
}

#[derive(Debug, Default)]
pub(super) struct ParsedGenMeta {
    pub model: Option<String>,
    pub last_step_index: Option<u64>,
}

fn decode_step_generation_index(data: &[u8]) -> Option<u64> {
    let mut cursor = 0;
    while cursor < data.len() {
        let (field, wire, payload, _) = read_pb_field(data, &mut cursor)?;
        if field == 20 && wire == 2 {
            let (mut inner, mut gen_index) = (0, 0u64);
            while inner < payload.len() {
                let (f, w, _, varint) = read_pb_field(payload, &mut inner)?;
                if f == 3 && w == 0 {
                    gen_index = varint.unwrap_or(0);
                }
            }
            return Some(gen_index);
        }
    }
    None
}

pub(super) fn parse_generation_blob(data: &[u8]) -> Option<ParsedGenMeta> {
    let (mut base, mut tiered, mut last_step_index) = (None, None, None);
    scan_gen_response(data, 0, &mut base, &mut tiered, &mut last_step_index);
    let orchestrator_mapped = match base.as_deref() {
        Some("gemini-pro-orchestrator") => Some("gemini-4-carbon"),
        Some("gemini-pro-orchestrator-argon" | "gemini-pro-orchestrator-g1-pro") => Some("gemini-4-argon"),
        Some("gemini-pro-orchestrator-neon") => Some("gemini-4-neon"),
        Some("gemini-flash-worker-agy") => Some("gemini-4-hydrogen"),
        _ => None,
    };
    let tiered = tiered.filter(|m| {
        let id = model_id_of(m);
        !(orchestrator_mapped.is_some() && (is_orchestrator(&id) || matches!(id.as_str(), "gemini-flash" | "gemini-flash-worker-agy")))
    });
    let model = [tiered.map(|m| model_id_of(&m)), orchestrator_mapped.map(str::to_string), base.map(|m| model_id_of(&m))]
        .into_iter()
        .flatten()
        .find(|m| is_valid_model_id(m));
    (model.is_some() || last_step_index.is_some()).then_some(ParsedGenMeta { model, last_step_index })
}

fn scan_gen_response(
    data: &[u8],
    depth: usize,
    base: &mut Option<String>,
    tiered: &mut Option<String>,
    last_step_index: &mut Option<u64>,
) {
    if depth > 1 {
        return;
    }
    let mut cursor = 0;
    while cursor < data.len() {
        let Some((field, wire, payload, _)) = read_pb_field(data, &mut cursor) else { break };
        if wire != 2 {
            continue;
        }
        let non_placeholder = |p: &[u8]| {
            std::str::from_utf8(p)
                .ok()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with("MODEL_PLACEHOLDER_"))
                .map(str::to_string)
        };
        match field {
            19 if base.is_none() => *base = non_placeholder(payload),
            21 if tiered.is_none() => *tiered = non_placeholder(payload),
            20 => {
                if let Some((k, v)) = parse_pb_map_entry(payload) {
                    if k == "last_step_index" {
                        *last_step_index = v.parse().ok();
                    }
                }
            }
            1 if depth == 0 => scan_gen_response(payload, depth + 1, base, tiered, last_step_index),
            _ => {}
        }
    }
}

fn parse_pb_map_entry(data: &[u8]) -> Option<(String, String)> {
    let (mut key, mut val, mut cursor) = (None, None, 0);
    while cursor < data.len() {
        let (field, wire, payload, _) = read_pb_field(data, &mut cursor)?;
        if wire == 2 {
            if field == 1 { key = std::str::from_utf8(payload).ok().map(str::to_string); }
            else if field == 2 { val = std::str::from_utf8(payload).ok().map(str::to_string); }
        }
    }
    Some((key?, val?))
}

fn read_pb_field<'a>(data: &'a [u8], cursor: &mut usize) -> Option<(u64, u8, &'a [u8], Option<u64>)> {
    let key = read_pb_varint(data, cursor)?;
    let (field, wire) = (key >> 3, (key & 0x07) as u8);
    match wire {
        0 => Some((field, wire, &[], Some(read_pb_varint(data, cursor)?))),
        1 | 5 => {
            *cursor = (*cursor).checked_add(if wire == 1 { 8 } else { 4 })?;
            (*cursor <= data.len()).then_some((field, wire, &[], None))
        }
        2 => {
            let len = read_pb_varint(data, cursor)? as usize;
            let end = (*cursor).checked_add(len)?;
            let payload = data.get(*cursor..end)?;
            *cursor = end;
            Some((field, wire, payload, None))
        }
        _ => None,
    }
}

fn read_pb_varint(data: &[u8], cursor: &mut usize) -> Option<u64> {
    let (mut val, mut shift) = (0u64, 0u32);
    while *cursor < data.len() && shift < 64 {
        let b = data[*cursor];
        *cursor += 1;
        val |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

// ---------------------------------------------------------------------------
// Transcript reader
// ---------------------------------------------------------------------------

pub(super) fn read_file(path: &Path, delta: &mut FileDelta) -> Result<(), ()> {
    let mut selection_events: Vec<(u64, usize, String)> = Vec::new();
    let mut latest_by_step: BTreeMap<u64, AgyRow> = BTreeMap::new();
    let mut stepless_rows: Vec<AgyRow> = Vec::new();

    for_each_jsonl_bytes(
        path,
        &[b"PLANNER_RESPONSE", b"Model Selection", b"input_tokens", b"inputTokens"],
        |idx, bytes| {
            let Ok(row) = serde_json::from_slice::<AgyRow>(bytes) else { return };
            let step = row.step_index;
            if let Some(model) = row.extract_settings_model() {
                selection_events.push((step.unwrap_or(0), idx, model));
            }
            if let Some(step) = step {
                if row.kind.as_deref().is_none_or(|t| t == "PLANNER_RESPONSE") {
                    latest_by_step.insert(step, row);
                }
            } else if row.is_countable() {
                stepless_rows.push(row);
            }
        },
    )?;

    selection_events.sort_by_key(|(step, idx, _)| (*step, *idx));
    let mut selection_by_step: BTreeMap<u64, String> = BTreeMap::new();
    for (step, _, model) in selection_events {
        selection_by_step.insert(step, model);
    }
    let fallback_selection = selection_by_step.is_empty().then(|| sibling_settings_model(path)).flatten();
    let native_index = load_native_model_index(path);
    let file_mtime = fs::metadata(path).ok().and_then(|m| m.modified().ok()).map(DateTime::<Local>::from);

    let ordered = latest_by_step
        .into_iter()
        .map(|(s, r)| (Some(s), r))
        .chain(stepless_rows.into_iter().map(|r| (None, r)));

    for (step, row) in ordered {
        if !row.is_countable() {
            continue;
        }
        let Some(counter) = row.extract_tokens() else { continue };
        let Some(time) = row.time(file_mtime) else { continue };

        let explicit = row.model.as_deref().and_then(parse_model_label);
        let selected = step
            .and_then(|s| selection_by_step.range(..=s).next_back().map(|(_, m)| m.clone()))
            .or_else(|| fallback_selection.clone());
        let native = native_index.as_ref().and_then(|idx| idx.model_for_step(step)).map(str::to_string);

        let resolved = match explicit.or(selected) {
            Some(ref m) if is_orchestrator(m) => {
                native.or_else(|| orchestrator_mode(m).map(|mode| orchestrator_base_model(mode).to_string()))
            }
            Some(ref m) if is_orchestrator_worker(m) => {
                native.filter(|nm| !is_unresolved_worker_target(nm)).or_else(|| Some("gemini-4-hydrogen".to_string()))
            }
            Some(m) => Some(m),
            None => native,
        };
        record_sample(delta, time, resolved, counter);
    }
    Ok(())
}
